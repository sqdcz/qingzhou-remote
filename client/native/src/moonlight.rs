//! Moonlight Qt v6.1.0 and v6.2.0: app/cli/commandlineparser.cpp, gui/CliPair.qml, wix/Moonlight/Product.wxs.
use std::{
    env, fs,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
};

use qzoj_proto::{endpoint, sunshine_route};

#[derive(Clone, Default)]
struct Settings {
    host: String,
    app: String,
    executable: String,
    status: String,
    identity: String,
    pending: Option<(String, String)>,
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
        "尚未找到与此主机匹配的配对记录。请点击“配对此设备”，核对设备后让对方输入窗口中的 PIN。"
            .into(),
    )
}

static ENGINE: Mutex<Option<std::process::Child>> = Mutex::new(None);

fn ensure_idle(child: &mut Option<std::process::Child>) -> Result<(), String> {
    if let Some(process) = child {
        if process
            .try_wait()
            .map_err(|e| format!("无法检查串流窗口：{e}"))?
            .is_none()
        {
            return Err("已有配对或串流窗口正在运行，请先在该窗口完成操作并退出。".into());
        }
        *child = None;
    }
    Ok(())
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

fn launch(
    settings: &Settings,
    host: &str,
    profile: PathBuf,
    stream: Option<StreamOptions>,
) -> Result<(), String> {
    let mut child = ENGINE.lock().unwrap();
    ensure_idle(&mut child)?;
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
    let mut command = engine_command(executable, profile, host, stream)?;
    *child = Some(
        command
            .spawn()
            .map_err(|err| format!("无法启动串流引擎：{err}"))?,
    );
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
    )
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
    Launched,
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

pub(crate) fn settings(ui: &mut egui::Ui, hosts: &[String], mode: &str, video: VideoSettings) {
    let id = egui::Id::new("moonlight_settings");
    let mut state = ui.data(|d| d.get_temp::<Settings>(id)).unwrap_or_else(|| {
        let mut settings = Settings::load();
        if settings.host.is_empty() {
            settings.host = hosts.first().cloned().unwrap_or_default();
        }
        settings
    });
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
            Ok(Event::Launched) => state.status = "已启动串流引擎，请在其窗口查看连接结果".into(),
            Err(err) => state.status = display_error(err),
        }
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
                    launch(
                        &settings,
                        &host,
                        profile_root(),
                        streaming.then_some(StreamOptions {
                            app: &settings.app,
                            video,
                            source: None,
                        }),
                    )?;
                    Ok(Event::Launched)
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
