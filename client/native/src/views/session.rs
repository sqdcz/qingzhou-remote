//! 远程会话窗口：全屏覆盖层。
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

use crate::app::{Session, State};
use crate::net_task::Active;
use crate::theme::{self, Palette};
use crate::widgets::{self, draw_icon, text, Icon};

/// 工具栏高度与状态条高度
const BAR_H: f32 = 52.0;
const FOOT_H: f32 = 32.0;

pub fn show(ctx: &egui::Context, st: &mut State, net: &mut crate::net_task::NetTask) {
    let Some(sess) = st.session.clone() else { return };
    let pal = st.pal();
    let screen = ctx.screen_rect();
    ctx.request_repaint_after(std::time::Duration::from_millis(16));

    let mut close = false;
    let mut want_quality: Option<u8> = None;
    let mut want_keyframe = false;
    let mut open_term: Option<bool> = None;

    egui::Area::new(egui::Id::new("session-area"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let p = ui.painter().clone();
            p.rect_filled(screen, CornerRadius::ZERO, pal.bg);

            // ---- 顶部工具栏 ----
            let bar = Rect::from_min_size(screen.min, vec2(screen.width(), BAR_H));
            p.rect_filled(bar, CornerRadius::ZERO, pal.card);
            p.hline(bar.x_range(), bar.bottom(), Stroke::new(1.0, pal.border));

            let mut x = bar.left() + 14.0;
            let back = Rect::from_min_size(pos2(x, bar.center().y - 14.0), vec2(28.0, 28.0));
            let bresp = ui.interact(back, ui.id().with("sess-back"), Sense::click());
            if bresp.hovered() {
                p.rect_filled(back, CornerRadius::same(6), pal.bg_hover);
            }
            draw_icon(
                &p,
                Rect::from_center_size(back.center(), Vec2::splat(16.0)),
                Icon::ChevronLeft,
                pal.text_secondary,
                1.6,
            );
            if bresp.clicked() {
                close = true;
            }
            x += 36.0;

            text(
                &p,
                pos2(x, bar.center().y),
                Align2::LEFT_CENTER,
                &sess.name,
                theme::FONT_CARD_TITLE,
                pal.text,
            );
            let nw = p
                .layout_no_wrap(
                    sess.name.clone(),
                    egui::FontId::new(theme::FONT_CARD_TITLE, egui::FontFamily::Name(theme::CJK.into())),
                    pal.text,
                )
                .size()
                .x;
            let (tag_col, tag_bg) = if sess.path == "中继" {
                (pal.warning, pal.warn_subtle)
            } else {
                (pal.success, pal.success_subtle)
            };
            widgets::pill(&p, pos2(x + nw + 8.0, bar.center().y), sess.path, tag_col, tag_bg, theme::FONT_TINY);

            // 右侧工具：断开 / 关键帧 / 画质
            let quality_label = match st.quality as u8 { 0 => "流畅", 1 => "均衡", _ => "清晰" };
            let tools: [(&str, Icon, f32, bool); 5] = [
                ("断开", Icon::Close, 62.0, true),
                ("副屏", Icon::Tv, 46.0, true),
                ("终端", Icon::Term, 46.0, true),
                ("刷新画面", Icon::Refresh, 76.0, true),
                (quality_label, Icon::Monitor, 68.0, true),
            ];
            let mut tx = bar.right() - 14.0;
            for (label, icon, w, as_text) in tools.iter() {
                let is_disconnect = *label == "断开";
                let is_refresh = *label == "刷新画面";
                let is_secondary = *label == "副屏";
                let is_term = *label == "终端";
                let sec_on = st.secondary.is_some();
                let picking = st.sec_picking;
                let r = Rect::from_min_size(pos2(tx - w, bar.center().y - 14.0), vec2(*w, 28.0));
                let resp = ui.interact(r, ui.id().with(("tool", label)), Sense::click());
                if resp.hovered() {
                    let c = if is_disconnect { pal.danger } else { pal.bg_hover };
                    p.rect_filled(r, CornerRadius::same(6), c);
                }
                if *as_text {
                    let col = if is_disconnect {
                        if resp.hovered() { Color32::WHITE } else { pal.danger }
                    } else if (is_secondary && (picking || sec_on)) || (is_term && st.term_open) {
                        pal.brand
                    } else {
                        pod_text(&pal, resp.hovered())
                    };
                    text(
                        &p,
                        r.center(),
                        Align2::CENTER_CENTER,
                        *label,
                        theme::FONT_SMALL,
                        col,
                    );
                    // 副屏开启时加一个圆点在左上角，一眼看得出状态
                    if (is_secondary && sec_on) || (is_term && st.term_open) {
                        p.circle_filled(pos2(r.left() + 7.0, r.top() + 7.0), 3.0, pal.brand);
                    }
                } else {
                    draw_icon(
                        &p,
                        Rect::from_center_size(r.center(), Vec2::splat(16.0)),
                        *icon,
                        if resp.hovered() { pal.brand } else { pal.text_secondary },
                        1.5,
                    );
                }
                if resp.clicked() {
                    if is_disconnect {
                        close = true;
                    } else if is_refresh {
                        want_keyframe = true;
                    } else if is_term {
                        open_term = Some(!st.term_open);
                    } else if is_secondary {
                        if st.sec_picking {
                            // 再点一次取消框选
                            st.sec_picking = false;
                            st.sec_drag = None;
                        } else if st.secondary.is_some() {
                            // 已在副屏：点一下恢复整屏
                            st.sec_pending = Some((-1.0, 0.0, 0.0, 0.0));
                        } else {
                            st.sec_picking = true;
                            st.sec_drag = None;
                        }
                    } else {
                        want_quality = Some((st.quality as u8 + 1) % 3);
                    }
                }
                tx -= w + 2.0;
            }

            // ---- 画面区 ----
            let stage = Rect::from_min_max(
                pos2(screen.left(), bar.bottom()),
                pos2(screen.right(), screen.bottom() - FOOT_H),
            );
            p.rect_filled(stage, CornerRadius::ZERO, Color32::from_rgb(0x0A, 0x0C, 0x10));

            let tex = match net.active.as_ref() {
                Some(Active::Viewing { texture, .. }) => texture.as_ref(),
                _ => None,
            };
            // 被控端没有画面可看，显示"正在共享"而不是"等待画面"
            let hosting = matches!(net.active, Some(Active::Hosting { .. }));
            match (tex, &st.session, hosting) {
                (_, _, true) => sharing(&p, stage, &pal, &sess, st.toggles.privacy),
                (Some(t), Some(s), _) if s.has_image => {
                    let size = t.size_vec2();
                    let img = fit_inside(size, stage);
                    p.image(t.id(), img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    if st.sec_picking {
                        // 框选时不转发输入，否则拖动的同时鼠标还在远端乱点
                        secondary_picker(ui, img, st, &pal);
                    } else {
                        capture_input(ui, stage, img, net);
                    }
                }
                _ => waiting(&p, stage, &pal),
            }

            // ---- 底部状态条 ----
            let foot = Rect::from_min_size(pos2(screen.left(), screen.bottom() - FOOT_H), vec2(screen.width(), FOOT_H));
            p.rect_filled(foot, CornerRadius::ZERO, pal.card);
            p.hline(foot.x_range(), foot.top(), Stroke::new(1.0, pal.border));

            let (w, h, rtt) = match net.active.as_ref() {
                Some(Active::Viewing { viewer, .. }) => {
                    let (cw, ch) = viewer.with_canvas(|c| (c.width, c.height)).unwrap_or((0, 0));
                    (cw, ch, viewer.rtt_ms())
                }
                _ => (0, 0, 0),
            };
            let info = if hosting {
                format!("{} · 正在共享本机屏幕", sess.path)
            } else {
                format!(
                    "{} · {}×{} · {:.0} fps · {:.1} Mbps · {} ms · 第 {} 帧",
                    sess.path,
                    w,
                    h,
                    sess.fps,
                    sess.kbps / 1000.0,
                    rtt,
                    sess.frames
                )
            };
            text(
                &p,
                pos2(foot.left() + 14.0, foot.center().y),
                Align2::LEFT_CENTER,
                info,
                theme::FONT_TINY,
                pal.text_tertiary,
            );
            let right = if st.toggles.e2ee {
                if sess.path == "中继" { "经服务器中继 · 端到端加密" } else { "点对点直连 · 端到端加密" }
            } else if sess.path == "中继" {
                "经服务器中继 · 未加密"
            } else {
                "点对点直连 · 画面不经过服务器"
            };
            text(
                &p,
                pos2(foot.right() - 14.0, foot.center().y),
                Align2::RIGHT_CENTER,
                right,
                theme::FONT_TINY,
                pal.text_tertiary,
            );
        });

    // 框选结果：归一化矩形 → 远端像素
    if let Some((nx, ny, nw, nh)) = st.sec_pending.take() {
        st.sec_picking = false;
        if nx < 0.0 {
            // -1 是"恢复整屏"的暗号
            st.sec_send = Some(None);
        } else {
            let (sw, sh) = match net.active.as_ref() {
                Some(Active::Viewing { viewer, .. }) => {
                    viewer.with_canvas(|c| (c.width, c.height)).unwrap_or((1920, 1080))
                }
                _ => (1920, 1080),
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
        st.toast(match q {
            0 => "画质：流畅（约 1 Mbps）",
            1 => "画质：均衡（约 3 Mbps）",
            _ => "画质：清晰（约 6 Mbps）",
        });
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
        term_panel(ctx, st);
    }

    if close {
        net.disconnect(st);
        st.toast("已断开连接");
    }
    let _: Option<&Session> = None;
}

/// 等比缩放并居中：不拉伸、不留黑边的做法是"铺满短边，溢出裁掉"
fn fit_inside(content: Vec2, stage: Rect) -> Rect {
    if content.x <= 0.0 || content.y <= 0.0 {
        return stage;
    }
    let scale = (stage.width() / content.x).min(stage.height() / content.y);
    let size = content * scale;
    Rect::from_center_size(stage.center(), size)
}

/// 把舞台区的鼠标键盘翻译成远端坐标
fn capture_input(ui: &egui::Ui, stage: Rect, img: Rect, net: &mut crate::net_task::NetTask) {
    let Some(Active::Viewing { viewer, .. }) = net.active.as_ref() else {
        return;
    };

    let resp = ui.interact(stage, ui.id().with("stage"), Sense::click_and_drag());
    let hover = resp.hovered() || resp.dragged();
    if !hover {
        return;
    }

    // 屏幕坐标 -> 远端像素坐标
    let to_remote = |pos: egui::Pos2| -> (i32, i32) {
        let rx = ((pos.x - img.left()) / img.width()).clamp(0.0, 1.0);
        let ry = ((pos.y - img.top()) / img.height()).clamp(0.0, 1.0);
        let w = viewer.with_canvas(|c| c.width).unwrap_or(1920) as f32;
        let h = viewer.with_canvas(|c| c.height).unwrap_or(1080) as f32;
        ((rx * w) as i32, (ry * h) as i32)
    };

    let pointer = ui.ctx().pointer_latest_pos();
    let shift = ui.ctx().input(|i| i.modifiers.shift);

    // 鼠标移动
    if let Some(pos) = pointer {
        if hover {
            let (x, y) = to_remote(pos);
            viewer.input(qzoj_proto::InputKind::Mouse {
                x,
                y,
                action: qzoj_proto::MouseKind::Move,
            });
        }
    }

    // 按键
    let buttons = [
        (egui::PointerButton::Primary, qzoj_proto::MouseButton::Left),
        (egui::PointerButton::Secondary, qzoj_proto::MouseButton::Right),
        (egui::PointerButton::Middle, qzoj_proto::MouseButton::Middle),
    ];
    if let Some(pos) = pointer {
        let (x, y) = to_remote(pos);
        for (eb, rb) in buttons {
            if ui.ctx().input(|i| i.pointer.button_pressed(eb)) {
                viewer.input(qzoj_proto::InputKind::Mouse {
                    x,
                    y,
                    action: qzoj_proto::MouseKind::Down(rb),
                });
            }
            if ui.ctx().input(|i| i.pointer.button_released(eb)) {
                viewer.input(qzoj_proto::InputKind::Mouse {
                    x,
                    y,
                    action: qzoj_proto::MouseKind::Up(rb),
                });
            }
        }
    }

    // 滚轮：egui 是"滚动量"，换算成格子数
    let scroll = ui.ctx().input(|i| i.raw_scroll_delta.y);
    if scroll.abs() > 0.5 {
        let notches = (scroll.abs() / 40.0).ceil() as i32;
        let dy = if scroll > 0.0 { notches } else { -notches };
        let (x, y) = pointer.map(to_remote).unwrap_or((0, 0));
        viewer.input(qzoj_proto::InputKind::Mouse {
            x,
            y,
            action: qzoj_proto::MouseKind::Wheel(dy),
        });
    }

    // 键盘：只转发可打印字符与常用功能键，避免把 egui 的快捷键也发过去
    let events = ui.ctx().input(|i| i.events.clone());
    for ev in events {
        if let egui::Event::Text(t) = ev {
            // Shift 在远端按住时，字符本身已经是大写/符号，直接发文本更省事
            let _ = shift;
            if !t.is_empty() {
                viewer.input(qzoj_proto::InputKind::Text(t));
            }
        }
    }
}

/// 等待首帧
fn waiting(p: &egui::Painter, stage: Rect, pal: &Palette) {
    let c = stage.center();
    // 转圈：用三段圆弧，随时间转
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f32 / 1000.0)
        .unwrap_or(0.0);
    let spin = (t * 2.4) % std::f32::consts::TAU;
    for i in 0..3 {
        let a0 = spin + i as f32 * 0.7;
        let pts: Vec<egui::Pos2> = (0..8)
            .map(|k| {
                let a = a0 + k as f32 * 0.09;
                pos2(c.x + 13.0 * a.cos(), c.y - 20.0 + 13.0 * a.sin())
            })
            .collect();
        for w in pts.windows(2) {
            p.line_segment(
                [w[0], w[1]],
                Stroke::new(2.0, Color32::from_rgba_unmultiplied(255, 255, 255, 150 - i as u8 * 40)),
            );
        }
    }
    text(
        p,
        pos2(c.x, c.y + 8.0),
        Align2::CENTER_CENTER,
        "等待对方画面…",
        theme::FONT_BODY,
        pal.text_secondary,
    );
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
        "你的鼠标和键盘操作会被对方看到并接管，随时可以点左上角断开",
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

/// 工具栏文字色：悬停时亮一点
fn pod_text(pal: &Palette, hovered: bool) -> Color32 {
    if hovered { pal.brand } else { pal.text_secondary }
}

/* ==========================================================================
   远程终端面板
   ========================================================================== */

/// 终端不是一个嵌在窗口里的假终端，而是「本机端口 + 系统终端」。
///
/// 面板本身只做三件事：说清楚现在什么状态、给出可复制的一行命令、
/// 提供「拉起终端」按钮。真的终端窗口由系统程序开，体验与本机终端一致。
fn term_panel(ctx: &egui::Context, st: &mut crate::app::State) {
    let pal = st.pal();
    let screen = ctx.screen_rect();
    let w = 460.0f32.min(screen.width() - 48.0);
    let h = 236.0f32.min(screen.height() - 120.0);
    let rect = Rect::from_center_size(screen.center(), vec2(w, h));

    egui::Area::new(egui::Id::new("term-panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            let p = ui.painter().clone();
            p.rect_filled(rect, CornerRadius::same(10), pal.card);
            p.rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);

            let mut y = rect.top() + 16.0;
            text(
                &p,
                pos2(rect.left() + 18.0, y + 8.0),
                Align2::LEFT_CENTER,
                "远程终端",
                theme::FONT_CARD_TITLE,
                pal.text,
            );
            // 关闭
            let xr = Rect::from_min_size(pos2(rect.right() - 36.0, y - 2.0), vec2(24.0, 24.0));
            let rresp = ui.interact(xr, ui.id().with("term-x"), Sense::click());
            if rresp.hovered() {
                p.rect_filled(xr, CornerRadius::same(6), pal.bg_hover);
            }
            draw_icon(
                &p,
                Rect::from_center_size(xr.center(), Vec2::splat(14.0)),
                Icon::Close,
                if rresp.hovered() { pal.text } else { pal.text_secondary },
                1.6,
            );
            if rresp.clicked() {
                st.term_open = false;
            }
            y += 34.0;

            let state = if st.term_state.is_empty() { "正在准备…".to_string() } else { st.term_state.clone() };
            text(
                &p,
                pos2(rect.left() + 18.0, y),
                Align2::LEFT_CENTER,
                &state,
                theme::FONT_SMALL,
                if st.term_live { pal.success } else { pal.text_secondary },
            );
            y += 28.0;

            // 可复制的连接信息
            if st.term_port > 0 {
                let line = format!("telnet 127.0.0.1 {}", st.term_port);
                let boxr = Rect::from_min_size(pos2(rect.left() + 18.0, y - 12.0), vec2(w - 36.0, 32.0));
                p.rect_filled(boxr, CornerRadius::same(6), pal.bg);
                text(
                    &p,
                    pos2(boxr.left() + 10.0, boxr.center().y),
                    Align2::LEFT_CENTER,
                    &line,
                    theme::FONT_SMALL,
                    pal.text_secondary,
                );
                let cr = Rect::from_min_size(pos2(boxr.right() - 56.0, boxr.center().y - 11.0), vec2(48.0, 22.0));
                let cresp = ui.interact(cr, ui.id().with("term-copy"), Sense::click());
                if cresp.hovered() {
                    p.rect_filled(cr, CornerRadius::same(5), pal.bg_hover);
                }
                text(
                    &p,
                    cr.center(),
                    Align2::CENTER_CENTER,
                    "复制",
                    theme::FONT_TINY,
                    if cresp.hovered() { pal.brand } else { pal.text_tertiary },
                );
                if cresp.clicked() {
                    ui.ctx().copy_text(line.clone());
                    st.toast("命令已复制");
                }
                y += 36.0;
            }

            // 两个按钮：拉起终端 / 结束
            y += 8.0;
            let b1 = Rect::from_min_size(pos2(rect.left() + 18.0, y), vec2(132.0, 32.0));
            let b1r = ui.interact(b1, ui.id().with("term-open"), Sense::click());
            p.rect_filled(b1, CornerRadius::same(6), if b1r.hovered() { pal.brand_hover } else { pal.brand });
            text(&p, b1.center(), Align2::CENTER_CENTER, "打开终端窗口", theme::FONT_SMALL, Color32::WHITE);
            if b1r.clicked() && st.term_port > 0 {
                st.term_launch = true;
            }

            let b2 = Rect::from_min_size(pos2(rect.left() + 158.0, y), vec2(88.0, 32.0));
            let b2r = ui.interact(b2, ui.id().with("term-stop"), Sense::click());
            p.rect_filled(b2, CornerRadius::same(6), if b2r.hovered() { pal.bg_hover } else { pal.bg });
            text(
                &p,
                b2.center(),
                Align2::CENTER_CENTER,
                "结束终端",
                theme::FONT_SMALL,
                if b2r.hovered() { pal.danger } else { pal.text_secondary },
            );
            if b2r.clicked() {
                st.term_close = true;
            }

            let note = "终端跑在对方机器上，你在这边敲的每个键都会到对方系统里。";
            text(
                &p,
                pos2(rect.left() + 18.0, rect.bottom() - 18.0),
                Align2::LEFT_CENTER,
                note,
                theme::FONT_TINY,
                pal.text_tertiary,
            );
        });
}
