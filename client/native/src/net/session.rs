//! 设备 ID 会话负责加密、授权、Sunshine 桥接和辅助工具。
//! 旧画面和输入路径只用于历史回归测试。

#[cfg(test)]
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::sync::Condvar;
use std::thread;
use std::time::{Duration, Instant};

use qzoj_proto::*;

#[cfg(test)]
use super::codec::Encoder;
#[cfg(test)]
use super::jpegdec;
use super::transport::Conn;
use crate::platform;
#[cfg(test)]
use crate::platform::{Capturer, Injector};

mod cursor;
pub use cursor::RemoteCursor;

/// 主控端要画的画布：整屏 RGBA + 尺寸
pub struct Canvas {
    pub cursor_embedded: bool,
    pub cursor: RemoteCursor,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    /// 画面版本号，UI 据此判断要不要重传纹理
    pub version: u64,
    /// 最近一帧的到达时间
    pub at: Instant,
    /// 收到的帧数 / 关键帧数，状态条要显示
    pub frames: u64,
    pub keys: u64,
}

/* ==========================================================================
   被控端
   ========================================================================== */

use qzoj_proto::permissions::HostPermissions;

#[cfg(test)]
const INPUT_QUEUE_LIMIT: usize = 256;

#[cfg(test)]
#[derive(Default)]
struct InputQueue {
    pending: Mutex<VecDeque<(Instant, InputKind)>>,
    ready: Condvar,
    injected: AtomicBool,
}

#[cfg(test)]
fn pointer_move(event: &InputKind) -> bool {
    matches!(event, InputKind::Mouse { action: MouseKind::Move, .. })
}

#[cfg(test)]
impl InputQueue {
    fn push(&self, event: InputKind) -> bool {
        let mut pending = self.pending.lock().unwrap();
        if pointer_move(&event) {
            // Collapse stale motion without crossing a click or key boundary.
            if let Some((queued_at, last)) = pending.back_mut().filter(|(_, e)| pointer_move(e)) {
                *queued_at = Instant::now();
                *last = event;
                return true;
            }
            if pending.len() == INPUT_QUEUE_LIMIT { return true; }
        }
        if pending.len() == INPUT_QUEUE_LIMIT {
            let Some(index) = pending.iter().position(|(_, e)| pointer_move(e)) else { return false; };
            pending.remove(index);
        }
        pending.push_back((Instant::now(), event));
        self.ready.notify_one();
        true
    }

    fn pop(&self, stop: &AtomicBool) -> Option<(Instant, InputKind)> {
        let mut pending = self.pending.lock().unwrap();
        while !stop.load(Ordering::Acquire) {
            if let Some(input) = pending.pop_front() { return Some(input); }
            pending = self.ready.wait_timeout(pending, Duration::from_millis(120)).unwrap().0;
        }
        None
    }
}

#[cfg(test)]
fn run_input_injector(
    injector: &mut dyn Injector,
    inputs: &InputQueue,
    stop: &AtomicBool,
    report_error: impl Fn(String),
) {
    let mut reported = false;
    while let Some((_, input)) = inputs.pop(stop) {
        if stop.load(Ordering::Acquire) { break; }
        match injector.inject(&input) {
            Ok(()) => {
                inputs.injected.store(true, Ordering::Release);
                reported = false;
            }
            Err(e) if !reported => {
                report_error(e);
                reported = true;
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
/// Optional local stage timings. No clock synchronization or payload logging.
struct VideoTimings {
    since: Instant,
    stages: &'static str,
    count: u64,
    total: [u128; 3],
    peak: [u128; 3],
    blocked: Duration,
}

#[cfg(test)]
impl VideoTimings {
    fn enabled(stages: &'static str) -> Option<Self> {
        (std::env::var("QZ_VIDEO_TIMINGS").as_deref() == Ok("1")).then(|| Self {
            since: Instant::now(), stages, count: 0, total: [0; 3], peak: [0; 3], blocked: Duration::ZERO,
        })
    }

    fn record(&mut self, durations: [Duration; 3]) {
        self.count += 1;
        for (i, duration) in durations.iter().enumerate() {
            let us = duration.as_micros();
            self.total[i] += us;
            self.peak[i] = self.peak[i].max(us);
        }
        if self.since.elapsed() < Duration::from_secs(5) { return; }
        crate::app::log_line(&format!(
            "video stages={} samples={} mean_us={:?} max_us={:?} blocked_total_ms={}",
            self.stages, self.count, self.total.map(|us| us / u128::from(self.count)),
            self.peak, self.blocked.as_millis(),
        ));
        self.since = Instant::now();
        self.count = 0;
        self.total = [0; 3];
        self.peak = [0; 3];
        self.blocked = Duration::ZERO;
    }
}

pub struct Host {
    pub(crate) peer_closed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// 发件箱（文件传输用）
    outbox: super::transport::Outbox,
    /// 让 UI 知道被控端有没有崩
    status: Arc<Mutex<String>>,
    input_error: Arc<Mutex<Option<String>>>,
    pub screen: (u32, u32),
    pub backend: (String, String),
    /// 远程终端的开关与实例
    term: Arc<Mutex<Option<crate::term::Terminal>>>,
    /// 端口转发：通道号 -> 到上游的 socket
    tunnels: Arc<Mutex<std::collections::HashMap<u32, std::net::TcpStream>>>,
    /// 是否允许把端口转发到内网（默认只放开回环）
    allow_lan_tunnel: bool,
}

/// Map an encoded image coordinate back to the captured source rectangle.
pub(crate) fn source_coordinate(pixel: i32, encoded: u32, captured: u32, origin: u32) -> i32 {
    let last = encoded.saturating_sub(1) as u64;
    let position = (pixel.max(0) as u64).min(last);
    let offset = if last == 0 { 0 } else {
        (position * captured.saturating_sub(1) as u64 + last / 2) / last
    };
    (origin as u64 + offset).min(i32::MAX as u64) as i32
}

#[derive(Clone, Copy)]
struct FrameGeometry {
    origin: (u32, u32),
    source: (u32, u32),
    encoded: (u32, u32),
}

impl Host {
    pub fn start(conn: Conn, quality: u8, codec: u8, stop: Arc<AtomicBool>, mut permissions: HostPermissions) -> Host {
        let stream_only = codec == CODEC_SUNSHINE;
        #[cfg(not(test))]
        let _ = quality;
        if stream_only { permissions.input = false; }
        let outbox = conn.outbox();
        let _ = outbox.send_raw(Kind::Control, &serialize(&Control::HostPermissions(permissions)));
        #[cfg(windows)]
        if stream_only && permissions.sunshine_stream {
            let _ = outbox.send_raw(Kind::Control, &serialize(&Control::StreamPairingAvailable));
        }
        let (screen, backend) = if stream_only {
            ((0, 0), ("Sunshine".into(), "Moonlight".into()))
        } else {
            #[cfg(not(test))]
            unreachable!("unsupported session negotiated");
            #[cfg(test)]
            {
                let mut cap0 = platform::capturer();
                let screen = cap0.size();
                (screen, (cap0.backend().to_string(), platform::injector().backend().to_string()))
            }
        };
        let status = Arc::new(Mutex::new(String::new()));
        let input_error = Arc::new(Mutex::new(None));
        #[cfg(test)]
        let inputs = (!stream_only).then(|| Arc::new(InputQueue::default()));
        #[cfg(test)]
        let geometry = Arc::new(Mutex::new(FrameGeometry { origin: (0, 0), source: screen, encoded: screen }));

        #[cfg(test)]
        if let Some(inputs) = inputs.as_ref().filter(|_| permissions.input) {
            let inject_stop = stop.clone();
            let inject_inputs = inputs.clone();
            let inject_error = input_error.clone();
            let worker = thread::Builder::new().name("qz-inject".into()).spawn(move || {
                let mut injector = platform::injector();
                run_input_injector(&mut *injector, &inject_inputs, &inject_stop, |error| {
                    *inject_error.lock().unwrap() = Some(error);
                });
            });
            if let Err(error) = worker {
                *input_error.lock().unwrap() = Some(format!("输入注入线程启动失败：{error}"));
                stop.store(true, Ordering::Release);
            }
        }

        // 接收线程持有连接，其余线程各自保留发送端。
        let clip_out = conn.outbox();

        // 工具和串流共用会话停止标志，分别处理数据。
        let term_slot: Arc<Mutex<Option<crate::term::Terminal>>> = Arc::new(Mutex::new(None));
        let tunnels: Arc<Mutex<std::collections::HashMap<u32, std::net::TcpStream>>> =
            Arc::new(Mutex::new(std::collections::HashMap::new()));
        let allow_lan = true; // 端口转发到内网默认允许，设置里可关（见 views/settings.rs）
        let term_for_cap = term_slot.clone();
        let tunnels_for_cap = tunnels.clone();

        // 收包线程不等待工具 I/O。
        let out = conn.outbox();
        let (other_tx, other_rx) = mpsc::channel();
        let peer_closed = Arc::new(AtomicBool::new(false));
        #[cfg(test)]
        let activity = inputs.clone();
        {
            let recv_stop = stop.clone();
            #[cfg(test)]
            let geometry = geometry.clone();
            #[cfg(test)]
            let input_error = input_error.clone();
            let closed = peer_closed.clone();
            let receiver = thread::Builder::new().name("qz-host-recv".into()).spawn(move || {
                #[cfg(test)]
                let deliver = |event| {
                    if inputs.as_ref().is_some_and(|queue| queue.push(event)) { return true; }
                    *input_error.lock().unwrap() = Some("键鼠积压，已结束会话以释放按键".into());
                    false
                };
                if route_host_packets(
                    conn, permissions, &recv_stop,
                    #[cfg(test)] &geometry,
                    #[cfg(test)] deliver,
                    &other_tx,
                ) { closed.store(true, Ordering::Release); }
                recv_stop.store(true, Ordering::Relaxed);
            });
            if let Err(e) = receiver {
                *status.lock().unwrap() = format!("会话接收线程启动失败：{e}");
                stop.store(true, Ordering::Relaxed);
            }
        }
        if stream_only {
            let done = stop.clone();
            let worker = thread::Builder::new().name("qz-host-tools".into()).spawn(move || {
                let mut files = crate::file_transfer::Receiver::new(crate::file_transfer::progress_map());
                while let Ok((kind, payload)) = other_rx.recv() {
                    if done.load(Ordering::Acquire) { break; }
                    dispatch_tools(kind, payload, &out, &mut files, &term_for_cap, &tunnels_for_cap, &done);
                }
            });
            if let Err(e) = worker {
                *status.lock().unwrap() = format!("辅助工具线程启动失败：{e}");
                stop.store(true, Ordering::Release);
            }
        } else {
            #[cfg(test)]
            let activity = activity.expect("legacy input queue");
            #[cfg(test)]
            let stop = stop.clone();
            #[cfg(test)]
            let status = status.clone();
            #[cfg(test)]
            thread::Builder::new()
                .name("qz-capture".into())
                .spawn(move || {
                    let mut cap: Box<dyn Capturer> = platform::capturer();
                    if cap.cursor_embedded() {
                        let _ = out.send_raw(Kind::Control, &qzoj_proto::serialize(&Control::CursorEmbedded));
                    }
                    let subscribe = serialize(&Control::CursorSubscribe);
                    let mut cursor_pending = false;
                    let cursor_geometry = Arc::new(Mutex::new(*geometry.lock().unwrap()));
                    let mut enc = Encoder::with_codec(codec, quality);
                    // 副屏区域（None = 整屏）
                    let mut sec: Option<qzoj_proto::SecondaryArea> = None;
                    let mut force_key = true;
                    let mut next = Instant::now();
                    let mut pacer = super::codec::CapturePacer::new(next);
                    let mut timings = VideoTimings::enabled("capture_crop/encode/enqueue");
                    let mut recv_files = crate::file_transfer::Receiver::new(crate::file_transfer::progress_map());

                    while !stop.load(Ordering::Relaxed) {
                        // 先看有没有控制指令（请求关键帧 / 改画质 / 断开）
                        // 先取空积压报文，再处理：处理过程中可能 spawn 线程、加锁，
                        // 期间新到的报文留在 conn 的队列里，下一帧再取，不会丢。
                        let mut batch: Vec<(Kind, Vec<u8>)> = Vec::new();
                        while let Ok(item) = other_rx.try_recv() {
                            batch.push(item);
                            if batch.len() >= 64 {
                                break;
                            }
                        }
                        let was_key_requested = force_key;
                        for (kind, payload) in batch {
                            if stop.load(Ordering::Acquire) { break; }
                            if kind == Kind::Control && payload == subscribe {
                                if cap.cursor_embedded() && cap.separate_cursor() {
                                    enc.reset();
                                    force_key = true;
                                    cursor_pending = true;
                                }
                                continue;
                            }
                            dispatch_to_host(
                                kind,
                                payload,
                                &out,
                                &mut force_key,
                                &mut enc,
                                &mut sec,
                                &mut recv_files,
                                &term_for_cap,
                                &tunnels_for_cap,
                                &stop,
                            );
                        }

                        // 帧率可被主控端实时调整（Control::VideoPref），每轮重算
                        let frame_gap = Duration::from_millis((1000 / enc.fps.max(10) as u64).max(1));
                        let now = Instant::now();
                        if force_key && !was_key_requested { next = now; }
                        if force_key || activity.injected.swap(false, Ordering::AcqRel) {
                            pacer.activate(now);
                        }
                        let deadline = pacer.deadline(next);
                        if now < deadline {
                            thread::sleep((deadline - now).min(Duration::from_millis(8)));
                            continue;
                        }
                        // Check capacity before capture, never discard an encoded reference.
                        let blocked = out.capture_backpressured();
                        if pacer.sample_due(now, frame_gap) {
                            force_key |= enc.observe_backpressure(blocked, now);
                        }
                        if blocked {
                            thread::sleep(Duration::from_millis(4));
                            if let Some(t) = &mut timings { t.blocked += now.elapsed(); }
                            continue;
                        }
                        next = now + frame_gap;

                        let (frame, origin) = match cap.grab() {
                            Ok(f) => match sec {
                                Some(a) => {
                                    let origin = (a.x.min(f.width.saturating_sub(1)), a.y.min(f.height.saturating_sub(1)));
                                    (platform::crop(f, a), origin)
                                }
                                None => (f, (0, 0)),
                            },
                            Err(e) => {
                                *status.lock().unwrap() = format!("采集失败：{e}");
                                thread::sleep(Duration::from_millis(300));
                                force_key = true;
                                continue;
                            }
                        };
                        // 一帧可能要发多个矩形（多脏区），逐块发出去
                        let source = (frame.width, frame.height);
                        let captured = timings.as_ref().map(|_| Instant::now());
                        let parts = enc.encode(frame, force_key);
                        let encoded = captured.map(|_| Instant::now());
                        pacer.after_frame(now, !parts.is_empty() || force_key);
                        if let Some((_, kbps)) = enc.custom {
                            // A forced IDR or JPEG refresh can exceed one frame's allocation.
                            // Charge its actual bytes before sampling the next desktop update.
                            let bytes: usize = parts.iter().map(|p| p.data.len()).sum();
                            next = next.max(now + Duration::from_secs_f64(bytes as f64 * 0.008 / f64::from(kbps)));
                        }
                        let Some(first) = parts.first() else { continue };
                        let sent_refresh = first.key;
                        let new_geometry = FrameGeometry { origin, source, encoded: (first.screen_w, first.screen_h) };
                        force_key = false;
                        // Publish a new crop to the pointer observer only after its pixels are queued.
                        let current = cursor_geometry.lock().unwrap();
                        let geometry_change = (current.origin != origin || current.source != source).then_some(current);
                        let mut send_failed = false;
                        for vf in parts {
                            if out.send(&Msg::Video(vf)).is_err() {
                                send_failed = true;
                                break;
                            }
                        }
                        if send_failed { break; }
                        *geometry.lock().unwrap() = new_geometry;
                        if let Some(mut current) = geometry_change { *current = new_geometry; }
                        if let (Some(t), Some(a), Some(b)) = (&mut timings, captured, encoded) {
                            t.record([a - now, b - a, b.elapsed()]);
                        }
                        if cursor_pending && sent_refresh {
                            cursor_pending = false;
                            if let Err(e) = cursor::start_feedback(cursor_geometry.clone(), out.clone(), stop.clone()) {
                                *status.lock().unwrap() = format!("光标反馈启动失败：{e}");
                                break;
                            }
                        }
                    }
                    stop.store(true, Ordering::Relaxed);
                })
                .ok();
        }

        // ---- 剪贴板轮询线程：本机变了就发给对端 ----
        if permissions.clipboard {
            let stop = stop.clone();
            let out = clip_out;
            thread::Builder::new()
                .name("qz-clip".into())
                .spawn(move || {
                    let mut last = crate::clipboard::get();
                    while !stop.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(600));
                        if stop.load(Ordering::Acquire) { break; }
                        let cur = crate::clipboard::get();
                        if cur != last && !cur.is_empty() {
                            last = cur.clone();
                            let msg = ClipboardMsg { text: cur };
                            let _ = out.send_raw(Kind::Clipboard, &qzoj_proto::serialize(&msg));
                        }
                    }
                })
                .ok();
        }

        Host {
            peer_closed,
            stop,
            outbox,
            status,
            input_error,
            screen,
            backend,
            term: term_slot,
            tunnels,
            allow_lan_tunnel: allow_lan,
        }
    }

    pub fn outbox(&self) -> super::transport::Outbox {
        self.outbox.clone()
    }


    pub fn take_input_error(&self) -> Option<String> {
        self.input_error.lock().unwrap().take()
    }

    pub fn last_error(&self) -> String {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn stop(&self) {
        // 注意：这里只收终端和转发通道，**不动** `self.stop`。
        //
        // `self.stop` 是整条会话的停止标志，采集线程和收包循环都盯着它。
        // 之前顺手把它置位，结果"关掉远程终端"变成了"关掉整个会话"：
        // 采集线程退出后不再读 conn，之后所有 Tunnel 报文没人接，
        // 主控端看到的是一串"建了转发但石沉大海"。会话的结束由
        // `NetTask::disconnect` 统一负责，这里的职责只有清理子资源。
        if let Ok(mut slot) = self.term.lock() {
            if let Some(t) = slot.take() {
                t.close();
            }
        }
        if let Ok(mut m) = self.tunnels.lock() {
            for (_, socket) in m.drain() { let _ = socket.shutdown(std::net::Shutdown::Both); }
        }
    }

    /// 真正结束整条会话（界面点"断开"时用）
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop();
    }

    /// 现在有没有开着的终端
    pub fn has_terminal(&self) -> bool {
        self.term.lock().map(|v| v.is_some()).unwrap_or(false)
    }
}

fn route_host_packets(
    mut conn: Conn,
    permissions: HostPermissions,
    stop: &Arc<AtomicBool>,
    #[cfg(test)] geometry: &Mutex<FrameGeometry>,
    #[cfg(test)] mut deliver_input: impl FnMut(InputKind) -> bool,
    others: &Sender<(Kind, Vec<u8>)>,
) -> bool {
    let mut peer_closed = false;
    let stream_out = conn.outbox();
    let bridge_stop = Arc::new(AtomicBool::new(false));
    let sunshine = permissions.sunshine_stream.then(|| sunshine_stream::Endpoint::new(true, bridge_stop.clone(), move |p| stream_out.send_sunshine(p)));
    // The input reader cannot wait for outbound TCP space, including when it
    // answers a disallowed file offer. Dropping a congested reply grants nothing.
    let (replies, pending) = mpsc::sync_channel(16);
    let out = conn.outbox();
    thread::spawn(move || {
        while let Ok(reply) = pending.recv() {
            if out.send(&reply).is_err() { break; }
        }
    });
    #[cfg(windows)]
    let mut pairing = None::<Arc<crate::views::settings::sunshine::PendingPairing>>;
    #[cfg(windows)]
    let mut pairing_requests = Vec::<[u8; 16]>::new();
    while !stop.load(Ordering::Relaxed) && conn.alive() {
        #[cfg(windows)]
        if let Some(pending) = &pairing {
            pending.expire();
            if pending.finished() { pairing = None; }
        }
        match conn.recv_timeout(Duration::from_millis(120)) {
            Ok(_) if stop.load(Ordering::Acquire) => break,
            Ok((Kind::FileOffer, payload)) if !permissions.files => {
                if let Ok(offer) = decode::<FileOffer>(&payload) {
                    let _ = replies.try_send(Msg::FileAck(FileAck { id: offer.id, received: 0, accept: false }));
                }
            }
            Ok((kind, _)) if !permissions.allows(kind) => continue,
            Ok((Kind::SunshineStream, payload)) => { if let Some(s) = &sunshine { s.receive(payload); } }
            #[cfg(test)]
            Ok((Kind::Input, payload)) => {
                if let Ok(mut event) = decode::<InputEvent>(&payload) {
                    if let InputKind::Mouse { x, y, .. } = &mut event.kind {
                        let g = *geometry.lock().unwrap();
                        *x = source_coordinate(*x, g.encoded.0, g.source.0, g.origin.0);
                        *y = source_coordinate(*y, g.encoded.1, g.source.1, g.origin.1);
                    }
                    if !deliver_input(event.kind) { break; }
                }
            }
            Ok((Kind::Bye, _)) => { peer_closed = true; break; }
            Ok((Kind::Control, payload)) => {
                #[cfg(windows)]
                let payload = zeroize::Zeroizing::new(payload);
                match decode::<Control>(&payload) {
                Ok(Control::Disconnect) => { peer_closed = true; break; }
                Ok(Control::Ping(t)) => { let _ = replies.try_send(Msg::Control(Control::Pong(t))); }
                #[cfg(windows)]
                Ok(Control::RequestStreamPairing { request, pin })
                    if permissions.sunshine_stream
                        && !bridge_stop.load(Ordering::Acquire)
                        && pairing.is_none()
                        && pairing_requests.len() < 3
                        && !pairing_requests.contains(&request) => {
                    pairing_requests.push(request);
                    pairing = crate::views::settings::sunshine::request_pairing(conn.outbox(), stop.clone(), bridge_stop.clone(), request, pin);
                }
                #[cfg(windows)]
                Ok(Control::RequestStreamPairing { request, .. }) if permissions.sunshine_stream => {
                    if !pairing.as_ref().is_some_and(|pending| pending.is_request(&request)) {
                        let _ = replies.try_send(Msg::Control(Control::StreamPairingFailed { request }));
                    }
                }
                #[cfg(windows)]
                Ok(Control::CancelStreamPairing { request }) if permissions.sunshine_stream => {
                    if let Some(pending) = &pairing { pending.cancel(&request); }
                }
                Ok(Control::RequestStreamPairing { .. } | Control::CancelStreamPairing { .. }) => {},
                #[cfg(test)]
                Ok(_) if geometry.lock().unwrap().source != (0, 0) => {
                    if others.send((Kind::Control, payload.to_vec())).is_err() { break; }
                }
                Ok(_) => {}
                Err(_) => {}
                }
            }
            Ok(packet) => if others.send(packet).is_err() { break; },
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    bridge_stop.store(true, Ordering::Release);
    conn.close();
    #[cfg(windows)]
    if let Some(pending) = &pairing { pending.abort(); }
    peer_closed
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn dispatch_to_host(
    kind: Kind,
    payload: Vec<u8>,
    out: &super::transport::Outbox,
    force_key: &mut bool,
    enc: &mut Encoder,
    sec: &mut Option<qzoj_proto::SecondaryArea>,
    recv_files: &mut crate::file_transfer::Receiver,
    term_slot: &Arc<Mutex<Option<crate::term::Terminal>>>,
    tunnels: &Arc<Mutex<std::collections::HashMap<u32, std::net::TcpStream>>>,
    stop: &Arc<AtomicBool>,
) {
    match kind {
        Kind::Control => {
            if let Ok(c) = decode::<Control>(&payload) {
                match c {
                    Control::Keyframe => *force_key = true,
                    Control::Quality(q) => {
                        enc.disable_adaptation();
                        enc.custom = None;
                        enc.quality = q.min(2);
                        *force_key = true;
                    }
                    Control::VideoPref { quality, fps } => {
                        enc.disable_adaptation();
                        enc.custom = None;
                        enc.quality = quality.min(2);
                        // 帧率上限放宽到 60：局域网下 60 帧明显更跟手；
                        // 太低（<10）就没法操作了，下限兜到 10
                        enc.fps = fps.clamp(10, 60) as u32;
                        *force_key = true;
                    }
                    Control::VideoMode(mode) => enc.set_video_mode(mode),
                    Control::VideoCustom { max_edge, bitrate_kbps, fps } => {
                        enc.disable_adaptation();
                        enc.custom = Some((max_edge.clamp(640, 7680), bitrate_kbps.clamp(500, 100_000)));
                        enc.fps = u32::from(fps.clamp(10, 60));
                        *force_key = true;
                    }
                    Control::Ping(_) => {}
                    Control::SwitchDisplay(_) | Control::Privacy(_) => {}
                    Control::Secondary(a) => {
                        // 副屏：只换采集区域。区域变了必须强制关键帧——
                        // 差分参考帧是按旧尺寸算的，继续用它做差分会画出错位的方块。
                        let v = a.map(|v| v.sane());
                        *sec = v;
                        enc.reset();
                        *force_key = true;
                        crate::app::log_line(&format!(
                            "副屏区域：{}",
                            match v {
                                Some(a) => format!("{}×{} @{},{}", a.w, a.h, a.x, a.y),
                                None => "整屏".into(),
                            }
                        ));
                    }
                    Control::Disconnect | Control::Pong(_) | Control::CursorEmbedded | Control::CursorSubscribe | Control::CursorFeedback(_) | Control::HostPermissions(_) | Control::DeviceChallenge(_) | Control::DeviceProof { .. } => {}
                    Control::RequestStreamPairing { .. } | Control::CancelStreamPairing { .. } | Control::StreamPairingAvailable | Control::StreamPairingReady { .. } | Control::StreamPairingFailed { .. } => {}
                }
            }
        }
        _ => dispatch_tools(kind, payload, out, recv_files, term_slot, tunnels, stop),
    }
}

fn dispatch_tools(
    kind: Kind,
    payload: Vec<u8>,
    out: &super::transport::Outbox,
    recv_files: &mut crate::file_transfer::Receiver,
    term_slot: &Arc<Mutex<Option<crate::term::Terminal>>>,
    tunnels: &Arc<Mutex<std::collections::HashMap<u32, std::net::TcpStream>>>,
    stop: &Arc<AtomicBool>,
) {
    match kind {
        Kind::Clipboard => {
            if let Ok(msg) = decode::<ClipboardMsg>(&payload) {
                if !msg.text.is_empty() {
                    crate::clipboard::set(&msg.text);
                }
            }
        }
        Kind::FileOffer => {
            if let Ok(msg) = decode::<FileOffer>(&payload) {
                recv_files.on_offer(msg, out);
            }
        }
        Kind::FileChunk => {
            if let Ok(msg) = decode::<FileChunk>(&payload) {
                recv_files.on_chunk(msg, out);
            }
        }
        Kind::FileAck => {
            if let Ok(msg) = decode::<FileAck>(&payload) {
                recv_files.on_ack(msg);
            }
        }
        Kind::Terminal => {
            if let Ok(msg) = decode::<TerminalMsg>(&payload) {
                match msg {
                    TerminalMsg::Open { cols, rows } => {
                        let mut slot = match term_slot.lock() {
                            Ok(v) => v,
                            Err(p) => p.into_inner(),
                        };
                        if let Some(old) = slot.take() {
                            old.close();
                        }
                        let out2 = out.clone();
                        let out3 = out.clone();
                        let res = crate::term::Terminal::start(
                            crate::term::default_shell(),
                            cols.max(20),
                            rows.max(5),
                            stop.clone(),
                            move |m| {
                                let p = qzoj_proto::serialize(&m);
                                let _ = out2.send_raw(Kind::Terminal, &p);
                            },
                            move |reason| {
                                let m = TerminalMsg::Close { reason };
                                let p = qzoj_proto::serialize(&m);
                                let _ = out3.send_raw(Kind::Terminal, &p);
                            },
                        );
                        match res {
                            Ok(t) => {
                                let shell = t.shell.clone();
                                *slot = Some(t);
                                let ack = TerminalMsg::Opened { ok: true, reason: String::new(), shell };
                                let p = qzoj_proto::serialize(&ack);
                                let _ = out.send_raw(Kind::Terminal, &p);
                            }
                            Err(e) => {
                                crate::app::log_line(&format!("终端启动失败：{e}"));
                                let ack = TerminalMsg::Opened { ok: false, reason: e, shell: String::new() };
                                let p = qzoj_proto::serialize(&ack);
                                let _ = out.send_raw(Kind::Terminal, &p);
                            }
                        }
                    }
                    TerminalMsg::Data { bytes } => {
                        let slot = match term_slot.lock() {
                            Ok(v) => v,
                            Err(p) => p.into_inner(),
                        };
                        if let Some(t) = slot.as_ref() {
                            let _ = t.write(&bytes);
                        }
                    }
                    TerminalMsg::Resize { cols, rows } => {
                        if let Ok(slot) = term_slot.lock() {
                            if let Some(t) = slot.as_ref() {
                                t.resize(cols.max(20), rows.max(5));
                            }
                        }
                    }
                    TerminalMsg::Close { .. } => {
                        // 收掉终端，但**不碰** `stop`：那是整条会话的旗子，
                        // 顺手置位会把对方的主控画面一起断掉。
                        if let Ok(mut slot) = term_slot.lock() {
                            if let Some(t) = slot.take() {
                                t.close();
                            }
                        }
                        crate::app::log_line("远程终端已关闭");
                    }
                    TerminalMsg::Output { .. } | TerminalMsg::Opened { .. } => {}
                }
            }
        }
        Kind::Tunnel => {
            if let Ok(msg) = decode::<TunnelMsg>(&payload) {
                handle_tunnel(msg, out, tunnels, true);
            }
        }
        Kind::Bye => {
            stop.store(true, Ordering::Relaxed);
        }
        _ => {}
    }
}

/// 处理被控端收到的一条转发消息。
///
/// 每条通道一个读取线程：连上上游之后，那边来什么就往会话里塞什么。
/// 用阻塞 `TcpStream` 而不是 tokio，是因为这里整个会话本来就是阻塞线程模型，
/// 混两套 async 只会多一个运行时和一堆 await 传播。
fn handle_tunnel(
    msg: TunnelMsg,
    out: &super::transport::Outbox,
    tunnels: &Arc<Mutex<std::collections::HashMap<u32, std::net::TcpStream>>>,
    allow_lan: bool,
) {
    match msg {
        TunnelMsg::Open { ch, host, port } => {
            crate::app::log_line(&format!("handle_tunnel Open ch={ch} {host}:{port} allow_lan={allow_lan}"));
            let res = if matches!(port, 47984 | 47989 | 47990 | 47998 | 47999 | 48000 | 48002 | 48010) {
                Err("Sunshine 保留端口无法通过通用端口转发访问".into())
            } else { crate::term::open_tunnel(&host, port, allow_lan) };
            match res {
                // 被拒也要回一条 Opened，否则主控端会一直以为"还在连"，
                // 界面上什么都不显示，用户只能干等
                Err(e) => {
                    let ack = TunnelMsg::Opened { ch, ok: false, reason: e };
                    let p = qzoj_proto::serialize(&ack);
                    let _ = out.send_raw(Kind::Tunnel, &p);
                }
                Ok(t) => {
                    let ack = TunnelMsg::Opened { ch, ok: true, reason: String::new() };
                    {
                        let p = qzoj_proto::serialize(&ack);
                        let _ = out.send_raw(Kind::Tunnel, &p);
                    }
                    // 读上游 -> 会话
                    let mut rd = match t.stream.try_clone() {
                        Ok(v) => v,
                        Err(e) => {
                            let m = TunnelMsg::Close { ch, reason: e.to_string() };
                            {
                        let p = qzoj_proto::serialize(&m);
                                let _ = out.send_raw(Kind::Tunnel, &p);
                            }
                            return;
                        }
                    };
                    if let Ok(mut m) = tunnels.lock() {
                        // 同号通道先关掉旧的，否则读线程永远不结束
                        m.insert(ch, t.stream);
                    }
                    let out2 = out.clone();
                    let map = tunnels.clone();
                    std::thread::Builder::new()
                        .name(format!("qz-tun-{ch}"))
                        .spawn(move || {
                            let mut buf = vec![0u8; 16 * 1024];
                            loop {
                                match std::io::Read::read(&mut rd, &mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        let m = TunnelMsg::Data { ch, bytes: buf[..n].to_vec() };
                                        {
                        let p = qzoj_proto::serialize(&m);
                                            if out2.send_raw(Kind::Tunnel, &p).is_err() {
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                            if let Ok(mut m) = map.lock() {
                                m.remove(&ch);
                            }
                            let m = TunnelMsg::Close { ch, reason: "上游已关闭".into() };
                            {
                        let p = qzoj_proto::serialize(&m);
                                let _ = out2.send_raw(Kind::Tunnel, &p);
                            }
                        })
                        .ok();
                }
            }
        }
        TunnelMsg::Data { ch, bytes } => {
            if let Ok(mut m) = tunnels.lock() {
                if let Some(s) = m.get_mut(&ch) {
                    use std::io::Write;
                    if s.write_all(&bytes).is_err() {
                        m.remove(&ch);
                    }
                }
            }
        }
        TunnelMsg::Close { ch, .. } => {
            if let Ok(mut m) = tunnels.lock() {
                m.remove(&ch);
            }
        }
        TunnelMsg::Opened { .. } => {}
    }
}

/* ==========================================================================
   主控端
   ========================================================================== */

pub struct ViewerStats {
    pub fps: f32,
    pub kbps: f32,
    pub frames: u64,
}

#[cfg(windows)]
#[derive(Default)]
struct PairingState {
    available: bool,
    pending: Option<([u8; 16], mpsc::SyncSender<Option<[u8; 32]>>)>,
}

#[cfg(windows)]
pub(crate) struct PairingTicket {
    pub request: [u8; 16],
    pub pin: u16,
    pub certificate: [u8; 32],
    pub deadline: Instant,
    outbox: super::transport::Outbox,
    active: bool,
}

#[cfg(windows)]
impl PairingTicket {
    pub fn complete(mut self) { self.active = false; }
}

#[cfg(windows)]
impl Drop for PairingTicket {
    fn drop(&mut self) {
        if self.active {
            let _ = self.outbox.try_send_raw(Kind::Control, &serialize(&Control::CancelStreamPairing { request: self.request }));
        }
    }
}

pub struct Viewer {
    pub(crate) peer_closed: Arc<AtomicBool>,
    sunshine: sunshine_stream::Endpoint,
    #[cfg(windows)]
    pairing: Arc<Mutex<PairingState>>,
    host_permissions: Arc<Mutex<Option<HostPermissions>>>,
    stop: Arc<AtomicBool>,
    #[cfg(test)]
    inputs: Option<Arc<InputQueue>>,
    input_fault: Arc<AtomicBool>,
    /// 控制指令（画质/关键帧/断开）走这里，与输入事件分开
    control_tx: Sender<Control>,
    canvas: Option<Arc<Mutex<Canvas>>>,
    fps: Arc<AtomicU32>,
    kbps: Arc<AtomicU32>,
    sent: Arc<super::transport::AtomicCounter>,
    recv: Arc<super::transport::AtomicCounter>,
    /// 链路往返延迟（毫秒），由 Ping/Pong 测得
    rtt: Arc<AtomicU32>,
    /// 最近一次 Ping 发出的本地时刻（毫秒），收到 Pong 时算差
    ping_sent: Arc<AtomicU64>,
    /// 发件箱（文件传输用）
    outbox: super::transport::Outbox,
    /// 终端 / 转发的报文先堆在这里，交 UI 线程取走
    tools_rx: Mutex<mpsc::Receiver<(Kind, Vec<u8>)>>,
    pub screen: (u32, u32),
}

impl Viewer {
    pub fn is_stream_only(&self) -> bool { self.canvas.is_none() }

    pub fn start_sunshine_stream_async(&self) -> mpsc::Receiver<Result<(),String>> { self.sunshine.start() }
    pub fn start_sunshine_stream(&self) -> Result<(),String> {
        self.start_sunshine_stream_async().recv_timeout(Duration::from_secs(4)).map_err(|_| "串流启动超时或会话结束".to_string())?
    }
    pub fn sunshine_starter(&self) -> impl FnOnce() -> Result<(),String> + Send + 'static {
        let endpoint = self.sunshine.clone();
        move || endpoint.start().recv_timeout(Duration::from_secs(4)).map_err(|_| "串流启动超时或会话结束".to_string())?
    }

    #[cfg(windows)]
    pub(crate) fn supports_app_pairing(&self) -> bool {
        self.pairing.lock().unwrap().available
    }

    #[cfg(windows)]
    pub(crate) fn pairing_alive(&self) -> impl Fn() -> bool + Clone + Send + 'static {
        let stop = self.stop.clone();
        let grants = self.host_permissions.clone();
        move || !stop.load(Ordering::Acquire) && grants.lock().unwrap().is_some_and(|p| p.sunshine_stream)
    }

    #[cfg(windows)]
    pub(crate) fn pairing_starter(&self) -> impl FnOnce() -> Result<PairingTicket, String> + Send + 'static {
        let state = self.pairing.clone();
        let outbox = self.outbox();
        let live = self.pairing_alive();
        move || {
            if !live() { return Err("请先连接并获得电脑端授权".into()); }
            let request = qzoj_proto::crypto::random_secret()[..16].try_into().unwrap();
            let pin = loop {
                let candidate = u16::from_be_bytes(qzoj_proto::crypto::random_secret()[..2].try_into().unwrap());
                if candidate < 60000 { break candidate % 10000; }
            };
            let (tx, rx) = mpsc::sync_channel(1);
            {
                let mut state = state.lock().unwrap();
                if !state.available || state.pending.is_some() { return Err("当前无法发起应用内配对".into()); }
                state.pending = Some((request, tx));
            }
            let result = (|| {
                let payload = zeroize::Zeroizing::new(serialize(&Control::RequestStreamPairing { request, pin }));
                outbox.try_send_raw(Kind::Control, &payload)?;
                let deadline = Instant::now() + Duration::from_secs(48);
                while live() && Instant::now() < deadline {
                    match rx.recv_timeout(Duration::from_millis(150)) {
                        Ok(Some(certificate)) if live() => return Ok(PairingTicket {
                            request, pin, certificate, deadline: Instant::now() + Duration::from_secs(20),
                            outbox: outbox.clone(), active: true,
                        }),
                        Ok(_) => return Err("电脑端取消了配对或共享未就绪".into()),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                Err("等待电脑端确认配对超时或通道已断开".into())
            })();
            state.lock().unwrap().pending.take();
            if result.is_err() {
                let _ = outbox.try_send_raw(Kind::Control, &serialize(&Control::CancelStreamPairing { request }));
            }
            result
        }
    }

    /// 起一个主控端会话。`conn` 已经建好（P2P 或中继都行）。
    #[cfg(test)]
    pub fn start(conn: Conn, screen: (u32, u32), codec: u8, stop: Arc<AtomicBool>) -> Viewer {
        Self::start_for_peer(conn, screen, codec, stop, String::new(), 0)
    }

    pub fn start_for_peer(conn: Conn, screen: (u32, u32), codec: u8, stop: Arc<AtomicBool>, host_id: String, session: SessionId) -> Viewer {
        #[cfg(test)]
        let stream_only = codec == CODEC_SUNSHINE;
        #[cfg(not(test))]
        debug_assert_eq!(codec, CODEC_SUNSHINE);
        #[cfg(not(test))]
        let canvas: Option<Arc<Mutex<Canvas>>> = None;
        #[cfg(test)]
        let canvas = (!stream_only).then(|| Arc::new(Mutex::new(Canvas {
            cursor_embedded: false,
            cursor: RemoteCursor::default(),
            width: screen.0.max(1),
            height: screen.1.max(1),
            pixels: Vec::new(),
            version: 0,
            at: Instant::now(),
            frames: 0,
            keys: 0,
        })));
        #[cfg(test)]
        let inputs = (!stream_only).then(|| Arc::new(InputQueue::default()));
        let input_fault = Arc::new(AtomicBool::new(false));
        let (ctrl_tx, ctrl_rx) = mpsc::channel::<Control>();
        let host_permissions = Arc::new(Mutex::new(None::<HostPermissions>));
        #[cfg(windows)]
        let pairing = Arc::new(Mutex::new(PairingState::default()));
        let peer_closed = Arc::new(AtomicBool::new(false));
        let stream_out = conn.outbox();
        let sunshine = sunshine_stream::Endpoint::new(false, stop.clone(), move |p| stream_out.send_sunshine(p));
        let (tools_tx, tools_rx) = mpsc::channel::<(Kind, Vec<u8>)>();
        let fps = Arc::new(AtomicU32::new(0));
        let kbps = Arc::new(AtomicU32::new(0));
        let sent = conn.sent.clone();
        let recv = conn.recv.clone();
        let out = conn.outbox();
        #[cfg(test)]
        if !stream_only {
            let _ = out.send_raw(Kind::Control, &serialize(&Control::CursorSubscribe));
        }
        let rtt = Arc::new(AtomicU32::new(u32::MAX));
        let ping_sent = Arc::new(AtomicU64::new(0));
        #[cfg(test)]
        let (input_delay_tx, input_delay_rx) = mpsc::sync_channel::<(Duration, Duration)>(1);
        crate::app::log_line("会话接收启动");

        // ---- 控制指令发送线程：定期 Ping 测延迟 ----
        {
            let ping_out = out.clone();
            let ping_stop = stop.clone();
            let ping_at = ping_sent.clone();
            thread::Builder::new()
                .name("qz-ping".into())
                .spawn(move || {
                    let mut last = Instant::now();
                    while !ping_stop.load(Ordering::Relaxed) {
                        if last.elapsed() >= Duration::from_secs(1) {
                            last = Instant::now();
                            #[cfg(test)]
                            if let Ok((input_wait, outbox_wait)) = input_delay_rx.try_recv() {
                                crate::app::log_line(&format!(
                                    "输入发送积压：本地队列 {} ms，发件箱提交 {} ms",
                                    input_wait.as_millis(), outbox_wait.as_millis(),
                                ));
                            }
                            let t = now_millis();
                            ping_at.store(t, Ordering::Relaxed);
                            let p = qzoj_proto::serialize(&Control::Ping(t));
                            let _ = ping_out.send_raw(Kind::Control, &p);
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                })
                .ok();
        }

        // ---- 剪贴板轮询线程：本机变了就发给对端 ----
        {
            let stop = stop.clone();
            let out = out.clone();
            let grants = host_permissions.clone();
            thread::Builder::new()
                .name("qz-view-clip".into())
                .spawn(move || {
                    let mut last = None;
                    while !stop.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(600));
                        if stop.load(Ordering::Acquire) { break; }
                        if !grants.lock().unwrap().is_some_and(|p| p.clipboard) { continue; }
                        let cur = crate::clipboard::get();
                        let changed = last.replace(cur.clone()).is_some_and(|old| old != cur);
                        if changed && !cur.is_empty() {
                            let msg = ClipboardMsg { text: cur };
                            let _ = out.send_raw(Kind::Clipboard, &qzoj_proto::serialize(&msg));
                        }
                    }
                })
                .ok();
        }

        // ---- 控制指令发送线程 ----
        {
            let stop = stop.clone();
            let out = out.clone();
            thread::Builder::new()
                .name("qz-view-ctrl".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        match ctrl_rx.recv_timeout(Duration::from_millis(120)) {
                            Ok(c) => {
                                // send_raw 会自己加帧头，这里只放 bincode 负载
                                let payload = qzoj_proto::serialize(&c);
                                if let Err(e) = out.send_raw(Kind::Control, &payload) {
                                    crate::app::log_line(&format!("控制指令发送失败：{e}"));
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(_) => break,
                        }
                    }
                })
                .ok();
        }

        // ---- 会话接收线程 ----
        {
            #[cfg(test)]
            let canvas = canvas.clone();
            let stop = stop.clone();
            #[cfg(test)]
            let kbps = kbps.clone();
            let stream_rx = sunshine.clone();
            let mut conn = conn;
            #[cfg(test)]
            let fps = fps.clone();
            #[cfg(test)]
            let mut video_bytes = 0u64;
            let grants = host_permissions.clone();
            #[cfg(windows)]
            let pairing_state = pairing.clone();
            let closed = peer_closed.clone();
            let ping_sent_rcv = ping_sent.clone();
            let rtt_rcv = rtt.clone();
            thread::Builder::new()
                .name("qz-view-recv".into())
                .spawn(move || {
                    #[cfg(test)]
                    let mut got = 0u32;
                    #[cfg(test)]
                    let mut tiled_refresh = false;
                    #[cfg(test)]
                    let mut timings = if stream_only { None } else { VideoTimings::enabled("decode/canvas_lock/canvas_write") };
                    #[cfg(test)]
                    let mut last_stat = Instant::now();
                    #[cfg(test)]
                    let mut dec = (!stream_only).then(|| super::videodec::Decoder::new(codec));
                    let mut recv_files = crate::file_transfer::Receiver::new(crate::file_transfer::progress_map());
                    let file_out = conn.outbox();
                    let tools_tx = tools_tx.clone();
                    loop {
                        if stop.load(Ordering::Relaxed) || !conn.alive() {
                            break;
                        }
                        match conn.recv_timeout(Duration::from_millis(50)).ok() {
                            Some((Kind::SunshineStream, payload)) => stream_rx.receive(payload),
                            #[cfg(test)]
                            Some((Kind::Video, payload)) => {
                                let (Some(dec), Some(canvas)) = (&mut dec, &canvas) else { continue };
                                let Ok(vf) = decode::<VideoFrame>(&payload) else { continue };
                                video_bytes += vf.data.len() as u64;
                                if !valid_video_size(vf.screen_w, vf.screen_h) || vf.w == 0 || vf.h == 0
                                    || vf.x.checked_add(vf.w).map_or(true, |r| r > vf.screen_w)
                                    || vf.y.checked_add(vf.h).map_or(true, |b| b > vf.screen_h) { continue; }
                                // H.264 需要连续喂，解码器要在循环外持住
                                let started = timings.as_ref().map(|_| Instant::now());
                                let Ok(Some(img)) = dec.decode(&vf.data) else { continue };
                                if img.width < vf.w || img.width > vf.w + 1 || img.height < vf.h || img.height > vf.h + 1 { continue; }
                                let decoded = started.map(|_| Instant::now());
                                let mut c = canvas.lock().unwrap();
                                let locked = started.map(|_| Instant::now());
                                if vf.x == 0 && vf.y == 0 && (img.width, img.height) == (vf.screen_w, vf.screen_h) {
                                    c.width = img.width;
                                    c.height = img.height;
                                    c.pixels = img.pixels;
                                } else {
                                    if c.width != vf.screen_w || c.height != vf.screen_h || c.pixels.is_empty() {
                                        c.width = vf.screen_w;
                                        c.height = vf.screen_h;
                                        c.pixels = [16, 18, 22, 255].repeat((c.width * c.height) as usize);
                                    }
                                    blit(&mut c, &img, vf.x, vf.y);
                                }
                                if vf.key {
                                    c.keys += 1;
                                    tiled_refresh = vf.x == 0 && vf.y == 0 && (vf.w, vf.h) != (vf.screen_w, vf.screen_h);
                                }
                                if tiled_refresh && (vf.x + vf.w != vf.screen_w || vf.y + vf.h != vf.screen_h) {
                                    continue;
                                }
                                tiled_refresh = false;
                                c.version = c.version.wrapping_add(1);
                                c.at = Instant::now();
                                c.frames += 1;
                                drop(c);
                                if let (Some(t), Some(a), Some(b), Some(d)) = (&mut timings, started, decoded, locked) {
                                    t.record([b - a, d - b, d.elapsed()]);
                                }
                                got += 1;
                            }
                            Some((Kind::Bye, _)) => {
                                closed.store(true, Ordering::Release);
                                stop.store(true, Ordering::Relaxed);
                                break;
                            }
                            Some((Kind::Control, payload)) => {
                                let control = decode::<Control>(&payload);
                                #[cfg(windows)]
                                if grants.lock().unwrap().is_some_and(|p| p.sunshine_stream) {
                                    match &control {
                                        Ok(Control::StreamPairingAvailable) => pairing_state.lock().unwrap().available = true,
                                        Ok(Control::StreamPairingReady { request, certificate_sha256 }) => {
                                            let guard = pairing_state.lock().unwrap();
                                            if let Some((_, tx)) = guard.pending.as_ref().filter(|(id, _)| id == request) {
                                                let _ = tx.try_send(Some(*certificate_sha256));
                                            }
                                        }
                                        Ok(Control::StreamPairingFailed { request }) => {
                                            let guard = pairing_state.lock().unwrap();
                                            if let Some((_, tx)) = guard.pending.as_ref().filter(|(id, _)| id == request) {
                                                let _ = tx.try_send(None);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                if matches!(control, Ok(Control::Disconnect)) {
                                    closed.store(true, Ordering::Release);
                                    break;
                                }
                                if let Ok(Control::DeviceChallenge(challenge)) = control {
                                    let bound = qzoj_proto::crypto::bound_device_challenge(&challenge, &host_id, session);
                                    if let Ok(proof) = crate::identity::sign_challenge(&bound) {
                                        let _ = file_out.send_raw(Kind::Control, &serialize(&proof));
                                        #[cfg(test)]
                                        if !stream_only {
                                            let _ = file_out.send_raw(Kind::Control, &serialize(&Control::CursorSubscribe));
                                        }
                                    }
                                } else if let Ok(Control::HostPermissions(p)) = control {
                                    *grants.lock().unwrap() = Some(p);
                                } else if let Ok(Control::CursorEmbedded | Control::CursorFeedback(_)) = &control {
                                    #[cfg(test)]
                                    if let Some(canvas) = &canvas {
                                        let mut c = canvas.lock().unwrap();
                                        if let Ok(Control::CursorFeedback(update)) = control {
                                            let version = c.version;
                                            if c.cursor.apply(update, version) { c.cursor_embedded = false; }
                                        } else {
                                            c.cursor_embedded = true;
                                            c.cursor = RemoteCursor::default();
                                        }
                                    }
                                } else if let Ok(Control::Pong(t)) = control {
                                    let sent_at = ping_sent_rcv.load(Ordering::Relaxed);
                                    if t <= sent_at && sent_at - t < 30_000 {
                                        let d = now_millis().saturating_sub(t);
                                        rtt_rcv.store(d.min(u32::MAX as u64) as u32, Ordering::Relaxed);
                                    }
                                }
                            }
                            Some((Kind::Clipboard, payload)) => {
                                if let Ok(msg) = decode::<ClipboardMsg>(&payload) {
                                    if !msg.text.is_empty() {
                                        crate::clipboard::set(&msg.text);
                                    }
                                }
                            }
                            Some((Kind::FileOffer, payload)) => {
                                if let Ok(msg) = decode::<FileOffer>(&payload) {
                                    recv_files.on_offer(msg, &file_out);
                                }
                            }
                            Some((Kind::FileChunk, payload)) => {
                                if let Ok(msg) = decode::<FileChunk>(&payload) {
                                    recv_files.on_chunk(msg, &file_out);
                                }
                            }
                            Some((Kind::FileAck, payload)) => {
                                if let Ok(msg) = decode::<FileAck>(&payload) {
                                    recv_files.on_ack(msg);
                                }
                            }
                            // 终端与转发：不在网络线程里处理，转给 UI 线程，
                            // 因为真正的读写在 TermClient / Forward 里，它们要在主线程改状态
                            Some((k, payload)) => {
                                if k == Kind::Terminal || k == Kind::Tunnel {
                                    let _ = tools_tx.send((k, payload));
                                }
                            }
                            None => {}
                        }
                        #[cfg(test)]
                        if !stream_only && last_stat.elapsed() >= Duration::from_secs(1) {
                            let el = last_stat.elapsed();
                            let f = got as f32 / el.as_secs_f32();
                            fps.store((f * 10.0) as u32, Ordering::Relaxed);
                            let bytes = std::mem::take(&mut video_bytes);
                            kbps.store(((bytes as f64 * 8.0) / el.as_secs_f64() / 1000.0) as u32, Ordering::Relaxed);
                            got = 0;
                            last_stat = Instant::now();
                        }
                    }
                    conn.close();
                    #[cfg(test)]
                    if let Some(canvas) = canvas { canvas.lock().unwrap().cursor = RemoteCursor::default(); }
                    stop.store(true, Ordering::Relaxed);
                })
                .ok();
        }
        // ---- 发输入线程 ----
        #[cfg(test)]
        if let Some(inputs) = &inputs {
            let send_stop = stop.clone();
            let out = out.clone();
            let send_inputs = inputs.clone();
            let send_fault = input_fault.clone();
            let worker = thread::Builder::new().name("qz-view-send".into()).spawn(move || {
                let mut last_queue_log = None::<Instant>;
                while let Some((queued_at, event)) = send_inputs.pop(&send_stop) {
                    let send_started = Instant::now();
                    if out.send(&Msg::Input(InputEvent { kind: event })).is_err() {
                        send_fault.store(true, Ordering::Release);
                        send_stop.store(true, Ordering::Release);
                        break;
                    }
                    let enqueued_at = Instant::now();
                    let input_wait = send_started - queued_at;
                    let outbox_wait = enqueued_at - send_started;
                    if enqueued_at - queued_at >= Duration::from_millis(100)
                        && last_queue_log.map_or(true, |last| enqueued_at - last >= Duration::from_secs(5))
                    {
                        last_queue_log = Some(enqueued_at);
                        let _ = input_delay_tx.try_send((input_wait, outbox_wait));
                    }
                }
            });
            if worker.is_err() {
                input_fault.store(true, Ordering::Release);
                stop.store(true, Ordering::Release);
            }
        }

        Viewer {
            peer_closed,
            sunshine,
            host_permissions,
            #[cfg(windows)]
            pairing,
            stop,
            #[cfg(test)]
            inputs,
            input_fault,
            control_tx: ctrl_tx,
            canvas,
            fps,
            kbps,
            sent,
            recv,
            rtt,
            ping_sent,
            outbox: out.clone(),
            tools_rx: Mutex::new(tools_rx),
            screen,
        }
    }

    pub fn outbox(&self) -> super::transport::Outbox {
        self.outbox.clone()
    }

    pub fn host_permissions(&self) -> Option<HostPermissions> { *self.host_permissions.lock().unwrap() }

    /// 取走积压的终端 / 转发报文（每帧一次，最多 256 条，免得一条慢连接噎住界面）
    pub fn drain_tools(&self) -> Vec<(Kind, Vec<u8>)> {
        let mut out = Vec::new();
        if let Ok(rx) = self.tools_rx.lock() {
            while out.len() < 256 {
                match rx.try_recv() {
                    Ok(v) => out.push(v),
                    Err(_) => break,
                }
            }
        }
        out
    }

    pub fn input(&self, event: InputKind) {
        #[cfg(not(test))]
        let _ = event;
        #[cfg(test)]
        if !self.expired() && self.inputs.as_ref().is_some_and(|queue| !queue.push(event)) {
            self.input_fault.store(true, Ordering::Release);
            self.stop.store(true, Ordering::Release);
        }
    }

    pub fn input_failed(&self) -> bool {
        self.input_fault.load(Ordering::Acquire)
    }

    /// 发控制指令（画质、关键帧等）
    pub fn control(&self, c: Control) {
        if self.is_stream_only() && !matches!(c, Control::Disconnect | Control::Ping(_) | Control::Pong(_)) { return; }
        let _ = self.control_tx.send(c);
    }

    /// 当前链路延迟（毫秒）
    pub fn rtt_ms(&self) -> Option<u32> {
        let value = self.rtt.load(Ordering::Relaxed);
        (value != u32::MAX).then_some(value)
    }

    /// 取画布副本（只有版本变了才需要调用方重传纹理）
    pub fn snapshot(&self) -> Option<(u64, u32, u32, Vec<u8>)> {
        let c = self.canvas.as_ref()?.lock().ok()?;
        if c.pixels.is_empty() {
            return None;
        }
        Some((c.version, c.width, c.height, c.pixels.clone()))
    }

    pub fn version(&self) -> u64 {
        self.with_canvas(|c| c.version).unwrap_or(0)
    }

    /// 直接读画布，不拷贝。用完要尽快放手（持锁期间别做重活）
    pub fn with_canvas<R>(&self, f: impl FnOnce(&Canvas) -> R) -> Option<R> {
        self.canvas.as_ref()?.lock().ok().map(|c| f(&c))
    }

    pub fn video_bitrate_kbps(&self) -> u64 {
        self.kbps.load(Ordering::Relaxed) as u64
    }

    pub fn stats(&self) -> ViewerStats {
        let frames = self.with_canvas(|c| c.frames).unwrap_or(0);
        ViewerStats {
            fps: self.fps.load(Ordering::Relaxed) as f32 / 10.0,
            kbps: self.kbps.load(Ordering::Relaxed) as f32,
            frames,
        }
    }

    /// 已发 / 已收字节（累计）
    pub fn totals(&self) -> (u64, u64) {
        (self.sent.total(), self.recv.total())
    }

    /// 后台线程是不是已经全部退出
    pub fn expired(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}


#[cfg(test)]
/// 把解码出来的小图贴到大画布上
fn blit(c: &mut Canvas, img: &jpegdec::Decoded, x0: u32, y0: u32) {
    let cw = c.width;
    let ch = c.height;
    for y in 0..img.height {
        let dy = y0 + y;
        if dy >= ch {
            break;
        }
        let src_start = (y * img.width * 4) as usize;
        let dst_start = ((dy * cw + x0) * 4) as usize;
        let n = (img.width.min(cw.saturating_sub(x0)) * 4) as usize;
        if n == 0 || src_start + n > img.pixels.len() || dst_start + n > c.pixels.len() {
            continue;
        }
        c.pixels[dst_start..dst_start + n].copy_from_slice(&img.pixels[src_start..src_start + n]);
    }
}

/* ==========================================================================
   连接建立：先试直连，再退中继
   ========================================================================== */

/// 握手用的密码摘要。实现放在 `shared`，安卓端用的是同一份，
/// 两端算法必须逐字节一致，各写一份迟早对不上。
pub fn auth_digest(pwd: &str, session: SessionId) -> [u8; 32] {
    qzoj_proto::crypto::auth_digest(pwd, session)
}

fn legacy_fixture(codecs: u8) -> bool {
    cfg!(test) && matches!(codecs, CODEC_JPEG | CODEC_H264 | CODEC_ALL)
}

/// 主控端握手：认证并确认纯桥接协议，旧编码仅供测试夹具。
///
/// 这一步是**假直连的唯一可靠判据**。只验证 TCP 能不能连上是不够的：
/// 服务端给的公网地址在 NAT 后面，端口往往指向别人家的设备，
/// TCP 三次握手照样成功，但对面根本不是轻舟——旧代码就是这么"连上了"然后黑屏。
pub fn handshake_viewer(
    conn: &mut Conn,
    session: SessionId,
    pwd: &str,
    viewer_name: &str,
    codecs: u8,
    timeout: Duration,
) -> Result<(u32, u32, u8), String> {
    if codecs != CODEC_SUNSHINE && !legacy_fixture(codecs) {
        return Err("仅支持 Sunshine 纯桥接会话".into());
    }
    // 认证通过后对方可能立即发送加密控制报文。
    let key = qzoj_proto::crypto::derive_key(pwd, session);
    conn.enable_e2ee(&key, true);

    conn.send(&Msg::Auth(Auth {
        session,
        digest: auth_digest(pwd, session),
        viewer_name: viewer_name.to_string(),
        viewer_platform: Platform::current(),
        // 纯桥接是独立模式，不与旧编码位混用。
        codecs,
    }))?;

    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("握手超时：对方没有回应认证".into());
        }
        match conn.recv_timeout(remaining) {
            Ok((Kind::AuthAck, payload)) => {
                let ack: AuthAck = decode(&payload).map_err(|e| format!("认证应答解析失败：{e}"))?;
                if !ack.ok {
                    return Err(if ack.reason.is_empty() {
                        "对方拒绝了本次连接".into()
                    } else {
                        ack.reason
                    });
                }
                if codecs == CODEC_SUNSHINE {
                    if ack.codec != CODEC_SUNSHINE || ack.screen != (0, 0) {
                        return Err("对方不支持 Sunshine 纯桥接，请升级被控端".into());
                    }
                    return Ok((0, 0, CODEC_SUNSHINE));
                }
                #[cfg(test)]
                if matches!(ack.codec, CODEC_JPEG | CODEC_H264) && codecs & ack.codec != 0 {
                    return Ok((ack.screen.0, ack.screen.1, ack.codec));
                }
                return Err("对方返回了不兼容的会话模式".into());
            }
            Ok((Kind::Bye, _)) => return Err("对方已断开".into()),
            // 握手期间混进来的其他报文直接丢掉，不能当成功
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("握手期间连接断开".into()),
        }
    }
}

/// 被控端握手：确认连上来的人就是本次会话的主控端，否则一律不开屏。
///
/// 旧实现在 `Listener` 收到**任何** TCP 连接后直接起 `Host` 抓屏发送，
/// 既没有校验密码也没有校验会话号——任何人 telnet 到 21118 就能看屏幕，
/// 而且会抢占 `active`，让真正的主控端收到"已有会话进行中，忽略新的连接"。
pub fn handshake_host(
    conn: &mut Conn,
    expect_session: Option<SessionId>,
    pwd: &str,
    screen: (u32, u32),
    timeout: Duration,
) -> Result<u8, String> {
    handshake_host_auth(conn, expect_session, pwd, || screen, timeout).map(|(codec, _)| codec)
}

/// 与 [`handshake_host`] 相同，但把通过认证的发起方身份带回来。
/// 局域网无信令直连没有 `Incoming` 可查，被控端只能从这里拿到设备名。
pub fn handshake_host_auth(
    conn: &mut Conn,
    expect_session: Option<SessionId>,
    pwd: &str,
    screen: impl FnOnce() -> (u32, u32),
    timeout: Duration,
) -> Result<(u8, Auth), String> {
    handshake_host_with_passwords(conn, expect_session, &[pwd], screen, timeout)
}

/// The caller supplies only the current, unexpired one-time LAN codes.
pub fn handshake_host_lan(
    conn: &mut Conn,
    codes: &[&str],
    screen: impl FnOnce() -> (u32, u32),
    timeout: Duration,
) -> Result<(u8, Auth), String> {
    handshake_host_with_passwords(conn, None, codes, screen, timeout)
}

fn handshake_host_with_passwords(
    conn: &mut Conn,
    expect_session: Option<SessionId>,
    passwords: &[&str],
    screen: impl FnOnce() -> (u32, u32),
    timeout: Duration,
) -> Result<(u8, Auth), String> {
    let deadline = Instant::now() + timeout;
    let auth: Auth = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("握手超时：对方没有发认证".into());
        }
        match conn.recv_timeout(remaining) {
            Ok((Kind::Auth, payload)) => {
                break decode::<Auth>(&payload).map_err(|e| format!("认证报文解析失败：{e}"))?
            }
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("握手期间连接断开".into()),
        }
    };

    // 会话号必须对得上。数据端口是公开监听的，只有本机正在等的那个会话才放行。
    if let Some(want) = expect_session {
        if auth.session != want {
            let _ = conn.send(&Msg::AuthAck(AuthAck {
                ok: false,
                reason: "会话号不符".into(),
                screen: (0, 0),
                codec: qzoj_proto::CODEC_JPEG,
            }));
            return Err(format!("会话号不符（收到 {}，本机等 {}）", auth.session, want));
        }
    }

    let Some(pwd) = passwords.iter().copied().find(|pwd| auth.digest == auth_digest(pwd, auth.session)) else {
        let _ = conn.send(&Msg::AuthAck(AuthAck {
            ok: false,
            reason: "密码不正确".into(),
            screen: (0, 0),
            codec: qzoj_proto::CODEC_JPEG,
        }));
        return Err("对方密码摘要不正确".into());
    };

    // 校验通过才启用加密，之后双向都是密文
    let key = qzoj_proto::crypto::derive_key(pwd, auth.session);
    conn.enable_e2ee(&key, false);

    let (codec, screen) = if auth.codecs == CODEC_SUNSHINE {
        (CODEC_SUNSHINE, (0, 0))
    } else if legacy_fixture(auth.codecs) {
        let codec = if auth.codecs & CODEC_H264 != 0 { CODEC_H264 } else { CODEC_JPEG };
        (codec, screen())
    } else {
        let reason = "仅支持 Sunshine 纯桥接，请升级主控端";
        conn.send(&Msg::AuthAck(AuthAck {
            ok: false, reason: reason.into(), screen: (0, 0), codec: CODEC_SUNSHINE,
        }))?;
        return Err(reason.into());
    };

    conn.send(&Msg::AuthAck(AuthAck {
        ok: true,
        reason: String::new(),
        screen,
        codec,
    }))?;
    Ok((codec, auth))
}

/// Establish direct TCP candidates, then authenticate one at a time until a path succeeds.
pub fn try_direct(
    candidates: &[String],
    session: SessionId,
    pwd: &str,
    viewer_name: &str,
) -> Option<(Conn, (u32, u32), u8, Instant)> {
    try_direct_with_progress(candidates, session, pwd, viewer_name, || {}).ok()
}

pub enum DirectFailure {
    Unreachable,
    Authentication(String),
}

pub fn try_direct_with_progress(
    candidates: &[String],
    session: SessionId,
    pwd: &str,
    viewer_name: &str,
    on_tcp: impl Fn(),
) -> Result<(Conn, (u32, u32), u8, Instant), DirectFailure> {
    let mut failure = DirectFailure::Unreachable;
    for (stream, started) in qzoj_proto::endpoint::direct_connections(candidates) {
        let Ok(peer) = stream.peer_addr() else { continue };
        let mut conn = Conn::adopt(stream, super::transport::Path::direct(peer.ip()));
        on_tcp();
        match handshake_viewer(&mut conn, session, pwd, viewer_name, CODEC_SUNSHINE, Duration::from_millis(1500)) {
            Ok((w, h, codec)) => return Ok((conn, (w, h), codec, started)),
            Err(e) => {
                crate::app::log_line(&format!("{peer} 握手未通过（{e}），丢弃这条候选"));
                conn.close();
                if !matches!(failure, DirectFailure::Authentication(ref reason) if reason == "密码不正确") {
                    failure = DirectFailure::Authentication(e);
                }
            }
        }
    }
    Err(failure)
}

pub fn is_private(addr: &str) -> bool {
    use qzoj_proto::endpoint::{direct_network, DirectNetwork};
    addr.parse::<std::net::SocketAddr>().is_ok_and(|addr| direct_network(addr.ip()) == DirectNetwork::Lan)
}



/// Unix 毫秒时间戳（Ping/Pong 用）
fn now_millis() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/* ==========================================================================
   数据通道握手的回归护栏
   ========================================================================== */

#[cfg(test)]
mod handshake_tests {
    use super::*;
    use crate::net::transport::Path;
    use std::net::{TcpListener, TcpStream};

    /// 建一对回环连接：第一个是主控端（发起方），第二个是被控端
    fn pair() -> (Conn, Conn) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let t = std::thread::spawn(move || l.accept().unwrap().0);
        let c = TcpStream::connect(addr).unwrap();
        let s = t.join().unwrap();
        (Conn::adopt(c, Path::Lan), Conn::adopt(s, Path::Lan))
    }

    const SID: SessionId = 0x5A5A_1234_5678;

    #[test]
    fn handshake_passes_with_right_password() {
        let (mut viewer, mut host) = pair();
        let host_thread = std::thread::spawn(move || {
            handshake_host(&mut host, Some(SID), "abc123", (1280, 720), Duration::from_secs(2))
        });
        let (w, h, codec) =
            handshake_viewer(&mut viewer, SID, "abc123", "测试机", qzoj_proto::CODEC_ALL, Duration::from_secs(2)).unwrap();
        // 屏幕尺寸必须由被控端如实回报，主控端不再自己瞎猜
        assert_eq!((w, h), (1280, 720));
        // 双方都支持 H.264 时应当协商到 H.264
        assert_eq!(codec, qzoj_proto::CODEC_H264);
        assert!(host_thread.join().unwrap().is_ok());
    }

    #[test]
    fn handshake_rejects_wrong_password() {
        let (mut viewer, mut host) = pair();
        let host_thread = std::thread::spawn(move || {
            handshake_host(&mut host, Some(SID), "right-pwd", (1024, 768), Duration::from_secs(2))
        });
        let err = handshake_viewer(&mut viewer, SID, "wrong-pwd", "测试机", qzoj_proto::CODEC_ALL, Duration::from_secs(2))
            .unwrap_err();
        assert!(err.contains("密码"), "实际错误：{err}");
        assert!(host_thread.join().unwrap().is_err());
    }

    #[test]
    fn handshake_rejects_session_mismatch() {
        let (mut viewer, mut host) = pair();
        let host_thread = std::thread::spawn(move || {
            handshake_host(&mut host, Some(SID), "abc123", (1024, 768), Duration::from_secs(2))
        });
        // 端口是公开监听的，拿别的会话号来连必须被拒
        let err = handshake_viewer(&mut viewer, SID ^ 1, "abc123", "陌生设备", qzoj_proto::CODEC_ALL, Duration::from_secs(2))
            .unwrap_err();
        assert!(err.contains("会话号"), "实际错误：{err}");
        assert!(host_thread.join().unwrap().is_err());
    }

    #[test]
    fn host_times_out_when_peer_says_nothing() {
        // 模拟端口扫描：TCP 连上了但一个字节都不发
        let (_viewer, mut host) = pair();
        let r = handshake_host(&mut host, Some(SID), "abc123", (1024, 768), Duration::from_millis(300));
        assert!(r.is_err());
    }

    #[test]
    fn digest_is_bound_to_session() {
        // 同一密码在不同会话下必须算出不同摘要，否则跨会话重放就成立了
        assert_ne!(auth_digest("abc123", 1), auth_digest("abc123", 2));
        assert_ne!(auth_digest("abc123", 1), qzoj_proto::crypto::derive_key("abc123", 1));
    }
}

/// 会话层端到端：真实抓屏 → 差分编码 → 传输 → 解码 → 画布。
/// 不起信令、不开界面，直接把 Host 和 Viewer 用一条回环连接对接。
#[cfg(test)]
mod session_e2e_tests {
    use super::*;
    use crate::net::transport::Path;
    use std::net::{TcpListener, TcpStream};

    fn pair() -> (Conn, Conn) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let t = std::thread::spawn(move || l.accept().unwrap().0);
        let c = TcpStream::connect(addr).unwrap();
        let s = t.join().unwrap();
        (Conn::adopt(c, Path::Lan), Conn::adopt(s, Path::Lan))
    }

    include!("session/sunshine_tests.rs");

    /// Run in release mode on a local desktop with --ignored --nocapture.
    /// Hold the encoder result at unchanged to isolate capture and polling cost.
    #[test]
    #[ignore]
    fn capture_idle_probe_benchmark() {
        #[cfg(windows)]
        fn process_cpu_ms() -> f64 {
            #[link(name = "kernel32")]
            extern "system" {
                fn GetCurrentProcess() -> isize;
                fn GetProcessTimes(process: isize, created: *mut u64, exited: *mut u64,
                    kernel: *mut u64, user: *mut u64) -> i32;
            }
            let (mut created, mut exited, mut kernel, mut user) = (0, 0, 0, 0);
            // FILETIME is two DWORDs in units of 100 ns. The process handle is borrowed.
            unsafe {
                assert_ne!(GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited,
                    &mut kernel, &mut user), 0);
            }
            (kernel + user) as f64 / 10_000.0
        }
        let mut cap = platform::capturer();
        for paced in [false, true, true, false] {
            #[cfg(windows)]
            let cpu = process_cpu_ms();
            let start = Instant::now();
            let mut pacer = super::super::codec::CapturePacer::new(start - Duration::from_secs(2));
            let mut next = start;
            let mut samples = Vec::new();
            while start.elapsed() < Duration::from_secs(3) {
                let now = Instant::now();
                let due = pacer.deadline(next);
                if now < due {
                    thread::sleep((due - now).min(Duration::from_millis(8)));
                    continue;
                }
                next = now + Duration::from_millis(16);
                std::hint::black_box(cap.grab().unwrap());
                samples.push(now.elapsed().as_micros());
                if paced { pacer.after_frame(now, false); }
            }
            #[cfg(windows)]
            eprintln!("process_cpu_ms={} wall_ms={}", process_cpu_ms() - cpu, start.elapsed().as_millis());
            samples.sort_unstable();
            let n = samples.len();
            eprintln!("capture {:?} paced={paced} n={n} p50_us={} p95_us={} total_grab_us={}",
                cap.size(), samples[n / 2], samples[n * 95 / 100], samples.iter().sum::<u128>());
        }
    }

    #[test]
    fn latest_pointer_move_reports_its_own_queue_time() {
        let q = InputQueue::default();
        let mouse = |x| InputKind::Mouse { x, y: 0, action: MouseKind::Move };
        q.pending.lock().unwrap().push_back((Instant::now() - Duration::from_secs(1), mouse(1)));
        let before = Instant::now();
        assert!(q.push(mouse(2)));
        let (when, event) = q.pop(&AtomicBool::new(false)).unwrap();
        assert!(when >= before);
        assert!(matches!(event, InputKind::Mouse { x: 2, .. }));
    }

    struct RecordingInjector(Sender<InputKind>);

    impl Injector for RecordingInjector {
        fn inject(&mut self, input: &InputKind) -> Result<(), String> {
            self.0.send(input.clone()).map_err(|e| e.to_string())
        }

        fn backend(&self) -> &'static str { "loopback recorder" }
    }

    fn record_injection(queue: Arc<InputQueue>, stop: Arc<AtomicBool>) -> (mpsc::Receiver<InputKind>, thread::JoinHandle<()>) {
        let (record, events) = mpsc::channel();
        let worker = thread::spawn(move || {
            run_input_injector(&mut RecordingInjector(record), &queue, &stop, |e| panic!("{e}"));
        });
        (events, worker)
    }

    #[test]
    fn reconnect_accepts_keys_only_under_the_new_loopback_grant() {
        let timeout = Duration::from_secs(2);
        for (session, allowed) in [(71, true), (72, false), (73, true)] {
            let (mut client, mut host) = pair();
            let screen = (128, 96);
            let permissions = HostPermissions { input: allowed, ..Default::default() };
            let grant = crate::net_task::HostGrant::new(session, "loopback".into(), permissions);
            let host_stop = grant.stop_flag();
            let (commands, _commands_rx) = mpsc::channel();
            let inputs = Arc::new(InputQueue::default());
            let (received, injector) = record_injection(inputs.clone(), host_stop.clone());
            let router = thread::spawn(move || {
                handshake_host(&mut host, Some(session), "fresh-loopback-grant", screen, timeout).unwrap();
                let geometry = Mutex::new(FrameGeometry { origin: (0, 0), source: screen, encoded: screen });
                route_host_packets(host, permissions, &host_stop, &geometry, |event| inputs.push(event), &commands);
            });
            let (_, _, codec) = handshake_viewer(&mut client, session, "fresh-loopback-grant", "fixture", CODEC_JPEG, timeout).unwrap();
            let viewer = Viewer::start(client, screen, codec, Arc::new(AtomicBool::new(false)));
            for down in [true, false] {
                viewer.input(InputKind::Key { code: 0x11, down });
            }
            if allowed {
                for expected in [true, false] {
                    assert!(matches!(received.recv_timeout(timeout).unwrap(), InputKind::Key { code: 0x11, down } if down == expected));
                }
            } else {
                assert!(matches!(received.recv_timeout(Duration::from_millis(250)), Err(mpsc::RecvTimeoutError::Timeout)));
            }
            grant.revoke_device("loopback");
            viewer.stop();
            router.join().unwrap();
            injector.join().unwrap();
            assert!(received.try_recv().is_err());
        }
    }

    #[test]
    fn permission_gate_filters_real_encrypted_packets_and_stops_after_revoke() {
        let (viewer, host) = pair();
        let key = qzoj_proto::crypto::random_secret();
        viewer.enable_e2ee(&key, true);
        host.enable_e2ee(&key, false);
        let permissions = HostPermissions { clipboard: true, ..Default::default() };
        let grant = crate::net_task::HostGrant::new(9033, "device".into(), permissions);
        let worker_stop = grant.stop_flag();
        let (inputs, input_events) = mpsc::channel();
        let (tools, tool_events) = mpsc::channel();
        let worker = thread::spawn(move || {
            let geometry = Mutex::new(FrameGeometry { origin: (0,0), source: (16,16), encoded: (16,16) });
            route_host_packets(host, permissions, &worker_stop, &geometry, |event| inputs.send(event).is_ok(), &tools);
        });
        viewer.send(&Msg::Input(InputEvent { kind: InputKind::Mouse { x: 1, y: 1, action: MouseKind::Move } })).unwrap();
        viewer.send(&Msg::FileChunk(FileChunk { id: 7, offset: 0, data: vec![1] })).unwrap();
        viewer.send(&Msg::FileAck(FileAck { id: 7, received: 0, accept: true })).unwrap();
        viewer.send_raw(Kind::Terminal, &serialize(&TerminalMsg::Open { cols: 80, rows: 24 })).unwrap();
        viewer.send_raw(Kind::Tunnel, &serialize(&TunnelMsg::Open { ch: 1, host: "127.0.0.1".into(), port: 80 })).unwrap();
        viewer.send(&Msg::FileOffer(FileOffer { id: 7, name: "declined.txt".into(), size: 10 })).unwrap();
        let (kind, payload) = viewer.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(kind, Kind::FileAck);
        let denied = decode::<FileAck>(&payload).unwrap();
        assert_eq!(denied.id, 7);
        assert!(!denied.accept);
        let permitted = serialize(&ClipboardMsg { text: "clipboard fixture".into() });
        viewer.send_raw(Kind::Clipboard, &permitted).unwrap();
        assert_eq!(tool_events.recv_timeout(Duration::from_secs(3)).unwrap(), (Kind::Clipboard, permitted.clone()));
        assert!(input_events.try_recv().is_err());
        grant.revoke_device("device");
        let _ = viewer.send_raw(Kind::Clipboard, &permitted);
        worker.join().unwrap();
        assert!(tool_events.try_recv().is_err());
    }

    #[test]
    fn authorized_session_survives_without_window_frames() {
        use crate::net_task::{Active, NetTask};
        let (mut client, mut host) = pair();
        let screen = (96, 64);
        let timeout = Duration::from_secs(3);
        let inputs = Arc::new(InputQueue::default());
        let host_stop = Arc::new(AtomicBool::new(false));
        let (received, injector) = record_injection(inputs.clone(), host_stop.clone());
        let (controls, commands) = mpsc::channel();
        let host_worker = thread::spawn(move || {
            handshake_host(&mut host, Some(31), "loopback", screen, timeout).unwrap();
            let frame = platform::RawFrame { width: screen.0, height: screen.1, pixels: vec![127; 96 * 64 * 4] };
            let mut enc = Encoder::with_codec(CODEC_JPEG, 1);
            for part in enc.encode(frame, true) {
                host.send_raw(Kind::Video, &serialize(&part)).unwrap();
            }
            let geometry = Mutex::new(FrameGeometry { origin: (0, 0), source: screen, encoded: screen });
            route_host_packets(host, HostPermissions { input: true, ..Default::default() }, &host_stop, &geometry, |event| inputs.push(event), &controls);
            host_stop.store(true, Ordering::Release);
        });
        let (w, h, codec) = handshake_viewer(&mut client, 31, "loopback", "fixture", CODEC_JPEG, timeout).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let viewer = Viewer::start(client, (w, h), codec, stop.clone());
        let mut net = NetTask::new();
        net.active = Some(Active::Viewing { viewer, stop, texture: None, uploaded: 0, source_size: (0, 0),
            opened_at: Instant::now(), via_direct: true, sent_video_limits: None });
        let app = crate::app::App::without_window(crate::app::State::default(), net);
        // Use the same injection worker as production without touching Windows input.
        for x in 1..=4 {
            thread::sleep(Duration::from_secs(if x == 2 { 10 } else { 1 }));
            app.with_network(|net, _| {
                let Some(Active::Viewing { viewer, texture, .. }) = &net.active else { panic!("background session stopped") };
                assert!(texture.is_none());
                if x > 2 { assert!(viewer.rtt_ms().is_some()); }
                viewer.input(InputKind::Mouse { x, y: 1, action: MouseKind::Move });
            });
            assert!(matches!(received.recv_timeout(timeout).unwrap(), InputKind::Mouse { x: n, .. } if n == x));
        }
        assert!(commands.try_iter().any(|(kind, bytes)| kind == Kind::Control && matches!(decode::<Control>(&bytes), Ok(Control::VideoPref { .. } | Control::VideoCustom { .. }))));
        app.with_network(|net, state| net.disconnect(state));
        assert!(matches!(received.recv_timeout(timeout), Err(mpsc::RecvTimeoutError::Disconnected)));
        host_worker.join().unwrap();
        injector.join().unwrap();
    }

    #[test]
    fn drag_is_injected_with_stalled_video_receiver() {
        use std::io::Write;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        peer.set_nodelay(true).unwrap();
        let host = Conn::adopt(listener.accept().unwrap().0, Path::Lan);
        let key = [0x72; 32];
        host.enable_e2ee(&key, false);
        let mut cipher = qzoj_proto::crypto::Cipher::new(&key, true);
        let out = host.outbox();
        let stop = Arc::new(AtomicBool::new(false));
        let inputs = Arc::new(InputQueue::default());
        let (events, injector) = record_injection(inputs.clone(), stop.clone());
        let (others, _commands) = mpsc::channel();
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            let screen = (1920, 1080);
            let geometry = Mutex::new(FrameGeometry { origin: (0, 0), source: screen, encoded: screen });
            route_host_packets(host, HostPermissions { input: true, ..Default::default() }, &worker_stop, &geometry, |event| inputs.push(event), &others);
        });
        // No peer reads: saturate the actual TCP send buffer before sending the drag.
        let video = vec![0; 128 * 1024];
        let mut sent = 0;
        for _ in 0..1024 {
            if !out.capture_backpressured() {
                out.send_raw(Kind::Video, &video).unwrap();
                sent += 1;
            } else {
                thread::sleep(Duration::from_millis(10));
                if out.capture_backpressured() { break; }
            }
        }
        assert!(out.capture_backpressured());
        let refused_file = serialize(&FileOffer { id: 99, name: "denied.txt".into(), size: 1 });
        peer.write_all(&qzoj_proto::encode(Kind::FileOffer, &cipher.encrypt(&refused_file))).unwrap();
        let mut delays = Vec::new();
        let drag_start = Instant::now();
        for x in 0..242 {
            let action = match x {
                0 => MouseKind::Down(MouseButton::Left),
                241 => MouseKind::Up(MouseButton::Left),
                _ => MouseKind::Move,
            };
            let payload = serialize(&InputEvent { kind: InputKind::Mouse { x, y: 10, action } });
            let packet = qzoj_proto::encode(Kind::Input, &cipher.encrypt(&payload));
            let start = Instant::now();
            peer.write_all(&packet).unwrap();
            let event = events.recv_timeout(Duration::from_secs(2)).unwrap();
            delays.push(start.elapsed().as_micros());
            match event {
                InputKind::Mouse { x: rx, y: 10, action: received } => {
                    assert_eq!(rx, x);
                    assert_eq!(std::mem::discriminant(&received), std::mem::discriminant(&action));
                }
                other => panic!("unexpected drag event {other:?}"),
            }
            thread::sleep(Duration::from_millis(4));
        }
        assert!(out.capture_backpressured());
        delays.sort_unstable();
        eprintln!("stalled TCP drag: samples={} video_packets={} video_packet_KiB=128 duration_ms={} p50_us={} p95_us={} max_us={}",
            delays.len(), sent, drag_start.elapsed().as_millis(), delays[120], delays[229], delays[241]);
        stop.store(true, Ordering::Relaxed);
        drop(peer);
        worker.join().unwrap();
        injector.join().unwrap();
    }

    #[test]
    #[ignore = "manual desktop capture and encode timing"]
    fn measure_desktop_h264_capture_encode() {
        let mut cap = crate::platform::capturer();
        let mut enc = Encoder::with_codec(CODEC_H264, 1);
        let mut grabs = Vec::new();
        let mut encodes = Vec::new();
        let mut emitted = 0;
        for seq in 0..30 {
            let start = Instant::now();
            let mut frame = cap.grab().unwrap();
            grabs.push(start.elapsed().as_micros());
            // Keep encoding active on an idle captured desktop with a small drag marker.
            let side = 32usize.min(frame.width as usize).min(frame.height as usize);
            let x = (seq * 8) % (frame.width as usize - side + 1);
            for row in 0..side {
                let begin = (row * frame.width as usize + x) * 4;
                frame.pixels[begin..begin + side * 4].fill(if seq % 2 == 0 { 255 } else { 64 });
            }
            let start = Instant::now();
            let parts = enc.encode(frame, seq == 0);
            encodes.push(start.elapsed().as_micros());
            assert!(parts.iter().all(|part| part.data.starts_with(&[0, 0, 0, 1]) || part.data.starts_with(&[0, 0, 1])));
            emitted += parts.len();
        }
        assert_eq!(emitted, 30);
        grabs.sort_unstable();
        encodes.sort_unstable();
        eprintln!("H264 balanced: backend={} screen={:?} samples=30 emitted={} capture_p50_us={} capture_p95_us={} encode_p50_us={} encode_p95_us={}",
            cap.backend(), cap.size(), emitted, grabs[14], grabs[28], encodes[14], encodes[28]);
    }

    #[test]
    fn cursor_feedback_moves_hides_and_changes_shape_without_video() {
        let (conn, host) = pair();
        let key = crypto::random_secret();
        conn.enable_e2ee(&key, true);
        host.enable_e2ee(&key, false);
        let stop = Arc::new(AtomicBool::new(false));
        let viewer = Viewer::start(conn, (64, 48), CODEC_JPEG, stop.clone());
        let (kind, payload) = host.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(kind == Kind::Control && matches!(decode::<Control>(&payload), Ok(Control::CursorSubscribe)));
        let out = host.outbox();
        let control = |c| out.send_raw(Kind::Control, &serialize(&c)).unwrap();
        control(Control::CursorEmbedded);
        let mut enc = Encoder::with_codec(CODEC_JPEG, 2);
        for part in enc.encode(platform::RawFrame { width: 64, height: 48, pixels: vec![128; 64*48*4] }, true) {
            out.send(&Msg::Video(part)).unwrap();
        }
        let shape = |value| CursorShape { width: 2, height: 1, hot_x: 1, hot_y: 0, rgba: vec![value; 8] };
        let mut update = CursorFeedback { seq: 1, x: 64, y: 14, source_w: 128, source_h: 96,
            visible: true, buttons: 0, shape: Some(shape(255)) };
        for (seq, x, visible, buttons, change) in [(1,64,true,0,Some(255)), (2,65,true,1,None),
            (3,65,false,0,None), (4,90,true,4,Some(100))] {
            update.seq = seq;
            update.x = x;
            update.visible = visible;
            update.buttons = buttons;
            update.shape = change.map(shape);
            control(Control::CursorFeedback(update.clone()));
            let until = Instant::now() + Duration::from_secs(2);
            loop {
                if viewer.with_canvas(|c| c.cursor.x == x && c.cursor.visible == visible && c.cursor.buttons == buttons
                    && !c.cursor_embedded && c.cursor.clean_version == 1 && c.version == 1
                    && c.cursor.shape.as_ref().is_some_and(|s| s.hot_x == 1 && s.rgba[0] == if seq == 4 {100} else {255})).unwrap() { break; }
                assert!(Instant::now() < until, "state {seq} missing");
                thread::sleep(Duration::from_millis(2));
            }
        }
        update.seq = 2;
        update.x = 10;
        control(Control::CursorFeedback(update));
        control(Control::Pong(0));
        let until = Instant::now() + Duration::from_secs(2);
        while viewer.rtt_ms().is_none() { assert!(Instant::now() < until); thread::sleep(Duration::from_millis(2)); }
        assert_eq!(viewer.with_canvas(|c| c.cursor.x), Some(90));
        out.send_raw(Kind::Bye, &[]).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while viewer.with_canvas(|c| c.cursor.shape.is_some()).unwrap() {
            assert!(Instant::now() < until); thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn cursor_only_motion_refreshes_old_and_new_positions() {
        let frame = |x: usize, y: usize| {
            let mut pixels = vec![0; 128 * 96 * 4];
            for row in y..y+8 {
                let start = 4 * (row * 128 + x);
                pixels[start..start+8*4].fill(255);
            }
            crate::platform::RawFrame { width: 128, height: 96, pixels }
        };
        for codec in [qzoj_proto::CODEC_JPEG, qzoj_proto::CODEC_H264] {
            let mut enc = Encoder::with_codec(codec, 2);
            assert!(!enc.encode(frame(17, 16), true).is_empty());
            assert!(enc.encode(frame(17, 16), false).is_empty());
            let updates = enc.encode(frame(96, 64), false);
            for (x, y) in [(17, 16), (96, 64)] {
                assert!(updates.iter().any(|r| r.x <= x && x < r.x+r.w && r.y <= y && y < r.y+r.h));
            }
            assert!(enc.encode(frame(96, 64), false).is_empty());
        }
    }

    /// 跑一遍完整链路：真实抓屏 → 编码 → 传输 → 解码 → 画布。
    /// `codec` 决定走 JPEG 还是 H.264，两条都要过。
    fn run_e2e(codec: u8) {
        let (mut viewer_conn, mut host_conn) = pair();
        let sid: SessionId = 0x0BAD_C0DE;
        let pwd = "e2e-pwd";

        let mut cap = crate::platform::capturer();
        let screen = cap.size();
        drop(cap);
        assert!(screen.0 > 0 && screen.1 > 0, "抓不到屏幕尺寸：{screen:?}");

        std::thread::spawn(move || {
            let _ = handshake_host(&mut host_conn, Some(sid), pwd, screen, Duration::from_secs(3));
            // 握手函数的 Conn 交出去后必须继续留在 Host 手里，否则连接会被关掉
            let stop = Arc::new(AtomicBool::new(false));
            let host = Host::start(host_conn, 1, codec, stop.clone(), HostPermissions::default());
            std::thread::sleep(Duration::from_secs(12));
            host.shutdown();
        });

        // 声明能力：要测 JPEG 就只报 JPEG，要测 H.264 就报全
        let declare = if codec == qzoj_proto::CODEC_JPEG {
            qzoj_proto::CODEC_JPEG
        } else {
            qzoj_proto::CODEC_ALL
        };
        let (gw, gh, gcodec) =
            handshake_viewer(&mut viewer_conn, sid, pwd, "测试主控", declare, Duration::from_secs(3))
                .unwrap();
        assert_eq!((gw, gh), screen, "握手回报的屏幕尺寸与实际不符");

        let stop = Arc::new(AtomicBool::new(false));
        assert_eq!(gcodec, codec, "协商结果与预期不符");
        let viewer = Viewer::start(viewer_conn, (gw, gh), gcodec, stop.clone());

        let started = Instant::now();
        let mut frames = 0;
        while started.elapsed() < Duration::from_secs(10) {
            frames = viewer.stats().frames;
            let cursor_ready = !cfg!(windows) || viewer.with_canvas(|c| c.cursor.clean_version > 0).unwrap_or(false);
            if frames > 0 && cursor_ready {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        #[cfg(windows)]
        assert!(viewer.with_canvas(|c| !c.cursor_embedded && c.cursor.clean_version > 0).unwrap());
        viewer.stop();

        assert!(frames > 0, "10 秒内一帧画面都没收到");
        let (w, h) = viewer.with_canvas(|c| (c.width, c.height)).unwrap();
        assert_eq!((w, h), screen);
        let has_pixels = viewer.with_canvas(|c| c.pixels.len()).unwrap_or(0);
        assert_eq!(has_pixels, (w * h * 4) as usize, "画布尺寸与像素缓冲区不一致");
    }

    #[test]
    fn host_streams_a_real_frame_to_viewer() {
        run_e2e(qzoj_proto::CODEC_JPEG);
    }

    /// H.264 走同一条链路。这条覆盖了解码器要"连续喂"的那条路径。
    #[test]
    fn host_streams_h264_to_viewer() {
        run_e2e(qzoj_proto::CODEC_H264);
    }
}

#[cfg(test)]
mod coordinate_tests {
    use super::source_coordinate;
    #[test]
    fn downscaled_stream_reaches_screen_edges_and_crop_origin() {
        assert_eq!(source_coordinate(0, 1280, 1920, 5), 5);
        assert_eq!(source_coordinate(1279, 1280, 1920, 5), 1924);
        assert_eq!(source_coordinate(640, 1280, 1920, 0), 960);
        assert_eq!(source_coordinate(-4, 1280, 1920, 5), 5);
        assert_eq!(source_coordinate(4000, 1280, 1920, 0), 1919);
        assert_eq!(source_coordinate(0, 1, 1, 19), 19);
        assert_eq!(source_coordinate(187, 1920, 1920, 0), 187);
    }
}
