//! 中继服务。
//!
//! 只做两件事：**配对**和**转发**。它不理解画面也不理解输入，
//! 唯一关心的业务信息是"这段流量该不该计费"。
//!
//! 配对规则：同一个 session 上先到的连接挂起等待，第二个到达后开始双向转发。
//! 转发过程中每 5 秒结算一次，按实际字节数与平均码率写库。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use qzoj_proto::*;

use crate::log;
use crate::db::{self, Db};
use crate::net::Framed;
use crate::Config;

/// 挂起等待对方的最长时间
const WAIT_TIMEOUT: Duration = Duration::from_secs(20);
/// 结算周期。太长会让用户看不到配额变化，太短写库太勤，
/// 2 秒是折中：一次 1080p 会话约 25 次写，SQLite 完全扛得住
const BILL_INTERVAL: Duration = Duration::from_secs(2);
/// 关闭前补一次结算的宽限时间
const FLUSH_GRACE: Duration = Duration::from_millis(600);
/// 单会话累计超过这个值就主动断开，防止有人拿中继当隧道跑别的业务
const MAX_SESSION_BYTES: u64 = 200 * 1024 * 1024 * 1024;

type SlotKey = (SessionId, bool);

pub struct Relay {
    cfg: Config,
    db: Db,
    waiting: Mutex<HashMap<SlotKey, Waiting>>,
}

struct Waiting {
    ready: tokio::sync::oneshot::Receiver<(Framed, String)>,
    at: Instant,
}

impl Relay {
    pub fn new(cfg: Config, db: Db) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            db,
            waiting: Mutex::new(HashMap::new()),
        })
    }

    pub async fn run(self: Arc<Self>) -> Result<(), String> {
        let addr = crate::net::endpoint(&self.cfg.listen_host, self.cfg.relay_port);
        let listener = TcpListener::bind(&addr)
            .await
            .map_err(|e| format!("中继端口 {addr} 绑定失败：{e}"))?;
        log::info(&format!("中继服务监听 {addr}"));
        self.serve(listener).await
    }

    pub(crate) async fn serve(self: Arc<Self>, listener: TcpListener) -> Result<(), String> {
        // 定期清掉超时挂起的连接
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let expired: Vec<SlotKey> = {
                    let map = this.waiting.lock().unwrap();
                    map.iter()
                        .filter(|(_, w)| w.at.elapsed() > WAIT_TIMEOUT)
                        .map(|(k, _)| *k)
                        .collect()
                };
                for k in expired {
                    // 取出流时要显式关闭，否则对端会一直等
                    if let Some(w) = this.waiting.lock().unwrap().remove(&k) {
                        drop(w);
                        log::warn(&format!("会话 {} 等待对方超时，已关闭", k.0));
                    }
                }
            }
        });

        loop {
            let (sock, addr) = match listener.accept().await {
                Ok(v) => v,
                Err(e) => {
                    log::warn(&format!("accept 失败：{e}"));
                    continue;
                }
            };
            sock.set_nodelay(true).ok();
            let this = self.clone();
            tokio::spawn(async move {
                if let Err(e) = this.handle(sock, addr.to_string()).await {
                    log::warn(&format!("中继连接 {addr} 结束：{e}"));
                }
            });
        }
    }

    async fn handle(self: Arc<Self>, sock: TcpStream, from: String) -> Result<(), String> {
        let mut conn = Framed::new(sock);
        let (kind, payload) = match conn.read().await? {
            Some(v) => v,
            None => return Ok(()),
        };
        if kind != Kind::RelayAuth {
            return Err("首个消息必须是 RelayAuth".into());
        }
        let req: RelayAuthReq = decode(&payload)?;

        // 校验令牌：和信令用同一个 secret
        let expect = crate::make_relay_token(&self.cfg.secret, req.session);
        if req.token != expect {
            let ack = RelayAuthAck {
                ok: false,
                reason: "令牌无效".into(),
                waiting: false,
            };
            let _ = conn.write(Kind::RelayAuth, &bincode::serialize(&ack).unwrap()).await;
            return Err("令牌校验失败".into());
        }

        let key = (req.session, req.initiator);
        let peer_key = (req.session, !req.initiator);

        // Reserve or claim a slot before awaiting any I/O. Otherwise peers arriving
        // together can both see an empty map and wait for each other indefinitely.
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let peer = {
            let mut map = self.waiting.lock().unwrap();
            let peer = map.remove(&peer_key);
            if peer.is_none() {
                map.insert(key, Waiting { ready: receiver, at: Instant::now() });
            }
            peer
        };

        let ready = RelayAuthAck { ok: true, reason: String::new(), waiting: false };
        let ready = bincode::serialize(&ready).map_err(|e| e.to_string())?;
        if let Some(peer) = peer {
            let remaining = WAIT_TIMEOUT.saturating_sub(peer.at.elapsed());
            let (mut waiting, waiting_from) = tokio::time::timeout(remaining, peer.ready)
                .await.map_err(|_| "等待对端中继超时".to_string())?
                .map_err(|_| "对端中继连接已关闭".to_string())?;

            // Both desktop and Android wait for waiting=false, including the first peer.
            waiting.write(Kind::RelayAuth, &ready).await?;
            conn.write(Kind::RelayAuth, &ready).await?;
            let kbps = crate::access::speed_limit(&self.db);
            log::info(&format!("中继会话 {} 接通：{} <-> {}", req.session, from, waiting_from));
            self.pipe(req.session, conn.into_stream(), waiting.into_stream(), kbps).await
        } else {
            let ack = RelayAuthAck { ok: true, reason: String::new(), waiting: true };
            conn.write(Kind::RelayAuth, &bincode::serialize(&ack).unwrap()).await?;
            sender.send((conn, from)).map_err(|_| "等待对端中继已取消".to_string())
        }
    }

    async fn pipe(
        &self,
        session: SessionId,
        a: TcpStream,
        b: TcpStream,
        kbps: u32,
    ) -> Result<(), String> {
        let (ar, aw) = a.into_split();
        let (br, bw) = b.into_split();

        let up = Arc::new(AtomicU64::new(0)); // a -> b
        let down = Arc::new(AtomicU64::new(0)); // b -> a

        // 限速器按会话共享：两个方向合起来不超过设定码率。
        // 拆成两个独立桶的话，实际会跑出两倍速，用户设 2Mbps 拿到 4Mbps。
        let speed = Arc::new(crate::access::SpeedTable::new());
        let s1 = speed.clone();
        let s2 = speed.clone();
        let u2 = up.clone();
        let t1 = tokio::spawn(async move {
            let (mut ar, mut bw) = (ar, bw);
            let n = copy_count(&mut ar, &mut bw, u2, s1, session, kbps).await;
            let _ = bw.shutdown().await;
            n
        });
        let d2 = down.clone();
        let t2 = tokio::spawn(async move {
            let (mut br, mut aw) = (br, aw);
            let n = copy_count(&mut br, &mut aw, d2, s2, session, kbps).await;
            let _ = aw.shutdown().await;
            n
        });

        // 定期结算
        let mut last_up = 0u64;
        let mut last_down = 0u64;
        let mut last_at = Instant::now();
        let mut total = 0u64;

        // 结算循环。
        // 注意：`select!` 每次迭代都会重建 future，`sleep` 也是，
        // 所以用一个独立的 `interval` 才能保证准点触发。
        let mut ticker = tokio::time::interval(BILL_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await; // 第一次立即返回，跳过

        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let upn = up.load(Ordering::Relaxed);
                    let dnn = down.load(Ordering::Relaxed);
                    let delta = (upn - last_up) + (dnn - last_down);
                    let secs = last_at.elapsed().as_secs_f64().max(0.1);
                    let kbps = ((delta as f64 * 8.0) / secs / 1000.0) as u32;
                    last_up = upn;
                    last_down = dnn;
                    last_at = Instant::now();
                    total += delta;

                    if delta > 0 {
                        let usage = RelayUsage {
                            session,
                            from: String::new(),
                            to: String::new(),
                            bytes: delta,
                            kbps,
                        };
                        // from/to 在 record() 里从 sessions 表补全
                        if let Err(e) = self.record(session, usage).await {
                            log::warn(&format!("结算失败：{e}"));
                        }
                    }
                    if total > MAX_SESSION_BYTES {
                        log::warn(&format!("会话 {session} 超出单次上限，断开"));
                        break;
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(150)) => {
                    if t1.is_finished() && t2.is_finished() {
                        // 连接断了：把最后一段还没结算的流量记上
                        tokio::time::sleep(FLUSH_GRACE).await;
                        let upn = up.load(Ordering::Relaxed);
                        let dnn = down.load(Ordering::Relaxed);
                        let delta = (upn - last_up) + (dnn - last_down);
                        if delta > 0 {
                            let secs = last_at.elapsed().as_secs_f64().max(0.1);
                            let kbps = ((delta as f64 * 8.0) / secs / 1000.0) as u32;
                            let usage = RelayUsage {
                                session,
                                from: String::new(),
                                to: String::new(),
                                bytes: delta,
                                kbps,
                            };
                            if let Err(e) = self.record(session, usage).await {
                                log::warn(&format!("收尾结算失败：{e}"));
                            }
                        }
                        break;
                    }
                }
            }
        }
        t1.abort();
        t2.abort();

        let total_bytes = up.load(Ordering::Relaxed) + down.load(Ordering::Relaxed);
        log::info(&format!("中继会话 {session} 结束，共转发 {:.2} MB", total_bytes as f64 / 1e6));
        Ok(())
    }

    async fn record(&self, session: SessionId, mut usage: RelayUsage) -> Result<(), String> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || {
            // Older signaling nodes can register the session just after pairing. Keep
            // the bounded retry and all SQLite writes off the socket runtime.
            for attempt in 0..3 {
                if let Some((from, to)) = lookup_session(&db, session)? {
                    usage.from = from;
                    usage.to = to;
                    db::charge_relay(&db, &usage)?;
                    return Ok(());
                }
                if attempt < 2 { std::thread::sleep(Duration::from_millis(200)); }
            }
            log::warn(&format!("会话 {session} 尚未登记，跳过本次结算"));
            Ok(())
        }).await.map_err(|e| e.to_string())?
    }
}

/// 从 sessions 表里查会话的双方
fn lookup_session(db: &Db, session: SessionId) -> Result<Option<(String, String)>, String> {
    let conn = db.lock().unwrap();
    use rusqlite::OptionalExtension;
    conn.query_row(
            "SELECT from_id,to_id FROM sessions WHERE sid=?1 ORDER BY id DESC LIMIT 1",
            rusqlite::params![session as i64],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn delayed_session_registration_allows_other_connections_to_run() {
        let db = db::open(std::path::Path::new(":memory:"), false).unwrap();
        db::migrate_settings(&db);
        let relay = Relay::new(Config::from_env(), db.clone());
        let usage = RelayUsage { session: 17, from: String::new(), to: String::new(), bytes: 128, kbps: 1 };
        let register = async {
            tokio::task::yield_now().await;
            db::upsert_device(&db, &crate::model::DeviceHello {
                id: "a".into(), name: "fixture".into(), platform: "test".into(), version: "1".into(),
            }).unwrap();
            db::open_session(&db, 17, "a", "b", "relay");
        };
        let (result, ()) = tokio::join!(biased; relay.record(17, usage), register);
        result.unwrap();
        let bytes: i64 = db.lock().unwrap().query_row(
            "SELECT relayed_bytes FROM sessions WHERE sid=17", [], |row| row.get(0),
        ).unwrap();
        assert_eq!(bytes, 128);
    }
}

/// 双向拷贝，边拷边计数。返回拷贝字节数。
async fn copy_count<R, W>(
    r: &mut R,
    w: &mut W,
    counter: Arc<AtomicU64>,
    speed: Arc<crate::access::SpeedTable>,
    session: SessionId,
    kbps: u32,
) -> u64
where
    R: AsyncReadExt + Unpin,
    W: AsyncWriteExt + Unpin,
{
    let mut buf = vec![0u8; 32 * 1024];
    let mut total = 0u64;
    loop {
        let n = match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };

        // 限速在多读之后、写之前做：读不能停（停了对方发送端会阻塞在 TCP 窗口上），
        // 只能控制写出去的速度。这就是"中继限速"的语义——不改变协议，只改变节奏。
        if kbps > 0 {
            let wait = speed.charge(session, kbps, n);
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }

        if w.write_all(&buf[..n]).await.is_err() {
            break;
        }
        counter.fetch_add(n as u64, Ordering::Relaxed);
        total += n as u64;
    }
    total
}
