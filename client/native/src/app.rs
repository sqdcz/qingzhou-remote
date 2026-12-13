//! 应用主体：状态、外壳（标题栏 + 侧栏）、路由。

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 后台拉用量的回传通道（HTTP 放线程里，不卡界面）
struct UsageChan {
    tx: Sender<crate::store::Usage>,
    rx: Mutex<Receiver<crate::store::Usage>>,
}
static USAGE_CHAN: OnceLock<UsageChan> = OnceLock::new();

fn usage_chan() -> &'static UsageChan {
    USAGE_CHAN.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        UsageChan { tx, rx: Mutex::new(rx) }
    })
}

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Layout, Margin, Rect, Sense, Stroke, Ui, Vec2};

use crate::theme::{self, Palette, Theme, SIDEBAR_W, TITLEBAR_H};
use crate::widgets::{self, draw_icon, text, Icon};
use crate::{fonts, views};


/* ==========================================================================
   数据模型
   ========================================================================== */

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Recent,
    Devices,
    Transfer,
    Usage,
    Settings,
}

impl View {
    pub fn label(&self) -> &'static str {
        match self {
            View::Home => "远程控制",
            View::Recent => "最近记录",
            View::Devices => "设备",
            View::Transfer => "文件传输",
            View::Usage => "用量与捐赠",
            View::Settings => "设置",
        }
    }
}

#[derive(Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub online: bool,
    pub rt: Option<u32>,
    pub tag: Option<&'static str>,
    pub is_self: bool,
}

#[derive(Clone)]
pub struct DeviceGroup {
    /// 分组标识，接内核后用于区分设备来源
    #[allow(dead_code)]
    pub key: &'static str,
    pub name: &'static str,
    pub icon: Icon,
    pub collapsed: bool,
    pub items: Vec<Device>,
}

#[derive(Clone)]
pub struct Recent {
    pub id: String,
    pub name: String,
    pub rt: u32,
    pub time: String,
    pub online: bool,
    pub tag: &'static str,
}

#[derive(Clone, Copy)]
pub struct Toggles {
    pub follow_system: bool,
    pub privacy: bool,
    pub fullscreen: bool,
}

impl Default for Toggles {
    fn default() -> Self {
        Self {
            follow_system: false,
            privacy: false,
            fullscreen: true,
        }
    }
}

pub struct Status {
    pub online: bool,
    pub rtt: u32,
    /// 当前信令地址，设置页显示
    pub addr: String,
    pub checking_until: Option<Instant>,
    /// 最近一次失败原因，悬停状态卡时显示
    pub err: String,
    /// 服务器看到的本机公网地址
    pub observed: String,
    /// 自动重连的时间点
    pub auto_retry_at: Option<Instant>,
}

/// 新设备列表里"本机"那条不来自服务器，单独放
impl Default for Status {
    fn default() -> Self {
        Self {
            online: false,
            rtt: 0,
            addr: String::new(),
            checking_until: None,
            err: String::new(),
            observed: String::new(),
            auto_retry_at: None,
        }
    }
}

/// 被控端等待对方接入的状态（点「接受」后 → 数据通道建立前）。
#[derive(Clone)]
pub struct HostWait {
    /// 对方的设备名
    pub peer: String,
    /// 对方 ID（格式化后）
    pub id: String,
    /// 当前阶段文案，会随直连失败切中继而更新
    pub stage: String,
    pub started: Instant,
    /// 失败原因（Some 时界面显示红色错误，不再转圈）
    pub failed: Option<String>,
}

/// 连接进度。`Some(Connecting)` 时首页显示进度条
#[derive(Clone)]
pub enum ConnectPhase {
    Connecting {
        peer: String,
        stage: String,
        started: Instant,
    },
    Failed(String),
}

impl ConnectPhase {
    pub fn is_idle(&self) -> bool {
        false
    }
}

pub struct State {
    pub theme: Theme,
    pub view: View,
    pub id: String,
    pub pwd: String,
    pub pwd_visible: bool,
    /// 用户自己设的长期固定密码（仅编辑时暂存明文，不落盘）
    pub fixed_pwd: String,
    /// 是否已经设置过固定密码（从 store 读取）
    pub fixed_pwd_set: bool,
    pub(crate) password_mode: std::io::Result<Option<crate::store::PasswordMode>>,
    /// 设置页是否正在编辑固定密码
    pub editing_fixed_pwd: bool,
    /// 设置页「固定密码」修改时暂存输入串（save_clicked 时一次写入磁盘）
    pub pwd_new: String,
    pub quick_code: String,
    pub toggles: Toggles,
    pub recent: Vec<Recent>,
    pub groups: Vec<DeviceGroup>,
    pub device_tab: views::devices::DeviceTab,
    /// 用量快照（从服务端拉，失败时用本地默认值）
    pub usage: crate::store::Usage,
    pub status: Status,
    pub remote_input: String,
    pub lan_address: String,
    pub lan_address_error: bool,
    pub toast: Option<(String, Instant)>,
    pub guide_open: bool,
    #[cfg(windows)]
    pub account: views::account::AccountPanel,
    pub profiles: crate::profile_ui::Profiles,
    #[cfg(windows)]
    pub player: crate::moonlight::Player,
    #[cfg(windows)]
    pub stream_launch: Option<(Instant, bool, std::sync::mpsc::Receiver<Result<String,String>>)>,
    pub route_report: String,
    pub failure_report: String,
    pub route_report_requested: bool,
    pub video_device: String,
    pub video_settings: crate::video_settings::VideoSettings,
    pub theme_choice: usize,
    /// 界面缩放倍率（egui zoom_factor），用户可在设置里调
    pub ui_scale: f32,
    /// 关闭窗口时是否最小化到托盘。默认 false——保证"点 × 一定能退出"
    pub minimize_to_tray: bool,
    /// 开机自启当前是否启用（每次进设置页时从系统读一次）
    pub autostart: bool,
    /// 自启动开关操作后的提示（成功/失败都放这儿）
    pub autostart_msg: Option<(String, bool)>,
    /// 副屏：正在投送的区域（None = 整屏）
    pub secondary: Option<qzoj_proto::SecondaryArea>,
    /// 副屏：正在框选时，按下与当前的归一化坐标（0..1）
    pub sec_drag: Option<((f32, f32), (f32, f32))>,
    /// 副屏：是否处于框选状态
    pub sec_picking: bool,
    /// 副屏：待发送的设置（Some(None) 表示恢复整屏）
    pub sec_send: Option<Option<qzoj_proto::SecondaryArea>>,
    /// 副屏：框选完成后的归一化矩形 (x, y, w, h)，等待折算成像素
    pub sec_pending: Option<(f32, f32, f32, f32)>,
    pub services: crate::views::services::Services,
    pub tailscale: crate::tailscale::Tailscale,
    pub rustdesk_peer_edit: String,
    pub rustdesk_launch: Option<std::sync::mpsc::Receiver<std::io::Result<()>>>,
    /// 会话窗口是否打开（原型：点设备进入）
    pub session: Option<Session>,
    pub transfers: Vec<Transfer>,
    pub dialog: Option<ConnectDialog>,
    /// 本机显示名，注册时告诉服务器
    pub device_name: String,
    /// 连接进度
    pub phase: Option<ConnectPhase>,
    /// 待连接的对端（ID、名字）与密码，等到 AnswerBack 用
    pub pending_peer: (String, String),
    pub pending_pwd: String,
    pub pending_session: qzoj_proto::SessionId,
    /// 有人请求连本机
    pub incoming: Option<crate::net_task::IncomingReq>,
    /// 确认框里「信任这台设备」的勾选状态。
    /// 必须放 State 里跨帧保存：放 views 里的局部变量会被每帧重置，
    /// 点了对勾下一帧就没了，等点「接受」时永远是 false，信任存不上。
    pub incoming_trust: bool,
    pub incoming_same_account: bool,
    pub incoming_permissions: qzoj_proto::permissions::HostPermissions,
    pub temporary_issued: Instant,
    pub host_grant: Option<crate::net_task::HostGrant>,
    /// 被控端已接受连接、但数据通道还没建起来时的等待状态。
    /// 这段空档之前界面什么都不显示（弹窗关了、会话还没起），
    /// 用户看着像没事，其实在等直连/中继配对，最长十几秒。
    pub host_wait: Option<HostWait>,
    /// 服务器上的设备列表（"我的设备"里的"云端"分组）
    pub peers: Vec<PeerRow>,
    /// 分享开关：被控端是否允许别人连
    pub sharing: bool,
    /// 用户点了"连接"，等主循环把它交给网络层
    pub pending_request: Option<(String, String, String)>,
    /// 用户点了状态卡的刷新
    pub reconnect_now: bool,
    /// 待发出的应答：(会话号, 是否接受)
    pub answer_now: Option<(qzoj_proto::SessionId, bool)>,
    /// 拒绝时给对方看的原因，留空则用默认文案
    pub answer_reason: String,
    /// 最近一次输入过的密码，重试时复用
    pub last_pwd: String,
    /// 用户点了连接进度卡的「取消」
    pub cancel_connect: bool,
    /// 用户点了失败卡上的「重试」
    pub retry_connect: bool,
    pub last_target: Option<(String, String)>,
    /// 会话意外断开后的自动重连上下文
    pub session_retry: Option<SessionRetry>,
    /// 安全锁定：解锁密码输入框内容
    pub lock_pwd: String,
    /// 安全锁定：设置密码时的「确认密码」输入框
    pub lock_confirm: String,
    /// 安全锁定：错误提示文字（空 = 无错误）
    pub lock_err: String,
    /// 最近连接页：清空记录的二次确认
    pub confirm_clear_recent: bool,
    /// 设置页：信任设备列表是否展开
    pub show_trusted: bool,
    /// 设置页「立即锁定」点到时置 true，由 App 每帧消费
    pub lock_now: bool,
    /// 客户端锁定总开关（关闭时设置页直接放开，不需要密码）
    pub lock_on: bool,
    /// 远程协助期间自动锁定，协助结束后自动解锁
    pub lock_on_remote: bool,
    /// 启动时自动锁定
    pub lock_on_start: bool,
    /// 最小化时自动锁定
    pub lock_on_min: bool,
    /// 锁定页是否处于「已锁定」态（false = 未锁定）
    pub locked: bool,
    /// 本次锁定是否由「远程协助」触发——协助结束后按这个自动解锁
    pub lock_by_remote: bool,
    /// 是否弹出「先设置锁定密码」引导（总开关开了但还没设密码）
    pub lock_guide: bool,
    /// 锁定引导是否已经在启动时自动弹过一次。
    /// 没这个标志，用户点「暂不设置」之后每帧都会被重新弹出来，永远困在锁屏页。
    pub lock_guide_asked: bool,

    /* ---------------- 远程终端 ---------------- */
    /// 终端面板是否展开
    pub term_open: bool,
    /// 终端本地端口（0 = 还没起来）
    pub term_port: u16,
    /// 终端状态文案：等待连接 / 已连上 / 失败原因
    pub term_state: String,
    /// 终端是否已真正打通（本地终端连进来了）
    pub term_live: bool,
    /// 用户点「打开终端窗口」，App 每帧消费一次
    pub term_launch: bool,
    /// 用户点「结束终端」，App 每帧消费一次
    pub term_close: bool,

    /* ---------------- 端口转发 ---------------- */
    /// 已建好的转发
    pub forwards: Vec<FwdRow>,
    /// 设置页正在编辑的转发目标（"主机:端口"）
    pub fwd_target_edit: String,
    /// 设置页正在编辑的本地端口（空 = 自动分配）
    pub fwd_local_edit: String,
    /// 用户点了「添加转发」
    pub fwd_add: bool,
    /// 用户点了某条转发的「删除」
    pub fwd_remove: Option<u32>,
    /// 转发面板的提示（校验失败等）
    pub fwd_msg: Option<(String, bool)>,
}

/// 一条端口转发在界面上的样子
#[derive(Clone)]
pub struct FwdRow {
    pub ch: u32,
    pub local_port: u16,
    /// 远端 host:port
    pub remote: String,
    /// 当前这条转发上活着几个连接
    pub conns: usize,
}

impl State {
    pub(crate) fn password_mode(&self) -> Option<crate::store::PasswordMode> {
        self.password_mode.as_ref().ok().map(|mode| {
            mode.unwrap_or_else(|| crate::store::PasswordMode::legacy_default(self.fixed_pwd_set))
        })
    }

    pub(crate) fn allows_temporary_password(&self) -> bool {
        self.password_mode().is_some_and(crate::store::PasswordMode::allows_temporary)
    }

    pub(crate) fn allows_lan_password(&self) -> bool {
        self.allows_temporary_password() || self.allows_fixed_password()
    }

    pub(crate) fn allows_fixed_password(&self) -> bool {
        self.fixed_pwd_set && self.password_mode().is_some_and(crate::store::PasswordMode::allows_fixed)
    }

    pub(crate) fn set_password_mode(&mut self, mode: crate::store::PasswordMode) -> std::io::Result<()> {
        if mode.allows_fixed() && crate::store::FixedPassword::load()?.is_none() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing fixed password"));
        }
        let had_temporary = self.allows_temporary_password();
        crate::store::save_password_mode(mode)?;
        self.password_mode = Ok(Some(mode));
        if had_temporary != mode.allows_temporary() {
            crate::net_task::rotate_temporary(self);
        }
        Ok(())
    }

    /// 锁定页是否要盖住界面。
    ///
    /// 返回 false 的两种情况：
    /// 1. 总开关关着（用户不想用这个功能，不能被锁在外面）；
    /// 2. 还没设密码——这时候不能「锁」，否则自己都解不开。
    ///    这种情况交给调用方引导「先设置密码」，见 `needs_lock_setup()`。
    pub fn is_locked(&self) -> bool {
        self.locked && self.lock_on && self.fixed_pwd_set
    }

    /// 总开关开着、但还没设密码：需要先引导用户设一次密码（设置密码 + 确认密码）
    pub fn needs_lock_setup(&self) -> bool {
        self.lock_on && !self.fixed_pwd_set
    }
}

/// 断线重连的状态：记住对端和退避次数
#[derive(Clone)]
pub struct SessionRetry {
    pub id: String,
    pub name: String,
    pub pwd: String,
    /// 第几次重试（用于指数退避，最大 5 次）
    pub attempt: u32,
    /// 下次重试时刻
    pub at: Instant,
}

/// 服务器上登记过、当前在线的设备
#[derive(Clone)]
pub struct PeerRow {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub online: bool,
}

pub struct Transfer {
    pub name: String,
    pub detail: String,
    pub progress: f32,
    pub done: bool,
    pub failed: bool,
}

/// 连接前的密码确认
#[derive(Clone)]
pub struct ConnectDialog {
    pub id: String,
    pub name: String,
    pub pwd: String,
    pub error: bool,
    pub focus_password: bool,
}

#[derive(Clone)]
pub struct Session {
    pub peer: String,
    pub name: String,
    pub started: Instant,
    /// "P2P" / "中继" / "局域网"
    pub path: &'static str,
    pub fps: f32,
    pub kbps: f32,
    pub frames: u64,
    /// 画布是否已有内容（决定显示画面还是"等待首帧"）
    pub has_image: bool,
}

impl Default for State {
    fn default() -> Self {
        let (id, pwd, quick_code) = crate::identity::load_or_create();
        let host = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "我的电脑".into());
        State {
            theme: Theme::Light,
            view: View::Home,
            id,
            pwd,
            pwd_visible: true,
            fixed_pwd: String::new(),
            fixed_pwd_set: crate::store::has_fixed_pwd(),
            password_mode: crate::store::load_password_mode(),
            editing_fixed_pwd: false,
            pwd_new: String::new(),
            quick_code,
            device_tab: views::devices::DeviceTab::default(),
            toggles: Toggles::default(),
            recent: crate::store::load_recent(),
            usage: crate::store::Usage::default(),
            groups: vec![DeviceGroup {
                key: "computer",
                name: "本机设备",
                icon: Icon::Monitor,
                collapsed: false,
                items: vec![Device {
                    id: String::new(),
                    name: host.clone(),
                    platform: "这台设备".into(),
                    online: true,
                    rt: None,
                    tag: None,
                    is_self: true,
                }],
            }],
            status: Status::default(),
            remote_input: String::new(),
            lan_address: String::new(),
            lan_address_error: false,
            toast: None,
            guide_open: true,
            #[cfg(windows)]
            account: Default::default(),
            profiles: Default::default(),
            #[cfg(windows)]
            player: Default::default(),
            #[cfg(windows)]
            stream_launch: None,
            route_report: String::new(),
            failure_report: String::new(),
            route_report_requested: false,
            video_device: String::new(),
            video_settings: crate::video_settings::VideoSettings::load(""),
            theme_choice: 0,
            ui_scale: crate::store::load_ui_scale(),
            minimize_to_tray: crate::store::load_minimize_to_tray(),
            autostart: matches!(crate::autostart::status(), crate::autostart::Support::Yes(true)),
            autostart_msg: None,
            secondary: None,
            sec_drag: None,
            sec_picking: false,
            sec_send: None,
            sec_pending: None,
            services: Default::default(),
            tailscale: Default::default(),
            rustdesk_peer_edit: String::new(),
            rustdesk_launch: None,
            session: None,
            dialog: None,
            device_name: host,
            phase: None,
            pending_peer: (String::new(), String::new()),
            pending_pwd: String::new(),
            pending_session: 0,
            incoming: None,
            incoming_trust: false,
            incoming_same_account: false,
            incoming_permissions: Default::default(),
            temporary_issued: Instant::now(),
            host_grant: None,
            host_wait: None,
            peers: Vec::new(),
            transfers: Vec::new(),
            sharing: true,
            pending_request: None,
            reconnect_now: false,
            answer_now: None,
            answer_reason: String::new(),
            last_pwd: String::new(),
            cancel_connect: false,
            retry_connect: false,
            last_target: None,
            session_retry: None,
            lock_pwd: String::new(),
            lock_confirm: String::new(),
            lock_err: String::new(),
            confirm_clear_recent: false,
            show_trusted: false,
            lock_now: false,
            lock_on: crate::store::load_lock_flag("lock_on", false),
            lock_on_remote: crate::store::load_lock_flag("lock_on_remote", true),
            lock_on_start: crate::store::load_lock_flag("lock_on_start", false),
            lock_on_min: crate::store::load_lock_flag("lock_on_min", false),
            locked: false,
            lock_by_remote: false,
            lock_guide: false,
            lock_guide_asked: false,
            term_open: false,
            term_port: 0,
            term_state: String::new(),
            term_live: false,
            term_launch: false,
            term_close: false,
            forwards: Vec::new(),
            fwd_target_edit: String::new(),
            fwd_local_edit: String::new(),
            fwd_add: false,
            fwd_remove: None,
            fwd_msg: None,
        }
    }
}

impl State {
    pub fn pal(&self) -> Palette {
        self.theme.palette()
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    /// 本机 ID 变化后同步设备列表里的「本机」条目
    pub fn sync_self_id(&mut self) {
        if let Some(g) = self.groups.first_mut() {
            if let Some(d) = g.items.first_mut() {
                if d.is_self {
                    d.id = self.id.clone();
                }
            }
        }
    }
}

/* ==========================================================================
   App
   ========================================================================== */

pub struct App(std::sync::Arc<Mutex<Desktop>>);

struct Desktop {
    pub st: State,
    /// 实际用到的中文字体路径，设置页「关于」要用
    #[allow(dead_code)]
    pub font_path: Option<String>,
    /// 首帧把主题推给系统窗口（深色标题栏）
    pub theme_applied: bool,
    pub first_frame: bool,
    /// 是否已经尝试过首次连接（首帧标志位在本帧开头就被消费了，不能用它判断）
    pub boot_connected: bool,
    /// 网络状态机
    pub net: crate::net_task::NetTask,
    /// 启动自动锁定是否已判定过（只判一次，避免每帧重新锁定）
    pub lock_start_checked: bool,
    /// 上次刷新设备列表的时间，用于节流查询
    pub last_query: Option<Instant>,
    /// 上次拉用的时间，60 秒一次
    pub last_usage: Option<Instant>,
    was_hosting: bool,
    #[cfg(windows)]
    was_background: bool,
    /// 延迟到这一刻再判断能否隐藏（托盘线程注册图标需要一点时间）
    pub hide_at: Option<Instant>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(windows)]
        crate::views::settings::sunshine::restore(&cc.egui_ctx);
        Self::drive(Desktop::new(cc), cc.egui_ctx.clone())
    }

    fn drive(desktop: Desktop, ctx: egui::Context) -> Self {
        let desktop = std::sync::Arc::new(Mutex::new(desktop));
        let weak = std::sync::Arc::downgrade(&desktop);
        std::thread::Builder::new().name("qz-session-tick".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_millis(100));
            let Some(desktop) = weak.upgrade() else { break };
            let mut desktop = desktop.lock().unwrap();
            let Desktop { st, net, .. } = &mut *desktop;
            if net.needs_session_tick(st) { net.tick(st, &ctx, false); }
            #[cfg(windows)]
            {
                if st.session.is_some() && st.player.direct_active() { st.player.shutdown(); }
                let viewing = matches!(net.active.as_ref(), Some(crate::net_task::Active::Viewing { viewer, .. })
                    if viewer.host_permissions().is_some_and(|p| p.sunshine_stream));
                st.player.check_session(st.session.as_ref().filter(|_| viewing).map(|s| s.started));
            }
            desktop.update_session_window(&ctx);
        }).expect("启动会话维护线程");
        Self(desktop)
    }

    #[cfg(test)]
    pub(crate) fn without_window(st: State, net: crate::net_task::NetTask) -> Self {
        Self::drive(Desktop::with_state(st, None, net), egui::Context::default())
    }

    #[cfg(test)]
    pub(crate) fn with_network<R>(&self, f: impl FnOnce(&mut crate::net_task::NetTask, &mut State) -> R) -> R {
        let mut desktop = self.0.lock().unwrap();
        let Desktop { net, st, .. } = &mut *desktop;
        f(net, st)
    }
}

impl eframe::App for App {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.0.lock().unwrap().clear_color(visuals)
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let mut desktop = self.0.lock().unwrap();
        #[cfg(windows)]
        desktop.st.player.set_frame(frame);
        desktop.update(ctx, frame);
        #[cfg(windows)]
        {
            let started = desktop.st.session.as_ref().map(|s| s.started);
            desktop.st.player.finish_frame(started);
            desktop.st.player.finish_presentation(ctx);
        }
    }
}

impl Desktop {
    /// 恢复托盘或任务栏里的主窗口。
    fn show_main_window(&mut self, ctx: &egui::Context, from: &str) {
        self.hide_at = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        // 叫窗口出来的时候不自动解锁：锁定是用户主动设的保护，不能被绕过。
        log_line(&format!("显示主界面（来源：{from}）"));
    }

    #[cfg(windows)]
    fn suspend_on_close(&mut self, ctx: &egui::Context, tray_ready: bool) -> bool {
        let can_hide = self.st.minimize_to_tray && tray_ready;
        let session_running = self.net.active.is_some()
            || self.st.incoming.is_some()
            || self.st.host_wait.is_some()
            || matches!(self.st.phase, Some(ConnectPhase::Connecting { .. }));
        if !can_hide && !session_running {
            return false;
        }

        self.hide_at = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(if can_hide {
            egui::ViewportCommand::Visible(false)
        } else {
            egui::ViewportCommand::Minimized(true)
        });
        true
    }

    fn update_hosting_window(&mut self, _ctx: &egui::Context, hosting: bool) {
        if hosting && !self.was_hosting {
            // Keep the pairing panel visible for a first connection.
            _ctx.request_repaint();
            if self.st.lock_on_remote && !self.st.locked && self.st.fixed_pwd_set {
                self.st.locked = true;
                self.st.lock_by_remote = true;
                crate::store::audit("安全锁定", "远程协助期间自动锁定");
            }
        } else if !hosting && self.st.lock_by_remote {
            self.st.lock_by_remote = false;
            self.st.locked = false;
            self.st.lock_pwd.clear();
            self.st.lock_err.clear();
            log_line("远程协助结束：自动解除锁定");
        }
        self.was_hosting = hosting;
    }

    fn update_session_window(&mut self, ctx: &egui::Context) {
        let hosting = matches!(self.net.active, Some(crate::net_task::Active::Hosting { .. }));
        self.update_hosting_window(ctx, hosting);
        #[cfg(windows)]
        {
            let background = crate::tray::window_in_background();
            if self.was_background && !background {
                ctx.request_repaint();
            }
            self.was_background = background;
        }
    }

    /// 统一退出：落审计，然后结束进程。
    ///
    /// 教训：退出路径上**不能**做任何可能阻塞的事。之前是「先写审计再 exit」，
    /// 审计要走文件 IO，遇到杀软扫描/磁盘忙就会卡住，
    /// 用户看到的就是「点了退出，程序还在，过很久才没」。
    /// 现在：置退出标志 → 起一个短命线程慢慢写审计 → 主线程立刻 exit。
    /// 进程没了，单实例锁随之释放，用户马上能重新打开。
    fn exit(&mut self, from: &str) -> ! {
        #[cfg(windows)]
        self.st.player.shutdown();
        if !quit_requested() {
            log_line_raw(&format!("开始退出（来源：{from}）"));
            // 审计放到后台，不阻塞退出
            std::thread::spawn(|| {
                crate::store::audit("退出程序", "用户操作");
            });
        }
        quit_now();
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        log_line("窗口回调已触发（App::new），开始装字体…");
        let font_path = fonts::install(&cc.egui_ctx);
        install_style(&cc.egui_ctx);

        let mut st = State::default();
        st.sync_self_id();
        // 界面缩放：把用户上次选的倍率应用到整个 egui（字号、按钮、间距一起放大）
        cc.egui_ctx.set_zoom_factor(st.ui_scale);
        if let Some(p) = &font_path {
            log_line(&format!("中文字体：{p}"));
        } else {
            log_line("未找到中文字体，界面中的中文会显示成方块");
        }

        if let Some(t) = crate::START.get() {
            log_line(&format!("界面构建完成，耗时 {:.0} ms", t.elapsed().as_secs_f64() * 1000.0));
        }
        // 托盘：关闭窗口只是隐藏，右键菜单可显示/锁定/退出。
        // 把 egui Context 交给托盘线程，点图标时能主动唤醒隐藏的主窗口。
        #[cfg(windows)]
        crate::tray::attach_window(cc);
        crate::tray::attach_context(cc.egui_ctx.clone());
        Self::with_state(st, font_path, crate::net_task::NetTask::new())
    }

    fn with_state(st: State, font_path: Option<String>, net: crate::net_task::NetTask) -> Self {
        Desktop {
            st,
            font_path,
            theme_applied: false,
            first_frame: true,
            boot_connected: false,
            lock_start_checked: false,
            net,
            last_query: None,
            last_usage: None,
            was_hosting: false,
            #[cfg(windows)]
            was_background: false,
            hide_at: if START_HIDDEN.load(std::sync::atomic::Ordering::Relaxed) {
                Some(Instant::now() + std::time::Duration::from_millis(1500))
            } else {
                None
            },
        }
    }
}

impl Desktop {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        let c = self.st.pal().bg;
        [
            c.r() as f32 / 255.0,
            c.g() as f32 / 255.0,
            c.b() as f32 / 255.0,
            1.0,
        ]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            #[cfg(windows)]
            if self.suspend_on_close(ctx, crate::tray::is_ready()) {
                return;
            }
            self.exit("关闭窗口");
        }

        self.st.tailscale.poll(ctx);
        if let Some(rx) = &self.st.rustdesk_launch {
            match rx.try_recv() {
                Ok(result) => {
                    self.st.rustdesk_launch = None;
                    if let Err(error) = result { self.st.toast(format!("请检查 RustDesk 官方客户端或双引擎便携包：{error}")); }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.st.rustdesk_launch = None;
                    self.st.toast("RustDesk 启动任务已中断");
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }

        // 托盘菜单动作。
        // 注意：托盘事件来自独立的 qz-tray 线程，那一侧只往 channel 里塞一个枚举，
        // 并主动 request_repaint 唤醒本帧；绝不做日志/IO —— 否则会卡住菜单本身。
        while let Some(action) = crate::tray::try_recv() {
            match action {
                crate::tray::TrayAction::Show | crate::tray::TrayAction::TrayClick => {
                    self.show_main_window(ctx, "托盘菜单");
                }
                crate::tray::TrayAction::Lock => {
                    self.show_main_window(ctx, "托盘锁定");
                    crate::app::request_lock(&mut self.st, "托盘菜单");
                }
                crate::tray::TrayAction::Help => {
                    self.show_main_window(ctx, "托盘帮助");
                    self.st.toast("帮助：输入对方 ID 和一次性密码连接；被控端需点「接受」。");
                }
                crate::tray::TrayAction::Update => {
                    self.show_main_window(ctx, "托盘更新");
                    ctx.open_url(egui::OpenUrl::new_tab(crate::views::settings::UPDATES_URL));
                }
            }
        }

        // 用户又双击了一次图标（新进程通过命名事件通知我们）→ 把窗口叫到前面。
        // 这个标志来自托盘监听线程，没有 egui Context，所以要顺便请求一次重绘，
        // 否则界面静止时永远轮不到这一帧。
        if crate::tray::take_activate_request() {
            log_line("收到「显示主界面」外部请求（重复启动）");
            self.show_main_window(ctx, "重复启动");
        } else if crate::tray::activate_pending() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        // 最小化时自动锁定：靠窗口最小化状态触发
        if self.st.lock_on_min && self.st.fixed_pwd_set && !self.st.is_locked() {
            let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
            if minimized {
                self.st.locked = true;
                log_line("窗口最小化：自动锁定");
            }
        }

        // `--tray` 启动：等托盘真的挂上了再隐藏。
        // 托盘失败时保持窗口可见——宁可弹出来，也不做"看不见的后台进程"。
        if let Some(at) = self.hide_at {
            if Instant::now() >= at {
                self.hide_at = None;
                if crate::tray::is_ready() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    log_line("开机自启：已静默进入托盘");
                } else {
                    log_line("开机自启：托盘未就绪，保持窗口显示");
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }

        // winit 提供整窗口文件拖放事件，集中消费每批文件。
        if self.st.session.is_some() || (self.st.phase.is_none() && self.st.view == View::Transfer) {
            let files = ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
            if !files.is_empty() {
                let active = self.st.session.as_ref().and(self.net.active.as_ref());
                let permission = views::transfer::send_permission(&self.st, active, ctx);
                views::transfer::send_files(&mut self.st, permission, files.into_iter().map(|file| file.path));
            }
        }

        // 副屏：把框选结果发给被控端
        if let Some(v) = self.st.sec_send.take() {
            self.net.send_control(qzoj_proto::Control::Secondary(v));
            self.st.secondary = v;
            match v {
                Some(a) => self
                    .st
                    .toast(format!("副屏已开启：{}×{}", a.w, a.h)),
                None => self.st.toast("已恢复整屏"),
            }
        }

        // 设置页「立即锁定」按钮（跨平台，不依赖托盘）
        if self.st.lock_now {
            self.st.lock_now = false;
            crate::app::request_lock(&mut self.st, "设置页");
        }

        if std::mem::take(&mut self.st.route_report_requested) { self.st.route_report = self.net.route_diagnostics(); }
        #[cfg(windows)]
        {
            let idle = self.net.active.is_none() && self.st.session.is_none() && self.st.phase.is_none()
                && self.st.host_wait.is_none() && self.st.incoming.is_none() && self.st.pending_request.is_none();
            if self.st.account.apply_official_selection(ctx, idle) {
                self.st.services.reconnect = true;
            }
        }
        if std::mem::take(&mut self.st.services.reconnect) {
            self.st.profiles = Default::default();
            self.st.services = Default::default();
            self.st.status.err.clear();
            self.st.status.online = false;
            self.net.reconnect_signal(&mut self.st, ctx);
        }


        // 锁定总开关开着但没密码：只在启动时主动引导一次。
        // 不能每帧都强制弹——用户点「暂不设置」之后会被立刻重新弹出来，永远出不去。
        if self.st.lock_on && !self.st.fixed_pwd_set && !self.st.lock_guide_asked {
            self.st.lock_guide_asked = true;
            self.st.lock_guide = true;
            self.st.locked = false;
            log_line("客户端锁定已开启但未设密码：弹出设置密码引导");
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }

        // 启动自动锁定：只在第一帧判定一次
        if self.st.lock_on_start && !self.lock_start_checked {
            if self.st.fixed_pwd_set {
                self.st.locked = true;
                crate::store::audit("安全锁定", "启动自动锁定");
            } else {
                self.st.lock_guide = true;
            }
        }

        if !self.lock_start_checked && self.first_frame {
            self.lock_start_checked = true;
        }

        if self.first_frame {
            self.first_frame = false;
            if let Some(t) = crate::START.get() {
                log_line(&format!("首帧完成，冷启动 {:.0} ms", t.elapsed().as_secs_f64() * 1000.0));
            }
        }

        // 跟着系统深浅色走（用户在设置里勾了"跟随系统"时）
        if self.st.toggles.follow_system {
            let dark = ctx.style().visuals.dark_mode;
            let want = if dark { Theme::Dark } else { Theme::Light };
            if want != self.st.theme {
                self.st.theme = want;
                self.st.theme_choice = if dark { 1 } else { 0 };
                apply_system_theme(ctx, want);
            }
        }

        // 首次和主题切换时，把标题栏颜色同步给窗口管理器
        if !self.theme_applied {
            apply_system_theme(ctx, self.st.theme);
            self.theme_applied = true;
        }

        // toast 3 秒后消失
        if let Some((_, at)) = &self.st.toast {
            if at.elapsed() > Duration::from_secs(3) {
                self.st.toast = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }

        // 首次运行：自动连信令服务器
        if !self.boot_connected {
            self.boot_connected = true;
            self.net.connect_signal(&mut self.st, ctx);
        }

        // 用户点了状态卡的刷新：重连信令
        if self.st.reconnect_now {
            self.st.reconnect_now = false;
            self.st.status.err.clear();
            self.net.reconnect_signal(&mut self.st, ctx);
        }

        // 连接进度卡上的取消 / 重试
        if self.st.cancel_connect {
            self.st.cancel_connect = false;
            self.net.disconnect(&mut self.st);
            self.st.toast("已取消连接");
        }
        if self.st.retry_connect {
            self.st.retry_connect = false;
            // 重试沿用上次的 ID 和密码，不再让用户重敲一遍
            if let Some((id, name)) = self.st.last_target.clone() {
                self.st.pending_request = Some((id, name, self.st.last_pwd.clone()));
            }
        }

        // 用户点了"连接"：交给网络层
        if let Some((id, name, pwd)) = self.st.pending_request.take() {
            self.st.session_retry = None;
            self.st.last_target = Some((id.clone(), name.clone()));
            self.net.begin_connect(&mut self.st, &id, &name, pwd, ctx);
        }

        // 用量：60 秒拉一次，后台线程不卡界面
        let need_usage = self.last_usage.map(|t| t.elapsed() >= Duration::from_secs(60)).unwrap_or(true);
        if need_usage && self.st.status.online && !self.net.signal_addr.is_empty() {
            self.last_usage = Some(Instant::now());
            let id = self.st.id.clone();
            let host = self.net.signal_addr.clone();
            std::thread::spawn(move || {
                if let Some(u) = crate::store::fetch_usage(&host, &id) {
                    let _ = usage_chan().tx.send(u);
                }
            });
        }
        if let Ok(u) = usage_chan().rx.lock().unwrap().try_recv() {
            self.st.usage = u;
        }

        // 文件传输进度（后台线程写，这里读出来给界面）
        self.st.transfers = crate::file_transfer::ui_progress();

        // 网络状态机：收事件、推进连接流程、刷新画面纹理
        self.net.tick(&mut self.st, ctx, true);
        self.update_session_window(ctx);
        if self.st.status.online {
            self.st.status.rtt = self.net.signal_rtt();
        }
        // 断线时必须有节奏地重绘：
        // 之前只在「断线且没有错误」时才重绘，一旦有错误（比如第一次连不上服务器就会写错误），
        // 界面就**永久停止刷新**——用户看到的是「点了没反应、窗口像死了」，
        // 其实只是没有新帧。现在只要没在线就保持 500ms 心跳，状态卡和倒计时都能动。
        if !self.st.status.online {
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        let pal = self.st.pal();
        let st = &mut self.st;

        // 安全锁定时不渲染任何底层内容，杜绝交互穿透
        if !st.is_locked() {
            #[cfg(windows)]
            let direct = st.player.direct_active() && st.session.is_none() && st.phase.is_none()
                && st.dialog.is_none() && st.incoming.is_none() && !st.lock_guide;
            #[cfg(not(windows))]
            let direct = false;
            #[cfg(windows)]
            let fullscreen = st.player.fullscreen();
            #[cfg(not(windows))]
            let fullscreen = false;
            if direct {
                #[cfg(windows)]
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    if fullscreen || !titlebar(ui, st) {
                        views::session::show_direct(ui, st);
                    }
                });
            } else if st.session.is_some() {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    if fullscreen || !titlebar(ui, st) {
                        views::session::show(ui, st, &mut self.net);
                    }
                });
            } else if st.phase.is_some() {
                egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.bg)).show(ctx, |ui| {
                    titlebar(ui, st);
                    ui.add_enabled_ui(st.dialog.is_none() && st.incoming.is_none() && !st.lock_guide, |ui| {
                        views::home::outgoing_connection(ui, st);
                    });
                });
            } else {
                main_shell(ctx, st, &pal);
            }
            if st.incoming.is_none() && !st.lock_guide { views::dialog::show(ctx, st); }
            if st.incoming.is_some() { views::incoming::show(ctx, st); }
            draw_toast(ctx, st);
        } // end if !st.is_locked()

        // 安全锁定遮罩：盖住一切，输入密码才能解锁
        if st.is_locked() || st.lock_guide {
            views::lock::show(ctx, st);
        }
    }
}

/* ==========================================================================
   外壳：标题栏
   ========================================================================== */

fn main_shell(ctx: &egui::Context, st: &mut State, pal: &Palette) {
    let compact = ctx.screen_rect().width() < 800.0;
    if !compact {
        egui::SidePanel::left("sidebar")
            .exact_width(SIDEBAR_W)
            .resizable(false)
            .frame(egui::Frame::new().fill(pal.bg_sidebar))
            .show(ctx, |ui| sidebar(ui, st));
    }

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(pal.bg))
        .show(ctx, |ui| {
            titlebar(ui, st);
            if compact {
                ui.horizontal_wrapped(|ui| {
                    for view in [View::Home, View::Devices, View::Recent, View::Transfer, View::Usage, View::Settings] {
                        if ui.selectable_label(st.view == view, view.label()).clicked() {
                            st.view = view;
                        }
                    }
                });
                status_card(ui, pal, st);
            }
            let pal = st.pal();
            // 侧栏右侧 1px 分隔线：SidePanel 自带的边框太粗，这里自己画
            ui.painter().vline(
                ui.max_rect().left(),
                ui.max_rect().y_range(),
                Stroke::new(1.0, pal.border),
            );

            if st.host_wait.is_some() || st.session_retry.is_some() {
                let inset = ((ui.available_width() - theme::CONTENT_MAX_W) / 2.0).max(16.0);
                egui::Frame::new().inner_margin(egui::Margin::symmetric(inset.min(127.0) as i8, 4)).show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("connection-status").max_height(ui.available_height() * 0.48).show(ui, |ui| {
                        views::home::connection_status(ui, st);
                    });
                });
            }
            egui::ScrollArea::vertical()
                .id_salt(st.view.label())
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    content(ui, st);
                });
        });
}

#[cfg(all(test, windows))]
mod window_lifecycle_tests {
    use super::*;
    use egui::ViewportCommand;

    fn window_commands(ctx: &egui::Context, mut operation: impl FnMut(&egui::Context)) -> Vec<ViewportCommand> {
        let mut output = ctx.run(egui::RawInput::default(), |ctx| operation(ctx));
        output.viewport_output.remove(&egui::ViewportId::ROOT).unwrap().commands
    }

    #[test]
    fn closing_preserves_connection_with_or_without_a_tray() {
        let ctx = egui::Context::default();
        let mut desktop = Desktop::with_state(State::default(), None, crate::net_task::NetTask::new());
        desktop.st.minimize_to_tray = false;
        assert!(!desktop.suspend_on_close(&ctx, true));
        desktop.st.phase = Some(ConnectPhase::Connecting {
            peer: "隔离会话".into(), stage: "等待回环".into(), started: Instant::now(),
        });
        desktop.st.minimize_to_tray = true;
        for (tray_ready, command) in [(false, ViewportCommand::Minimized(true)), (true, ViewportCommand::Visible(false))] {
            let commands = window_commands(&ctx, |ctx| assert!(desktop.suspend_on_close(ctx, tray_ready)));
            assert_eq!(commands, [ViewportCommand::CancelClose, command]);
            assert!(matches!(desktop.st.phase, Some(ConnectPhase::Connecting { .. })));
        }
        let commands = window_commands(&ctx, |ctx| desktop.show_main_window(ctx, "隔离测试"));
        assert_eq!(commands, [ViewportCommand::Visible(true), ViewportCommand::Minimized(false), ViewportCommand::Focus]);
    }

    #[test]
    fn hosting_keeps_pairing_visible_and_respects_lock_policy() {
        let ctx = egui::Context::default();
        let state = State { lock_on_remote: true, fixed_pwd_set: true, locked: false, ..State::default() };
        let mut desktop = Desktop::with_state(state, None, crate::net_task::NetTask::new());
        assert!(window_commands(&ctx, |ctx| desktop.update_hosting_window(ctx, false)).is_empty());
        assert!(!desktop.st.locked);
        assert!(window_commands(&ctx, |ctx| desktop.update_hosting_window(ctx, true)).is_empty());
        assert!(desktop.st.lock_by_remote && desktop.st.locked);
        window_commands(&ctx, |ctx| desktop.show_main_window(ctx, "隔离测试"));
        assert!(window_commands(&ctx, |ctx| desktop.update_hosting_window(ctx, true)).is_empty());
        window_commands(&ctx, |ctx| desktop.update_hosting_window(ctx, false));
        assert!(!desktop.st.locked && !desktop.st.lock_by_remote);
    }
}

#[cfg(test)]
mod responsive_shell_tests {
    use super::*;

    #[test]
    fn devices_and_account_settings_open_at_both_window_sizes() {
        for size in [vec2(1000.0, 660.0), vec2(520.0, 400.0)] {
            let ctx = egui::Context::default();
            fonts::install(&ctx);
            install_style(&ctx);
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut st = State::default();
            #[cfg(windows)]
            { st.account = views::account::AccountPanel::from_origin(String::new()); }
            let mut frame = |events| ctx.run(egui::RawInput {
                screen_rect: Some(screen), events, ..Default::default()
            }, |ctx| { let pal = st.pal(); main_shell(ctx, &mut st, &pal); });
            let locate = |out: &egui::FullOutput, label: &str| {
                out.shapes.iter().find_map(|item| match &item.shape {
                    egui::Shape::Text(t) if t.galley.job.text == label => {
                        let rect = item.shape.visual_bounding_rect();
                        (item.clip_rect.contains(rect.center()) && screen.contains_rect(rect)).then_some(rect.center())
                    }
                    _ => None,
                })
            };
            let find = |out: &egui::FullOutput, label: &str| {
                locate(out, label).unwrap_or_else(|| panic!("{label} missing at {size:?}"))
            };
            for (nav, section) in [("设备", "本机与局域网"), ("账号设备", "发送邮件验证码"), ("设置", "账号"), ("账号", "轻舟账号")] {
                let mut out = frame(vec![]);
                let pos = find(&out, nav);
                for pressed in [true, false] {
                    out = frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                        pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                    }]);
                }
                #[cfg(windows)]
                {
                    if nav == "账号设备" {
                        find(&out, "账号网关");
                    }
                    // On compact windows, the fixed-password card can push
                    // the settings account section below the scroll viewport.
                    for _ in 0..8 {
                        if locate(&out, section).is_some() {
                            break;
                        }
                        out = frame(vec![
                            egui::Event::PointerMoved(pos2(size.x / 2.0, size.y - 65.0)),
                            egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: vec2(0.0, -96.0),
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]);
                        for _ in 0..8 { out = frame(vec![]); }
                    }
                    find(&out, section);
                }
            }
        }
    }
}

fn titlebar(ui: &mut Ui, st: &mut State) -> bool {
    let pal = st.pal();
    let full_w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(full_w, TITLEBAR_H), Sense::click_and_drag());

    // 拖拽窗口
    if resp.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    // 双击最大化
    if resp.double_clicked() {
        let maxed = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
    }

    // 右侧按钮组：从右往左排
    let bw = 34.0;
    let gap = 2.0;
    let bh = 28.0;
    let by = rect.center().y - bh / 2.0;
    let mut right = rect.right() - 10.0;
    let maxed = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));

    let items: [(&str, Icon, &str); 3] = [
        ("close", Icon::Close, "关闭"),
        ("max", if maxed { Icon::Restore } else { Icon::Max }, "最大化"),
        ("min", Icon::Min, "最小化"),
    ];
    let mut hits = [false; 3];
    for (i, (id, icon, _tip)) in items.iter().enumerate() {
        let left = right - bw;
        hits[i] = win_btn(ui, &pal, left, by, bw, bh, id, *icon);
        right = left - gap;
    }
    right -= 8.0;

    // 主题切换：位置在最小化左边
    if win_btn(
        ui,
        &pal,
        right - bw,
        by,
        bw,
        bh,
        "theme",
        if st.theme.is_dark() { Icon::Sun } else { Icon::Moon },
    ) {
        st.theme = if st.theme.is_dark() { Theme::Light } else { Theme::Dark };
        st.theme_choice = if st.theme.is_dark() { 1 } else { 0 };
        st.toggles.follow_system = false;
        apply_system_theme(ui.ctx(), st.theme);
    }

    if hits[0] {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
    }
    if hits[1] {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
    }
    if hits[2] {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
    hits[0] || hits[2]
}

/// 标题栏上的一个方形按钮
fn win_btn(ui: &mut Ui, pal: &Palette, left: f32, top: f32, w: f32, h: f32, id: &str, icon: Icon) -> bool {
    let r = Rect::from_min_size(pos2(left, top), vec2(w, h));
    let resp = ui.interact(r, ui.id().with(("win", id)), Sense::click());
    let p = ui.painter();
    let is_close = id == "close";
    if resp.hovered() {
        p.rect_filled(r, CornerRadius::same(6), if is_close { pal.danger } else { pal.bg_hover });
    }
    let col = if resp.hovered() && is_close { Color32::WHITE } else { pal.text_secondary };
    draw_icon(p, Rect::from_center_size(r.center(), Vec2::splat(15.0)), icon, col, 1.5);
    resp.clicked()
}

/// 告诉系统当前是深色还是浅色，标题栏和窗口边框才会跟着变
fn apply_system_theme(ctx: &egui::Context, t: Theme) {
    let mut v = if t.is_dark() {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let p = t.palette();
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.extreme_bg_color = p.bg_subtle;
    v.faint_bg_color = p.bg_subtle;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    // Keep stock egui fields and buttons consistent with custom controls.
    for (visual, fill, border) in [
        (&mut v.widgets.inactive, p.card, p.border_strong),
        (&mut v.widgets.hovered, p.bg_hover, p.brand),
        (&mut v.widgets.active, p.brand_subtle, p.brand),
        (&mut v.widgets.open, p.bg_active, p.brand),
    ] {
        visual.corner_radius = CornerRadius::same(crate::theme::CONTROL_RADIUS);
        visual.bg_fill = fill;
        visual.weak_bg_fill = fill;
        visual.bg_stroke = Stroke::new(crate::theme::OUTLINE_WIDTH, border);
        visual.fg_stroke.color = p.text;
        visual.expansion = 0.0;
    }
    v.widgets.noninteractive.corner_radius = CornerRadius::same(crate::theme::CONTROL_RADIUS);
    v.selection.bg_fill = p.brand_subtle;
    v.selection.stroke.color = p.brand_text;
    v.override_text_color = Some(p.text);
    ctx.set_visuals(v);

    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if t.is_dark() {
        egui::SystemTheme::Dark
    } else {
        egui::SystemTheme::Light
    }));
}

/// 给其它模块用的主题设置入口
pub fn apply_theme_pub(ctx: &egui::Context, t: Theme) {
    apply_system_theme(ctx, t);
}

fn install_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = vec2(0.0, 8.0);
    style.spacing.button_padding = vec2(10.0, 6.0);
    style.spacing.window_margin = Margin::same(0);
    style.animation_time = 0.14;
    ctx.set_style(style);
}

/* ==========================================================================
   外壳：侧栏
   ========================================================================== */

fn sidebar(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    ui.add_space(TITLEBAR_H);

    // 品牌区
    brand(ui, &pal, st);

    // 主区导航
    let main_items = [(View::Home, Icon::Home), (View::Devices, Icon::Devices), (View::Recent, Icon::Clock)];
    for (v, icon) in main_items {
        let count = match v {
            View::Recent => Some(st.recent.len()),
            _ => None,
        };
        nav_item(ui, &pal, st, icon, v.label(), count, st.view == v, v);
    }

    // 底部贴底：先算好底部高度，把剩余空间吃掉
    // 3 个导航项 + 分隔线 + 状态卡，每项之间还有 item_spacing(8)
    let foot_h = 3.0 * (NAV_H + 8.0) + 1.0 + 8.0 + 34.0 + 6.0;
    let remain = ui.available_height() - foot_h;
    if remain > 0.0 {
        ui.add_space(remain);
    }

    // 分隔线
    let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .hline(sep.x_range(), sep.center().y, Stroke::new(1.0, pal.border));
    ui.add_space(6.0);

    // 低频入口
    for (v, icon) in [
        (View::Transfer, Icon::Transfer),
        (View::Usage, Icon::Usage),
        (View::Settings, Icon::Gear),
    ] {
        nav_item(ui, &pal, st, icon, v.label(), None, st.view == v, v);
    }

    status_card(ui, &pal, st);
}

const NAV_H: f32 = 30.0;

fn brand(ui: &mut Ui, pal: &Palette, st: &State) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
    let p = ui.painter();

    // logo：船体 + 波纹，和 brand.css 同一组路径（用简化线条近似）
    let logo = Rect::from_min_size(pos2(rect.left() + 14.0, rect.center().y - 12.0), Vec2::splat(24.0));
    draw_logo(p, logo, pal.brand, 1.9);

    text(
        p,
        pos2(logo.right() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        "轻舟",
        theme::FONT_TITLE - 5.5,
        pal.text,
    );
    // "远程"用品牌色：先量出"轻舟"宽度
    let w = p
        .layout_no_wrap(
            "轻舟".to_owned(),
            egui::FontId::new(theme::FONT_TITLE - 5.5, egui::FontFamily::Name(theme::CJK.into())),
            pal.text,
        )
        .size()
        .x;
    text(
        p,
        pos2(logo.right() + 8.0 + w + 1.0, rect.center().y),
        Align2::LEFT_CENTER,
        "远程",
        theme::FONT_TITLE - 5.5,
        pal.brand,
    );

    // 版本号靠右
    text(p, pos2(rect.right() - 14.0, rect.center().y), Align2::RIGHT_CENTER, env!("CARGO_PKG_VERSION"), theme::FONT_TINY, pal.text_tertiary);

    let _ = st;
}

/// 品牌标识：一条船体弧 + 一道波纹
fn draw_logo(p: &egui::Painter, rect: Rect, color: Color32, w: f32) {
    let s = rect.width() / 24.0;
    let o = rect.min.to_vec2();
    let pt = |x: f32, y: f32| pos2(o.x + x * s, o.y + y * s);
    let st = Stroke::new(w, color);

    // 船体：上沿（甲板）与下沿（船底）
    let deck = [
        pt(19.2, 9.2),
        pt(15.0, 10.2),
        pt(10.5, 10.9),
        pt(6.4, 11.2),
    ];
    let bottom = [
        pt(6.4, 11.2),
        pt(7.2, 13.4),
        pt(10.2, 14.6),
        pt(13.8, 14.6),
        pt(16.8, 14.6),
        pt(19.4, 12.4),
        pt(19.2, 9.2),
    ];
    for w2 in deck.windows(2) {
        p.line_segment([w2[0], w2[1]], st);
    }
    for w2 in bottom.windows(2) {
        p.line_segment([w2[0], w2[1]], st);
    }

    // 波纹
    let wave = [
        pt(4.8, 19.6),
        pt(7.4, 18.6),
        pt(9.2, 18.4),
        pt(12.0, 19.6),
        pt(14.8, 20.4),
        pt(16.8, 19.6),
        pt(18.6, 18.8),
    ];
    for w2 in wave.windows(2) {
        p.line_segment([w2[0], w2[1]], st);
    }
}

fn nav_item(
    ui: &mut Ui,
    pal: &Palette,
    st: &mut State,
    icon: Icon,
    label: &str,
    count: Option<usize>,
    active: bool,
    target: View,
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), NAV_H), Sense::click());
    let p = ui.painter();
    let inner = rect.shrink2(vec2(10.0, 0.0));

    if active {
        p.rect_filled(inner, CornerRadius::same(7), pal.bg_active);
    } else if resp.hovered() {
        p.rect_filled(inner, CornerRadius::same(7), pal.bg_hover);
    }

    let icon_col = if active { pal.brand } else { pal.text_secondary };
    let icon_rect = Rect::from_min_size(pos2(inner.left() + 9.0, inner.center().y - 8.0), Vec2::splat(16.0));
    draw_icon(p, icon_rect, icon, icon_col, 1.5);

    let label_col = if active { pal.text } else { pal.text_secondary };
    text(
        p,
        pos2(icon_rect.right() + 9.0, inner.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::FONT_BODY,
        label_col,
    );

    if let Some(n) = count {
        if n > 0 {
            text(
                p,
                pos2(inner.right() - 9.0, inner.center().y),
                Align2::RIGHT_CENTER,
                n.to_string(),
                theme::FONT_SMALL,
                pal.text_tertiary,
            );
        }
    }

    if resp.clicked() {
        st.view = target;
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

fn status_card(ui: &mut Ui, pal: &Palette, st: &mut State) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let p = ui.painter();
    let inner = rect.shrink2(vec2(10.0, 0.0));
    p.rect_filled(inner, CornerRadius::same(7), pal.bg_subtle);

    let checking = st.status.checking_until.is_some();
    let (col, label) = if checking {
        (pal.warning, "检测中…".to_string())
    } else if st.status.online {
        (pal.success, format!("已连接 · {}ms", st.status.rtt))
    } else {
        (pal.danger, "未连接服务器".to_string())
    };

    widgets::dot(p, pos2(inner.left() + 10.0, inner.center().y), col, Some(
        Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 40),
    ));

    text(
        p,
        pos2(inner.left() + 22.0, inner.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::FONT_SMALL,
        pal.text_secondary,
    );

    // 刷新按钮
    let btn = Rect::from_min_size(pos2(inner.right() - 28.0, inner.center().y - 11.0), Vec2::splat(22.0));
    let resp = ui.interact(btn, ui.id().with("status-refresh"), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(btn, CornerRadius::same(5), pal.bg_hover);
    }
    draw_icon(
        ui.painter(),
        Rect::from_center_size(btn.center(), Vec2::splat(13.0)),
        Icon::Refresh,
        pal.text_tertiary,
        1.4,
    );
    if resp.clicked() {
        st.reconnect_now = true;
    }
}

/* ==========================================================================
   内容区
   ========================================================================== */

fn content(ui: &mut Ui, st: &mut State) {
    let full = ui.available_rect_before_wrap();
    let margin = if full.width() < 600.0 { 12.0 } else { 28.0 };
    let w = (full.width() - margin * 2.0).clamp(1.0, theme::CONTENT_MAX_W);
    let x = full.left() + (full.width() - w) / 2.0;

    ui.add_space(24.0);

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(pos2(x, ui.cursor().min.y), vec2(w, full.height())))
            .layout(Layout::top_down(Align::LEFT)),
    );

    match st.view {
        View::Home => views::home::show(&mut child, st),
        View::Recent => views::recent::show(&mut child, st),
        View::Devices => views::devices::show(&mut child, st),
        View::Transfer => views::transfer::show(&mut child, st),
        View::Usage => views::usage::show(&mut child, st),
        View::Settings => views::settings::show(&mut child, st),
    }

    let used = child.min_rect().height();
    ui.add_space(used + 40.0);
}

/* ==========================================================================
   Toast
   ========================================================================== */

fn draw_toast(ctx: &egui::Context, st: &State) {
    let Some((msg, at)) = &st.toast else { return };
    let t = at.elapsed().as_secs_f32();
    if t > 3.0 {
        return;
    }
    let alpha = if t < 0.2 { t / 0.2 } else if t > 2.6 { (3.0 - t) / 0.4 } else { 1.0 };
    let pal = st.pal();

    let screen = ctx.screen_rect();
    let galley = ctx.fonts(|f| {
        f.layout_no_wrap(
            msg.clone(),
            egui::FontId::new(theme::FONT_BODY, egui::FontFamily::Name(theme::CJK.into())),
            Color32::WHITE,
        )
    });
    let pad = vec2(16.0, 10.0);
    let size = galley.size() + pad * 2.0;
    // 会话全屏时底部有状态条，toast 往上让开
    let offset = if st.session.is_some() { 96.0 } else { 64.0 };
    let rect = Rect::from_center_size(
        pos2(screen.center().x, screen.bottom() - offset),
        size,
    );

    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("toast"));
    let p = ctx.layer_painter(layer);
    let bg = Color32::from_rgba_unmultiplied(24, 26, 32, (232.0 * alpha) as u8);
    p.rect_filled(rect, CornerRadius::same(8), bg);
    p.galley(rect.min + pad, galley, Color32::from_white_alpha((255.0 * alpha) as u8));
    let _ = pal;

    // 只有真的在显示 toast 时才需要高频重绘。
    // 之前无条件 60ms 一帧，等于空闲也在空转，CPU 白耗，笔记本上还费电。
    if st.toast.is_some() {
        ctx.request_repaint_after(Duration::from_millis(60));
    }
}

/* ==========================================================================
   小工具
   ========================================================================== */

/// 请求进入安全锁定。
///
/// 三条规则，和主流远控（UU 远程 / ToDesk）一致：
/// * 总开关关着 → 不锁，提示一句就好（否则用户自己都解不开）；
/// * 设过密码 → 直接锁，显示"客户端已锁定 + 输入框 + 立即解锁"；
/// * 没设过密码 → **不能锁**（锁了就永远进不来），改成弹「设置密码 + 确认密码」引导，
///   设好密码之后本来就在锁定态，直接接着往下走。
pub fn request_lock(st: &mut State, from: &str) {
    if !st.lock_on {
        st.toast("客户端锁定未开启，可在「设置 → 安全」中打开");
        return;
    }
    st.lock_pwd.clear();
    st.lock_confirm.clear();
    st.lock_err.clear();
    if st.fixed_pwd_set {
        st.locked = true;
        st.lock_guide = false;
        crate::store::audit("安全锁定", from);
        log_line(&format!("安全锁定：来源 {from}"));
    } else {
        st.lock_guide = true;
        st.locked = false;
        log_line(&format!("安全锁定：未设密码，改为引导设置密码（来源 {from}）"));
    }
}

/// 是否已经有人在发起退出。看门线程（main.rs）靠它做硬兜底。
static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 退出闸门：同一个退出请求只执行一次。
///
/// 之前踩过的坑：托盘点「退出」后进程还在，用户再点一次就被
/// **单实例锁**挡在门外——因为旧进程没死透，新进程拿不到锁，
/// 弹个「已经在运行」就退了。用户的体感就是「退出没用、再开也开不了」。
/// 现在把「正在退出」做成显式状态，UI 上直接显示「正在退出…」并禁止再次操作，
/// 同时看门线程保证 1 秒内进程一定消失。
pub fn quit_requested() -> bool {
    QUIT.load(std::sync::atomic::Ordering::Relaxed)
}

/// 请求退出：置标志 → 落审计 → 立刻结束进程。
/// 不依赖任何窗口状态（隐藏到托盘、最小化、锁屏都能退）。
/// `--tray` 启动标志。main 里解析参数后置位，App::new 读取。
pub static START_HIDDEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn quit_now() -> ! {
    if !QUIT.swap(true, std::sync::atomic::Ordering::Relaxed) {
        log_line_raw("=== 进程退出 ===");
        // 1) 先把托盘图标摘掉。
        //    tray-icon 的清理写在 Drop 里，进程被 exit 杀掉时不会跑 Drop，
        //    图标就留在系统托盘变成「幽灵」——这正是用户说的
        //    「退出了但右下角还挂着一个」。
        crate::tray::shutdown();
        // 2) 审计放到后台写，不阻塞退出（写盘可能被杀软拖慢）
        std::thread::spawn(|| {
            crate::store::audit("退出程序", "quit_now");
        });
        // 3) 给托盘清理和审计一点点时间，但绝不久等：200ms 到点就走
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    std::process::exit(0);
}

/// 只写日志、不加任何全局锁、不分配目录缓存的版本。
/// 用于退出路径和 panic hook —— 这两处最怕「日志锁已经被占着」。
pub fn log_line_raw(msg: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "[轻舟] {msg}");
    #[cfg(windows)]
    let dir = std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("轻舟远程");
    #[cfg(not(windows))]
    let dir = std::env::var("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join(".local/share"))
        .join("qingzhou-remote");
    if std::fs::create_dir_all(&dir).is_ok() {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("启动日志.txt"))
        {
            let _ = writeln!(f, "[{:?}] {}", std::time::SystemTime::now(), msg);
        }
    }
}

pub fn log_line(msg: &str) {
    eprintln!("[轻舟] {msg}");
    // 同时写文件：Windows GUI 子程序的 eprintln 会被系统吞掉，
    // 出问题时用户看不到任何报错。写文件才能诊断「双击没反应」。
    use std::io::Write;
    #[cfg(windows)]
    let dir = std::env::var("LOCALAPPDATA")
        .map(|p| std::path::PathBuf::from(p).join("轻舟远程"))
        .unwrap_or_else(|_| std::env::temp_dir().join("轻舟远程"));
    #[cfg(not(windows))]
    let dir = std::env::var("XDG_DATA_HOME")
        .map(|p| std::path::PathBuf::from(p).join("qingzhou-remote"))
        .unwrap_or_else(|_| std::env::temp_dir().join("qingzhou-remote"));
    if std::fs::create_dir_all(&dir).is_ok() {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true).append(true).open(dir.join("启动日志.txt"))
        {
            let _ = writeln!(f, "{}", msg);
        }
    }
}

/// 一行「标签 + 右侧控件」的设置项
#[allow(dead_code)]
pub fn setting_row(
    ui: &mut Ui,
    pal: &Palette,
    title: &str,
    desc: &str,
    right: impl FnOnce(&mut Ui),
) {
    let full_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(full_w, 0.0), Sense::hover());
    let _ = rect;

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.add_space(9.0);
            ui.label(
                egui::RichText::new(title)
                    .size(theme::FONT_CARD_TITLE)
                    .color(pal.text),
            );
            if !desc.is_empty() {
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(desc)
                        .size(theme::FONT_SMALL)
                        .color(pal.text_tertiary),
                );
            }
            ui.add_space(9.0);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            right(ui);
        });
    });
}
