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
            return Err("请填写官方 Moonlight.exe 的完整本地路径".into());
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
            .ok_or_else(|| {
                "未找到 Moonlight。请安装官方 Windows 版，或填写便携版 Moonlight.exe 的完整路径。"
                    .into()
            })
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

fn launch(settings: &Settings, host: &str, stream: Option<StreamOptions>) -> Result<(), String> {
    let host = host.trim();
    if !valid_host(host) {
        return Err("请输入 Sunshine 主机的 IP 地址或主机名，可附端口".into());
    }
    let executable = settings.engine()?;
    // Qt 6.1/6.2 select portable mode from portable.dat in the *working directory*.
    // Keep this integration's pairing keys writable for non-admin users and separate from Qt's regular profile.
    let profile = crate::store::data_dir().join("moonlight-client");
    fs::create_dir_all(&profile)
        .and_then(|_| {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(profile.join("portable.dat"))
        })
        .map_err(|e| format!("无法准备 Moonlight 的本地配对目录：{e}"))?;
    let mut command = Command::new(executable);
    command.current_dir(profile);
    if let Some(options) = stream {
        let app = options.app.trim();
        if app.is_empty() || app.starts_with('-') || app.chars().any(char::is_control) {
            return Err("请输入 Sunshine 发布的应用名称".into());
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
    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("无法启动 Moonlight：{err}"))
}

pub(crate) fn pair(host: &str) -> Result<(), String> {
    launch(&Settings::load(), host, None)
}
pub(crate) fn stream_saved(
    host: &str,
    video: VideoSettings,
    source: Option<(u32, u32)>,
) -> Result<(), String> {
    let settings = Settings::load();
    launch(
        &settings,
        host,
        Some(StreamOptions {
            app: &settings.app,
            video,
            source,
        }),
    )
}

/// Tie any faster direct candidate to the approved Sunshine endpoint first.
pub(crate) fn select_target(
    hosts: &[String],
    mode: &str,
    bridge: impl FnOnce() -> Result<(), String>,
) -> Result<String, String> {
    if sunshine_route::locked(mode) {
        return Err("强制指定中继时不能保证 Moonlight 的外部线路，请先改用自动选路。".into());
    }
    bridge()?;
    let identity = sunshine_route::probe(sunshine_route::BRIDGE)?;
    let expected = Settings::load().identity;
    if !expected.is_empty() && !expected.eq_ignore_ascii_case(&identity) {
        return Err("此通道的 Sunshine 标识与绑定记录不一致，请先核对主机。".into());
    }
    if !expected.is_empty() {
        if let Some(direct) = sunshine_route::direct(hosts, mode, &identity) { return Ok(direct); }
    }
    Ok(sunshine_route::BRIDGE.into())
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
        self.status = "正在检查 Sunshine 主机…".into();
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
            Ok(Event::Launched) => state.status = "已启动 Moonlight，请在其窗口查看连接结果".into(),
            Err(err) => state.status = err,
        }
    }
    ui.strong("Sunshine 主机地址");
    if ui.add(egui::TextEdit::singleline(&mut state.host)
        .hint_text("IP 或域名").desired_width(f32::INFINITY)).changed() {
        state.pending = None;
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
            "强制指定中继时已禁用 Moonlight：官方引擎可能重选已保存的主机地址。可使用轻舟会话。",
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
            ui.label(format!("{host} 返回 {id}。请与受信 Sunshine 主机核对。"));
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
        for (i, label) in ["自定义", "局域网 1080p60", "公网 720p60"].iter().enumerate() {
            if ui.selectable_label(preset == i, *label).clicked() { preset = i; }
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
        ui.label("Sunshine 应用名称");
        ui.text_edit_singleline(&mut state.app);
        ui.label("默认使用内置 Moonlight。指定其他安装时填写 Moonlight.exe 完整路径。");
        ui.text_edit_singleline(&mut state.executable);
        ui.hyperlink_to("下载官方 Windows 版", "https://moonlight-stream.org/");
    });
    ui.small("首次配对时，请在被控电脑的 Sunshine 中输入 Moonlight 显示的 PIN。已配对可直接开始串流。");
    ui.horizontal_wrapped(|ui| {
        if ui.button("保存").clicked() {
            state.status = state
                .save()
                .map(|_| "设置已保存".into())
                .unwrap_or_else(|e| e);
        }
        for (label, streaming) in [("配对主机", false), ("开始串流", true)] {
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
                if valid_host(state.host.trim()) && !candidates.iter().any(|addr| addr == state.host.trim()) {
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
    fn external_engine_cannot_escape_a_forced_relay() {
        let error = select_target(&["127.0.0.1".into()], "forced_relay", || {
            panic!("must not open bridge")
        })
        .unwrap_err();
        assert!(error.contains("强制指定中继"));
    }
    #[test]
    fn streaming_presets_do_not_mutate_remote_desktop_settings() {
        let original = VideoSettings::default();
        let (edge, kbps, fps, ..) = original.streaming_preset(1).limits();
        assert_eq!((dimensions(edge, None), kbps, fps), ("1920x1080".into(), 20_000, 60));
        let (edge, kbps, fps, ..) = original.streaming_preset(2).limits();
        assert_eq!((dimensions(edge, None), kbps, fps), ("1280x720".into(), 5_000, 60));
        assert_eq!(original.streaming_preset(0).limits(), VideoSettings::default().limits());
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
