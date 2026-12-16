//! Sunshine owns the desktop and Moonlight owns input. This view manages the approved route.
use crate::{
    app::State,
    net_task::{Active, NetTask},
    views::transfer,
};

mod traffic;

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq)]
enum Request {
    Stream,
    Approve,
    ManualPin,
}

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
    let mut request = (!state.attempted).then_some(Request::Stream);
    ui.horizontal_wrapped(|ui| {
        if ui.button("开始串流").clicked() {
            request = Some(Request::Stream);
        }
        if can_pair_inside && ui.button("请求电脑确认").clicked() {
            request = Some(Request::Approve);
        }
        if ui.button("手动 PIN 配对").on_hover_text("让对方在共享页面输入配对窗口中的 PIN").clicked() {
            request = Some(Request::ManualPin);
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
    if let Some(request) = request {
        let pair = request != Request::Stream;
        state.attempted = true;
        let device = state.scope.clone();
        let hosts = st.profiles.streaming().0.to_vec();
        let bridge = viewer.sunshine_starter();
        let app_pairing = request == Request::Approve;
        state.app_pairing = app_pairing;
        let request_pairing = viewer.pairing_starter();
        let live = viewer.pairing_alive();
        let (tx, rx) = std::sync::mpsc::channel();
        st.stream_launch = Some((started, request == Request::ManualPin, rx));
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
    ui.collapsing("键盘、鼠标与性能统计", moonlight::playback_controls);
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
fn playback_layout(bounds: egui::Rect, open: bool) -> (egui::Rect, egui::Rect, Option<egui::Rect>) {
    let mut bar = bounds;
    bar.max.y = (bar.top() + 38.0).min(bounds.bottom());
    let mut video = bounds;
    video.min.y = bar.bottom();
    if !open {
        return (bar, video, None);
    }
    let mut tools = video;
    if bounds.width() >= 740.0 {
        video.max.x -= 272.0;
        tools.min.x = video.max.x;
    } else {
        video.max.y -= (video.height() * 0.45).min(240.0);
        tools.min.y = video.max.y;
    }
    (bar, video, Some(tools))
}

#[cfg(all(test, windows))]
#[test]
fn playback_tools_never_overlap_embedded_video() {
    for width in [450.0, 739.0, 740.0, 1440.0] {
        let bounds = egui::Rect::from_min_size(egui::pos2(10.0, 24.0), egui::vec2(width, 550.0));
        let (bar, video, tools) = playback_layout(bounds, true);
        let tools = tools.unwrap();
        assert_eq!(bar.bottom(), video.top());
        if width >= 740.0 {
            assert_eq!(video.right(), tools.left());
            assert_eq!(video.bottom(), bounds.bottom());
        } else {
            assert_eq!(video.bottom(), tools.top());
            assert_eq!(video.width(), width);
        }
        let (_, expanded, tools) = playback_layout(bounds, false);
        assert!(tools.is_none());
        assert_eq!(expanded.width(), width);
        assert_eq!(expanded.top(), bar.bottom());
        assert_eq!(expanded.bottom(), bounds.bottom());
    }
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
    let (bar, video, side) = playback_layout(bounds, open);
    if ui.input(|input| {
        input.pointer.any_pressed()
            && input.pointer.interact_pos().is_some_and(|point| {
                bar.contains(point) || side.is_some_and(|rect| rect.contains(point))
            })
    }) {
        st.player.focus_menu();
    }
    let pal = st.pal();
    let video_fill = if playing { egui::Color32::BLACK } else { pal.bg };
    ui.painter().rect_filled(video, 0.0, video_fill);
    ui.painter().rect_filled(bar, 0.0, pal.bg_sidebar);
    let mut toolbar = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("stream-toolbar")
            .max_rect(bar.shrink2(egui::vec2(8.0, 4.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    toolbar.set_clip_rect(bar);
    if playing {
        let label = if open { "收起工具" } else { "会话工具" };
        if toolbar.selectable_label(open, label).on_hover_text("Ctrl+Shift+M").clicked() {
            st.player.toggle_sidebar();
            ui.ctx().request_repaint();
        }
        let full = if st.player.fullscreen() { "退出全屏" } else { "全屏" };
        if toolbar.button(full).on_hover_text("F11").clicked() {
            st.player.toggle_fullscreen(ui.ctx());
        }
        focus_video |= toolbar.button("聚焦画面").on_hover_text("将键鼠交给播放画面 · F6").clicked();
    }
    let stop = if phase == Phase::Pairing { "取消配对" } else { "结束串流" };
    end |= toolbar.button(egui::RichText::new(stop).color(pal.danger))
        .on_hover_text("Ctrl+Shift+Q").clicked();
    if playing && toolbar.available_width() > 190.0 {
        toolbar.small("Ctrl+Alt+Shift+Z  释放鼠标");
    }
    if toolbar.available_width() > 80.0 {
        toolbar.add(egui::Label::new(peer).truncate());
    }
    let Some(side) = side else {
        return StreamSurface { video, end, focus_video };
    };
    ui.painter().rect_filled(side, 0.0, pal.bg_sidebar);
    let mut sidebar = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("stream-sidebar")
            .max_rect(side.shrink(12.0))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    sidebar.set_clip_rect(side.intersect(ui.clip_rect()));
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut sidebar, |ui| {
        ui.heading(peer);
        match phase {
            Phase::Pairing => {
                ui.label("请让对方在共享页面输入配对窗口显示的 PIN。配对完成后关闭配对窗口，再启动串流。");
            }
            Phase::Waiting => {
                ui.spinner();
                ui.label("正在等待串流画面…");
            }
            Phase::Embedded => {}
        }
        if direct {
            ui.label(format!("直连 · 已启动 {}", traffic::duration(st.player.elapsed())));
            ui.small("直连流量不经过轻舟通道。画面聚焦后按 Ctrl+Alt+Shift+S 查看播放器统计。");
        }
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
            ui.collapsing("键盘、鼠标与性能统计", crate::moonlight::playback_controls);
        }
        if playing {
            ui.separator();
            ui.collapsing("键盘快捷键", |ui| {
                ui.strong("轻舟工具栏聚焦时");
                ui.label("Ctrl+Shift+M  切换会话工具\nF11  切换全屏\nF6  聚焦画面\nCtrl+Shift+Q  结束串流");
                ui.strong("画面聚焦时");
                ui.label("Ctrl+Alt+Shift+Z  捕获或释放鼠标\nCtrl+Alt+Shift+M  切换鼠标模式\nCtrl+Alt+Shift+S  切换性能统计");
                ui.small("释放鼠标后，点击轻舟工具栏即可返回本机操作。");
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
    let (permissions, stats) = match &net.active {
        Some(Active::Viewing { viewer, .. }) => (viewer.host_permissions(), Some(traffic::sample(&ctx, started, viewer))),
        _ => (None, None),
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
        ui.label(format!("轻舟通道 · {} · {}", session.path, traffic::duration(started.elapsed())));
        ui.small(format!("设备 {}", session.peer));
        if !st.player.uses_bridge() {
            ui.small("本次选择直连，以下通道统计不含直连串流。");
        }
        ui.separator();
        if let Some(stats) = stats {
            stats.show(ui);
        }
        ui.collapsing("连接信息", |ui| {
            ui.label("轻舟数据通道已加密");
            let mut permissions = vec!["串流"];
            if p.files { permissions.push("文件"); }
            if p.terminal { permissions.push("终端"); }
            ui.label(format!("对端授权  {}", permissions.join("、")));
            ui.small("速率与累计包含此通道内的串流、文件和控制消息。画面聚焦后按 Ctrl+Alt+Shift+S 查看播放器统计。");
        });
        ui.separator();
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
                    ui.label("已记住的设备通过验证后可自动配对。临时连接请核对设备，再确认配对。可随时断开通道或关闭共享。");
                    #[cfg(windows)]
                    super::settings::sunshine::show(ui, &pal);
                }
                Some(Active::Viewing { viewer, .. }) => {
                    match viewer.host_permissions() {
                        None => { #[cfg(windows)] { st.stream_launch = None; } ui.spinner(); ui.label("正在等待被控端批准串流…"); }
                        Some(p) if p.sunshine_stream => {
                            traffic::sample(&ctx, session.started, viewer).show(ui);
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
