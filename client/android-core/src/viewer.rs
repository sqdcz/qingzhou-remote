//! 主控端会话（Android 版）。
//!
//! 与桌面版 [`client/native`] 的 Viewer 差别只有一个，但很关键：
//! **这里不做 JPEG 解码、不做画布合成。**
//!
//! 桌面版在 Rust 里解 JPEG 再拼成整屏 RGBA，因为 egui 要的是一整张纹理。
//! Android 不一样：`BitmapFactory` 是平台 native 实现，通常还带硬件加速，
//! 比自己写解码快得多；而差分更新本来就是"一个矩形一块 JPEG"，
//! 直接 `canvas.drawBitmap` 贴到对应位置就行，连整屏缓冲都不用维护。
//!
//! 所以这里的职责收窄成三件事：
//!
//! 1. 按序缓存未绘制的差分矩形或 H.264 参考帧
//! 2. 把输入事件和控制指令排队发出去
//! 3. 维护统计（fps / kbps / rtt）

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use qzoj_proto::*;

use crate::files::Files;
use crate::transport::{AtomicCounter, Conn, Outbox, Path};

/// 一帧原始画面数据（还没解码）
pub struct Frame {
    pub seq: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub screen_w: u32,
    pub screen_h: u32,
    pub key: bool,
    pub embedded_cursor: bool,
    /// 这一帧是什么编码：CODEC_JPEG 或 CODEC_H264。Kotlin 侧据此选解码器
    pub codec: u8,
    pub data: Vec<u8>,
}

/// A partial JPEG and an H.264 P-frame both depend on earlier updates.
/// On overload request one replacement, then resume from it.
#[derive(Default)]
struct FrameQueue {
    frames: VecDeque<Arc<Frame>>,
    bytes: usize,
    waiting_for_key: bool,
}

impl FrameQueue {
    fn push(&mut self, f: Frame) -> bool {
        // A tiled JPEG refresh begins with a key tile at (0, 0).
        let complete = f.x == 0 && f.y == 0
            && (f.key || (f.codec == CODEC_JPEG && f.w == f.screen_w && f.h == f.screen_h));
        if complete {
            self.frames.clear();
            self.bytes = 0;
            self.waiting_for_key = false;
        } else if self.waiting_for_key {
            return false;
        } else if self.frames.len() >= 32 || self.bytes + f.data.len() > 4 * MAX_FRAME_LEN {
            self.frames.clear();
            self.bytes = 0;
            self.waiting_for_key = true;
            return true;
        }
        self.bytes += f.data.len();
        self.frames.push_back(Arc::new(f));
        false
    }

    fn pop(&mut self) -> Option<Arc<Frame>> {
        let f = self.frames.pop_front()?;
        self.bytes -= f.data.len();
        Some(f)
    }
}

#[cfg(test)]
mod frame_queue_tests {
    use super::*;

    fn frame(seq: u32, codec: u8, key: bool) -> Frame {
        Frame { seq, x: 0, y: 0, w: if key || codec == CODEC_H264 { 80 } else { 16 }, h: 16,
            screen_w: 80, screen_h: 16, key, embedded_cursor: false, codec, data: vec![0; 5] }
    }

    #[test]
    fn keep_all_dependencies_and_recover_once_on_overload() {
        for codec in [CODEC_H264, CODEC_JPEG] {
            let mut q = FrameQueue::default();
            for n in 0..5 { assert!(!q.push(frame(n, codec, n == 0))); }
            for n in 0..5 { assert_eq!(q.pop().unwrap().seq, n); }
            for n in 5..37 { assert!(!q.push(frame(n, codec, false))); }
            assert!(q.push(frame(37, codec, false)));
            assert!(!q.push(frame(38, codec, false)));
            assert!(q.pop().is_none());
            assert!(!q.push(frame(39, codec, true)));
            assert!(!q.push(frame(40, codec, false)));
            assert_eq!(q.pop().unwrap().seq, 39);
            assert_eq!(q.pop().unwrap().seq, 40);
            assert_eq!(q.bytes, 0);
        }
    }
}

#[derive(Default)]
struct CursorState {
    latest: Option<CursorFeedback>,
    shape_seq: u64,
    // Receipt order of the final clean refresh packet before the first feedback.
    clean_frame: u32,
}

impl CursorState {
    fn update(&mut self, mut next: CursorFeedback, frame: u32) {
        if next.seq == 0 || self.latest.as_ref().is_some_and(|old| old.seq >= next.seq)
            || next.source_w == 0 || next.source_h == 0
            || (next.visible && (next.x >= next.source_w || next.y >= next.source_h))
            || next.shape.as_ref().is_some_and(|s| !s.valid()) { return; }
        if next.shape.is_some() || self.latest.as_ref().map(|c| (c.source_w, c.source_h)) != Some((next.source_w, next.source_h)) {
            self.clean_frame = frame;
        }
        if next.shape.is_some() { self.shape_seq = next.seq; }
        else if let Some(old) = self.latest.as_mut() { next.shape = old.shape.take(); }
        self.latest = Some(next);
    }

    fn packet(&self, seen: u64) -> Option<Vec<u8>> {
        let c = self.latest.as_ref().filter(|c| c.seq > seen)?;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&c.seq.to_be_bytes());
        for n in [self.clean_frame, c.x, c.y, c.source_w, c.source_h] {
            bytes.extend_from_slice(&n.to_be_bytes());
        }
        bytes.extend_from_slice(&[u8::from(c.visible), c.buttons & 7]);
        if let Some(shape) = c.shape.as_ref().filter(|_| seen < self.shape_seq) {
            for n in [shape.width, shape.height, shape.hot_x, shape.hot_y] {
                bytes.extend_from_slice(&n.to_be_bytes());
            }
            bytes.extend_from_slice(&shape.rgba);
        }
        Some(bytes)
    }
}

#[cfg(test)]
mod cursor_tests {
    use super::*;

    #[test]
    fn feedback_keeps_shape_across_moves_and_resets_on_reconnect() {
        let mut state = CursorState::default();
        let mut feedback = CursorFeedback { seq: 1, x: 2, y: 3, source_w: 20, source_h: 30,
            visible: true, buttons: 5, shape: Some(CursorShape { width: 2, height: 1,
                hot_x: 1, hot_y: 0, rgba: vec![255; 8] }) };
        state.update(feedback.clone(), 7);
        let first = state.packet(0).unwrap();
        assert_eq!(&first[8..12], &7u32.to_be_bytes());
        assert_eq!(&first[28..30], &[1, 5]);
        assert_eq!(&first[30..38], &[0, 2, 0, 1, 0, 1, 0, 0]);
        feedback.seq = 3;
        feedback.visible = false;
        feedback.buttons = 0;
        feedback.shape = None;
        state.update(feedback.clone(), 8);
        feedback.seq = 2;
        feedback.visible = true;
        state.update(feedback, 9);
        let movement = state.packet(1).unwrap();
        assert_eq!(movement.len(), 30);
        assert_eq!(&movement[28..], &[0, 0]);
        assert_eq!(&movement[8..12], &7u32.to_be_bytes());
        assert_eq!(state.packet(0).unwrap().len(), first.len());
        assert!(state.packet(3).is_none());
        assert!(CursorState::default().packet(0).is_none());
    }
}

/// 会话共享状态。UI 线程（JNI 调用）与收包线程都碰它。
pub struct Shared {
    frame: Mutex<FrameQueue>,
    cursor: Mutex<CursorState>,
    /// 累计收到的帧数 / 关键帧数
    pub frames: AtomicU64,
    pub keys: AtomicU64,
    /// fps × 10（原子变量存不了 f32，用定点）
    pub fps10: AtomicU32,
    pub kbps: AtomicU32,
    pub rate_sampled: AtomicBool,
    pub pong_received: AtomicBool,
    pub rtt: AtomicU32,
    /// 收包线程还在跑
    pub alive: AtomicBool,
    /// 最近一次已知的整屏尺寸
    pub screen: Mutex<(u32, u32)>,
    /// 对端发来的剪贴板（取走即清空）
    pub clipboard: Mutex<Option<String>>,
    pub permissions: Mutex<Option<qzoj_proto::permissions::HostPermissions>>,
    /// 会话结束原因（空表示正常）
    pub end_reason: Mutex<String>,
    /// 链路类型
    pub path: Mutex<String>,
}

impl Shared {
    fn new() -> Self {
        Self {
            frame: Mutex::new(FrameQueue::default()),
            cursor: Mutex::new(CursorState::default()),
            frames: AtomicU64::new(0),
            keys: AtomicU64::new(0),
            fps10: AtomicU32::new(0),
            kbps: AtomicU32::new(0),
            rate_sampled: AtomicBool::new(false),
            pong_received: AtomicBool::new(false),
            rtt: AtomicU32::new(0),
            alive: AtomicBool::new(true),
            screen: Mutex::new((0, 0)),
            clipboard: Mutex::new(None),
            permissions: Mutex::new(None),
            end_reason: Mutex::new(String::new()),
            path: Mutex::new(String::new()),
        }
    }
}

pub struct DeviceIdentity {
    pub seed: [u8; 32],
    pub host_id: String,
    pub session: SessionId,
}

pub struct Viewer {
    sunshine: sunshine_stream::Endpoint,
    pub shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    input: Sender<InputKind>,
    ctrl: Sender<Control>,
    sent: Arc<AtomicCounter>,
    recv: Arc<AtomicCounter>,
    /// 留一份发件箱：剪贴板这类低频消息不必再开一条队列
    out: Outbox,
    /// 文件传输（上行/下行状态与事件）
    pub files: Arc<Files>,
    started: Instant,
}

impl Viewer {
    pub fn start_sunshine_stream_async(&self) -> mpsc::Receiver<Result<(),String>> { self.sunshine.start() }
    pub fn start_sunshine_stream(&self) -> Result<(),String> {
        self.start_sunshine_stream_async().recv_timeout(Duration::from_secs(4)).map_err(|_| "串流启动超时或会话结束".to_string())?
    }


    pub fn cursor_packet(&self, seen: u64) -> Option<Vec<u8>> {
        self.shared.cursor.lock().ok()?.packet(seen)
    }

    /// `conn` 已经建好（直连或中继都行）。
    /// `e2ee` 给出「密码, 会话号」就启用端到端加密，必须与被控端一致。
    pub fn start(conn: Conn, e2ee: Option<(String, SessionId)>, codec: u8, files: Arc<Files>, mut identity: Option<DeviceIdentity>) -> Viewer {
        let shared = Arc::new(Shared::new());
        let stop = Arc::new(AtomicBool::new(false));
        let (in_tx, in_rx) = mpsc::channel::<InputKind>();
        let stream_out = conn.outbox();
        let sunshine = sunshine_stream::Endpoint::new(false, stop.clone(), move |p| stream_out.send_sunshine(p));
        let (ctrl_tx, ctrl_rx) = mpsc::channel::<Control>();

        let sent = conn.sent.clone();
        let recv = conn.recv.clone();
        let out = conn.outbox();
        let path = conn.path;
        *shared.path.lock().unwrap() = path.label().to_string();

        // 端到端加密必须在收包线程启动前打开：
        // 一旦有帧在途，中途换密钥会解不开。
        if let Some((pwd, sid)) = e2ee {
            let key = qzoj_proto::crypto::derive_key(&pwd, sid);
            conn.enable_e2ee(&key, true);
            crate::info("数据通道已启用端到端加密");
        }

        let _ = ctrl_tx.send(Control::CursorSubscribe);
        let rtt = Arc::new(AtomicU32::new(0));
        let ping_at = Arc::new(AtomicU64::new(0));

        // ---- 心跳 / 测延迟 ----
        {
            let out = out.clone();
            let stop = stop.clone();
            let ping_at = ping_at.clone();
            thread::Builder::new()
                .name("qz-a-ping".into())
                .spawn(move || {
                    let mut last = Instant::now();
                    while !stop.load(Ordering::Relaxed) {
                        if last.elapsed() >= Duration::from_secs(1) {
                            last = Instant::now();
                            let t = now_ms();
                            ping_at.store(t, Ordering::Relaxed);
                            let p = qzoj_proto::serialize(&Control::Ping(t));
                            if out.send_raw(Kind::Control, &p).is_err() {
                                break;
                            }
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                })
                .ok();
        }

        // ---- 控制指令 ----
        {
            let out = out.clone();
            let stop = stop.clone();
            thread::Builder::new()
                .name("qz-a-ctrl".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        match ctrl_rx.recv_timeout(Duration::from_millis(120)) {
                            Ok(c) => {
                                let payload = qzoj_proto::serialize(&c);
                                if out.send_raw(Kind::Control, &payload).is_err() {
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

        // ---- 输入事件 ----
        {
            let out = out.clone();
            let stop = stop.clone();
            thread::Builder::new()
                .name("qz-a-input".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        match in_rx.recv_timeout(Duration::from_millis(120)) {
                            Ok(ev) => {
                                if out.send(&Msg::Input(InputEvent { kind: ev })).is_err() {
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

        // ---- 收帧 ----
        {
            let shared = shared.clone();
            let stop = stop.clone();
            let stream_rx = sunshine.clone();
            let mut conn = conn;
            let recv_bytes = conn.recv.clone();
            let ping_at = ping_at.clone();
            let rtt = rtt.clone();
            let files_rx = files.clone();
            let file_out = conn.outbox();
            thread::Builder::new()
                .name("qz-a-recv".into())
                .spawn(move || {
                    let mut embedded_cursor = false;
                    let mut got = 0u32;
                    let mut last_stat = Instant::now();
                    while !stop.load(Ordering::Relaxed) {
                        if !conn.alive() {
                            *shared.end_reason.lock().unwrap() =
                                "对方已断开".to_string();
                            break;
                        }
                        match conn.try_recv() {
                            Some((Kind::SunshineStream, payload)) => stream_rx.receive(payload),
                            Some((Kind::Video, payload)) => {
                                let Ok(vf) = decode::<VideoFrame>(&payload) else { continue };
                                if vf.screen_w == 0 || vf.screen_h == 0 || vf.screen_w.max(vf.screen_h) > 7680
                                    || u64::from(vf.screen_w) * u64::from(vf.screen_h) > 7680 * 4320
                                    || vf.w == 0 || vf.h == 0 || vf.x.saturating_add(vf.w) > vf.screen_w
                                    || vf.y.saturating_add(vf.h) > vf.screen_h { continue; }
                                let codec = if vf.data.starts_with(&[0xff, 0xd8]) { CODEC_JPEG } else { codec };
                                // 只做尺寸记录，不解码
                                *shared.screen.lock().unwrap() = (vf.screen_w, vf.screen_h);
                                if vf.key {
                                    shared.keys.fetch_add(1, Ordering::Relaxed);
                                }
                                let frame_number = shared.frames.fetch_add(1, Ordering::Relaxed) + 1;
                                got += 1;
                                let f = Frame {
                                    seq: frame_number as u32,
                                    x: vf.x,
                                    y: vf.y,
                                    w: vf.w,
                                    h: vf.h,
                                    screen_w: vf.screen_w,
                                    screen_h: vf.screen_h,
                                    key: vf.key,
                                    embedded_cursor,
                                    codec,
                                    data: vf.data,
                                };
                                let request_key = shared.frame.lock().unwrap().push(f);
                                if request_key {
                                    let request = qzoj_proto::serialize(&Control::Keyframe);
                                    let _ = file_out.send_raw(Kind::Control, &request);
                                }
                            }
                            Some((Kind::Bye, _)) => {
                                *shared.end_reason.lock().unwrap() = "对方结束了会话".to_string();
                                break;
                            }
                            Some((Kind::Control, payload)) => {
                                let control = decode::<Control>(&payload);
                                if matches!(control, Ok(Control::CursorEmbedded)) { embedded_cursor = true; }
                                if let Ok(Control::DeviceChallenge(challenge)) = control {
                                    if conn.is_encrypted() {
                                        if let Some(identity) = identity.take() {
                                            let bound = crypto::bound_device_challenge(&challenge, &identity.host_id, identity.session);
                                            let proof = crypto::sign_device_challenge(&identity.seed, &bound);
                                            let _ = file_out.send_raw(Kind::Control, &serialize(&proof));
                                            let _ = file_out.send_raw(Kind::Control, &serialize(&Control::CursorSubscribe));
                                        }
                                    }
                                } else if let Ok(Control::CursorFeedback(c)) = control {
                                    let frame = shared.frames.load(Ordering::Relaxed) as u32;
                                    shared.cursor.lock().unwrap().update(c, frame);
                                    embedded_cursor = false;
                                } else if let Ok(Control::HostPermissions(grants)) = control {
                                    *shared.permissions.lock().unwrap() = Some(grants);
                                } else if let Ok(Control::Pong(t)) = control {
                                    if ping_at.load(Ordering::Relaxed) == t {
                                        let d = now_ms().saturating_sub(t);
                                        let d = d.min(u32::MAX as u64) as u32;
                                        rtt.store(d, Ordering::Relaxed);
                                        shared.rtt.store(d, Ordering::Relaxed);
                                        shared.pong_received.store(true, Ordering::Release);
                                    }
                                }
                            }
                            Some((Kind::Clipboard, payload)) => {
                                if let Ok(msg) = decode::<ClipboardMsg>(&payload) {
                                    if !msg.text.is_empty() {
                                        *shared.clipboard.lock().unwrap() = Some(msg.text);
                                    }
                                }
                            }
                            Some((Kind::FileOffer, payload)) => {
                                if let Ok(msg) = decode::<FileOffer>(&payload) {
                                    files_rx.on_offer(msg, &file_out);
                                }
                            }
                            Some((Kind::FileChunk, payload)) => {
                                if let Ok(msg) = decode::<FileChunk>(&payload) {
                                    files_rx.on_chunk(msg, &file_out);
                                }
                            }
                            Some((Kind::FileAck, payload)) => {
                                if let Ok(msg) = decode::<FileAck>(&payload) {
                                    files_rx.on_ack(msg);
                                }
                            }
                            Some(_) => {}
                            None => thread::sleep(Duration::from_millis(2)),
                        }
                        let el = last_stat.elapsed();
                        if el >= Duration::from_secs(1) {
                            let f = got as f32 / el.as_secs_f32();
                            shared.fps10.store((f * 10.0) as u32, Ordering::Relaxed);
                            let bytes = recv_bytes.take();
                            let kbps = (bytes as f64 * 8.0) / el.as_secs_f64() / 1000.0;
                            shared.kbps.store(kbps as u32, Ordering::Relaxed);
                            shared.rate_sampled.store(true, Ordering::Release);
                            got = 0;
                            last_stat = Instant::now();
                        }
                    }
                    shared.alive.store(false, Ordering::Relaxed);
                    stop.store(true, Ordering::Relaxed);
                })
                .ok();
        }

        Viewer {
            sunshine,
            shared,
            stop,
            input: in_tx,
            ctrl: ctrl_tx,
            sent,
            recv,
            out: out.clone(),
            files,
            started: Instant::now(),
        }
    }

    /// 发件箱：文件传输要自己发 offer/chunk
    pub fn outbox(&self) -> Outbox {
        self.out.clone()
    }

    pub fn input(&self, ev: InputKind) {
        let _ = self.input.send(ev);
    }

    pub fn control(&self, c: Control) {
        let _ = self.ctrl.send(c);
    }

    /// 发剪贴板给对方（走 Clipboard 帧，不占控制通道）
    pub fn send_clipboard(&self, msg: ClipboardMsg) {
        let payload = qzoj_proto::serialize(&msg);
        let _ = self.out.send_raw(Kind::Clipboard, &payload);
    }

    pub fn alive(&self) -> bool {
        self.shared.alive.load(Ordering::Relaxed) && !self.stop.load(Ordering::Relaxed)
    }

    /// 取走下一块待绘制的画面。
    pub fn take_frame(&self) -> Option<Arc<Frame>> {
        self.shared.frame.lock().ok()?.pop()
    }

    pub fn take_clipboard(&self) -> Option<String> {
        self.shared.clipboard.lock().ok()?.take()
    }

    pub fn elapsed_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    pub fn totals(&self) -> (u64, u64) {
        (self.sent.total(), self.recv.total())
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        // Explicit disconnect sends Bye in Core. A transport replacement keeps the original grant.
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod device_identity_tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn encrypted_viewer_proves_its_installation_key() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let viewer_tcp = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (host_tcp, _) = listener.accept().unwrap();
        let viewer_conn = Conn::adopt(viewer_tcp, Path::Lan);
        let host_conn = Conn::adopt(host_tcp, Path::Lan);
        let transport_key = [51; 32];
        viewer_conn.enable_e2ee(&transport_key, true);
        host_conn.enable_e2ee(&transport_key, false);
        let files = Files::new(std::env::temp_dir(), Default::default());
        let seed = [42; 32];
        let host_id = "123456789";
        let session = 73;
        let _viewer = Viewer::start(viewer_conn, None, CODEC_JPEG, files, Some(DeviceIdentity {
            seed, host_id: host_id.into(), session,
        }));
        let challenge = [17; 32];
        host_conn.send_raw(Kind::Control, &serialize(&Control::DeviceChallenge(challenge))).unwrap();
        let bound = crypto::bound_device_challenge(&challenge, host_id, session);
        let expected = crypto::verified_device_key(&bound, crypto::sign_device_challenge(&seed, &bound));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (kind, payload) = host_conn.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap();
            if kind == Kind::Control {
                if let Ok(proof @ Control::DeviceProof { .. }) = decode::<Control>(&payload) {
                    assert!(crypto::verified_device_key(&challenge, proof.clone()).is_none());
                    assert_eq!(crypto::verified_device_key(&bound, proof), expected);
                    break;
                }
            }
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
