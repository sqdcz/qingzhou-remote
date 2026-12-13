//! Sunshine owns the desktop and Moonlight owns input. This view manages the approved route.
use crate::{app::State, net_task::{Active, NetTask}, views::transfer};

#[cfg(windows)]
fn launch(ui: &mut egui::Ui, st: &mut State, viewer: &crate::net::session::Viewer, started: std::time::Instant) {
    let mode = st.profiles.streaming().1;
    if qzoj_proto::sunshine_route::locked(mode) {
        ui.label("指定中继策略禁止外部引擎自行选择地址。请断开后切换到自动选路。");
        return;
    }
    if st.stream_launch.as_ref().is_some_and(|job| job.0 != started) { st.stream_launch = None; }
    if let Some((_, pair, rx)) = &st.stream_launch {
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => { ui.spinner(); ui.label("正在核对 Sunshine 主机并选择线路…"); return; }
            Err(_) => Err("线路检查已中断，请重试".into()),
        };
        let result = result.and_then(|host| if *pair { crate::moonlight::pair(&host) }
            else { crate::moonlight::stream_saved(&host, st.video_settings, None) });
        st.stream_launch = None;
        st.toast(result.err().unwrap_or_else(|| "已启动 Moonlight，请在其窗口中继续".into()));
        return;
    }
    ui.label("首次连接先配对，在被控机 Sunshine 中确认 PIN。配对后可直接开始串流。");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (label, pair) in [("开始串流", false), ("首次配对", true)] {
            if ui.button(label).clicked() {
                let hosts = st.profiles.streaming().0.to_vec();
                let bridge = viewer.sunshine_starter();
                let (tx, rx) = std::sync::mpsc::channel();
                st.stream_launch = Some((started, pair, rx));
                let repaint = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = tx.send(crate::moonlight::select_target(&hosts, mode, bridge));
                    repaint.request_repaint();
                });
                break;
            }
        }
    });
    ui.collapsing("串流参数", |ui| { crate::video_settings::controls(ui, st); });
}

pub fn show(ui: &mut egui::Ui, st: &mut State, net: &mut NetTask) {
    let Some(session) = st.session.clone() else { return };
    let ctx = ui.ctx().clone();
    let pal = st.pal();
    let mut disconnect = false;
    let mut terminal = false;
    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::NONE.inner_margin(egui::Margin::same(18)).show(ui, |ui| {
            ui.heading("轻舟串流");
            ui.label(format!("{} · {}", session.peer, session.path));
            if ui.button(egui::RichText::new("断开轻舟通道").color(pal.danger)).clicked() { disconnect = true; }
            ui.separator();
            match net.active.as_ref() {
                Some(Active::Hosting { .. }) => {
                    ui.strong("已允许串流通道");
                    ui.label("在本机 Sunshine 管理页面确认配对。需要停止独立串流时，请在 Sunshine 中结束会话。");
                    #[cfg(windows)]
                    super::settings::sunshine::show(ui, &pal);
                }
                Some(Active::Viewing { viewer, .. }) => {
                    match viewer.host_permissions() {
                        None => { ui.spinner(); ui.label("正在等待被控端批准串流…"); }
                        Some(p) if p.sunshine_stream => {
                            if let Some(ms) = viewer.rtt_ms() { ui.label(format!("轻舟通道往返延迟 {ms} ms")); }
                            #[cfg(windows)]
                            launch(ui, st, viewer, session.started);
                            ui.small("画面和键鼠由 Moonlight 处理。如要结束串流，请先退出 Moonlight 中的会话。");
                            if p.terminal && ui.button("远程终端").clicked() { terminal = true; }
                        }
                        Some(_) => { ui.label("对端未授权 Sunshine 串流。"); }
                    }
                }
                None => {}
            }
            #[cfg(windows)]
            if transfer::send_permission(st, net.active.as_ref(), &ctx).is_ok() && ui.button("选择文件").clicked() {
                transfer::choose_file(st, net.active.as_ref(), &ctx);
            }
        });
    });
    if terminal { net.open_terminal(st); }
    if st.term_open { term_panel(&ctx, st); }
    if disconnect {
        #[cfg(windows)]
        { st.stream_launch = None; }
        net.disconnect(st);
        st.toast("轻舟通道已断开");
    }
}
fn term_panel(ctx: &egui::Context, st: &mut State) {
    let pal = st.pal();
    let response = egui::Modal::new(egui::Id::new("session-terminal")).show(ctx, |ui| {
        ui.set_width((ctx.screen_rect().width() - 48.0).clamp(1.0, 420.0));
        ui.heading("远程终端");
        ui.label(if st.term_state.is_empty() { "正在准备终端…" } else { &st.term_state });
        ui.add_space(8.0);
        if st.term_port > 0 {
            let line = format!("telnet 127.0.0.1 {}", st.term_port);
            ui.horizontal_wrapped(|ui| {
                ui.monospace(&line);
                if ui.button("复制命令").clicked() { ctx.copy_text(line); }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(st.term_port > 0, egui::Button::new("打开终端窗口")).clicked() {
                st.term_launch = true;
            }
            if ui.button("收起").clicked() { st.term_open = false; }
            if ui.button(egui::RichText::new("结束终端").color(pal.danger)).clicked() { st.term_close = true; }
        });
    });
    if response.should_close() { st.term_open = false; }
}
