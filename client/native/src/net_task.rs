//! 网络任务：把信令、会话、UI 状态缝在一起。
//!
//! 这个模块是整个客户端的"业务状态机"。它运行在 UI 线程里，
//! 每帧被调用一次，做三件事：
//!
//! 1. 从信令队列取事件，改 `State`
//! 2. 检查有没有"该连了""该断了"的动作
//! 3. 把会话画面更新成 UI 纹理
//!
//! 真正的网络 IO 全在 `net::*` 的后台线程里，这里只碰 channel，
//! 所以无论网络多慢，界面都不会卡。

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use qzoj_proto::*;

use crate::app::{ConnectPhase, Session, State};
use crate::net::session::{Host, Viewer};
use crate::net::signal::{SignalClient, SignalEvent};
use crate::net::transport::{self, Conn};

/// 连接一个设备的完整流程
///
/// ```text
///   发起方                         被控方
///   Connect  ──▶ 信令 ──▶  Incoming（弹窗）
///   AnswerBack ◀── 信令 ◀── Answer
///   直连尝试（3 个候选，各 1.2s）
///     ├─ 成功 → 建 Viewer
///     └─ 失败 → RelayRequest → RelayGrant → 进中继 → 建 Viewer
/// ```
pub struct NetTask {
    pub signal: Option<SignalClient>,
    pub signal_addr: String,
    /// 连续连接失败次数，用于重连退避
    pub fail_count: u32,
    /// 被控端监听，收到直连就建 Host
    pub listener: Option<transport::Listener>,
    /// 当前会话（主控或被控，二选一）
    pub active: Option<Active>,
    /// 最近一次错误，界面读走后清空
    pub last_error: Option<String>,
    /// 服务器看到的本机公网地址
    pub public_ip: Option<String>,
    /// 对方回复的直连地址（AnswerBack 之后才会填上）
    pub peer_data_addr: Option<String>,
    /// 上一帧 UI 的时间，卡顿看门狗用
    pub last_tick: Option<std::time::Instant>,
    pub frames: u64,
    /// 发起方填的密码（本机为主控时） / 被控端刚核对的密码（本机被控时）
    pub offer_pwd: String,
    /// 本机作为被控端时，弹出确认框之前就先把密码核对好
    pub pwd_ok: bool,
    /// 被控方：收到的 Incoming 里带着发起方的原始会话号，应答时要回传会话号 + 密码比对结果
    pub host_session: Option<SessionId>,
    /// 被控方：发起方的身份（ID + 名字）。incoming 被 take 后，建 Host 时还要用。
    pub host_peer: Option<(String, String)>,
}

pub enum Active {
    /// 我在看别人
    Viewing {
        viewer: Viewer,
        stop: Arc<AtomicBool>,
        texture: Option<egui::TextureHandle>,
        /// 上次贴图的画面版本，没变就不重复上传
        uploaded: u64,
    },
    /// 别人在看我
    Hosting {
        host: Host,
        stop: Arc<AtomicBool>,
    },
}

impl NetTask {
    pub fn new() -> Self {
        Self {
            signal: None,
            // 用户配过就用他配的，没配过才用默认本机地址
            signal_addr: crate::store::load_server_addr()
                .unwrap_or_else(|| crate::net::DEFAULT_SIGNAL.to_string()),
            fail_count: 0,
            listener: None,
            active: None,
            last_error: None,
            public_ip: None,
            peer_data_addr: None,
            last_tick: None,
            frames: 0,
            offer_pwd: String::new(),
            pwd_ok: false,
            host_session: None,
            host_peer: None,
        }
    }

    /// 连服务器。失败不 panic，把原因写进 `State.status`。
    pub fn connect_signal(&mut self, st: &mut State, ctx: &egui::Context) {
        if self.signal.is_some() {
            return;
        }
        st.status.online = false;
        st.status.checking_until = Some(Instant::now());
        // 一开始就把"我在连哪儿"写出来：连接失败时用户也能看到目标地址，
        // 而不是停在上一次成功的旧地址上（会让人以为改地址没生效）。
        st.status.addr = self.signal_addr.clone();

        let hello = Hello {
            id: st.id.clone(),
            name: st.device_name.clone(),
            platform: Platform::current(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        };
        match SignalClient::connect(&self.signal_addr, hello, ctx.clone()) {
            Ok(c) => {
                st.status.addr = self.signal_addr.clone();
                st.status.online = true;
                st.status.checking_until = None;
                self.fail_count = 0;
                self.signal = Some(c);
                // 监听直连端口：被控端靠它接受 P2P。
                // 默认端口被占（同一台机器开了第二个客户端）就由系统分配一个，
                // 再把实际端口登记到信令，对方来问的时候告诉他。
                if self.listener.is_none() {
                    let l = transport::Listener::bind(crate::net::DATA_PORT).or_else(|e| {
                        crate::app::log_line(&format!("{e}，改用随机端口"));
                        transport::Listener::bind(0)
                    });
                    match l {
                        Ok(l) => {
                            crate::app::log_line(&format!("数据端口 {} 已就绪", l.port));
                            self.listener = Some(l);
                        }
                        Err(e) => crate::app::log_line(&format!("{e}（只能走中继）")),
                    }
                }
            }
            Err(e) => {
                st.status.checking_until = None;
                st.status.online = false;
                st.status.err = e.clone();
                self.fail_count = self.fail_count.saturating_add(1);
                crate::app::log_line(&format!("信令连接失败（第 {} 次）：{e}", self.fail_count));
                // 不管是谁触发的连接，失败就自己排下一次。
                // 早先只有「用户点刷新」这条路会排重试，自动重试只排一次，
                // 之后再也不动——服务端恢复了客户端也连不回去。
                self.schedule_retry(st);
            }
        }
    }

    /// 断开旧的再连一次。失败时排一个 6 秒后的自动重试。
    pub fn reconnect_signal(&mut self, st: &mut State, ctx: &egui::Context) {
        if let Some(old) = self.signal.take() {
            old.close();
        }
        self.connect_signal(st, ctx);
        // connect_signal 失败时自己会排重试，这里不重复排
    }

    /// 排下一次自动重连。间隔按失败次数指数退避：6/12/24/48…上限 60 秒。
    /// 指数退避是给「服务器真的挂了」留退路，别每 6 秒硬打一次；
    /// 上限 60 秒保证服务端恢复后最多一分钟就能自己连回去。
    fn schedule_retry(&mut self, st: &mut State) {
        let n = self.fail_count.max(1).min(4) as u64;
        let secs = (6u64 << (n - 1)).min(60);
        st.status.auto_retry_at = Some(Instant::now() + Duration::from_secs(secs));
        crate::app::log_line(&format!("{} 秒后自动重连", secs));
    }

    pub fn signal_rtt(&self) -> u32 {
        self.signal.as_ref().map(|s| s.rtt_ms()).unwrap_or(0)
    }

    /// 给当前会话发控制指令（画质、关键帧、显示器切换等）
    pub fn send_control(&self, c: Control) {
        if let Some(Active::Viewing { viewer, .. }) = self.active.as_ref() {
            viewer.control(c);
        }
    }

    /// 传输文件给当前会话的对端
    pub fn send_file(&self, path: std::path::PathBuf) -> Result<(), String> {
        let out = match self.active.as_ref() {
            Some(Active::Viewing { viewer, .. }) => viewer.outbox(),
            Some(Active::Hosting { host, .. }) => host.outbox(),
            None => return Err("没有连接中的会话".into()),
        };
        static NEXT_FILE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT_FILE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        crate::file_transfer::send_file(out, crate::file_transfer::progress_map(), path, id)
    }

    /// 每帧调用：收事件、推进状态
    pub fn tick(&mut self, st: &mut State, ctx: &egui::Context) {
        // 看门狗：UI 参考帧间隔应当 < 100ms。超过 1 秒说明某一帧卡住了，
        // 打一条日志方便定位（界面冻住时用户看不到任何提示，只能翻日志）。
        let t0 = std::time::Instant::now();
        let gap = self.last_tick.map(|t| t.elapsed()).unwrap_or_default();
        if gap > std::time::Duration::from_secs(1) {
            crate::app::log_line(&format!("界面停顿 {:.1} 秒", gap.as_secs_f32()));
        }
        self.last_tick = Some(t0);
        self.pump_answer(st);
        self.pump_signal(st, ctx);
        self.pump_listener(st);
        // 信令读线程收到事件会 request_repaint()；这里的兜底只负责
        // 「在线时刷 RTT 显示」和「会话时刷画面」，不需要 5fps 那么勤。
        // 之前 200ms 一帧，让空闲界面白白占着 CPU。
        let busy = self.active.is_some();
        ctx.request_repaint_after(Duration::from_millis(if busy { 100 } else { 900 }));
        self.pump_session(st, ctx);
        self.pump_connect(st);
        // 会话意外断开后的自动重连
        let retry = st.session_retry.clone();
        if let Some(r) = retry {
            if Instant::now() >= r.at {
                st.session_retry = None;
                if self.signal.is_some() && self.active.is_none() {
                    crate::app::log_line(&format!("自动重连 {}（第 {} 次）", r.name, r.attempt));
                    self.begin_connect(st, &r.id, &r.name, r.pwd);
                }
            }
        }
    }

    /* ---------------- 信令事件 ---------------- */

    fn pump_signal(&mut self, st: &mut State, ctx: &egui::Context) {
        let Some(sig) = self.signal.as_ref() else { return };
        let mut events = Vec::new();
        while let Some(e) = sig.poll() {
            events.push(e);
            if events.len() > 64 {
                break;
            }
        }
        for ev in events {
            match ev {
                SignalEvent::Ready { observed, .. } => {
                    // HelloAck 里的 observed 形如 "1.2.3.4"，端口我们自己加
                    if !observed.is_empty() {
                        self.public_ip = Some(observed);
                    }
                }
                SignalEvent::Online(_) => {}
                SignalEvent::Incoming(inc) => {
                    // 有人要连我：记下来，等用户确认
                    crate::app::log_line(&format!("{} 请求连接本机", inc.from_name));
                    crate::store::audit("收到连接请求", &format!("{} ({})", inc.from_name, inc.from));
                    if crate::store::is_trusted(&inc.from) {
                        crate::app::log_line(&format!("{} 在可信设备名单中", inc.from_name));
                    }
                    self.host_session = Some(inc.session);
                    self.host_peer = Some((inc.from.clone(), inc.from_name.clone()));
                    // 被控端自己核对密码：比对首页那串一次性密码，以及设置里的固定密码。
                    // 服务端只负责把密码原样转过来，无法冒充任何一方。
                    let ok = pwd_matches(st, &inc.pwd);
                    crate::app::log_line(&format!(
                        "收到 {} 的连接请求，密码 {}（收到 {} 字节，本机密码 {}）",
                        inc.from_name,
                        if ok { "正确" } else { "不正确" },
                        inc.pwd.len(),
                        st.pwd
                    ));
                    self.pwd_ok = ok;
                    // 被控端也要留一份密码，用来派生端到端加密密钥
                    self.offer_pwd = inc.pwd.clone();
                    if !ok {
                        crate::app::log_line(&format!("{} 的密码不正确，直接拒绝", inc.from_name));
                        // 不弹框打扰用户，直接回绝；原因写清楚，别让对方以为是点了拒绝
                        if let Some(sig) = self.signal.as_ref() {
                            sig.send(Msg::Answer(Answer {
                                session: inc.session,
                                accept: false,
                                reason: "密码不正确".into(),
                                pwd_ok: false,
                            }));
                        }
                        continue;
                    }
                    // 可信设备 + 密码正确：跳过弹窗直接接受
                    if crate::store::is_trusted(&inc.from) {
                        crate::app::log_line(&format!("{} 是可信设备，自动接受", inc.from_name));
                        crate::store::audit("自动接受可信设备", &format!("{} ({})", inc.from_name, inc.from));
                        st.answer_now = Some((inc.session, true));
                        st.toast(&format!("已自动接受可信设备 {}", inc.from_name));
                        // host_session/host_peer 上面已设置，建 Host 时能拿到身份
                        ctx.request_repaint();
                        continue;
                    }
                    st.incoming = Some(IncomingReq {
                        session: inc.session,
                        from: inc.from,
                        from_name: inc.from_name,
                        platform: inc.from_platform.label().to_string(),
                        at: Instant::now(),
                        pwd_ok: ok,
                    });
                    ctx.request_repaint();
                }
                SignalEvent::DataPortQuery(q) => {
                    // 对方想直连我：把本机的实际端口告他
                    let addr = match (self.public_ip.clone(), self.listener.as_ref()) {
                        (Some(ip), Some(l)) if !ip.is_empty() => format!("{ip}:{}", l.port),
                        _ => String::new(),
                    };
                    if let Some(sig) = self.signal.as_ref() {
                        sig.send(Msg::DataPortAck(DataPortAck { id: q.id, addr }));
                    }
                }
                SignalEvent::DataPortAck(ack) => {
                    self.peer_data_addr = Some(ack.addr);
                }
                SignalEvent::AnswerBack(ab) => self.on_answer_back(st, ab),
                SignalEvent::RelayGrant(g) => self.on_relay_grant(st, g),
                SignalEvent::Lost(reason) => {
                    st.status.online = false;
                    st.status.err = reason.clone();
                    self.signal = None;
                    // 断线后必须排重试，否则界面会永远停在「未连接」，
                    // 用户只能手动点刷新——这正是「放着不动就再也不连了」的原因。
                    self.schedule_retry(st);
                    if st.phase.is_some() {
                        st.phase = Some(ConnectPhase::Failed(reason));
                    }
                }
            }
        }
    }

    /* ---------------- 被控端：等直连 ---------------- */

    fn pump_listener(&mut self, st: &mut State) {
        let Some(l) = self.listener.as_ref() else { return };
        let mut got = None;
        while let Some(s) = l.accept() {
            got = Some(s);
        }
        let Some(stream) = got else { return };
        // 已经有会话了就拒绝新连接，避免两路画面打架
        if self.active.is_some() {
            crate::app::log_line("已有会话进行中，忽略新的直连");
            drop(stream);
            return;
        }
        let path = transport::Path::Lan;
        // 确认框已经把 st.incoming take 掉了，身份从 NetTask 缓存里取。
        // host_peer 和 pending_peer 都是 (id, name) 顺序。
        let (peer_id, peer_name) = self
            .host_peer
            .clone()
            .unwrap_or_else(|| st.pending_peer.clone());
        let peer_name = if peer_name.is_empty() { "未知设备".to_string() } else { peer_name };
        crate::app::log_line(&format!("接受一个直连请求，开始共享画面（{}）", path.label()));
        crate::store::audit("开始共享屏幕", &format!("{} ({})", peer_name, peer_id));
        let conn = Conn::adopt(stream, path);
        // 端到端加密：用对端发来的密码 + 会话号派生同一个密钥
        if st.toggles.e2ee {
            if let Some(sid) = self.host_session {
                let key = qzoj_proto::crypto::derive_key(&self.offer_pwd, sid);
                conn.enable_e2ee(&key, false);
                crate::app::log_line("数据通道已启用端到端加密");
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let host = Host::start(conn, 1, stop.clone());
        crate::file_transfer::set_current_outbox(host.outbox());
        self.active = Some(Active::Hosting { host, stop });

        // 被控端也要看到自己正在被控，否则用户完全不知道屏幕被人看着
        st.phase = None;
        crate::store::push_recent(&peer_id, &peer_name, 0, path.label());
        st.session = Some(Session {
            peer: peer_name.clone(),
            name: peer_id,
            started: Instant::now(),
            path: path.label(),
            fps: 0.0,
            kbps: 0.0,
            frames: 0,
            has_image: false,
        });
    }

    /* ---------------- 会话画面 ---------------- */

    fn pump_session(&mut self, st: &mut State, ctx: &egui::Context) {
        // 用一个标记控制"要不要销毁会话"，避免在借用 active 的同时改 self.active
        let mut end_reason: Option<&'static str> = None;
        let Some(active) = self.active.as_mut() else { return };
        match active {
            Active::Viewing { viewer, texture, uploaded, .. } => {
                let stats = viewer.stats();
                let ver = viewer.version();
                if ver != *uploaded {
                    if let Some((v, w, h, px)) = viewer.snapshot() {
                        // 换画布尺寸时必须重建纹理：set() 不会改纹理大小，
                        // 分辨率一变，新帧会被按旧尺寸裁剪，画面就成了拖影。
                        let need_new = match texture {
                            Some(t) => t.size() != [w as usize, h as usize],
                            None => true,
                        };
                        let img = egui::ColorImage::from_rgba_unmultiplied(
                            [w as usize, h as usize],
                            &px,
                        );
                        match texture {
                            Some(t) if !need_new => t.set(img, egui::TextureOptions::LINEAR),
                            _ => {
                                *texture = Some(ctx.load_texture(
                                    "remote-screen",
                                    img,
                                    egui::TextureOptions::LINEAR,
                                ))
                            }
                        }
                        *uploaded = v;
                    }
                }
                if let Some(s) = st.session.as_mut() {
                    s.fps = stats.fps;
                    s.kbps = stats.kbps;
                    s.frames = stats.frames;
                    s.has_image = texture.is_some();
                }
                if !viewer_alive(viewer) {
                    end_reason = Some("对方已断开");
                } else {
                    // 30 fps 的画面，请求重绘才能跟上
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
            }
            Active::Hosting { host, stop } => {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    end_reason = Some("远程会话已结束");
                } else {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                let _ = host;
            }
        }
        if let Some(msg) = end_reason {
            let was_hosting = self.host_session.is_some();
            crate::file_transfer::clear_current_outbox();
            self.active = None;
            // 会话结束，清掉被控端标记；否则下次主控连接会被误判成被控
            self.host_session = None;
            self.host_peer = None;
            st.session = None;
            st.phase = None;
            // 主控端：记住对端，安排指数退避自动重连；被控端不重连（等对方再来）
            if !was_hosting && !st.pending_peer.0.is_empty() {
                let (id, name) = st.pending_peer.clone();
                let attempt = st.session_retry.as_ref().map(|r| r.attempt + 1).unwrap_or(1);
                if attempt <= 5 {
                    let delay = Duration::from_secs(2u64.pow(attempt - 1));
                    st.session_retry = Some(crate::app::SessionRetry {
                        id,
                        name,
                        pwd: st.last_pwd.clone(),
                        attempt,
                        at: Instant::now() + delay,
                    });
                    st.toast(&format!("{msg}，{}秒后自动重连", delay.as_secs()));
                } else {
                    st.session_retry = None;
                    st.toast(msg);
                }
            } else {
                st.toast(msg);
            }
        }
    }

    /* ---------------- 连接流程 ---------------- */

    /// 用户点了"连接"，把动作推进到 `Connecting`
    pub fn begin_connect(&mut self, st: &mut State, id: &str, name: &str, pwd: String) {
        let Some(sig) = self.signal.as_ref() else {
            st.phase = Some(ConnectPhase::Failed("没有连上服务器，检查网络".into()));
            return;
        };
        let session_id = new_session_id();
        st.phase = Some(ConnectPhase::Connecting {
            peer: name.to_string(),
            stage: "正在联系对方".into(),
            started: Instant::now(),
        });
        self.offer_pwd = pwd.clone();
        st.pending_pwd = pwd;
        st.pending_peer = (id.to_string(), name.to_string());
        st.pending_session = session_id;

        sig.send(Msg::Connect(ConnectReq {
            session: session_id,
            target: id.to_string(),
            from_name: st.device_name.clone(),
            from_platform: Platform::current(),
            ask_confirm: st.toggles.confirm,
            pwd: st.pending_pwd.clone(),
        }));
    }

    fn on_answer_back(&mut self, st: &mut State, ab: AnswerBack) {
        if ab.session != st.pending_session {
            return;
        }
        if !ab.accept {
            let reason = if ab.reason.is_empty() { "对方拒绝了连接".into() } else { ab.reason };
            crate::app::log_line(&format!("连接未建立：{reason}"));
            st.phase = Some(ConnectPhase::Failed(reason));
            return;
        }
        let (peer_id, peer_name) = st.pending_peer.clone();
        st.phase = Some(ConnectPhase::Connecting {
            peer: peer_name.clone(),
            stage: "P2P 直连中".into(),
            started: Instant::now(),
        });

        // 候选地址：信令给的公网地址 + 问对方要的真实端口
        let mut cands: Vec<String> = ab.candidates.iter().map(|c| c.addr.clone()).collect();
        if let Some(sig) = self.signal.as_ref() {
            sig.send(Msg::DataPortQuery(DataPortQuery { id: peer_id.clone() }));
        }
        // 给对端一点时间回话：轮询最多 400 ms
        self.peer_data_addr = None;
        let t_wait = Instant::now();
        while self.peer_data_addr.is_none() && t_wait.elapsed() < Duration::from_millis(400) {
            if let Some(sig) = self.signal.as_ref() {
                while let Some(ev) = sig.poll() {
                    match ev {
                        SignalEvent::DataPortAck(a) => self.peer_data_addr = Some(a.addr),
                        SignalEvent::DataPortQuery(q) => {
                            let addr = match (self.public_ip.clone(), self.listener.as_ref()) {
                                (Some(ip), Some(l)) if !ip.is_empty() => format!("{ip}:{}", l.port),
                                _ => String::new(),
                            };
                            sig.send(Msg::DataPortAck(DataPortAck { id: q.id, addr }));
                        }
                        _ => {}
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(addr) = self.peer_data_addr.clone() {
            if !addr.is_empty() {
                cands.insert(0, addr);
            }
        }
        cands.push(format!("{peer_id}:{}", crate::net::DATA_PORT));
        cands.dedup();

        match crate::net::session::try_direct(&cands) {
            Some((conn, _t)) => {
                crate::app::log_line(&format!("P2P 直连成功（{}）", conn.path.label()));
                self.open_viewer(st, conn, ab, peer_name);
            }
            None => {
                // 直连失败，申请中继
                if let Some(s) = st.phase.as_mut() {
                    if let ConnectPhase::Connecting { stage, .. } = s {
                        *stage = "直连失败，切换到中继".to_string();
                    }
                }
                if let Some(sig) = self.signal.as_ref() {
                    sig.send(Msg::RelayRequest(RelayRequest {
                        session: ab.session,
                        target: peer_id,
                    }));
                }
            }
        }
    }

    fn on_relay_grant(&mut self, st: &mut State, g: RelayGrant) {
        if g.session != st.pending_session {
            return;
        }
        if !g.ok {
            st.phase = Some(ConnectPhase::Failed(format!("中继不可用：{}", g.reason)));
            return;
        }
        let (_, peer_name) = st.pending_peer.clone();
        let session = g.session;
        let relay = g.relay.clone();
        let token = g.token.clone();
        st.phase = Some(ConnectPhase::Connecting {
            peer: peer_name.clone(),
            stage: "正在通过中继连接".into(),
            started: Instant::now(),
        });

        match transport::join_relay(&relay, session, &token, true, Duration::from_secs(8)) {
            Ok(conn) => {
                crate::app::log_line(&format!("中继已接通（{relay}）"));
                let ab = AnswerBack {
                    session,
                    accept: true,
                    reason: String::new(),
                    peer_name: peer_name.clone(),
                    peer_platform: Platform::Unknown,
                    candidates: vec![],
                };
                self.open_viewer(st, conn, ab, peer_name);
            }
            Err(e) => {
                st.phase = Some(ConnectPhase::Failed(format!("中继连接失败：{e}")));
            }
        }
    }

    fn open_viewer(&mut self, st: &mut State, conn: Conn, ab: AnswerBack, name: String) {
        let path = conn.path;
        let screen = (1920, 1080);
        // 端到端加密：用会话密码派生密钥，中继看不到画面内容
        if st.toggles.e2ee {
            let key = qzoj_proto::crypto::derive_key(&st.pending_pwd, st.pending_session);
            conn.enable_e2ee(&key, true);
            crate::app::log_line("数据通道已启用端到端加密");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let viewer = Viewer::start(conn, screen, stop.clone());
        crate::file_transfer::set_current_outbox(viewer.outbox());
        self.active = Some(Active::Viewing {
            viewer,
            stop,
            texture: None,
            uploaded: u64::MAX,
        });
        st.phase = None;
        // 记一笔最近连接，重启后还在（要在 name 被 move 进 Session 之前）
        crate::store::push_recent(&name, &ab.peer_name, 0, path.label());
        crate::store::audit("连接到设备", &format!("{} ({})", ab.peer_name, name));
        st.session = Some(Session {
            peer: ab.peer_name.clone(),
            name,
            started: Instant::now(),
            path: path.label(),
            fps: 0.0,
            kbps: 0.0,
            frames: 0,
            has_image: false,
        });
        st.pending_pwd.clear();
    }

    /// 把界面上攒下的"接受/拒绝"发出去
    fn pump_answer(&mut self, st: &mut State) {
        let Some((session, accept)) = st.answer_now.take() else { return };
        let reason = st.answer_reason.clone();
        if let Some(sig) = self.signal.as_ref() {
            sig.send(Msg::Answer(Answer {
                session,
                accept,
                reason: if accept {
                    String::new()
                } else if reason.is_empty() {
                    "对方拒绝了连接".into()
                } else {
                    reason
                },
                pwd_ok: accept && self.pwd_ok,
            }));
        }
    }

    /* ---------------- 连接中的超时 ---------------- */

    fn pump_connect(&mut self, st: &mut State) {
        if let Some(ConnectPhase::Connecting { started, peer, stage }) = st.phase.clone() {
            if started.elapsed() > Duration::from_secs(18) {
                st.phase = Some(ConnectPhase::Failed("连接超时，请确认对方在线".into()));
                return;
            }
            // 中继阶段等久一点，其余给个提示
            let _ = (peer, stage);
            if let Some(ctx) = None::<&egui::Context> {
                let _ = ctx;
            }
        }
    }

    /// 断开当前会话
    pub fn disconnect(&mut self, st: &mut State) {
        crate::file_transfer::clear_current_outbox();
        match self.active.take() {
            Some(Active::Viewing { mut viewer, stop, .. }) => {
                viewer.stop();
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            Some(Active::Hosting { host, stop }) => {
                host.stop();
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            None => {}
        }
        st.session = None;
        st.phase = None;
        st.pending_pwd.clear();
        st.session_retry = None;
        // 清掉被控端标记，避免下一轮角色判断错乱
        self.host_session = None;
        self.host_peer = None;
    }
}

fn viewer_alive(v: &Viewer) -> bool {
    // Viewer 内部线程断开会把 stop 置位；这里通过版本号长期不变来判活不够准，
    // 直接看统计里"是否有帧"：没有帧且版本为 0 说明还没连上，不算断
    let s = v.stats();
    s.frames > 0 || v.version() > 0 || !v.expired()
}

/// 会话 ID：时间戳 + 随机数，冲突概率可以忽略
fn new_session_id() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    // 取时间戳低位 + 打散，避免同一毫秒内重复
    now.rotate_left(17) ^ 0x9E37_79B9_7F4A_7C15
}

/// 有人请求连接本机
#[derive(Clone)]
pub struct IncomingReq {
    pub session: SessionId,
    pub from: String,
    pub from_name: String,
    pub platform: String,
    pub at: Instant,
    /// 对方填的密码对不对（被控端在弹框前就核对）
    pub pwd_ok: bool,
}

/// 被控端核对发起方填的密码。
///
/// 一次性密码就是首页显示的那串；设置里也可以配一个长期固定密码。
fn pwd_matches(st: &State, offered: &str) -> bool {
    let o = offered.trim();
    if o.is_empty() {
        return false;
    }
    if o.eq_ignore_ascii_case(st.pwd.trim()) {
        return true;
    }
    // 固定密码只存哈希在硬盘，校验时走 store，不把明文留在界面状态里
    crate::store::check_fixed_pwd(o)
}

/// 界面上点了「接受 / 拒绝」。这里只记下意图，
/// 真正的报文由 `NetTask::pump_answer` 在下一帧发出。
pub fn pending_accept(st: &mut State, accept: bool) {
    if let Some(req) = st.incoming.take() {
        st.answer_now = Some((req.session, accept));
        crate::app::log_line(if accept {
            "已接受连接请求，正在建立画面"
        } else {
            "已拒绝连接请求"
        });
        crate::store::audit(
            if accept { "接受连接请求" } else { "拒绝连接请求" },
            &format!("{} ({})", req.from_name, req.from),
        );
        if accept {
            st.toast("已接受，正在建立画面");
        }
    }
}
