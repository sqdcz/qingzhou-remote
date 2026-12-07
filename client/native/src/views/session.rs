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
use crate::widgets::{self, text};

pub fn show(ui: &mut egui::Ui, st: &mut State, net: &mut crate::net_task::NetTask) {
    let Some(sess) = st.session.clone() else { return };
    let ctx = ui.ctx().clone();
    let pal = st.pal();
    let hosting = matches!(net.active, Some(Active::Hosting { .. }));
    let mut close = false;
    let mut want_quality = None;
    let mut custom_request = None;
    let mut want_keyframe = false;
    let mut open_term = None;
    ctx.request_repaint_after(std::time::Duration::from_millis(16));

    let drawer_id = ui.id().with(("session-tools", sess.started));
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
    });
    let (stage, drawer_rect) = session_layout(ui.available_rect_before_wrap(), tools_open);
    let p = ui.painter().clone();
    if let Some(rect) = drawer_rect {
        p.rect_filled(rect, CornerRadius::ZERO, pal.bg_sidebar);
        let mut drawer = ui.new_child(egui::UiBuilder::new().id_salt("session-drawer").max_rect(rect.shrink(10.0)));
        egui::ScrollArea::vertical().show(&mut drawer, |ui| {
            ui.strong("连接信息");
            ui.label(format!("{} · {}", sess.peer, sess.path));
            ui.small(if st.toggles.e2ee { "端到端加密" } else { "未启用端到端加密" });
            if let Some(Active::Viewing { viewer, texture, source_size, .. }) = net.active.as_ref() {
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
                    ui.label("正在等待首帧");
                }
                ui.label(match viewer.rtt_ms() {
                    None => "往返延迟  待测".to_owned(),
                    Some(0) => "往返延迟  <1 ms".to_owned(),
                    Some(ms) => format!("往返延迟  {ms} ms"),
                });
                ui.separator();
                ui.strong("画质");
                let quality_id = drawer_id.with("video-request");
                let mut settings = ctx.data(|d| d.get_temp::<VideoSettings>(quality_id)).unwrap_or_default();
                ui.horizontal_wrapped(|ui| {
                    for (i, label) in ["流畅", "均衡", "清晰"].iter().enumerate() {
                        if ui.selectable_label(settings.preset == Some(i as u8), *label).clicked() {
                            settings.preset = Some(i as u8);
                            want_quality = settings.preset;
                        }
                    }
                });
                ui.collapsing("自定义画质", |ui| {
                    let (edge, name) = VIDEO_SIZES[settings.size];
                    ui.label(format!("最长边  {edge} px · {name}"));
                    ui.add(egui::Slider::new(&mut settings.size, 0..=VIDEO_SIZES.len() - 1).show_value(false));
                    ui.label("目标码率");
                    ui.add(egui::Slider::new(&mut settings.mbps, 0.5..=100.0).logarithmic(true).step_by(0.5).suffix(" Mbps"));
                    ui.label("目标帧率");
                    ui.add(egui::Slider::new(&mut settings.fps, 10..=60).suffix(" fps"));
                    if ui.button("应用自定义画质").clicked() {
                        settings.preset = None;
                        custom_request = Some(settings);
                    }
                    ui.small("按原屏比例缩小。beta.7 对端使用兼容画质档位。");
                    if VIDEO_SIZES[settings.size].0 == 7680 {
                        ui.small("Windows 被控端以 JPEG 传输超过 4K 的画面。");
                    }
                });
                ctx.data_mut(|d| d.insert_temp(quality_id, settings));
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
            let interactive = !local_dialog && !ctx.memory(|m| m.any_popup_open());
            capture_input(ui, img, size, drawer_id.with("pointer"), interactive && !st.sec_picking, net);
            if interactive && st.sec_picking {
                secondary_picker(ui, img, st, &pal);
            }
        }
        _ => waiting(&p, stage, &pal, ctx.input(|i| i.time)),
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
    if let Some(q) = want_quality {
        st.quality = q as usize;
        // 真正把画质切到对端编码器，不只是改个提示
        net.send_control(Control::Quality(q));
        st.toast("已发送预设画质请求");
    }
    if let Some(settings) = custom_request {
        for control in settings.controls() {
            net.send_control(control);
        }
        st.toast("已发送自定义画质请求");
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
        net.disconnect(st);
        st.toast("已断开连接");
    }
}

const VIDEO_SIZES: [(u16, &str); 5] = [(1280, "HD"), (1920, "FHD"), (2560, "QHD"), (3840, "4K"), (7680, "8K")];

#[derive(Clone, Copy)]
struct VideoSettings {
    preset: Option<u8>,
    size: usize,
    mbps: f64,
    fps: u8,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self { preset: Some(1), size: 1, mbps: 6.0, fps: 30 }
    }
}

impl VideoSettings {
    fn controls(self) -> [Control; 2] {
        let max_edge = VIDEO_SIZES[self.size].0;
        let quality = match max_edge { 1280 => 0, 1920 => 1, _ => 2 };
        [
            Control::VideoPref { quality, fps: self.fps },
            Control::VideoCustom { max_edge, bitrate_kbps: (self.mbps * 1000.0).round() as u32, fps: self.fps },
        ]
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

fn capture_input(ui: &egui::Ui, img: Rect, size: Vec2, id: egui::Id, enabled: bool, net: &crate::net_task::NetTask) {
    let Some(Active::Viewing { viewer, .. }) = net.active.as_ref() else { return };
    let ctx = ui.ctx();
    let mut state = ctx.data(|d| d.get_temp::<StagePointer>(id)).unwrap_or_default();
    let mut emit = |event| viewer.input(event);
    if enabled && img.is_positive() && size.x >= 1.0 && size.y >= 1.0 && ctx.input(|i| i.focused) {
        let response = ui.interact(img, id.with("stage"), Sense::click_and_drag());
        let over_stage = response.contains_pointer();
        if over_stage && viewer.with_canvas(|c| c.cursor_embedded).unwrap_or(false) {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
        ctx.input(|i| {
            for event in &i.events {
                state.event(event, img, size, &mut emit);
                if over_stage {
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
}

/// 等待首帧
fn waiting(p: &egui::Painter, stage: Rect, pal: &Palette, time: f64) {
    let center = stage.center();
    widgets::spinner(p, center - vec2(0.0, 20.0), 12.0, pal.brand, time);
    text(p, center + vec2(0.0, 12.0), Align2::CENTER_CENTER, "已连接，正在等待首帧", theme::FONT_BODY, Color32::WHITE);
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
    fn custom_quality_preserves_legacy_preset_and_requests_exact_limits() {
        for (size, max_edge, preset, mbps, fps) in [
            (0, 1280, 0, 0.5, 10), (1, 1920, 1, 3.0, 30), (2, 2560, 2, 8.0, 60),
            (3, 3840, 2, 24.5, 30), (4, 7680, 2, 100.0, 60),
        ] {
            let settings = VideoSettings { size, mbps, fps, ..Default::default() };
            let [legacy, custom] = settings.controls();
            assert!(matches!(legacy, Control::VideoPref { quality, fps: f } if quality == preset && f == fps));
            assert!(matches!(custom, Control::VideoCustom { max_edge: e, bitrate_kbps, fps: f }
                if e == max_edge && bitrate_kbps == (mbps * 1000.0) as u32 && f == fps));
        }
    }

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
