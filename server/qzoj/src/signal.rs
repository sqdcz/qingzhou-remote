//! 信令服务。
//!
//! 职责只有三件：知道谁在线、把两个人的连接意愿撮合起来、分配中继。
//! **它不碰画面也不碰输入**——那些要么走 P2P 直连，要么走中继。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use qzoj_proto::*;

use crate::{community, log};
use crate::db::{self, Db};
use crate::model::DeviceHello;
use crate::net::Framed;
use crate::Config;

/// 心跳超时：客户端每秒发一次，超过这个时间判离线
const RELAY_GRANT_WINDOW: Duration = Duration::from_secs(120);
const RELAY_PROBE_WINDOW: Duration = Duration::from_millis(1500);
const RELAY_ADMISSION_WINDOW: Duration = Duration::from_secs(1);
const RELAY_ADMISSION_TIMEOUT: Duration = Duration::from_millis(500);
const IDLE_TIMEOUT: Duration = Duration::from_secs(35);
// 在线路由保存在 peers；管理页面的最后在线时间最多每 30 秒刷盘一次。
const PERSIST_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

pub struct Peer {
    id: String,
    pub tx: mpsc::UnboundedSender<Vec<u8>>,
    pub public: String,
    relay: String,
    supports_relay_probe: bool,
    pub name: String,
    pub platform: Platform,
    pub last_seen: Mutex<Instant>,
    superseded: tokio::sync::Notify,
}

pub struct Signal {
    peers: Mutex<HashMap<String, Arc<Peer>>>,
    db: Db,
    cfg: Config,
    community_relays: Vec<community::Candidate>,
    next_community_relay: AtomicUsize,
    presence: Option<std::sync::mpsc::SyncSender<Presence>>,
    /// 分配出去的会话。字段留全了但暂时只用来占位，
    /// 后续做"单账号最多 3 路并发"时要用到
    live: Mutex<HashMap<SessionId, LiveSession>>,
    /// 已发起但还没应答的会话：session -> (发起方, 被控方)
    pending: Mutex<HashMap<SessionId, (Arc<Peer>, Arc<Peer>, Instant)>>,
}

#[allow(dead_code)]
struct LiveSession {
    from: String,
    to: String,
    peers: [Arc<Peer>; 2],
    resumed: bool,
    transport: String,
    started: Instant,
    survey: Option<Arc<RelaySurvey>>,
}

struct RelaySurvey {
    peers: [Arc<Peer>; 2],
    offered: Vec<usize>,
    deadline: tokio::time::Instant,
    progress: Mutex<SurveyProgress>,
    changed: tokio::sync::Notify,
}

#[derive(Default)]
struct SurveyProgress {
    results: [Option<HashMap<String, u32>>; 2],
    routing: bool,
}

impl RelaySurvey {
    fn new(initiator: Arc<Peer>, host: Arc<Peer>, offered: Vec<usize>) -> Self {
        Self {
            peers: [initiator, host],
            offered,
            deadline: tokio::time::Instant::now() + RELAY_PROBE_WINDOW,
            progress: Mutex::new(SurveyProgress::default()),
            changed: tokio::sync::Notify::new(),
        }
    }

    fn report(&self, peer: &Arc<Peer>, report: RelayProbeReport, candidates: &[community::Candidate]) {
        if tokio::time::Instant::now() >= self.deadline || report.results.len() > MAX_RELAY_PROBE_CANDIDATES {
            return;
        }
        let Some(index) = self.peers.iter().position(|p| Arc::ptr_eq(p, peer)) else { return; };
        let mut progress = self.progress.lock().unwrap();
        if progress.results[index].is_some() { return; }
        let mut usable = HashMap::new();
        for result in report.results {
            if result.rtt_ms <= RELAY_PROBE_WINDOW.as_millis() as u32
                && self.offered.iter().any(|&index| candidates[index].offer.id == result.id) {
                usable.entry(result.id).or_insert(result.rtt_ms);
            }
        }
        progress.results[index] = Some(usable);
        self.changed.notify_one();
    }

    fn start_routing(&self) -> bool {
        let mut progress = self.progress.lock().unwrap();
        !std::mem::replace(&mut progress.routing, true)
    }

    async fn ranked<'a>(&self, relays: &'a [community::Candidate]) -> Vec<&'a community::Candidate> {
        loop {
            {
                let progress = self.progress.lock().unwrap();
                match &progress.results {
                    [Some(initiator), Some(host)] => {
                        let mut ranked: Vec<_> = self.offered.iter().map(|&index| &relays[index]).filter_map(|relay| {
                            let a = *initiator.get(&relay.offer.id)?;
                            let b = *host.get(&relay.offer.id)?;
                            Some((a.max(b), a + b, relay))
                        }).collect();
                        ranked.sort_by(|a, b| (a.0, a.1, &a.2.offer.id).cmp(&(b.0, b.1, &b.2.offer.id)));
                        return ranked.into_iter().map(|(_, _, relay)| relay).collect();
                    }
                    [Some(results), None] | [None, Some(results)] if results.is_empty() => return Vec::new(),
                    _ => {}
                }
            }
            if tokio::time::timeout_at(self.deadline, self.changed.notified()).await.is_err() {
                return Vec::new();
            }
        }
    }
}

enum Presence {
    Online(DeviceHello),
    Heartbeat(String),
    Offline(String),
}

impl Signal {
    pub fn new(db: Db, cfg: Config, background_presence: bool) -> Arc<Self> {
        Self::with_community_relays(db, cfg, background_presence, Vec::new())
    }

    pub(crate) fn with_community_relays(
        db: Db, cfg: Config, background_presence: bool, community_relays: Vec<community::Candidate>,
    ) -> Arc<Self> {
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
            community_relays,
            next_community_relay: AtomicUsize::new(0),
            presence,
            live: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
        })
    }

    pub async fn run(self: Arc<Self>) -> Result<(), String> {
        let addr = crate::net::endpoint(&self.cfg.listen_host, self.cfg.signal_port);
        let listener = TcpListener::bind(&addr)
            .await
            .map_err(|e| crate::net::bind_error("信令端口", &addr, self.cfg.signal_port, "QZOJ_SIGNAL_PORT", &e))?;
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
            id: id.clone(),
            tx,
            public: public.clone(),
            relay,
            supports_relay_probe: hello.platform != Platform::Web
                && !self.community_relays.is_empty() && hello_supports_relay_probe(&hello, &payload),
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
            result = this.clone().read_loop(&mut rd, &id2, &peer) => result,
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
        this.pending.lock().unwrap().retain(|_, (a, b, _)| !Arc::ptr_eq(a, &peer) && !Arc::ptr_eq(b, &peer));
        this.live.lock().unwrap().retain(|_, s| !s.peers.iter().any(|p| Arc::ptr_eq(p, &peer)));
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
        peer: &Arc<Peer>,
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

                if let Err(e) = self.on_message(id, peer, kind, payload).await {
                    log::warn(&format!("处理 {id} 的 {kind:?} 失败：{e}"));
                }
            }
        }
    }

    async fn on_message(self: &Arc<Self>, from: &str, peer: &Arc<Peer>, kind: Kind, payload: Vec<u8>) -> Result<(), String> {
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
                self.handle_connect(from, peer, req)?;
            }

            Kind::Answer => {
                let ans: Answer = decode(&payload)?;
                self.handle_answer(from, peer, ans)?;
            }

            Kind::ResumeRelayRequest | Kind::PinnedRelayRequest => {
                let req: PinnedRelayRequest = decode(&payload)?;
                self.pinned_relay(from, peer, req, kind == Kind::ResumeRelayRequest).await;
            }
            Kind::RelayRequest => {
                if let Ok(preferred) = decode::<PinnedRelayRequest>(&payload) {
                    self.pinned_relay(from, peer, preferred, false).await;
                } else {
                    let req: RelayRequest = decode(&payload)?;
                    self.grant_relay(from, peer, req);
                }
            }

            Kind::RelayProbeReport if payload.len() <= 2048 && peer.supports_relay_probe => {
                let report: RelayProbeReport = decode(&payload)?;
                let survey = self.live.lock().unwrap().get(&report.session).and_then(|s| s.survey.clone());
                if let Some(survey) = survey {
                    survey.report(peer, report, &self.community_relays);
                }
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

    fn handle_connect(&self, from: &str, original: &Arc<Peer>, req: ConnectReq) -> Result<(), String> {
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

        let source = self.peers.lock().unwrap().get(from).filter(|p| Arc::ptr_eq(p, original)).cloned()
            .ok_or_else(|| "连接发起方已离线".to_string())?;
        let from_public = Some(source.public.clone());

        // 记下谁发起的，应答时要用
        {
            let mut pending = self.pending.lock().unwrap();
            pending.retain(|_, (_, _, at)| at.elapsed() < RELAY_GRANT_WINDOW);
            if pending.contains_key(&req.session) || self.live.lock().unwrap().contains_key(&req.session) {
                return Err("会话编号已使用".into());
            }
            pending.insert(req.session, (source.clone(), target.clone(), Instant::now()));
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

    fn handle_answer(&self, from: &str, original: &Arc<Peer>, ans: Answer) -> Result<(), String> {
        let pair = {
            let mut pending = self.pending.lock().unwrap();
            let peers = self.peers.lock().unwrap();
            if pending.get(&ans.session).is_some_and(|(_, target, _)| !Arc::ptr_eq(original, target) || !peers.get(from).is_some_and(|p| Arc::ptr_eq(p, target))) {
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
        let initiator_peer = initiator;
        let initiator = initiator_peer.id.clone();
        if callee.id != from {
            return Err(format!("会话 {} 的应答方不符", ans.session));
        }

        let (peer, host, from_name, from_platform, public) = {
            let peers = self.peers.lock().unwrap();
            let Some(init) = peers.get(&initiator).filter(|p| Arc::ptr_eq(p, &initiator_peer)) else {
                log::warn(&format!("会话 {} 的发起方 {initiator} 已离线", ans.session));
                return Ok(());
            };
            let callee_peer = peers.get(from).filter(|p| Arc::ptr_eq(p, &callee));
            (
                init.clone(),
                callee_peer.cloned(),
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
        let Some(host) = host else { return Ok(()) };
        let survey = Some(host.clone()).filter(|host| accept && host.supports_relay_probe && peer.supports_relay_probe)
            .map(|host| Arc::new(RelaySurvey::new(peer.clone(), host, self.relay_probe_sample())));
        if accept {
            let mut live = self.live.lock().unwrap();
            live.retain(|_, s| s.from != initiator || s.to != from);
            live.insert(
                ans.session,
                LiveSession {
                    from: initiator.clone(),
                    to: from.to_string(),
                    peers: [peer.clone(), host],
                    resumed: false,
                    transport: "pending".into(),
                    started: Instant::now(),
                    survey: survey.clone(),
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
        if let Some(survey) = survey {
            let candidates = survey.offered.iter().map(|&index| self.community_relays[index].offer.clone()).collect();
            let offer = encode_msg(Kind::RelayProbeOffer, &RelayProbeOffer { session: ans.session, candidates });
            for peer in &survey.peers {
                let _ = peer.tx.send(offer.clone());
            }
        }
        Ok(())
    }

    fn relay_probe_sample(&self) -> Vec<usize> {
        let count = self.community_relays.len();
        if count <= MAX_RELAY_PROBE_CANDIDATES {
            return (0..count).collect();
        }
        let start = self.next_community_relay.fetch_add(MAX_RELAY_PROBE_CANDIDATES, Ordering::Relaxed) % count;
        (start..start + MAX_RELAY_PROBE_CANDIDATES).map(|index| index % count).collect()
    }

    async fn pinned_relay(&self, from: &str, caller: &Arc<Peer>, req: PinnedRelayRequest, resume: bool) {
        let host = self.live.lock().unwrap().get_mut(&req.session).filter(|s|
            s.from == from && s.to == req.target && Arc::ptr_eq(caller, &s.peers[0]) && !s.resumed
                && (resume || s.started.elapsed() < RELAY_GRANT_WINDOW)).map(|s| {
                    s.resumed = resume;
                    s.peers[1].clone()
                });
        let Some(host) = host else { Self::reject_relay(caller, req.session); return };
        let (pair_id, context) = if resume {
            let nonce = qzoj_proto::crypto::random_secret();
            (u64::from_be_bytes(nonce[..8].try_into().unwrap()), format!("resume-v1:{}", hex::encode(nonce)))
        } else { (req.session, String::new()) };
        let same_endpoint = |addr: &str| qzoj_proto::endpoint::parse(addr, None)
            .zip(qzoj_proto::endpoint::parse(&req.relay, None))
            .is_some_and(|((a, x), (b, y))| x == y && a.eq_ignore_ascii_case(&b));
        let tokens = if (resume && req.relay.is_empty()) || same_endpoint(&caller.relay) {
            let token = crate::make_relay_token(&self.cfg.secret, pair_id);
            Some((host.relay.clone(), [token.clone(), token]))
        } else if let Some(relay) = self.community_relays.iter().find(|r| same_endpoint(&r.offer.addr)) {
            tokio::time::timeout(RELAY_ADMISSION_TIMEOUT, relay.reserve(pair_id)).await.ok().flatten()
                .map(|tokens| (relay.offer.addr.clone(), tokens))
        } else { None };
        let peers = self.peers.lock().unwrap();
        if !peers.get(from).is_some_and(|p| Arc::ptr_eq(p, caller)) || !peers.get(&req.target).is_some_and(|p| Arc::ptr_eq(p, &host)) {
            Self::reject_relay(caller, req.session);
        } else if let Some((host_addr, [a,b])) = tokens {
            let caller_addr = if req.relay.is_empty() { &caller.relay } else { &req.relay };
            for (peer, addr, token, as_host) in [(caller, caller_addr, a, false), (&host, &host_addr, b, true)] {
                let grant = RelayGrant {session:req.session, ok:true, reason:context.clone(), relay:addr.clone(), token, as_host};
                let _ = peer.tx.send(encode_msg(Kind::RelayGrant, &grant));
            }
        } else {
            let grant = RelayGrant {session:req.session, ok:false, reason:"指定中继未登记或拒绝配对".into(), relay:String::new(), token:String::new(), as_host:false};
            let _ = caller.tx.send(encode_msg(Kind::RelayGrant, &grant));
        }
    }

    fn grant_relay(self: &Arc<Self>, from: &str, peer: &Arc<Peer>, req: RelayRequest) {
        let survey = {
            let live = self.live.lock().unwrap();
            live.get(&req.session).filter(|session| {
                session.from == from && session.to == req.target && session.started.elapsed() < RELAY_GRANT_WINDOW
                    && !session.resumed && Arc::ptr_eq(peer, &session.peers[0])
            }).map(|session| (session.survey.clone(), session.peers[1].clone(), session.started.elapsed()))
        };
        // This includes signaling and scheduling, not just TCP connection time.
        if let Some((_, _, elapsed)) = &survey {
            log::debug(&format!("会话 {} 从接受到请求中继 {} ms", req.session, elapsed.as_millis()));
        }
        match survey {
            Some((Some(survey), _, _)) if Arc::ptr_eq(peer, &survey.peers[0]) => {
                if survey.start_routing() {
                    let signal = self.clone();
                    let from = from.to_owned();
                    tokio::spawn(async move { signal.route_relay(from, req, survey).await });
                }
            }
            Some((None, host_peer, _)) => {
                let peers = self.peers.lock().unwrap();
                if !peers.get(from).is_some_and(|p| Arc::ptr_eq(p, peer)) || !peers.get(&req.target).is_some_and(|p| Arc::ptr_eq(p, &host_peer)) { Self::reject_relay(peer, req.session); return; }
                let token = crate::make_relay_token(&self.cfg.secret, req.session);
                for (id, host) in [(from, false), (req.target.as_str(), true)] {
                    if let Some(peer) = peers.get(id) {
                        Self::send_relay_grant(peer, req.session, &peer.relay, token.clone(), host);
                    }
                }
                log::info(&format!("为会话 {} 分配原中继", req.session));
            }
            _ => Self::reject_relay(peer, req.session),
        }
    }

    async fn route_relay(&self, from: String, req: RelayRequest, survey: Arc<RelaySurvey>) {
        let ranked = survey.ranked(&self.community_relays).await;
        let deadline = tokio::time::Instant::now() + RELAY_ADMISSION_WINDOW;
        let mut chosen = None;
        for candidate in ranked {
            let now = tokio::time::Instant::now();
            if now >= deadline { break; }
            let attempt_deadline = (now + RELAY_ADMISSION_TIMEOUT).min(deadline);
            if let Ok(Some(tokens)) = tokio::time::timeout_at(attempt_deadline, candidate.reserve(req.session)).await {
                chosen = Some((candidate, tokens));
                break;
            }
        }

        let peers = self.peers.lock().unwrap();
        let [initiator, host] = &survey.peers;
        if !peers.get(&from).is_some_and(|peer| Arc::ptr_eq(peer, initiator))
            || !peers.get(&req.target).is_some_and(|peer| Arc::ptr_eq(peer, host)) {
            Self::reject_relay(initiator, req.session);
            return;
        }
        if let Some((relay, [caller_token, host_token])) = chosen {
            Self::send_relay_grant(initiator, req.session, &relay.offer.addr, caller_token, false);
            Self::send_relay_grant(host, req.session, &relay.offer.addr, host_token, true);
            log::info(&format!("为会话 {} 分配社区中继 {}", req.session, relay.offer.id));
        } else {
            let token = crate::make_relay_token(&self.cfg.secret, req.session);
            Self::send_relay_grant(initiator, req.session, &initiator.relay, token.clone(), false);
            Self::send_relay_grant(host, req.session, &host.relay, token, true);
            log::info(&format!("为会话 {} 分配原中继", req.session));
        }
    }

    fn send_relay_grant(peer: &Peer, session: SessionId, addr: &str, token: String, as_host: bool) {
        let grant = RelayGrant {
            session, ok: true, reason: String::new(), relay: addr.to_owned(), token, as_host,
        };
        let _ = peer.tx.send(encode_msg(Kind::RelayGrant, &grant));
    }

    fn reject_relay(peer: &Peer, session: SessionId) {
        let rejected = RelayGrant {
            session, ok: false, reason: "中继请求缺少有效的已同意会话，请重新连接".into(),
            relay: String::new(), token: String::new(), as_host: false,
        };
        let _ = peer.tx.send(encode_msg(Kind::RelayGrant, &rejected));
    }
    fn send_to<T: serde::Serialize>(&self, id: &str, kind: Kind, msg: &T) {
        if let Some(p) = self.peers.lock().unwrap().get(id) {
            let _ = p.tx.send(qzoj_proto::encode_msg(kind, msg));
        }
    }

}

#[cfg(test)]
#[path = "signal_relay_tests.rs"]
mod community_route_tests;

#[cfg(test)]
mod reconnect_tests {
    use super::*;

    #[tokio::test]
    async fn probes_rank_common_paths_and_ignore_stale_or_duplicate_reports() {
        let candidate_file = serde_json::to_vec(&[
            serde_json::json!({ "id": "fast-both", "addr": "127.0.0.1:35001", "key": hex::encode([1; 32]) }),
            serde_json::json!({ "id": "fast-one", "addr": "127.0.0.1:35002", "key": hex::encode([2; 32]) }),
            serde_json::json!({ "id": "only-one", "addr": "127.0.0.1:35003", "key": hex::encode([3; 32]) }),
        ]).unwrap();
        let candidates = community::parse_candidates(&candidate_file).unwrap();
        let peer = || Arc::new(Peer {
            id: String::new(),
            tx: mpsc::unbounded_channel().0,
            public: String::new(),
            relay: String::new(),
            supports_relay_probe: true,
            name: String::new(),
            platform: Platform::Windows,
            last_seen: Mutex::new(Instant::now()),
            superseded: tokio::sync::Notify::new(),
        });
        let initiator = peer();
        let host = peer();
        let survey = RelaySurvey::new(initiator.clone(), host.clone(), vec![0, 1]);
        let report = |results: &[(&str, u32)]| RelayProbeReport {
            session: 10,
            results: results.iter().map(|(id, rtt_ms)| RelayProbeResult { id: (*id).to_owned(), rtt_ms: *rtt_ms }).collect(),
        };
        survey.report(&peer(), report(&[("fast-one", 1)]), &candidates);
        survey.report(&initiator, report(&[("fast-one", 3), ("fast-both", 24), ("only-one", 1)]), &candidates);
        survey.report(&initiator, report(&[("fast-one", 1)]), &candidates);
        survey.report(&host, report(&[("fast-one", 66), ("fast-both", 25), ("only-one", 1), ("unknown", 1)]), &candidates);
        let ranked = survey.ranked(&candidates).await.into_iter().map(|relay| relay.offer.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ranked, ["fast-both", "fast-one"]);
        assert!(survey.start_routing());
        assert!(!survey.start_routing());

        let mut stale = RelaySurvey::new(initiator.clone(), host.clone(), vec![0, 1, 2]);
        stale.deadline = tokio::time::Instant::now();
        stale.report(&initiator, report(&[("fast-both", 2)]), &candidates);
        stale.report(&host, report(&[("fast-both", 2)]), &candidates);
        assert!(stale.ranked(&candidates).await.is_empty());
    }

    #[test]
    fn relay_probe_samples_rotate_across_configured_candidates() {
        let config: Vec<_> = (1..=256).map(|index| serde_json::json!({
            "id": format!("worker-{index}"), "addr": format!("127.0.0.1:{}", 39000 + index),
            "key": format!("{index:064x}"),
        })).collect();
        let candidates = community::parse_candidates(&serde_json::to_vec(&config).unwrap()).unwrap();
        let db = db::open(std::path::Path::new(":memory:"), false).unwrap();
        let signal = Signal::with_community_relays(db, Config::from_env(), false, candidates);
        for start in (0..256).step_by(MAX_RELAY_PROBE_CANDIDATES).chain([0]) {
            assert_eq!(signal.relay_probe_sample(), (start..start + MAX_RELAY_PROBE_CANDIDATES).collect::<Vec<_>>());
        }
    }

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
