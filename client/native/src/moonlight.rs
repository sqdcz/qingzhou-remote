//! Moonlight Qt v6.1.0 and v6.2.0: app/cli/commandlineparser.cpp, gui/CliPair.qml, wix/Moonlight/Product.wxs.
use std::{
    env, fs,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
};

use qzoj_proto::{endpoint, sunshine_route};

mod pair_helper;
mod playback;
pub(crate) use playback::controls as playback_controls;

#[derive(Clone, Default)]
struct Settings {
    host: String,
    app: String,
    executable: String,
    status: String,
    identity: String,
    pending: Option<(String, String)>,
    last_pass: u64,
    job: Option<Arc<Mutex<Option<Result<Event, String>>>>>,
}

impl Settings {
    fn load() -> Self {
        let value: serde_json::Value = fs::read(crate::store::data_dir().join("moonlight.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            host: value["host"].as_str().unwrap_or_default().into(),
            app: value["app"].as_str().unwrap_or("Desktop").into(),
            executable: value["executable"].as_str().unwrap_or_default().into(),
            identity: value["identity"].as_str().unwrap_or_default().into(),
            ..Self::default()
        }
    }

    fn save(&self) -> Result<(), String> {
        let dir = crate::store::data_dir();
        let value = serde_json::json!({"host": self.host.trim(), "app": self.app.trim(), "executable": self.executable.trim(), "identity": self.identity});
        fs::create_dir_all(&dir)
            .and_then(|_| fs::write(dir.join("moonlight.json"), value.to_string()))
            .map_err(|err| format!("无法保存设置：{err}"))
    }

    fn engine(&self) -> Result<PathBuf, String> {
        if !self.executable.trim().is_empty() {
            let path = PathBuf::from(self.executable.trim());
            if path.is_absolute()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.eq_ignore_ascii_case("Moonlight.exe"))
                && path.is_file()
            {
                return Ok(path);
            }
            return Err("请填写串流引擎可执行文件的完整本地路径".into());
        }
        if let Some(path) = env::current_exe()
            .ok()
            .and_then(|p| {
                p.parent()
                    .map(|dir| dir.join("engines/Moonlight/Moonlight.exe"))
            })
            .filter(|p| p.is_file())
        {
            return Ok(path);
        }
        ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
            .iter()
            .filter_map(env::var_os)
            .map(|dir| PathBuf::from(dir).join("Moonlight Game Streaming/Moonlight.exe"))
            .find(|path| path.is_file())
            .ok_or_else(|| "未找到串流引擎。请修复安装，或指定引擎可执行文件。".into())
    }
}

fn valid_host(host: &str) -> bool {
    endpoint::parse(host, Some(47989)).is_some()
}

use crate::video_settings::VideoSettings;

struct StreamOptions<'a> {
    app: &'a str,
    video: VideoSettings,
    source: Option<(u32, u32)>,
}

fn dimensions(edge: u16, source: Option<(u32, u32)>) -> String {
    let (width, height) = source.filter(|(w, h)| *w > 0 && *h > 0).unwrap_or((16, 9));
    let longest = u64::from(width.max(height));
    let even = |side| ((u64::from(side) * u64::from(edge) + longest) / (2 * longest)).max(1) * 2;
    format!("{}x{}", even(width), even(height))
}

fn profile_root() -> PathBuf {
    crate::store::data_dir().join("moonlight-client")
}

// Mirror Qt's QSettings array selection. This is only a launch hint. The engine
// must still authenticate the peer with its own certificate and check pairing.
fn paired(ini: &str, identity: &str) -> bool {
    let mut section = "";
    let mut entries = [
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
    ];
    let mut sizes = [0usize; 2];
    for line in ini.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let i = match section {
            "[hosts]" => 0,
            "[hostsbackup]" => 1,
            _ => continue,
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if key == "size" {
            sizes[i] = value.parse().unwrap_or(0);
            continue;
        }
        let Some((index, field)) = key.split_once('\\') else {
            continue;
        };
        if index != "1" {
            continue;
        }
        if matches!(field, "uuid" | "srvcert") {
            entries[i].insert(field, value);
        }
    }
    // Several saved hosts may share the same loopback address. Never let the
    // address-based CLI select an ambiguous record from the legacy profile.
    let i = usize::from(sizes[1] > 0);
    sizes[i] == 1
        && !identity.is_empty()
        && entries[i]
            .get("uuid")
            .is_some_and(|v| v.eq_ignore_ascii_case(identity))
        && entries[i].get("srvcert").is_some_and(|v| {
            v.contains("-----BEGIN CERTIFICATE-----") && v.contains("-----END CERTIFICATE-----")
        })
}

fn has_pairing(profile: &std::path::Path, identity: &str) -> bool {
    let ini = profile.join("Moonlight Game Streaming Project/Moonlight.ini");
    fs::read_to_string(ini).is_ok_and(|text| paired(&text, identity))
}

fn session_profile(device: &str, identity: &str, pairing: bool) -> Result<PathBuf, String> {
    use sha2::{Digest, Sha256};
    let root = profile_root();
    let local = root
        .join("devices")
        .join(hex::encode(Sha256::digest(device.as_bytes())))
        .join(hex::encode(Sha256::digest(
            identity.to_ascii_lowercase().as_bytes(),
        )));
    if has_pairing(&local, identity) {
        return Ok(local);
    }
    if !pairing && has_pairing(&root, identity) {
        return Ok(root);
    }
    if pairing {
        return Ok(local);
    }
    Err(
        "尚未找到与此主机匹配的配对记录。请核对设备后请求电脑确认，或选择手动 PIN 配对。"
            .into(),
    )
}

use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::Child,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ScreenToClient,
    System::JobObjects::*,
    UI::{
        Input::KeyboardAndMouse::{GetFocus, SetFocus},
        WindowsAndMessaging::*,
    },
};

// Also applies when the tray quits with process::exit, bypassing Rust Drop.
fn contain(child: &Child) -> std::io::Result<OwnedHandle> {
    unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(handle);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(job)
    }
}

fn belongs(hwnd: HWND, pid: u32) -> bool {
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut owner) != 0 && owner == pid }
}

// v6.2 app/streaming/session.cpp creates a resizable SDL window, distinct
// from Qt menus, progress, errors and pairing. Never match by title alone.
fn playback(hwnd: HWND, pid: u32) -> bool {
    if !belongs(hwnd, pid) {
        return false;
    }
    unsafe {
        let mut buf = [0u16; 512];
        let len = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if !matches!(
            String::from_utf16_lossy(&buf[..len as usize]).as_str(),
            "SDL_app" | "SDL3_app"
        ) {
            return false;
        }
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..len as usize])
            .strip_suffix(" - Moonlight")
            .is_some_and(|host| !host.trim().is_empty())
    }
}

fn find_window(pid: u32) -> Option<HWND> {
    struct Search {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: isize) -> i32 {
        let search = &mut *(data as *mut Search);
        if playback(hwnd, search.pid)
            && IsWindowVisible(hwnd) != 0
            && GetWindow(hwnd, GW_OWNER).is_null()
            && GetWindowLongW(hwnd, GWL_STYLE) as u32 & (WS_CHILD | WS_THICKFRAME) == WS_THICKFRAME
        {
            if search.found.is_some() {
                search.found = None;
                return 0;
            }
            search.found = Some(hwnd);
        }
        1
    }
    let mut search = Search { pid, found: None };
    unsafe {
        EnumWindows(Some(visit), (&mut search as *mut Search) as isize);
    }
    search.found
}

struct Running {
    child: Child,
    _job: OwnedHandle,
    _lease: Arc<()>,
    // None identifies an address-only launch, independent of a route.
    started: Option<Instant>,
    pairing: bool,
    launched: Instant,
    window: Option<isize>,
    shown: bool,
    focus_on_show: bool,
    sidebar_open: bool,
    bridge: bool,
    video: Option<VideoSettings>,
}

#[derive(Default)]
pub(crate) struct Player {
    root: Option<isize>,
    rendered: bool,
    presented: bool,
    fullscreen: bool,
    running: Option<Running>,
    retiring: std::sync::Weak<()>,
}

impl Player {
    pub(crate) fn set_frame(&mut self, frame: &eframe::Frame) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        self.rendered = false;
        self.presented = false;
        self.root = frame.window_handle().ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
            _ => None,
        });
    }

    // The network tick also runs while the tray is hidden. Do not call
    // synchronous window APIs on that worker while it holds the app lock.
    pub(crate) fn check_session(&mut self, session: Option<Instant>) {
        if self.running.as_ref().is_some_and(|r| r.started != session) {
            self.shutdown();
        }
    }

    pub(crate) fn finish_frame(&mut self, session: Option<Instant>) {
        self.check_session(session);
        if let Some(run) = &mut self.running {
            if !self.rendered {
                // A stream may finish connecting while a lock overlay is up.
                // Adopt it hidden until the session actually draws again.
                if !run.pairing && run.window.is_none() && run.poll(self.root).is_err() {
                    self.shutdown();
                    return;
                }
                run.hide();
            }
        }
    }

    pub(crate) fn shutdown(&mut self) {
        // Closing the last job handle stops only our own child.
        self.running = None;
    }

    pub(crate) fn active(&self) -> bool {
        self.running.is_some()
    }

    pub(crate) fn stop(&mut self) {
        if let Some(mut run) = self.running.take() {
            run.hide();
            if let Some(hwnd) = run.owned_window() {
                unsafe {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                self.retiring = Arc::downgrade(&run._lease);
                // Give SDL a bounded opportunity to cleanly close the stream.
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        if !matches!(run.child.try_wait(), Ok(None)) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    drop(run);
                });
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Phase {
    Pairing,
    Waiting,
    Embedded,
}

impl Running {
    fn owned_window(&self) -> Option<HWND> {
        let hwnd = self.window? as HWND;
        playback(hwnd, self.child.id()).then_some(hwnd)
    }

    fn hide(&mut self) {
        if self.shown {
            if let Some(hwnd) = self.owned_window() {
                unsafe {
                    if GetFocus() == hwnd {
                        SetFocus(GetParent(hwnd));
                    }
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
            self.shown = false;
        }
    }

    fn poll(&mut self, root: Option<isize>) -> Result<Phase, String> {
        if let Some(status) = self
            .child
            .try_wait()
            .map_err(|e| format!("检查引擎失败：{e}"))?
        {
            return Err(
                match (self.pairing, status.success(), self.window.is_some()) {
                    (true, true, _) => "配对窗口已关闭。配对成功后请点击“开始串流”。".into(),
                    (false, true, true) => "串流已结束。".into(),
                    _ => format!("串流引擎已退出（{status}），请检查配对与主机状态。"),
                },
            );
        }
        if self.pairing {
            return Ok(Phase::Pairing);
        }
        let parent = root.ok_or("无法取得主窗口，已停止播放。")? as HWND;
        if !belongs(parent, std::process::id()) {
            return Err("主窗口已关闭。".into());
        }
        if self.window.is_some() {
            let hwnd = self.owned_window().ok_or("播放窗口已关闭。")?;
            if unsafe { GetParent(hwnd) } != parent {
                return Err("播放窗口已脱离主窗口。".into());
            }
            return Ok(Phase::Embedded);
        }
        let Some(hwnd) = find_window(self.child.id()) else {
            if self.launched.elapsed() > Duration::from_secs(60) {
                return Err("未找到可嵌入的播放窗口，请检查串流引擎与连接。".into());
            }
            return Ok(Phase::Waiting);
        };
        if !playback(hwnd, self.child.id()) {
            return Ok(Phase::Waiting);
        }
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let child = (style
                & !(WS_POPUP | WS_OVERLAPPEDWINDOW | WS_MAXIMIZE | WS_MINIMIZE | WS_VISIBLE))
                | WS_CHILD;
            ShowWindow(hwnd, SW_HIDE);
            if SetWindowLongW(hwnd, GWL_STYLE, child as i32) == 0 {
                return Err("无法切换播放窗口样式。".into());
            }
            // A top-level window can have a null previous parent on success.
            SetParent(hwnd, parent);
            if GetParent(hwnd) != parent || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CHILD == 0 {
                return Err("无法嵌入播放窗口，请检查引擎权限及显示缩放。".into());
            }
        }
        self.window = Some(hwnd as isize);
        Ok(Phase::Embedded)
    }
}

fn pixels(rect: egui::Rect, scale: f32, client: RECT) -> [i32; 4] {
    let px = |v: f32, limit: i32| ((v * scale).round() as i32).clamp(0, limit.max(0));
    let x = px(rect.left(), client.right);
    let y = px(rect.top(), client.bottom);
    [
        x,
        y,
        px(rect.right(), client.right) - x,
        px(rect.bottom(), client.bottom) - y,
    ]
}

impl Player {
    pub(crate) fn poll(&mut self, started: Option<Instant>) -> Result<Option<Phase>, String> {
        let Some(run) = &mut self.running else {
            return Ok(None);
        };
        if run.started != started {
            self.shutdown();
            return Ok(None);
        }
        match run.poll(self.root) {
            Ok(phase) => {
                if phase == Phase::Waiting {
                    self.rendered = true;
                }
                Ok(Some(phase))
            }
            Err(e) => {
                self.shutdown();
                Err(e)
            }
        }
    }

    pub(crate) fn direct_active(&self) -> bool {
        self.running.as_ref().is_some_and(|r| r.started.is_none())
    }

    pub(crate) fn report_direct(ui: &egui::Ui, message: String) {
        let id = egui::Id::new("moonlight_settings");
        ui.data_mut(|data| {
            if let Some(mut state) = data.get_temp::<Settings>(id) {
                state.status = message;
                data.insert_temp(id, state);
            }
        });
        ui.ctx().request_repaint();
    }

    pub(crate) fn use_custom_direct_quality(ui: &egui::Ui) {
        let id = egui::Id::new("moonlight_settings").with("stream-preset");
        ui.data_mut(|data| data.insert_temp(id, 0usize));
    }

    pub(crate) fn current_quality(&self) -> Option<VideoSettings> {
        self.running.as_ref()?.video
    }

    pub(crate) fn uses_bridge(&self) -> bool {
        self.running.as_ref().is_some_and(|run| run.bridge)
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.running.as_ref().map(|run| run.launched.elapsed()).unwrap_or_default()
    }

    pub(crate) fn present_controls(&mut self) {
        self.presented = true;
    }

    pub(crate) fn sidebar_open(&self) -> bool {
        self.running.as_ref().is_some_and(|run| run.sidebar_open)
    }

    pub(crate) fn toggle_sidebar(&mut self) {
        if let Some(run) = &mut self.running {
            run.sidebar_open = !run.sidebar_open;
        }
    }

    pub(crate) fn fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub(crate) fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        ctx.request_repaint();
    }

    pub(crate) fn finish_presentation(&mut self, ctx: &egui::Context) {
        if self.fullscreen && (!self.presented || !self.active()) {
            self.toggle_fullscreen(ctx);
        }
    }

    pub(crate) fn local_focused(&self) -> bool {
        self.root.is_some_and(|root| unsafe {
            let root = root as HWND;
            GetForegroundWindow() == root && GetFocus() == root
        })
    }

    pub(crate) fn focus_menu(&mut self) {
        if let (Some(root), Some(run)) = (self.root, &mut self.running) {
            let root = root as HWND;
            unsafe {
                if GetForegroundWindow() == root {
                    SetFocus(root);
                    run.focus_on_show = false;
                }
            }
        }
    }

    pub(crate) fn focus_video(&self) {
        if let (Some(root), Some(run)) = (self.root, &self.running) {
            if let Some(hwnd) = run.owned_window().filter(|_| run.shown) {
                unsafe {
                    let root = root as HWND;
                    if GetForegroundWindow() == root && GetParent(hwnd) == root {
                        SetFocus(hwnd);
                    }
                }
            }
        }
    }

    pub(crate) fn draw(&mut self, ui: &egui::Ui, area: egui::Rect) -> Result<(), String> {
        let (Some(run), Some(root)) = (&mut self.running, self.root) else {
            return Ok(());
        };
        let root = root as HWND;
        let hwnd = run.owned_window().ok_or("播放窗口已关闭。")?;
        let area = area.intersect(ui.clip_rect());
        let mut client: RECT = unsafe { std::mem::zeroed() };
        unsafe {
            if GetParent(hwnd) != root
                || IsIconic(root) != 0
                || IsWindowVisible(root) == 0
                || GetClientRect(root, &mut client) == 0
            {
                return Ok(());
            }
            let [x, y, w, h] = pixels(area, ui.ctx().pixels_per_point(), client);
            if w <= 0 || h <= 0 {
                return Ok(());
            }
            let mut actual: RECT = std::mem::zeroed();
            let mut pos = POINT { x: 0, y: 0 };
            if GetWindowRect(hwnd, &mut actual) != 0 {
                pos.x = actual.left;
                pos.y = actual.top;
                ScreenToClient(root, &mut pos);
            }
            if !run.shown
                || [
                    pos.x,
                    pos.y,
                    actual.right - actual.left,
                    actual.bottom - actual.top,
                ] != [x, y, w, h]
            {
                if SetWindowPos(
                    hwnd,
                    HWND_TOP,
                    x,
                    y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
                ) == 0
                {
                    return Err("无法调整播放窗口。".into());
                }
                if run.focus_on_show && GetForegroundWindow() == root {
                    SetFocus(hwnd);
                }
                run.focus_on_show = false;
            }
        }
        run.shown = true;
        self.rendered = true;
        Ok(())
    }
}

fn engine_command(
    executable: PathBuf,
    profile: PathBuf,
    host: &str,
    stream: Option<StreamOptions>,
) -> Result<Command, String> {
    let mut command = Command::new(executable);
    command.current_dir(profile);
    if let Some(options) = stream {
        let app = options.app.trim();
        if app.is_empty() || app.starts_with('-') || app.chars().any(char::is_control) {
            return Err("请输入主机发布的应用名称".into());
        }
        let (edge, kbps, fps, _, _) = options.video.limits();
        command.args([
            "stream",
            host,
            app,
            "--resolution",
            &dimensions(edge, options.source),
            "--bitrate",
            &kbps.to_string(),
            "--fps",
            &fps.to_string(),
        ]);
    } else {
        command.args(["pair", host]);
    }
    Ok(command)
}

fn windowed(command: &mut Command) {
    command.args(["--display-mode", "windowed"]);
}

fn launch(
    settings: &Settings,
    host: &str,
    profile: PathBuf,
    stream: Option<StreamOptions>,
    player: &mut Player,
    started: Option<Instant>,
) -> Result<(), String> {
    if player.active() || player.retiring.upgrade().is_some() {
        return Err("已有配对或串流正在运行，请先结束或稍后重试。".into());
    }
    if stream.is_some() && player.root.is_none() {
        return Err("无法取得主窗口，未启动播放。".into());
    }
    let host = host.trim();
    if !valid_host(host) {
        return Err("请输入串流主机的 IP 地址或主机名，可附端口".into());
    }
    let executable = settings.engine()?;
    // Qt 6.1/6.2 select portable mode from portable.dat in the *working directory*.
    // Keep this integration's pairing keys writable for non-admin users and separate from Qt's regular profile.
    fs::create_dir_all(&profile)
        .and_then(|_| {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(profile.join("portable.dat"))
        })
        .map_err(|e| format!("无法准备串流引擎的本地配对目录：{e}"))?;
    let pairing = stream.is_none();
    let video = stream.as_ref().map(|stream| stream.video);
    let mut command = engine_command(executable, profile, host, stream)?;
    if !pairing {
        windowed(&mut command);
        playback::configure(&mut command);
    }
    let mut process = command
        .spawn()
        .map_err(|err| format!("无法启动串流引擎：{err}"))?;

    let job = contain(&process).map_err(|err| {
        let _ = process.kill();
        let _ = process.wait();
        format!("无法管理播放进程，已停止启动：{err}")
    })?;
    let lease = Arc::new(());

    player.running = Some(Running {
        child: process,
        _job: job,
        _lease: lease,
        started,
        pairing,
        launched: Instant::now(),
        window: None,
        shown: false,
        focus_on_show: true,
        sidebar_open: true,
        bridge: started.is_some() && host == sunshine_route::BRIDGE,
        video,
    });

    Ok(())
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Target {
    pub identity: String,
    address: String,
}

fn binding_path(device: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    profile_root()
        .join("devices")
        .join(hex::encode(Sha256::digest(device.as_bytes())))
        .join("confirmed-host")
}

pub(crate) fn confirm_host(device: &str, identity: &str) -> Result<(), String> {
    session_profile(device, identity, false)?;
    crate::store::write_atomic(&binding_path(device), identity.as_bytes())
        .map_err(|e| format!("无法保存设备绑定：{e}"))
}

pub(crate) fn launch_session(
    player: &mut Player,
    started: Instant,
    device: &str,
    target: &Target,
    pairing: bool,
    video: VideoSettings,
) -> Result<(), String> {
    let settings = Settings::load();
    let profile = session_profile(device, &target.identity, pairing)?;
    launch(
        &settings,
        &target.address,
        profile,
        (!pairing).then_some(StreamOptions {
            app: &settings.app,
            video,
            source: None,
        }),
        player,
        Some(started),
    )
}

pub(crate) fn app_pairing_available() -> bool { pair_helper::available() }

pub(crate) fn pair_approved_target(
    device: &str,
    target: &Target,
    live: impl Fn() -> bool,
    request: impl FnOnce() -> Result<crate::net::session::PairingTicket, String>,
) -> Result<(), String> {
    if target.address != sunshine_route::BRIDGE || !live() || !app_pairing_available() {
        return Err("应用内配对需要当前已获批的串流通道".into());
    }
    let profile = session_profile(device, &target.identity, true)?;
    if has_pairing(&profile, &target.identity) { return Ok(()); }
    fs::create_dir_all(&profile).and_then(|_| fs::OpenOptions::new()
        .create(true).append(true).open(profile.join("portable.dat")))
        .map_err(|err| format!("无法准备本地配对目录：{err}"))?;
    let ticket = request()?;
    pair_helper::run(&profile, &target.identity, ticket.request, ticket.pin, ticket.certificate,
        || live() && Instant::now() < ticket.deadline)?;
    if !live() || !has_pairing(&profile, &target.identity) {
        return Err("串流通道已断开或配对记录未保存".into());
    }
    ticket.complete();
    Ok(())
}

fn check_identity(expected: &str, identity: &str) -> Result<(), String> {
    if !expected.is_empty() && !expected.eq_ignore_ascii_case(identity) {
        return Err(format!("当前主机标识 {identity} 与此设备已确认的标识 {expected} 不符，已停止启动。请与对方核对设备。"));
    }
    Ok(())
}

pub(crate) fn select_target(
    device: &str,
    hosts: &[String],
    mode: &str,
    pairing: bool,
    bridge: impl FnOnce() -> Result<(), String>,
) -> Result<String, String> {
    if sunshine_route::locked(mode) {
        return Err("强制指定中继时无法使用外部串流引擎。".into());
    }
    let expected = match fs::read_to_string(binding_path(device)) {
        Ok(id) if !id.is_empty() => id,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        _ => return Err("无法读取此设备的主机绑定，已停止启动。".into()),
    };
    // Only a user-confirmed device binding can authorize candidate selection.
    // The manual settings page has a separate, global address book entry.
    if !pairing && !expected.is_empty() && session_profile(device, &expected, false).is_ok() {
        let mut candidates = hosts.to_vec();
        let saved = Settings::load();
        if saved.identity.eq_ignore_ascii_case(&expected)
            && valid_host(&saved.host)
            && !candidates.contains(&saved.host)
        {
            candidates.insert(0, saved.host);
        }
        if let Some(address) = sunshine_route::direct(&candidates, mode, &expected) {
            return serde_json::to_string(&Target {
                identity: expected,
                address,
            })
            .map_err(|e| e.to_string());
        }
    }
    bridge().map_err(|e| {
        if e.contains("绑定失败") {
            format!("本机串流端口不可用。请检查本机共享服务或其他串流会话，释放端口后重试。{e}")
        } else {
            display_error(e)
        }
    })?;
    let identity = sunshine_route::probe(sunshine_route::BRIDGE).map_err(display_error)?;
    check_identity(&expected, &identity)?;
    serde_json::to_string(&Target {
        identity,
        address: sunshine_route::BRIDGE.into(),
    })
    .map_err(|e| e.to_string())
}

fn display_error(e: String) -> String {
    e.replace("Sunshine", "串流服务")
        .replace("Moonlight", "串流引擎")
}

#[derive(Clone)]
enum Event {
    Identity(String, String),
    Ready(String, Option<VideoSettings>),
}

impl Settings {
    fn start(
        &mut self,
        ui: &egui::Ui,
        work: impl FnOnce() -> Result<Event, String> + Send + 'static,
    ) {
        let result = Arc::new(Mutex::new(None));
        self.job = Some(result.clone());
        self.status = "正在检查串流主机…".into();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            *result.lock().unwrap() = Some(work());
            ctx.request_repaint();
        });
    }
}

pub(crate) fn settings(
    ui: &mut egui::Ui,
    hosts: &[String],
    mode: &str,
    video: VideoSettings,
    player: &mut Player,
) {
    let id = egui::Id::new("moonlight_settings");
    let mut state = ui.data(|d| d.get_temp::<Settings>(id)).unwrap_or_else(|| {
        let mut settings = Settings::load();
        if settings.host.is_empty() {
            settings.host = hosts.first().cloned().unwrap_or_default();
        }
        settings
    });
    let pass = ui.ctx().cumulative_pass_nr();
    if state.job.is_some()
        && (pass > state.last_pass.saturating_add(1) || sunshine_route::locked(mode))
    {
        // Never launch a delayed probe when the settings page is reopened.
        state.job = None;
        state.status = "地址检查已取消，请重试。".into();
    }
    state.last_pass = pass;
    let result = state
        .job
        .as_ref()
        .and_then(|job| job.lock().unwrap().take());
    if let Some(result) = result {
        state.job = None;
        match result {
            Ok(Event::Identity(host, id)) => {
                state.pending = Some((host, id));
                state.status.clear();
            }
            Ok(Event::Ready(host, video)) => {
                let stream = video.map(|video| StreamOptions {
                    app: &state.app,
                    video,
                    source: None,
                });
                match launch(&state, &host, profile_root(), stream, player, None) {
                    Ok(()) => {
                        state.status.clear();
                        ui.data_mut(|d| d.insert_temp(id, state));
                        ui.ctx().request_repaint();
                        return;
                    }
                    Err(e) => state.status = display_error(e),
                }
            }
            Err(err) => state.status = display_error(err),
        }
    }
    if state.job.is_some() {
        ui.disable();
    }
    ui.strong("主机地址");
    if ui
        .add(
            egui::TextEdit::singleline(&mut state.host)
                .hint_text("IP 或域名")
                .desired_width(f32::INFINITY),
        )
        .changed()
    {
        state.pending = None;
        state.identity.clear();
        state.status.clear();
    }
    if state.identity.is_empty() {
        ui.small("首次连接请读取主机标识，与对方核对后绑定。");
    }
    ui.label(format!(
        "已绑定主机标识：{}",
        if state.identity.is_empty() {
            "尚未确认"
        } else {
            &state.identity
        }
    ));
    if sunshine_route::locked(mode) {
        ui.label(
            "强制指定中继时已禁用串流引擎：官方引擎可能重选已保存的主机地址。可使用轻舟会话。",
        );
    }
    let direct_allowed = !sunshine_route::locked(mode) && state.job.is_none();
    if ui
        .add_enabled(direct_allowed, egui::Button::new("读取主机标识"))
        .clicked()
    {
        let host = state.host.trim().to_owned();
        state.pending = None;
        state.start(ui, move || {
            sunshine_route::probe(&host).map(|id| Event::Identity(host, id))
        });
    }
    if let Some((host, id)) = state.pending.clone() {
        if host == state.host.trim() && direct_allowed {
            ui.label(format!("{host} 返回 {id}。请与受信串流主机核对。"));
            if ui.button("确认并绑定此主机").clicked() {
                state.identity = id;
                state.status = state
                    .save()
                    .map(|_| "主机标识已保存".into())
                    .unwrap_or_else(|e| e);
                state.pending = None;
            }
        }
    }
    let preset_id = id.with("stream-preset");
    let mut preset = ui.data(|d| d.get_temp::<usize>(preset_id)).unwrap_or(1);
    ui.horizontal_wrapped(|ui| {
        for (i, label) in ["自定义", "局域网 1080p60", "公网 720p60"]
            .iter()
            .enumerate()
        {
            if ui.selectable_label(preset == i, *label).clicked() {
                preset = i;
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(preset_id, preset));
    let video = video.streaming_preset(preset);
    let (edge, kbps, fps, _, _) = video.limits();
    ui.label(format!(
        "串流目标：{} · {} Kbps · {} fps",
        dimensions(edge, None),
        kbps,
        fps
    ));
    ui.collapsing("键盘、鼠标与性能统计", playback_controls);
    ui.collapsing("应用与安装位置", |ui| {
        ui.label("串流应用名称");
        ui.text_edit_singleline(&mut state.app);
        ui.label("自定义播放程序路径（可选）");
        ui.text_edit_singleline(&mut state.executable);
    });
    ui.small("首次配对时，请在被控电脑的共享页面输入配对窗口显示的 PIN。已配对可直接开始串流。");
    ui.horizontal_wrapped(|ui| {
        if ui.button("保存").clicked() {
            state.status = state
                .save()
                .map(|_| "设置已保存".into())
                .unwrap_or_else(|e| e);
        }
        for (label, streaming) in [("配对主机", false), ("直连串流", true)] {
            if ui
                .add_enabled(direct_allowed, egui::Button::new(label))
                .clicked()
            {
                if let Err(err) = state.save() {
                    state.status = err;
                    continue;
                }
                let settings = state.clone();
                let mut candidates = hosts.to_vec();
                if valid_host(state.host.trim())
                    && !candidates.iter().any(|addr| addr == state.host.trim())
                {
                    candidates.insert(0, state.host.trim().to_owned());
                }
                let mode = mode.to_owned();
                state.start(ui, move || {
                    let host = if settings.identity.is_empty()
                        && !streaming
                        && valid_host(&settings.host)
                    {
                        settings.host.clone()
                    } else {
                        sunshine_route::direct(&candidates, &mode, &settings.identity)
                            .ok_or("请确认主机标识及候选地址；也可从已连接的轻舟会话使用专用通道")?
                    };
                    Ok(Event::Ready(host, streaming.then_some(video)))
                });
            }
        }
    });
    if !state.status.is_empty() {
        ui.label(&state.status);
    }
    ui.data_mut(|d| d.insert_temp(id, state));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_uses_physical_edges_and_clips_to_client() {
        let area = egui::Rect::from_min_max(egui::pos2(1.0, 31.0), egui::pos2(801.0, 601.0));
        let client = RECT {
            left: 0,
            top: 0,
            right: 1200,
            bottom: 900,
        };
        assert_eq!(pixels(area, 1.5, client), [2, 47, 1198, 853]);
        assert_eq!(pixels(area, 1.0, client), [1, 31, 800, 570]);
    }

    // A separate test process pumps real Win32 windows off screen. No engine,
    // network, settings, foreground activation or interactive desktop required.
    unsafe fn fixture_window(class: &str, title: &str) -> HWND {
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
        let class = wide(class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            wide(title).as_ptr(),
            WS_OVERLAPPEDWINDOW,
            -30000,
            -30000,
            640,
            480,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        assert!(!hwnd.is_null(), "{}", std::io::Error::last_os_error());
        hwnd
    }

    #[test]
    fn window_fixture() {
        if std::env::var_os("QZ_CHILD_WINDOW_FIXTURE").is_none() {
            return;
        }
        unsafe {
            let class = "SDL_app".encode_utf16().chain([0]).collect::<Vec<_>>();
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(DefWindowProcW);
            wc.lpszClassName = class.as_ptr();
            assert_ne!(RegisterClassW(&wc), 0);
            let menu = fixture_window("STATIC", "menu - Moonlight");
            let splash = fixture_window("SDL_app", "Moonlight");
            let stream = fixture_window("SDL_app", "test - Moonlight");
            for hwnd in [menu, splash, stream] {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(10) && IsWindow(stream) != 0 {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn owns_only_spawned_playback_and_cleans_up_on_disconnect() {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "moonlight::tests::window_fixture"]);
        // The panic-abort test harness otherwise launches a grandchild,
        // which would own the fixture HWND instead of the process under test.
        if cfg!(panic = "abort") {
            command
                .args(["-Z", "unstable-options", "--force-run-in-process"])
                .env("RUSTC_BOOTSTRAP", "1");
        }
        let child = command.env("QZ_CHILD_WINDOW_FIXTURE", "1").spawn().unwrap();
        let job = contain(&child).unwrap();
        let pid = child.id();
        let started = Instant::now();
        let root = unsafe { fixture_window("STATIC", "parent") };
        let mut player = Player {
            root: Some(root as isize),
            running: Some(Running {
                child,
                _job: job,
                _lease: Arc::new(()),
                started: Some(started),
                pairing: true,
                launched: started,
                window: None,
                shown: false,
                focus_on_show: true,
                sidebar_open: true,
                bridge: true,
                video: None,
            }),
            ..Default::default()
        };
        let hwnd = loop {
            if let Some(hwnd) = find_window(pid) {
                break hwnd;
            }
            assert!(started.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(!playback(hwnd, std::process::id()));
        assert!(matches!(
            player.poll(Some(started)),
            Ok(Some(Phase::Pairing))
        ));
        assert!(unsafe { GetParent(hwnd) }.is_null());
        player.running.as_mut().unwrap().pairing = false;
        assert!(matches!(
            player.poll(Some(started)),
            Ok(Some(Phase::Embedded))
        ));
        assert_eq!(unsafe { GetParent(hwnd) }, root);
        unsafe { ShowWindow(root, SW_SHOWNOACTIVATE) };
        let ctx = egui::Context::default();
        for width in [320.0, 500.0] {
            let frame = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))),
                ..Default::default()
            };
            let _ = ctx.run(frame, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    let area = egui::Rect::from_min_size(egui::pos2(0.0, 32.0), egui::vec2(width, 240.0));
                    player.draw(ui, area).unwrap();
                });
            });
            let mut native: RECT = unsafe { std::mem::zeroed() };
            assert_ne!(unsafe { GetWindowRect(hwnd, &mut native) }, 0);
            assert_eq!(native.right - native.left, width as i32);
            assert_eq!(native.bottom - native.top, 240);
        }
        player.finish_frame(Some(started));
        assert!(player.active());
        player.finish_frame(None);
        assert!(!player.active());
        let deadline = Instant::now() + Duration::from_secs(3);
        while belongs(hwnd, pid) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        unsafe {
            DestroyWindow(root);
        }
    }
    #[test]
    fn official_commands_share_profile_and_do_not_supply_a_pin() {
        let profile = PathBuf::from("isolated");
        let host = "127.0.0.1:47989";
        let args = |opts| {
            let cmd = engine_command("unused".into(), profile.clone(), host, opts).unwrap();
            assert_eq!(cmd.get_current_dir(), Some(profile.as_path()));
            cmd.get_args()
                .map(|s| s.to_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(args(None), ["pair", host]);
        let mut cmd = Command::new("unused");
        windowed(&mut cmd);
        assert!(cmd.get_args().eq(["--display-mode", "windowed"]));
        let options = StreamOptions {
            app: "My Desktop",
            video: VideoSettings::default().streaming_preset(1),
            source: None,
        };
        assert_eq!(
            args(Some(options)),
            [
                "stream",
                host,
                "My Desktop",
                "--resolution",
                "1920x1080",
                "--bitrate",
                "20000",
                "--fps",
                "60"
            ]
        );
    }
    #[test]
    fn pairing_requires_certificate_for_the_same_unique_host() {
        let host = "size=1
1\\uuid=abc
1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----\\nfixture\\n-----END CERTIFICATE-----)";
        let ini = format!(
            "[hosts]
{host}
"
        );
        assert!(paired(&ini, "ABC"));
        assert!(!paired(&ini, "other"));
        assert!(!paired(&ini.replace("1\\srvcert", "2\\srvcert"), "abc"));
        assert!(!paired(&ini.replace("size=1", "size=2"), "abc"));
        assert!(!paired(
            &format!(
                "{ini}[hostsbackup]
size=1
1\\uuid=other"
            ),
            "abc"
        ));
        assert!(paired(
            &format!(
                "[hostsbackup]
{host}"
            ),
            "abc"
        ));
    }
    #[test]
    fn device_binding_rejects_a_different_host() {
        assert!(check_identity("abc", "ABC").is_ok());
        assert!(check_identity("abc", "other").is_err());
    }
    #[test]
    fn external_engine_cannot_escape_a_forced_relay() {
        let error = select_target("device", &[], "forced_relay", false, || {
            panic!("must not open bridge")
        })
        .unwrap_err();
        assert!(error.contains("强制指定中继"));
    }
    #[test]
    fn streaming_presets_do_not_mutate_remote_desktop_settings() {
        let original = VideoSettings::default();
        let (edge, kbps, fps, ..) = original.streaming_preset(1).limits();
        assert_eq!(
            (dimensions(edge, None), kbps, fps),
            ("1920x1080".into(), 20_000, 60)
        );
        let (edge, kbps, fps, ..) = original.streaming_preset(2).limits();
        assert_eq!(
            (dimensions(edge, None), kbps, fps),
            ("1280x720".into(), 5_000, 60)
        );
        assert_eq!(
            original.streaming_preset(0).limits(),
            VideoSettings::default().limits()
        );
    }
    #[test]
    fn cli_resolution_preserves_source_aspect_and_even_dimensions() {
        assert_eq!(dimensions(1920, None), "1920x1080");
        assert_eq!(dimensions(1280, Some((900, 1600))), "720x1280");
        assert_eq!(dimensions(2560, Some((1920, 1200))), "2560x1600");
    }
    #[test]
    fn sunshine_targets() {
        for host in [
            "127.0.0.1:47989",
            "games-pc",
            "pc.tailnet.ts.net",
            "::1",
            "[fd7a::1]:47989",
        ] {
            assert!(valid_host(host), "{host}");
        }
        for host in [
            "",
            "-help",
            "https://host",
            "alice:password@host",
            "host:65536",
            "host:0",
            "host:1/path",
        ] {
            assert!(!valid_host(host), "{host}");
        }
    }
}
