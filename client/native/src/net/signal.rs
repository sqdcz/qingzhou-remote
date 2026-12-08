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

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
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
    DataPortQuery(DataPortQuery, String),
    RouteLost(String),
    DataPortAck(DataPortAck),
    /// 连接断了（不会再自动重连，由 UI 决定何时重连）
    Lost(String),
}

pub struct SignalLink {
    out: Sender<Msg>,
    ev: Receiver<SignalEvent>,
    stop: Arc<AtomicBool>,
    rtt: Arc<AtomicU32>,
    session: Arc<AtomicU64>,
    pub addr: String,
    pub peer_addr: std::net::SocketAddr,
}

impl SignalLink {
    pub(super) fn register(addr: &str, stream: std::net::TcpStream, hello: Hello, ctx: egui::Context, cancelled: &AtomicBool, peer: Option<&str>, probe_relays: bool) -> Result<Self, String> {
        if cancelled.load(Ordering::Acquire) { return Err("已取消".into()); }
        let t0 = Instant::now();
        let peer_addr = stream.peer_addr().map_err(|err| err.to_string())?;
        let mut conn = Conn::adopt(stream, Path::Unknown);
        if probe_relays { conn.send_raw(Kind::Hello, &encode_probe_hello(&hello)[HEADER_LEN..])?; }
        else { conn.send(&Msg::Hello(hello.clone()))?; }

        // 等 HelloAck。第一个包就是往返测量的样本
        let deadline = Instant::now() + Duration::from_secs(4);
        let ack: HelloAck = loop {
            if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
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
        if let Some(target) = peer {
            conn.send(&Msg::Query(Query { id: target.to_owned() }))?;
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline { return Err("查询对方在线状态超时".into()); }
                if let Some((Kind::QueryAck, bytes)) = conn.try_recv() {
                    let result: QueryAck = decode(&bytes)?;
                    if result.id != target { continue; }
                    if !result.online { return Err("对方未在此节点上线".into()); }
                    break;
                }
                if !conn.alive() { return Err("信令节点断开".into()); }
                thread::sleep(Duration::from_millis(8));
            }
        }
        let rtt_ms = t0.elapsed().as_millis().max(1) as u32;

        let (out_tx, out_rx) = mpsc::channel::<Msg>();
        let (ev_tx, ev_rx) = mpsc::channel::<SignalEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let rtt = Arc::new(AtomicU32::new(rtt_ms));
        let session = Arc::new(AtomicU64::new(0));

        ev_tx
            .send(SignalEvent::Ready {
                rtt_ms,
                observed: ack.observed.clone().unwrap_or_default(),
            })
            .ok();

        // ---- 发线程 ----
        let out: Outbox = conn.outbox();
        let beat_out = out.clone();
        {
            let stop = stop.clone();
            let w = out.clone();
            thread::Builder::new()
                .name("qz-sig-send".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        match out_rx.recv_timeout(Duration::from_millis(200)) {
                            Ok(msg) => {
                                if w.send(&msg).is_err() {
                                    break;
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(_) => break,
                        }
                    }
                })
                .ok();
        }

        // ---- 收线程 + 心跳 ----
        {
            let stop = stop.clone();
            let mut r = conn;
            let ev_tx = ev_tx.clone();
            let rtt = rtt.clone();
            let probing = Arc::new(AtomicBool::new(false));
            let probe_session = session.clone();
            let observed = ack.observed.unwrap_or_default();
            thread::Builder::new()
                .name("qz-sig-recv".into())
                .spawn(move || {
                    let mut last_beat = Instant::now();
                    let mut beat_at: Option<Instant> = None;
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        if last_beat.elapsed() >= Duration::from_secs(1) {
                            last_beat = Instant::now();
                            beat_at = Some(Instant::now());
                            let _ = beat_out.send(&Msg::Heartbeat);
                        }
                        let Some((kind, payload)) = r.try_recv() else {
                            if !r.alive() {
                                ctx.request_repaint();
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
                            Kind::RelayProbeOffer => {
                                if let Ok(offer) = decode::<RelayProbeOffer>(&payload) {
                                    if probe_relays && offer.session != 0 && probe_session.load(Ordering::Acquire) == offer.session
                                        && !probing.swap(true, Ordering::AcqRel) {
                                        let busy = probing.clone();
                                        let out = beat_out.clone();
                                        if thread::Builder::new().name("qz-relay-probe".into()).spawn(move || {
                                            let report = endpoint::probe_relays(offer, peer_addr.ip());
                                            let _ = out.send(&Msg::RelayProbeReport(report));
                                            busy.store(false, Ordering::Release);
                                        }).is_err() { probing.store(false, Ordering::Release); }
                                    }
                                }
                                continue;
                            }
                            Kind::QueryAck => decode::<QueryAck>(&payload).ok().map(SignalEvent::Online),
                            Kind::Incoming => decode::<Incoming>(&payload).ok().map(SignalEvent::Incoming),
                            Kind::AnswerBack => decode::<AnswerBack>(&payload).ok().map(SignalEvent::AnswerBack),
                            Kind::RelayGrant => decode::<RelayGrant>(&payload).ok().map(SignalEvent::RelayGrant),
                            Kind::DataPortQuery => decode::<DataPortQuery>(&payload).ok().map(|q| SignalEvent::DataPortQuery(q, observed.clone())),
                            Kind::DataPortAck => decode::<DataPortAck>(&payload).ok().map(SignalEvent::DataPortAck),
                            Kind::Bye => {
                                let _ = ev_tx.send(SignalEvent::Lost("服务器主动断开".into()));
                                break;
                            }
                            _ => None,
                        };
                        if ev.is_none() {
                            crate::app::log_line(&format!("{kind:?} 消息解析失败，已忽略（{} 字节）", payload.len()));
                        }
                        if let Some(ev) = ev {
                            ctx.request_repaint();
                            if ev_tx.send(ev).is_err() {
                                break;
                            }
                        }
                    }
                })
                .ok();
        }

        Ok(Self {
            out: out_tx,
            ev: ev_rx,
            stop,
            rtt,
            session,
            addr: addr.to_string(),
            peer_addr,
        })
    }

    pub fn send(&self, msg: Msg) {
        let session = match &msg {
            Msg::Connect(request) => Some(request.session),
            Msg::Answer(answer) if answer.accept => Some(answer.session),
            _ => None,
        };
        if let Some(session) = session { self.session.store(session, Ordering::Release); }
        let _ = self.out.send(msg);
    }

    pub fn forget(&self, session: SessionId) {
        let _ = self.session.compare_exchange(session, 0, Ordering::AcqRel, Ordering::Relaxed);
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

impl Drop for SignalLink {
    fn drop(&mut self) {
        self.close();
    }
}
