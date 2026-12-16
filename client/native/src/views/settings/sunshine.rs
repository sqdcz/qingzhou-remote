//! Local Sunshine controls shared by settings, authorization and session views.
mod bundle;
mod controller;
mod management;
mod pairing;
mod pairing_match;
mod probe;
mod startup;
mod vault;

pub(crate) use pairing::{
    service_approved_pairing, request as request_pairing, Pending as PendingPairing,
};

use crate::{
    theme::Palette,
    widgets::{button, card_ret, switch, BtnKind},
};
use egui::{vec2, Id, Margin, Ui};
use startup::Phase;

use std::{
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

type Job<T> = Arc<OnceLock<Result<T, String>>>;

#[derive(Clone, Default)]
struct Panel {
    directory: String,
    probe: Option<Job<probe::Report>>,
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

pub(crate) fn prepare() -> impl FnOnce(&egui::Context) {
    let controller = controller::Controller::create();
    move |ctx| controller.attach(ctx)
}

pub(in crate::views) fn stop_sharing(ui: &mut Ui) {
    let controller = controller::Controller::get(ui.ctx());
    let status = controller.snapshot();
    if status.running && status.phase.can_set(false) && ui.button("停止本机共享").clicked() {
        controller.set(false);
        ui.ctx().request_repaint();
    }
}

pub(crate) fn readiness(ctx: &egui::Context) -> Result<(), String> {
    check_status(&controller::Controller::get(ctx).snapshot())
}

fn check_status(status: &controller::Status) -> Result<(), String> {
    if status.phase.busy() {
        return Err(format!(
            "主机正在{}，请稍后重试。",
            match status.phase {
                Phase::Reading => "读取共享设置",
                Phase::Checking(_) => "检查共享配置和端口",
                Phase::Launching(_) => "启动共享服务",
                Phase::Waiting(_) => "等待串流服务响应",
                _ => "关闭共享服务",
            }
        ));
    }
    if status.phase == Phase::TimedOut {
        return Err("主机共享服务启动超时，请在主机上重试。".into());
    }
    if !status.running {
        return Err(if status.enabled {
            "主机共享服务已停止，请在主机设置中重试启动。"
        } else {
            "主机尚未开启本机共享。"
        }
        .into());
    }
    let report = status
        .report
        .as_ref()
        .ok_or("主机串流服务尚未就绪，请稍后重试。")?;
    if let Some(port) = report.port {
        let bridge_port = qzoj_proto::sunshine_stream::HTTP_PORT;
        if port != bridge_port {
            return Err(format!("主机串流服务使用端口 {port}，轻舟会话需要端口 {bridge_port}。请在电脑端将串流端口改回默认值并重启本机共享。"));
        }
    }
    if !report.responding {
        return Err("主机串流服务尚未就绪，请稍后重试。".into());
    }
    Ok(())
}

pub(crate) fn enabled(ctx: &egui::Context) -> bool {
    readiness(ctx).is_ok()
}

pub(crate) fn home_controls(ui: &mut Ui, pal: &Palette) {
    quick_controls(ui, pal);
    let status = controller::Controller::get(ui.ctx()).snapshot();
    if !status.phase.busy() && !status.running && !status.message.is_empty() {
        ui.label(
            egui::RichText::new(&status.message)
                .small()
                .color(pal.warning),
        );
    } else if status.running && !status.phase.busy() {
        if let Err(reason) = check_status(&status) {
            ui.label(egui::RichText::new(reason).small().color(pal.warning));
        }
    }
}

pub(crate) fn quick_controls(ui: &mut Ui, pal: &Palette) {
    let controller = controller::Controller::get(ui.ctx());
    let status = controller.snapshot();
    let mut enabled = status.enabled || status.phase.started().is_some();
    ui.horizontal_wrapped(|ui| {
        ui.strong("本机共享")
            .on_hover_text("开启后随轻舟启动，已配对设备可独立连接。关闭只停止轻舟启动的服务。");
        if ui
            .add_enabled_ui(status.phase.can_set(!enabled), |ui| {
                switch(ui, pal, &mut enabled).changed()
            })
            .inner
        {
            controller.set(enabled);
            ui.ctx().request_repaint();
        }
        let (label, color) = match status.phase {
            Phase::Idle if check_status(&status).is_ok() => ("已就绪".into(), pal.success),
            Phase::Idle if status.running => ("串流未就绪".into(), pal.warning),
            Phase::Idle if !status.message.is_empty() => ("关闭设置未保存".into(), pal.warning),
            Phase::Idle => ("已关闭".into(), pal.text_secondary),
            phase if phase.busy() => (phase.label(Instant::now()), pal.text_secondary),
            phase => (phase.label(Instant::now()), pal.warning),
        };
        ui.label(egui::RichText::new(label).small().color(color))
            .on_hover_text(&status.message);
        if matches!(
            status.phase,
            Phase::Failed | Phase::TimedOut | Phase::InitFailed
        ) && ui.small_button("重试").clicked()
        {
            if status.phase == Phase::InitFailed {
                prepare()(ui.ctx());
            } else {
                controller.set(true);
            }
            ui.ctx().request_repaint();
        }
    });
    // Count startup steps, not an estimate of how much time remains.
    let step = match status.phase {
        Phase::Reading => Some(1),
        Phase::Checking(_) => Some(2),
        Phase::Launching(_) => Some(3),
        Phase::Waiting(_) => Some(4),
        _ => None,
    };
    if let Some(step) = step {
        ui.add(egui::ProgressBar::new(step as f32 / 5.0)
            .desired_width(ui.available_width().min(320.0))
            .desired_height(16.0)
            .animate(true)
            .text(format!("启动步骤 {step} / 4")));
    }
    if status.phase.busy() || status.running {
        ui.ctx()
            .request_repaint_after(Duration::from_millis(if status.phase.busy() {
                200
            } else {
                2000
            }));
    }
}

fn show_report(ui: &mut Ui, report: &probe::Report) {
    if !report.installed {
        ui.label("所选目录中未找到共享服务。");
    }
    ui.label(&report.config);
    if let Some(port) = report.port {
        ui.label(if report.responding {
            format!("共享服务已就绪 · 本机端口 {port}")
        } else if report.management_listening {
            "管理服务可连接，串流服务尚未响应。".into()
        } else {
            "服务未响应，请核对安装目录与 Windows 服务状态。".into()
        });
    }
}

fn installed_controls(ui: &mut Ui, pal: &Palette) {
    let id = Id::new("sunshine-installed-settings");
    let mut panel = ui
        .data(|d| d.get_temp::<Panel>(id))
        .unwrap_or_else(|| Panel {
            directory: default_directory(),
            ..Panel::default()
        });
    ui.label("已有安装由 Windows 管理，轻舟仅检测本机状态。");
    let edit_width = (ui.available_width() - 20.0).max(0.0);
    if ui
        .add(
            egui::TextEdit::singleline(&mut panel.directory)
                .desired_width(edit_width)
                .margin(Margin::symmetric(10, 8)),
        )
        .changed()
    {
        panel.probe = None;
    }
    let directory = PathBuf::from(panel.directory.trim());
    let busy = panel.probe.as_ref().is_some_and(|job| job.get().is_none());
    ui.horizontal_wrapped(|ui| {
        let check = ui.add_enabled_ui(local_directory(&directory) && !busy, |ui| {
            button(ui, pal, "检测本机状态", BtnKind::Primary, vec2(114.0, 32.0)).clicked()
        });
        if check.inner {
            panel.probe = Some(background(ui.ctx(), move || Ok(probe::inspect(&directory))));
        }
    });
    if let Some(job) = &panel.probe {
        match job.get() {
            Some(Ok(report)) => show_report(ui, report),
            Some(Err(e)) => {
                ui.label(format!("探测失败：{e}"));
            }
            None => {
                ui.label("正在检测…");
            }
        }
    }
    ui.data_mut(|d| d.insert_temp(id, panel));
}

pub(in crate::views) fn show(ui: &mut Ui, pal: &Palette) {
    card_ret(ui, pal, Margin::same(16), |ui| {
        quick_controls(ui, pal);
        ui.small("开启后随轻舟启动，已配对设备可独立连接。关闭只停止轻舟启动的服务。");
        let controller = controller::Controller::get(ui.ctx());
        let status = controller.snapshot();
        let readiness = check_status(&status);
        if let Err(reason) = &readiness {
            if status.running && !status.phase.busy() {
                ui.label(reason);
            } else if !status.message.is_empty() {
                ui.label(&status.message);
            }
        }
        if readiness.is_ok() {
            pairing::show(ui, &status);
            egui::CollapsingHeader::new("本机管理与配对")
                .default_open(true)
                .show(ui, |ui| {
                    if let Some(form) = &status.form {
                        form.lock().unwrap().show(ui);
                    } else {
                        ui.label("尚未找到可信的本机证书，管理功能暂不可用。");
                    }
                });
        }
        ui.collapsing("检测已有安装", |ui| installed_controls(ui, pal));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_feedback_is_specific_and_keeps_local_diagnostics_private() {
        let mut status = controller::Status {
            message: "private diagnostic".into(),
            ..Default::default()
        };
        for (phase, label) in [
            (Phase::Checking(Instant::now()), "检查"),
            (Phase::Launching(Instant::now()), "启动"),
            (Phase::Waiting(Instant::now()), "等待"),
            (Phase::TimedOut, "超时"),
        ] {
            status.phase = phase;
            let reason = check_status(&status).unwrap_err();
            assert!(reason.contains(label) && !reason.contains("private"));
        }
    }

    #[test]
    fn readiness_requires_a_healthy_running_host_and_redacts_errors() {
        let mut status = controller::Status {
            enabled: true,
            message: "private diagnostic".into(),
            ..Default::default()
        };
        assert!(!check_status(&status).unwrap_err().contains("private"));
        status.running = true;
        assert!(check_status(&status).is_err());
        status.report = Some(Arc::new(probe::Report {
            installed: true,
            config: String::new(),
            port: Some(47989),
            responding: true,
            management_listening: false,
        }));
        assert!(check_status(&status).is_ok());
        Arc::get_mut(status.report.as_mut().unwrap()).unwrap().port = Some(55989);
        let wrong_port = check_status(&status).unwrap_err();
        assert!(wrong_port.contains("55989") && wrong_port.contains("47989"));
        Arc::get_mut(status.report.as_mut().unwrap()).unwrap().port = Some(47989);
        status.phase = Phase::Stopping;
        assert!(check_status(&status).is_err());
        status.phase = Phase::Idle;
        status.running = false;
        assert!(check_status(&status).is_err());
    }
}
