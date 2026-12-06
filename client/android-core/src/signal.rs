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

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use qzoj_proto::*;

use super::transport::{dial, Conn, Outbox, Path};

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
    pub id: String,
}

// connect_timeout does not cover system DNS. Bound the lifecycle worker's wait
// for a hostname, and allow at most one unresolved OS lookup across retries.
fn dial_signal(addr: &str, timeout: Duration) -> Result<std::net::TcpStream, String> {
    if let Ok(endpoint) = addr.parse::<std::net::SocketAddr>() {
        return std::net::TcpStream::connect_timeout(&endpoint, timeout)
            .map_err(|err| format!("连接 {addr} 失败：{err}"));
    }
    static RESOLVING: AtomicBool = AtomicBool::new(false);
    if RESOLVING.swap(true, Ordering::AcqRel) {
        return Err("仍在解析信令服务器地址".into());
    }
    let (tx, rx) = mpsc::channel();
    let addr = addr.to_owned();
    if let Err(err) = thread::Builder::new().name("qz-sig-dial".into()).spawn(move || {
        let result = dial(&addr, timeout);
        RESOLVING.store(false, Ordering::Release);
        let _ = tx.send(result);
    }) {
        RESOLVING.store(false, Ordering::Release);
        return Err(format!("信令线程启动失败：{err}"));
    }
    rx.recv_timeout(timeout).map_err(|_| "连接信令服务器超时".to_string())?
}

impl SignalClient {
    /// 后台完成拨号和注册，两个阶段分别最多等待 4 秒。
    pub fn connect(addr: &str, hello: Hello) -> Result<Self, String> {
        let t0 = Instant::now();
        let stream = dial_signal(addr, Duration::from_secs(4))?;
        let mut conn = Conn::adopt(stream, Path::Unknown);
        let id = hello.id.clone();
        conn.send(&Msg::Hello(hello))?;

        // 等 HelloAck。第一个包就是往返测量的样本
        let deadline = Instant::now() + Duration::from_secs(4);
        let ack: HelloAck = loop {
            if Instant::now() > deadline {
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
                .ok();
        }

        Ok(Self {
            out: out_tx,
            ev: ev_rx,
            stop,
            rtt,
            addr: addr.to_string(),
            id,
        })
    }

    pub fn send(&self, msg: Msg) {
        let _ = self.out.send(msg);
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
