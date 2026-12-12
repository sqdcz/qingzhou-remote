//! 远程会话工作区。
//!
//! 画面来自 `net_task` 建好的纹理；本窗口只负责：
//!
//! - 把纹理按"等比缩放、居中、不拉伸"摆到舞台区
//! - 把舞台区的鼠标键盘翻译成远端坐标，交给 Viewer
//! - 状态条显示真实的链路类型、帧率、码率
//!
//! 画面还没到时显示"等待首帧"，不会出现黑屏让人以为卡死。

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Rect, Sense, Stroke, Vec2};

use qzoj_proto::Control;

use crate::app::State;
use crate::net_task::Active;
use crate::theme::{self, Palette};
use crate::views::transfer;
use crate::widgets::{self, text};

pub fn show(ui: &mut egui::Ui, st: &mut State, net: &mut crate::net_task::NetTask) {
    let Some(sess) = st.session.clone() else { return };
    let ctx = ui.ctx().clone();
    let pal = st.pal();
    let hosting = matches!(net.active, Some(Active::Hosting { .. }));
    let waiting_for_approval = net.connect_lan && !sess.has_image
        && matches!(&net.active, Some(Active::Viewing { viewer, .. }) if viewer.host_permissions().is_none());
    #[cfg(windows)]
    if let Some((started, pair, rx)) = &st.stream_launch {
        if *started != sess.started { st.stream_launch = None; }
        else if let Ok(result) = rx.try_recv() {
            let size = match net.active.as_ref() {
                Some(Active::Viewing { source_size: (w,h), .. }) if *w > 0 && *h > 0 => Some((*w as u32,*h as u32)),
                _ => None,
            };
            let result = result.and_then(|host| if *pair { crate::moonlight::pair(&host) } else { crate::moonlight::stream_saved(&host, st.video_settings, size) });
            st.stream_launch = None;
            st.toast(result.err().unwrap_or_else(|| "已启动 Moonlight".into()));
        }
    }
    let file_permission = transfer::send_permission(st, net.active.as_ref(), &ctx);
    let dragging_files = ctx.input(|i| !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty());
    let mut close = false;
    let mut want_keyframe = false;
    let mut open_term = None;
    ctx.request_repaint_after(std::time::Duration::from_millis(16));

    let drawer_id = ui.id().with(("session-tools", sess.started));
    let pointer_id = pointer_id(&sess);
    let mut tools_open = ctx.data(|d| d.get_temp::<bool>(drawer_id)).unwrap_or(false);
    egui::Frame::new().fill(pal.card).inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = ui.button(egui::RichText::new("断开连接").color(pal.danger)).clicked();
            if ui.selectable_label(tools_open, if tools_open { "收起工具" } else { "会话工具" }).clicked() {
                tools_open = !tools_open;
                ctx.data_mut(|d| d.insert_temp(drawer_id, tools_open));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.strong(if hosting { "共享本机" } else { "远程桌面" });
                ui.add(egui::Label::new(&sess.name).truncate()).on_hover_text(&sess.name);
            });
        });
        if let Some(Active::Viewing { viewer, source_size, .. }) = net.active.as_ref() {
            ui.horizontal_wrapped(|ui| {
                ui.small(st.video_settings.summary());
                ui.small(format!("{} fps", st.video_settings.limits().2));
                ui.separator();
                if viewer.host_permissions().is_some_and(|permissions| !permissions.input) {
                    ui.colored_label(pal.warning, "仅观看 · 对端未授予键鼠");
                }
                if sess.has_image {
                    ui.small(format!("实际 {} × {} · {:.2} Mbps", source_size.0, source_size.1,
                        viewer.video_bitrate_kbps() as f64 / 1000.0));
                    ui.small(format!("{:.1} 次更新/秒", sess.fps));
                } else {
                    ui.small(if waiting_for_approval { "一次性码已校验，等待对方批准" } else { "等待首帧" });
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            match file_permission {
                Ok(()) => {
                    let hint = if dragging_files { "松开鼠标，将文件发送到对方的接收目录" }
                        else { "拖入文件发送到对方的接收目录" };
                    ui.small(hint).on_hover_text(transfer::RECEIVE_LOCATION);
                }
                Err(reason) => {
                    ui.colored_label(pal.danger, reason);
                }
            }
            #[cfg(windows)]
            if ui.add_enabled(file_permission.is_ok(), egui::Button::new("选择文件"))
                .on_disabled_hover_text(file_permission.err().unwrap_or_default()).clicked() {
                transfer::choose_file(st, net.active.as_ref(), &ctx);
            }
        });
    });
    let (stage, drawer_rect) = session_layout(ui.available_rect_before_wrap(), tools_open);
    let p = ui.painter().clone();
    if let Some(rect) = drawer_rect {
        p.rect_filled(rect, CornerRadius::ZERO, pal.bg_sidebar);
        let mut drawer = ui.new_child(egui::UiBuilder::new().id_salt("session-drawer").max_rect(rect.shrink(10.0)));
        egui::ScrollArea::vertical().show(&mut drawer, |ui| {
            ui.strong("连接信息");
            ui.label(format!("{} · {}", sess.peer, sess.path));
            ui.small("数据通道已加密");
            if let Some(Active::Viewing { viewer, texture, source_size, .. }) = net.active.as_ref() {
                ui.separator();
                if let Some(p) = viewer.host_permissions() {
                    let mut allowed = vec!["观看"];
                    for (enabled, label) in [(p.input, "键鼠"), (p.clipboard, "剪贴板"), (p.files, "文件"),
                        (p.terminal, "终端"), (p.port_forward, "端口转发"), (p.sunshine_stream, "Sunshine 串流")] {
                        if enabled { allowed.push(label); }
                    }
                    ui.label(format!("对端授权  {}", allowed.join("、")));
                } else { ui.small("对端尚未通告权限，旧版主机无逐项授权状态"); }
                ui.separator();
                ui.strong("实时统计");
                if let Some((w, h, frames, keys, age)) = viewer.with_canvas(|c| {
                    (c.frames > 0).then(|| (c.width, c.height, c.frames, c.keys, c.at.elapsed()))
                }).flatten() {
                    ui.label(format!("接收画面  {w} × {h}"));
                    ui.label(format!("画面更新  {:.1} 次/秒", sess.fps));
                    ui.label(format!("视频接收  {:.2} Mbps", viewer.video_bitrate_kbps() as f64 / 1000.0));
                    ui.collapsing("诊断详情", |ui| {
                        if let Some(texture) = texture {
                            let [tw, th] = texture.size();
                            if (tw, th) != (source_size.0 as usize, source_size.1 as usize) {
                                ui.label(format!("本机显示纹理  {tw} × {th}（显卡上限）"));
                            }
                        }
                        let (sent, received) = viewer.totals();
                        ui.label(format!("累计接收  {:.2} MiB", received as f64 / 1_048_576.0));
                        ui.label(format!("累计发送  {:.2} MiB", sent as f64 / 1_048_576.0));
                        ui.label(format!("解码更新  {frames} 次 · 关键帧 {keys}"));
                        ui.label(format!("上次画面更新  {:.1} 秒前", age.as_secs_f32()));
                    });
                } else {
                    ui.label(if waiting_for_approval { "请让对方在轻舟中批准连接" } else { "正在等待首帧" });
                }
                ui.label(match viewer.rtt_ms() {
                    None => "往返延迟  待测".to_owned(),
                    Some(0) => "往返延迟  <1 ms".to_owned(),
                    Some(ms) => format!("往返延迟  {ms} ms"),
                });
                ui.separator();
                #[cfg(windows)]
                ui.horizontal_wrapped(|ui| {
                    for (label, pair) in [("Moonlight 配对", true), ("启动 Moonlight 串流", false)] {
                        if ui.add_enabled(st.stream_launch.is_none() && st.profiles.streaming().1 != "forced_relay", egui::Button::new(label))
                            .on_disabled_hover_text(if st.profiles.streaming().1 == "forced_relay" { "Moonlight 无法保证只使用指定中继" } else { "正在选择串流线路" }).clicked() {
                            let (hosts, mode) = st.profiles.streaming();
                            let hosts = hosts.to_vec();
                            let bridge = viewer.sunshine_starter();
                            let (tx, rx) = std::sync::mpsc::channel();
                            st.stream_launch = Some((sess.started, pair, rx));
                            let repaint = ui.ctx().clone();
                            std::thread::spawn(move || { let _ = tx.send(crate::moonlight::select_target(&hosts, mode, bridge)); repaint.request_repaint(); });
                        }
                    }
                });
                crate::video_settings::controls(ui, st);
                ui.separator();
                want_keyframe = ui.button("刷新画面").clicked();
                let label = if st.sec_picking { "取消框选" } else if st.secondary.is_some() { "恢复整屏" } else { "框选副屏" };
                if ui.add_enabled(sess.has_image, egui::Button::new(label)).clicked() {
                    if st.secondary.is_some() { st.sec_pending = Some((-1.0, 0.0, 0.0, 0.0)); }
                    else { st.sec_picking = !st.sec_picking; }
                    st.sec_drag = None;
                }
                if ui.button("远程终端").clicked() { open_term = Some(!st.term_open); }
            }
        });
    }
    p.rect_filled(stage, CornerRadius::ZERO, Color32::from_rgb(15, 20, 29));
    let tex = match net.active.as_ref() {
        Some(Active::Viewing { texture, source_size, .. }) => texture.as_ref().map(|t| (t, *source_size)),
        _ => None,
    };
    // 被控端没有画面可看，显示"正在共享"而不是"等待画面"

    match (tex, &st.session, hosting) {
        (_, _, true) => sharing(&p, stage, &pal, &sess, st.toggles.privacy),
        (Some((t, (w, h))), Some(s), _) if s.has_image => {
            let size = vec2(w as f32, h as f32);
            let img = fit_inside(size, stage);
            p.image(t.id(), img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            let local_dialog = st.term_open || st.dialog.is_some() || st.incoming.is_some() || st.lock_guide;
            let interactive = !local_dialog && !dragging_files && !ctx.memory(|m| m.any_popup_open());
            let local = capture_input(ui, img, size, pointer_id, interactive && !st.sec_picking, net);
            if let Some(Active::Viewing { viewer, uploaded, .. }) = net.active.as_ref() {
                viewer.with_canvas(|canvas| {
                    let cursor = &canvas.cursor;
                    if cursor.clean_version == 0 || *uploaded < cursor.clean_version { return; }
                    if local.is_some() { ctx.set_cursor_icon(egui::CursorIcon::None); }
                    if !cursor.visible { return; }
                    if cursor.buttons != 0 {
                        let keys: Vec<_> = ["左", "中", "右"].into_iter().enumerate()
                            .filter_map(|(i, label)| (cursor.buttons & (1 << i) != 0).then_some(label)).collect();
                        p.text(img.right_top() + vec2(-4., 4.), Align2::RIGHT_TOP, keys.join("+"),
                            egui::FontId::proportional(13.), Color32::WHITE);
                    }
                    let id = drawer_id.with("cursor");
                    draw_feedback(&ctx, &p, img, canvas, (cursor.x, cursor.y), id.with("remote"));
                    if let Some(pos) = local {
                        let (px, py) = image_pixel(img, size, pos);
                        let x = crate::net::session::source_coordinate(px, w, cursor.source.0, 0);
                        let y = crate::net::session::source_coordinate(py, h, cursor.source.1, 0);
                        if (x as u32, y as u32) != (cursor.x, cursor.y) {
                            draw_feedback(&ctx, &p, img, canvas, (x as u32, y as u32), id.with("local"));
                        }
                    }
                });
            }
            if interactive && st.sec_picking {
                secondary_picker(ui, img, st, &pal);
            }
        }
        _ => waiting(&p, stage, &pal, ctx.input(|i| i.time), waiting_for_approval),
    }
    if dragging_files {
        let color = if file_permission.is_ok() { pal.brand } else { pal.danger };
        p.rect_stroke(stage, CornerRadius::ZERO, Stroke::new(2.0, color), egui::StrokeKind::Inside);
    }


    // 框选结果：归一化矩形 → 远端像素
    if let Some((nx, ny, nw, nh)) = st.sec_pending.take() {
        st.sec_picking = false;
        if nx < 0.0 {
            // -1 是"恢复整屏"的暗号
            st.sec_send = Some(None);
        } else {
            let (sw, sh) = match net.active.as_ref() {
                Some(Active::Viewing { viewer, .. }) => viewer.screen,
                _ => return,
            };
            let x = (nx * sw as f32).round() as u32;
            let y = (ny * sh as f32).round() as u32;
            let w = (nw * sw as f32).round() as u32;
            let h = (nh * sh as f32).round() as u32;
            st.sec_send = Some(Some(qzoj_proto::SecondaryArea { x, y, w, h }.sane()));
        }
    }

    if want_keyframe {
        net.send_control(Control::Keyframe);
        st.toast("已请求重新发送完整画面");
    }
    if let Some(on) = open_term {
        if on {
            net.open_terminal(st);
        } else {
            net.close_terminal(st);
        }
    }
    // 终端面板要盖在画面之上，单独一层
    if st.term_open {
        term_panel(&ctx, st);
    }

    if close {
        release_input(&ctx, st, net);
        net.disconnect(st);
        st.toast("已断开连接");
    }
}

/// 宽窗口右侧停靠工具，窄窗口下方停靠；收起后整块空间用于远程画面。
fn session_layout(bounds: Rect, tools_open: bool) -> (Rect, Option<Rect>) {
    if !tools_open { return (bounds, None); }
    let mut stage = bounds;
    let mut drawer = bounds;
    if bounds.width() >= 740.0 {
        stage.max.x -= 228.0;
        drawer.min.x = stage.max.x;
    } else {
        stage.max.y -= (bounds.height() * 0.45).min(204.0);
        drawer.min.y = stage.max.y;
    }
    (stage, Some(drawer))
}

/// 按比例将完整的远端画面居中放入舞台。
fn fit_inside(content: Vec2, stage: Rect) -> Rect {
    if content.x <= 0.0 || content.y <= 0.0 {
        return stage;
    }
    let scale = (stage.width() / content.x).min(stage.height() / content.y);
    let size = content * scale;
    Rect::from_center_size(stage.center(), size)
}

fn draw_feedback(ctx: &egui::Context, painter: &egui::Painter, img: Rect,
    canvas: &crate::net::session::Canvas, (x, y): (u32, u32), id: egui::Id) {
    let cursor = &canvas.cursor;
    let Some(shape) = &cursor.shape else { return };
    let origin = (x as i64 - shape.hot_x as i64, y as i64 - shape.hot_y as i64);
    type Cached = (std::sync::Arc<qzoj_proto::CursorShape>, Option<(u64, u32, u32)>, egui::TextureHandle);
    let stamp = (canvas.version, x, y);
    let texture = ctx.data(|d| d.get_temp::<Cached>(id))
        .filter(|(s, key, _)| std::sync::Arc::ptr_eq(s, shape) && key.map_or(true, |k| k == stamp))
        .map(|(_, _, tex)| tex).unwrap_or_else(|| {
            let mut rgba = shape.rgba.clone();
            let mut depends_on_frame = false;
            for (index, px) in rgba.chunks_exact_mut(4).enumerate() {
                if px[3] != 0 || px[..3] == [0, 0, 0] { continue; }
                depends_on_frame = true;
                let sx = origin.0 + (index % shape.width as usize) as i64;
                let sy = origin.1 + (index / shape.width as usize) as i64;
                if sx < 0 || sy < 0 || sx >= cursor.source.0 as i64 || sy >= cursor.source.1 as i64 { continue; }
                let bx = (sx as u64 * canvas.width as u64 / cursor.source.0 as u64) as usize;
                let by = (sy as u64 * canvas.height as u64 / cursor.source.1 as u64) as usize;
                let offset = (by * canvas.width as usize + bx) * 4;
                if let Some(bg) = canvas.pixels.get(offset..offset + 3) {
                    for i in 0..3 { px[i] ^= bg[i]; }
                    px[3] = 255;
                }
            }
            let image = egui::ColorImage::from_rgba_unmultiplied([shape.width as usize, shape.height as usize], &rgba);
            let tex = ctx.load_texture("session-cursor", image, egui::TextureOptions::NEAREST);
            ctx.data_mut(|d| d.insert_temp(id, (shape.clone(), depends_on_frame.then_some(stamp), tex.clone())));
            tex
        });
    let scale = img.size() / vec2(cursor.source.0 as f32, cursor.source.1 as f32);
    let rect = Rect::from_min_size(img.min + vec2(origin.0 as f32, origin.1 as f32) * scale,
        vec2(shape.width as f32, shape.height as f32) * scale);
    painter.with_clip_rect(img.intersect(painter.clip_rect())).image(texture.id(), rect,
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
}

#[derive(Clone, Default)]
struct StagePointer {
    held: Vec<qzoj_proto::MouseButton>,
    last: (i32, i32),
}

impl StagePointer {
    fn cancel(&mut self, emit: &mut impl FnMut(qzoj_proto::InputKind)) {
        for button in self.held.drain(..) {
            emit(qzoj_proto::InputKind::Mouse { x: self.last.0, y: self.last.1, action: qzoj_proto::MouseKind::Up(button) });
        }
    }

    fn event(&mut self, event: &egui::Event, img: Rect, size: Vec2, emit: &mut impl FnMut(qzoj_proto::InputKind)) {
        use egui::Event;
        use qzoj_proto::{MouseButton, MouseKind};
        let (pos, action) = match *event {
            Event::PointerMoved(pos) if img.contains(pos) || !self.held.is_empty() => (pos, MouseKind::Move),
            Event::PointerButton { pos, button, pressed, .. } => {
                let button = match button {
                    egui::PointerButton::Primary => MouseButton::Left,
                    egui::PointerButton::Secondary => MouseButton::Right,
                    egui::PointerButton::Middle => MouseButton::Middle,
                    _ => return,
                };
                if pressed {
                    if !img.contains(pos) || self.held.contains(&button) { return; }
                    self.held.push(button);
                    (pos, MouseKind::Down(button))
                } else {
                    let Some(index) = self.held.iter().position(|b| *b == button) else { return };
                    self.held.remove(index);
                    (pos, MouseKind::Up(button))
                }
            }
            Event::WindowFocused(false) | Event::PointerGone => { self.cancel(emit); return; }
            _ => return,
        };
        self.last = image_pixel(img, size, pos);
        emit(qzoj_proto::InputKind::Mouse { x: self.last.0, y: self.last.1, action });
    }
}

fn image_pixel(img: Rect, size: Vec2, pos: egui::Pos2) -> (i32, i32) {
    let relative = (pos - img.min) / img.size();
    let pixel = relative * size;
    (pixel.x.floor().clamp(0.0, size.x - 1.0) as i32, pixel.y.floor().clamp(0.0, size.y - 1.0) as i32)
}

fn pointer_id(session: &crate::app::Session) -> egui::Id {
    egui::Id::new(("session-pointer", session.started))
}

pub(crate) fn release_input(ctx: &egui::Context, st: &State, net: &crate::net_task::NetTask) {
    let (Some(session), Some(Active::Viewing { viewer, .. })) = (&st.session, &net.active) else { return };
    let id = pointer_id(session);
    let mut pointer = ctx.data_mut(|data| data.remove_temp::<StagePointer>(id)).unwrap_or_default();
    pointer.cancel(&mut |event| viewer.input(event));
}

fn capture_input(ui: &egui::Ui, img: Rect, size: Vec2, id: egui::Id, enabled: bool, net: &crate::net_task::NetTask) -> Option<egui::Pos2> {
    let Some(Active::Viewing { viewer, .. }) = net.active.as_ref() else { return None };
    let mut local = None;
    let ctx = ui.ctx();
    let mut state = ctx.data(|d| d.get_temp::<StagePointer>(id)).unwrap_or_default();
    let mut emit = |event| viewer.input(event);
    if enabled && img.is_positive() && size.x >= 1.0 && size.y >= 1.0 && ctx.input(|i| i.focused) {
        let response = ui.interact(img, id.with("stage"), Sense::click_and_drag());
        let over_stage = response.contains_pointer();
        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        let stage_keyboard = response.has_focus() || (over_stage && ctx.memory(|m| m.focused().is_none()));
        if over_stage { local = ctx.input(|i| i.pointer.hover_pos()); }
        ctx.input(|i| {
            for event in &i.events {
                state.event(event, img, size, &mut emit);
                if stage_keyboard {
                    if let egui::Event::Text(text) = event {
                        if !text.is_empty() { emit(qzoj_proto::InputKind::Text(text.clone())); }
                    }
                }
            }
            if over_stage && i.raw_scroll_delta.y.abs() > 0.5 {
                if let Some(pos) = i.pointer.latest_pos() {
                    let (x, y) = image_pixel(img, size, pos);
                    let scroll = i.raw_scroll_delta.y;
                    let dy = ((scroll.abs() / 40.0).ceil() * scroll.signum()) as i32;
                    emit(qzoj_proto::InputKind::Mouse { x, y, action: qzoj_proto::MouseKind::Wheel(dy) });
                }
            }
        });
    } else { state.cancel(&mut emit); }
    ctx.data_mut(|d| d.insert_temp(id, state));
    local
}

/// 等待首帧
fn waiting(p: &egui::Painter, stage: Rect, pal: &Palette, time: f64, waiting_for_approval: bool) {
    let center = stage.center();
    widgets::spinner(p, center - vec2(0.0, 20.0), 12.0, pal.brand, time);
    let message = if waiting_for_approval { "一次性码已校验，请让对方批准连接" } else { "已获批准，正在等待首帧" };
    text(p, center + vec2(0.0, 12.0), Align2::CENTER_CENTER, message, theme::FONT_BODY, Color32::WHITE);
}

/// 被控端画面区：告诉用户屏幕正在被谁看着
fn sharing(p: &egui::Painter, stage: Rect, pal: &Palette, sess: &crate::app::Session, privacy: bool) {
    if privacy {
        // 隐私模式：整屏边缘画醒目红框，提醒旁边的人"正在被共享"
        let edge = 6.0;
        let warn = Color32::from_rgb(0xE5, 0x48, 0x4D);
        p.rect_filled(Rect::from_min_size(stage.min, vec2(stage.width(), edge)), CornerRadius::ZERO, warn);
        p.rect_filled(Rect::from_min_size(pos2(stage.left(), stage.bottom() - edge), vec2(stage.width(), edge)), CornerRadius::ZERO, warn);
        p.rect_filled(Rect::from_min_size(stage.min, vec2(edge, stage.height())), CornerRadius::ZERO, warn);
        p.rect_filled(Rect::from_min_size(pos2(stage.right() - edge, stage.top()), vec2(edge, stage.height())), CornerRadius::ZERO, warn);
    }
    let c = stage.center();
    widgets::draw_icon(
        p,
        Rect::from_center_size(pos2(c.x, c.y - 34.0), Vec2::splat(34.0)),
        widgets::Icon::Monitor,
        pal.brand,
        1.6,
    );
    text(
        p,
        pos2(c.x, c.y + 14.0),
        Align2::CENTER_CENTER,
        format!("{} 正在控制这台设备", sess.peer),
        theme::FONT_TITLE - 4.0,
        Color32::from_white_alpha(230),
    );
    text(
        p,
        pos2(c.x, c.y + 42.0),
        Align2::CENTER_CENTER,
        "可随时在工具栏断开连接",
        theme::FONT_SMALL,
        Color32::from_white_alpha(140),
    );
}


/// 框选副屏区域。
///
/// 交互刻意做得和截图工具一样：按住拖一个框，松手生效。
/// 拖的时候画面压暗，只让选中的那块保持原亮度——
/// 这样用户能直接看出"投过去的会是哪一块"。
fn secondary_picker(ui: &egui::Ui, img: Rect, st: &mut State, pal: &Palette) {
    let p = ui.painter();

    let resp = ui.interact(img, ui.id().with("sec-pick"), Sense::click_and_drag());

    let norm = |pos: egui::Pos2| -> (f32, f32) {
        (
            ((pos.x - img.left()) / img.width()).clamp(0.0, 1.0),
            ((pos.y - img.top()) / img.height()).clamp(0.0, 1.0),
        )
    };

    if resp.drag_started() {
        if let Some(pos) = ui.ctx().pointer_latest_pos() {
            let n = norm(pos);
            st.sec_drag = Some((n, n));
        }
    }
    if resp.dragged() {
        if let (Some((a, _)), Some(pos)) = (st.sec_drag, ui.ctx().pointer_latest_pos()) {
            st.sec_drag = Some((a, norm(pos)));
        }
    }
    if resp.drag_stopped() {
        if let Some(((x0, y0), (x1, y1))) = st.sec_drag.take() {
            let x = x0.min(x1);
            let y = y0.min(y1);
            let w = (x1 - x0).abs();
            let h = (y1 - y0).abs();
            // 太小的框多半是误触，直接当取消
            if w > 0.03 && h > 0.03 {
                st.sec_pending = Some((x, y, w, h));
            } else {
                st.sec_picking = false;
            }
        }
    }

    let sel = st.sec_drag.or(match st.sec_pending {
        Some((x, y, w, h)) => Some(((x, y), (x + w, y + h))),
        None => None,
    });

    // 压暗未选中部分：只画四块，不用逐像素遮罩
    if let Some(((x0, y0), (x1, y1))) = sel {
        let r = Rect::from_min_max(
            pos2(img.left() + x0.min(x1) * img.width(), img.top() + y0.min(y1) * img.height()),
            pos2(img.left() + x0.max(x1) * img.width(), img.top() + y0.max(y1) * img.height()),
        );
        let dark = Color32::from_black_alpha(110);
        p.rect_filled(Rect::from_min_max(img.min, pos2(img.right(), r.top())), CornerRadius::ZERO, dark);
        p.rect_filled(Rect::from_min_max(pos2(img.left(), r.bottom()), img.max), CornerRadius::ZERO, dark);
        p.rect_filled(Rect::from_min_max(pos2(img.left(), r.top()), pos2(r.left(), r.bottom())), CornerRadius::ZERO, dark);
        p.rect_filled(Rect::from_min_max(pos2(r.right(), r.top()), pos2(img.right(), r.bottom())), CornerRadius::ZERO, dark);
        p.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, pal.brand), egui::StrokeKind::Middle);
        // 尺寸提示跟在框右下角
        let label = format!(
            "{:.0}% × {:.0}%",
            (x1 - x0).abs() * 100.0,
            (y1 - y0).abs() * 100.0
        );
        text(
            &p,
            pos2(r.right() - 4.0, r.bottom() + 12.0),
            Align2::RIGHT_TOP,
            &label,
            theme::FONT_TINY,
            pal.brand,
        );
    } else {
        p.rect_filled(img, CornerRadius::ZERO, Color32::from_black_alpha(70));
    }

    // 顶部提示条
    let tip = Rect::from_min_size(
        pos2(img.center().x - 130.0, img.top() + 14.0),
        vec2(260.0, 30.0),
    );
    p.rect_filled(tip, CornerRadius::same(15), Color32::from_black_alpha(190));
    text(
        &p,
        tip.center(),
        Align2::CENTER_CENTER,
        "拖动框选要投送到副屏的区域",
        theme::FONT_SMALL,
        Color32::WHITE,
    );
}

/* ==========================================================================
   远程终端面板
   ========================================================================== */

/// 终端不是一个嵌在窗口里的假终端，而是「本机端口 + 系统终端」。
///
/// 面板本身只做三件事：说清楚现在什么状态、给出可复制的一行命令、
/// 提供「拉起终端」按钮。真的终端窗口由系统程序开，体验与本机终端一致。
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
#[cfg(test)]
mod workspace_ui_tests {
    use super::*;

    #[test]
    fn stage_drag_preserves_down_position_order_and_release_outside() {
        use qzoj_proto::{InputKind, MouseButton, MouseKind};
        let mut state = StagePointer::default();
        let img = Rect::from_min_size(pos2(20.0, 30.0), vec2(100.0, 50.0));
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut events = Vec::new();
        for event in [button(pos2(10.0, 10.0), true), button(pos2(45.0, 55.0), true),
            egui::Event::PointerMoved(pos2(95.0, 75.0)), button(pos2(140.0, 90.0), false)] {
            state.event(&event, img, vec2(200.0, 100.0), &mut |e| events.push(e));
        }
        assert!(matches!(events.as_slice(), [
            InputKind::Mouse { x: 50, y: 50, action: MouseKind::Down(MouseButton::Left) },
            InputKind::Mouse { x: 150, y: 90, action: MouseKind::Move },
            InputKind::Mouse { x: 199, y: 99, action: MouseKind::Up(MouseButton::Left) },
        ]));
        assert!(state.held.is_empty());
    }

    #[test]
    fn pointer_loss_releases_drag_once_even_after_outside_moves() {
        use qzoj_proto::{InputKind, MouseKind};
        let mut state = StagePointer::default();
        let img = Rect::from_min_size(pos2(10.0, 10.0), vec2(80.0, 60.0));
        for _ in 0..1024 {
            let mut ups = 0;
            for event in [egui::Event::PointerButton { pos: img.center(), button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() },
                egui::Event::PointerMoved(pos2(9999.0, -5.0)), egui::Event::PointerGone, egui::Event::WindowFocused(false)] {
                state.event(&event, img, vec2(7680.0, 4320.0), &mut |ev| {
                    if let InputKind::Mouse { x, y, action: MouseKind::Up(_) } = ev { assert_eq!((x, y), (7679, 0)); ups += 1; }
                });
            }
            assert_eq!(ups, 1);
        }
    }

    #[test]
    fn tools_release_the_entire_canvas_when_collapsed() {
        for (width, height) in [(1280.0, 720.0), (580.0, 400.0)] {
            let bounds = Rect::from_min_size(pos2(4.0, 52.0), vec2(width, height));
            assert_eq!(session_layout(bounds, false), (bounds, None));
            let (stage, drawer) = session_layout(bounds, true);
            let drawer = drawer.unwrap();
            assert!(bounds.contains_rect(stage) && bounds.contains_rect(drawer));
            assert_eq!(stage.area() + drawer.area(), bounds.area());
            if width >= 740.0 { assert_eq!(stage.right(), drawer.left()); }
            else { assert_eq!(stage.bottom(), drawer.top()); }
            let image = fit_inside(vec2(1920.0, 1080.0), stage);
            assert!(stage.expand(0.01).contains_rect(image));
            assert!((image.aspect_ratio() - 16.0 / 9.0).abs() < 0.0001);
        }
    }
}
