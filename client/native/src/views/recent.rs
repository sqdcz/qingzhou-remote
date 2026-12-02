//! 最近连接：完整历史，按时间分组。

use egui::{pos2, vec2, Align2, CornerRadius, Margin, Rect, Sense, Ui, Vec2};

use crate::app::{Recent, State};
use crate::theme::{self, Palette};
use crate::views::{empty_state, page_head};
use crate::widgets::{self, button, card_ret, text, BtnKind, Icon};

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(ui, &pal, "最近连接", "点任意一条即可重新连接");
    ui.add_space(2.0);

    if st.recent.is_empty() {
        empty_state(ui, &pal, Icon::Clock, "还没有连接记录", "连过一台设备后，这里会留下痕迹");
        return;
    }

    // 清空记录：点一次进入确认，再点一次真删
    let w = ui.available_width();
    let (bar, _) = ui.allocate_exact_size(vec2(w, 30.0), egui::Sense::hover());
    let bw = 92.0;
    let br = Rect::from_min_size(pos2(bar.right() - bw, bar.top()), vec2(bw, 26.0));
    let mut bc = ui.new_child(egui::UiBuilder::new().max_rect(br).layout(egui::Layout::top_down(egui::Align::LEFT)));
    let label = if st.confirm_clear_recent { "确认清空？" } else { "清空记录" };
    if button(&mut bc, &pal, label, BtnKind::Ghost, vec2(bw, 26.0)).clicked() {
        if st.confirm_clear_recent {
            crate::store::clear_recent();
            st.recent.clear();
            st.confirm_clear_recent = false;
            st.toast("最近连接已清空");
            crate::store::audit("清空最近连接", "");
        } else {
            st.confirm_clear_recent = true;
            st.toast("再点一次「确认清空」将删除全部记录");
        }
    }
    ui.add_space(4.0);

    // 时间分组：今天 / 更早
    let (today, older): (Vec<Recent>, Vec<Recent>) = st
        .recent
        .iter()
        .cloned()
        .partition(|r| matches!(r.time.as_str(), "刚刚" | "2 小时前" | "今天"));

    if !today.is_empty() {
        group(ui, st, "今天", &today);
        ui.add_space(10.0);
    }
    if !older.is_empty() {
        group(ui, st, "更早", &older);
    }
}

fn group(ui: &mut Ui, st: &mut State, title: &str, items: &[Recent]) {
    let pal = st.pal();
    // 分组标题
    let w = ui.available_width();
    let (head, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    let p = ui.painter();
    text(
        p,
        pos2(head.left() + 2.0, head.center().y),
        Align2::LEFT_CENTER,
        title,
        theme::FONT_SMALL,
        pal.text_tertiary,
    );
    text(
        p,
        pos2(head.right() - 2.0, head.center().y),
        Align2::RIGHT_CENTER,
        items.len().to_string(),
        theme::FONT_SMALL,
        pal.text_tertiary,
    );
    ui.add_space(4.0);

    let mut clicked: Option<(String, String)> = None;
    card_ret(ui, &pal, Margin { left: 6, right: 6, top: 6, bottom: 6 }, |ui| {
        for (i, r) in items.iter().enumerate() {
            if i > 0 {
                let w = ui.available_width();
                let (d, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                ui.painter().hline(
                    (d.left() + 50.0)..=(d.right() - 8.0),
                    d.center().y,
                    egui::Stroke::new(1.0, pal.border),
                );
            }
            if row(ui, &pal, r) {
                clicked = Some((r.id.clone(), r.name.clone()));
            }
        }
    });

    if let Some((id, name)) = clicked {
        crate::views::ask_connect(st, &id, &name);
    }
}

fn row(ui: &mut Ui, pal: &Palette, r: &Recent) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 48.0), Sense::click());
    let p = ui.painter();

    if resp.hovered() {
        p.rect_filled(rect.shrink2(vec2(2.0, 2.0)), CornerRadius::same(7), pal.bg_hover);
    }

    // 头像
    let av = Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - 15.0), Vec2::splat(30.0));
    let colors = [
        egui::Color32::from_rgb(124, 92, 255),
        egui::Color32::from_rgb(16, 165, 196),
        egui::Color32::from_rgb(47, 163, 107),
        egui::Color32::from_rgb(224, 138, 46),
    ];
    let idx = r.name.chars().next().map(|c| c as usize).unwrap_or(0) % colors.len();
    p.rect_filled(av, CornerRadius::same(8), colors[idx]);
    text(
        p,
        av.center(),
        Align2::CENTER_CENTER,
        r.name.chars().next().unwrap_or('?').to_string(),
        13.0,
        egui::Color32::WHITE,
    );

    let nx = av.right() + 12.0;
    text(p, pos2(nx, rect.center().y - 8.0), Align2::LEFT_CENTER, &r.name, theme::FONT_CARD_TITLE, pal.text);
    p.text(
        pos2(nx, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        format!("{}  ·  {}  ·  {}ms", widgets::fmt_id(&r.id), r.time, r.rt),
        egui::FontId::new(theme::FONT_SMALL, egui::FontFamily::Name(theme::CJK.into())),
        pal.text_tertiary,
    );

    // 右侧：P2P/中继 标签 + 在线点
    let tag_col = if r.tag == "P2P" { pal.success } else { pal.warning };
    let tag_bg = if r.tag == "P2P" {
        pal.success_subtle
    } else {
        pal.warn_subtle
    };
    widgets::pill_at(
        p,
        pos2(rect.right() - 10.0, rect.center().y),
        Align2::RIGHT_CENTER,
        r.tag,
        tag_col,
        tag_bg,
        theme::FONT_TINY,
    );

    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

#[allow(unused_imports)]
use egui::Layout as _Layout;
#[allow(unused_imports)]
use egui::Align as _Align;
