//! 连接前的密码确认框。

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Layout, Margin, Rect, Stroke, StrokeKind, Vec2};

use crate::app::State;
use crate::theme::{self};
use crate::widgets::{button, draw_icon, text, BtnKind, Icon};

pub fn show(ctx: &egui::Context, st: &mut State) {
    let Some(dlg) = st.dialog.clone() else { return };
    let pal = st.pal();
    let screen = ctx.screen_rect();

    // 遮罩
    let mask = egui::LayerId::new(egui::Order::Middle, egui::Id::new("dlg-mask"));
    ctx.layer_painter(mask).rect_filled(
        screen,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(10, 12, 16, 96),
    );

    let size = vec2(340.0, 196.0);
    let rect = Rect::from_center_size(screen.center(), size);
    let mut do_connect = false;
    let mut do_cancel = false;

    let mut dialog_pwd = dlg.pwd.clone();
    let mut error = dlg.error;
    // 每帧只要密码框还没拿到焦点就再要一次；用户点别处（比如按钮）后不再抢
    let mut first_frame = !ctx.memory(|m| m.focused().is_some());
    // 上一帧焦点是否在密码框（回车会先抢走焦点，这里留个记录）
    let focus_before = ctx.memory(|m| m.focused()) == Some(egui::Id::new("dlg-pwd-input"));

    egui::Area::new(egui::Id::new("dlg-area"))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let p = ui.painter().clone();
            p.rect_filled(rect.translate(vec2(0.0, 8.0)), CornerRadius::same(12), Color32::from_black_alpha(90));
            p.rect(
                rect,
                CornerRadius::same(12),
                pal.card,
                Stroke::new(1.0, pal.border),
                StrokeKind::Inside,
            );

            let lx = rect.left() + 20.0;
            text(
                &p,
                pos2(lx, rect.top() + 26.0),
                Align2::LEFT_CENTER,
                "输入密码以连接",
                theme::FONT_TITLE - 5.0,
                pal.text,
            );
            text(
                &p,
                pos2(lx, rect.top() + 48.0),
                Align2::LEFT_CENTER,
                format!("{} · {}", dlg.name, crate::widgets::fmt_id(&dlg.id)),
                theme::FONT_SMALL,
                pal.text_tertiary,
            );

            // 密码框
            let fr = Rect::from_min_size(pos2(lx, rect.top() + 64.0), vec2(rect.width() - 40.0, 36.0));
            let fok = error;
            p.rect(
                fr,
                CornerRadius::same(7),
                pal.bg_subtle,
                Stroke::new(1.0, if fok { pal.danger } else { pal.border }),
                StrokeKind::Inside,
            );

            let inner = fr.shrink2(vec2(10.0, 0.0));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let edit = egui::TextEdit::singleline(&mut dialog_pwd)
                .id(egui::Id::new("dlg-pwd-input"))
                .hint_text(
                    egui::RichText::new("一次性密码或固定密码")
                        .size(theme::FONT_BODY)
                        .color(pal.text_tertiary),
                )
                .frame(false)
                .password(true)
                .desired_width(inner.width())
                .font(egui::FontId::new(theme::FONT_BODY, egui::FontFamily::Name(theme::CJK.into())))
                .text_color(pal.text)
                .margin(Margin::ZERO);
            let r = child.add(edit);
            // 弹窗一出现就把焦点给密码框，用户直接敲键盘即可
            if !r.has_focus() && first_frame {
                r.request_focus();
                first_frame = false;
            }
            if r.gained_focus() {
                error = false;
            }
            // 回车直接提交。
            // 注意：单行 TextEdit 收到回车会当场 surrender_focus，所以这一帧
            // has_focus() 与 lost_focus() 都不为真；只能看原始按键事件，
            // 并用"回车前焦点在密码框上"来判断。
            let enter = ui.ctx().input(|i| i.key_pressed(egui::Key::Enter));
            if enter && (r.has_focus() || r.lost_focus() || focus_before) {
                do_connect = true;
            }

            if error {
                text(
                    &p,
                    pos2(lx, fr.bottom() + 14.0),
                    Align2::LEFT_CENTER,
                    "密码不正确",
                    theme::FONT_SMALL,
                    pal.danger,
                );
            }

            // 按钮
            let bw = 84.0;
            let by = rect.bottom() - 46.0;
            let cancel_r = Rect::from_min_size(pos2(lx, by), vec2(bw, 30.0));
            let mut c1 = ui.new_child(egui::UiBuilder::new().max_rect(cancel_r).layout(Layout::top_down(Align::LEFT)));
            if button(&mut c1, &pal, "取消", BtnKind::Ghost, vec2(bw, 30.0)).clicked() {
                do_cancel = true;
            }

            let ok_r = Rect::from_min_size(pos2(rect.right() - 20.0 - bw, by), vec2(bw, 30.0));
            let mut c2 = ui.new_child(egui::UiBuilder::new().max_rect(ok_r).layout(Layout::top_down(Align::LEFT)));
            if button(&mut c2, &pal, "连接", BtnKind::Primary, vec2(bw, 30.0)).clicked() {
                do_connect = true;
            }

            // 左上角锁图标
            draw_icon(
                &p,
                Rect::from_min_size(pos2(rect.right() - 44.0, rect.top() + 20.0), Vec2::splat(18.0)),
                Icon::Lock,
                pal.text_tertiary,
                1.4,
            );
        });

    if let Some(d) = st.dialog.as_mut() {
        d.pwd = dialog_pwd;
        d.error = error;
    }

    if do_cancel {
        st.dialog = None;
    }
    if do_connect {
        // 原型阶段：任意非空密码即可进入会话，空密码给出错误反馈
        let pwd = st.dialog.as_ref().map(|d| d.pwd.clone()).unwrap_or_default();
        if pwd.trim().is_empty() {
            if let Some(d) = st.dialog.as_mut() {
                d.error = true;
            }
        } else {
            let d = st.dialog.take().unwrap();
            st.toast("正在连接…");
            // 真正的连接流程在 net_task 里，这里只把意图记下
            st.last_pwd = pwd.clone();
            st.pending_request = Some((d.id, d.name, pwd));
        }
    }

    let _ = pal;
}
