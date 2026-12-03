//! 会话两端。
//!
//! - [`Host`]：被控端。抓屏、编码、发；收输入、注入。
//! - [`Viewer`]：主控端。收帧、解码、合成画布；把自己的输入发过去。
//!
//! 两者共用同一条 [`Conn`]，都在后台线程里跑，通过 channel 和 UI 通信。
//! UI 线程只做两件事：每帧取一张最新的画布（`Viewer::take_image`）、
//! 把鼠标键盘事件塞进队列（`Viewer::input`）。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use qzoj_proto::*;

use super::codec::Encoder;
use super::jpegdec;
use super::transport::Conn;
use crate::platform::{self, Capturer};

/// 主控端要画的画布：整屏 RGBA + 尺寸
pub struct Canvas {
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

pub struct Host {
    stop: Arc<AtomicBool>,
    /// 发件箱（文件传输用）
    outbox: super::transport::Outbox,
    /// 收到的输入直接写队列，注入线程消费，不阻塞收包
    inputs: Sender<InputKind>,
    /// 让 UI 知道被控端有没有崩
    status: Arc<Mutex<String>>,
    pub screen: (u32, u32),
    pub backend: (String, String),
}

impl Host {
    /// 起一个被控端会话
    ///
    /// `quality` 0/1/2；`on_denied` 在上层已经校验过密码，这里只负责跑
    pub fn start(mut conn: Conn, quality: u8, stop: Arc<AtomicBool>) -> Host {
        let outbox = conn.outbox();
        let mut cap0 = platform::capturer();
        let screen = cap0.size();
        let backend = (cap0.backend().to_string(), platform::injector().backend().to_string());
        let status = Arc::new(Mutex::new(String::new()));
        let (in_tx, in_rx) = mpsc::channel::<InputKind>();
        // 副屏区域：采集线程写，注入线程读。
        // 主控端发的坐标是"区域内的坐标"，注入前必须加回区域原点，
        // 否则副屏模式下点哪儿都偏到左上角去。
        let region = Arc::new(Mutex::new(None::<qzoj_proto::SecondaryArea>));

        // ---- 注入线程 ----
        let status_inj = status.clone();
        {
            let stop = stop.clone();
            let status = status_inj.clone();
            let region_inj = region.clone();
            thread::Builder::new()
                .name("qz-inject".into())
                .spawn(move || {
                    let mut inj = platform::injector();
                    let region = region_inj;
                    while !stop.load(Ordering::Relaxed) {
                        match in_rx.recv_timeout(Duration::from_millis(120)) {
                            Ok(mut ev) => {
                                if let InputKind::Mouse { x, y, .. } = &mut ev {
                                    if let Some(a) = *region.lock().unwrap() {
                                        *x += a.x as i32;
                                        *y += a.y as i32;
                                    }
                                }
                                if let Err(e) = inj.inject(&ev) {
                                    *status.lock().unwrap() = e;
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(_) => break,
                        }
                    }
                })
                .ok();
        }

        // 提前取一份发件箱给剪贴板线程（conn 下面会被采集线程 move 走）
        let clip_out = conn.outbox();

        // ---- 采集 + 发送线程 ----
        let in_tx2 = in_tx.clone();
        let status_cap = status.clone();
        {
            let stop = stop.clone();
            let status = status_cap.clone();
            let out = conn.outbox();
            thread::Builder::new()
                .name("qz-capture".into())
                .spawn(move || {
                    let mut cap: Box<dyn Capturer> = platform::capturer();
                    let mut enc = Encoder::new(quality);
                    // 副屏区域（None = 整屏）
                    let mut sec: Option<qzoj_proto::SecondaryArea> = None;
                    let mut force_key = true;
                    let mut next = Instant::now();
                    let mut recv_files = crate::file_transfer::Receiver::new(crate::file_transfer::progress_map());
                    // 目标 30 fps，但按"到点才抓"控速，抓屏本身不占满 CPU
                    let frame_gap = Duration::from_millis(33);

                    while !stop.load(Ordering::Relaxed) && conn.alive() {
                        // 先看有没有控制指令（请求关键帧 / 改画质 / 断开）
                        while let Some((kind, payload)) = conn.try_recv() {
                            match kind {
                                Kind::Input => {
                                    if let Ok(msg) = decode::<InputEvent>(&payload) {
                                        let _ = in_tx2.send(msg.kind);
                                    }
                                }
                                Kind::Control => {
                                    if let Ok(c) = decode::<Control>(&payload) {
                                        match c {
                                            Control::Keyframe => force_key = true,
                                            Control::Quality(q) => {
                                                enc.quality = q.min(2);
                                                force_key = true;
                                            }
                                            Control::Ping(t) => {
                                                // 原样回传时间戳，主控端算 RTT
                                                let pong = qzoj_proto::serialize(&Control::Pong(t));
                                                let _ = out.send_raw(Kind::Control, &pong);
                                            }
                                            Control::SwitchDisplay(_) => {
                                                // 多屏切换需要平台采集器按 display id 重绑，
                                                // 当前单屏版本无操作；协议已就位。
                                            }
                                            Control::Privacy(_) => {
                                                // 隐私模式由被控端 UI 本地处理，不在这里改采集
                                            }
                                            Control::Secondary(a) => {
                                                // 副屏：只换采集区域，管道不用动。
                                                // 区域变了必须强制关键帧——差分参考帧是按旧尺寸算的，
                                                // 继续用它做差分会画出一堆错位的方块。
                                                sec = a.map(|v| v.sane());
                                                *region.lock().unwrap() = sec;
                                                enc = Encoder::new(enc.quality);
                                                force_key = true;
                                                crate::app::log_line(&format!(
                                                    "副屏区域：{}",
                                                    match sec {
                                                        Some(a) => format!("{}×{} @{},{}", a.w, a.h, a.x, a.y),
                                                        None => "整屏".into(),
                                                    }
                                                ));
                                            }
                                            Control::Disconnect | Control::Pong(_) => {}
                                        }
                                    }
                                }
                                Kind::Clipboard => {
                                    if let Ok(msg) = decode::<ClipboardMsg>(&payload) {
                                        if !msg.text.is_empty() {
                                            crate::clipboard::set(&msg.text);
                                        }
                                    }
                                }
                                Kind::FileOffer => {
                                    if let Ok(msg) = decode::<FileOffer>(&payload) {
                                        recv_files.on_offer(msg, &out);
                                    }
                                }
                                Kind::FileChunk => {
                                    if let Ok(msg) = decode::<FileChunk>(&payload) {
                                        recv_files.on_chunk(msg);
                                    }
                                }
                                Kind::FileAck => {
                                    if let Ok(msg) = decode::<FileAck>(&payload) {
                                        recv_files.on_ack(msg);
                                    }
                                }
                                Kind::Bye => {
                                    stop.store(true, Ordering::Relaxed);
                                }
                                _ => {}
                            }
                        }

                        let now = Instant::now();
                        if now < next {
                            thread::sleep((next - now).min(Duration::from_millis(8)));
                            continue;
                        }
                        next = now + frame_gap;

                        let frame = match cap.grab() {
                            Ok(f) => match sec {
                                Some(a) => platform::crop(f, a),
                                None => f,
                            },
                            Err(e) => {
                                *status.lock().unwrap() = format!("采集失败：{e}");
                                thread::sleep(Duration::from_millis(300));
                                force_key = true;
                                continue;
                            }
                        };
                        if let Some(vf) = enc.encode(frame, force_key) {
                            force_key = false;
                            if out.send(&Msg::Video(vf)).is_err() {
                                break;
                            }
                        }
                    }
                    stop.store(true, Ordering::Relaxed);
                })
                .ok();
        }

        // ---- 剪贴板轮询线程：本机变了就发给对端 ----
        {
            let stop = stop.clone();
            let out = clip_out;
            thread::Builder::new()
                .name("qz-clip".into())
                .spawn(move || {
                    let mut last = crate::clipboard::get();
                    while !stop.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(600));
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

        Host { stop, outbox, inputs: in_tx, status, screen, backend }
    }

    pub fn outbox(&self) -> super::transport::Outbox {
        self.outbox.clone()
    }

    pub fn push_input(&self, ev: InputKind) {
        let _ = self.inputs.send(ev);
    }

    pub fn last_error(&self) -> String {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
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

pub struct Viewer {
    stop: Arc<AtomicBool>,
    input_tx: Sender<InputKind>,
    /// 控制指令（画质/关键帧/断开）走这里，与输入事件分开
    control_tx: Sender<Control>,
    canvas: Arc<Mutex<Canvas>>,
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
    pub screen: (u32, u32),
}

impl Viewer {
    /// 起一个主控端会话。`conn` 已经建好（P2P 或中继都行）。
    pub fn start(conn: Conn, screen: (u32, u32), stop: Arc<AtomicBool>) -> Viewer {
        let canvas = Arc::new(Mutex::new(Canvas {
            width: screen.0.max(1),
            height: screen.1.max(1),
            pixels: Vec::new(),
            version: 0,
            at: Instant::now(),
            frames: 0,
            keys: 0,
        }));
        let (in_tx, in_rx) = mpsc::channel::<InputKind>();
        let (ctrl_tx, ctrl_rx) = mpsc::channel::<Control>();
        let fps = Arc::new(AtomicU32::new(0));
        let kbps = Arc::new(AtomicU32::new(0));
        let sent = conn.sent.clone();
        let recv = conn.recv.clone();
        let out = conn.outbox();
        let rtt = Arc::new(AtomicU32::new(0));
        let ping_sent = Arc::new(AtomicU64::new(0));
        crate::app::log_line("远程画面接收启动");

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
            thread::Builder::new()
                .name("qz-view-clip".into())
                .spawn(move || {
                    let mut last = crate::clipboard::get();
                    while !stop.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(600));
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

        // ---- 收帧线程 ----
        {
            let canvas = canvas.clone();
            let stop = stop.clone();
            let kbps = kbps.clone();
            let mut conn = conn;
            let fps = fps.clone();
            let recv_bytes = conn.recv.clone();
            let ping_sent_rcv = ping_sent.clone();
            let rtt_rcv = rtt.clone();
            thread::Builder::new()
                .name("qz-view-recv".into())
                .spawn(move || {
                    let mut got = 0u32;
                    let mut last_stat = Instant::now();
                    let mut recv_files = crate::file_transfer::Receiver::new(crate::file_transfer::progress_map());
                    let file_out = conn.outbox();
                    loop {
                        if stop.load(Ordering::Relaxed) || !conn.alive() {
                            break;
                        }
                        match conn.try_recv() {
                            Some((Kind::Video, payload)) => {
                                let Ok(vf) = decode::<VideoFrame>(&payload) else { continue };
                                let Ok(img) = jpegdec::decode(&vf.data) else { continue };
                                let mut c = canvas.lock().unwrap();
                                // 尺寸变了（被控端切了分辨率）就重开画布
                                if c.width != vf.screen_w || c.height != vf.screen_h || c.pixels.is_empty() {
                                    c.width = vf.screen_w.max(1);
                                    c.height = vf.screen_h.max(1);
                                    // 新画布先填成不透明的深色。全 0 就是全透明，
                                    // 上传到纹理后会跟上一个帧叠在一起，画面拖影。
                                    let n = (c.width as usize) * (c.height as usize) * 4;
                                    c.pixels = vec![0u8; n];
                                    for px in c.pixels.chunks_exact_mut(4) {
                                        px.copy_from_slice(&[16, 18, 22, 255]);
                                    }
                                }
                                blit(&mut c, &img, vf.x, vf.y);
                                c.version = c.version.wrapping_add(1);
                                c.at = Instant::now();
                                c.frames += 1;
                                if vf.key {
                                    c.keys += 1;
                                }
                                got += 1;
                            }
                            Some((Kind::Bye, _)) => {
                                stop.store(true, Ordering::Relaxed);
                                break;
                            }
                            Some((Kind::Control, payload)) => {
                                if let Ok(Control::Pong(t)) = decode::<Control>(&payload) {
                                    let sent_at = ping_sent_rcv.load(Ordering::Relaxed);
                                    if sent_at == t {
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
                                    recv_files.on_chunk(msg);
                                }
                            }
                            Some((Kind::FileAck, payload)) => {
                                if let Ok(msg) = decode::<FileAck>(&payload) {
                                    recv_files.on_ack(msg);
                                }
                            }
                            Some(_) => {}
                            None => thread::sleep(Duration::from_millis(2)),
                        }
                        // 每秒统计一次
                        let el = last_stat.elapsed();
                        if el >= Duration::from_secs(1) {
                            let f = got as f32 / el.as_secs_f32();
                            fps.store((f * 10.0) as u32, Ordering::Relaxed);
                            let bytes = recv_bytes.take();
                            kbps.store(((bytes as f64 * 8.0) / el.as_secs_f64() / 1000.0) as u32, Ordering::Relaxed);
                            got = 0;
                            last_stat = Instant::now();
                        }
                    }
                    stop.store(true, Ordering::Relaxed);
                })
                .ok();
        }

        // ---- 发输入线程 ----
        {
            let stop = stop.clone();
            let out = out.clone();
            thread::Builder::new()
                .name("qz-view-send".into())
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

        Viewer { stop, input_tx: in_tx, control_tx: ctrl_tx, canvas, fps, kbps, sent, recv, rtt, ping_sent, outbox: out.clone(), screen }
    }

    pub fn outbox(&self) -> super::transport::Outbox {
        self.outbox.clone()
    }

    pub fn input(&self, ev: InputKind) {
        let _ = self.input_tx.send(ev);
    }

    /// 发控制指令（画质、关键帧等）
    pub fn control(&self, c: Control) {
        let _ = self.control_tx.send(c);
    }

    /// 当前链路延迟（毫秒）
    pub fn rtt_ms(&self) -> u32 {
        self.rtt.load(Ordering::Relaxed)
    }

    /// 取画布副本（只有版本变了才需要调用方重传纹理）
    pub fn snapshot(&self) -> Option<(u64, u32, u32, Vec<u8>)> {
        let c = self.canvas.lock().ok()?;
        if c.pixels.is_empty() {
            return None;
        }
        Some((c.version, c.width, c.height, c.pixels.clone()))
    }

    pub fn version(&self) -> u64 {
        self.canvas.lock().map(|c| c.version).unwrap_or(0)
    }

    /// 直接读画布，不拷贝。用完要尽快放手（持锁期间别做重活）
    pub fn with_canvas<R>(&self, f: impl FnOnce(&Canvas) -> R) -> Option<R> {
        self.canvas.lock().ok().map(|c| f(&c))
    }

    pub fn stats(&self) -> ViewerStats {
        let (frames, _keys) = self.canvas.lock().map(|c| (c.frames, c.keys)).unwrap_or((0, 0));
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

/// 尝试直连的候选地址，按顺序试，全部失败返回 `None`
///
/// 每一步都限 1.2 秒——三次都失败也只花 3.6 秒，
/// 用户感知是"卡一下然后切中继"，比一直转圈好。
pub fn try_direct(candidates: &[String]) -> Option<(Conn, Instant)> {
    for addr in candidates {
        let a = addr.trim();
        // 只连真正的 IP:port。`设备ID:21118` 这种会被 DNS 解析卡住十几秒，
        // 而 DNS 不受 connect_timeout 约束，是"一直转圈"的主要成因之一。
        if !super::transport::is_ip_port(a) {
            continue;
        }
        let t0 = Instant::now();
        if let Ok(stream) = super::transport::dial(addr, Duration::from_millis(1200)) {
            let path = if is_private(addr) {
                super::transport::Path::Lan
            } else {
                super::transport::Path::P2p
            };
            return Some((Conn::adopt(stream, path), t0));
        }
    }
    None
}

/// 粗判一个地址是不是内网。只用于给链路贴标签，不参与逻辑
fn is_private(addr: &str) -> bool {
    let host = addr.rsplit_once(':').map(|(h, _)| h).unwrap_or(addr);
    let host = host.trim_matches(['[', ']']);
    if host == "localhost" {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let oct = |i: usize| parts[i].parse::<u16>().unwrap_or(999);
    if oct(0) == 10 || oct(0) == 127 {
        return true;
    }
    if oct(0) == 192 && oct(1) == 168 {
        return true;
    }
    if oct(0) == 172 && (16..=31).contains(&oct(1)) {
        return true;
    }
    false
}



/// Unix 毫秒时间戳（Ping/Pong 用）
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
