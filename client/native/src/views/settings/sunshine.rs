//! Optional, session-local controls for the Windows Sunshine host.
mod bundle;
mod probe;

use crate::{
    theme::Palette,
    widgets::{button, card_ret, segmented_w, switch, BtnKind},
};
use egui::{vec2, Id, Margin, Ui};

use super::link_button;
use std::{
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

const RELEASES: &str = "https://github.com/SunshineStream/Sunshine/releases/tag/v2026.914.233613";
const GUIDE: &str =
    "https://github.com/SunshineStream/Sunshine/blob/v2026.914.233613/docs/getting_started.md";
type Job<T> = Arc<OnceLock<Result<T, String>>>;

#[derive(Clone, Default)]
struct Panel {
    enabled: bool,
    bundled: bool,
    directory: String,
    probe: Option<Job<probe::Report>>,
    engine: Option<Job<bundle::OwnedEngine>>,
    refresh_until: Option<Instant>,
}

fn background<T: Send + Sync + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Job<T> {
    let job = Arc::new(OnceLock::new());
    let result = Arc::clone(&job);
    let ctx = ctx.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("sunshine-host".into())
        .spawn(move || {
            let _ = result.set(work());
            ctx.request_repaint();
        })
    {
        let _ = job.set(Err(error.to_string()));
    }
    job
}

fn default_directory() -> String {
    std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .map(|root| PathBuf::from(root).join("Sunshine").display().to_string())
        .unwrap_or_default()
}

fn local_directory(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}

impl Panel {
    fn check(&mut self, ui: &Ui, directory: &Path) {
        let directory = directory.to_owned();
        self.probe = Some(background(ui.ctx(), move || Ok(probe::inspect(&directory))));
    }

    fn controls(&mut self, ui: &mut Ui, pal: &Palette, just_enabled: bool) {
        let mut source = usize::from(self.bundled);
        let width = ((ui.available_width() - 4.0) / 2.0).clamp(1.0, 110.0);
        let source_changed = ui.add_enabled_ui(self.engine.is_none(), |ui| {
            segmented_w(ui, pal, &["已有安装", "内置引擎"], &mut source, width)
        }).inner;
        self.bundled = source == 1;
        if source_changed {
            self.probe = None;
            self.refresh_until = None;
        }
        let directory = if self.bundled {
            match bundle::directory() {
                Ok(path) => {
                    ui.small("检测通过后即可启动内置 Sunshine。").on_hover_text(path.display().to_string());
                    path
                }
                Err(e) => {
                    ui.label(format!("无法定位内置目录：{e}"));
                    return;
                }
            }
        } else {
            ui.label("Sunshine 安装目录");
            let edit_width = (ui.available_width() - 20.0).max(0.0);
            if ui.add(egui::TextEdit::singleline(&mut self.directory)
                .desired_width(edit_width)
                .margin(Margin::symmetric(10, 8))).changed() {
                self.probe = None;
            }
            PathBuf::from(self.directory.trim())
        };
        if (just_enabled || source_changed) && local_directory(&directory) {
            self.check(ui, &directory);
        }
        let busy = self.probe.as_ref().is_some_and(|job| job.get().is_none());
        ui.horizontal_wrapped(|ui| {
            let check = ui.add_enabled_ui(local_directory(&directory) && !busy, |ui| {
                button(ui, pal, "检测本机状态", BtnKind::Primary, vec2(114.0, 32.0)).clicked()
            });
            if check.inner {
                self.check(ui, &directory);
            }
            if !self.bundled {
                link_button(ui, pal, "下载 Sunshine", RELEASES, BtnKind::Ghost, 124.0);
            }
            link_button(ui, pal, "安装指南", GUIDE, BtnKind::Ghost, 92.0);
        });
        if self.bundled {
            self.engine_controls(ui, pal, &directory);
        }
        let Some(result) = &self.probe else {
            return;
        };
        let report = match result.get() {
            Some(Ok(report)) => report,
            Some(Err(e)) => {
                ui.label(format!("探测失败：{e}"));
                return;
            }
            None => {
                ui.label("正在检测…");
                return;
            }
        };
        ui.label(if report.installed {
            "安装目录中已找到 sunshine.exe"
        } else {
            "所选目录中未找到 sunshine.exe"
        });
        ui.label(&report.config);
        let Some(port) = report.port else {
            return;
        };
        if report.responding {
            self.refresh_until = None;
            ui.label(format!("GameStream 引擎已响应 · 本机端口 {port}"));
        } else if self.bundled {
            ui.label(format!("本机端口 {port} 尚未返回 GameStream 状态。"));
        } else {
            ui.label(format!("本机端口 {port} 未返回 GameStream 状态。请核对安装目录，在 Windows「服务」中启动已安装的 Sunshine 后重新检测。"));
        }
        if report.responding || report.management_listening {
            if !report.responding {
                ui.label("本机管理端口可连接，可先进入 Sunshine 检查配置。");
            }
            let base = format!("https://localhost:{}", port + 1);
            ui.horizontal_wrapped(|ui| {
                link_button(ui, pal, "打开本机 Sunshine 配置", &base, BtnKind::Ghost, 172.0);
                link_button(ui, pal, "输入 Moonlight 配对 PIN", format!("{base}/pin"), BtnKind::Ghost, 176.0);
            });
            ui.label("首次使用请在 Sunshine 设置管理员账号。确认对方设备后，再输入其 Moonlight 显示的 PIN。");
        }
    }

    fn engine_controls(&mut self, ui: &mut Ui, pal: &Palette, directory: &Path) {
        let Some(job) = &self.engine else {
            let ready = self
                .probe
                .as_ref()
                .and_then(|j| j.get())
                .and_then(|r| r.as_ref().ok())
                .is_some_and(|r| {
                    r.installed && !r.responding && !r.management_listening && r.port.is_some()
                });
            ui.label(
                "内置 Sunshine 以当前用户运行。配对、日志和配置保存在引擎目录，请解压到自己可写的位置。",
            );
            let start = ui.add_enabled_ui(ready, |ui| {
                button(ui, pal, "启动内置 Sunshine", BtnKind::Primary, vec2(154.0, 32.0)).clicked()
            });
            if start.inner {
                self.engine = Some(background(ui.ctx(), bundle::start));
                self.refresh_until = Some(Instant::now() + Duration::from_secs(20));
            }
            return;
        };
        let running = match job.get() {
            None => {
                ui.label("正在检查已有进程并启动…");
                return;
            }
            Some(Err(e)) => {
                ui.label(e);
                false
            }
            Some(Ok(engine)) => match engine.exited() {
                Ok(None) => {
                    ui.label("本次启动的 Sunshine 进程正在运行");
                    true
                }
                Ok(Some(status)) => {
                    ui.label(format!(
                        "Sunshine 已退出（{status}），请查看引擎目录中的 config/sunshine.log。"
                    ));
                    false
                }
                Err(e) => {
                    ui.label(format!("读取进程状态失败：{e}"));
                    false
                }
            },
        };
        let label = if running { "停止本次启动的 Sunshine" } else { "返回引擎选择" };
        if button(ui, pal, label, BtnKind::Ghost, vec2(180.0, 32.0)).clicked() {
            self.engine = None;
            self.refresh_until = None;
            self.probe = None;
            return;
        }
        if running {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            // Refresh at most once per second during startup, even while the UI animates.
            if let Some(until) = self.refresh_until {
                if Instant::now() >= until {
                    self.refresh_until = None;
                } else if self
                    .probe
                    .as_ref()
                    .and_then(|job| job.get())
                    .is_some_and(|result| matches!(result, Ok(report) if !report.responding && !report.management_listening))
                {
                    let dir = directory.to_owned();
                    self.probe = Some(background(ui.ctx(), move || {
                        std::thread::sleep(Duration::from_secs(1));
                        Ok(probe::inspect(&dir))
                    }));
                }
            }
        }
    }
}

pub(in crate::views) fn show(ui: &mut Ui, pal: &Palette) {
    let id = Id::new("sunshine-host-settings");
    let mut panel = ui.data(|d| d.get_temp::<Panel>(id)).unwrap_or_else(|| Panel {
        bundled: bundle::directory().is_ok_and(|dir| dir.join("sunshine.exe").is_file()),
        ..Panel::default()
    });
    card_ret(ui, pal, Margin::same(16), |ui| {
        let changed = ui.horizontal_wrapped(|ui| {
            ui.strong("配置 Sunshine");
            switch(ui, pal, &mut panel.enabled).changed()
        }).inner;
        if changed {
            panel.engine = None;
            panel.probe = None;
            panel.refresh_until = None;
            panel.directory = default_directory();
        }
        if panel.enabled {
            ui.small("关闭开关会停止轻舟启动的内置进程。已安装的系统服务由 Windows 管理。");
            panel.controls(ui, pal, changed);
        } else {
            ui.label("打开开关检测本机。首次使用请设置管理员账号，再核对设备并输入对方的 Moonlight PIN。");
        }
    });
    ui.data_mut(|d| d.insert_temp(id, panel));
}
