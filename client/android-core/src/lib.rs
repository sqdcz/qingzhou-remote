//! 轻舟远程 · Android 核心
//!
//! Kotlin 只做 UI，剩下的都在这里：信令、P2P/中继、审批和 Sunshine 桥接。画面与输入由官方 Moonlight 处理。
//!
//! ## 为什么不是把桌面客户端直接编译成 APK
//!
//! 桌面版是 egui 自绘 + winit 窗口，搬到 Android 要换掉整套输入模型
//! （触摸手势、软键盘、返回键、生命周期），改到最后只剩协议层是共用的，
//! 中间那层（窗口、纹理、输入）要全部重写。与其把桌面代码改得两边都不像，
//! 不如让 UI 用各自平台最顺手的方案：
//!
//! * 桌面：egui（已有，继续用）
//! * Android：Kotlin + Compose
//! * 两边共用：`shared`（协议）+ 这里的信令/传输（同一份代码）
//!
//! ## 线程模型
//!
//! ```text
//!   Kotlin qz-engine 线程 ── 注册、轮询及会话生命周期 (Core 互斥锁)
//!   Kotlin UI 线程 ── 当前 Viewer 快照 ── 会话操作
//!   后台：qz-a-recv 接收主机授权与串流数据
//!   后台：qz-a-ctrl 发送
//!   后台：qz-sig-recv 信令
//! ```
//!
//! `poll()` 里**绝不能阻塞**：它每 16ms 被调一次，一旦卡住界面就掉帧。
//! 所以「直连尝试」这种会阻塞几秒的动作放到独立线程，结果用 channel 回传。

#[path = "../../native/src/net/route_diagnostics.rs"]
mod route_diagnostics;
mod files;
mod moonlight;
mod shortcuts;
mod signal;
mod transport;
mod viewer;

use files::Files;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jbyteArray, jint, jintArray, jlong, jstring};
use jni::JNIEnv;
use qzoj_proto::directory::background::{self as directory, DirectoryRefresh};
use qzoj_proto::*;

use signal::{SignalClient, SignalEvent};
use transport::Conn;
use viewer::{Frame, Viewer};

/* ---------------- 日志 ---------------- */

/// Android 上看不到 stderr，日志必须走 logcat。
/// 第一行 `android_logger::init_once` 在 `JNI_OnLoad` 里做。
pub fn info(msg: &str) {
    log::info!("{msg}");
}
pub fn warn(msg: &str) {
    log::warn!("{msg}");
}

/// 库被加载时初始化日志。名字必须是这个，JVM 会自动找。
#[no_mangle]
pub extern "system" fn JNI_OnLoad(_vm: *mut jni::sys::JavaVM, _res: *mut std::ffi::c_void) -> jint {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("QingzhouRemote"),
    );
    info("Android 核心已加载");
    jni::sys::JNI_VERSION_1_6
}

/* ---------------- 连接状态机 ---------------- */

#[derive(PartialEq)]
enum Phase {
    /// 还没连服务器 / 连上了但空闲
    Idle,
    /// 已发出 Connect，等 AnswerBack
    WaitAnswer,
    /// 正在查询目标所在的信令节点
    Routing,
    /// 后台线程在试直连
    Direct,
    /// 等中继分配
    WaitRelay,
    /// 会话中
    Viewing,
}

/// 直连线程的结果
enum DirectResult {
    Ok(Conn, u8),
    Fail(String),
}

// Reading the current session takes only this short lock. JNI render and session
// callbacks must never wait for registration or a relay handshake in Core::poll.
#[derive(Clone, Default)]
struct CurrentViewer(Arc<Mutex<Option<Arc<Viewer>>>>);

impl CurrentViewer {
    fn get(&self) -> Option<Arc<Viewer>> {
        self.0.lock().unwrap().clone()
    }

    fn take(&self) -> Option<Arc<Viewer>> {
        self.0.lock().unwrap().take()
    }

    fn set(&self, viewer: Viewer) {
        self.0.lock().unwrap().replace(Arc::new(viewer));
    }
}

struct RegistrationAttempt {
    remote_hint: Option<std::net::SocketAddr>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<SignalClient, String>>,
}

impl Drop for RegistrationAttempt {
    fn drop(&mut self) { self.cancel.store(true, Ordering::Release); }
}

struct RouteAttempt {
    cancel: Arc<AtomicBool>,
    waiting_for_current: Option<Instant>,
    pending: Option<nodes::NodeConfig>,
    rx: Option<Receiver<Result<SignalClient, String>>>,
    error: Option<String>,
}

impl Drop for RouteAttempt {
    fn drop(&mut self) { self.cancel.store(true, Ordering::Release); }
}

const OFFICIAL_SERVER: &str = "xn--eprp19h.xn--0iv.gay:21116";

pub struct Core {
    server: String,
    locked_signal: String,
    automatic: bool,
    preferred_backup: Option<nodes::NodeConfig>,
    awaiting_preferred_relay: bool,
    resume_used: bool,
    relay_rx: Option<Receiver<Result<(Conn, u8), String>>>,
    forced_relay: String,
    diagnostics: route_diagnostics::RouteDiagnostics,
    registration_attempt: Option<RegistrationAttempt>,
    route_attempt: Option<RouteAttempt>,
    official_directory: bool,
    directory: Option<DirectoryRefresh>,
    directory_opening: Option<Receiver<Result<Option<DirectoryRefresh>, String>>>,
    device_id: String,
    device_name: String,
    signing_seed: Option<[u8; 32]>,

    signal: Option<SignalClient>,
    /// 局域网发现（只扫描，不广播；手机版目前只做主控端）
    lan: Option<qzoj_proto::lan::Discovery>,
    lan_started: bool,
    viewer: CurrentViewer,
    phase: Phase,
    /// Only an encrypted host grant can mark the channel ready.
    announced_connected: bool,
    pending_path: String,
    viewer_is_direct: bool,
    approval_deadline: Option<Instant>,

    peer_id: String,
    peer_name: String,
    pwd: String,
    session: SessionId,

    direct_rx: Option<Receiver<DirectResult>>,
    /// 当前直连是否来自局域网手动/发现连接（失败时不走中继）
    lan_mode: bool,
    direct_plan: Option<qzoj_proto::endpoint::DirectPlan>,
    deadline: Option<Instant>,

    events: VecDeque<(bool, String)>,
    /// 与 Viewer / 文件模块共享的事件队列（它们也要往里写）
    sink: files::Sink,
    /// 文件传输状态
    files: Arc<Files>,
    public_ip: String,
    last_error: String,
    /// 最近一次统计上报时间，避免每 16ms 都塞一条事件
    last_stats: Instant,
    /// 文件进度上报节流
    last_file_progress: Instant,
    /// 信令断线重连的退避
    retry_at: Option<Instant>,
    fail_count: u32,
    want_online: bool,
}

impl Core {
    fn new() -> Self {
        let sink: files::Sink = Arc::new(std::sync::Mutex::new(Vec::new()));
        let files = Files::new(std::path::PathBuf::from("."), sink.clone());
        Self {
            server: String::new(),
            locked_signal: String::new(),
            automatic: true,
            preferred_backup: None,
            awaiting_preferred_relay: false,
            resume_used: false,
            relay_rx: None,
            forced_relay: String::new(),
            diagnostics: Default::default(),
            registration_attempt: None,
            route_attempt: None,
            official_directory: false,
            directory: None,
            directory_opening: None,
            device_id: String::new(),
            device_name: String::new(),
            signing_seed: None,
            signal: None,
            lan: None,
            lan_started: false,
            viewer: CurrentViewer::default(),
            phase: Phase::Idle,
            announced_connected: false,
            pending_path: String::new(),
            viewer_is_direct: false,
            approval_deadline: None,
            peer_id: String::new(),
            peer_name: String::new(),
            pwd: String::new(),
            session: 0,
            direct_rx: None,
            lan_mode: false,
            direct_plan: None,
            deadline: None,
            events: VecDeque::new(),
            sink,
            files,
            public_ip: String::new(),
            last_error: String::new(),
            last_stats: Instant::now(),
            last_file_progress: Instant::now(),
            retry_at: None,
            fail_count: 0,
            want_online: false,
        }
    }

    fn emit(&mut self, session_event: bool, json: String) {
        // 事件队列有上限：界面偶尔来不及取，也不能无限攒
        if self.events.len() > 200 {
            self.events.pop_front();
        }
        self.events.push_back((session_event, json));
    }

    fn ev(&mut self, t: &str, extra: &str) {
        let j = if extra.is_empty() {
            format!("{{\"t\":\"{t}\"}}")
        } else {
            format!("{{\"t\":\"{t}\",{extra}}}")
        };
        self.emit(matches!(t, "connecting" | "connected" | "failed" | "ended" | "stats" | "clipboard" | "permissions"), j);
    }

    /* ---- 信令 ---- */

    fn node_config(&self) -> Result<nodes::NodeConfig, String> {
        if !self.locked_signal.is_empty() { return nodes::NodeConfig::single(self.locked_signal.clone()).validated(); }
        if self.server.trim_start().starts_with('{') {
            serde_json::from_str::<nodes::NodeConfig>(&self.server).map_err(|e| e.to_string())?.validated()
        } else { nodes::NodeConfig::single(self.server.clone()).validated() }
    }

    fn trusted_directory(&self) -> Option<&DirectoryRefresh> {
        self.directory.as_ref().filter(|_| self.automatic && self.locked_signal.is_empty() && self.forced_relay.is_empty()).filter(|directory| self.official_directory || directory.is_local())
    }

    fn hello(&self) -> Hello {
        Hello { id: self.device_id.clone(), name: self.device_name.clone(), platform: Platform::Android,
            version: env!("CARGO_PKG_VERSION").to_string() }
    }

    fn connect_signal(&mut self) {
        if self.signal.is_some() || self.registration_attempt.is_some() || self.route_attempt.is_some() {
            return;
        }
        self.diagnostics.stage = "信令注册";
        let hello = self.hello();
        let config = self.node_config().map(|cfg| nodes::NodeConfig::single(cfg.nodes[0].clone()));
        self.diagnostics.signal = config.as_ref().ok().and_then(|cfg| cfg.nodes.first()).cloned().unwrap_or_default();
        let probe_relays = self.forced_relay.is_empty();
        let remote_hint = config.as_ref().ok().and_then(|cfg| cfg.nodes[0].parse().ok());
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("qz-a-register".into()).spawn(move || {
            let result = config.and_then(|cfg| SignalClient::connect(&cfg, hello, &token, probe_relays));
            let _ = tx.send(result);
        });
        self.registration_attempt = Some(RegistrationAttempt { remote_hint, cancel, rx });
    }

    fn report_offline(&mut self, reason: &str) {
        self.diagnostics.failed();
        self.fail_count = self.fail_count.saturating_add(1);
        let secs = (6u64 << (self.fail_count.min(4) - 1)).min(60);
        self.retry_at = Some(Instant::now() + Duration::from_secs(secs));
        self.ev("offline", &format!("\"reason\":{},\"retry\":{secs}", jstr(reason)));
    }

    fn install_signal(&mut self, signal: SignalClient) {
        self.ev("online", &format!("\"server\":{}", jstr(&signal.addr)));
        self.signal = Some(signal);
        self.fail_count = 0;
        self.retry_at = None;
    }

    fn pump_registration(&mut self) {
        let Some(attempt) = self.registration_attempt.as_ref() else { return };
        let result = match attempt.rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("信令线程已退出".into()),
        };
        self.registration_attempt = None;
        match result {
            Ok(signal) => {
                if let Some(route) = &mut self.route_attempt {
                    signal.send(Msg::Query(Query { id: self.peer_id.clone() }));
                    route.waiting_for_current = Some(Instant::now() + Duration::from_secs(3));
                }
                self.install_signal(signal);
            }
            Err(reason) => {
                if let Some(route) = &mut self.route_attempt {
                    route.waiting_for_current = None;
                    route.error = Some(reason.clone());
                }
                self.report_offline(&reason);
            }
        }
    }

    fn drop_signal(&mut self) {
        self.registration_attempt = None;
        self.signal = None;
    }

    fn start_route(&mut self, mut config: nodes::NodeConfig) {
        let waiting_for_current = if let Some(signal) = &self.signal {
            config.nodes.retain(|addr| addr != &signal.addr);
            signal.send(Msg::Query(Query { id: self.peer_id.clone() }));
            Some(Instant::now() + Duration::from_secs(3))
        } else if self.registration_attempt.is_some() {
            // 继续使用已开始的默认注册，避免同一 ID 的重复 Hello 踢掉彼此。
            config.nodes.remove(0);
            Some(Instant::now() + Duration::from_secs(8))
        } else {
            None
        };
        self.phase = Phase::Routing;
        self.ev("connecting", &format!("\"stage\":{}", jstr("正在查找对方所在节点")));
        // 串行模式先查当前节点。并行模式立刻查其余候选。
        self.route_attempt = Some(RouteAttempt {
            cancel: Arc::new(AtomicBool::new(false)),
            waiting_for_current,
            pending: Some(config),
            rx: None,
            error: None,
        });
        self.pump_route();
    }

    fn pump_route(&mut self) {
        let Some(mut route) = self.route_attempt.take() else { return };
        if route.waiting_for_current.is_some_and(|deadline| Instant::now() >= deadline) {
            route.waiting_for_current = None;
            // 查询没有请求序号，关闭超时连接，避免旧答复被之后的同一目标误用。
            self.drop_signal();
            self.report_offline("查询对方在线状态超时");
        }
        if route.pending.as_ref().is_some_and(|cfg| cfg.parallel || route.waiting_for_current.is_none()) {
            let current = self.signal.as_ref().map(|signal| signal.remote)
                .or_else(|| self.registration_attempt.as_ref().and_then(|attempt| attempt.remote_hint));
            route.rx = route.pending.take().map(|cfg| SignalClient::search(
                cfg, self.hello(), self.peer_id.clone(), current, route.cancel.clone(), self.forced_relay.is_empty(),
            ));
        }
        if let Some(rx) = &route.rx {
            loop {
                match rx.try_recv() {
                    Ok(Ok(signal)) => {
                        self.registration_attempt = None;
                        self.install_signal(signal);
                        self.request_peer();
                        return;
                    }
                    Ok(Err(reason)) => route.error = Some(reason),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        route.rx = None;
                        break;
                    }
                }
            }
        }
        if route.waiting_for_current.is_none() && route.pending.is_none() && route.rx.is_none() {
            if let Some(backup) = self.preferred_backup.take() { self.drop_signal(); self.start_route(backup); return; }
            self.fail(route.error.as_deref().unwrap_or("对方未在可信信令节点上线"));
        } else {
            self.route_attempt = Some(route);
        }
    }

    /* ---- 连接流程 ---- */

    fn begin_connect(&mut self, peer: &str, pwd: &str) {
        self.reset_attempt();
        self.events.retain(|(session_event, _)| !session_event);
        self.diagnostics.relay.clear();
        self.diagnostics.stage = "查询设备";
        if peer.is_empty() {
            self.fail("请填写对方 ID");
            return;
        }
        if qzoj_proto::endpoint::parse(peer, None).is_some() {
            if !self.locked_signal.is_empty() || !self.forced_relay.is_empty() { self.fail("锁定路线需要设备 ID"); return; }
            self.diagnostics.stage = "局域网握手";
            self.begin_lan_connect(peer, pwd);
            return;
        }
        let mut config = match self.node_config() {
            Ok(cfg) => cfg,
            Err(reason) => { self.fail(&reason); return; }
        };
        if let Some(manifest) = self.trusted_directory().and_then(DirectoryRefresh::cached) {
            let auto_parallel = config.nodes.len() == 1;
            for addr in manifest.signals {
                if config.nodes.len() >= qzoj_proto::directory::MAX_SIGNALS { break; }
                if !config.nodes.contains(&addr) { config.nodes.push(addr); }
            }
            if auto_parallel { config.parallel = config.nodes.len() > 1; }
        }
        let route = config.nodes.len() > 1 || self.signal.is_none();
        self.session = new_session_id();
        self.peer_id = peer.to_string();
        self.peer_name = peer.to_string();
        self.pwd = pwd.to_string();
        self.lan_mode = false;
        if self.automatic && self.locked_signal.is_empty() && self.forced_relay.is_empty() && config.nodes.len() > 1 {
            if let Some((preferred, _)) = self.diagnostics.preferred(peer).filter(|(s, _)| config.nodes.contains(s)) {
                if self.signal.as_ref().map(|s| &s.addr) != Some(&preferred) { self.drop_signal(); }
                config.nodes.retain(|addr| addr != &preferred);
                self.preferred_backup = Some(config);
                self.start_route(nodes::NodeConfig::single(preferred));
                return;
            }
        }
        if route { self.start_route(config); } else { self.request_peer(); }
    }

    fn request_peer(&mut self) {
        self.preferred_backup = None;
        self.diagnostics.stage = "等待授权";
        self.diagnostics.signal = self.signal.as_ref().map(|s| s.addr.clone()).unwrap_or_default();
        self.phase = Phase::WaitAnswer;
        self.deadline = Some(Instant::now() + Duration::from_secs(20));
        self.ev("connecting", &format!("\"stage\":{}", jstr("正在联系对方")));

        if let Some(sig) = self.signal.as_ref() {
            sig.send(Msg::Connect(ConnectReq {
                session: self.session,
                target: self.peer_id.clone(),
                from_name: self.device_name.clone(),
                from_platform: Platform::Android,
                ask_confirm: true,
                pwd: self.pwd.clone(),
            }));
        }
    }

    /// 无信令局域网直连。密码仍在 TCP 数据通道握手里校验。
    fn begin_lan_connect(&mut self, addr: &str, pwd: &str) {
        let addr = addr.trim().to_string();
        if qzoj_proto::endpoint::parse(&addr, None).is_none() {
            self.ev("failed", &format!("\"reason\":{}", jstr("直连地址须填写主机名或 IP 及端口")));
            return;
        }
        let Some(code) = qzoj_proto::lan_auth::lan_code(pwd) else {
            self.fail("局域网直连仅支持一次性密码或协助码。请让对方在首页开启本次局域网协助。");
            return;
        };
        self.session = new_session_id();
        self.peer_id = addr.clone();
        self.peer_name = addr.clone();
        self.pwd = code;
        self.phase = Phase::Direct;
        self.lan_mode = true;
        self.direct_plan = None;
        self.deadline = Some(Instant::now() + Duration::from_secs(10));
        self.ev("connecting", &format!("\"stage\":{}", jstr("正在通过局域网直连")));

        let (tx, rx) = mpsc::channel();
        self.direct_rx = Some(rx);
        let sid = self.session;
        let pwd = self.pwd.clone();
        let me = self.device_name.clone();
        std::thread::Builder::new()
            .name("qz-a-lan".into())
            .spawn(move || {
                let addresses = qzoj_proto::endpoint::resolve_direct(&addr);
                let res = match transport::direct_with_failure(&addresses, sid, &pwd, &me, qzoj_proto::CODEC_SUNSHINE) {
                    Ok((conn, _, codec, _)) => DirectResult::Ok(conn, codec),
                    Err(transport::DirectFailure::Unreachable) => DirectResult::Fail("局域网地址不可达，请检查地址和防火墙".into()),
                    Err(transport::DirectFailure::TemporaryDisabled) => DirectResult::Fail(qzoj_proto::lan_auth::ENABLE_HINT.into()),
                    Err(transport::DirectFailure::Authentication) => DirectResult::Fail("局域网认证未完成，请核对临时连接码并确认目标正在运行轻舟".into()),
                };
                let _ = tx.send(res);
            })
            .ok();
    }

    fn on_answer_back(&mut self, ab: AnswerBack) {
        if ab.session != self.session || self.phase != Phase::WaitAnswer {
            return;
        }
        if !ab.accept {
            let reason = if ab.reason.is_empty() {
                "对方拒绝了连接".to_string()
            } else {
                ab.reason
            };
            self.diagnostics.stage = if reason.contains("在线") { "设备查询" } else { "设备授权" };
            self.fail(&reason);
            return;
        }
        self.peer_name = if ab.peer_name.is_empty() {
            self.peer_id.clone()
        } else {
            ab.peer_name.clone()
        };

        if !self.forced_relay.is_empty() {
            self.diagnostics.stage = "指定中继分配";
            self.diagnostics.relay = self.forced_relay.clone();
            self.phase = Phase::WaitRelay;
            self.deadline = Some(Instant::now() + Duration::from_secs(12));
            self.ev("connecting", &format!("\"stage\":{}", jstr(self.diagnostics.stage)));
            if let Some(sig) = &self.signal {
                sig.send(Msg::PinnedRelayRequest(PinnedRelayRequest {session:self.session, target:self.peer_id.clone(), relay:self.forced_relay.clone()}));
            }
            return;
        }
        self.diagnostics.stage = "直连握手";
        // 候选地址分两类：
        //   · 信令给的（服务端观察到的公网地址 + 约定端口）
        //   · 被控端自己报的真实内网地址（DataPortAck）
        // 后者通常才是同局域网下真正能连上的那个，所以要问一下，等它回话。
        let cands: Vec<String> = ab.candidates.iter().map(|c| c.addr.clone()).collect();
        if let Some(sig) = self.signal.as_ref() {
            sig.send(Msg::DataPortQuery(DataPortQuery {
                id: self.peer_id.clone(),
            }));
        }

        self.phase = Phase::Direct;
        self.direct_rx = None;
        self.direct_plan = Some(qzoj_proto::endpoint::DirectPlan::new(cands));
        self.deadline = Some(Instant::now() + Duration::from_secs(18));
        self.ev("connecting", &format!("\"stage\":{}", jstr("正在建立直连")));
    }

    fn request_relay(&mut self, preferred: Option<String>) {
        self.relay_rx = None;
        self.awaiting_preferred_relay = preferred.is_some();
        self.phase = Phase::WaitRelay;
        self.deadline = Some(Instant::now() + Duration::from_secs(
            if self.awaiting_preferred_relay { 12 } else { 15 },
        ));
        let message = if let Some(relay) = preferred {
            self.diagnostics.stage = "上次成功中继配对";
            self.diagnostics.relay = relay.clone();
            Msg::PreferredRelayRequest(PinnedRelayRequest {
                session: self.session,
                target: self.peer_id.clone(),
                relay,
            })
        } else {
            self.diagnostics.stage = "中继分配";
            self.diagnostics.relay.clear();
            Msg::RelayRequest(RelayRequest {
                session: self.session,
                target: self.peer_id.clone(),
            })
        };
        self.ev("connecting", &format!("\"stage\":{}", jstr("直连不可用，切换中继")));
        if let Some(sig) = &self.signal {
            sig.send(message);
        }
    }

    fn retry_default_relay(&mut self) -> bool {
        if !self.awaiting_preferred_relay {
            return false;
        }
        self.request_relay(None);
        true
    }

    fn on_relay_grant(&mut self, g: RelayGrant) {
        if g.as_host || self.relay_rx.is_some() || g.session != self.session || self.phase != Phase::WaitRelay {
            return;
        }
        if !g.ok {
            if self.retry_default_relay() { return; }
            self.fail(&format!("中继不可用：{}", g.reason));
            return;
        }
        if !self.forced_relay.is_empty() && self.forced_relay != g.relay { self.fail("信令返回了与锁定策略不同的中继"); return; }
        self.diagnostics.stage = "中继连接与握手";
        self.diagnostics.relay = g.relay.clone();
        let relay = g.relay.clone();
        let token = g.token.clone();
        let session = g.session;
        self.ev(
            "connecting",
            &format!("\"stage\":{}", jstr("正在通过中继连接")),
        );
        let (pair_id, password) = if self.resume_used {
            let Some(password) = route_diagnostics::resume_handshake(&self.pwd, &g.reason) else { self.fail("恢复握手上下文无效"); return; }; password
        } else { (session, self.pwd.clone()) };
        let name = self.device_name.clone();
        let (tx, rx) = mpsc::channel();
        self.relay_rx = Some(rx);
        let _ = std::thread::Builder::new().name("qz-a-relay".into()).spawn(move || {
            let result = (|| {
                let mut conn = transport::join_relay(&relay, pair_id, &token, true, Duration::from_secs(8)).map_err(|e| format!("配对阶段：{e}"))?;
                let (_, _, codec) = transport::handshake_viewer_with_codecs(&mut conn, session, &password, &name, qzoj_proto::CODEC_SUNSHINE, Duration::from_millis(2500)).map_err(|e| format!("认证阶段：{e}"))?;
                Ok((conn, codec))
            })();
            let _ = tx.send(result);
        });
    }

    fn resume(&mut self) -> bool {
        if self.lan_mode || self.resume_used || self.signal.is_none() || self.session == 0 { return false; }
        if let Some(v) = self.viewer.take() { v.stop(); }
        self.resume_used = true;
        self.announced_connected = false;
        self.approval_deadline = None;
        self.phase = Phase::WaitRelay;
        self.deadline = Some(Instant::now() + Duration::from_secs(15));
        self.diagnostics.stage = "原会话恢复";
        self.ev("connecting", &format!("\"stage\":{}", jstr(self.diagnostics.stage)));
        if let Some(sig) = &self.signal { sig.send(Msg::ResumeRelayRequest(PinnedRelayRequest {
            session:self.session, target:self.peer_id.clone(), relay:self.diagnostics.relay.clone(),
        })); }
        true
    }

    fn open_viewer(&mut self, conn: Conn, is_direct: bool, codec: u8) {
        let path = conn.path.label().to_string();
        self.awaiting_preferred_relay = false;
        self.pending_path = path;
        self.diagnostics.stage = "等待授权";
        self.viewer_is_direct = is_direct;
        // LAN authentication can complete before the host displays its consent dialog.
        // Allow service startup after consent, plus the 180-second manual LAN approval window.
        self.approval_deadline = Some(Instant::now() + Duration::from_secs(if self.lan_mode { 210 } else { 30 }));
        // 加密器已经在握手（transport::handshake_viewer）里装好了。
        // 这里再传 Some 会用一个全新的 Cipher 覆盖掉，序号从 0 重来，双方立刻对不上，
        // 症状是一帧都解不出来——所以必须传 None。
        let host_id = if self.lan_mode {
            conn.peer.parse().ok().map(qzoj_proto::lan_auth::device_context)
        } else {
            (self.peer_id.len() == 9 && self.peer_id.bytes().all(|b| b.is_ascii_digit())).then(|| self.peer_id.clone())
        };
        let identity = self.signing_seed.zip(host_id).map(|(seed, host_id)| viewer::DeviceIdentity {
            seed, host_id, session: self.session,
        });
        let v = Viewer::start(conn, None, codec, self.files.clone(), identity);
        self.viewer.set(v);
        self.phase = Phase::Viewing;
        self.deadline = None;
        self.announced_connected = false;
        self.ev(
            "connecting",
            &format!(
                "\"peer\":{},\"path\":{},\"stage\":{}",
                jstr(&self.peer_name),
                jstr(&self.pending_path),
                jstr("正在等待对方批准")
            ),
        );
    }

    fn reset_attempt(&mut self) {
        if self.route_attempt.take().is_some_and(|route| route.waiting_for_current.is_some()) {
            self.signal = None;
        }
        if let Some(signal) = &self.signal {
            signal.clear_session();
            if self.node_config().is_ok_and(|cfg| cfg.nodes[0] != signal.addr) {
                self.signal = None;
            }
        }
        self.awaiting_preferred_relay = false;
        self.preferred_backup = None;
        self.session = 0;
        self.relay_rx = None;
        self.resume_used = false;
        self.pwd.clear();
        self.phase = Phase::Idle;
        self.deadline = None;
        self.direct_rx = None;
        self.direct_plan = None;
        if let Some(v) = self.viewer.take() {
            v.outbox().try_send_bye();
            v.stop();
        }
        self.announced_connected = false;
        self.approval_deadline = None;
    }

    fn fail(&mut self, reason: &str) {
        self.diagnostics.failed();
        self.reset_attempt();
        self.last_error = reason.to_string();
        self.ev("failed", &format!("\"reason\":{}", jstr(reason)));
    }

    fn end_session(&mut self, reason: &str) {
        self.reset_attempt();
        self.ev("ended", &format!("\"reason\":{}", jstr(reason)));
    }

    /* ---- 每帧推进 ---- */

    fn tick(&mut self) {
        self.pump_registration();
        if let Some(opening) = &self.directory_opening {
            match opening.try_recv() {
                Ok(result) => {
                    self.directory_opening = None;
                    match result {
                        Ok(directory) => self.directory = directory,
                        Err(reason) => warn(&format!("无法加载信令节点清单：{reason}")),
                    }
                }
                Err(TryRecvError::Disconnected) => self.directory_opening = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.want_online {
            if let Some(directory) = self.trusted_directory() { directory.refresh(); }
        }
        // 1) 该连服务器就（重）连
        if self.want_online && self.signal.is_none() && (self.phase == Phase::Idle || self.lan_mode) {
            if self.retry_at.map(|t| Instant::now() >= t).unwrap_or(true) {
                self.connect_signal();
            }
        }

        // 1.5) 局域网发现：不依赖信令，服务器断开时照样能找到设备
        if !self.lan_started {
            let advert = qzoj_proto::lan::Advert {
                id: self.device_id.clone(),
                name: self.device_name.clone(),
                platform: Platform::Android,
                version: env!("CARGO_PKG_VERSION").to_string(),
                data_port: 0,
            };
            if let Ok(d) = qzoj_proto::lan::Discovery::start(advert) {
                self.lan = Some(d);
                self.lan_started = true;
                info("局域网设备发现已启动");
            }
        }
        let mut lan_events = Vec::new();
        if let Some(d) = self.lan.as_ref() {
            while let Some(dev) = d.poll() {
                if dev.advert.data_port == 0 { continue; }
                lan_events.push(format!(
                    "\"id\":{},\"name\":{},\"platform\":{},\"addr\":{}",
                    jstr(&dev.advert.id), jstr(&dev.advert.name),
                    jstr(dev.advert.platform.label()), jstr(&dev.addr())
                ));
            }
        }
        for extra in lan_events {
            self.ev("lan_device", &extra);
        }

        // 2) 信令事件
        let mut evs = Vec::new();
        if let Some(sig) = self.signal.as_ref() {
            while let Some(e) = sig.poll() {
                evs.push(e);
                if evs.len() > 64 {
                    break;
                }
            }
        }
        for e in evs {
            match e {
                SignalEvent::Ready { rtt_ms, observed } => {
                    if !observed.is_empty() {
                        self.public_ip = observed.clone();
                    }
                    self.ev(
                        "ready",
                        &format!("\"rtt\":{rtt_ms},\"observed\":{}", jstr(&observed)),
                    );
                }
                SignalEvent::DataPortQuery(q) => {
                    // 我们不做被控端，没有监听端口，回空表示"别连我"
                    if let Some(sig) = self.signal.as_ref() {
                        sig.send(Msg::DataPortAck(DataPortAck {
                            id: q.id,
                            addr: String::new(),
                        }));
                    }
                }
                SignalEvent::DataPortAck(a) => {
                    if let Some(plan) = &mut self.direct_plan { plan.reply(a.addr); }
                }
                SignalEvent::AnswerBack(ab) => self.on_answer_back(ab),
                SignalEvent::RelayGrant(g) => self.on_relay_grant(g),
                SignalEvent::Incoming(inc) => {
                    // Android 版只做主控端，被请求时明确回绝，别让对方干等
                    if let Some(sig) = self.signal.as_ref() {
                        sig.send(Msg::Answer(Answer {
                            session: inc.session,
                            accept: false,
                            reason: "对方使用的是手机版，暂不支持被控".into(),
                            pwd_ok: false,
                        }));
                    }
                    self.ev(
                        "incoming_rejected",
                        &format!("\"from\":{}", jstr(&inc.from_name)),
                    );
                }
                SignalEvent::Online(ack) => {
                    if let Some(route) = self.route_attempt.as_mut() {
                        if ack.id == self.peer_id && route.waiting_for_current.take().is_some() && ack.online {
                            self.route_attempt = None;
                            self.request_peer();
                        }
                    }
                }
                SignalEvent::Lost(reason) => {
                    self.signal = None;
                    self.report_offline(&reason);
                    if let Some(route) = self.route_attempt.as_mut() {
                        route.waiting_for_current = None;
                    } else if !self.lan_mode && self.phase != Phase::Idle && self.phase != Phase::Viewing {
                        self.fail(&reason);
                    }
                }
            }
        }

        self.pump_route();

        let mut grants_json = None;
        // AuthAck identifies the protocol. Only HostPermissions grants access.
        if self.phase == Phase::Viewing {
            let grants = self.viewer.get().and_then(|v| v.shared.permissions.lock().ok()?.take());
            let permission = grants.map(|g| g.sunshine_stream);
            grants_json = grants.and_then(|g| serde_json::to_string(&g).ok());
            if permission == Some(false) {
                self.fail("对方未授权或已撤销 Sunshine 串流，请重新申请连接");
                return;
            }
            if !self.announced_connected && permission == Some(true) {
                self.announced_connected = true;
                let signal = self.signal.as_ref().filter(|_| !self.lan_mode).map(|s| s.addr.as_str()).unwrap_or("");
                self.diagnostics.success(&self.peer_id, signal, &self.pending_path);
                self.approval_deadline = None;
                self.ev(
                    "connected",
                    &format!(
                        "\"peer\":{},\"path\":{},\"w\":0,\"h\":0",
                        jstr(&self.peer_name),
                        jstr(&self.pending_path)
                    ),
                );
            } else if self.approval_deadline.is_some_and(|at| Instant::now() >= at) {
                if !self.viewer_is_direct || !self.resume() {
                    self.fail("未收到串流授权，请确认电脑端已批准连接且串流服务已启动");
                }
            }
        }

        // 3) 每次只认证一批，公网失败时仍可使用等待期间收到的内网地址。
        if self.phase == Phase::Direct {
            if self.direct_rx.is_none() {
                if let Some(batch) = self.direct_plan.as_mut().and_then(|plan| plan.poll()) {
                    info(&batch.diagnostic);
                    if batch.finished { self.direct_plan = None; }
                    let cands = batch.candidates;
                    let (tx, rx) = mpsc::channel();
                    self.direct_rx = Some(rx);
                    let sid = self.session;
                    let pwd = self.pwd.clone();
                    let me = self.device_name.clone();
                    std::thread::Builder::new()
                        .name("qz-a-direct".into())
                        .spawn(move || {
                            let res = match transport::try_direct_with_codecs(&cands, sid, &pwd, &me, qzoj_proto::CODEC_SUNSHINE) {
                                Some((conn, _, codec, _)) => DirectResult::Ok(conn, codec),
                                None => DirectResult::Fail("直连失败".into()),
                            };
                            let _ = tx.send(res);
                        })
                        .ok();
                }
            }

            let mut got = None;
            if let Some(rx) = self.direct_rx.as_ref() {
                match rx.try_recv() {
                    Ok(r) => got = Some(r),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => got = Some(DirectResult::Fail("直连线程退出".into())),
                }
            }
            if let Some(r) = got {
                self.direct_rx = None;
                match r {
                    DirectResult::Ok(conn, codec) => {
                        self.direct_plan = None;
                        self.open_viewer(conn, true, codec);
                    }
                    DirectResult::Fail(_) if self.direct_plan.is_some() => {}
                    DirectResult::Fail(e) => {
                        if self.lan_mode {
                            self.diagnostics.stage = if e.starts_with("局域网地址不可达") { "局域网拨号" } else { "局域网握手" };
                            self.fail(&e);
                            return;
                        }
                        let preferred = if self.automatic && self.locked_signal.is_empty() {
                            self.diagnostics.preferred(&self.peer_id)
                                .filter(|(signal, relay)| signal == &self.diagnostics.signal && !relay.is_empty())
                                .map(|(_, relay)| relay)
                        } else {
                            None
                        };
                        self.request_relay(preferred);
                    }
                }
            }
        }

        if let Some(rx) = &self.relay_rx {
            match rx.try_recv() {
                Ok(Ok((conn, codec))) if self.deadline.is_some_and(|at| Instant::now() < at) => { self.relay_rx = None; self.open_viewer(conn, false, codec); }
                Ok(Err(reason)) => {
                    if self.retry_default_relay() { return; }
                    self.diagnostics.stage = if reason.starts_with("认证阶段：") { "中继身份认证" } else { "中继拨号与配对" };
                    self.fail(&reason);
                }
                Ok(Ok(_)) | Err(TryRecvError::Disconnected) => self.fail("中继握手已过期或停止"),
                Err(TryRecvError::Empty) => (),
            }
        }
        // 4) 超时
        if matches!(self.phase, Phase::WaitAnswer | Phase::Direct | Phase::WaitRelay) {
            if self.deadline.map(|d| Instant::now() >= d).unwrap_or(false) {
                if self.retry_default_relay() { return; }
                let msg = if self.phase == Phase::WaitAnswer {
                    "对方没有回应，可能不在线"
                } else {
                    "连接超时"
                };
                self.fail(msg);
            }
        }

        // 5) 会话
        //
        // 这里先把要发的事件算成字符串，等借用结束再 emit——
        // `self.viewer.get()` 是不可变借用，中间调 `self.ev` 会撞借用检查。
        let mut ended: Option<String> = None;
        let mut clip_json: Option<String> = None;
        let mut stats_json: Option<String> = None;
        if let Some(v) = self.viewer.get() {
            if !v.alive() {
                let reason = v
                    .shared
                    .end_reason
                    .lock()
                    .map(|r| r.clone())
                    .unwrap_or_default();
                ended = Some(if reason.is_empty() {
                    "连接已断开".to_string()
                } else {
                    reason
                });
            } else {
                if let Some(t) = v.take_clipboard() {
                    clip_json = Some(format!("\"text\":{}", jstr(&t)));
                }
                if self.last_stats.elapsed() >= Duration::from_secs(1) {
                    self.last_stats = Instant::now();
                    let s = &v.shared;
                    use std::sync::atomic::Ordering as O;
                    let (w, h) = *s.screen.lock().unwrap();
                    let mut fields = format!("\"w\":{w},\"h\":{h}");
                    if s.rate_sampled.load(O::Acquire) {
                        let fps = s.fps10.load(O::Relaxed) as f32 / 10.0;
                        let kbps = s.kbps.load(O::Relaxed);
                        fields.push_str(&format!(",\"fps\":{fps:.1},\"kbps\":{kbps}"));
                    }
                    if s.pong_received.load(O::Acquire) {
                        let rtt = s.rtt.load(O::Relaxed);
                        fields.push_str(&format!(",\"rtt\":{rtt}"));
                    }
                    stats_json = Some(fields);
                }
            }
        }
        if let Some(reason) = ended {
            if self.lan_mode && !self.announced_connected {
                self.fail(&reason);
            } else if reason == "对方结束了会话" || reason == viewer::HOST_DISCONNECTED || !self.resume() { self.end_session(&reason); }
        }
        if let Some(grants) = grants_json {
            self.ev("permissions", &format!("\"grants\":{grants}"));
        }
        if let Some(j) = clip_json {
            self.ev("clipboard", &j);
        }
        if let Some(j) = stats_json {
            self.ev("stats", &j);
        }
    }

    fn poll(&mut self) -> String {
        self.tick();

        // 文件模块是独立线程写的，事件在共享队列里，这里并进本次输出
        if let Ok(mut v) = self.sink.lock() {
            for e in v.drain(..) {
                if self.events.len() > 200 {
                    self.events.pop_front();
                }
                self.events.push_back((true, e));
            }
        }
        // 进行中的传输每秒报一次进度
        if self.last_file_progress.elapsed() >= Duration::from_secs(1) && self.files.busy() {
            self.last_file_progress = Instant::now();
            for e in self.files.progress_json() {
                if self.events.len() > 200 {
                    self.events.pop_front();
                }
                self.events.push_back((true, e));
            }
        }

        if self.events.is_empty() {
            return String::new();
        }
        let mut out = String::from("[");
        let mut first = true;
        while let Some((_, e)) = self.events.pop_front() {
            if !first {
                out.push(',');
            }
            first = false;
            out.push_str(&e);
        }
        out.push(']');
        out
    }
}

/// JSON 字符串转义（只处理必要的，事件里不会有奇怪字符）
fn jstr(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn new_session_id() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    now.rotate_left(17) ^ 0x9E37_79B9_7F4A_7C15
}

/* ==========================================================================
   JNI 接口
   ========================================================================== */

/// 与 Kotlin 侧 `com.qingzhou.remote.core.NativeBridge` 一一对应。
///
/// 约定的两条铁律：
/// * 所有函数都**不会抛异常**，出错返回空/0，具体原因通过 `poll` 事件给出；
/// * `poll` 与注册在后台串行执行；画面与会话回调只读取当前 Viewer 快照。
struct Handle {
    core: Mutex<Core>,
    viewer: CurrentViewer,
}

// The app owns one process-lifetime handle. A JNI caller must finish using it
// before nativeDestroy, as with any native handle owned by the JVM.
fn handle<'a>(h: jlong) -> Option<&'a Handle> {
    unsafe { (h as *const Handle).as_ref() }
}

fn core<'a>(h: jlong) -> Option<MutexGuard<'a, Core>> {
    handle(h)?.core.lock().ok()
}

fn viewer(h: jlong) -> Option<Arc<Viewer>> {
    handle(h)?.viewer.get()
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeCreate<'l>(
    _env: JNIEnv<'l>,
    _cls: JClass<'l>,
) -> jlong {
    let core = Core::new();
    let h = Box::new(Handle { viewer: core.viewer.clone(), core: Mutex::new(core) });
    Box::into_raw(h) as jlong
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeDestroy<'l>(
    _env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
) {
    if h == 0 {
        return;
    }
    unsafe {
        drop(Box::from_raw(h as *mut Handle));
    }
}

/// Kept for older Kotlin callers. The transport is always Sunshine-only.
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeSetCodecPref(
    _env: JNIEnv, _cls: JClass, _h: jlong, _pref: jint,
) {}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeSetRoutePolicy<'l>(
    mut env: JNIEnv<'l>, _cls: JClass<'l>, h: jlong, locked: JString<'l>, forced: JString<'l>, automatic: jboolean,
) {
    let Some(mut c) = core(h) else { return };
    let locked = env.get_string(&locked).map(String::from).unwrap_or_else(|_| "invalid!".into());
    let forced = env.get_string(&forced).map(String::from).unwrap_or_else(|_| "invalid!".into());
    if c.locked_signal != locked || c.forced_relay != forced || c.automatic != (automatic != 0) {
        c.automatic = automatic != 0;
        c.reset_attempt();
        c.drop_signal();
        c.locked_signal = locked;
        c.forced_relay = forced;
    }
}

fn device_registration(id: &str, seed: Option<&[u8; 32]>) -> Option<String> {
    if id.len() != 9 || !id.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let public = ed25519_dalek::SigningKey::from_bytes(seed?).verifying_key();
    let hex: String = public.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("{id}:{hex}"))
}

// Read both values from the same registration. Never export the signing seed.
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeDeviceRegistration<'l>(
    env: JNIEnv<'l>, _cls: JClass<'l>, h: jlong,
) -> jstring {
    let value = core(h).and_then(|c| device_registration(&c.device_id, c.signing_seed.as_ref())).unwrap_or_default();
    env.new_string(value).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeRouteDiagnostics<'l>(
    env: JNIEnv<'l>, _cls: JClass<'l>, h: jlong,
) -> jstring {
    let json = core(h).map(|c| c.diagnostics.export()).unwrap_or_default();
    env.new_string(json).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeImportProfile<'l>(
    mut env: JNIEnv<'l>, _cls: JClass<'l>, text: JString<'l>,
) -> jni::sys::jstring {
    let input: String = match env.get_string(&text) {
        Ok(value) => value.into(),
        Err(_) => return std::ptr::null_mut(),
    };
    match qzoj_proto::profile::NodeProfile::import(&input).and_then(|profile| profile.export_json()) {
        Ok(json) => env.new_string(json).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut()),
        Err(message) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", message);
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeStart<'l>(
    mut env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    server: JString<'l>,
    id: JString<'l>,
    name: JString<'l>,
    files_dir: JString<'l>,
    signing_seed: JByteArray<'l>,
) -> jboolean {
    let Some(mut c) = core(h) else { return 0 };
    c.signing_seed = env.convert_byte_array(signing_seed).ok().and_then(|bytes| bytes.try_into().ok());
    c.server = env.get_string(&server).map(|s| s.into()).unwrap_or_default();
    c.device_id = env.get_string(&id).map(|s| s.into()).unwrap_or_default();
    c.device_name = env.get_string(&name).map(|s| s.into()).unwrap_or_default();
    // 服务器地址可以为空：局域网发现和手动 IP 直连不依赖信令。
    c.want_online = !c.server.is_empty();
    c.fail_count = 0;
    c.retry_at = None;
    c.official_directory = c.node_config().is_ok_and(|cfg| cfg.nodes == [OFFICIAL_SERVER]);
    let files_dir: String = env.get_string(&files_dir).map(|s| s.into()).unwrap_or_default();
    if !files_dir.is_empty() { c.diagnostics.load(std::path::Path::new(&files_dir).join("route-history.json")); }
    if c.locked_signal.is_empty() && c.want_online && c.directory.is_none() && c.directory_opening.is_none() {
        if !files_dir.is_empty() {
            let path = std::path::PathBuf::from(files_dir).join("signal-directory.json");
            let (tx, rx) = mpsc::channel();
            let _ = std::thread::Builder::new().name("qz-a-directory".into()).spawn(move || {
                let _ = tx.send(directory::configured(path));
            });
            c.directory_opening = Some(rx);
        }
    }
    if c.want_online {
        c.connect_signal();
    } else {
        c.ev("offline", &format!("\"reason\":{},\"retry\":0", jstr("未配置信令服务器，可使用局域网直连")));
    }
    1
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeStop<'l>(
    _env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
) {
    let Some(mut c) = core(h) else { return };
    c.want_online = false;
    c.official_directory = false;
    c.reset_attempt();
    c.events.clear();
    c.lan = None;
    c.lan_started = false;
    c.drop_signal();
    c.phase = Phase::Idle;
}

/// 发起连接。返回会话号（0 表示没发出去）
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeConnect<'l>(
    mut env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    peer: JString<'l>,
    pwd: JString<'l>,
) -> jlong {
    let Some(mut c) = core(h) else { return 0 };
    let peer: String = env.get_string(&peer).map(|s| s.into()).unwrap_or_default();
    let pwd: String = env.get_string(&pwd).map(|s| s.into()).unwrap_or_default();
    c.begin_connect(&peer, &pwd);
    c.session as jlong
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeDisconnect<'l>(
    _env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
) {
    let Some(mut c) = core(h) else { return };
    c.events.retain(|(session_event, _)| !session_event);
    c.end_session("已断开");
}

/// 取事件（JSON 数组字符串，空字符串表示没有新事件）
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativePoll<'l>(
    mut env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
) -> jstring {
    let Some(mut c) = core(h) else { return std::ptr::null_mut() };
    let s = c.poll();
    if s.is_empty() {
        return std::ptr::null_mut();
    }
    match env.new_string(&s) {
        Ok(js) => js.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// 取最新一帧。二进制打包，避免 base64 的 33% 膨胀。
///
/// ```text
///   0  magic   u32 = 0x515A4652  ("QZFR")
///   4  seq     u32
///   8  x       u32
///  12  y       u32
///  16  w       u32
///  20  h       u32
///  24  screenW u32
///  28  screenH u32
///  32  flags   u8   bit0 = 关键帧，bit1 = 内嵌光标
///  33  codec   u8   1 = JPEG，2 = H.264
///  34  ...         码流（JPEG 或 Annex-B H.264）
/// ```
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeTakeFrame<'l>(
    mut env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
) -> jbyteArray {
    let Some(f) = viewer(h).and_then(|v| v.take_frame()) else {
        return std::ptr::null_mut();
    };
    let buf = pack(&f);
    match env.byte_array_from_slice(&buf) {
        Ok(a) => a.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeCursorAfter(
    env: JNIEnv, _cls: JClass, h: jlong, seen: jlong,
) -> jbyteArray {
    viewer(h).and_then(|v| v.cursor_packet(seen as u64))
        .and_then(|b| env.byte_array_from_slice(&b).ok())
        .map_or(std::ptr::null_mut(), |a| a.into_raw())
}

fn pack(f: &Frame) -> Vec<u8> {
    let mut v = Vec::with_capacity(34 + f.data.len());
    v.extend_from_slice(&0x515A_4652u32.to_be_bytes());
    v.extend_from_slice(&f.seq.to_be_bytes());
    v.extend_from_slice(&f.x.to_be_bytes());
    v.extend_from_slice(&f.y.to_be_bytes());
    v.extend_from_slice(&f.w.to_be_bytes());
    v.extend_from_slice(&f.h.to_be_bytes());
    v.extend_from_slice(&f.screen_w.to_be_bytes());
    v.extend_from_slice(&f.screen_h.to_be_bytes());
    v.push(u8::from(f.key) | (u8::from(f.embedded_cursor) << 1));
    v.push(f.codec);
    v.extend_from_slice(&f.data);
    v
}

/// 触摸/鼠标。action: 0=移动 1=按下 2=抬起 3=滚动
/// button: 0=左 1=右 2=中；滚动时用 `arg` 当增量
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativePointer<'l>(
    _env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    x: jint,
    y: jint,
    action: jint,
    button: jint,
    arg: jint,
) {
    let Some(v) = viewer(h) else { return };
    send_pointer(&v, x, y, action, button, arg);
}

fn send_pointer(v: &Viewer, x: jint, y: jint, action: jint, button: jint, arg: jint) {
    let btn = match button {
        1 => MouseButton::Right,
        2 => MouseButton::Middle,
        _ => MouseButton::Left,
    };
    let kind = match action {
        1 => MouseKind::Down(btn),
        2 => MouseKind::Up(btn),
        3 => MouseKind::Wheel(arg),
        _ => MouseKind::Move,
    };
    v.input(InputKind::Mouse { x, y, action: kind });
}

/// 按键。Windows 被控端使用 Win32 virtual-key code。
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeKey<'l>(
    _env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    code: jint,
    down: jboolean,
) {
    let Some(v) = viewer(h) else { return };
    v.input(InputKind::Key { code: code as u32, down: down != 0 });
}

/// 直接输入文本（中文等 IME 场景）
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeShortcutKeys(
    env: JNIEnv,
    _: JClass,
    command: jint,
) -> jintArray {
    let keys = shortcuts::events(command);
    let Ok(array) = env.new_int_array(keys.len() as jint) else { return std::ptr::null_mut() };
    if env.set_int_array_region(&array, 0, &keys).is_err() {
        return std::ptr::null_mut();
    }
    array.into_raw()
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeText<'l>(
    mut env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    text: JString<'l>,
) {
    let t: String = env.get_string(&text).map(|s| s.into()).unwrap_or_default();
    if t.is_empty() {
        return;
    }
    if let Some(v) = viewer(h) {
        v.input(InputKind::Text(t));
    }
}

/// 控制：0=关键帧 1=断开 2=隐私开 3=隐私关 10/11/12=画质流畅/均衡/清晰
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeControl<'l>(
    _env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    what: jint,
) {
    let Some(v) = viewer(h) else { return };
    match what {
        0 => v.control(Control::Keyframe),
        1 => v.control(Control::Disconnect),
        2 => v.control(Control::Privacy(true)),
        3 => v.control(Control::Privacy(false)),
        10 => v.control(Control::Quality(0)),
        11 => v.control(Control::Quality(1)),
        12 => v.control(Control::Quality(2)),
        _ => {}
    }
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeSupportsStreamPairing(
    _env: JNIEnv, _cls: JClass, h: jlong,
) -> jboolean {
    viewer(h).is_some_and(|v| v.supports_stream_pairing()) as jboolean
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeCancelStreamPairing(
    mut env: JNIEnv, _cls: JClass, h: jlong, token: JString,
) {
    let Ok(token) = env.get_string(&token).map(String::from) else { return };
    if token.len() != 32 { return; }
    let mut request = [0;16];
    if hex::decode_to_slice(token, &mut request).is_ok() {
        if let Some(v) = viewer(h) { v.cancel_stream_pairing(request); }
    }
}


/// Blocking. The app calls this on its IO dispatcher while the host approves.
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeRequestStreamPairing(
    mut env: JNIEnv, _cls: JClass, h: jlong,
 ) -> jstring {
    let result = viewer(h).ok_or_else(|| "需要已认证的会话".to_owned())
        .and_then(|v| v.request_stream_pairing());
    match result {
        Ok((request,pin,certificate)) => env.new_string(format!("{}:{pin:04}:{}", hex::encode(request), hex::encode(certificate)))
            .map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut()),
        Err(message) => { let _ = env.throw_new("java/io/IOException", message); std::ptr::null_mut() }
    }
}


#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeStartSunshineStream<'l>(
    env: JNIEnv<'l>, _cls: JClass<'l>, h: jlong,
) -> jstring {
    let result = viewer(h).ok_or_else(|| "需要已认证的会话".to_string()).and_then(|v| v.start_sunshine_stream());
    env.new_string(result.err().unwrap_or_default()).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// 画面偏好：画质档位 + 目标帧率。
/// 单独一个入口而不是塞进 nativeControl 的魔数表——那张表已经够难读了。
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeVideoPref<'l>(
    _env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    quality: jint,
    fps: jint,
) {
    let Some(v) = viewer(h) else { return };
    v.control(Control::VideoPref {
        quality: quality.clamp(0, 2) as u8,
        fps: fps.clamp(10, 60) as u8,
    });
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeVideoCustom<'l>(
    _env: JNIEnv<'l>, _cls: JClass<'l>, h: jlong, edge: jint, kbps: jint, fps: jint,
) {
    let Some(v) = viewer(h) else { return };
    let fps = fps.clamp(10, 60) as u8;
    v.control(Control::VideoCustom { max_edge: edge.clamp(640, 7680) as u16,
        bitrate_kbps: kbps.clamp(500, 100_000) as u32, fps });
}

#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeVideoMode<'l>(
    _env: JNIEnv<'l>, _cls: JClass<'l>, h: jlong, mode: jint,
) {
    if let Some(v) = viewer(h) {
        v.control(Control::VideoMode(mode.clamp(0, 2) as u8));
    }
}

/// 发剪贴板给对方
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeClipboard<'l>(
    mut env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    text: JString<'l>,
) {
    let t: String = env.get_string(&text).map(|s| s.into()).unwrap_or_default();
    if t.is_empty() {
        return;
    }
    if let Some(v) = viewer(h) {
        let msg = ClipboardMsg { text: t };
        v.send_clipboard(msg);
    }
}

/// 设置接收文件的保存目录（一般在 App 的外部私有目录下）
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeSetDownloadDir<'l>(
    mut env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    dir: JString<'l>,
) {
    let Some(files) = core(h).map(|c| c.files.clone()) else { return };
    let d: String = env.get_string(&dir).map(|s| s.into()).unwrap_or_default();
    if !d.is_empty() {
        files.set_dir(&d);
        crate::info(&format!("文件保存目录：{d}"));
    }
}

/// 发送文件，返回文件 id（0 = 没发出去）
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeSendFile<'l>(
    mut env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    path: JString<'l>,
) -> jlong {
    let p: String = env.get_string(&path).map(|s| s.into()).unwrap_or_default();
    let Some(v) = viewer(h) else {
        if let Some(mut c) = core(h) {
            c.ev("file_failed", &format!("\"reason\":{}", jstr("还没有连接会话")));
        }
        return 0;
    };
    let out = v.outbox();
    v.files.send(&out, &p) as jlong
}

/// 副屏：把远端屏幕上的一块矩形作为独立屏投送。
/// `x < 0` 表示恢复整屏。
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeSecondary<'l>(
    _env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
    x: jint,
    y: jint,
    w: jint,
    hh: jint,
) {
    let Some(v) = viewer(h) else { return };
    if x < 0 {
        v.control(Control::Secondary(None));
    } else {
        let a = SecondaryArea {
            x: x.max(0) as u32,
            y: y.max(0) as u32,
            w: w.max(160) as u32,
            h: hh.max(120) as u32,
        };
        v.control(Control::Secondary(Some(a.sane())));
    }
}

/// 会话统计，返回 "fps,kbps,rtt,seconds"
#[no_mangle]
pub extern "system" fn Java_com_qingzhou_remote_core_NativeBridge_nativeStats<'l>(
    mut env: JNIEnv<'l>,
    _cls: JClass<'l>,
    h: jlong,
) -> jstring {
    let s = match viewer(h) {
        Some(v) => {
            let sh = &v.shared;
            use std::sync::atomic::Ordering as O;
            let fps = sh.fps10.load(O::Relaxed) as f32 / 10.0;
            let kbps = sh.kbps.load(O::Relaxed);
            let rtt = sh.rtt.load(O::Relaxed);
            let secs = v.elapsed_secs();
            let (sent, recv) = v.totals();
            format!("{fps:.1},{kbps},{rtt},{secs},{sent},{recv}")
        }
        None => "0,0,0,0,0,0".to_string(),
    };
    match env.new_string(&s) {
        Ok(js) => js.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_callbacks_can_read_while_poll_owns_core() {
        let core = Core::new();
        let handle = Arc::new(Handle { viewer: core.viewer.clone(), core: Mutex::new(core) });
        let guard = handle.core.lock().unwrap();
        let (tx, rx) = mpsc::channel();
        let other = handle.clone();
        let reader = std::thread::spawn(move || {
            let h = Arc::as_ptr(&other) as jlong;
            tx.send(viewer(h).is_none()).unwrap();
        });
        let result = rx.recv_timeout(Duration::from_secs(2));
        drop(guard);
        reader.join().unwrap();
        assert_eq!(result, Ok(true));
    }

    #[test]
    fn node_routing_queries_presence_and_requests_approval_once() {
        use std::{net::TcpListener, thread};
        let timeout = Duration::from_secs(5);
        for parallel in [false, true] {
            let (accepted_tx, accepted_rx) = mpsc::channel();
            let (queried_tx, queried_rx) = mpsc::channel();
            let (answered_tx, answered_rx) = mpsc::channel();
            let mut nodes = Vec::new();
            let mut servers = Vec::new();
            let mut reply = Vec::new();
            for (index, online) in [parallel, true].into_iter().enumerate() {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                nodes.push(listener.local_addr().unwrap().to_string());
                let accepted = accepted_tx.clone();
                let queried = queried_tx.clone();
                let answered = answered_tx.clone();
                let (reply_tx, reply_rx) = mpsc::channel();
                reply.push(reply_tx);
                servers.push(thread::spawn(move || {
                    let (socket, _) = listener.accept().unwrap();
                    accepted.send(index).unwrap();
                    let conn = Conn::adopt(socket, transport::Path::Unknown);
                    let mut messages = Vec::new();
                    let mut data_query = false;
                    let mut probe_report = false;
                    let mut session = 0;
                    while let Ok((kind, bytes)) = conn.recv_timeout(timeout) {
                        if kind == Kind::Heartbeat { continue; }
                        messages.push(kind);
                        match kind {
                            Kind::Hello => {
                                let hello = decode::<Hello>(&bytes).unwrap();
                                assert!(hello_supports_relay_probe(&hello, &bytes));
                                conn.send(&Msg::HelloAck(HelloAck { ok: true, reason: String::new(),
                                    server_time: 0, observed: None })).unwrap();
                            }
                            Kind::Query => {
                                let query = decode::<Query>(&bytes).unwrap();
                                assert_eq!(query.id, "123456789");
                                if parallel {
                                    queried.send(index).unwrap();
                                    reply_rx.recv_timeout(timeout).unwrap();
                                }
                                conn.send(&Msg::QueryAck(QueryAck { id: query.id, online,
                                    name: String::new(), platform: Platform::Windows })).unwrap();
                                answered.send(index).unwrap();
                            }
                            Kind::Connect => {
                                assert!(online);
                                assert_eq!(session, 0);
                                let req = decode::<ConnectReq>(&bytes).unwrap();
                                assert_eq!(req.target, "123456789");
                                assert_eq!(req.pwd, "only-after-selection");
                                session = req.session;
                                for offer_session in [session ^ 1, session] {
                                    conn.send(&Msg::RelayProbeOffer(RelayProbeOffer {
                                        session: offer_session, candidates: vec![],
                                    })).unwrap();
                                }
                                conn.send(&Msg::AnswerBack(AnswerBack { session, accept: true,
                                    reason: String::new(), peer_name: "Host".into(),
                                    peer_platform: Platform::Windows, candidates: vec![] })).unwrap();
                            }
                            Kind::DataPortQuery => {
                                assert_ne!(session, 0);
                                assert_eq!(decode::<DataPortQuery>(&bytes).unwrap().id, "123456789");
                                data_query = true;
                            }
                            Kind::RelayProbeReport => {
                                let report = decode::<RelayProbeReport>(&bytes).unwrap();
                                assert_eq!(report.session, session);
                                assert!(report.results.is_empty());
                                probe_report = true;
                            }
                            _ => panic!("unexpected packet {kind:?}"),
                        }
                        if data_query && probe_report { break; }
                    }
                    messages
                }));
            }
            let mut core = Core::new();
            core.lan_started = true;
            core.server = serde_json::to_string(&nodes::NodeConfig { nodes, parallel }).unwrap();
            core.device_id = "987654321".into();
            core.connect_signal();
            assert_eq!(accepted_rx.recv_timeout(timeout).unwrap(), 0);
            if parallel {
                let deadline = Instant::now() + timeout;
                while core.signal.is_none() {
                    assert!(Instant::now() < deadline, "default node did not register");
                    core.tick();
                    thread::sleep(Duration::from_millis(2));
                }
            } else {
                assert!(core.registration_attempt.is_some());
            }
            assert!(accepted_rx.try_recv().is_err(), "another node was registered while idle");
            core.begin_connect("123456789", "only-after-selection");
            if parallel {
                let mut queried = [queried_rx.recv_timeout(timeout).unwrap(), queried_rx.recv_timeout(timeout).unwrap()];
                queried.sort_unstable();
                assert_eq!(queried, [0, 1]);
                for tx in reply { tx.send(()).unwrap(); }
                answered_rx.recv_timeout(timeout).unwrap();
                answered_rx.recv_timeout(timeout).unwrap();
            }
            let deadline = Instant::now() + timeout;
            while core.phase != Phase::Direct {
                assert!(Instant::now() < deadline, "selected node did not drive the direct handshake");
                core.tick();
                thread::sleep(Duration::from_millis(2));
            }
            let packets: Vec<_> = servers.into_iter().map(|s| s.join().unwrap()).collect();
            assert!(packets.iter().all(|p| p.starts_with(&[Kind::Hello, Kind::Query])));
            let winners: Vec<_> = packets.iter().filter(|p| p.contains(&Kind::Connect)).collect();
            assert_eq!(winners.len(), 1);
            assert!(winners[0].contains(&Kind::DataPortQuery));
            assert!(winners[0].contains(&Kind::RelayProbeReport));
            if !parallel { assert_eq!(packets[0], [Kind::Hello, Kind::Query]); }
        }
    }

    fn accept_route_request(listener: std::net::TcpListener, timeout: Duration) -> (Conn, ConnectReq) {
        let conn = Conn::adopt(listener.accept().unwrap().0, transport::Path::Unknown);
        assert_eq!(conn.recv_timeout(timeout).unwrap().0, Kind::Hello);
        conn.send(&Msg::HelloAck(HelloAck {
            ok: true, reason: String::new(), observed: None, server_time: 0,
        })).unwrap();
        let (kind, bytes) = conn.recv_timeout(timeout).unwrap();
        assert_eq!(kind, Kind::Query);
        let query = decode::<Query>(&bytes).unwrap();
        conn.send(&Msg::QueryAck(QueryAck {
            id: query.id.clone(), online: true, name: "host".into(), platform: Platform::Windows,
        })).unwrap();
        let (kind, bytes) = conn.recv_timeout(timeout).unwrap();
        assert_eq!(kind, Kind::Connect);
        let request = decode::<ConnectReq>(&bytes).unwrap();
        assert_eq!(request.target, query.id);
        conn.send(&Msg::AnswerBack(AnswerBack {
            session: request.session, accept: true, reason: String::new(), peer_name: "host".into(),
            peer_platform: Platform::Windows, candidates: vec![],
        })).unwrap();
        (conn, request)
    }

    #[test]
    fn recent_route_tries_same_network_before_remembered_relay() {
        use std::{net::TcpListener, thread};
        let timeout = Duration::from_secs(5);
        let unused = TcpListener::bind("127.0.0.1:0").unwrap();
        unused.set_nonblocking(true).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let remembered = listener.local_addr().unwrap().to_string();
        let host = TcpListener::bind("127.0.0.1:0").unwrap();
        host.set_nonblocking(true).unwrap();
        let mut c = Core::new();
        c.lan_started = true;
        c.device_id = "200000001".into();
        c.server = serde_json::to_string(&nodes::NodeConfig {
            nodes: vec![unused.local_addr().unwrap().to_string(), remembered.clone()],
            parallel: true,
        }).unwrap();
        c.diagnostics.relay = "127.0.0.1:31117".into();
        c.diagnostics.success("200000002", &remembered, "中继");
        let (done, keep_open) = mpsc::channel();
        let peer = thread::spawn(move || {
            let (mut conn, request) = accept_route_request(listener, timeout);
            let (kind, bytes) = conn.recv_timeout(timeout).unwrap();
            assert_eq!(kind, Kind::DataPortQuery);
            assert_eq!(decode::<DataPortQuery>(&bytes).unwrap().id, request.target);
            conn.send(&Msg::DataPortAck(DataPortAck {id:"200000001".into(),addr:host.local_addr().unwrap().to_string()})).unwrap();
            let deadline = Instant::now() + timeout;
            let socket = loop {
                match host.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "no LAN candidate dialed");
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) => panic!("failed to accept LAN connection: {e}"),
                }
            };
            let data = Conn::adopt(socket, transport::Path::Lan);
            let (kind, payload) = data.recv_timeout(timeout).unwrap();
            assert_eq!(kind, Kind::Auth);
            let auth = decode::<qzoj_proto::Auth>(&payload).unwrap();
            assert_eq!(auth.session, request.session);
            assert_eq!(auth.digest, qzoj_proto::crypto::auth_digest("fixture", request.session));
            data.enable_e2ee(&qzoj_proto::crypto::derive_key("fixture", request.session), false);
            data.send(&Msg::AuthAck(qzoj_proto::AuthAck {
                ok: true, reason: String::new(), screen: (0, 0), codec: CODEC_SUNSHINE,
            })).unwrap();
            assert_eq!(auth.codecs, CODEC_SUNSHINE);
            data.send(&Msg::Control(Control::HostPermissions(
                permissions::HostPermissions { sunshine_stream: true, ..Default::default() },
            ))).unwrap();
            keep_open.recv_timeout(timeout).unwrap();
            data.send(&Msg::Control(Control::Disconnect)).unwrap();
            keep_open.recv_timeout(timeout).unwrap();
            assert!(conn.try_recv().is_none(), "unexpected relay request");
        });
        c.begin_connect("200000002", "fixture");
        let deadline = Instant::now() + timeout;
        while !c.announced_connected && !peer.is_finished() {
            assert!(Instant::now() < deadline, "no approval via the LAN candidate");
            c.tick();
            thread::sleep(Duration::from_millis(2));
        }
        assert!(c.announced_connected);
        assert_eq!(c.pending_path, transport::Path::Lan.label());
        assert!(c.diagnostics.relay.is_empty());
        done.send(()).unwrap();
        let deadline = Instant::now() + timeout;
        while c.phase != Phase::Idle {
            assert!(Instant::now() < deadline, "explicit disconnect must not resume");
            c.tick();
            thread::sleep(Duration::from_millis(2));
        }
        assert!(c.poll().contains(viewer::HOST_DISCONNECTED));
        done.send(()).unwrap();
        peer.join().unwrap();
        assert_eq!(unused.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn recent_route_uses_remembered_relay_only_after_direct_failure() {
        use std::{net::TcpListener, thread};
        let timeout = Duration::from_secs(5);
        let remembered = "127.0.0.1:31117";
        let pinned = "127.0.0.1:31118";
        for (automatic, forced_relay) in [(true, ""), (false, ""), (true, pinned)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut core = Core::new();
            core.lan_started = true;
            core.device_id = "200000001".into();
            core.server = listener.local_addr().unwrap().to_string();
            core.automatic = automatic;
            core.forced_relay = forced_relay.into();
            core.diagnostics.relay = remembered.into();
            core.diagnostics.success("200000002", &core.server, "中继");
            let peer = thread::spawn(move || {
                let (conn, request) = accept_route_request(listener, timeout);
                let (kind, bytes) = conn.recv_timeout(timeout).unwrap();
                if !forced_relay.is_empty() {
                    assert_eq!(kind, Kind::PinnedRelayRequest);
                    let grant = decode::<PinnedRelayRequest>(&bytes).unwrap();
                    assert_eq!((grant.session, grant.target, grant.relay.as_str()),
                        (request.session, request.target, forced_relay));
                    return;
                }

                assert_eq!(kind, Kind::DataPortQuery);
                assert_eq!(decode::<DataPortQuery>(&bytes).unwrap().id, request.target);
                let next_request = || {
                    let until = Instant::now() + timeout;
                    loop {
                        let frame = conn.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap();
                        if frame.0 != Kind::Heartbeat { break frame; }
                    }
                };
                let (mut kind, mut bytes) = next_request();
                if automatic {
                    assert_eq!(kind, Kind::RelayRequest);
                    let hint = decode::<PinnedRelayRequest>(&bytes).unwrap();
                    assert_eq!((hint.session, hint.target.as_str(), hint.relay.as_str()),
                        (request.session, request.target.as_str(), remembered));
                    conn.send(&Msg::RelayGrant(RelayGrant {
                        session: request.session, ok: false, as_host: false, reason: "unavailable".into(),
                        relay: String::new(), token: String::new(),
                    })).unwrap();
                    (kind, bytes) = next_request();
                }
                assert_eq!(kind, Kind::RelayRequest);
                assert!(decode::<PinnedRelayRequest>(&bytes).is_err());
                let default = decode::<RelayRequest>(&bytes).unwrap();
                assert_eq!((default.session, default.target), (request.session, request.target));
            });
            core.begin_connect("200000002", "fixture");
            let deadline = Instant::now() + timeout;
            while !peer.is_finished() {
                assert!(Instant::now() < deadline, "expected relay request was not sent");
                core.tick();
                thread::sleep(Duration::from_millis(2));
            }
            peer.join().unwrap();
        }
    }

    #[test]
    fn pinned_routes_reject_lan_and_wrong_grants_without_dialing() {
        let mut c = Core::new();
        c.server = "127.0.0.1:21116".into();
        c.locked_signal = "127.0.0.1:31116".into();
        assert_eq!(c.node_config().unwrap().nodes, ["127.0.0.1:31116"]);
        c.begin_connect("127.0.0.1:21118", "never-export");
        assert!(c.direct_rx.is_none());
        c.locked_signal.clear();
        c.forced_relay = "127.0.0.1:31117".into();
        c.session = 17;
        c.phase = Phase::WaitAnswer;
        c.on_answer_back(AnswerBack { session:17, accept:true, reason:String::new(), peer_name:String::new(), peer_platform:Platform::Windows, candidates:vec![] });
        assert!(c.phase == Phase::WaitRelay && c.direct_rx.is_none());
        c.on_relay_grant(RelayGrant {session:17, ok:true, reason:String::new(), relay:"127.0.0.1:21117".into(), token:"never-export".into(), as_host:false});
        assert!(c.phase == Phase::Idle && c.relay_rx.is_none());
        assert!(!c.diagnostics.export().contains("never-export"));
    }

    #[test]
    fn cancelled_route_ignores_late_online_response() {
        use std::{net::TcpListener, thread};
        let timeout = Duration::from_secs(4);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut core = Core::new();
        core.lan_started = true;
        core.server = listener.local_addr().unwrap().to_string();
        core.device_id = "987654321".into();
        core.begin_connect("123456789", "unused");
        let (socket, _) = listener.accept().unwrap();
        let conn = Conn::adopt(socket, transport::Path::Unknown);
        assert_eq!(conn.recv_timeout(timeout).unwrap().0, Kind::Hello);
        conn.send(&Msg::HelloAck(HelloAck { ok: true, reason: String::new(), server_time: 0, observed: None })).unwrap();
        assert_eq!(conn.recv_timeout(timeout).unwrap().0, Kind::Query);
        core.end_session("cancelled");
        let _ = conn.send(&Msg::QueryAck(QueryAck { id: "123456789".into(), online: true,
            name: String::new(), platform: Platform::Windows }));
        let deadline = Instant::now() + timeout;
        while conn.alive() {
            assert!(Instant::now() < deadline, "cancelled query connection remained open");
            if let Ok((kind, _)) = conn.recv_timeout(Duration::from_millis(20)) {
                assert_ne!(kind, Kind::Connect);
            }
            core.tick();
            thread::sleep(Duration::from_millis(2));
        }
        assert!(core.phase == Phase::Idle);
        assert!(core.signal.is_none());
    }


    #[test]
    fn rejected_handshake_then_reconnect_requires_sunshine_grant() {
        use std::{net::TcpListener, thread};
        let timeout = Duration::from_secs(4);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let mut core = Core::new();
        core.lan_started = true;
        let accept = |password: &str, ok: bool| {
            let (socket, _) = listener.accept().unwrap();
            let conn = Conn::adopt(socket, transport::Path::Lan);
            let (kind, payload) = conn.recv_timeout(timeout).unwrap();
            assert_eq!(kind, Kind::Auth);
            let auth: Auth = decode(&payload).unwrap();
            assert_eq!(auth.codecs, CODEC_SUNSHINE);
            assert_eq!(auth.digest, crypto::auth_digest(password, auth.session));
            conn.enable_e2ee(&crypto::derive_key(password, auth.session), false);
            conn.send(&Msg::AuthAck(AuthAck {
                ok, reason: if ok { String::new() } else { "密码错误".into() },
                screen: (0, 0), codec: CODEC_SUNSHINE,
            })).unwrap();
            (conn, auth.session)
        };
        core.begin_connect(&endpoint, "wrong234");
        assert!(core.direct_rx.is_some(), "test credential must reach the LAN handshake");
        let (_rejected, first) = accept("wrong234", false);
        let deadline = Instant::now() + timeout;
        while core.phase != Phase::Idle {
            assert!(Instant::now() < deadline, "first handshake did not fail");
            core.tick();
            thread::sleep(Duration::from_millis(2));
        }
        assert!(core.events.iter().any(|(_, e)| e.contains("\"failed\"")));
        assert!(core.viewer.get().is_none());

        // Retry before the UI has drained the failed attempt's event batch.
        core.begin_connect(&endpoint, "right234");
        assert!(core.direct_rx.is_some(), "retry must reach the LAN handshake");
        let (mut host, second) = accept("right234", true);
        assert_ne!(first, second);
        core.on_answer_back(AnswerBack { session: first, accept: false, reason: "late".into(),
            peer_name: String::new(), peer_platform: Platform::Android, candidates: vec![] });
        let deadline = Instant::now() + timeout;
        while core.phase != Phase::Viewing {
            assert!(Instant::now() < deadline, "retry did not authenticate");
            core.tick();
            thread::sleep(Duration::from_millis(2));
        }
        assert!(core.viewer.get().unwrap().start_sunshine_stream().is_err());
        host.send(&Msg::Video(VideoFrame { seq: 1, x: 0, y: 0, w: 8, h: 8,
            screen_w: 8, screen_h: 8, key: true, data: vec![0xff, 0xd8, 0xff] })).unwrap();
        // A legacy video packet cannot approve a session.
        let delayed_approval = Instant::now() + Duration::from_millis(7_200);
        while Instant::now() < delayed_approval {
            core.tick();
            assert!(core.phase == Phase::Viewing && !core.announced_connected);
            thread::sleep(Duration::from_millis(20));
        }
        core.tick();
        assert!(core.phase == Phase::Viewing && !core.announced_connected);
        assert_eq!(core.diagnostics.stage, "等待授权");
        host.send(&Msg::Control(qzoj_proto::Control::HostPermissions(
            qzoj_proto::permissions::HostPermissions { sunshine_stream: true, ..Default::default() },
        ))).unwrap();
        let deadline = Instant::now() + timeout;
        while !core.announced_connected {
            assert!(Instant::now() < deadline, "grant did not open the channel");
            core.tick();
            thread::sleep(Duration::from_millis(2));
        }
        let events = core.poll();
        assert!(events.contains("\"connected\""));
        assert!(!events.contains("\"failed\""));
        let viewer = core.viewer.get().unwrap();
        assert!(viewer.take_frame().is_none());
        send_pointer(&viewer, 1, 2, 1, 0, 0);
        host.send(&Msg::Control(Control::HostPermissions(Default::default()))).unwrap();
        let deadline = Instant::now() + timeout;
        while core.phase == Phase::Viewing {
            assert!(Instant::now() < deadline, "revoked grant stayed active");
            core.tick();
            thread::sleep(Duration::from_millis(2));
        }
        assert!(viewer.start_sunshine_stream().is_err());
        while let Some((kind, _)) = host.try_recv() { assert_ne!(kind, Kind::Input); }
    }

    #[test]
    fn registration_matches_device_proof_public_key() {
        let seed = [42; 32];
        let challenge = [17; 32];
        let proof = crypto::sign_device_challenge(&seed, &challenge);
        let key = crypto::verified_device_key(&challenge, proof).unwrap();
        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(device_registration("012345678", Some(&seed)), Some(format!("012345678:{hex}")));
        assert_eq!(device_registration("012345678", None), None);
        assert_eq!(device_registration("123abc456", Some(&seed)), None);
    }

    #[test]
    fn pack_layout_is_stable() {
        let f = Frame {
            seq: 7,
            x: 1,
            y: 2,
            w: 3,
            h: 4,
            screen_w: 1920,
            screen_h: 1080,
            key: true,
            embedded_cursor: true,
            codec: qzoj_proto::CODEC_JPEG,
            data: vec![0xFF, 0xD8, 0xFF],
        };
        let p = pack(&f);
        assert_eq!(p.len(), 34 + 3);
        assert_eq!(&p[0..4], &0x515A_4652u32.to_be_bytes());
        assert_eq!(u32::from_be_bytes([p[4], p[5], p[6], p[7]]), 7);
        assert_eq!(u32::from_be_bytes([p[24], p[25], p[26], p[27]]), 1920);
        assert_eq!(p[32], 3);
        assert_eq!(p[33], qzoj_proto::CODEC_JPEG);
        assert_eq!(&p[34..], &[0xFF, 0xD8, 0xFF]);
    }

    #[test]
    fn jstr_escapes_quotes_and_newlines() {
        assert_eq!(jstr("a\"b"), "\"a\\\"b\"");
        assert_eq!(jstr("a\nb"), "\"a\\nb\"");
        assert_eq!(jstr("中文"), "\"中文\"");
    }
}
