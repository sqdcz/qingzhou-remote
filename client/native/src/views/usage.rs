//! 用量与套餐：体验流量、统计、套餐对比。

use egui::{pos2, vec2, Align, Align2, CornerRadius, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui};

use crate::app::State;
use crate::theme::{self};
use crate::views::{page_head, color32_hex};
use crate::widgets::{self, button, card_ret, text, BtnKind};

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(
        ui,
        &pal,
        "用量与套餐",
        "P2P 直连不消耗任何流量，只有走中继且码率超过 2 Mbps 才计费",
    );
    ui.add_space(2.0);

    quota(ui, st);
    ui.add_space(10.0);
    stats(ui, st);
    ui.add_space(14.0);

    // 套餐标题
    let w = ui.available_width();
    let (head, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    text(
        ui.painter(),
        pos2(head.left() + 2.0, head.center().y),
        Align2::LEFT_CENTER,
        "套餐",
        theme::FONT_SMALL,
        pal.text_tertiary,
    );
    ui.add_space(4.0);
    plans(ui, st);
}

fn quota(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 16, top: 14, bottom: 14 }, |ui| {
        let w = ui.available_width();
        let (row, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
        let p = ui.painter();
        text(p, pos2(row.left(), row.center().y), Align2::LEFT_CENTER, "体验流量", theme::FONT_CARD_TITLE, pal.text);

        // 右侧数字：已用 / 总量（字节换算成 GB）
        let gb = |b: u64| b as f64 / 1_000_000_000.0;
        let used = gb(st.usage.trial_used);
        let total = if st.usage.loaded { gb(st.usage.trial_total) } else { 5.0 };
        let s = format!("{used:.2} / {total:.2} GB");
        p.text(
            pos2(row.right(), row.center().y),
            Align2::RIGHT_CENTER,
            s,
            egui::FontId::new(theme::FONT_BODY, egui::FontFamily::Name(theme::MONO.into())),
            pal.text_secondary,
        );

        ui.add_space(8.0);

        // 进度条
        let w2 = ui.available_width();
        let (bar, _) = ui.allocate_exact_size(vec2(w2, 6.0), Sense::hover());
        ui.painter().rect_filled(
            bar,
            CornerRadius::same(3),
            pal.bg_subtle,
        );
        ui.painter().rect_filled(
            Rect::from_min_size(bar.min, vec2(bar.width() * ((used / total) as f32), 6.0)),
            CornerRadius::same(3),
            pal.brand,
        );

        ui.add_space(8.0);

        let w3 = ui.available_width();
        let (foot, _) = ui.allocate_exact_size(vec2(w3, 16.0), Sense::hover());
        text(
            ui.painter(),
            pos2(foot.left(), foot.center().y),
            Align2::LEFT_CENTER,
            format!("剩余 {:.2} GB", total - used),
            theme::FONT_SMALL,
            pal.text_tertiary,
        );
        text(
            ui.painter(),
            pos2(foot.right(), foot.center().y),
            Align2::RIGHT_CENTER,
            if st.usage.loaded && !st.usage.over { "体验流量生效中" } else if st.usage.over { "体验流量已用完" } else { "连接服务器后同步" },
            theme::FONT_SMALL,
            pal.text_tertiary,
        );
    });
}

fn stats(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    let gap = 10.0;
    let cw = (w - gap * 2.0) / 3.0;

    let (rect, _) = ui.allocate_exact_size(vec2(w, 62.0), Sense::hover());
    let relay_gb = st.usage.trial_used as f64 / 1_000_000_000.0;
    let total_gb = st.usage.trial_total as f64 / 1_000_000_000.0;
    let saved_gb = (total_gb - relay_gb).max(0.0);
    // P2P 时长服务端暂不单独统计，不编数字，显示占位
    let vals = [
        ("本月 P2P 时长", "—".to_string(), "小时".to_string(), pal.text),
        ("已用中继流量", format!("{relay_gb:.2}"), "GB".to_string(), pal.text),
        ("剩余体验流量", format!("{saved_gb:.2}"), "GB".to_string(), pal.success),
    ];
    let items: Vec<_> = vals.iter().map(|(l, v, u, c)| (*l, v.as_str(), u.as_str(), *c)).collect();

    for (i, (label, val, unit, col)) in items.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (cw + gap), rect.top()), vec2(cw, 62.0));
        let p = ui.painter();
        p.rect(r, CornerRadius::same(9), pal.card, Stroke::new(1.0, pal.border), StrokeKind::Inside);

        text(
            p,
            pos2(r.left() + 14.0, r.top() + 16.0),
            Align2::LEFT_CENTER,
            *label,
            theme::FONT_SMALL,
            pal.text_tertiary,
        );

        let vpos = pos2(r.left() + 14.0, r.top() + 40.0);
        let g = p.layout_no_wrap(
            (*val).to_owned(),
            egui::FontId::new(18.0, egui::FontFamily::Name(theme::MONO.into())),
            *col,
        );
        let gw = g.size().x;
        p.galley(vpos - vec2(0.0, g.size().y / 2.0), g, *col);
        text(
            p,
            pos2(vpos.x + gw + 3.0, vpos.y),
            Align2::LEFT_CENTER,
            *unit,
            theme::FONT_SMALL,
            pal.text_tertiary,
        );
    }
}

fn plans(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    let gap = 10.0;
    let cw = (w - gap) / 2.0;
    let h = 210.0;

    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());

    for i in 0..2 {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (cw + gap), rect.top()), vec2(cw, h));
        let p = ui.painter();
        let current = i == 0;
        p.rect(
            r,
            CornerRadius::same(10),
            pal.card,
            Stroke::new(if current { 1.5 } else { 1.0 }, if current { pal.brand } else { pal.border }),
            StrokeKind::Inside,
        );

        let inner_x = r.left() + 16.0;

        // 标题行
        text(
            p,
            pos2(inner_x, r.top() + 22.0),
            Align2::LEFT_CENTER,
            if current { "体验版" } else { "永久会员" },
            theme::FONT_TITLE - 5.0,
            pal.text,
        );
        if current {
            widgets::pill(
                p,
                pos2(r.right() - 66.0, r.top() + 22.0),
                "当前方案",
                pal.brand_text,
                pal.brand_subtle,
                theme::FONT_TINY,
            );
        }

        // 价格
        if current {
            text(p, pos2(inner_x, r.top() + 48.0), Align2::LEFT_CENTER, "免费", theme::FONT_TITLE, pal.text);
        } else {
            // ¥298 一次买断：价格用大字，单位用小子
            let g = p.layout_no_wrap(
                "¥298".to_owned(),
                egui::FontId::new(theme::FONT_TITLE, egui::FontFamily::Name(theme::MONO.into())),
                pal.text,
            );
            let gw = g.size().x;
            p.galley(pos2(inner_x, r.top() + 38.0), g, pal.text);
            text(
                p,
                pos2(inner_x + gw + 9.0, r.top() + 50.0),
                Align2::LEFT_CENTER,
                "一次买断",
                theme::FONT_SMALL,
                pal.text_tertiary,
            );
        }

        // 特性列表
        let feats: &[(&str, bool)] = if current {
            &[
                ("P2P 直连不限时、不限量", true),
                ("低码率中继（≤ 2 Mbps）免费", true),
                ("一次性 5 GB 体验流量", true),
            ]
        } else {
            &[
                ("P2P 直连永久免费", true),
                ("中继流量 7 折，终身有效", true),
                ("优先中继线路、更高码率上限", true),
                ("不含流量额度，按量付费", false),
            ]
        };

        for (j, (f, on)) in feats.iter().enumerate() {
            let y = r.top() + 74.0 + j as f32 * 22.0;
            let c = pos2(inner_x + 5.0, y);
            if *on {
                p.circle_stroke(c, 5.5, Stroke::new(1.0, pal.success));
                p.line_segment([pos2(c.x - 2.6, c.y), pos2(c.x - 0.8, c.y + 2.0)], Stroke::new(1.0, pal.success));
                p.line_segment([pos2(c.x - 0.8, c.y + 2.0), pos2(c.x + 2.8, c.y - 2.2)], Stroke::new(1.0, pal.success));
            } else {
                p.circle_filled(c, 2.0, pal.text_tertiary);
            }
            text(
                p,
                pos2(inner_x + 16.0, y),
                Align2::LEFT_CENTER,
                *f,
                theme::FONT_SMALL,
                if *on { pal.text_secondary } else { pal.text_tertiary },
            );
        }
    }

    // 底部按钮：单独排版，保证两张卡底部对齐
    let btn_y = rect.bottom() - 44.0;
    for i in 0..2 {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (cw + gap) + 16.0, btn_y), vec2(cw - 32.0, 30.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::LEFT)));
        let label = if i == 0 { "当前正在使用" } else { "了解详情" };
        let kind = if i == 0 { BtnKind::Ghost } else { BtnKind::Primary };
        let resp = button(&mut child, &pal, label, kind, vec2(cw - 32.0, 30.0));
        if resp.clicked() && i == 1 {
            st.toast("永久会员尚未开售，先保证 P2P 永久免费");
        }
    }
}

#[allow(unused_imports)]
use color32_hex as _;
