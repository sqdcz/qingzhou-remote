//! 网络任务：把信令、会话、UI 状态缝在一起。
//!
//! 窗口与后台线程串行推进同一个状态机，只有渲染帧更新纹理：
//!
//! 1. 从信令队列取事件，改 `State`
//! 2. 检查有没有"该连了""该断了"的动作
//! 3. 把会话画面更新成 UI 纹理
//!
//! 真正的网络 IO 全在 `net::*` 的后台线程里，这里只碰 channel，
//! 所以无论网络多慢，界面都不会卡。

use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use qzoj_proto::*;
#[path = "net/route_diagnostics.rs"]
mod route_diagnostics;

use crate::app::{ConnectPhase, Session, State};
use crate::net::session::{Host, Viewer};
use crate::net::signal::SignalEvent;
use crate::net::signal_pool::SignalClient;
use crate::net::transport::{self, Conn};
use crate::store::FixedPassword;

pub const CONSENT_TIMEOUT: Duration = Duration::from_secs(180);
// Leave time for the Answer before the signal service expires the route at 120s.
const SIGNAL_CONSENT_TIMEOUT: Duration = Duration::from_secs(110);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
const AUTH_WINDOW: Duration = Duration::from_secs(30);
const AUTH_PER_SOURCE: usize = 5;
const AUTH_TOTAL: usize = 24;
use qzoj_proto::lan_auth::LAN_TEMPORARY_DISABLED;
const PASSWORD_MODE_CHANGED: &str = "对方的连接密码设置已更改，请重新请求连接";

struct AuthAttempts<K>(VecDeque<(Instant, K)>);

impl<K: Eq> AuthAttempts<K> {
    fn allow(&mut self, source: K, now: Instant) -> bool {
        while self.0.front().is_some_and(|(at, _)| now.duration_since(*at) >= AUTH_WINDOW) {
            self.0.pop_front();
        }
        if self.0.len() >= AUTH_TOTAL || self.0.iter().filter(|(_, key)| *key == source).count() >= AUTH_PER_SOURCE {
            return false;
        }
        self.0.push_back((now, source));
        true
    }
}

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
pub struct HostGrant {
    session: SessionId,
    device: String,
    permissions: qzoj_proto::permissions::HostPermissions,
    stop: Arc<AtomicBool>,
    issued: Instant,
    revoked: AtomicBool,
}

impl HostGrant {
    pub(crate) fn new(session: SessionId, device: String, permissions: qzoj_proto::permissions::HostPermissions) -> Self {
        Self { session, device, permissions, stop: Arc::new(AtomicBool::new(false)),
            issued: Instant::now(), revoked: AtomicBool::new(false) }
    }

    pub(crate) fn stop_flag(&self) -> Arc<AtomicBool> { self.stop.clone() }

    pub fn revoke_device(&self, device: &str) {
        if self.device == device { self.revoked.store(true, Ordering::Release); self.stop.store(true, Ordering::Release); }
    }
}

struct PendingSignalAuth {
    session: SessionId,
    result: std::sync::mpsc::Receiver<(Incoming, Option<FixedPassword>)>,
}

enum HandshakeOrigin {
    Signal(SessionId),
    Temporary,
}

enum OfferCredential {
    Temporary,
    LanPassword(crate::store::PasswordMode),
    Fixed(FixedPassword),
}

impl OfferCredential {
    fn enabled(&self, st: &State) -> bool {
        match self {
            Self::Temporary => st.allows_temporary_password(),
            Self::LanPassword(mode) => st.allows_lan_password() && st.password_mode() == Some(*mode),
            Self::Fixed(record) => st.allows_fixed_password()
                && FixedPassword::load().ok().flatten().as_ref() == Some(record),
        }
    }
}

struct AccountCheck {
    offer: Incoming,
    credential: OfferCredential,
    started: Instant,
    scope: String,
    result: std::sync::mpsc::Receiver<Option<[u8; 32]>>,
}

fn account_scope(st: &State) -> Option<String> {
    #[cfg(windows)]
    {
        use sha2::{Digest, Sha256};
        let (origin, owner) = st.account.signed_identity()?;
        Some(hex::encode(Sha256::digest(format!("{origin}\0{owner}"))))
    }
    #[cfg(not(windows))]
    { let _ = st; None }
}

pub struct NetTask {
    account_check: Option<AccountCheck>,
    account_match: Option<(String, [u8; 32])>,
    offer_credential: Option<OfferCredential>,
    lan_consent: Option<(Conn, u8)>,
    lan_verified_key: Option<[u8; 32]>,
    lan_attempts: AuthAttempts<IpAddr>,
    signal_auth_attempts: AuthAttempts<String>,
    pending_signal_auth: Option<PendingSignalAuth>,
    lan_auth_started: Option<Arc<AtomicBool>>,
    lan_approved_at: Option<Instant>,
    paired_key: Option<[u8; 32]>,
    automatic_approval: bool,
    device_proof: Option<std::sync::mpsc::Receiver<(Conn, u8, Option<[u8; 32]>)>>,
    pub signal: Option<SignalClient>,
    pub signal_addr: String,
    signal_attempt: Option<SignalAttempt>,
    registered_profile: Option<profile::NodeProfile>,
    /// 连续连接失败次数，用于重连退避
    pub fail_count: u32,
    diagnostics: route_diagnostics::RouteDiagnostics,
    forced_relay: Option<String>,
    trying_preferred_relay: bool,
    resume_until: Option<Instant>,
    resume_used: bool,
    deferred_resume: Option<(Instant, RelayGrant)>,
    /// 被控端监听，收到直连就建 Host。即使信令服务器不可用也必须保持监听。
    pub listener: Option<transport::Listener>,
    /// 局域网发现服务（UDP 21119）
    pub lan: Option<qzoj_proto::lan::Discovery>,
    /// 已发现的局域网设备，按 ID 去重
    pub lan_devices: Vec<qzoj_proto::lan::Device>,
    lan_started: bool,
    /// 当前会话（主控或被控，二选一）
    pub active: Option<Active>,
    /// 最近一次错误，界面读走后清空
    pub last_error: Option<String>,
    /// 服务器看到的本机公网地址
    pub public_ip: Option<String>,
    expected_reply: Option<(SessionId, Kind)>,
    candidate_wait: Option<(SessionId, qzoj_proto::endpoint::DirectPlan)>,
    /// 上一帧 UI 的时间，卡顿看门狗用
    pub last_tick: Option<std::time::Instant>,
    pub frames: u64,
    /// 已核对的被控端密码，仅在对应接入会话内有效。
    pub offer_pwd: String,
    /// 本机作为被控端时，弹出确认框之前就先把密码核对好
    pub pwd_ok: bool,
    /// 被控方：收到的 Incoming 里带着发起方的原始会话号，应答时要回传会话号 + 密码比对结果
    pub host_session: Option<SessionId>,
    /// 被控方：发起方的身份（ID + 名字）。incoming 被 take 后，建 Host 时还要用。
    pub host_peer: Option<(String, String)>,

    /// 被控端走中继时，后台线程把配对好的 Conn 回传到这里
    pub relay_host_rx: Option<std::sync::mpsc::Receiver<Result<(Conn, u8), String>>>,
    /// 被控端：直连接入后在后台做握手，结果回这里。
    /// 握手要等对方发 Auth，绝不能放在 UI 帧里阻塞。
    host_hs_rx: Option<std::sync::mpsc::Receiver<Result<(Conn, u8, Auth, HandshakeOrigin, Option<[u8; 32]>), String>>>,
    /// 上面那个握手结果里的编码（None 表示还没握手完）
    /// 主控端：后台线程做「拨号 + 握手」，结果回这里。
    /// 拨号 1.2 秒 + 握手 1.5 秒，几个候选叠起来能到好几秒，
    /// 放 UI 帧里就是界面整个冻住——这正是老版本"点连接就卡死"的观感来源。
    pub connect_rx: Option<std::sync::mpsc::Receiver<Result<(Conn, (u32, u32), u8), String>>>,
    /// 上面那次尝试是不是直连（失败后要决定切中继还是直接报错）
    pub connect_was_direct: bool,
    /// 本次连接是局域网手动/发现直连，失败时不能再去信令申请中继。
    pub connect_lan: bool,
    /// UPnP 端口映射拿到的公网地址（形如 1.2.3.4:21118）。这个地址是真的能连的，
    /// 和"服务端看到的公网 IP + 内网端口"完全不同
    pub nat_mapped: Option<String>,
    /// 本机全局 IPv6 数据地址（形如 [2408:...]:21118）
    pub nat_v6: Option<String>,
    /// NAT 探测线程的结果：(IPv6 地址, UPnP 映射地址, STUN 观察地址)
    nat_rx: Option<std::sync::mpsc::Receiver<NatObservation>>,
    /// 探测只跑一次
    nat_started: bool,

    /* ---------------- 主控端：终端与端口转发 ---------------- */
    /// 远程终端（本机为主控时才有）
    pub term: Option<crate::net::remote_tools::TermClient>,
    /// 终端事件：UI 每帧取一次
    pub term_rx: Option<std::sync::mpsc::Receiver<crate::net::remote_tools::TermEvent>>,
    /// 已建立的端口转发
    pub forwards: Vec<crate::net::remote_tools::Forward>,
}

enum NatObservation {
    Ipv6(String),
    Mapped(String),
    Stun(Option<String>),
}

struct SignalAttempt {
    route: Option<SessionId>,
    cancelled: Arc<AtomicBool>,
    result: std::sync::mpsc::Receiver<Result<SignalClient, String>>,
}

impl SignalAttempt {
    fn start(config: nodes::NodeConfig, allow_directory: bool, probe_relays: bool, hello: Hello, ctx: egui::Context, target: Option<(SessionId, String)>) -> Result<Self, String> {
        let (tx, result) = std::sync::mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let route = target.as_ref().map(|(sid, _)| *sid);
        let attempt = Self { route, cancelled: cancelled.clone(), result };
        std::thread::Builder::new()
            .name("qz-signal-register".into())
            .spawn(move || {
                let result = SignalClient::connect(&config, hello, ctx.clone(), &cancelled, allow_directory, probe_relays);
                let _ = tx.send(result);
                ctx.request_repaint();
            })
            .map_err(|err| format!("信令线程启动失败：{err}"))?;
        Ok(attempt)
    }
}

impl Drop for SignalAttempt {
    fn drop(&mut self) {
        self.cancelled.store(true, std::sync::atomic::Ordering::Release);
    }
}

pub enum Active {
    /// 我在看别人
    Viewing {
        viewer: Viewer,
        stop: Arc<AtomicBool>,
        texture: Option<egui::TextureHandle>,
        /// 上次贴图的画面版本，没变就不重复上传
        uploaded: u64,
        /// 当前显示纹理对应的远端像素尺寸，独立于本机显卡的纹理上限。
        source_size: (u32, u32),
        /// 会话建立时刻。首帧超时判定要用：连上了却一直没画面＝假连接。
        opened_at: Instant,
        /// 这条链路是不是直连。直连没画面要自动切中继，中继没画面只能报错。
        via_direct: bool,
        sent_video_limits: Option<(u16, u32, u8, u8, u8)>,
    },
    /// 别人在看我
    Hosting {
        host: Host,
        stop: Arc<AtomicBool>,
    },
}

impl NetTask {
    pub fn new() -> Self {
        let mut diagnostics = route_diagnostics::RouteDiagnostics::default();
        diagnostics.load(crate::store::data_dir().join("route-history.json"));
        Self {
            account_check: None,
            account_match: None,
            offer_credential: None,
            signal: None,
            signal_attempt: None,
            registered_profile: None,
            // 用户配过就用他配的，没配过才用默认本机地址
            signal_addr: String::new(),
            fail_count: 0,
            diagnostics,
            forced_relay: None,
            trying_preferred_relay: false,
            resume_until: None,
            resume_used: false,
            deferred_resume: None,
            listener: None,
            lan: None,
            lan_devices: Vec::new(),
            lan_started: false,
            active: None,
            last_error: None,
            public_ip: None,
            expected_reply: None,
            candidate_wait: None,
            last_tick: None,
            frames: 0,
            offer_pwd: String::new(),
            lan_consent: None,
            lan_verified_key: None,
            lan_attempts: AuthAttempts(VecDeque::new()),
            signal_auth_attempts: AuthAttempts(VecDeque::new()),
            pending_signal_auth: None,
            lan_auth_started: None,
            lan_approved_at: None,
            paired_key: None,
            automatic_approval: false,
            device_proof: None,
            pwd_ok: false,
            host_session: None,
            host_peer: None,
            relay_host_rx: None,
            host_hs_rx: None,
            connect_rx: None,
            connect_was_direct: false,
            connect_lan: false,
            nat_mapped: None,
            nat_v6: None,
            nat_rx: None,
            nat_started: false,
            term: None,
            term_rx: None,
            forwards: Vec::new(),
        }
    }

    /// 数据监听独立于信令：无服务器时也要接受局域网密码认证直连。
    fn ensure_listener(&mut self) {
        if self.listener.is_some() {
            return;
        }
        let l = transport::Listener::bind(crate::net::DATA_PORT).or_else(|e| {
            crate::app::log_line(&format!("{e}，改用随机端口"));
            transport::Listener::bind(0)
        });
        match l {
            Ok(l) => {
                crate::app::log_line(&format!("数据端口 {} 已就绪", l.port));
                let port = l.port;
                self.listener = Some(l);
                self.start_nat(port);
            }
            Err(e) => crate::app::log_line(&format!("{e}（局域网直连不可用）")),
        }
    }

    /// 启动局域网发现。发现服务只启动一次；数据端口就绪后才广播。
    fn ensure_lan(&mut self, st: &State) {
        self.ensure_listener();
        if self.lan_started {
            return;
        }
        let Some(listener) = self.listener.as_ref() else { return };
        let advert = qzoj_proto::lan::Advert {
            id: st.id.clone(),
            name: st.device_name.clone(),
            platform: Platform::current(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            data_port: listener.port,
        };
        match qzoj_proto::lan::Discovery::start(advert) {
            Ok(d) => {
                self.lan = Some(d);
                self.lan_started = true;
                crate::app::log_line("局域网自动发现已启动（UDP 21119）");
            }
            Err(e) => crate::app::log_line(&format!("局域网发现启动失败：{e}")),
        }
    }

    /// 收集发现结果，并把过期设备从界面列表里摘掉。
    fn pump_lan(&mut self, st: &mut State) {
        let mut changed = false;
        if let Some(d) = self.lan.as_ref() {
            while let Some(dev) = d.poll() {
                if dev.advert.data_port == 0 {
                    continue;
                }
                if let Some(old) = self.lan_devices.iter_mut().find(|x| x.advert.id == dev.advert.id) {
                    *old = dev;
                } else {
                    self.lan_devices.push(dev);
                }
                changed = true;
            }
        }
        let before = self.lan_devices.len();
        self.lan_devices.retain(|d| d.last_seen.elapsed() < qzoj_proto::lan::DEVICE_TTL);
        if self.lan_devices.len() != before {
            changed = true;
        }
        if changed {
            self.sync_lan_group(st);
        }
    }

    fn sync_lan_group(&mut self, st: &mut State) {
        let items: Vec<crate::app::Device> = self.lan_devices.iter().map(|d| crate::app::Device {
            id: d.addr(),
            name: d.advert.name.clone(),
            platform: d.advert.platform.label().to_string(),
            online: true,
            rt: None,
            tag: Some("局域网"),
            is_self: false,
        }).collect();
        if let Some(g) = st.groups.iter_mut().find(|g| g.key == "lan") {
            g.items = items;
        } else {
            st.groups.push(crate::app::DeviceGroup {
                key: "lan",
                name: "局域网设备",
                icon: crate::widgets::Icon::Devices,
                collapsed: false,
                items,
            });
        }
    }

    /// 无信令直连：用户输入主机名或 IP 以及端口，密码仍走数据通道握手校验。
    fn begin_lan_connect(&mut self, st: &mut State, addr: &str, name: &str, pwd: String) {
        let addr = addr.trim().to_string();
        if qzoj_proto::endpoint::parse(&addr, None).is_none() {
            self.connection_failed(st, "直连地址须填写主机名或 IP 及端口，例如 desktop:21118".into());
            return;
        }
        let Some(pwd) = lan_code(&pwd) else {
            self.connection_failed(st, "局域网直连需要对方当前的一次性密码或协助短码".into());
            return;
        };
        let session_id = new_session_id();
        st.phase = Some(ConnectPhase::Connecting {
            peer: name.to_string(),
            stage: "正在连接局域网地址".into(),
            started: Instant::now(),
        });
        st.pending_pwd = pwd.clone();
        st.pending_peer = (addr.clone(), name.to_string());
        st.pending_session = session_id;
        self.connect_lan = true;
        self.connect_was_direct = true;

        let (tx, rx) = std::sync::mpsc::channel();
        self.connect_rx = Some(rx);
        let my_name = st.device_name.clone();
        let auth_started = Arc::new(AtomicBool::new(false));
        self.lan_auth_started = Some(auth_started.clone());
        std::thread::Builder::new()
            .name("qz-lan-connect".into())
            .spawn(move || {
                use crate::net::session::{try_direct_with_progress, DirectFailure};
                let r = try_direct_with_progress(&qzoj_proto::endpoint::resolve_direct(&addr), session_id, &pwd, &my_name, || {
                    auth_started.store(true, Ordering::Release);
                })
                .map(|(conn, screen, codec, _)| (conn, screen, codec))
                .map_err(|error| match error {
                    DirectFailure::Unreachable => "无法连接地址，请确认对方已打开轻舟且地址、端口可达".into(),
                    DirectFailure::Authentication(reason) if reason == LAN_TEMPORARY_DISABLED => format!("{reason}。{}", qzoj_proto::lan_auth::ENABLE_HINT),
                    DirectFailure::Authentication(reason) if reason == "密码不正确" => "一次性密码或协助短码无效，请向对方确认当前有效码".into(),
                    DirectFailure::Authentication(reason) if reason.contains("Sunshine") => reason,
                    DirectFailure::Authentication(_) => "地址可达，但对方未完成认证，请确认是否为轻舟并稍后重试".into(),
                });
                let _ = tx.send(r);
            })
            .ok();
    }

    /// 后台探测"我在公网上怎么被看到"，并争取一条真能连进来的直连地址。
    ///
    /// 数据面是 TCP，UDP 打洞打通的端口对 TCP 没用，所以这里只做两件对 TCP 有效的事：
    /// UPnP 让路由器把端口映射出去，以及拿到本机的公网 IPv6 地址。
    /// STUN 仅用于诊断：知道自己在 NAT 后面长什么样，失败时日志里能说清原因。
    fn start_nat(&mut self, port: u16) {
        if self.nat_started {
            return;
        }
        self.nat_started = true;
        let (tx, rx) = std::sync::mpsc::channel();
        self.nat_rx = Some(rx);
        std::thread::Builder::new()
            .name("qz-nat".into())
            .spawn(move || {
                if let Some(ip) = crate::net::nat::local_ipv6() {
                    let _ = tx.send(NatObservation::Ipv6(format!("[{ip}]:{port}")));
                }
                if let Some(mapping) = crate::net::nat::upnp_map(port) {
                    let _ = tx.send(NatObservation::Mapped(mapping.addr));
                }
                let _ = tx.send(NatObservation::Stun(crate::net::nat::stun_probe().map(|a| a.to_string())));
            })
            .ok();
    }

    /// 每帧取一次 NAT 探测结果
    fn pump_nat(&mut self) {
        let Some(rx) = self.nat_rx.as_ref() else { return };
        loop {
            match rx.try_recv() {
                Ok(NatObservation::Ipv6(addr)) => {
                    crate::app::log_line(&format!("IPv6 直连候选 {addr}"));
                    self.nat_v6 = Some(addr);
                }
                Ok(NatObservation::Mapped(addr)) => {
                    crate::app::log_line(&format!("UPnP 映射候选 {addr}"));
                    self.nat_mapped = Some(addr);
                }
                Ok(NatObservation::Stun(Some(addr))) => crate::app::log_line(&format!("STUN 观察地址 {addr}（UDP）")),
                Ok(NatObservation::Stun(None)) => {},
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => { self.nat_rx = None; break; }
            }
        }
    }

    /// 连服务器。失败不 panic，把原因写进 `State.status`。
    pub fn connect_signal(&mut self, st: &mut State, ctx: &egui::Context) {
        if self.signal.is_some() || self.signal_attempt.is_some() {
            return;
        }
        st.status.auto_retry_at = None;
        st.status.online = false;
        st.status.checking_until = Some(Instant::now());
        // 一开始就把"我在连哪儿"写出来：连接失败时用户也能看到目标地址，
        // 而不是停在上一次成功的旧地址上（会让人以为改地址没生效）。
        st.status.addr = self.signal_addr.clone();
        // 数据监听与信令无关：服务器挂了，同网段设备仍应能发现并直连本机。
        self.ensure_listener();

        self.start_registration(st, ctx, None);
    }

    fn start_registration(&mut self, st: &mut State, ctx: &egui::Context, target: Option<(SessionId, String)>) {
        let hello = Hello {
            id: st.id.clone(),
            name: st.device_name.clone(),
            platform: Platform::current(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        };
        st.status.online = false;
        st.status.auto_retry_at = None;
        self.diagnostics.stage = "信令注册";
        let profile = match crate::store::load_active_profile() {
            Ok(profile) => profile,
            Err(reason) => { self.registered_profile = None; self.finish_signal(st, Err(reason)); st.status.auto_retry_at = None; return; }
        };
        let allow_directory = matches!(profile.policy, profile::SelectionPolicy::Automatic);
        let config = match profile.signal_config() { Ok(config) => config, Err(reason) => { self.finish_signal(st, Err(reason)); return; } };
        self.signal_addr = config.nodes.first().cloned().unwrap_or_default();
        self.diagnostics.signal = self.signal_addr.clone();
        st.status.addr = self.signal_addr.clone();
        let probe_relays = profile.forced_relay().is_none();
        self.registered_profile = Some(profile);
        match SignalAttempt::start(config, allow_directory, probe_relays, hello, ctx.clone(), target) {
            Ok(attempt) => self.signal_attempt = Some(attempt),
            Err(err) => self.finish_signal(st, Err(err)),
        }
    }

    fn pump_registration(&mut self, st: &mut State) {
        let Some(attempt) = &self.signal_attempt else { return };
        let result = match attempt.result.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("信令线程已退出".into()),
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
        };
        let routing = attempt.route == Some(st.pending_session) && matches!(st.phase, Some(ConnectPhase::Connecting { .. }));
        self.finish_signal(st, result);
        if routing {
            if self.signal.is_some() { self.request_peer(st); }
            else { let reason = st.status.err.clone(); self.connection_failed(st, reason); }
        }
    }

    fn finish_signal(&mut self, st: &mut State, result: Result<SignalClient, String>) {
        self.signal_attempt = None;
        match result {
            Ok(c) => {
                self.signal_addr = c.addr.clone();
                st.status.addr = c.addr.clone();
                st.status.online = true;
                st.status.err.clear();
                st.status.checking_until = None;
                self.fail_count = 0;
                self.pending_signal_auth = None;
                self.signal = Some(c);
            }
            Err(e) => {
                self.diagnostics.failed();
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
        if self.registered_profile != crate::store::load_active_profile().ok() { self.disconnect(st); }
        if self.signal_attempt.as_ref().is_some_and(|a| a.route.is_some()) {
            self.connection_failed(st, "节点配置已变更，请重新连接".into());
        }
        self.signal_attempt = None;
        self.pending_signal_auth = None;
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

    pub fn needs_session_tick(&self, st: &State) -> bool {
        (self.listener.is_some() || self.signal.is_some() || self.signal_attempt.is_some()
            || st.status.auto_retry_at.is_some() || self.active.is_some() || st.incoming.is_some()
            || st.host_wait.is_some() || st.answer_now.is_some()
            || st.session_retry.is_some() || matches!(st.phase, Some(ConnectPhase::Connecting { .. })))
            && self.last_tick.map_or(true, |at| at.elapsed() >= Duration::from_millis(90))
    }

    pub fn tick(&mut self, st: &mut State, ctx: &egui::Context, render: bool) {
        // 看门狗：UI 参考帧间隔应当 < 100ms。超过 1 秒说明某一帧卡住了，
        // 打一条日志方便定位（界面冻住时用户看不到任何提示，只能翻日志）。
        let t0 = std::time::Instant::now();
        let gap = self.last_tick.map(|t| t.elapsed()).unwrap_or_default();
        if gap > std::time::Duration::from_secs(1) {
            crate::app::log_line(&format!("界面停顿 {:.1} 秒", gap.as_secs_f32()));
        }
        self.last_tick = Some(t0);
        if st.allows_lan_password() && st.temporary_issued.elapsed() >= TEMPORARY_TTL {
            rotate_temporary(st);
        }
        if render {
            self.ensure_lan(st);
            self.pump_lan(st);
        }
        if st.status.auto_retry_at.is_some_and(|at| Instant::now() >= at) {
            st.status.auto_retry_at = None;
            self.reconnect_signal(st, ctx);
        }
        if self.lan_consent.as_ref().is_some_and(|(conn, _)| !conn.alive()) {
            self.clear_host_offer();
            st.incoming = None;
            st.host_wait = None;
            st.toast("对方已结束连接请求");
        }
        if st.incoming.is_some() && !self.offer_credential_enabled(st) {
            pending_accept(st, false);
            st.answer_reason = PASSWORD_MODE_CHANGED.into();
            st.toast("连接密码设置已更改，请对方重新请求连接");
        }
        if st.incoming.as_ref().is_some_and(|r| r.remaining().is_zero()) {
            pending_accept(st, false);
            st.toast("连接请求已超时");
        }
        #[cfg(all(windows, not(test)))]
        if matches!(st.answer_now, Some((_, true))) && !self.automatic_approval {
            if let Err(reason) = crate::views::settings::sunshine::readiness(ctx) {
                if let Some((_, accept)) = st.answer_now.as_mut() { *accept = false; }
                st.host_wait = None;
                st.answer_reason = reason.clone();
                st.toast(reason);
            }
        }
        if self.automatic_approval && !self.sharing_available(ctx) {
            self.disconnect(st);
            st.answer_now = None;
            st.host_wait = None;
            st.toast("本机共享已关闭，自动批准已停止");
        }
        self.pump_answer(st);
        // 等待接入超时才报失败，别无限转圈。
        // 40 秒：要给「假直连 7 秒检测 → 自动切中继 → 双方配对」留足时间，
        // 太短会在中继还没配对好时就误报「对方已取消」，正是用户看到的错象。
        let resume_expired = self.resume_until.is_some_and(|until| Instant::now() >= until);
        let wait_timeout = st
            .host_wait
            .as_ref()
            .map(|w| w.started.elapsed() > Duration::from_secs(40))
            .unwrap_or(false);
        if self.active.is_none() && self.host_session.is_some() && st.incoming.is_none()
            && (wait_timeout || st.host_wait.is_none()) { self.clear_host_offer(); st.host_grant = None; }
        if self.resume_until.is_some() && (resume_expired || st.host_grant.as_ref().is_some_and(|g| g.revoked.load(Ordering::Acquire))) {
            self.clear_host_offer();
            self.clear_dial(st);
            st.host_grant = None;
            st.host_wait = None;
            if matches!(st.phase, Some(ConnectPhase::Connecting { .. })) { self.connection_failed(st, "原会话恢复窗口已关闭".into()); }
        }
        if wait_timeout {
            st.host_wait = None;
            st.status.err = "等待对方接入超时，对方可能已取消".into();
        }
        self.pump_registration(st);
        self.pump_signal(st, ctx);
        self.poll_account_check(st, ctx);
        self.pump_candidate_wait(st);
        self.pump_nat();
        self.pump_listener(st);
        #[cfg(windows)]
        let new_lan_offer = st.incoming.is_none();
        self.pump_host_handshake(st);
        self.maybe_approve_lan(st, ctx);
        #[cfg(windows)]
        if new_lan_offer && self.lan_consent.is_some() && st.incoming.is_some() {
            crate::tray::show_consent_request();
        }
        self.pump_device_proof(st);
        self.pump_connect_attempt(st);
        self.pump_relay_host(st);
        // 信令读线程收到事件会 request_repaint()；这里的兜底只负责
        // 「在线时刷 RTT 显示」和「会话时刷画面」，不需要 5fps 那么勤。
        // 之前 200ms 一帧，让空闲界面白白占着 CPU。
        // 被控端在等对方接入时也要勤刷，让等待卡的进度条/文案动起来
        let busy = self.active.is_some()
            || self.relay_host_rx.is_some()
            || self.host_hs_rx.is_some()
            || self.candidate_wait.is_some()
            || self.connect_rx.is_some()
            || self.nat_rx.is_some()
            || st.host_wait.is_some();
        if render { ctx.request_repaint_after(Duration::from_millis(if busy { 100 } else { 900 })); }
        self.pump_session(st, ctx, render);
        if self.active.is_none() {
            if let Some((until, grant)) = self.deferred_resume.take() {
                if Instant::now() < until { self.on_relay_grant_host(st, grant); }
            }
        }
        self.pump_tools(st);
        self.pump_connect(st);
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
        if let Some(address) = sig.active_address() {
            st.status.addr = address;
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
                    if let Some(answer) = self.receive_signal_offer(st, inc, ctx) {
                        if let Some(sig) = &self.signal { sig.send(Msg::Answer(answer)); }
                    }
                }
                SignalEvent::DataPortQuery(q, observed) => {
                    // 对方想直连我：把本机的可用地址告他。
                    // 内网地址排前面（同网段直接命中），公网地址兜底。
                    // 旧实现只回 "公网IP:端口"，NAT 后面这个地址根本不可达，
                    // 对方拨过去只会连到别人家的设备上，这就是"假直连"的来源。
                    let mut addr = transport::data_addr_list(
                        self.listener.as_ref().map(|l| l.port).unwrap_or(crate::net::DATA_PORT),
                        if observed.is_empty() { self.public_ip.as_deref() } else { Some(&observed) },
                        self.nat_mapped.as_deref(),
                        self.nat_v6.as_deref(),
                    );
                    // Only disclose additional interfaces to the accepted viewer.
                    if st.host_grant.as_ref().is_some_and(|grant| {
                        self.host_session == Some(grant.session) && grant.device == q.id
                            && !grant.revoked.load(Ordering::Acquire) && !grant.stop.load(Ordering::Acquire)
                    }) {
                        if let Some(listener) = &self.listener {
                            crate::net::nat::add_lan_candidates(&mut addr, listener.port);
                        }
                    }
                    if let Some(sig) = self.signal.as_ref() {
                        sig.send(Msg::DataPortAck(DataPortAck { id: q.id, addr }));
                    }
                }
                SignalEvent::DataPortAck(ack) => {
                    if let Some((id, plan)) = &mut self.candidate_wait {
                        if *id == st.pending_session { plan.reply(ack.addr); }
                    }
                }
                SignalEvent::AnswerBack(ab) => self.on_answer_back(st, ab),
                SignalEvent::RelayGrant(g) => self.on_relay_grant(st, g),
                SignalEvent::RouteLost(reason) => {
                    if !self.connect_lan && matches!(st.phase, Some(ConnectPhase::Connecting { .. })) {
                        self.clear_dial(st);
                        self.connection_failed(st, reason);
                    }
                }
                SignalEvent::Lost(reason) => {
                    st.status.online = false;
                    st.status.err = reason.clone();
                    self.signal = None;
                    self.pending_signal_auth = None;
                    // 断线后必须排重试，否则界面会永远停在「未连接」，
                    // 用户只能手动点刷新——这正是「放着不动就再也不连了」的原因。
                    self.schedule_retry(st);
                    if !self.connect_lan && matches!(st.phase, Some(ConnectPhase::Connecting { .. })) {
                        self.clear_dial(st);
                        self.connection_failed(st, reason);
                    }
                }
            }
        }
        if let Some(answer) = self.finish_signal_auth(st, ctx) {
            if let Some(sig) = &self.signal { sig.send(Msg::Answer(answer)); }
        }
    }

    fn signal_offer_busy(&self, st: &State) -> bool {
        self.account_check.is_some() || self.active.is_some() || self.host_hs_rx.is_some() || st.incoming.is_some() || st.host_wait.is_some()
            || matches!(st.phase, Some(ConnectPhase::Connecting { .. }))
    }

    fn signal_denied(session: SessionId, reason: &str) -> Answer {
        Answer { session, accept: false, reason: reason.into(), pwd_ok: false }
    }

    fn receive_signal_offer(&mut self, st: &mut State, inc: Incoming, ctx: &egui::Context) -> Option<Answer> {
        let session = inc.session;
        if self.signal_offer_busy(st) {
            return Some(Self::signal_denied(session, "设备正在使用中"));
        }
        if !self.signal_auth_attempts.allow(inc.from.clone(), Instant::now()) {
            return Some(Self::signal_denied(session, "密码尝试过多，请稍后重试"));
        }
        if temporary_matches(st, &inc.pwd) {
            rotate_temporary(st);
            self.present_signal_offer(st, inc, OfferCredential::Temporary, ctx);
            return None;
        }
        if !st.allows_fixed_password() || inc.pwd.trim().is_empty() {
            return Some(Self::signal_denied(session, "密码不正确"));
        }
        if self.pending_signal_auth.is_some() {
            return Some(Self::signal_denied(session, "密码正在校验，请稍后重试"));
        }

        // The legacy signal has already delivered the plaintext. Verify a fixed password off the UI thread.
        let (tx, result) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let worker = std::thread::Builder::new().name("qz-signal-auth".into()).spawn(move || {
            let verified = FixedPassword::load().ok().flatten().filter(|record| record.matches(&inc.pwd));
            let _ = tx.send((inc, verified));
            ctx.request_repaint();
        });
        if worker.is_err() {
            return Some(Self::signal_denied(session, "暂时无法校验密码，请稍后重试"));
        }
        self.pending_signal_auth = Some(PendingSignalAuth { session, result });
        None
    }

    fn finish_signal_auth(&mut self, st: &mut State, ctx: &egui::Context) -> Option<Answer> {
        let pending = self.pending_signal_auth.as_ref()?;
        let result = pending.result.try_recv();
        if matches!(&result, Err(std::sync::mpsc::TryRecvError::Empty)) { return None; }
        let session = pending.session;
        self.pending_signal_auth = None;
        let Ok((inc, Some(record))) = result else { return Some(Self::signal_denied(session, "密码不正确")) };
        if self.signal_offer_busy(st) {
            return Some(Self::signal_denied(session, "设备正在使用中"));
        }
        // A local mode or password change while PBKDF2 ran can invalidate this result.
        let credential = OfferCredential::Fixed(record);
        if !credential.enabled(st) {
            return Some(Self::signal_denied(session, "密码不正确"));
        }
        self.present_signal_offer(st, inc, credential, ctx);
        None
    }

    fn sharing_available(&self, _ctx: &egui::Context) -> bool {
        #[cfg(all(windows, not(test)))]
        { crate::views::settings::sunshine::readiness(_ctx).is_ok() }
        #[cfg(test)]
        { _ctx.data(|data| data.get_temp::<bool>(egui::Id::new("test-host-ready")).unwrap_or(false)) }
        #[cfg(all(not(windows), not(test)))]
        { false }
    }

    fn offer_credential_enabled(&self, st: &State) -> bool {
        self.offer_credential.as_ref().is_some_and(|credential| credential.enabled(st))
    }

    fn present_signal_offer(&mut self, st: &mut State, inc: Incoming, credential: OfferCredential, ctx: &egui::Context) {
        #[cfg(windows)]
        if inc.from_platform != Platform::Web && inc.from.len() == 9 && inc.from.bytes().all(|n| n.is_ascii_digit()) {
            if let (Some(scope), Some((origin, owner))) = (account_scope(st), st.account.signed_identity()) {
                let (tx, result) = std::sync::mpsc::channel();
                let local = st.id.clone();
                let peer = inc.from.clone();
                let repaint = ctx.clone();
                if std::thread::Builder::new().name("qz-account-check".into()).spawn(move || {
                    let key = crate::account_client::AccountClient::new(&origin).ok()
                        .and_then(|client| client.peer_key(&owner, &local, &peer));
                    let _ = tx.send(key);
                    repaint.request_repaint();
                }).is_ok() {
                    self.account_check = Some(AccountCheck { offer: inc, credential, started: Instant::now(), scope, result });
                    return;
                }
            }
        }
        self.present_checked_offer(st, inc, credential, ctx, None);
    }

    fn poll_account_check(&mut self, st: &mut State, ctx: &egui::Context) {
        let Some(check) = self.account_check.as_ref() else { return };
        let key = match check.result.try_recv() {
            Ok(key) => key,
            Err(std::sync::mpsc::TryRecvError::Empty) if check.started.elapsed() < Duration::from_secs(6) => return,
            Err(_) => None,
        };
        let check = self.account_check.take().unwrap();
        if self.signal.is_none() || self.signal_offer_busy(st) || !check.credential.enabled(st) {
            if let Some(sig) = &self.signal { sig.send(Msg::Answer(Self::signal_denied(check.offer.session, "连接状态已变化，请重试"))); }
            return;
        }
        let matched = key.filter(|_| account_scope(st).as_ref() == Some(&check.scope)).map(|k| (check.scope, k));
        self.present_checked_offer(st, check.offer, check.credential, ctx, matched);
    }

    fn present_checked_offer(&mut self, st: &mut State, inc: Incoming, credential: OfferCredential, ctx: &egui::Context, matched: Option<(String,[u8;32])>) {
        crate::app::log_line(&format!("{} 请求连接本机", inc.from_name));
        crate::store::audit("收到连接请求", &format!("{} ({})", inc.from_name, inc.from));
        st.host_grant = None;
        self.clear_host_offer();
        self.account_match = matched;
        st.incoming_same_account = self.account_match.is_some();
        self.host_session = Some(inc.session);
        self.host_peer = Some((inc.from.clone(), inc.from_name.clone()));
        self.offer_credential = Some(credential);
        self.offer_pwd = inc.pwd;
        self.pwd_ok = true;
        let can_trust = inc.from_platform != Platform::Web;
        let template = can_trust.then(|| crate::store::trusted_permissions(&inc.from)).flatten();
        self.paired_key = template.and_then(|_| crate::store::device_key(&inc.from));
        // Opening a route only permits the fresh proof exchange. Host::start is gated below.
        if can_trust && !st.is_locked() && !st.lock_guide && self.sharing_available(ctx) {
            let grant = if crate::store::account_bound(&inc.from) {
                self.account_match.as_ref().and_then(|(scope, key)|
                    crate::store::scoped_grant(&inc.from, Some(scope)).filter(|(_, pinned)| pinned == key))
            } else { crate::store::automatic_grant(&inc.from) };
            if let Some((permissions, key)) = grant {
                if !crate::store::account_bound(&inc.from) { self.account_match = None; }
                self.automatic_approval = true;
                self.paired_key = Some(key);
                st.incoming_permissions = permissions;
                st.incoming_trust = false;
                st.host_wait = Some(crate::app::HostWait { id: inc.from, peer: inc.from_name,
                    stage: "正在验证白名单设备".into(), started: Instant::now(), failed: None });
                st.answer_reason.clear();
                st.answer_now = Some((inc.session, true));
                ctx.request_repaint();
                return;
            }
        }
        st.incoming_trust = st.incoming_same_account;
        st.incoming_permissions = template.unwrap_or_default();
        st.incoming = Some(IncomingReq {
            session: inc.session,
            from: inc.from,
            from_name: inc.from_name,
            platform: inc.from_platform.label().into(),
            can_trust,
            at: Instant::now(),
            consent_timeout: SIGNAL_CONSENT_TIMEOUT,
            pwd_ok: true,
        });
        #[cfg(windows)]
        crate::tray::show_consent_request();
        ctx.request_repaint();
    }

    /* ---------------- 被控端：等直连 ---------------- */

    fn pump_listener(&mut self, st: &mut State) {
        let Some(l) = self.listener.as_ref() else { return };
        let mut got = None;
        for _ in 0..16 {
            let Some(stream) = l.accept() else { break };
            got = Some(stream);
        }
        let Some(stream) = got else { return };
        let local_peer = stream.peer_addr().ok().is_some_and(|peer| {
            qzoj_proto::endpoint::direct_network(peer.ip().to_canonical()) == qzoj_proto::endpoint::DirectNetwork::Lan
        });
        let lan_disabled = self.host_session.is_none() && (!local_peer || !st.allows_lan_password());
        if !lan_disabled && self.registered_profile.as_ref().is_some_and(|p| p.forced_relay().is_some() || (self.host_session.is_none() && matches!(p.policy, profile::SelectionPolicy::LockedSignal {..}))) { return; }
        if self.resume_until.is_some() || self.active.is_some() || self.host_hs_rx.is_some() || st.incoming.is_some()
            || matches!(st.phase, Some(ConnectPhase::Connecting { .. }))
            || self.account_check.is_some()
            || (self.host_session.is_some() && st.host_wait.is_none()) {
            crate::app::log_line("已有会话或正在握手，忽略新的直连");
            return;
        }
        // 握手里要核对会话号和密码摘要，所以必须知道"本机正在等谁"。
        // 没有待接入的会话就一律不开屏——数据端口是监听在 0.0.0.0 上的，
        // 谁都能连进来，不校验等于把屏幕公开。
        let expect = self.host_session;
        let pwd = self.offer_pwd.clone();
        let origin = if let Some(session) = expect {
            HandshakeOrigin::Signal(session)
        } else {
            HandshakeOrigin::Temporary
        };
        let codes = if expect.is_none() {
            let Ok(peer) = stream.peer_addr() else { return };
            if !self.lan_attempts.allow(peer.ip().to_canonical(), Instant::now()) {
                return;
            }
            if lan_disabled {
                None
            } else {
                if st.temporary_issued.elapsed() >= TEMPORARY_TTL { return; }
                let mut codes = vec![st.pwd.clone()];
                if st.allows_temporary_password() { codes.push(st.quick_code.clone()); }
                Some(codes)
            }
        } else {
            None
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.host_hs_rx = Some(rx);
        std::thread::Builder::new()
            .name("qz-hs-host".into())
            .spawn(move || {
                let path = stream.local_addr().map(|addr| transport::Path::direct(addr.ip())).unwrap_or(transport::Path::Lan);
                let mut conn = Conn::adopt(stream, path);
                let screen = || (0, 0);
                let timeout = Duration::from_secs(3);
                let r = if lan_disabled {
                    if let Ok((Kind::Auth, _)) = conn.recv_timeout(timeout) {
                        let _ = conn.send(&Msg::AuthAck(AuthAck {
                            ok: false, reason: LAN_TEMPORARY_DISABLED.into(), screen: (0, 0), codec: CODEC_JPEG,
                        }));
                    }
                    Err(LAN_TEMPORARY_DISABLED.into())
                } else if let Some(codes) = codes {
                    let codes: Vec<_> = codes.iter().map(String::as_str).collect();
                    crate::net::session::handshake_host_lan(&mut conn, &codes, screen, timeout)
                } else {
                    crate::net::session::handshake_host_auth(&mut conn, expect, &pwd, screen, timeout)
                };
                let _ = tx.send(match r {
                    Ok((codec, auth)) => {
                        let key = if expect.is_none() && codec == CODEC_SUNSHINE {
                            conn.local.and_then(|addr| prove_device(&conn, &qzoj_proto::lan_auth::device_context(addr), auth.session))
                        } else { None };
                        Ok((conn, codec, auth, origin, key))
                    }
                    Err(e) => Err(e),
                });
            })
            .ok();
    }

    /// 被控端：等后台握手结果，通过了才真正开始共享画面。
    fn pump_host_handshake(&mut self, st: &mut State) {
        let Some(rx) = self.host_hs_rx.as_ref() else { return };
        let got = match rx.try_recv() {
            Ok(v) => Some(v),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err("握手线程异常退出".to_string()))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
        };
        let Some(res) = got else { return };
        self.host_hs_rx = None;
        match res {
            Ok((conn, codec, auth, origin, key)) => {
                if let HandshakeOrigin::Signal(expected) = origin {
                    if expected != auth.session || self.host_session != Some(expected) { return; }
                    self.start_host_conn(st, conn, codec);
                } else {
                    if self.host_session.is_some() || st.incoming.is_some() || self.active.is_some()
                        || matches!(st.phase, Some(ConnectPhase::Connecting { .. }))
                    { return; }
                    // Recheck the credential after the worker returns. Another request may have used it.
                    let matches_code = |code: &str| auth.digest == crate::net::session::auth_digest(code, auth.session);
                    let credential = match origin {
                        HandshakeOrigin::Temporary if st.allows_lan_password()
                            && st.temporary_issued.elapsed() < TEMPORARY_TTL
                            && (matches_code(&st.pwd) || (st.allows_temporary_password() && matches_code(&st.quick_code))) => {
                            rotate_temporary(st);
                            OfferCredential::LanPassword(st.password_mode().unwrap())
                        }
                        _ => return,
                    };
                    st.host_grant = None;
                    self.clear_host_offer();
                    let id = key.map(|key| format!("lan-{}", hex::encode(key)))
                        .unwrap_or_else(|| format!("lan:{}", conn.peer));
                    self.lan_verified_key = key;
                    self.host_session = Some(auth.session);
                    self.host_peer = Some((id.clone(), auth.viewer_name.clone()));
                    self.offer_credential = Some(credential);
                    self.lan_consent = Some((conn, codec));
                    st.incoming_permissions = Default::default();
                    st.incoming_trust = false;
                    st.incoming_same_account = false;
                    st.incoming = Some(IncomingReq { session: auth.session, from: id, from_name: auth.viewer_name,
                        platform: "局域网".into(), can_trust: key.is_some(), at: Instant::now(),
                        consent_timeout: CONSENT_TIMEOUT, pwd_ok: true });
                }
            }
            Err(e) => {
                // 端口被扫描、或者对方拿错密码：不开屏，只留一条日志
                crate::app::log_line(&format!("直连接入被拒：{e}"));
                crate::store::audit("拒绝未通过握手的直连", &e);
            }
        }
    }

    fn maybe_approve_lan(&mut self, st: &mut State, ctx: &egui::Context) {
        if self.lan_consent.is_none() || st.is_locked() || st.lock_guide || !self.sharing_available(ctx) { return; }
        let (Some(key), Some(request)) = (self.lan_verified_key, st.incoming.as_ref()) else { return };
        let Some((permissions, pinned)) = crate::store::automatic_grant(&request.from) else { return };
        if key != pinned { return; }
        self.automatic_approval = true;
        st.incoming_permissions = permissions;
        pending_accept(st, true);
    }

    /// 被控端：拿到一条数据通道（直连或中继）后起 Host 共享画面。
    /// 直连和跨网中继共用这一条路径，避免两处逻辑走偏。
    fn start_host_conn(&mut self, st: &mut State, conn: Conn, codec: u8) {
        let Some(grant) = &st.host_grant else { return; };
        if grant.revoked.load(Ordering::Acquire) || self.active.is_some() || self.device_proof.is_some() { return; }
        if self.paired_key.is_none() && !st.incoming_trust && !self.automatic_approval {
            self.start_verified_host(st, conn, codec);
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.device_proof = Some(rx);
        let host_id = st.id.clone();
        let session = grant.session;
        std::thread::spawn(move || {
            let key = prove_device(&conn, &host_id, session);
            let _ = tx.send((conn, codec, key));
        });
    }

    fn pump_device_proof(&mut self, st: &mut State) {
        let Some(rx) = &self.device_proof else { return; };
        let (conn, codec, received) = match rx.try_recv() {
            Ok(v) => v,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => { self.clear_host_offer(); st.host_wait = None; return; }
        };
        self.device_proof = None;
        let Some(grant) = &st.host_grant else { return; };
        if grant.revoked.load(Ordering::Acquire) || self.host_session != Some(grant.session) || st.host_wait.is_none()
            || self.resume_until.map_or(grant.issued.elapsed() >= Duration::from_secs(40), |until| Instant::now() >= until) { return; }
        let scope = self.account_match.as_ref().map(|(scope,_)| scope.as_str());
        if (self.automatic_approval || st.incoming_trust) && self.account_match.as_ref().is_some_and(|(expected, key)| {
            received != Some(*key) || account_scope(st).as_ref() != Some(expected)
        }) {
            crate::store::audit("同账号设备验证失败", &grant.device);
            st.toast("设备签名或登录账号已变化，请重新确认");
            self.disconnect(st);
            return;
        }
        if self.automatic_approval && (self.paired_key.is_none() || received.is_none() || st.is_locked() || st.lock_guide || !self.offer_credential_enabled(st)
            || crate::store::scoped_grant(&grant.device, scope) != self.paired_key.map(|key| (grant.permissions, key))) {
            crate::store::audit("白名单授权失效", &grant.device);
            st.toast("未通过设备验证，已拒绝连接");
            self.clear_host_offer();
            st.host_wait = None;
            st.host_grant = None;
            return;
        }
        if let Some(required) = self.paired_key {
            if received != Some(required) || crate::store::device_key(&grant.device) != Some(required) {
                crate::store::audit("拒绝设备密钥验证失败的连接", &grant.device);
                st.toast("可信设备密钥验证失败，已拒绝连接");
                self.clear_host_offer();
                st.host_wait = None;
                return;
            }
        }
        let device = grant.device.clone();
        if st.incoming_trust {
            if let Some(key) = received {
                match crate::store::allow_verified_device(&grant.device, grant.permissions, key, scope.map(str::to_owned)) {
                    Ok(()) => {
                        self.paired_key = Some(key);
                        crate::store::audit("已保存可信设备权限", &grant.device);
                    }
                    Err(_) => st.toast("保存可信设备失败，仅允许本次连接"),
                }
            } else {
                st.toast("对方未证明设备密钥，仅允许本次连接");
            }
        }
        if self.automatic_approval {
            crate::store::audit("白名单验证成功", &device);
        }
        self.start_verified_host(st, conn, codec);
    }

    fn start_verified_host(&mut self, st: &mut State, conn: Conn, codec: u8) {
        // 已经有会话了就拒绝新连接，避免两路画面打架
        if self.active.is_some() {
            crate::app::log_line("已有会话进行中，忽略新的连接");
            return;
        }
        let Some(grant) = st.host_grant.as_mut() else { return; };
        if Some(grant.session) != self.host_session || grant.revoked.load(Ordering::Acquire) || st.host_wait.is_none() { return; }
        if let Some(deadline) = self.resume_until {
            if Instant::now() >= deadline { return; }
            self.resume_until = None;
            grant.stop = Arc::new(AtomicBool::new(false));
        } else if grant.issued.elapsed() >= Duration::from_secs(40) || grant.stop.load(Ordering::Acquire) { return; }
        let stop = grant.stop_flag();
        let permissions = grant.permissions;
        let path = conn.path;
        // 确认框已经把 st.incoming take 掉了，身份从 NetTask 缓存里取。
        // host_peer 和 pending_peer 都是 (id, name) 顺序。
        let (peer_id, peer_name) = self
            .host_peer
            .clone()
            .unwrap_or_else(|| st.pending_peer.clone());
        let peer_name = if peer_name.is_empty() { "未知设备".to_string() } else { peer_name };
        crate::app::log_line(&format!(
            "开始共享画面（{}，{}）",
            path.label(),
            if codec == qzoj_proto::CODEC_SUNSHINE { "Sunshine" } else { "旧协议" }
        ));
        crate::store::audit("开始共享屏幕", &format!("{} ({})", peer_name, peer_id));
        // 端到端加密已经在数据通道握手（session::handshake_host）里开好了：
        // 握手要通过密码摘要校验，密钥只能在那之后启用，这里不再重复设置。
        let host = Host::start(conn, 1, codec, stop.clone(), permissions);
        if permissions.files { crate::file_transfer::set_current_outbox(host.outbox()); }
        self.active = Some(Active::Hosting { host, stop });

        // 被控端也要看到自己正在被控，否则用户完全不知道屏幕被人看着
        st.phase = None;
        // 通道建起来了，等待状态功成身退，交给 st.session 显示"正在共享"
        st.host_wait = None;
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

    fn pump_session(&mut self, st: &mut State, ctx: &egui::Context, render: bool) {
        // 用一个标记控制"要不要销毁会话"，避免在借用 active 的同时改 self.active
        let mut end_reason: Option<&'static str> = None;
        let mut switch_relay = false;
        let mut keep_host = false;
        let mut term_in: Vec<TerminalMsg> = Vec::new();
        let mut tunnel_in: Vec<TunnelMsg> = Vec::new();
        let Some(active) = self.active.as_mut() else { return };
        match active {
            Active::Viewing { viewer, texture, uploaded, source_size, opened_at, via_direct, sent_video_limits, .. } => {
                let stream_only = viewer.is_stream_only();
                if !stream_only && *sent_video_limits != Some(st.video_settings.limits()) {
                    for control in st.video_settings.controls() {
                        viewer.control(control);
                    }
                    *sent_video_limits = Some(st.video_settings.limits());
                }
                let stats = viewer.stats();
                let granted = viewer.host_permissions().map(|p| p.sunshine_stream);
                let ready = if stream_only { granted == Some(true) } else { stats.frames > 0 };
                if ready && st.session.as_ref().is_some_and(|s| !s.has_image) {
                    if stream_only { self.diagnostics.stage = "串流通道已授权"; }
                    let addr = self.signal.as_ref().and_then(|s| s.session_address(st.pending_session)).unwrap_or_default();
                    if let Some(session) = &st.session {
                        self.diagnostics.success(&st.pending_peer.0, &addr, session.path);
                        crate::store::push_recent(&st.pending_peer.0, &st.pending_peer.1, 0, session.path);
                    }
                }
                let ver = viewer.version();
                if !stream_only && render && ver != *uploaded {
                    if let Some((v, w, h, px)) = viewer.snapshot() {
                        // 换画布尺寸时必须重建纹理：set() 不会改纹理大小，
                        // 分辨率一变，新帧会被按旧尺寸裁剪，画面就成了拖影。
                        let limit = ctx.input(|i| i.max_texture_side);
                        let img = display_image(&px, w as usize, h as usize, limit);
                        let need_new = texture.as_ref().map(|t| t.size()) != Some(img.size);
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
                        *source_size = (w, h);
                        *uploaded = v;
                    }
                }
                if let Some(s) = st.session.as_mut() {
                    s.fps = stats.fps;
                    s.kbps = stats.kbps;
                    s.frames = stats.frames;
                    s.has_image = if stream_only { ready } else { texture.is_some() };
                }
                // 终端与转发的报文也要在这里收：它们是主控端的东西
                let tools = viewer.drain_tools();
                for (k, payload) in tools {
                    match k {
                        Kind::Terminal => {
                            if let Ok(m) = qzoj_proto::decode::<TerminalMsg>(&payload) {
                                term_in.push(m);
                            }
                        }
                        Kind::Tunnel => {
                            if let Ok(m) = qzoj_proto::decode::<TunnelMsg>(&payload) {
                                tunnel_in.push(m);
                            }
                        }
                        _ => {}
                    }
                }
                if self.connect_lan && self.lan_approved_at.is_none() && viewer.host_permissions().is_some() {
                    self.lan_approved_at = Some(Instant::now());
                    self.diagnostics.stage = if stream_only { "局域网串流授权" } else { "局域网首帧" };
                }
                if !viewer_alive(viewer) {
                    end_reason = Some(if self.connect_lan && !ready {
                        if self.lan_approved_at.is_some() { "对方已批准，数据通道在收到首帧前断开" }
                        else { "等待批准时连接已关闭，请确认对方是否拒绝或取消" }
                    } else if viewer.input_failed() { "键鼠发送中断，远程会话已结束" } else { "数据通道已断开" });
                    switch_relay = !self.resume_used && !viewer.peer_closed.load(Ordering::Acquire);
                } else if stream_only {
                    if granted == Some(false) {
                        end_reason = Some("对方未允许远程操作，请重新申请并由对方确认");
                    } else if !ready && opened_at.elapsed() >= if self.connect_lan { CONSENT_TIMEOUT + FIRST_FRAME_TIMEOUT } else { FIRST_FRAME_TIMEOUT } {
                        end_reason = Some("等待串流授权超时，请确认被控端已启动并批准连接");
                    } else if render {
                        ctx.request_repaint_after(Duration::from_millis(150));
                    }
                } else if stats.frames == 0 && self.connect_lan {
                    if self.lan_approved_at.is_some_and(|at| at.elapsed() >= FIRST_FRAME_TIMEOUT) {
                        end_reason = Some("对方已批准，屏幕共享未在限时内送达首帧");
                    } else if self.lan_approved_at.is_none() && opened_at.elapsed() >= CONSENT_TIMEOUT + FIRST_FRAME_TIMEOUT {
                        end_reason = Some("等待对方批准超时");
                    }
                    if end_reason.is_none() && render { ctx.request_repaint_after(Duration::from_millis(100)); }
                } else if stats.frames == 0 && opened_at.elapsed() >= FIRST_FRAME_TIMEOUT {
                    // 握手过了、链路也活着，但十秒一帧画面都没有——不是画面慢，
                    // 而是这条路上根本没人推流（典型：中继配对上了但被控端没起来，
                    // 或者握手通过后被控端立刻关了会话）。
                    if *via_direct {
                        end_reason = Some("直连已建立但收不到画面，切换中继");
                        switch_relay = true;
                    } else {
                        end_reason = Some("中继已连接但收不到画面");
                    }
                } else if render {
                    // 30 fps 的画面，请求重绘才能跟上
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                // 会话要收了，必须显式叫停后台线程：Viewer 被 drop 只是丢掉句柄，
                // 收帧/发输入那几个线程还持着 stop 的 clone，不置位就一直空转。
                if end_reason.is_some() {
                    viewer.stop();
                }
            }
            Active::Hosting { host, stop } => {
                #[cfg(windows)]
                crate::views::settings::sunshine::service_approved_pairing(ctx, stop, || {
                    let Some(grant) = &st.host_grant else { return false };
                    let Some(key) = self.lan_verified_key.or(self.paired_key) else { return false };
                    if !(self.automatic_approval || st.incoming_trust)
                        || self.host_session != Some(grant.session) || !Arc::ptr_eq(stop, &grant.stop)
                        || grant.revoked.load(Ordering::Acquire) || stop.load(Ordering::Acquire)
                        || st.is_locked() || st.lock_guide { return false; }
                    let scope = self.account_match.as_ref().map(|(scope,_)| scope.as_str());
                    if scope.is_some() && account_scope(st).as_deref() != scope { return false; }
                    crate::store::permits_stream_pairing(&grant.device, grant.permissions, key, scope)
                });
                if let Some(error) = host.take_input_error() {
                    let message = format!("远程输入失败：{error}");
                    crate::app::log_line(&message);
                    st.toast(message);
                }
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    keep_host = !self.resume_used && !host.peer_closed.load(Ordering::Acquire)
                        && st.host_grant.as_ref().is_some_and(|g| !g.revoked.load(Ordering::Acquire))
                        && self.host_session.is_some_and(|sid| self.signal.as_ref().and_then(|s| s.session_address(sid)).is_some());
                    end_reason = Some("远程会话已结束");
                } else if render {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                if let (Some(s), Some(sid)) = (&self.signal, self.host_session) { s.retain_session(sid); }
            }
        }
        // 借用结束，可以安全地改 self 了
        for m in term_in {
            self.on_terminal(m);
        }
        for m in tunnel_in {
            self.on_tunnel(m);
        }
        if let Some(msg) = end_reason {
            let was_hosting = matches!(self.active, Some(Active::Hosting { .. }));
            let lan_first_frame_failed = !was_hosting && self.connect_lan && st.session.as_ref().is_some_and(|s| !s.has_image);
            crate::file_transfer::clear_current_outbox();
            if let Some(Active::Hosting { host, .. }) = self.active.as_ref() { host.shutdown(); }
            self.active = None;
            st.session = None;
            st.phase = None;
            st.host_wait = None;
            if keep_host {
                let (id, peer) = self.host_peer.clone().unwrap_or_default();
                self.resume_until = Some(Instant::now() + Duration::from_secs(15));
                self.resume_used = true;
                st.host_wait = Some(crate::app::HostWait { id, peer, stage:"等待原会话恢复".into(), started:Instant::now(), failed:None });
            } else if !was_hosting && switch_relay && !self.connect_lan && !self.resume_used && self.signal.as_ref().and_then(|s| s.session_address(st.pending_session)).is_some() {
                self.resume_used = true;
                self.resume_until = Some(Instant::now() + Duration::from_secs(15));
                self.diagnostics.stage = "原会话恢复";
                st.phase = Some(ConnectPhase::Connecting {peer:st.pending_peer.1.clone(), stage:self.diagnostics.stage.into(), started:Instant::now()});
                self.expected_reply = Some((st.pending_session, Kind::RelayGrant));
                if let Some(sig) = &self.signal { sig.send(Msg::ResumeRelayRequest(PinnedRelayRequest {session:st.pending_session, target:st.pending_peer.0.clone(), relay:self.forced_relay.clone().unwrap_or_else(|| self.diagnostics.relay.clone())})); }
            } else {
                st.host_grant = None;
                self.clear_host_offer();
                self.clear_dial(st);
                if lan_first_frame_failed {
                    self.connection_failed(st, msg.into());
                } else { st.toast(msg); }
            }
        }
    }

    /* ---------------- 连接流程 ---------------- */

    /// 用户点了"连接"，把动作推进到 `Connecting`
    pub fn begin_connect(&mut self, st: &mut State, id: &str, name: &str, pwd: String, ctx: &egui::Context) {
        if self.active.is_some() || st.host_wait.is_some() || st.incoming.is_some() { return; }
        self.clear_dial(st);
        st.last_pwd = pwd.clone();
        self.diagnostics.relay.clear();
        let profile = crate::store::load_active_profile();
        self.forced_relay = profile.as_ref().ok().and_then(|p| p.forced_relay()).map(str::to_owned);
        // 局域网设备列表直接把 IP:端口 当 id。没有信令也能走这条分支。
        if qzoj_proto::endpoint::parse(id, None).is_some() {
            if profile.as_ref().is_ok_and(|p| matches!(p.policy, profile::SelectionPolicy::LockedSignal {..} | profile::SelectionPolicy::ForcedRelay {..})) {
                self.diagnostics.stage = "锁定策略";
                self.connection_failed(st, "锁定路线需要设备 ID".into()); return;
            }
            self.diagnostics.stage = "局域网拨号";
            self.begin_lan_connect(st, id, name, pwd);
            return;
        }
        if let Err(reason) = profile {
            if let Some(device) = self.lan_devices.iter().find(|d| d.advert.id == id && d.last_seen.elapsed() < qzoj_proto::lan::DEVICE_TTL) {
                let address = device.addr();
                let label = device.advert.name.clone();
                self.diagnostics.stage = "局域网拨号";
                self.begin_lan_connect(st, &address, &label, pwd);
                st.pending_peer.0 = id.to_owned();
                return;
            }
            self.diagnostics.stage = "节点配置";
            self.connection_failed(st, reason);
            return;
        }
        if profile.as_ref().ok() != self.registered_profile.as_ref() {
            self.signal = None;
            self.signal_attempt = None;
            self.pending_signal_auth = None;
        }
        let route = self.signal.is_none();
        let session_id = new_session_id();
        st.phase = Some(ConnectPhase::Connecting {
            peer: name.to_string(),
            stage: "正在联系对方".into(),
            started: Instant::now(),
        });
        st.pending_pwd = pwd;
        st.pending_peer = (id.to_string(), name.to_string());
        st.pending_session = session_id;
        self.connect_lan = false;
        if route {
            self.signal_attempt = None;
            self.signal = None;
            self.start_registration(st, ctx, Some((session_id, id.to_owned())));
        } else { self.request_peer(st); }
    }

    #[cfg(windows)]
    pub(crate) fn stream_scope(&self, st: &State) -> String {
        let peer = &st.pending_peer.0;
        if self.connect_lan { return format!("lan/{peer}"); }
        let signal = self.signal.as_ref().and_then(|s| s.session_address(st.pending_session))
            .unwrap_or_else(|| st.status.addr.clone());
        format!("id/{}/{peer}", signal.to_ascii_lowercase())
    }

    pub fn route_diagnostics(&self) -> String { self.diagnostics.export() }

    fn connection_failed(&mut self, st: &mut State, reason: String) {
        self.diagnostics.failed();
        st.failure_report = serde_json::json!({
            "result": "connection_failed",
            "stage": self.diagnostics.stage,
        }).to_string();
        self.clear_dial(st);
        st.phase = Some(ConnectPhase::Failed(reason));
    }

    fn request_peer(&mut self, st: &mut State) {
        self.diagnostics.stage = "查询设备或等待授权";
        let Some(sig) = self.signal.as_ref() else { return };
        let preferred = self.registered_profile.as_ref().filter(|p| matches!(p.policy, profile::SelectionPolicy::Automatic)).and_then(|_| self.diagnostics.preferred(&st.pending_peer.0));
        sig.prefer_signal(preferred.map(|(signal, _)| signal));
        self.expected_reply = Some((st.pending_session, Kind::AnswerBack));
        if let Some(ConnectPhase::Connecting { started, stage, .. }) = &mut st.phase {
            *started = Instant::now();
            *stage = "正在查询设备或等待对方批准".into();
        }
        sig.send(Msg::Connect(ConnectReq {
            session: st.pending_session,
            target: st.pending_peer.0.clone(),
            from_name: st.device_name.clone(),
            from_platform: Platform::current(),
            ask_confirm: true,
            pwd: st.pending_pwd.clone(),
        }));
    }

    fn clear_host_offer(&mut self) {
        self.resume_until = None;
        self.resume_used = false;
        self.deferred_resume = None;
        self.lan_consent = None;
        self.lan_verified_key = None;
        self.paired_key = None;
        self.automatic_approval = false;
        self.account_check = None;
        self.account_match = None;
        self.device_proof = None;
        self.host_hs_rx = None;
        self.relay_host_rx = None;
        if let (Some(session), Some(signal)) = (self.host_session.take(), &self.signal) {
            signal.cancel_pending(session);
        }
        self.host_peer = None;
        self.offer_credential = None;
        self.offer_pwd.clear();
        self.pwd_ok = false;
    }

    fn clear_dial(&mut self, st: &mut State) {
        st.pending_pwd.clear();
        st.last_pwd.clear();
        self.trying_preferred_relay = false;
        self.resume_until = None;
        self.resume_used = false;
        if let Some(signal) = &self.signal { signal.cancel_pending(st.pending_session); }
        if self.signal_attempt.as_ref().is_some_and(|a| a.route.is_some()) {
            self.signal_attempt = None;
            st.status.auto_retry_at = Some(Instant::now());
        }
        self.connect_rx = None;
        self.lan_auth_started = None;
        self.lan_approved_at = None;
        self.expected_reply = None;
        self.candidate_wait = None;
        st.pending_session = 0;
        st.session_retry = None;
    }

    fn on_answer_back(&mut self, st: &mut State, ab: AnswerBack) {
        if self.expected_reply != Some((ab.session, Kind::AnswerBack))
            || !matches!(st.phase, Some(ConnectPhase::Connecting { .. })) {
            return;
        }
        self.expected_reply = None;
        self.diagnostics.signal = self.signal.as_ref().and_then(|sig| sig.session_address(ab.session)).unwrap_or_default();
        if !ab.accept {
            let reason = if ab.reason.is_empty() { "对方拒绝了连接".into() } else { ab.reason };
            self.diagnostics.stage = if reason.contains("在线") { "设备查询" } else { "设备授权" };
            crate::app::log_line(&format!("连接未建立：{reason}"));
            self.connection_failed(st, reason);
            return;
        }
        if let Some(relay) = &self.forced_relay {
            self.diagnostics.stage = "指定中继分配";
            self.diagnostics.relay = relay.clone();
            self.expected_reply = Some((ab.session, Kind::RelayGrant));
            if let Some(sig) = &self.signal {
                sig.send(Msg::PinnedRelayRequest(PinnedRelayRequest {session: ab.session, target:st.pending_peer.0.clone(), relay:relay.clone()}));
            }
            if let Some(ConnectPhase::Connecting {stage, started, ..}) = &mut st.phase { *stage = self.diagnostics.stage.into(); *started = Instant::now(); }
            return;
        }
        self.diagnostics.stage = "直连握手";
        let (peer_id, peer_name) = st.pending_peer.clone();
        st.phase = Some(ConnectPhase::Connecting {
            peer: peer_name,
            stage: "P2P 直连中".into(),
            started: Instant::now(),
        });
        self.candidate_wait = Some((ab.session, qzoj_proto::endpoint::DirectPlan::new(
            ab.candidates.into_iter().map(|c| c.addr).collect())));
        if let Some(sig) = self.signal.as_ref() {
            sig.send(Msg::DataPortQuery(DataPortQuery { id: peer_id }));
        }
    }

    fn pump_candidate_wait(&mut self, st: &State) {
        let Some((id, plan)) = self.candidate_wait.as_mut() else { return };
        if *id != st.pending_session || !matches!(st.phase, Some(ConnectPhase::Connecting { .. })) {
            self.candidate_wait = None;
            return;
        }
        if self.connect_rx.is_some() { return; }
        let Some(batch) = plan.poll() else { return };
        let session = *id;
        crate::app::log_line(&batch.diagnostic);
        if batch.finished { self.candidate_wait = None; }
        let cands = batch.candidates;

        // 拨号 + 握手加起来可能要好几秒，全部挪到后台线程：
        // 放 UI 帧里就是"点了连接界面就冻住"，用户只会以为程序死了。
        let (tx, rx) = std::sync::mpsc::channel();
        self.connect_rx = Some(rx);
        self.connect_was_direct = true;
        let pwd = st.pending_pwd.clone();
        let my_name = st.device_name.clone();
        std::thread::Builder::new()
            .name("qz-direct".into())
            .spawn(move || {
                let r = crate::net::session::try_direct(&cands, session, &pwd, &my_name)
                    .map(|(conn, screen, codec, _)| (conn, screen, codec))
                    .ok_or_else(|| "直连没有可用地址（或握手未通过）".to_string());
                let _ = tx.send(r);
            })
            .ok();
    }

    /// 主控端：取后台「拨号 + 握手」的结果。
    ///
    /// 成功才算真连上（握手过了说明对面确实是那台机器、密码也对），
    /// 直连失败自动转中继，中继失败才报错——这条链的顺序就是用户感知到的
    /// "先试直连，不行再兜底"，不能反过来。
    fn pump_connect_attempt(&mut self, st: &mut State) {
        if self.lan_auth_started.as_ref().is_some_and(|started| started.load(Ordering::Acquire)) {
            self.lan_auth_started = None;
            self.diagnostics.stage = "局域网认证";
            if let Some(ConnectPhase::Connecting { stage, .. }) = &mut st.phase {
                *stage = "正在验证一次性连接码".into();
            }
        }
        let Some(rx) = self.connect_rx.as_ref() else { return };
        if self.active.is_some() || !matches!(st.phase, Some(ConnectPhase::Connecting { .. })) {
            self.connect_rx = None;
            return;
        }
        let got = match rx.try_recv() {
            Ok(v) => Some(v),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err("连接线程异常退出".to_string()))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
        };
        let Some(res) = got else { return };
        self.connect_rx = None;
        let was_direct = self.connect_was_direct;
        if res.is_ok() { self.candidate_wait = None; }
        match res {
            Ok((conn, screen, codec)) => {
                let path = conn.path;
                crate::app::log_line(&format!(
                    "数据通道已接通（{} {}×{}，{}）",
                    path.label(), screen.0, screen.1,
                    if codec == qzoj_proto::CODEC_SUNSHINE { "Sunshine" } else { "旧协议" }
                ));
                let name = st.pending_peer.1.clone();
                self.open_viewer(st, conn, screen, codec, name);
            }
            Err(e) => {
                crate::app::log_line(&format!(
                    "{}：{e}",
                    if was_direct { "直连不通" } else { "中继不通" }
                ));
                if !was_direct && self.retry_default_relay(st) { return; }
                if was_direct && !self.connect_lan {
                    if self.candidate_wait.is_some() { return; }
                    self.request_fallback_relay(st, true);
                } else {
                    if !self.connect_lan { self.diagnostics.stage = if e.starts_with("认证阶段：") { "中继身份认证" } else { "中继拨号与配对" }; }
                    let msg = if self.connect_lan {
                        format!("局域网连接失败：{e}")
                    } else {
                        format!("中继连接失败：{e}")
                    };
                    self.connection_failed(st, msg);
                }
            }
        }
    }


    fn request_fallback_relay(&mut self, st: &mut State, use_remembered: bool) {
        let Some(signal) = &self.signal else { return };
        let session = st.pending_session;
        let target = st.pending_peer.0.clone();
        // A relay that worked on a previous network is useful only after direct dialing fails.
        let preferred = self.diagnostics.preferred(&target).filter(|(address, relay)| {
            use_remembered && address == &self.diagnostics.signal && !relay.is_empty()
                && self.registered_profile.as_ref().is_some_and(|p| matches!(p.policy, profile::SelectionPolicy::Automatic))
        });
        self.trying_preferred_relay = preferred.is_some();
        self.expected_reply = Some((session, Kind::RelayGrant));
        let request = if let Some((_, relay)) = preferred {
            self.diagnostics.relay = relay.clone();
            self.diagnostics.stage = "上次成功中继配对";
            Msg::PreferredRelayRequest(PinnedRelayRequest { session, target, relay })
        } else {
            self.diagnostics.relay.clear();
            self.diagnostics.stage = "中继分配";
            Msg::RelayRequest(RelayRequest { session, target })
        };
        if let Some(ConnectPhase::Connecting { stage, started, .. }) = &mut st.phase {
            *stage = "直连不通，切换到中继".into();
            *started = Instant::now();
        }
        signal.send(request);
    }

    fn retry_default_relay(&mut self, st: &mut State) -> bool {
        if !self.trying_preferred_relay || self.signal.is_none() { return false; }
        self.connect_rx = None;
        self.request_fallback_relay(st, false);
        true
    }

    fn on_relay_grant(&mut self, st: &mut State, g: RelayGrant) {
        // 被控端收到的中继通知：它要以 initiator=false 连进中继，
        // 和主控端配对后起 Host。之前服务端根本不发这条，导致跨网连接卡死。
        if g.as_host {
            self.on_relay_grant_host(st, g);
            return;
        }
        if self.expected_reply != Some((g.session, Kind::RelayGrant))
            || !matches!(st.phase, Some(ConnectPhase::Connecting { .. })) {
            return;
        }
        self.expected_reply = None;
        if !g.ok {
            if self.retry_default_relay(st) { return; }
            self.connection_failed(st, format!("中继不可用：{}", g.reason));
            return;
        }
        if self.forced_relay.as_ref().is_some_and(|addr| addr != &g.relay) {
            self.connection_failed(st, "信令返回了与锁定策略不同的中继".into()); return;
        }
        self.diagnostics.stage = "中继连接与握手";
        self.diagnostics.relay = g.relay.clone();
        let (_, peer_name) = st.pending_peer.clone();
        let session = g.session;
        let relay = g.relay.clone();
        let token = g.token.clone();
        st.phase = Some(ConnectPhase::Connecting {
            peer: peer_name,
            stage: "正在通过中继连接".into(),
            started: Instant::now(),
        });

        // 连中继最多等 8 秒，进中继后还要握手，全部放后台线程。
        // 中继和直连一样不可信：配对成功的只是"两条 TCP 被接在一起"，
        // 对面到底是不是那台机器、密码对不对，仍然要靠握手说话。
        let (tx, rx) = std::sync::mpsc::channel();
        self.connect_rx = Some(rx);
        self.connect_was_direct = false;
        let (pair_id, pwd) = if self.resume_until.is_some() {
            let Some(pwd) = route_diagnostics::resume_handshake(&st.last_pwd, &g.reason) else { self.connection_failed(st, "恢复握手上下文无效".into()); return; }; pwd
        } else { (session, st.pending_pwd.clone()) };
        let my_name = st.device_name.clone();
        std::thread::Builder::new()
            .name("qz-relay".into())
            .spawn(move || {
                let r = (|| {
                    let mut conn = transport::join_relay(
                        &relay,
                        pair_id,
                        &token,
                        true,
                        Duration::from_secs(8),
                    ).map_err(|e| format!("配对阶段：{e}"))?;
                    let (w, h, codec) = crate::net::session::handshake_viewer(
                        &mut conn,
                        session,
                        &pwd,
                        &my_name,
                        qzoj_proto::CODEC_SUNSHINE,
                        Duration::from_millis(2500),
                    ).map_err(|e| format!("认证阶段：{e}"))?;
                    Ok((conn, (w, h), codec))
                })();
                let _ = tx.send(r);
            })
            .ok();
    }

    /// 被控端收到中继通知：后台线程用 initiator=false 连进中继等主控。
    /// 连中继会阻塞最多 8 秒，绝不能放在 UI 帧里做。
    fn on_relay_grant_host(&mut self, st: &mut State, g: RelayGrant) {
        if g.ok && self.host_session == Some(g.session) && !self.resume_used && g.reason.starts_with("resume-v1:") && matches!(self.active, Some(Active::Hosting {..})) {
            self.deferred_resume = Some((Instant::now() + Duration::from_secs(15), g)); return;
        }
        if !g.ok || self.active.is_some() || self.relay_host_rx.is_some() || st.host_wait.is_none() {
            return;
        }
        let session = g.session;
        // 用 Incoming 时的会话号核对，串号的中继通知不认
        if self.host_session.map(|s| s != session).unwrap_or(true) {
            return;
        }
        if self.registered_profile.as_ref().and_then(|p| p.forced_relay()).is_some_and(|addr| addr != g.relay) {
            if let Some(w) = &mut st.host_wait { w.failed = Some("信令分配的中继与本机锁定配置不同".into()); }
            self.diagnostics.stage = "指定中继校验"; self.diagnostics.failed(); return;
        }
        crate::app::log_line(&format!("被控端加入中继配对（会话 {session}）"));
        // 直连没成，改走中继——把界面上的阶段文案同步过去
        if let Some(w) = st.host_wait.as_mut() {
            w.stage = "直连未通，正在通过中继配对".into();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.relay_host_rx = Some(rx);
        let pwd = if self.offer_pwd.is_empty() {
            st.pwd.clone()
        } else {
            self.offer_pwd.clone()
        };
        let (pair_id, pwd) = if self.resume_until.is_some() {
            let Some(pwd) = route_diagnostics::resume_handshake(&pwd, &g.reason) else { self.relay_host_rx = None; return; }; pwd
        } else if !g.reason.is_empty() { self.relay_host_rx = None; return; } else { (session, pwd) };
        std::thread::Builder::new()
            .name("qz-host-relay".into())
            .spawn(move || {
                let res = (|| {
                    let mut conn = transport::join_relay(
                        &g.relay,
                        pair_id,
                        &g.token,
                        false, // 被控端：非发起方
                        Duration::from_secs(12),
                    )?;
                    // 中继只负责把两条 TCP 接在一起，谁都能来配这一对，
                    // 必须握手确认对方身份后才开屏
                    let screen = (0, 0);
                    let codec = crate::net::session::handshake_host(
                        &mut conn,
                        Some(session),
                        &pwd,
                        screen,
                        Duration::from_secs(4),
                    )?;
                    Ok((conn, codec))
                })();
                let _ = tx.send(res);
            })
            .ok();
    }

    /// 每帧检查被控端中继配对结果，连上了就起 Host。
    fn pump_relay_host(&mut self, st: &mut State) {
        let Some(rx) = self.relay_host_rx.as_ref() else { return };
        let got = match rx.try_recv() {
            Ok(v) => Some(v),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err("中继配对线程退出".into()))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
        };
        let Some(res) = got else { return };
        self.relay_host_rx = None;
        match res {
            Ok((conn, codec)) => {
                crate::app::log_line(&format!("中继已接通（{}），开始共享画面", conn.path.label()));
                self.start_host_conn(st, conn, codec);
            }
            Err(e) => {
                crate::app::log_line(&format!("被控端中继配对失败：{e}"));
                st.status.err = format!("中继配对失败：{e}");
                if let Some(w) = st.host_wait.as_mut() {
                    w.failed = Some(e.clone());
                }
            }
        }
    }

    fn open_viewer(&mut self, st: &mut State, conn: Conn, screen: (u32, u32), codec: u8, name: String) {
        let path = conn.path;
        // 屏幕尺寸来自握手应答（AuthAck），不再硬编码 1920×1080：
        // 被控机不是 1080p 时，硬编码会让首帧按错尺寸建纹理，画面糊成一片。
        // 端到端加密也已经在握手（session::handshake_viewer）里启用了，
        // 必须在发 Auth 之前就装好，否则对方回的第一批加密帧会被当成解密失败丢掉。
        let stop = Arc::new(AtomicBool::new(false));
        self.trying_preferred_relay = false;
        self.resume_until = None;
        self.diagnostics.stage = if self.connect_lan { "局域网等待批准" } else { "等待串流授权" };
        let proof_context = if self.connect_lan {
            conn.peer.parse().ok().map(qzoj_proto::lan_auth::device_context).unwrap_or_default()
        } else { st.pending_peer.0.clone() };
        let viewer = Viewer::start_for_peer(conn, screen, codec, stop.clone(), proof_context, st.pending_session);
        crate::file_transfer::set_current_outbox(viewer.outbox());
        self.active = Some(Active::Viewing {
            viewer,
            stop,
            texture: None,
            uploaded: u64::MAX,
            source_size: (0, 0),
            opened_at: Instant::now(),
            via_direct: path != transport::Path::Relay,
            sent_video_limits: None,
        });
        st.phase = None;
        let id = st.pending_peer.0.clone();
        st.video_settings = crate::video_settings::VideoSettings::load(&id);
        st.video_device = id.clone();
        crate::store::audit("连接到设备", &format!("{name} ({id})"));
        st.session = Some(Session {
            peer: name,
            name: id,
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
        let Some((session, mut accept)) = st.answer_now.take() else { return };
        if accept && (self.host_session != Some(session) || st.host_wait.is_none()) { return; }
        if accept && !self.offer_credential_enabled(st) {
            accept = false;
            st.host_wait = None;
            st.answer_reason = PASSWORD_MODE_CHANGED.into();
        }
        if accept {
            let Some((device, _)) = &self.host_peer else { return; };
            st.host_grant = Some(HostGrant::new(session, device.clone(), st.incoming_permissions));
        }
        if self.host_session == Some(session) {
            if let Some((conn, codec)) = self.lan_consent.take() {
                if accept {
                    if let (Some(key), Some(grant)) = (self.lan_verified_key, st.host_grant.as_ref()) {
                        if self.automatic_approval && crate::store::automatic_grant(&grant.device) != Some((grant.permissions, key)) {
                            st.host_grant = None;
                            st.host_wait = None;
                            self.clear_host_offer();
                            return;
                        }
                        if st.incoming_trust && crate::store::allow_verified_device(&grant.device, grant.permissions, key, None).is_err() {
                            st.toast("保存白名单失败，仅允许本次连接");
                        }
                        self.start_verified_host(st, conn, codec);
                    } else {
                        self.start_host_conn(st, conn, codec);
                    }
                } else { self.clear_host_offer(); }
                return;
            }
        }
        let reason = st.answer_reason.clone();
        if !accept && self.host_session == Some(session) { self.clear_host_offer(); }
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
            if self.signal_attempt.as_ref().is_some_and(|a| a.route == Some(st.pending_session)) { return; }
            let awaiting_approval = self.expected_reply == Some((st.pending_session, Kind::AnswerBack));
            let timeout = if awaiting_approval { SIGNAL_CONSENT_TIMEOUT + Duration::from_secs(10) } else { Duration::from_secs(18) };
            if started.elapsed() > timeout {
                if self.retry_default_relay(st) { return; }
                self.clear_dial(st);
                self.connection_failed(st, if awaiting_approval { "等待对方批准超时" } else { "连接超时，请确认对方在线" }.into());
                return;
            }
            // 中继阶段等久一点，其余给个提示
            let _ = (peer, stage);
            if let Some(ctx) = None::<&egui::Context> {
                let _ = ctx;
            }
        }
    }

    /* ---------------- 终端与转发 ---------------- */

    /// 当前会话还能用终端/转发吗（只有"我在看别人"时才能用）
    pub fn can_use_tools(&self) -> bool {
        matches!(self.active, Some(Active::Viewing { .. }))
    }

    /// 开一个远程终端。已经在开就直接复用
    pub fn open_terminal(&mut self, st: &mut State) {
        if !self.can_use_tools() {
            st.toast("要连上对方才能打开终端");
            return;
        }
        if self.term.is_some() {
            st.term_open = true;
            return;
        }
        let out = match self.active.as_ref() {
            Some(Active::Viewing { viewer, .. }) => viewer.outbox(),
            _ => return,
        };
        if let Some(Active::Viewing { viewer, .. }) = &self.active {
            match viewer.host_permissions() {
                Some(p) if p.terminal => {},
                Some(_) => { st.toast("对端未授予终端权限"); return; }
                None => { st.toast("对端尚未通告权限，旧版主机需升级后使用加密终端"); return; }
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        // 80x24 是任何终端都认的保守尺寸，真要更大由窗口自己 resize
        let client = crate::net::remote_tools::TermClient::open(out, 80, 24, tx);
        self.term = Some(client);
        self.term_rx = Some(rx);
        st.term_open = true;
        st.term_live = false;
        st.term_state = "正在等对端起终端…".into();
        st.term_port = 0;
    }

    /// 关掉终端（只关本机这一头，对端会收到 Close）
    pub fn close_terminal(&mut self, st: &mut State) {
        if let (Some(t), Some(Active::Viewing { viewer, .. })) = (self.term.as_ref(), self.active.as_ref()) {
            t.close(&viewer.outbox());
        }
        self.term = None;
        self.term_rx = None;
        st.term_open = false;
        st.term_live = false;
        st.term_port = 0;
        st.term_state.clear();
    }

    /// 新建一条端口转发。失败原因直接回给界面
    pub fn add_forward(&mut self, st: &mut State, target: &str, local: &str) {
        if !self.can_use_tools() {
            st.fwd_msg = Some(("要连上对方才能建转发".into(), false));
            return;
        }
        if let Some(Active::Viewing { viewer, .. }) = &self.active {
            match viewer.host_permissions() {
                Some(p) if p.port_forward => {},
                Some(_) => { st.fwd_msg = Some(("对端未授予端口转发权限".into(), false)); return; }
                None => { st.fwd_msg = Some(("对端尚未通告权限，旧版主机需升级后使用加密转发".into(), false)); return; }
            }
        }
        let target = target.trim();
        // 只收 "host:port"，host 必须能解析成 IP
        let (host, port) = match target.rsplit_once(':') {
            Some((h, p)) => match p.trim().parse::<u16>() {
                Ok(p) if p > 0 => (h.trim().to_string(), p),
                _ => {
                    st.fwd_msg = Some(("端口要写 1–65535 之间的数字".into(), false));
                    return;
                }
            },
            None => {
                st.fwd_msg = Some(("格式是 主机:端口，例如 10.0.0.5:3306".into(), false));
                return;
            }
        };
        if host.is_empty() {
            st.fwd_msg = Some(("主机不能为空".into(), false));
            return;
        }
        if host.parse::<std::net::IpAddr>().is_err() {
            // 不收域名：转发的上游由对端解析，写域名等于让对端帮你做 DNS 探测
            st.fwd_msg = Some(("主机请写 IP 地址，不支持域名".into(), false));
            return;
        }
        let bind_port = if local.trim().is_empty() {
            0
        } else {
            match local.trim().parse::<u16>() {
                Ok(p) => p,
                Err(_) => {
                    st.fwd_msg = Some(("本地端口要写数字，留空则自动分配".into(), false));
                    return;
                }
            }
        };
        // 通道号从 1000 起，避开会话内部可能用到的小号
        let base = 1000 + (self.forwards.len() as u32) * 32;
        let out = match self.active.as_ref() {
            Some(Active::Viewing { viewer, .. }) => viewer.outbox(),
            _ => return,
        };
        let (tx, _rx) = std::sync::mpsc::channel();
        match crate::net::remote_tools::Forward::start(out, base, bind_port, &host, port, tx) {
            Ok(f) => {
                st.fwd_msg = Some((format!("本机 127.0.0.1:{} 已打通", f.local_port), true));
                self.sync_forwards(st);
                self.forwards.push(f);
                self.sync_forwards(st);
            }
            Err(e) => st.fwd_msg = Some((e, false)),
        }
    }

    pub fn remove_forward(&mut self, st: &mut State, ch: u32) {
        if let Some(pos) = self.forwards.iter().position(|f| f.base == ch) {
            let f = self.forwards.remove(pos);
            if let Some(Active::Viewing { viewer, .. }) = self.active.as_ref() {
                f.close(&viewer.outbox());
            }
        }
        self.sync_forwards(st);
    }

    /// 把内部列表刷到界面用的行上（每帧调一次，连接数会变）
    fn sync_forwards(&mut self, st: &mut State) {
        st.forwards = self
            .forwards
            .iter()
            .map(|f| crate::app::FwdRow {
                ch: f.base,
                local_port: f.local_port,
                remote: f.remote.clone(),
                conns: f.conn_count(),
            })
            .collect();
    }

    /// 主控端收到终端 / 转发报文
    pub fn on_terminal(&self, msg: TerminalMsg) {
        match msg {
            TerminalMsg::Output { bytes } => {
                if let Some(t) = self.term.as_ref() {
                    t.on_output(&bytes);
                }
            }
            _ => {}
        }
    }

    pub fn on_tunnel(&mut self, msg: TunnelMsg) {
        match msg {
            TunnelMsg::Data { ch, bytes } => {
                // 通道号落在哪条转发区间就交给谁
                if let Some(f) = self.forwards.iter().find(|f| ch >= f.base && ch < f.base + 32) {
                    f.on_data(ch, &bytes);
                }
            }
            TunnelMsg::Close { ch, .. } => {
                for f in self.forwards.iter() {
                    if ch >= f.base && ch < f.base + 32 {
                        f.on_remote_closed(ch);
                    }
                }
            }
            _ => {}
        }
    }

    /// 每帧处理界面点过的终端/转发动作
    pub fn pump_tools(&mut self, st: &mut State) {
        if st.term_launch {
            st.term_launch = false;
            if st.term_port > 0 {
                match crate::net::remote_tools::TermClient::launch_local(st.term_port) {
                    Ok(()) => st.term_state = format!("已拉起终端，正在连 127.0.0.1:{}", st.term_port),
                    Err(e) => st.term_state = format!("拉不起本地终端：{e}"),
                }
            }
        }
        if st.term_close {
            st.term_close = false;
            self.close_terminal(st);
        }
        if st.fwd_add {
            st.fwd_add = false;
            let t = st.fwd_target_edit.clone();
            let l = st.fwd_local_edit.clone();
            self.add_forward(st, &t, &l);
        }
        if let Some(ch) = st.fwd_remove.take() {
            self.remove_forward(st, ch);
        }

        // 收终端事件
        let mut events = Vec::new();
        if let Some(rx) = self.term_rx.as_ref() {
            while let Ok(e) = rx.try_recv() {
                if events.len() >= 64 {
                    break;
                }
                events.push(e);
            }
        }
        for e in events {
            match e {
                crate::net::remote_tools::TermEvent::LocalReady(port) => {
                    st.term_port = port;
                    st.term_state = format!("本机 127.0.0.1:{port} 已就绪，点「打开终端」");
                }
                crate::net::remote_tools::TermEvent::Opened { ok, reason, shell } => {
                    if ok {
                        st.term_state = format!("对端已起 {shell}");
                    } else {
                        st.term_state = format!("对端拒绝：{reason}");
                    }
                }
                crate::net::remote_tools::TermEvent::Output(_) => {
                    if !st.term_live {
                        st.term_live = true;
                        st.term_state = "终端已连上".into();
                    }
                }
                crate::net::remote_tools::TermEvent::Closed(r) => {
                    st.term_live = false;
                    st.term_state = r;
                }
            }
        }
        self.sync_forwards(st);
    }

    /// 断开当前会话
    pub fn disconnect(&mut self, st: &mut State) {
        if let Some(grant) = st.host_grant.take() { grant.revoked.store(true, Ordering::Release); grant.stop.store(true, Ordering::Release); }
        st.last_pwd.clear();
        self.candidate_wait = None;
        crate::file_transfer::clear_current_outbox();
        match self.active.take() {
            Some(Active::Viewing { mut viewer, stop, .. }) => {
                let _ = viewer.outbox().send_raw(Kind::Bye, &[]);
                viewer.stop();
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            Some(Active::Hosting { host, stop }) => {
                let _ = host.outbox().send_raw(Kind::Bye, &[]);
                // 断开要连会话标志一起停：stop() 本身只收终端与转发
                host.shutdown();
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            None => {}
        }
        // 终端与转发随会话一起结束，不能留到下一个会话里串线
        if let Some(t) = self.term.take() {
            if let Some(Active::Viewing { viewer, .. }) = self.active.as_ref() {
                t.close(&viewer.outbox());
            }
        }
        self.term_rx = None;
        for f in self.forwards.drain(..) {
            if let Some(Active::Viewing { viewer, .. }) = self.active.as_ref() {
                f.close(&viewer.outbox());
            }
        }
        st.term_open = false;
        st.term_live = false;
        st.term_port = 0;
        st.forwards.clear();
        st.session = None;
        st.phase = None;
        st.pending_pwd.clear();
        st.session_retry = None;
        // 清掉被控端标记，避免下一轮角色判断错乱
        self.clear_host_offer();
        st.host_wait = None;
        st.incoming = None;
        st.answer_now = None;
        self.clear_dial(st);
    }
}

/// 老显卡可能只能上传 2048/4096 边长的纹理。只缩放显示副本，保留解码画布与输入坐标。
fn display_image(rgba: &[u8], width: usize, height: usize, limit: usize) -> egui::ColorImage {
    let longest = width.max(height);
    let limit = limit.max(1);
    if longest <= limit {
        return egui::ColorImage::from_rgba_unmultiplied([width, height], rgba);
    }
    let scaled = |n: usize| ((n * limit + longest / 2) / longest).max(1);
    let (w, h) = (scaled(width), scaled(height));
    let columns: Vec<usize> = (0..w).map(|x| ((2 * x + 1) * width / (2 * w)) * 4).collect();
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        let src_y = (2 * y + 1) * height / (2 * h);
        let row = &rgba[src_y * width * 4..(src_y + 1) * width * 4];
        for &x in &columns {
            pixels.push(egui::Color32::from_rgba_unmultiplied(row[x], row[x + 1], row[x + 2], row[x + 3]));
        }
    }
    egui::ColorImage { size: [w, h], pixels }
}

#[cfg(test)]
mod stream_workspace_tests {
    use super::*;
    #[test]
    fn authorized_stream_stays_ready_without_native_video_frames() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let peer = Conn::adopt(listener.accept().unwrap().0, transport::Path::Lan);
        let client = Conn::adopt(client, transport::Path::Lan);
        client.enable_e2ee(&[9; 32], true);
        peer.enable_e2ee(&[9; 32], false);
        let mut net = NetTask::new();
        let mut state = State::default();
        net.open_viewer(&mut state, client, (0,0), CODEC_SUNSHINE, "fixture".into());
        let p = qzoj_proto::permissions::HostPermissions { sunshine_stream:true, ..Default::default() };
        peer.send_raw(Kind::Control, &serialize(&Control::HostPermissions(p))).unwrap();
        let ctx = egui::Context::default();
        let until = Instant::now() + Duration::from_secs(3);
        while !state.session.as_ref().is_some_and(|s| s.has_image) {
            net.pump_session(&mut state, &ctx, false);
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        let Some(Active::Viewing { opened_at, viewer, .. }) = net.active.as_mut() else { panic!() };
        assert!(viewer.is_stream_only() && viewer.snapshot().is_none());
        *opened_at = Instant::now() - Duration::from_secs(90);
        net.pump_session(&mut state, &ctx, true);
        assert!(net.active.is_some());
        net.disconnect(&mut state);
        assert!(net.active.is_none());
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    fn texture_limit_samples_the_whole_remote_canvas_in_both_orientations() {
        let rgba: Vec<u8> = (0..32).flat_map(|n| [n, 0, 0, 255]).collect();
        let wide = display_image(&rgba, 8, 4, 4);
        assert_eq!(wide.size, [4, 2]);
        assert_eq!(wide.pixels[0].r(), 9);
        assert_eq!(wide.pixels[7].r(), 31);
        let tall = display_image(&rgba, 4, 8, 4);
        assert_eq!(tall.size, [2, 4]);
        assert_eq!(tall.pixels[7].r(), 31);
        assert_eq!(display_image(&rgba, 8, 4, 8).pixels[1].r(), 1);
        assert_eq!(display_image(&rgba, 32, 1, 4).size, [4, 1]);
    }
}

#[cfg(test)]
mod registration_tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::mpsc::TryRecvError;

    #[test]
    fn background_tick_rejects_expired_consent_and_releases_accepted_offer() {
        let mut task = NetTask::new();
        let mut state = State::default();
        let ctx = egui::Context::default();
        task.host_session = Some(71);
        state.incoming = Some(IncomingReq { session: 71, from: "fixture".into(), from_name: "fixture".into(),
            platform: "Windows".into(), can_trust: true, at: Instant::now() - CONSENT_TIMEOUT,
            consent_timeout: SIGNAL_CONSENT_TIMEOUT, pwd_ok: true });
        assert!(task.needs_session_tick(&state));
        task.tick(&mut state, &ctx, false);
        assert!(state.incoming.is_none() && task.host_session.is_none() && task.active.is_none());

        task.host_session = Some(72);
        state.host_wait = Some(crate::app::HostWait { peer: "fixture".into(), id: "fixture".into(),
            stage: String::new(), started: Instant::now() - Duration::from_secs(41), failed: None });
        task.tick(&mut state, &ctx, false);
        assert!(state.host_wait.is_none() && task.host_session.is_none() && task.active.is_none());
        assert!(state.status.err.contains("超时"));
    }

    #[test]
    fn pinned_relay_skips_direct_and_rejects_substitution() {
        let mut task = NetTask::new();
        let mut state = State::default();
        state.pending_session = 7;
        state.phase = Some(ConnectPhase::Connecting { peer: "host".into(), stage: String::new(), started: Instant::now() });
        task.expected_reply = Some((7, Kind::AnswerBack));
        task.forced_relay = Some("127.0.0.1:21117".into());
        task.on_answer_back(&mut state, AnswerBack {session:7, accept:true, reason:String::new(), peer_name:"host".into(), peer_platform:Platform::Windows, candidates:Vec::new()});
        assert!(task.candidate_wait.is_none());
        assert_eq!(task.expected_reply, Some((7, Kind::RelayGrant)));
        task.on_relay_grant(&mut state, RelayGrant {session:7, ok:true, as_host:false, relay:"127.0.0.1:31117".into(), token:"test-token".into(), reason:String::new()});
        assert!(matches!(state.phase, Some(ConnectPhase::Failed(_))));
        assert!(task.connect_rx.is_none());
        assert!(!task.route_diagnostics().contains("test-token"));
    }

    #[test]
    fn remembered_relay_waits_for_the_id_direct_attempt() {
        const SESSION: SessionId = 71;
        const PEER: &str = "222222222";
        const PASSWORD: &str = "fixture password";
        const RELAY: &str = "127.0.0.1:21117";
        let timeout = Duration::from_secs(3);
        for reachable in [true, false] {
            let signal_listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = signal_listener.local_addr().unwrap().to_string();
            let registration = std::thread::spawn(move || {
                let mut signal = Conn::adopt(signal_listener.accept().unwrap().0, transport::Path::Unknown);
                assert_eq!(signal.recv_timeout(timeout).unwrap().0, Kind::Hello);
                signal.send(&Msg::HelloAck(HelloAck { ok: true, reason: String::new(), server_time: 0, observed: None })).unwrap();
                signal
            });
            let ctx = egui::Context::default();
            let mut task = NetTask::new();
            task.signal = Some(SignalClient::connect(&nodes::NodeConfig::single(address.clone()),
                Hello { id: "111111111".into(), name: "fixture".into(), platform: Platform::Windows, version: "fixture".into() },
                ctx.clone(), &AtomicBool::new(false), false, false).unwrap());
            let mut signal = registration.join().unwrap();
            let recv_signal = |signal: &mut Conn| {
                let deadline = Instant::now() + timeout;
                loop {
                    let frame = signal.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap();
                    if frame.0 != Kind::Heartbeat { return frame; }
                }
            };
            task.registered_profile = Some(crate::store::official_profile());
            task.diagnostics.relay = RELAY.into();
            task.diagnostics.success(PEER, &address, "中继");
            task.diagnostics.relay.clear();
            let mut state = State::default();
            state.pending_session = SESSION;
            state.pending_peer = (PEER.into(), "host".into());
            state.pending_pwd = PASSWORD.into();
            state.phase = Some(ConnectPhase::Connecting { peer: "host".into(), stage: String::new(), started: Instant::now() });
            task.request_peer(&mut state);
            assert_eq!(recv_signal(&mut signal).0, Kind::Connect);
            // Exercise the real SignalClient route, with an approval from the fixture signaling server.
            signal.send(&Msg::AnswerBack(AnswerBack {
                session: SESSION, accept: true, reason: String::new(), peer_name: "host".into(),
                peer_platform: Platform::Windows, candidates: Vec::new(),
            })).unwrap();
            let deadline = Instant::now() + timeout;
            while task.expected_reply == Some((SESSION, Kind::AnswerBack)) {
                task.pump_signal(&mut state, &ctx);
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            let (kind, payload) = recv_signal(&mut signal);
            assert_eq!(kind, Kind::DataPortQuery);
            assert_eq!(decode::<DataPortQuery>(&payload).unwrap().id, PEER);
            assert!(!task.trying_preferred_relay);
            let listener = reachable.then(|| TcpListener::bind("127.0.0.1:0").unwrap());
            let addr = listener.as_ref().map(|listener| listener.local_addr().unwrap().to_string()).unwrap_or_default();
            signal.send(&Msg::DataPortAck(DataPortAck { id: "111111111".into(), addr })).unwrap();
            let deadline = Instant::now() + timeout;
            while task.connect_rx.is_none() {
                task.pump_signal(&mut state, &ctx);
                task.pump_candidate_wait(&state);
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            if let Some(listener) = listener {
                listener.set_nonblocking(true).unwrap();
                let stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("direct TCP connection did not reach the host: {error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                let mut host = Conn::adopt(stream, transport::Path::Lan);
                crate::net::session::handshake_host(&mut host, Some(SESSION), PASSWORD, (96, 64), timeout).unwrap();
                let (viewer, _, _) = task.connect_rx.as_ref().unwrap().recv_timeout(timeout).unwrap().unwrap();
                assert_eq!(viewer.path, transport::Path::Lan);
                assert_eq!(task.expected_reply, None);
            } else {
                let deadline = Instant::now() + timeout;
                while !task.trying_preferred_relay {
                    task.pump_connect_attempt(&mut state);
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(5));
                }
                let (kind, payload) = recv_signal(&mut signal);
                assert_eq!(kind, Kind::RelayRequest);
                let request = decode::<PinnedRelayRequest>(&payload).unwrap();
                assert_eq!((request.session, request.target.as_str(), request.relay.as_str()), (SESSION, PEER, RELAY));
                task.on_relay_grant(&mut state, RelayGrant { session: SESSION, ok: false, reason: "unavailable".into(),
                    relay: String::new(), token: String::new(), as_host: false });
                let (kind, payload) = recv_signal(&mut signal);
                assert_eq!(kind, Kind::RelayRequest);
                assert!(decode::<PinnedRelayRequest>(&payload).is_err());
                assert_eq!(decode::<RelayRequest>(&payload).unwrap().target, PEER);
            }
        }
    }

    #[test]
    fn expired_or_revoked_restore_window_clears_approval() {
        for revoke in [false, true] {
            let mut task = NetTask::new();
            let mut st = State::default();
            task.host_session = Some(71);
            task.resume_until = Some(if revoke { Instant::now() + Duration::from_secs(10) } else { Instant::now() });
            st.host_wait = Some(crate::app::HostWait {peer:"host".into(),id:"host".into(),stage:String::new(),started:Instant::now(),failed:None});
            st.host_grant = Some(HostGrant {session:71, device:"host".into(), permissions:Default::default(), stop: Arc::new(AtomicBool::new(false)), issued:Instant::now(), revoked:AtomicBool::new(false)});
            if revoke { st.host_grant.as_ref().unwrap().revoke_device("host"); }
            task.tick(&mut st, &egui::Context::default(), false);
            assert!(st.host_grant.is_none() && task.host_session.is_none() && task.resume_until.is_none());
        }
    }

    #[test]
    fn answer_schedules_candidate_lookup_and_cancel_discards_it() {
        let mut task = NetTask::new();
        let mut state = State::default();
        state.pending_session = 71;
        state.phase = Some(ConnectPhase::Connecting { peer: "fixture".into(), stage: String::new(), started: Instant::now() });
        task.expected_reply = Some((71, Kind::AnswerBack));
        let answer = AnswerBack {
            session: 71, accept: true, reason: String::new(), peer_name: "fixture".into(),
            peer_platform: Platform::current(), candidates: Vec::new(),
        };
        task.on_answer_back(&mut state, answer);
        assert!(task.candidate_wait.is_some());
        assert!(task.connect_rx.is_none());
        state.phase = None;
        task.pump_candidate_wait(&state);
        assert!(task.candidate_wait.is_none());
        assert!(task.connect_rx.is_none());
    }

    #[test]
    fn retry_discards_superseded_worker_and_late_signalling() {
        let mut task = NetTask::new();
        let mut state = State::default();
        state.pending_session = 42;
        task.expected_reply = Some((42, Kind::AnswerBack));
        let (late, abandoned) = std::sync::mpsc::channel();
        task.connect_rx = Some(abandoned);
        task.begin_connect(&mut state, "127.0.0.1:1", "new peer", "abcd2345".into(), &egui::Context::default());
        assert!(late.send(Err("old worker".into())).is_err());
        task.on_answer_back(&mut state, AnswerBack { session: 42, accept: false,
            peer_name: String::new(), reason: "old rejection".into(), peer_platform: Platform::Android, candidates: vec![] });
        assert!(matches!(state.phase, Some(ConnectPhase::Connecting { .. })));
        assert_eq!(state.pending_pwd, "abcd2345");
        task.disconnect(&mut state);
        assert!(task.connect_rx.is_none());
        assert!(task.expected_reply.is_none());
    }

    #[test]
    fn pending_registration_returns_before_ack_and_closes_when_superseded() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let hello = Hello {
            id: "local-test".into(), name: "test".into(), platform: Platform::current(),
            version: "test".into(),
        };
        let attempt = SignalAttempt::start(
            nodes::NodeConfig::single(listener.local_addr().unwrap().to_string()), false, true, hello, egui::Context::default(), None,
        ).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut byte = [0];
        peer.read_exact(&mut byte).unwrap();
        assert!(matches!(attempt.result.try_recv(), Err(TryRecvError::Empty)));
        drop(attempt);
        // Drains the rest of Hello. EOF proves the cancelled worker closed its socket.
        peer.read_to_end(&mut Vec::new()).unwrap();
    }
}

fn viewer_alive(v: &Viewer) -> bool {
    // 旧实现里 `frames > 0` 是"或"的第一项：只要收到过一帧，就永远判定存活。
    // 结果是对方断开后画面定格、界面一直显示连接中，用户只能自己点断开。
    // 存活的唯一判据是后台线程还在跑（stop 未被置位）。
    !v.expired()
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
    pub can_trust: bool,
    pub at: Instant,
    consent_timeout: Duration,
    /// 对方填的密码对不对（被控端在弹框前就核对）
    pub pwd_ok: bool,
}

impl IncomingReq {
    pub fn remaining(&self) -> Duration {
        self.consent_timeout.saturating_sub(self.at.elapsed())
    }
}

#[cfg(test)]
mod permission_tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    fn pair() -> (Conn, Conn) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let server = listener.accept().unwrap().0;
        (Conn::adopt(client, transport::Path::Lan), Conn::adopt(server, transport::Path::Lan))
    }

    fn spin_until(mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            if done() { return; }
            assert!(Instant::now() < deadline, "loopback condition timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn isolated_test(name: &str) -> bool {
        const CHILD: &str = "QZ_LOOPBACK_CONSENT_TEST";
        if std::env::var_os(CHILD).is_some() { return true; }
        let data = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name]).env(CHILD, "1")
            .env("LOCALAPPDATA", data.path()).env("XDG_DATA_HOME", data.path()).env("HOME", data.path())
            .status().unwrap();
        assert!(status.success());
        false
    }

    #[test]
    fn password_modes_persist_and_disable_credentials_before_approval() {
        use crate::store::PasswordMode;
        if !isolated_test("net_task::permission_tests::password_modes_persist_and_disable_credentials_before_approval") { return; }
        let ctx = egui::Context::default();
        let mut st = State::default();
        assert_eq!(st.password_mode(), Some(PasswordMode::OneTime));
        assert!(st.set_password_mode(PasswordMode::Custom).is_err());
        crate::store::set_fixed_pwd("fixture password").unwrap();
        st = State::default();
        assert_eq!(st.password_mode(), Some(PasswordMode::Mixed));
        let mut host = NetTask::new();
        let offer = |pwd| Incoming {
            session: new_session_id(), from: "fixture".into(), from_name: "loopback".into(),
            from_platform: Platform::current(), ask_confirm: false, peer_public: None, pwd,
        };

        st.set_password_mode(PasswordMode::OneTime).unwrap();
        assert_eq!(State::default().password_mode(), Some(PasswordMode::OneTime));
        assert!(host.receive_signal_offer(&mut st, offer("fixture password".into()), &ctx).is_some());
        assert!(host.pending_signal_auth.is_none());
        let temporary = st.quick_code.clone();
        assert!(host.receive_signal_offer(&mut st, offer(temporary), &ctx).is_none());
        assert!(st.incoming.is_some() && st.host_grant.is_none() && st.answer_now.is_none());
        st.set_password_mode(PasswordMode::Custom).unwrap();
        pending_accept(&mut st, true);
        host.pump_answer(&mut st);
        assert!(st.host_grant.is_none() && st.host_wait.is_none() && host.active.is_none());

        assert_eq!(State::default().password_mode(), Some(PasswordMode::Custom));
        let temporary = st.pwd.clone();
        assert!(!temporary_matches(&st, &temporary));
        assert!(host.receive_signal_offer(&mut st, offer("fixture password".into()), &ctx).is_none());
        st.set_password_mode(PasswordMode::OneTime).unwrap();
        spin_until(|| host.finish_signal_auth(&mut st, &ctx).is_some());
        assert!(st.incoming.is_none() && st.host_grant.is_none());

        st.set_password_mode(PasswordMode::Mixed).unwrap();
        assert_eq!(State::default().password_mode(), Some(PasswordMode::Mixed));
        assert!(temporary_matches(&st, &st.pwd));
        assert!(host.receive_signal_offer(&mut st, offer("fixture password".into()), &ctx).is_none());
        spin_until(|| {
            assert!(host.finish_signal_auth(&mut st, &ctx).is_none());
            st.incoming.is_some()
        });
        assert!(st.host_grant.is_none() && st.answer_now.is_none() && host.active.is_none());
    }

    #[test]
    fn password_mode_custom_refuses_lan_with_specific_reason() {
        use crate::store::PasswordMode;
        if !isolated_test("net_task::permission_tests::password_mode_custom_refuses_lan_with_specific_reason") { return; }
        let mut host = NetTask::new();
        let mut viewer = NetTask::new();
        let mut host_state = State { password_mode: Ok(Some(PasswordMode::Custom)), ..State::default() };
        let mut viewer_state = State::default();
        host.listener = Some(transport::Listener::bind(0).unwrap());
        let addr = format!("127.0.0.1:{}", host.listener.as_ref().unwrap().port);
        for code in [host_state.pwd.clone(), host_state.quick_code.clone()] {
            viewer.begin_lan_connect(&mut viewer_state, &addr, "loopback", code);
            spin_until(|| {
                host.pump_listener(&mut host_state);
                host.pump_host_handshake(&mut host_state);
                viewer.pump_connect_attempt(&mut viewer_state);
                matches!(viewer_state.phase, Some(ConnectPhase::Failed(_)))
            });
            let Some(ConnectPhase::Failed(reason)) = &viewer_state.phase else { unreachable!() };
            assert!(reason.contains(LAN_TEMPORARY_DISABLED), "{reason}");
            assert!(host_state.incoming.is_none() && host_state.host_grant.is_none() && host.active.is_none());
        }
    }

    #[test]
    #[cfg(windows)]
    fn loopback_lan_both_codes_require_approval_before_streaming() {
        if !isolated_test("net_task::permission_tests::loopback_lan_both_codes_require_approval_before_streaming") { return; }
        let ctx = egui::Context::default();
        crate::store::set_fixed_pwd("fixed234").unwrap();
        for (short, once) in [(false, false), (true, false), (false, true)] {
            let mut host = NetTask::new();
            let mut viewer = NetTask::new();
            let mut host_state = State::default();
            let mut viewer_state = State::default();
            host.listener = Some(transport::Listener::bind(0).unwrap());
            let addr = format!("127.0.0.1:{}", host.listener.as_ref().unwrap().port);
            host_state.pwd = "abcd2345".into();
            host_state.quick_code = "WXYZ-6789".into();
            if once {
                host_state.set_password_mode(crate::store::PasswordMode::Custom).unwrap();
                assert!(!temporary_matches(&host_state, &host_state.pwd));
            }
            let (password, short_code) = (host_state.pwd.clone(), host_state.quick_code.clone());
            for invalid in ["fixed234", "badc2345"] {
                viewer.begin_connect(&mut viewer_state, &addr, "loopback", invalid.into(), &ctx);
                spin_until(|| {
                    host.pump_listener(&mut host_state);
                    host.pump_host_handshake(&mut host_state);
                    viewer.pump_connect_attempt(&mut viewer_state);
                    matches!(viewer_state.phase, Some(ConnectPhase::Failed(_)))
                });
                assert!(host_state.incoming.is_none());
                assert!(host.active.is_none());
                assert_eq!(host_state.pwd, password);
                assert_eq!(host_state.quick_code, short_code);
            }

            let input = if short { "wxyz-6789".into() } else { password.to_ascii_uppercase() };
            viewer.begin_connect(&mut viewer_state, &addr, "loopback", input, &ctx);
            spin_until(|| {
                host.pump_listener(&mut host_state);
                host.pump_host_handshake(&mut host_state);
                viewer.pump_connect_attempt(&mut viewer_state);
                host_state.incoming.is_some() && viewer.active.is_some()
            });
            assert_ne!(host_state.pwd, password);
            assert_ne!(host_state.quick_code, short_code);
            assert!(host.active.is_none() && host_state.host_grant.is_none());
            let Some(Active::Viewing { viewer: pending, .. }) = &viewer.active else { panic!("viewer should await approval") };
            assert!(pending.host_permissions().is_none());
            assert_eq!(pending.stats().frames, 0);
            host_state.incoming_permissions.clipboard = true;
            host_state.incoming_permissions.sunshine_stream = true;
            let approved = host_state.incoming_permissions;
            pending_accept(&mut host_state, true);
            host.pump_answer(&mut host_state);
            let Some(Active::Hosting { host: approved_host, .. }) = &host.active else { panic!("approved host should start") };
            spin_until(|| pending.host_permissions() == Some(approved));
            assert!(pending.is_stream_only());
            assert_eq!(pending.stats().frames, 0);
            assert_eq!(approved_host.screen, (0, 0));
            viewer.pump_session(&mut viewer_state, &ctx, false);
            assert!(viewer_state.session.as_ref().is_some_and(|s| s.has_image));
            viewer.disconnect(&mut viewer_state);
            host.disconnect(&mut host_state);
        }
    }

    #[test]
    #[cfg(windows)]
    fn loopback_signal_fixed_then_one_time_use_the_normal_manual_gate() {
        if !isolated_test("net_task::permission_tests::loopback_signal_fixed_then_one_time_use_the_normal_manual_gate") { return; }
        let ctx = egui::Context::default();
        crate::store::set_fixed_pwd("a custom fixed password").unwrap();
        let seed = [2; 32];
        let proof = qzoj_proto::crypto::sign_device_challenge(&seed, &[3; 32]);
        let pinned = qzoj_proto::crypto::verified_device_key(&[3; 32], proof).unwrap();
        for fixed in [false, true] {
            let mut st = State::default();
            let mut host = NetTask::new();
            host.listener = Some(transport::Listener::bind(0).unwrap());
            let addr = format!("127.0.0.1:{}", host.listener.as_ref().unwrap().port);
            let session = new_session_id();
            let from = if fixed { "123456789" } else { "987654321" };
            if fixed { crate::store::save_verified_device(from, Default::default(), pinned).unwrap(); }
            let password = if fixed { "a custom fixed password".into() } else { st.quick_code.clone() };
            let original_pwd = st.pwd.clone();
            let incoming = |pwd| Incoming { session, from: from.into(), from_name: "loopback".into(),
                from_platform: Platform::Windows, ask_confirm: false, peer_public: None, pwd };
            assert!(host.receive_signal_offer(&mut st, incoming("wrong".into()), &ctx).is_none());
            let mut denial = None;
            spin_until(|| {
                denial = host.finish_signal_auth(&mut st, &ctx);
                denial.is_some()
            });
            assert!(!denial.unwrap().pwd_ok);
            assert!(st.incoming.is_none());
            assert!(host.receive_signal_offer(&mut st, incoming(password.clone()), &ctx).is_none());
            spin_until(|| {
                assert!(host.finish_signal_auth(&mut st, &ctx).is_none());
                st.incoming.is_some()
            });
            assert!(st.incoming.is_some() && st.answer_now.is_none() && st.host_grant.is_none());
            assert_eq!(st.pwd == original_pwd, fixed);
            st.incoming_permissions.sunshine_stream = true;
            st.incoming_permissions.clipboard = true;
            let approved = st.incoming_permissions;
            pending_accept(&mut st, true);
            host.pump_answer(&mut st);
            assert!(host.active.is_none());
            let target = st.id.clone();
            let dial = std::thread::spawn(move || {
                let stream = TcpStream::connect(addr).unwrap();
                let mut conn = Conn::adopt(stream, transport::Path::Lan);
                crate::net::session::handshake_viewer(&mut conn, session, &password, "loopback", CODEC_SUNSHINE, Duration::from_secs(3)).unwrap();
                if fixed {
                    let (Kind::Control, bytes) = conn.recv_timeout(Duration::from_secs(3)).unwrap() else { panic!("missing device challenge") };
                    let Control::DeviceChallenge(challenge) = decode(&bytes).unwrap() else { panic!("expected device challenge") };
                    let bound = qzoj_proto::crypto::bound_device_challenge(&challenge, &target, session);
                    conn.send_raw(Kind::Control, &serialize(&qzoj_proto::crypto::sign_device_challenge(&seed, &bound))).unwrap();
                }
                conn
            });
            spin_until(|| {
                host.pump_listener(&mut st);
                host.pump_host_handshake(&mut st);
                host.pump_device_proof(&mut st);
                host.active.is_some()
            });
            let conn = dial.join().unwrap();
            let (Kind::Control, bytes) = conn.recv_timeout(Duration::from_secs(3)).unwrap() else { panic!("missing permissions") };
            let Control::HostPermissions(received) = decode(&bytes).unwrap() else { panic!("expected approved permissions") };
            assert_eq!(received, approved);
            host.disconnect(&mut st);
        }
    }

    #[test]
    fn authentication_attempts_bound_per_source_and_total_and_expire() {
        let now = Instant::now();
        let mut attempts = AuthAttempts(VecDeque::new());
        for _ in 0..AUTH_PER_SOURCE { assert!(attempts.allow(1, now)); }
        assert!(!attempts.allow(1, now));
        for source in 2..=(AUTH_TOTAL - AUTH_PER_SOURCE + 1) { assert!(attempts.allow(source, now)); }
        assert!(!attempts.allow(100, now));
        assert!(attempts.allow(1, now + AUTH_WINDOW));
        assert!(attempts.allow(100, now + AUTH_WINDOW));
    }

    #[test]
    fn permission_gate_lan_consent_refusal_and_timeout_close_real_connection() {
        for expired in [false, true] {
            let (mut viewer, host) = pair();
            let mut st = State::default();
            let mut net = NetTask::new();
            let session = 9031;
            net.host_session = Some(session);
            net.host_peer = Some(("fixture".into(), "test viewer".into()));
            net.lan_consent = Some((host, CODEC_JPEG));
            st.incoming = Some(IncomingReq { session, from: "fixture".into(), from_name: "test viewer".into(),
                platform: "LAN".into(), can_trust: false, at: if expired { Instant::now() - CONSENT_TIMEOUT } else { Instant::now() },
                consent_timeout: CONSENT_TIMEOUT, pwd_ok: true });
            pending_accept(&mut st, expired);
            net.pump_answer(&mut st);
            assert!(net.active.is_none() && st.host_grant.is_none() && net.lan_consent.is_none());
            let deadline = Instant::now() + Duration::from_secs(3);
            while viewer.alive() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
            assert!(!viewer.alive());
            assert!(viewer.try_recv().is_none());
        }
    }

    #[cfg(windows)]
    #[test]
    fn same_account_consent_needs_matching_active_session_and_device_key() {
        if !isolated_test("net_task::permission_tests::same_account_consent_needs_matching_active_session_and_device_key") { return; }
        let ctx = egui::Context::default();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("test-host-ready"), true));
        let mut st = State::default();
        st.account.fixture_identity("owner");
        let scope = account_scope(&st).unwrap();
        let id = "876543210";
        let seed = [34;32];
        let pinned = qzoj_proto::crypto::verified_device_key(&[3;32], qzoj_proto::crypto::sign_device_challenge(&seed,&[3;32])).unwrap();
        let approved = qzoj_proto::permissions::HostPermissions { sunshine_stream: true, ..Default::default() };
        for case in ["first", "return", "signed-out", "other", "wrong-key", "changed-during-proof"] {
            let mut net = NetTask::new();
            let sid = new_session_id();
            let incoming = Incoming {session:sid, from:id.into(), from_name:"phone".into(), from_platform:Platform::Windows, ask_confirm:true, peer_public:None, pwd:st.quick_code.clone()};
            let account = match case {
                "signed-out" => None,
                "other" => Some(("other".into(),pinned)),
                "wrong-key" => Some((scope.clone(),[2;32])),
                _ => Some((scope.clone(),pinned)),
            };
            net.present_checked_offer(&mut st,incoming,OfferCredential::Temporary,&ctx,account);
            if case == "first" {
                assert!(st.incoming.is_some() && st.incoming_trust && st.answer_now.is_none());
                st.incoming_permissions=approved;
                pending_accept(&mut st,true);
            } else if matches!(case,"return"|"changed-during-proof") {
                assert!(net.automatic_approval && st.incoming.is_none());
            } else {
                assert!(st.incoming.is_some() && !net.automatic_approval);
                net.disconnect(&mut st);
                continue;
            }
            net.pump_answer(&mut st);
            let (peer,host)=pair();
            let key=qzoj_proto::crypto::random_secret();
            peer.enable_e2ee(&key,true); host.enable_e2ee(&key,false);
            net.start_host_conn(&mut st,host,CODEC_SUNSHINE);
            let (_,body)=peer.recv_timeout(Duration::from_secs(3)).unwrap();
            let Control::DeviceChallenge(nonce)=decode(&body).unwrap() else {panic!()};
            let bound=qzoj_proto::crypto::bound_device_challenge(&nonce,&st.id,sid);
            if case=="changed-during-proof" {st.account.fixture_identity("other");}
            peer.send_raw(Kind::Control,&serialize(&qzoj_proto::crypto::sign_device_challenge(&seed,&bound))).unwrap();
            spin_until(|| {net.pump_device_proof(&mut st);net.device_proof.is_none()});
            assert_eq!(net.active.is_some(),case!="changed-during-proof");
            assert_eq!(crate::store::automatic_grant(id),None);
            assert_eq!(crate::store::scoped_grant(id,Some(&scope)),Some((approved,pinned)));
            net.disconnect(&mut st);
        }
    }

    #[test]
    fn lan_whitelist_tracks_key_and_revocation_even_at_same_address() {
        if !isolated_test("net_task::permission_tests::lan_whitelist_tracks_key_and_revocation_even_at_same_address") { return; }
        let ctx = egui::Context::default();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("test-host-ready"), true));
        crate::store::set_fixed_pwd("fixture password").unwrap();
        let mut st = State::default();
        st.set_password_mode(crate::store::PasswordMode::Custom).unwrap();
        let mut net = NetTask::new();
        net.listener = Some(transport::Listener::bind(0).unwrap());
        let addr = format!("127.0.0.1:{}", net.listener.as_ref().unwrap().port);
        let mut saved_id = String::new();
        for (scenario, seed) in [("first", [37; 32]), ("other", [39;32]), ("repeat", [37;32]), ("revoked", [37;32])] {
            let pwd = st.pwd.clone();
            let target = addr.clone();
            let sid = new_session_id();
            let peer = std::thread::spawn(move || {
                let stream = TcpStream::connect(&target).unwrap();
                let mut conn = Conn::adopt(stream, transport::Path::Lan);
                crate::net::session::handshake_viewer(&mut conn, sid, &pwd, "fixture", CODEC_SUNSHINE, Duration::from_secs(3)).unwrap();
                let (kind, body) = conn.recv_timeout(Duration::from_secs(3)).unwrap();
                assert_eq!(kind, Kind::Control);
                let Control::DeviceChallenge(nonce) = decode(&body).unwrap() else { panic!("missing challenge") };
                let context = qzoj_proto::lan_auth::device_context(conn.peer.parse().unwrap());
                let bound = qzoj_proto::crypto::bound_device_challenge(&nonce, &context, sid);
                conn.send_raw(Kind::Control, &serialize(&qzoj_proto::crypto::sign_device_challenge(&seed, &bound))).unwrap();
                conn
            });
            spin_until(|| { net.pump_listener(&mut st); net.pump_host_handshake(&mut st); st.incoming.is_some() });
            let req = st.incoming.as_ref().unwrap();
            assert!(req.can_trust);
            if scenario == "first" { saved_id = req.from.clone(); }
            if scenario == "other" { assert_ne!(req.from, saved_id); }
            if scenario == "revoked" { crate::store::set_trust(&saved_id,None).unwrap(); }
            assert!(net.active.is_none());
            net.maybe_approve_lan(&mut st, &ctx);
            match scenario {
                "first" => {
                    assert!(st.answer_now.is_none());
                    st.incoming_permissions.sunshine_stream = true;
                    st.incoming_trust = true;
                    pending_accept(&mut st,true);
                }
                "repeat" => assert!(st.answer_now.is_some() && st.incoming.is_none()),
                _ => assert!(st.answer_now.is_none() && st.incoming.is_some()),
            }
            net.pump_answer(&mut st);
            assert_eq!(net.active.is_some(), matches!(scenario, "first" | "repeat"));
            let _peer = peer.join().unwrap();
            net.disconnect(&mut st);
        }
    }

    #[test]
    fn whitelist_requires_new_signature_and_honors_revocation() {
        if !isolated_test("net_task::permission_tests::whitelist_requires_new_signature_and_honors_revocation") { return; }
        let ctx = egui::Context::default();
        let id = "987654321";
        let approved = qzoj_proto::permissions::HostPermissions { sunshine_stream: true, ..Default::default() };
        let seed = [14; 32];
        let pinned = qzoj_proto::crypto::verified_device_key(&[3; 32], qzoj_proto::crypto::sign_device_challenge(&seed, &[3; 32])).unwrap();
        let mut st = State::default();
        st.lock_guide = false;
        let mut net = NetTask::new();
        for scenario in ["save", "valid", "wrong", "revoked", "manual"] {
            let session = new_session_id();
            let pwd = st.quick_code.clone();
            let inc = Incoming { session, from: id.into(), from_name: "viewer".into(),
                from_platform: Platform::Windows, ask_confirm: true, peer_public: None, pwd };
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("test-host-ready"), true));
            assert!(net.receive_signal_offer(&mut st, inc, &ctx).is_none());
            if scenario == "save" || scenario == "manual" {
                assert!(st.incoming.is_some() && st.answer_now.is_none());
                if scenario == "manual" { break; }
                st.incoming_permissions = approved;
                st.incoming_trust = true;
                pending_accept(&mut st, true);
            } else {
                assert!(st.incoming.is_none() && net.automatic_approval);
                assert_eq!(st.incoming_permissions, approved);
            }
            net.pump_answer(&mut st);
            let (peer,host) = pair();
            let key = qzoj_proto::crypto::random_secret();
            peer.enable_e2ee(&key, true);
            host.enable_e2ee(&key, false);
            net.start_host_conn(&mut st, host, CODEC_SUNSHINE);
            assert!(net.active.is_none());
            let (Kind::Control, body) = peer.recv_timeout(Duration::from_secs(3)).unwrap() else { panic!() };
            let Control::DeviceChallenge(nonce) = decode(&body).unwrap() else { panic!() };
            if scenario == "revoked" { crate::store::set_trust(id, None).unwrap(); }
            let challenge = qzoj_proto::crypto::bound_device_challenge(&nonce, &st.id, session);
            let signer = if scenario == "wrong" { [22;32] } else { seed };
            peer.send_raw(Kind::Control, &serialize(&qzoj_proto::crypto::sign_device_challenge(&signer, &challenge))).unwrap();
            spin_until(|| { net.pump_device_proof(&mut st); net.device_proof.is_none() });
            if matches!(scenario, "valid" | "save") {
                assert!(net.active.is_some());
                assert_eq!(crate::store::automatic_grant(id), Some((approved,pinned)));
                let (Kind::Control, body) = peer.recv_timeout(Duration::from_secs(3)).unwrap() else { panic!() };
                assert!(matches!(decode::<Control>(&body), Ok(Control::HostPermissions(p)) if p == approved));
            } else { assert!(net.active.is_none()); }
            net.disconnect(&mut st);
        }
    }

    #[test]
    fn permission_gate_verified_device_requires_fresh_encrypted_challenge() {
        fn challenge_response(seed: [u8; 32], local_target: &str, replay: Option<Control>) -> (Option<[u8; 32]>, Control) {
            let (peer, host) = pair();
            let key = qzoj_proto::crypto::random_secret();
            peer.enable_e2ee(&key, true);
            host.enable_e2ee(&key, false);
            let verifier = std::thread::spawn(move || prove_device(&host, "this host", 88));
            let (kind, body) = peer.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(kind, Kind::Control);
            let Control::DeviceChallenge(challenge) = decode(&body).unwrap() else { panic!("expected challenge") };
            let challenge = qzoj_proto::crypto::bound_device_challenge(&challenge, local_target, 88);
            let proof = replay.unwrap_or_else(|| qzoj_proto::crypto::sign_device_challenge(&seed, &challenge));
            peer.send_raw(Kind::Control, &serialize(&proof)).unwrap();
            (verifier.join().unwrap(), proof)
        }
        let seed = qzoj_proto::crypto::random_secret();
        let (bound, proof) = challenge_response(seed, "this host", None);
        assert!(bound.is_some());
        assert_eq!(challenge_response(seed, "this host", None).0, bound);
        assert_ne!(challenge_response(qzoj_proto::crypto::random_secret(), "this host", None).0, bound);
        assert_eq!(challenge_response(seed, "other host", None).0, None);
        assert_eq!(challenge_response(seed, "this host", Some(proof)).0, None);
    }

    #[test]
    fn permission_gate_revoked_device_cannot_start_host_or_reuse_temporary_secret() {
        let mut st = State::default();
        let code = st.quick_code.clone();
        assert!(temporary_matches(&st, &code));
        rotate_temporary(&mut st);
        assert!(!temporary_matches(&st, &code));
        st.temporary_issued = Instant::now() - TEMPORARY_TTL;
        assert!(!temporary_matches(&st, &st.pwd));
        let mut net = NetTask::new();
        net.host_session = Some(9032);
        net.offer_credential = Some(OfferCredential::Temporary);
        net.host_peer = Some(("fixture".into(), "test viewer".into()));
        st.host_wait = Some(crate::app::HostWait { peer: "test viewer".into(), id: "fixture".into(),
            stage: String::new(), started: Instant::now(), failed: None });
        st.answer_now = Some((9032, true));
        net.pump_answer(&mut st);
        let grant = st.host_grant.as_ref().unwrap();
        grant.revoke_device("a different device");
        assert!(!grant.revoked.load(Ordering::Acquire));
        grant.revoke_device("fixture");
        let (_viewer, host) = pair();
        net.start_host_conn(&mut st, host, CODEC_JPEG);
        assert!(net.active.is_none());
    }
}

fn prove_device(conn: &Conn, host_id: &str, session: SessionId) -> Option<[u8; 32]> {
    let challenge = qzoj_proto::crypto::random_secret();
    conn.send_raw(Kind::Control, &serialize(&Control::DeviceChallenge(challenge))).ok()?;
    let bound_challenge = qzoj_proto::crypto::bound_device_challenge(&challenge, host_id, session);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let (kind, payload) = conn.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()?;
        if kind != Kind::Control || payload.len() > 256 { continue; }
        match decode::<Control>(&payload).ok()? {
            proof @ Control::DeviceProof { .. } => return qzoj_proto::crypto::verified_device_key(&bound_challenge, proof),
            Control::Disconnect => return None,
            _ => {}
        }
    }
    None
}

const TEMPORARY_TTL: Duration = Duration::from_secs(600);

pub fn rotate_temporary(st: &mut State) {
    st.pwd = crate::identity::random_pwd();
    st.quick_code = crate::identity::quick_code();
    st.temporary_issued = Instant::now();
}

pub(crate) use qzoj_proto::lan_auth::lan_code;

fn temporary_matches(st: &State, offered: &str) -> bool {
    st.allows_temporary_password() && st.temporary_issued.elapsed() < TEMPORARY_TTL && !offered.trim().is_empty()
        && (offered.trim().eq_ignore_ascii_case(&st.pwd) || offered.trim().eq_ignore_ascii_case(&st.quick_code))
}

/// 界面上点了「接受 / 拒绝」。这里只记下意图，
/// 真正的报文由 `NetTask::pump_answer` 在下一帧发出。
pub fn pending_accept(st: &mut State, accept: bool) {
    if let Some(req) = st.incoming.take() {
        let expired = req.remaining().is_zero();
        let accept = accept && req.pwd_ok && !expired;
        st.incoming_trust &= accept && req.can_trust;
        st.answer_reason = if expired { "连接请求已超时".into() } else { String::new() };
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
            // 记下等待状态：从现在起到数据通道真正建起来（start_host_conn），
            // 界面要一直显示「谁在接入、走到哪一步了」，不能看着像没事。
            st.host_wait = Some(crate::app::HostWait {
                peer: req.from_name.clone(),
                id: crate::widgets::fmt_id(&req.from),
                stage: "正在建立直连".into(),
                started: Instant::now(),
                failed: None,
            });
            // 有人正在接入，切回首页让等待状态卡可见——
            // 否则用户停在设置/传输页，完全不知道发生了什么。
            st.view = crate::app::View::Home;
        }
    }
}
