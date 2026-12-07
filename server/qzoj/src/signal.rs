//! 信令服务。
//!
//! 职责只有三件：知道谁在线、把两个人的连接意愿撮合起来、分配中继。
//! **它不碰画面也不碰输入**——那些要么走 P2P 直连，要么走中继。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use qzoj_proto::*;

use crate::log;
use crate::db::{self, Db};
use crate::model::DeviceHello;
use crate::net::Framed;
use crate::Config;

/// 心跳超时：客户端每秒发一次，超过这个时间判离线
const RELAY_GRANT_WINDOW: Duration = Duration::from_secs(120);
const IDLE_TIMEOUT: Duration = Duration::from_secs(35);
// 在线路由保存在 peers；管理页面的最后在线时间最多每 30 秒刷盘一次。
const PERSIST_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

pub struct Peer {
    pub tx: mpsc::UnboundedSender<Vec<u8>>,
    pub public: String,
    relay: String,
    pub name: String,
    pub platform: Platform,
    pub last_seen: Mutex<Instant>,
    superseded: tokio::sync::Notify,
}

pub struct Signal {
    peers: Mutex<HashMap<String, Arc<Peer>>>,
    db: Db,
    cfg: Config,
    presence: Option<std::sync::mpsc::SyncSender<Presence>>,
    /// 分配出去的会话。字段留全了但暂时只用来占位，
    /// 后续做"单账号最多 3 路并发"时要用到
    live: Mutex<HashMap<SessionId, LiveSession>>,
    /// 已发起但还没应答的会话：session -> (发起方, 被控方)
    pending: Mutex<HashMap<SessionId, (String, String, Instant)>>,
}

#[allow(dead_code)]
struct LiveSession {
    from: String,
    to: String,
    transport: String,
    started: Instant,
}

enum Presence {
    Online(DeviceHello),
    Heartbeat(String),
    Offline(String),
}

impl Signal {
    pub fn new(db: Db, cfg: Config, background_presence: bool) -> Arc<Self> {
        let presence = if background_presence {
            let (tx, rx) = std::sync::mpsc::sync_channel(1024);
            let database = db.clone();
            std::thread::spawn(move || {
                while let Ok(update) = rx.recv() {
                    match update {
                        Presence::Online(hello) => {
                            if let Err(error) = db::upsert_device(&database, &hello) {
                                log::warn(&format!("设备上线写入失败：{error}"));
                            }
                        }
                        Presence::Heartbeat(id) => db::touch(&database, &id),
                        Presence::Offline(id) => db::set_offline(&database, &id),
                    }
                }
            });
            Some(tx)
        } else { None };
        Arc::new(Self {
            peers: Mutex::new(HashMap::new()),
            db,
            cfg,
            presence,
            live: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
        })
    }

    pub async fn run(self: Arc<Self>) -> Result<(), String> {
        let addr = crate::net::endpoint(&self.cfg.listen_host, self.cfg.signal_port);
        let listener = TcpListener::bind(&addr)
            .await
            .map_err(|e| format!("信令端口 {addr} 绑定失败：{e}"))?;
        log::info(&format!("信令服务监听 {addr}"));

        loop {
            let (sock, peer_addr) = match listener.accept().await {
                Ok(v) => v,
                Err(e) => {
                    log::warn(&format!("accept 失败：{e}"));
                    continue;
                }
            };
            let this = self.clone();
            tokio::spawn(async move {
                if let Err(e) = this.serve(sock, peer_addr).await {
                    log::warn(&format!("连接 {peer_addr} 异常：{e}"));
                }
            });
        }
    }

    async fn serve(self: Arc<Self>, sock: TcpStream, addr: SocketAddr) -> Result<(), String> {
        sock.set_nodelay(true).ok();
        let local = sock.local_addr().map_err(|e| e.to_string())?.ip();
        let relay_host = crate::net::relay_host(local, &self.cfg.public_host, self.cfg.tailnet_relay_host.as_deref());
        let relay = crate::net::endpoint(relay_host, self.cfg.relay_port);
        let mut conn = Framed::new(sock);
        let public = addr.ip().to_canonical().to_string();

        // 第一条消息必须是 Hello
        let (kind, payload) = match conn.read().await? {
            Some(v) => v,
            None => return Ok(()),
        };
        if kind != Kind::Hello {
            let _ = conn.write(Kind::HelloAck, &bincode::serialize(&HelloAck {
                ok: false,
                reason: "首条消息必须是 Hello".into(),
                server_time: db::now(),
                observed: None,
            }).unwrap()).await;
            return Ok(());
        }

        let hello: Hello = decode(&payload)?;
        if hello.id.len() < 6 || !hello.id.chars().all(|c| c.is_ascii_digit()) {
            let _ = conn.write(Kind::HelloAck, &bincode::serialize(&HelloAck {
                ok: false,
                reason: "设备 ID 必须是至少 6 位数字".into(),
                server_time: db::now(),
                observed: None,
            }).unwrap()).await;
            return Ok(());
        }

        let id = hello.id.clone();
        let banned = if self.presence.is_some() {
            let path = self.cfg.db_path.clone();
            let device = id.clone();
            tokio::task::spawn_blocking(move || db::check_banned_read_only(&path, &device))
                .await.map_err(|e| e.to_string())??
        } else {
            db::is_banned(&self.db, &id)
        };
        if banned {
            let ack = HelloAck {
                ok: false,
                reason: "该设备已被停用，请联系客服".into(),
                server_time: db::now(),
                observed: None,
            };
            let _ = conn.write(Kind::HelloAck, &bincode::serialize(&ack).unwrap()).await;
            return Ok(());
        }

        let hello_record = DeviceHello {
            id: id.clone(),
            name: hello.name.clone(),
            platform: hello.platform.label().to_string(),
            version: hello.version.clone(),
        };
        let background_record = if self.presence.is_some() {
            Some(hello_record)
        } else {
            db::upsert_device(&self.db, &hello_record)?;
            None
        };

        // 起写队列
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let peer = Arc::new(Peer {
            tx,
            public: public.clone(),
            relay,
            name: hello.name.clone(),
            platform: hello.platform,
            last_seen: Mutex::new(Instant::now()),
            superseded: tokio::sync::Notify::new(),
        });

        // 同一 ID 重复登录：踢掉旧的
        {
            let mut map = self.peers.lock().unwrap();
            if hello.platform == Platform::Web && map.contains_key(&id) {
                return Err("该设备编号已在线，请刷新网页取得新编号".into());
            }
            if let (Some(queue), Some(record)) = (&self.presence, background_record) {
                queue.try_send(Presence::Online(record)).map_err(|e| e.to_string())?;
            }
            if let Some(old) = map.insert(id.clone(), peer.clone()) {
                let _ = old.tx.send(qzoj_proto::encode(Kind::Bye, &[]));
                old.superseded.notify_one();
            }
        }

        let ack = HelloAck {
            ok: true,
            reason: String::new(),
            server_time: db::now(),
            observed: Some(public.clone()),
        };
        let _ = conn.write(Kind::HelloAck, &bincode::serialize(&ack).unwrap()).await;

        log::debug(&format!(
            "Hello 详情：{} / {} / {:?} / {}",
            hello.id, hello.name, hello.platform, hello.version
        ));
        log::info(&format!(
            "设备上线 {}（{} / {}）来自 {}",
            id, hello.name, hello.platform.label(), public
        ));

        // 写 task：所有对外发送都经过这里，避免多处并发写同一个 socket
        let (mut rd, mut wr) = conn.into_parts_read_write();
        let writer = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            while let Some(bytes) = rx.recv().await {
                if wr.write_all(&bytes).await.is_err() {
                    break;
                }
            }
            let _ = wr.shutdown().await;
        });

        // 读循环
        let this = self.clone();
        let id2 = id.clone();
        let result = tokio::select! {
            biased;
            _ = peer.superseded.notified() => Ok(()),
            result = this.clone().read_loop(&mut rd, &id2) => result,
        };

        // A superseded connection must not mark its replacement offline.
        let removed = {
            let mut map = this.peers.lock().unwrap();
            let current = map.get(&id).is_some_and(|p| Arc::ptr_eq(p, &peer));
            if current {
                map.remove(&id);
                if let Some(queue) = &this.presence {
                    let _ = queue.try_send(Presence::Offline(id.clone()));
                }
            }
            current
        };
        if removed && this.presence.is_none() {
            db::set_offline(&this.db, &id);
        }
        let _ = peer.tx.send(qzoj_proto::encode(Kind::Bye, &[]));
        writer.abort();
        log::info(&format!("设备下线 {id}"));
        result
    }

    async fn read_loop(
        self: Arc<Self>,
        rd: &mut tokio::net::tcp::OwnedReadHalf,
        id: &str,
    ) -> Result<(), String> {
        use tokio::io::AsyncReadExt;
        let mut buf: Vec<u8> = Vec::with_capacity(8192);
        let mut last_beat = Instant::now();
        let mut last_persisted = last_beat;

        loop {
            if last_beat.elapsed() > IDLE_TIMEOUT {
                return Err("心跳超时".into());
            }

            // 用 select 让心跳超时也能及时打断阻塞读
            let mut chunk = [0u8; 16 * 1024];
            let remaining = IDLE_TIMEOUT.saturating_sub(last_beat.elapsed());
            let n = tokio::time::timeout(remaining, rd.read(&mut chunk))
                .await
                .map_err(|_| "读超时".to_string())?
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&chunk[..n]);

            loop {
                let frame = match take_frame(&buf) {
                    Ok(Some(f)) => f,
                    Ok(None) => break,
                    Err(e) => return Err(e),
                };
                let (kind, payload, used) = frame;
                let payload = payload.to_vec();
                buf.drain(..used);

                if kind == Kind::Heartbeat {
                    last_beat = Instant::now();
                    if last_beat.duration_since(last_persisted) >= PERSIST_HEARTBEAT_INTERVAL {
                        if let Some(queue) = &self.presence {
                            let _ = queue.try_send(Presence::Heartbeat(id.to_owned()));
                        } else {
                            db::touch(&self.db, id);
                        }
                        last_persisted = Instant::now();
                    }
                    if let Some(p) = self.peers.lock().unwrap().get(id) {
                        *p.last_seen.lock().unwrap() = Instant::now();
                    }
                    continue;
                }
                last_beat = Instant::now();

                if let Err(e) = self.on_message(id, kind, payload).await {
                    log::warn(&format!("处理 {id} 的 {kind:?} 失败：{e}"));
                }
            }
        }
    }

    async fn on_message(&self, from: &str, kind: Kind, payload: Vec<u8>) -> Result<(), String> {
        match kind {
            Kind::Query => {
                let q: Query = decode(&payload)?;
                let peer = self.peers.lock().unwrap().get(&q.id).cloned();
                let ack = match peer {
                    Some(p) => QueryAck {
                        id: q.id.clone(),
                        online: true,
                        name: p.name.clone(),
                        platform: p.platform,
                    },
                    None => QueryAck {
                        id: q.id.clone(),
                        online: false,
                        name: String::new(),
                        platform: Platform::Unknown,
                    },
                };
                self.send_to(from, Kind::QueryAck, &ack);
            }

            Kind::Connect => {
                let req: ConnectReq = decode(&payload)?;
                self.handle_connect(from, req)?;
            }

            Kind::Answer => {
                let ans: Answer = decode(&payload)?;
                self.handle_answer(from, ans)?;
            }

            Kind::RelayRequest => {
                let req: RelayRequest = decode(&payload)?;
                self.grant_relay(from, req)?;
            }

            Kind::DataPortQuery => {
                // 把"你的数据端口是多少"转发给目标本人，由他自己答
                let q: DataPortQuery = decode(&payload)?;
                let q2 = DataPortQuery { id: from.to_string() };
                self.send_to(&q.id, Kind::DataPortQuery, &q2);
            }

            Kind::DataPortAck => {
                // 原样转回问的人
                let ack: DataPortAck = decode(&payload)?;
                self.send_to(&ack.id, Kind::DataPortAck, &ack);
            }

            Kind::Bye => {
                let _ = self.peers.lock().unwrap().get(from);
            }

            other => {
                return Err(format!("信令通道不接受 {other:?}"));
            }
        }
        Ok(())
    }

    fn handle_connect(&self, from: &str, req: ConnectReq) -> Result<(), String> {
        if req.target == from {
            let back = AnswerBack {
                session: req.session,
                accept: false,
                reason: "不能连接本机".into(),
                peer_name: String::new(),
                peer_platform: Platform::Unknown,
                candidates: vec![],
            };
            self.send_to(from, Kind::AnswerBack, &back);
            return Ok(());
        }

        let target = self.peers.lock().unwrap().get(&req.target).cloned();
        let Some(target) = target else {
            let back = AnswerBack {
                session: req.session,
                accept: false,
                reason: "对方不在线".into(),
                peer_name: String::new(),
                peer_platform: Platform::Unknown,
                candidates: vec![],
            };
            self.send_to(from, Kind::AnswerBack, &back);
            return Ok(());
        };

        let source = self.peers.lock().unwrap().get(from).cloned()
            .ok_or_else(|| "连接发起方已离线".to_string())?;
        let from_public = Some(source.public.clone());

        // 记下谁发起的，应答时要用
        {
            let mut pending = self.pending.lock().unwrap();
            pending.retain(|_, (_, _, at)| at.elapsed() < RELAY_GRANT_WINDOW);
            if pending.contains_key(&req.session) || self.live.lock().unwrap().contains_key(&req.session) {
                return Err("会话编号已使用".into());
            }
            pending.insert(req.session, (from.to_string(), req.target.clone(), Instant::now()));
        }

        // 排查"连不上"时最需要这一行。只打长度不打内容——密码不能进日志。
        log::debug(&format!(
            "  Connect 详情：{} -> {}，密码 {} 字节，ask_confirm={}",
            from,
            req.target,
            req.pwd.chars().count(),
            req.ask_confirm
        ));

        let incoming = Incoming {
            session: req.session,
            from: from.to_string(),
            from_name: source.name.clone(),
            from_platform: source.platform,
            ask_confirm: req.ask_confirm || source.platform == Platform::Web,
            peer_public: from_public,
            // 密码只在两端之间传递，服务端不落库、不打日志
            pwd: req.pwd,
        };
        let _ = target.tx.send(qzoj_proto::encode_msg(Kind::Incoming, &incoming));
        log::info(&format!("撮合会话 {}：{} -> {}", req.session, from, req.target));
        Ok(())
    }

    fn handle_answer(&self, from: &str, ans: Answer) -> Result<(), String> {
        let pair = {
            let mut pending = self.pending.lock().unwrap();
            if pending.get(&ans.session).is_some_and(|(_, target, _)| target != from) {
                return Err(format!("会话 {} 的应答方不符", ans.session));
            }
            pending.remove(&ans.session)
        };
        // 密码对不对由被控端判定，服务器只负责如实转告发起方
        let pwd_ok = ans.pwd_ok;
        let reject_reason = ans.reason.clone();
        let (initiator, callee) = match pair {
            Some((caller, target, at)) if at.elapsed() < RELAY_GRANT_WINDOW => (caller, target),
            _ => return Err(format!("会话 {} 不在等待应答状态", ans.session)),
        };
        if callee != from {
            return Err(format!("会话 {} 的应答方不符", ans.session));
        }

        let (peer, from_name, from_platform, public) = {
            let peers = self.peers.lock().unwrap();
            let Some(init) = peers.get(&initiator) else {
                log::warn(&format!("会话 {} 的发起方 {initiator} 已离线", ans.session));
                return Ok(());
            };
            let callee_peer = peers.get(from);
            (
                init.clone(),
                callee_peer.map(|p| p.name.clone()).unwrap_or_default(),
                callee_peer.map(|p| p.platform).unwrap_or(Platform::Unknown),
                callee_peer.map(|p| p.public.clone()),
            )
        };

        let mut candidates = Vec::new();
        if let Some(p) = public {
            candidates.push(Candidate {
                addr: crate::net::endpoint(&p, self.cfg.data_port),
                source: CandSource::Public,
            });
        }

        // 密码不对等同于拒绝，但要给出准确原因，别让发起方以为对方点了拒绝
        let accept = ans.accept && pwd_ok && reject_reason.is_empty();
        let reason = if ans.accept && !pwd_ok {
            "密码不正确".to_string()
        } else {
            reject_reason
        };

        let back = AnswerBack {
            session: ans.session,
            accept,
            reason,
            peer_name: from_name,
            peer_platform: from_platform,
            candidates: if accept { candidates } else { Vec::new() },
        };
        if accept {
            let mut live = self.live.lock().unwrap();
            live.retain(|_, session| session.started.elapsed() < RELAY_GRANT_WINDOW);
            live.insert(
                ans.session,
                LiveSession {
                    from: initiator.clone(),
                    to: from.to_string(),
                    transport: "pending".into(),
                    started: Instant::now(),
                },
            );
            drop(live);
            db::open_session(&self.db, ans.session, &initiator, from, "p2p");
            if !pwd_ok {
                log::warn(&format!("会话 {} 密码校验未通过，已拒绝", ans.session));
            }
        } else if ans.accept && !pwd_ok {
            log::warn(&format!("会话 {} 密码不正确，已通知发起方", ans.session));
        }
        let _ = peer.tx.send(qzoj_proto::encode_msg(Kind::AnswerBack, &back));
        Ok(())
    }

    fn grant_relay(&self, from: &str, req: RelayRequest) -> Result<(), String> {
        let allowed = self.live.lock().unwrap().get(&req.session).is_some_and(|session| {
            session.from == from && session.to == req.target && session.started.elapsed() < RELAY_GRANT_WINDOW
        });
        if !allowed {
            let rejected = RelayGrant { session: req.session, ok: false,
                reason: "中继请求缺少有效的已同意会话，请重新连接".into(),
                relay: String::new(), token: String::new(), as_host: false };
            self.send_to(from, Kind::RelayGrant, &rejected);
            return Ok(());
        }
        let token = crate::make_relay_token(&self.cfg.secret, req.session);
        let peers = self.peers.lock().unwrap();
        for (id, as_host) in [(from, false), (req.target.as_str(), true)] {
            if let Some(peer) = peers.get(id) {
                let grant = RelayGrant {
                    session: req.session, ok: true, reason: String::new(),
                    relay: peer.relay.clone(), token: token.clone(), as_host,
                };
                let _ = peer.tx.send(qzoj_proto::encode_msg(Kind::RelayGrant, &grant));
            }
        }
        drop(peers);
        log::info(&format!(
            "为会话 {} 分配中继：主控 {from} + 被控 {}",
            req.session, req.target
        ));
        Ok(())
    }

    fn send_to<T: serde::Serialize>(&self, id: &str, kind: Kind, msg: &T) {
        if let Some(p) = self.peers.lock().unwrap().get(id) {
            let _ = p.tx.send(qzoj_proto::encode_msg(kind, msg));
        }
    }

}

#[cfg(test)]
mod reconnect_tests {
    use super::*;

    #[tokio::test]
    async fn reconnect_supersedes_old_reader_and_keeps_replacement_online() {
        let db = db::open(std::path::Path::new(":memory:"), false).unwrap();
        let signal = Signal::new(db.clone(), Config::from_env(), false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let connect = || async {
            let stream = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let (incoming, addr) = listener.accept().await.unwrap();
            let task = tokio::spawn(signal.clone().serve(incoming, addr));
            let mut client = Framed::new(stream);
            let hello = Hello { id: "123456789".into(), name: "desktop".into(), platform: Platform::Windows, version: "test".into() };
            client.write(Kind::Hello, &serialize(&hello)).await.unwrap();
            let (kind, bytes) = client.read().await.unwrap().unwrap();
            assert_eq!(kind, Kind::HelloAck);
            assert!(decode::<HelloAck>(&bytes).unwrap().ok);
            (client, task)
        };
        let (_previous, old_task) = connect().await;
        let (mut current, current_task) = connect().await;
        tokio::time::timeout(Duration::from_secs(2), old_task).await.unwrap().unwrap().unwrap();
        current.write(Kind::Query, &serialize(&Query { id: "123456789".into() })).await.unwrap();
        let (kind, bytes) = current.read().await.unwrap().unwrap();
        assert_eq!(kind, Kind::QueryAck);
        assert!(decode::<QueryAck>(&bytes).unwrap().online);
        let online: bool = db.lock().unwrap().query_row("SELECT online FROM devices WHERE id='123456789'", [], |r| r.get(0)).unwrap();
        assert!(online);
        drop(current);
        current_task.await.unwrap().unwrap();
    }
}

/// 把 `Framed` 拆成读写两半（写侧由独立 task 持有）
impl Framed {
    pub fn into_parts_read_write(
        self,
    ) -> (
        tokio::net::tcp::OwnedReadHalf,
        tokio::net::tcp::OwnedWriteHalf,
    ) {
        let (r, w, _) = self.into_parts();
        (r, w)
    }
}
