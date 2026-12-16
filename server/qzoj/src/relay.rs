//! 中继服务。
//!
//! 同一个会话的双方通过令牌验证后配对，再双向转发。
//! 转发期间定期记录字节数和码率，连接关闭后补记剩余用量。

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
/// 用量记录周期。
const USAGE_INTERVAL: Duration = Duration::from_secs(2);
/// 关闭前补记用量的宽限时间。
const FLUSH_GRACE: Duration = Duration::from_millis(600);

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
            .map_err(|e| crate::net::bind_error("中继端口", &addr, self.cfg.relay_port, "QZOJ_RELAY_PORT", &e))?;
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
            log::info(&format!("中继会话 {} 接通：{} <-> {}", req.session, from, waiting_from));
            self.pipe(req.session, conn.into_stream(), waiting.into_stream()).await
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
    ) -> Result<(), String> {
        let (ar, aw) = a.into_split();
        let (br, bw) = b.into_split();

        let up = Arc::new(AtomicU64::new(0)); // a -> b
        let down = Arc::new(AtomicU64::new(0)); // b -> a

        let u2 = up.clone();
        let t1 = tokio::spawn(async move {
            let (mut ar, mut bw) = (ar, bw);
            copy_count(&mut ar, &mut bw, &u2).await;
            let _ = bw.shutdown().await;
        });
        let d2 = down.clone();
        let t2 = tokio::spawn(async move {
            let (mut br, mut aw) = (br, aw);
            copy_count(&mut br, &mut aw, &d2).await;
            let _ = aw.shutdown().await;
        });

        let mut last_up = 0u64;
        let mut last_down = 0u64;
        let mut last_at = Instant::now();

        // 用量记录循环。
        // 注意：`select!` 每次迭代都会重建 future，`sleep` 也是，
        // 所以用一个独立的 `interval` 才能保证准点触发。
        let mut ticker = tokio::time::interval(USAGE_INTERVAL);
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

                    if delta > 0 {
                        if let Err(e) = self.record(session, delta, kbps).await {
                            log::warn(&format!("记录中继用量失败：{e}"));
                        }
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(150)) => {
                    if t1.is_finished() && t2.is_finished() {
                        // 连接关闭后补记最后一段流量
                        tokio::time::sleep(FLUSH_GRACE).await;
                        let upn = up.load(Ordering::Relaxed);
                        let dnn = down.load(Ordering::Relaxed);
                        let delta = (upn - last_up) + (dnn - last_down);
                        if delta > 0 {
                            let secs = last_at.elapsed().as_secs_f64().max(0.1);
                            let kbps = ((delta as f64 * 8.0) / secs / 1000.0) as u32;
                            if let Err(e) = self.record(session, delta, kbps).await {
                                log::warn(&format!("补记中继用量失败：{e}"));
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

    async fn record(&self, session: SessionId, bytes: u64, kbps: u32) -> Result<(), String> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || {
            // Older signaling nodes can register the session just after pairing.
            for attempt in 0..3 {
                if db::record_relay_usage(&db, session, bytes, kbps)? {
                    return Ok(());
                }
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
            log::warn(&format!("会话 {session} 尚未登记，跳过本次用量记录"));
            Ok(())
        }).await.map_err(|e| e.to_string())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn built_in_relay_ignores_legacy_speed_and_quota_and_records_usage() {
        let db = db::open(std::path::Path::new(":memory:"), false).unwrap();
        db::migrate_settings(&db);
        db::set_setting(&db, "speed_kbps", "1");
        db::set_setting(&db, "unlimited", "0");
        db::upsert_device(&db, &crate::model::DeviceHello {
            id: "caller".into(),
            name: "quota fixture".into(),
            platform: "test".into(),
            version: "1".into(),
        }).unwrap();
        let expired_usage = TRIAL_QUOTA_BYTES + 42;
        {
            let conn = db.lock().unwrap();
            conn.execute(
                "UPDATE quotas SET used_bytes=?1, paid_bytes=0, unlimited=0 WHERE device_id='caller'",
                [expired_usage as i64],
            ).unwrap();
            conn.execute(
                "INSERT INTO relay_log(sid,bytes,kbps,billable,at) VALUES(16,9,20000,1,?1)",
                [db::now()],
            ).unwrap();
        }
        let session = 17;
        db::open_session(&db, session, "caller", "host", "relay");

        let config = Config::from_env();
        let token = crate::make_relay_token(&config.secret, session);
        let relay = Relay::new(config, db.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(relay.serve(listener));
        let chunk = vec![0x3a; 16 * 1024];
        let transferred = (chunk.len() * 2) as u64;

        // A 1 kbps legacy bucket would need over two minutes for the first chunk.
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut host = Framed::new(TcpStream::connect(addr).await.unwrap());
            host.write(Kind::RelayAuth, &serialize(&RelayAuthReq {
                session,
                token: token.clone(),
                initiator: false,
            })).await.unwrap();
            let waiting = read_auth_ack(&mut host).await;
            assert!(waiting.ok && waiting.waiting);

            let mut caller = Framed::new(TcpStream::connect(addr).await.unwrap());
            caller.write(Kind::RelayAuth, &serialize(&RelayAuthReq {
                session,
                token,
                initiator: true,
            })).await.unwrap();
            for peer in [&mut caller, &mut host] {
                let ready = read_auth_ack(peer).await;
                assert!(ready.ok && !ready.waiting);
            }

            let mut caller = caller.into_stream();
            let mut host = host.into_stream();
            let mut received = vec![0; chunk.len()];
            caller.write_all(&chunk).await.unwrap();
            host.read_exact(&mut received).await.unwrap();
            assert_eq!(received, chunk);
            host.write_all(&chunk).await.unwrap();
            caller.read_exact(&mut received).await.unwrap();
            assert_eq!(received, chunk);
        }).await.unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while db::stats(&db).relay_bytes_today < transferred + 9 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }).await.unwrap();
        server.abort();

        let usage = db::client_quota(&db, "caller").unwrap();
        assert!(usage.unlimited && !usage.over);
        assert_eq!(usage.total_left, 0);
        assert_eq!(usage.trial_used, expired_usage);
        let unknown = db::client_quota(&db, "new-device").unwrap();
        assert!(unknown.unlimited && !unknown.over);
        assert_eq!(db::stats(&db).relay_bytes_today, transferred + 9);
        assert_eq!(db::hourly_relay(&db).iter().map(|(_, bytes)| bytes).sum::<u64>(), transferred + 9);
        let conn = db.lock().unwrap();
        let session_bytes: u64 = conn.query_row(
            "SELECT relayed_bytes FROM sessions WHERE sid=17", [], |row| row.get(0),
        ).unwrap();
        let billable: u64 = conn.query_row(
            "SELECT SUM(bytes) FROM relay_log WHERE billable=1", [], |row| row.get(0),
        ).unwrap();
        assert_eq!(session_bytes, transferred);
        assert_eq!(billable, 9);
    }

    async fn read_auth_ack(peer: &mut Framed) -> RelayAuthAck {
        let (kind, payload) = peer.read().await.unwrap().unwrap();
        assert_eq!(kind, Kind::RelayAuth);
        decode(&payload).unwrap()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn delayed_session_registration_allows_other_connections_to_run() {
        let db = db::open(std::path::Path::new(":memory:"), false).unwrap();
        db::migrate_settings(&db);
        let relay = Relay::new(Config::from_env(), db.clone());
        let register = async {
            tokio::task::yield_now().await;
            db::upsert_device(&db, &crate::model::DeviceHello {
                id: "a".into(), name: "fixture".into(), platform: "test".into(), version: "1".into(),
            }).unwrap();
            db::open_session(&db, 17, "a", "b", "relay");
        };
        let (result, ()) = tokio::join!(biased; relay.record(17, 128, 1), register);
        result.unwrap();
        let bytes: i64 = db.lock().unwrap().query_row(
            "SELECT relayed_bytes FROM sessions WHERE sid=17", [], |row| row.get(0),
        ).unwrap();
        assert_eq!(bytes, 128);
    }
}

/// 转发一个方向的数据，对实际写出的字节计数。
async fn copy_count<R, W>(r: &mut R, w: &mut W, counter: &AtomicU64)
where
    R: AsyncReadExt + Unpin,
    W: AsyncWriteExt + Unpin,
{
    let mut buf = vec![0u8; 32 * 1024];
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let mut pending = &buf[..n];
        while !pending.is_empty() {
            match w.write(pending).await {
                Ok(0) | Err(_) => return,
                Ok(written) => {
                    counter.fetch_add(written as u64, Ordering::Relaxed);
                    pending = &pending[written..];
                }
            }
        }
    }
}
