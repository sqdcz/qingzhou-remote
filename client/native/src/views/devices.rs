//! 我的设备：按类型分组，本机固定第一，底部放常用操作。

use egui::{pos2, vec2, Align, Align2, CornerRadius, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::app::{State, View};
use crate::theme::{self};
use crate::views::{device_row, page_head, color32_hex};
use crate::widgets::{self, button, card_ret, draw_icon, text, BtnKind, Icon};

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(ui, &pal, "全部设备", "本机与已保存的设备，点击即可发起连接");
    ui.add_space(2.0);

    if st.guide_open {
        guide(ui, st);
        ui.add_space(10.0);
    }

    // 分组
    let mut selected: Option<(String, String)> = None;
    let group_count = st.groups.len();
    for gi in 0..group_count {
        let (name, icon, collapsed, count) = {
            let g = &st.groups[gi];
            (g.name, g.icon, g.collapsed, g.items.len())
        };

        // 分组头
        let w = ui.available_width();
        let (head, hresp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
        let p = ui.painter();
        let chev = Rect::from_min_size(pos2(head.left() + 2.0, head.center().y - 7.0), Vec2::splat(14.0));
        // 折叠箭头：展开时朝下，收起时朝右
        let c = chev.center();
        if collapsed {
            p.line_segment([pos2(c.x - 2.0, c.y - 4.0), pos2(c.x + 2.5, c.y)], Stroke::new(1.4, pal.text_tertiary));
            p.line_segment([pos2(c.x + 2.5, c.y), pos2(c.x - 2.0, c.y + 4.0)], Stroke::new(1.4, pal.text_tertiary));
        } else {
            p.line_segment([pos2(c.x - 4.0, c.y - 2.0), pos2(c.x, c.y + 2.5)], Stroke::new(1.4, pal.text_tertiary));
            p.line_segment([pos2(c.x, c.y + 2.5), pos2(c.x + 4.0, c.y - 2.0)], Stroke::new(1.4, pal.text_tertiary));
        }
        draw_icon(
            p,
            Rect::from_min_size(pos2(chev.right() + 5.0, head.center().y - 7.0), Vec2::splat(14.0)),
            icon,
            pal.text_secondary,
            1.4,
        );
        text(
            p,
            pos2(chev.right() + 24.0, head.center().y),
            Align2::LEFT_CENTER,
            name,
            theme::FONT_CARD_TITLE,
            pal.text_secondary,
        );
        let name_w = p
            .layout_no_wrap(
                name.to_owned(),
                egui::FontId::new(theme::FONT_CARD_TITLE, egui::FontFamily::Name(theme::CJK.into())),
                pal.text_secondary,
            )
            .size()
            .x;
        text(
            p,
            pos2(chev.right() + 24.0 + name_w + 6.0, head.center().y),
            Align2::LEFT_CENTER,
            count.to_string(),
            theme::FONT_SMALL,
            pal.text_tertiary,
        );
        if hresp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if hresp.clicked() {
            st.groups[gi].collapsed = !collapsed;
        }

        if collapsed {
            ui.add_space(6.0);
            continue;
        }

        ui.add_space(4.0);
        let p2 = pal;
        card_ret(ui, &p2, Margin { left: 6, right: 6, top: 6, bottom: 6 }, |ui| {
            let n = st.groups[gi].items.len();
            for i in 0..n {
                if i > 0 {
                    let w = ui.available_width();
                    let (d, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                    ui.painter().hline(
                        (d.left() + 52.0)..=(d.right() - 8.0),
                        d.center().y,
                        Stroke::new(1.0, p2.border),
                    );
                }
                let dev = st.groups[gi].items[i].clone();
                let icon = st.groups[gi].icon;
                if device_row(
                    ui,
                    &p2,
                    icon,
                    &dev.name,
                    &format!("{}  ·  {}", widgets::fmt_id(&dev.id), dev.platform),
                    dev.is_self,
                    dev.online,
                    dev.rt,
                    dev.tag,
                ) && !dev.is_self
                {
                    selected = Some((dev.id.clone(), dev.name.clone()));
                }
            }
        });
        ui.add_space(10.0);
    }

    if let Some((id, name)) = selected {
        crate::views::ask_connect(st, &id, &name);
    }

    ui.add_space(2.0);
    quick_actions(ui, st);
}

fn guide(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    // 高度按内容算：标题(16) + 说明(14) + 按钮(24) + 上下留白。
    // 原来是固定 78，而按钮顶在 54、高 24，正好压在底边框上——
    // 视觉上就是按钮溢出了提示条。
    let (rect, _) = ui.allocate_exact_size(vec2(w, 88.0), Sense::hover());
    let p = ui.painter();

    p.rect(rect, CornerRadius::same(9), pal.brand_subtle, Stroke::NONE, StrokeKind::Inside);

    // 左侧信息图标
    draw_icon(
        p,
        Rect::from_min_size(pos2(rect.left() + 14.0, rect.top() + 15.0), Vec2::splat(16.0)),
        Icon::Info,
        pal.brand,
        1.4,
    );

    text(
        p,
        pos2(rect.left() + 38.0, rect.top() + 16.0),
        Align2::LEFT_TOP,
        "添加你的其他设备",
        theme::FONT_CARD_TITLE,
        pal.text,
    );
    text(
        p,
        pos2(rect.left() + 38.0, rect.top() + 34.0),
        Align2::LEFT_TOP,
        "在其他设备安装轻舟远程后，即可开始远程办公、跨设备协作。同一账号下的设备会自动出现在这里。",
        theme::FONT_SMALL,
        pal.text_secondary,
    );

    // 「如何添加设备」按钮
    let br = Rect::from_min_size(pos2(rect.left() + 38.0, rect.top() + 54.0), vec2(104.0, 24.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(br).layout(Layout::top_down(Align::LEFT)));
    if button(&mut child, &pal, "如何添加设备", BtnKind::Ghost, vec2(104.0, 24.0)).clicked() {
        st.toast("在另一台设备安装轻舟远程，输入本机 ID 即可连上");
    }

    // 关闭
    let xr = Rect::from_min_size(pos2(rect.right() - 28.0, rect.top() + 10.0), Vec2::splat(18.0));
    let xresp = ui.interact(xr, ui.id().with("guide-close"), Sense::click());
    draw_icon(
        ui.painter(),
        Rect::from_center_size(xr.center(), Vec2::splat(13.0)),
        Icon::Close,
        if xresp.hovered() { pal.text } else { pal.text_tertiary },
        1.4,
    );
    if xresp.clicked() {
        st.guide_open = false;
    }
}

fn quick_actions(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    let gap = 10.0;
    let cw = (w - gap * 2.0) / 3.0;

    let (rect, _) = ui.allocate_exact_size(vec2(w, 64.0), Sense::hover());
    let items = [
        (Icon::Plus, "发起连接", "输入 ID 直接连"),
        (Icon::Lock, "临时协助", "给一个短码即可"),
        (Icon::Transfer, "传文件", "拖进来就能发"),
    ];

    for (i, (icon, title, sub)) in items.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (cw + gap), rect.top()), vec2(cw, 64.0));
        let resp = ui.interact(r, ui.id().with(("qa", i)), Sense::click());
        let p = ui.painter();
        p.rect(
            r,
            CornerRadius::same(9),
            if resp.hovered() { pal.bg_hover } else { pal.card },
            Stroke::new(1.0, pal.border),
            StrokeKind::Inside,
        );
        draw_icon(
            p,
            Rect::from_min_size(pos2(r.left() + 14.0, r.center().y - 9.0), Vec2::splat(18.0)),
            *icon,
            pal.brand,
            1.5,
        );
        text(
            p,
            pos2(r.left() + 40.0, r.center().y - 9.0),
            Align2::LEFT_CENTER,
            *title,
            theme::FONT_CARD_TITLE,
            pal.text,
        );
        text(
            p,
            pos2(r.left() + 40.0, r.center().y + 9.0),
            Align2::LEFT_CENTER,
            *sub,
            theme::FONT_TINY,
            pal.text_tertiary,
        );
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            match i {
                0 => st.view = View::Home,
                1 => {
                    st.view = View::Home;
                    st.mode = crate::app::IdentityMode::Quick;
                }
                _ => st.view = View::Transfer,
            }
        }
    }
}

#[allow(unused_imports)]
use color32_hex as _;
