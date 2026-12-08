//! 信令客户端：一条长连接，负责注册、查询、撮合。
//!
//! 结构刻意做得很薄——它只做两件事：
//!
//! 1. 把服务器发来的消息解码成 [`SignalEvent`] 塞进队列
//! 2. 把上层要发的消息排进写队列
//!
//! **不持有任何业务状态机**。当前有没有会话、要不要弹确认框，
//! 只有 UI 线程知道，所以判断逻辑放在 `app` 里。
//!
//! 心跳也在这里发：每条心跳顺带记录一次往返时间，
//! 那就是界面上"已连接 · 18 ms"的来源。

use std::collections::HashSet;
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use qzoj_proto::*;

use super::transport::{Conn, Outbox, Path};

/// 服务器推给客户端的事件（已解码，UI 线程直接 match）
pub enum SignalEvent {
    /// 注册成功，带首包往返耗时
    Ready { rtt_ms: u32, observed: String },
    Online(QueryAck),
    Incoming(Incoming),
    AnswerBack(AnswerBack),
    RelayGrant(RelayGrant),
    DataPortQuery(DataPortQuery),
    DataPortAck(DataPortAck),
    /// 连接断了（不会再自动重连，由 UI 决定何时重连）
    Lost(String),
}

pub struct SignalClient {
    out: Sender<Msg>,
    ev: Receiver<SignalEvent>,
    stop: Arc<AtomicBool>,
    rtt: Arc<AtomicU32>,
    pub addr: String,
    pub remote: SocketAddr,
    active_session: Arc<AtomicU64>,
    pub id: String,
}

impl SignalClient {
    pub fn connect(config: &nodes::NodeConfig, hello: Hello, cancelled: &AtomicBool, probe_relays: bool) -> Result<Self, String> {
        config.select(cancelled, |addr, stream| Self::register(addr, stream, &hello, cancelled, None, probe_relays))
    }

    /// 仅查询候选节点。选中的连接交给上层发送 Connect 并继续撮合。
    pub fn search(
        config: nodes::NodeConfig, hello: Hello, peer: String,
        current: Option<SocketAddr>, cancelled: Arc<AtomicBool>, probe_relays: bool,
    ) -> Receiver<Result<Self, String>> {
        let (tx, rx) = mpsc::channel();
        let remote_addrs = Arc::new(Mutex::new(current.into_iter().collect::<HashSet<_>>()));
        let candidates = if config.parallel {
            config.nodes.into_iter().map(nodes::NodeConfig::single).collect()
        } else {
            vec![config]
        };
        for candidate in candidates {
            if candidate.nodes.is_empty() { continue; }
            let (tx, remote_addrs, cancelled) = (tx.clone(), remote_addrs.clone(), cancelled.clone());
            let (hello, peer) = (hello.clone(), peer.clone());
            let _ = thread::Builder::new().name("qz-a-query".into()).spawn(move || {
                let result = candidate.select(&cancelled, |addr, stream| {
                    let remote = stream.peer_addr().map_err(|e| e.to_string())?;
                    // 两个配置名称可能解析到同一节点，重复注册会踢掉正在使用的连接。
                    if !remote_addrs.lock().unwrap().insert(remote) {
                        return Err("信令节点地址重复".into());
                    }
                    Self::register(addr, stream, &hello, &cancelled, Some(&peer), probe_relays)
                });
                let _ = tx.send(result);
            });
        }
        rx
    }

    fn register(addr: &str, stream: TcpStream, hello: &Hello, cancelled: &AtomicBool, peer: Option<&str>, probe_relays: bool) -> Result<Self, String> {
        if cancelled.load(Ordering::Acquire) { return Err("已取消".into()); }
        let t0 = Instant::now();
        let remote = stream.peer_addr().map_err(|e| e.to_string())?;
        let mut conn = Conn::adopt(stream, Path::Unknown);
        let id = hello.id.clone();
        if probe_relays { conn.send_raw(Kind::Hello, &encode_probe_hello(hello)[HEADER_LEN..])?; }
        else { conn.send(&Msg::Hello(hello.clone()))?; }

        // 等 HelloAck。第一个包就是往返测量的样本
        let deadline = Instant::now() + Duration::from_secs(4);
        let ack: HelloAck = loop {
            if cancelled.load(Ordering::Acquire) || Instant::now() > deadline {
                return Err("服务器没有回应注册请求".into());
            }
            match conn.try_recv() {
                Some((Kind::HelloAck, payload)) => {
                    break decode(&payload).map_err(|e| format!("注册回应解析失败：{e}"))?
                }
                Some(_) => continue,
                None => {
                    if !conn.alive() {
                        return Err("服务器断开了连接".into());
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        };
        if !ack.ok {
            let reason = if ack.reason.is_empty() { "服务器拒绝注册".to_string() } else { ack.reason };
            return Err(reason);
        }
        let rtt_ms = t0.elapsed().as_millis().max(1) as u32;
        if let Some(target) = peer {
            conn.send(&Msg::Query(Query { id: target.to_owned() }))?;
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline { return Err("查询对方在线状态超时".into()); }
                match conn.try_recv() {
                    Some((Kind::QueryAck, bytes)) => {
                        let result: QueryAck = decode(&bytes)?;
                        if result.id != target { continue; }
                        if !result.online { return Err("对方未在此节点上线".into()); }
                        break;
                    }
                    Some((Kind::Bye, _)) => return Err("信令节点断开".into()),
                    _ => {}
                }
                if !conn.alive() { return Err("信令节点断开".into()); }
                thread::sleep(Duration::from_millis(8));
            }
        }
        let active_session = Arc::new(AtomicU64::new(0));
        let (out_tx, out_rx) = mpsc::channel::<Msg>();
        let (ev_tx, ev_rx) = mpsc::channel::<SignalEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let rtt = Arc::new(AtomicU32::new(rtt_ms));

        ev_tx
            .send(SignalEvent::Ready {
                rtt_ms,
                observed: ack.observed.unwrap_or_default(),
            })
            .ok();

        // ---- 发线程 ----
        let out: Outbox = conn.outbox();
        let beat_out = out.clone();
        {
            let stop = stop.clone();
            let w = out.clone();
            let active_session = active_session.clone();
            thread::Builder::new()
                .name("qz-sig-send".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        match out_rx.recv_timeout(Duration::from_millis(200)) {
                            Ok(msg) => {
                                if matches!(&msg, Msg::Connect(req) if req.session != active_session.load(Ordering::Acquire)) {
                                    continue;
                                }
                                if w.send(&msg).is_err() {
                                    break;
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(_) => break,
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }

        // ---- 收线程 + 心跳 ----
        {
            let stop = stop.clone();
            let mut r = conn;
            let ev_tx = ev_tx.clone();
            let rtt = rtt.clone();
            let active_session = active_session.clone();
            thread::Builder::new()
                .name("qz-sig-recv".into())
                .spawn(move || {
                    let mut last_beat = Instant::now();
                    let mut beat_at: Option<Instant> = None;
                    let mut probe_rx: Option<Receiver<RelayProbeReport>> = None;
                    let mut probed_session = None;
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        if let Some(rx) = &probe_rx {
                            match rx.try_recv() {
                                Ok(report) => {
                                    if active_session.load(Ordering::Acquire) == report.session {
                                        let _ = beat_out.send(&Msg::RelayProbeReport(report));
                                    }
                                    probe_rx = None;
                                }
                                Err(mpsc::TryRecvError::Disconnected) => probe_rx = None,
                                Err(mpsc::TryRecvError::Empty) => {}
                            }
                        }
                        if last_beat.elapsed() >= Duration::from_secs(1) {
                            last_beat = Instant::now();
                            beat_at = Some(Instant::now());
                            let _ = beat_out.send(&Msg::Heartbeat);
                        }
                        let Some((kind, payload)) = r.try_recv() else {
                            if !r.alive() {
                                let _ = ev_tx.send(SignalEvent::Lost("与服务器的连接已断开".into()));
                                break;
                            }
                            thread::sleep(Duration::from_millis(8));
                            continue;
                        };
                        // HelloAck / Heartbeat 的回应都算一次往返
                        if let Some(t) = beat_at.take() {
                            let ms = t.elapsed().as_millis().max(1) as u32;
                            let old = rtt.load(Ordering::Relaxed);
                            rtt.store((old * 3 + ms) / 4, Ordering::Relaxed);
                        }
                        let ev = match kind {
                            Kind::QueryAck => decode::<QueryAck>(&payload).ok().map(SignalEvent::Online),
                            Kind::Incoming => decode::<Incoming>(&payload).ok().map(SignalEvent::Incoming),
                            Kind::AnswerBack => decode::<AnswerBack>(&payload).ok().map(SignalEvent::AnswerBack),
                            Kind::RelayGrant => decode::<RelayGrant>(&payload).ok().map(SignalEvent::RelayGrant),
                            Kind::DataPortQuery => decode::<DataPortQuery>(&payload).ok().map(SignalEvent::DataPortQuery),
                            Kind::DataPortAck => decode::<DataPortAck>(&payload).ok().map(SignalEvent::DataPortAck),
                            Kind::RelayProbeOffer => {
                                if let Ok(offer) = decode::<RelayProbeOffer>(&payload) {
                                    if probe_relays && probe_rx.is_none() && offer.session != 0
                                        && active_session.load(Ordering::Acquire) == offer.session
                                        && probed_session != Some(offer.session)
                                    {
                                        let (tx, rx) = mpsc::channel();
                                        let session = offer.session;
                                        if thread::Builder::new().name("qz-a-relay-probe".into()).spawn(move || {
                                            let _ = tx.send(endpoint::probe_relays(offer, remote.ip()));
                                        }).is_ok() {
                                            probe_rx = Some(rx);
                                            probed_session = Some(session);
                                        }
                                    }
                                }
                                continue;
                            }
                            Kind::Bye => {
                                let _ = ev_tx.send(SignalEvent::Lost("服务器主动断开".into()));
                                break;
                            }
                            _ => None,
                        };
                        if ev.is_none() {
                            crate::warn(&format!("{kind:?} 消息解析失败，已忽略（{} 字节）", payload.len()));
                        }
                        if let Some(ev) = ev {
                            if ev_tx.send(ev).is_err() {
                                break;
                            }
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }

        Ok(Self {
            out: out_tx,
            ev: ev_rx,
            stop,
            rtt,
            addr: addr.to_string(),
            remote,
            active_session,
            id,
        })
    }

    pub fn send(&self, msg: Msg) {
        if let Msg::Connect(req) = &msg {
            self.active_session.store(req.session, Ordering::Release);
        }
        let _ = self.out.send(msg);
    }

    pub fn clear_session(&self) {
        self.active_session.store(0, Ordering::Release);
    }

    /// 非阻塞取事件
    pub fn poll(&self) -> Option<SignalEvent> {
        self.ev.try_recv().ok()
    }

    /// 当前往返延迟（ms）
    pub fn rtt_ms(&self) -> u32 {
        self.rtt.load(Ordering::Relaxed)
    }

    pub fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for SignalClient {
    fn drop(&mut self) {
        self.close();
    }
}
