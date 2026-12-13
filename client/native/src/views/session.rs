//! Sunshine owns the desktop and Moonlight owns input. This view manages the approved route.
use crate::{
    app::State,
    net_task::{Active, NetTask},
    views::transfer,
};

#[cfg(windows)]
#[derive(Clone, Default)]
struct LaunchState {
    scope: String,
    attempted: bool,
    app_pairing: bool,
    status: String,
    identity: Option<String>,
}

#[cfg(windows)]
fn launch(
    ui: &mut egui::Ui,
    st: &mut State,
    viewer: &crate::net::session::Viewer,
    session: &crate::app::Session,
    net: &NetTask,
) {
    use crate::moonlight;
    let started = session.started;
    let mode = st.profiles.streaming().1;
    if qzoj_proto::sunshine_route::locked(mode) {
        st.stream_launch = None;
        ui.label("串流无法保证只走指定中继，请断开后切换到自动选路。");
        return;
    }
    let key = egui::Id::new(("stream-launch", started));
    let mut state = ui
        .data(|d| d.get_temp::<LaunchState>(key))
        .unwrap_or_else(|| LaunchState {
            scope: net.stream_scope(st),
            ..LaunchState::default()
        });
    if st
        .stream_launch
        .as_ref()
        .is_some_and(|job| job.0 != started)
    {
        st.stream_launch = None;
    }
    if let Some((_, pair, rx)) = &st.stream_launch {
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ui.spinner();
                ui.label(if state.app_pairing { "请在被控电脑的轻舟会话中确认本次配对" } else { "正在核对主机并选择线路…" });
                return;
            }
            Err(_) => Err("线路检查已中断，请重试".into()),
        };
        let pair = *pair;
        state.app_pairing = false;
        st.stream_launch = None;
        state.attempted = true;
        state.identity = None;
        let result = result.and_then(|text| {
            let target: moonlight::Target =
                serde_json::from_str(&text).map_err(|_| "无法读取线路信息")?;
            state.identity = Some(target.identity.clone());
            moonlight::launch_session(
                &mut st.player,
                started,
                &state.scope,
                &target,
                pair,
                st.video_settings,
            )
        });
        state.status = match result {
            Ok(()) if pair => {
                "请让对方在共享页面输入配对窗口显示的 PIN。成功后关闭配对窗口，点击“开始串流”。"
                    .into()
            }
            Ok(()) => "正在等待串流画面…".into(),
            Err(e) => e,
        };
    }
    if st.player.active() {
        ui.data_mut(|d| d.insert_temp(key, state));
        ui.ctx().request_repaint();
        return;
    }
    if !state.status.is_empty() {
        ui.label(&state.status);
    }
    if state.status.starts_with("本机串流端口不可用") {
        super::settings::sunshine::stop_sharing(ui);
    }
    let can_pair_inside = viewer.supports_app_pairing() && moonlight::app_pairing_available();
    let mut request = (!state.attempted).then_some(false);
    ui.horizontal_wrapped(|ui| {
        if ui.button("开始串流").clicked() {
            request = Some(false);
        }
        if ui.button(if can_pair_inside { "请求电脑确认" } else { "配对此设备" }).clicked() {
            request = Some(true);
        }
    });
    if let Some(identity) = &state.identity {
        ui.collapsing("核对主机与直连设置", |ui| {
            ui.label(format!("设备 {} · 主机 {identity}", session.name));
            ui.small("请先与对方核对主机标识。配对成功后，可为此设备启用已保存地址的优先直连。");
            if ui.button("已核对，绑定到此设备").clicked() {
                state.status = moonlight::confirm_host(&state.scope, identity)
                    .map(|_| "已保存此设备的主机标识。".into())
                    .unwrap_or_else(|e| e);
            }
        });
    }
    if let Some(pair) = request {
        state.attempted = true;
        let device = state.scope.clone();
        let hosts = st.profiles.streaming().0.to_vec();
        let bridge = viewer.sunshine_starter();
        let app_pairing = pair && can_pair_inside;
        state.app_pairing = app_pairing;
        let request_pairing = viewer.pairing_starter();
        let live = viewer.pairing_alive();
        let (tx, rx) = std::sync::mpsc::channel();
        st.stream_launch = Some((started, pair && !app_pairing, rx));
        let repaint = ui.ctx().clone();
        std::thread::spawn(move || {
            let result = moonlight::select_target(&device, &hosts, mode, pair, bridge).and_then(|target| {
                if app_pairing {
                    let selected = serde_json::from_str(&target).map_err(|_| "无法读取线路信息")?;
                    moonlight::pair_approved_target(&device, &selected, live, request_pairing)?;
                }
                Ok(target)
            });
            let _ = tx.send(result);
            repaint.request_repaint();
        });
    }
    ui.data_mut(|d| d.insert_temp(key, state));
    ui.collapsing("串流参数", |ui| {
        crate::video_settings::controls(ui, st);
    });
}

#[cfg(windows)]
struct StreamSurface {
    video: egui::Rect,
    end: bool,
    focus_video: bool,
}

#[cfg(windows)]
fn take_shortcut(input: &mut egui::InputState, key: egui::Key, chord: egui::Modifiers) -> bool {
    let mut pressed = false;
    input.events.retain(|event| {
        if let egui::Event::Key {
            key: event_key,
            modifiers,
            pressed: true,
            repeat,
            ..
        } = event
        {
            if *event_key == key && modifiers.matches_exact(chord) {
                pressed |= !*repeat;
                return false;
            }
        }
        true
    });
    pressed
}

#[cfg(windows)]
fn stream_surface(
    ui: &mut egui::Ui,
    st: &mut State,
    phase: crate::moonlight::Phase,
    peer: &str,
    direct: bool,
    extra: impl FnOnce(&mut egui::Ui, &mut State),
) -> StreamSurface {
    use crate::moonlight::Phase;
    use egui::{Key, Modifiers};

    st.player.present_controls();
    let playing = phase == Phase::Embedded;
    let mut end = false;
    let mut focus_video = false;
    if st.player.local_focused() && !ui.memory(|memory| memory.any_popup_open()) {
        let chord = Modifiers::CTRL | Modifiers::SHIFT;
        let (menu, fullscreen, focus, stop) = ui.input_mut(|input| {
            (
                playing && take_shortcut(input, Key::M, chord),
                playing && take_shortcut(input, Key::F11, Modifiers::NONE),
                playing && take_shortcut(input, Key::F6, Modifiers::NONE),
                take_shortcut(input, Key::Q, chord),
            )
        });
        if menu {
            st.player.toggle_sidebar();
        }
        if fullscreen {
            st.player.toggle_fullscreen(ui.ctx());
        }
        focus_video = focus;
        end = stop;
    }

    let bounds = ui.available_rect_before_wrap().intersect(ui.clip_rect());
    let open = !playing || st.player.sidebar_open();
    let side_width: f32 = if open { 256.0 } else { 58.0 };
    let split = bounds.right() - side_width.min(bounds.width() * 0.6);
    let video = egui::Rect::from_min_max(bounds.min, egui::pos2(split, bounds.bottom()));
    let side = egui::Rect::from_min_max(egui::pos2(split, bounds.top()), bounds.max);
    if ui.input(|input| {
        input.pointer.any_pressed()
            && input.pointer.interact_pos().is_some_and(|point| side.contains(point))
    }) {
        st.player.focus_menu();
    }
    let pal = st.pal();
    let video_fill = if playing { egui::Color32::BLACK } else { pal.bg };
    ui.painter().rect_filled(video, 0.0, video_fill);
    ui.painter().rect_filled(side, 0.0, pal.bg_sidebar);
    ui.painter().vline(split, side.y_range(), egui::Stroke::new(1.0, pal.border));
    let side_content = side.shrink(if open { 12.0 } else { 6.0 });
    let mut sidebar = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("stream-sidebar")
            .max_rect(side_content)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    sidebar.set_clip_rect(side.intersect(ui.clip_rect()));
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut sidebar, |ui| {
        if playing {
            let label = if open { "收起菜单" } else { "菜单" };
            if ui.button(label).on_hover_text("轻舟菜单 · Ctrl+Shift+M").clicked() {
                st.player.toggle_sidebar();
                ui.ctx().request_repaint();
            }
        }
        if !open {
            return;
        }
        ui.heading(peer);
        match phase {
            Phase::Pairing => {
                ui.label("请让对方在共享页面输入配对窗口显示的 PIN。配对完成后关闭配对窗口，再启动串流。");
            }
            Phase::Waiting => {
                ui.spinner();
                ui.label("正在等待串流画面…");
            }
            Phase::Embedded => {
                let full = if st.player.fullscreen() { "退出全屏" } else { "全屏" };
                if ui.button(full).on_hover_text("轻舟窗口 · F11").clicked() {
                    st.player.toggle_fullscreen(ui.ctx());
                }
                focus_video |= ui.button("聚焦画面").on_hover_text("将键鼠交给播放画面 · F6").clicked();
            }
        }
        let stop = if phase == Phase::Pairing { "取消配对" } else { "结束串流" };
        end |= ui.button(stop).on_hover_text("轻舟菜单 · Ctrl+Shift+Q").clicked();
        extra(ui, st);
        if let Some(current) = st.player.current_quality() {
            ui.separator();
            ui.small(format!("本次串流 {} · {} fps", current.summary(), current.limits().2));
            ui.collapsing("画质设置", |ui| {
                let before = st.video_settings;
                crate::video_settings::controls(ui, st);
                if direct && before != st.video_settings {
                    crate::moonlight::Player::use_custom_direct_quality(ui);
                }
                ui.small("下次串流时应用画质设置。");
            });
        }
        if playing {
            ui.separator();
            ui.collapsing("键盘快捷键", |ui| {
                ui.small("轻舟菜单获得焦点时可按 Ctrl+Shift+M 切换菜单、F11 切换全屏、F6 聚焦画面、Ctrl+Shift+Q 结束串流。");
                ui.small("画面获得焦点时，键鼠输入发送给远端。按 Ctrl+Alt+Shift+Z 可释放鼠标并打开轻舟菜单。");
            });
        }
    });
    StreamSurface { video, end, focus_video }
}

#[cfg(windows)]
fn draw_video(ui: &egui::Ui, st: &mut State, surface: StreamSurface) -> Result<(), String> {
    // Quality dropdowns are egui popups; a child HWND would cover them.
    if !ui.memory(|memory| memory.any_popup_open()) {
        st.player.draw(ui, surface.video)?;
        if surface.focus_video {
            st.player.focus_video();
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn show_direct(ui: &mut egui::Ui, st: &mut State) {
    use crate::moonlight::{Phase, Player};
    if qzoj_proto::sunshine_route::locked(st.profiles.streaming().1) {
        st.player.shutdown();
        Player::report_direct(ui, "强制指定中继时已禁用直连串流。".into());
        return;
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    let phase = match st.player.poll(None) {
        Ok(Some(phase)) => phase,
        Ok(None) => return,
        Err(message) => {
            Player::report_direct(ui, message);
            return;
        }
    };
    let surface = stream_surface(ui, st, phase, "直连串流", true, |_, _| {});
    if surface.end {
        st.player.stop();
        Player::report_direct(ui, "已停止本次操作。".into());
    } else if phase == Phase::Embedded {
        if let Err(message) = draw_video(ui, st, surface) {
            st.player.shutdown();
            Player::report_direct(ui, message);
        }
    }
}

#[cfg(windows)]
fn playback(
    ui: &mut egui::Ui,
    st: &mut State,
    net: &mut NetTask,
    session: &crate::app::Session,
) -> bool {
    use crate::moonlight::Phase;
    let started = session.started;
    let key = egui::Id::new(("stream-launch", started));
    let ctx = ui.ctx().clone();
    let report = |text: String| {
        ctx.data_mut(|d| {
            let mut state = d.get_temp::<LaunchState>(key).unwrap_or_default();
            state.attempted = true;
            state.status = text;
            d.insert_temp(key, state);
        })
    };
    let permissions = match &net.active {
        Some(Active::Viewing { viewer, .. }) => viewer.host_permissions(),
        _ => None,
    };
    let Some(p) = permissions.filter(|p| {
        p.sunshine_stream && !qzoj_proto::sunshine_route::locked(st.profiles.streaming().1)
    }) else {
        st.stream_launch = None;
        st.player.shutdown();
        return false;
    };
    let phase = match st.player.poll(Some(started)) {
        Ok(Some(phase)) => phase,
        Ok(None) => return false,
        Err(e) => {
            report(e);
            return false;
        }
    };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
    if st.dialog.is_some() || st.incoming.is_some() || st.lock_guide {
        return true;
    }
    if st.term_open {
        st.player.present_controls();
        term_panel(ui.ctx(), st);
        return true;
    }
    let mut disconnect = false;
    let surface = stream_surface(ui, st, phase, &session.name, false, |ui, st| {
        if p.terminal && ui.button("远程终端").clicked() {
            net.open_terminal(st);
        }
        if transfer::send_permission(st, net.active.as_ref(), ui.ctx()).is_ok()
            && ui.button("选择文件").clicked()
        {
            transfer::choose_file(st, net.active.as_ref(), ui.ctx());
        }
        disconnect = ui.button(egui::RichText::new("断开轻舟通道").color(st.pal().danger)).clicked();
    });
    if disconnect {
        st.stream_launch = None;
        st.player.shutdown();
        net.disconnect(st);
        st.toast("轻舟通道已断开");
    } else if surface.end {
        st.player.stop();
        report("已停止本次操作。".into());
    } else if st.term_open {
        term_panel(ui.ctx(), st);
    } else if phase == Phase::Embedded {
        if let Err(message) = draw_video(ui, st, surface) {
            st.player.shutdown();
            report(message);
        }
    }
    true
}

pub fn show(ui: &mut egui::Ui, st: &mut State, net: &mut NetTask) {
    let Some(session) = st.session.clone() else {
        return;
    };
    #[cfg(windows)]
    if playback(ui, st, net, &session) {
        return;
    }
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
                    ui.label("请核对对方设备，在本机共享管理页面确认配对。需要停止串流时，请在管理页面结束会话。");
                    #[cfg(windows)]
                    super::settings::sunshine::show(ui, &pal);
                }
                Some(Active::Viewing { viewer, .. }) => {
                    match viewer.host_permissions() {
                        None => { #[cfg(windows)] { st.stream_launch = None; } ui.spinner(); ui.label("正在等待被控端批准串流…"); }
                        Some(p) if p.sunshine_stream => {
                            if let Some(ms) = viewer.rtt_ms() { ui.label(format!("轻舟通道往返延迟 {ms} ms")); }
                            #[cfg(windows)]
                            if !disconnect { launch(ui, st, viewer, &session, net); }
                            if p.terminal && ui.button("远程终端").clicked() { terminal = true; }
                        }
                        Some(_) => { #[cfg(windows)] { st.stream_launch = None; } ui.label("对端未授权串流。"); }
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
    if terminal {
        net.open_terminal(st);
    }
    if st.term_open {
        term_panel(&ctx, st);
    }
    if disconnect {
        #[cfg(windows)]
        {
            st.stream_launch = None;
            st.player.shutdown();
        }
        net.disconnect(st);
        st.toast("轻舟通道已断开");
    }
}
fn term_panel(ctx: &egui::Context, st: &mut State) {
    let pal = st.pal();
    let response = egui::Modal::new(egui::Id::new("session-terminal")).show(ctx, |ui| {
        ui.set_width((ctx.screen_rect().width() - 48.0).clamp(1.0, 420.0));
        ui.heading("远程终端");
        ui.label(if st.term_state.is_empty() {
            "正在准备终端…"
        } else {
            &st.term_state
        });
        ui.add_space(8.0);
        if st.term_port > 0 {
            let line = format!("telnet 127.0.0.1 {}", st.term_port);
            ui.horizontal_wrapped(|ui| {
                ui.monospace(&line);
                if ui.button("复制命令").clicked() {
                    ctx.copy_text(line);
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(st.term_port > 0, egui::Button::new("打开终端窗口"))
                .clicked()
            {
                st.term_launch = true;
            }
            if ui.button("收起").clicked() {
                st.term_open = false;
            }
            if ui
                .button(egui::RichText::new("结束终端").color(pal.danger))
                .clicked()
            {
                st.term_close = true;
            }
        });
    });
    if response.should_close() {
        st.term_open = false;
    }
}
