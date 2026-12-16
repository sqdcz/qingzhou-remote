//! 别人请求连接本机时的确认框。
//!
//! 触发链路：对端 `Connect` → 信令转发成 `Incoming` → `NetTask` 校验密码后
//! 写进 `State.incoming` → 本文件每帧检查，有就画出来。用户点「接受」后，
//! `pending_accept` 记下意图，`NetTask::pump_answer` 在下一帧回 `Answer`，
//! 对端拿到 `AnswerBack` 就来直连，`pump_listener` 接住建 Host。
//!
//! 布局照 `dialog.rs`：Area 贴屏幕绝对坐标，painter 直接从 `ui` 取。
//!
//! 有一条踩过的坑必须记住：**别往 Area 的 painter 里 `add(Shape::Noop)`
//! 再回填**。Area 的画笔会把 `add` 的形状按当时的裁剪区包装进去，回填时
//! 屏幕外的形状会被重定向/裁剪，结果整片卡片底跑到别处，弹窗文字全看不见，
//! 只剩自己带背景的按钮还露着。底就直接画，本帧先画的自然后面才被盖住。

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Layout, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::app::State;
use crate::theme;
use crate::widgets::{button, draw_icon, text, BtnKind, Icon};

// Leave space for startup progress and the three consent actions.
const DIALOG: Vec2 = Vec2::new(400.0, 380.0);

pub(super) fn trust_label(id: &str) -> String {
    match id.strip_prefix("lan-") {
        Some(key) => format!("局域网设备 {}", key.get(..12).unwrap_or(key)),
        None => crate::widgets::fmt_id(id),
    }
}

pub(super) fn permission_fields(ui: &mut egui::Ui, p: &mut qzoj_proto::permissions::HostPermissions) -> bool {
    permission_choices(ui, p, true)
}

fn permission_choices(ui: &mut egui::Ui, p: &mut qzoj_proto::permissions::HostPermissions, show_stream: bool) -> bool {
    ui.horizontal_wrapped(|ui| {
        p.input = false;
        let mut changed = show_stream && ui.checkbox(&mut p.sunshine_stream, "允许远程操作").changed();
        changed |= ui.checkbox(&mut p.clipboard, "剪贴板").changed();
        changed |= ui.checkbox(&mut p.files, "文件").changed();
        changed |= ui.checkbox(&mut p.terminal, "终端").changed();
        changed |= ui.checkbox(&mut p.port_forward, "端口转发").changed();
        changed
    }).inner
}

pub fn show(ctx: &egui::Context, st: &mut State) {
    let Some(req) = st.incoming.clone() else { return };
    let pal = st.pal();
    let screen = ctx.screen_rect();

    let rect = Rect::from_center_size(screen.center(), DIALOG);

    // 有别人请求接管时先把键盘焦点摘掉，否则首页输入框还在等按键
    if let Some(id) = ctx.memory(|m| m.focused()) {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }

    // 遮罩：独立图层，画在普通界面之上、弹窗之下
    let mask = egui::LayerId::new(egui::Order::Middle, egui::Id::new("incoming-mask"));
    ctx.layer_painter(mask).rect_filled(
        screen,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(10, 12, 16, 96),
    );

    let mut accept = false;
    let mut reject = false;
    let mut remember = false;

    egui::Area::new(egui::Id::new("incoming-area"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::LEFT_TOP)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let p = ui.painter().clone();

            // 体积全交给这个占位：Area 有了正确尺寸，裁剪区才正常
            ui.add_space(DIALOG.y - 12.0);

            let lx = rect.left() + 20.0;
            let radius = CornerRadius::same(12);

            // 底与投影先画，后面的文字自然压在上面
            p.rect_filled(rect.translate(vec2(0.0, 6.0)), radius, pal.shadow);
            p.rect(
                rect,
                radius,
                pal.card,
                Stroke::new(1.0, pal.border),
                StrokeKind::Inside,
            );

            // 图标 + 标题
            draw_icon(
                &p,
                Rect::from_min_size(pos2(lx, rect.top() + 20.0), Vec2::splat(20.0)),
                Icon::Monitor,
                pal.brand,
                1.5,
            );
            text(
                &p,
                pos2(lx + 28.0, rect.top() + 30.0),
                Align2::LEFT_CENTER,
                "请求远程控制",
                theme::FONT_TITLE - 5.0,
                pal.text,
            );

            // 倒计时
            let left = req.remaining().as_secs();
            text(
                &p,
                pos2(rect.right() - 20.0, rect.top() + 30.0),
                Align2::RIGHT_CENTER,
                format!("{left}s"),
                theme::FONT_SMALL,
                pal.text_tertiary,
            );

            // 对方身份
            text(
                &p,
                pos2(lx, rect.top() + 62.0),
                Align2::LEFT_CENTER,
                format!("{} · {}", req.from_name, req.platform),
                theme::FONT_SMALL,
                pal.text_secondary,
            );
            text(
                &p,
                pos2(lx, rect.top() + 82.0),
                Align2::LEFT_CENTER,
                if req.from.starts_with("lan-") { trust_label(&req.from) } else { format!("ID {}", req.from) },
                theme::FONT_SMALL,
                pal.text_tertiary,
            );

            // 提示条：告诉用户接受意味着什么
            let tip = Rect::from_min_size(pos2(lx, rect.top() + 100.0), vec2(DIALOG.x - 40.0, 32.0));
            p.rect_filled(tip, CornerRadius::same(7), pal.warn_subtle);
            text(
                &p,
                pos2(tip.left() + 10.0, tip.center().y),
                Align2::LEFT_CENTER,
                "同意后可查看并控制桌面。额外权限按需勾选。",
                theme::FONT_TINY,
                pal.warning,
            );

            let choices = Rect::from_min_size(pos2(lx, tip.bottom() + 6.0), vec2(DIALOG.x - 40.0, 52.0));
            let mut fields = ui.new_child(egui::UiBuilder::new().max_rect(choices));
            permission_choices(&mut fields, &mut st.incoming_permissions, false);

            if req.can_trust {
                let label = if st.incoming_same_account {
                    "同账号设备：记住后，验证通过将自动接入并允许串流配对。"
                } else {
                    "记住后，此设备验证通过将自动接入并允许串流配对。"
                };
                text(&p, pos2(lx, choices.bottom() + 13.0), Align2::LEFT_CENTER,
                    label, theme::FONT_TINY, pal.text_secondary);
                text(&p, pos2(lx, choices.bottom() + 30.0), Align2::LEFT_CENTER,
                    "仅信任自己的设备。可在安全设置和共享设置中分别撤销。",
                    theme::FONT_TINY, pal.text_tertiary);
            }
            #[cfg(windows)]
            {
                let panel = Rect::from_min_size(pos2(lx, rect.bottom() - 142.0), vec2(DIALOG.x - 40.0, 76.0));
                let mut panel_ui = ui.new_child(egui::UiBuilder::new().max_rect(panel));
                super::settings::sunshine::quick_controls(&mut panel_ui, &pal);
            }
            // 按钮
            let bw = 84.0;
            let by = rect.bottom() - 48.0;

            let cancel_r = Rect::from_min_size(pos2(lx, by), vec2(bw, 30.0));
            let mut c1 = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(cancel_r)
                    .layout(Layout::top_down(Align::LEFT)),
            );
            if button(&mut c1, &pal, "拒绝", BtnKind::Ghost, vec2(bw, 30.0)).clicked() {
                reject = true;
            }

            let ok_width = if req.can_trust { 152.0 } else { 116.0 };
            let ok_r = Rect::from_min_size(pos2(rect.right() - 20.0 - ok_width, by), vec2(ok_width, 30.0));
            let mut c2 = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(ok_r)
                    .layout(Layout::top_down(Align::LEFT)),
            );
            #[cfg(windows)]
            let readiness = super::settings::sunshine::readiness(ctx);
            #[cfg(not(windows))]
            let readiness: Result<(), String> = Ok(());
            if let Err(reason) = &readiness {
                text(&p, pos2(lx, by - 11.0), Align2::LEFT_CENTER, reason, theme::FONT_TINY, pal.warning);
            }
            let ready = readiness.is_ok() && req.pwd_ok && !req.remaining().is_zero();
            if req.can_trust {
                let once = Rect::from_min_size(pos2(lx + 96.0, by), vec2(96.0, 30.0));
                let mut one = ui.new_child(egui::UiBuilder::new().max_rect(once));
                if one.add_enabled_ui(ready, |ui| button(ui, &pal, "仅本次", BtnKind::Ghost, once.size()).clicked()).inner {
                    accept = true;
                }
            }
            let caption = if req.can_trust { "同意远控并记住" } else { "仅本次远控" };
            if c2.add_enabled_ui(ready, |ui| button(ui, &pal, caption, BtnKind::Primary, ok_r.size()).clicked()).inner {
                remember = req.can_trust;
                accept = true;
            }
        });

    if accept {
        st.incoming_trust = remember;
        st.incoming_permissions.sunshine_stream = true;
        // pending_accept 内部会 take 掉 st.incoming，这里不要再提前清空，
        // 否则会话号丢失，Answer 永远发不出去。
        crate::net_task::pending_accept(st, true);
    }
    if reject {
        crate::net_task::pending_accept(st, false);

    }
}
