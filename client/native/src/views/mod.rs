//! 各页面。

#[cfg(windows)]
pub mod account;
pub mod devices;
pub mod dialog;
pub mod home;
pub mod incoming;
pub mod lock;
pub mod recent;
pub mod session;
pub mod services;
pub mod settings;
pub mod transfer;
pub mod usage;

use crate::app::State;
use crate::theme::{self, Palette};
use crate::widgets::{draw_icon, pill, text, Icon};
use egui::{pos2, vec2, Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

/// 页头：大标题 + 一行说明
pub fn page_head(ui: &mut Ui, pal: &Palette, title: &str, sub: &str) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 46.0), Sense::hover());
    let p = ui.painter();
    text(p, pos2(rect.left(), rect.top() + 4.0), Align2::LEFT_TOP, title, theme::FONT_TITLE, pal.text);
    text(
        p,
        pos2(rect.left(), rect.top() + 28.0),
        Align2::LEFT_TOP,
        sub,
        theme::FONT_SUB,
        pal.text_secondary,
    );
}

/// 设备行：图标 + 名称 + 副信息 + 右侧状态
pub fn device_row(
    ui: &mut Ui,
    pal: &Palette,
    icon: Icon,
    name: &str,
    sub: &str,
    is_self: bool,
    online: bool,
    rt: Option<u32>,
    tag: Option<&str>,
) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 52.0), Sense::click());
    let p = ui.painter();

    if resp.hovered() {
        p.rect_filled(rect.shrink2(vec2(8.0, 2.0)), CornerRadius::same(8), pal.bg_hover);
    }

    // 左侧设备图标块
    let icon_bg = Rect::from_min_size(pos2(rect.left() + 12.0, rect.center().y - 16.0), Vec2::splat(32.0));
    let bg = match icon {
        Icon::Phone => pal.success_subtle,
        Icon::Tv => pal.warn_subtle,
        _ => pal.brand_subtle,
    };
    p.rect_filled(icon_bg, CornerRadius::same(8), bg);
    let fg = match icon {
        Icon::Phone => pal.success,
        Icon::Tv => color32_hex(0xD98600),
        _ => pal.brand,
    };
    draw_icon(p, Rect::from_center_size(icon_bg.center(), Vec2::splat(17.0)), icon, fg, 1.5);

    // 名称
    let name_x = icon_bg.right() + 12.0;
    text(p, pos2(name_x, rect.center().y - 9.0), Align2::LEFT_CENTER, name, theme::FONT_CARD_TITLE, pal.text);

    // 「本机」徽标
    let name_w = p
        .layout_no_wrap(
            name.to_owned(),
            egui::FontId::new(theme::FONT_CARD_TITLE, egui::FontFamily::Name(theme::CJK.into())),
            pal.text,
        )
        .size()
        .x;
    if is_self {
        pill(
            p,
            pos2(name_x + name_w + 7.0, rect.center().y - 8.0),
            "本机",
            pal.brand_text,
            pal.brand_subtle,
            theme::FONT_TINY,
        );
    }

    // 第二行：ID · 平台 · 延迟
    let sub_line = format!("{}  ·  {}", crate::widgets::fmt_id(sub), "");
    let _ = sub_line;
    mono_sub(p, pos2(name_x, rect.center().y + 9.0), sub, pal.text_tertiary);

    // 右侧：延迟 / P2P 标签 / 离线
    let mut rx = rect.right() - 14.0;
    if let Some(r) = rt {
        let s = format!("{r}ms");
        let g = p.layout_no_wrap(
            s.clone(),
            egui::FontId::new(theme::FONT_SMALL, egui::FontFamily::Name(theme::CJK.into())),
            pal.text_tertiary,
        );
        let w2 = g.size().x;
        p.galley(pos2(rx - w2, rect.center().y - g.size().y / 2.0), g, pal.text_tertiary);
        rx -= w2 + 8.0;
    }
    if let Some(t) = tag {
        let g = p.layout_no_wrap(
            t.to_owned(),
            egui::FontId::new(theme::FONT_TINY, egui::FontFamily::Name(theme::CJK.into())),
            if t == "P2P" { pal.success } else { pal.warning },
        );
        let pad = vec2(6.0, 2.0);
        let r = Rect::from_min_size(
            pos2(rx - g.size().x - pad.x * 2.0, rect.center().y - (g.size().y + pad.y * 2.0) / 2.0),
            g.size() + pad * 2.0,
        );
        p.rect_filled(r, CornerRadius::same((r.height() / 2.0) as u8), if t == "P2P" { pal.success_subtle } else { pal.warn_subtle });
        p.galley(r.min + pad, g, if t == "P2P" { pal.success } else { pal.warning });
        rx = r.left() - 8.0;
    }
    if !online {
        let g = p.layout_no_wrap(
            "离线".to_owned(),
            egui::FontId::new(theme::FONT_TINY, egui::FontFamily::Name(theme::CJK.into())),
            pal.text_tertiary,
        );
        let r = Rect::from_min_size(
            pos2(rx - g.size().x - 10.0, rect.center().y - 9.0),
            vec2(g.size().x + 12.0, 18.0),
        );
        p.rect_filled(r, CornerRadius::same(9), pal.bg_subtle);
        p.galley(r.min + vec2(6.0, 2.5), g, pal.text_tertiary);
    }

    if !is_self {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("连接 {name}")));
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    let _ = StrokeKind::Inside;
    resp.clicked()
}

fn mono_sub(p: &egui::Painter, at: egui::Pos2, s: &str, color: egui::Color32) {
    p.text(
        at,
        Align2::LEFT_CENTER,
        s,
        egui::FontId::new(theme::FONT_SMALL, egui::FontFamily::Name(theme::CJK.into())),
        color,
    );
}

/// `Color32::from_rgb` 的短写，方便写十六进制
pub fn color32_hex(hex: u32) -> egui::Color32 {
    egui::Color32::from_rgb(
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

/// 空态：居中图标 + 一句说明
pub fn empty_state(ui: &mut Ui, pal: &Palette, icon: Icon, title: &str, sub: &str) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 160.0), Sense::hover());
    let p = ui.painter();
    draw_icon(
        p,
        Rect::from_center_size(pos2(rect.center().x, rect.top() + 46.0), Vec2::splat(30.0)),
        icon,
        pal.text_tertiary,
        1.4,
    );
    text(
        p,
        pos2(rect.center().x, rect.top() + 84.0),
        Align2::CENTER_CENTER,
        title,
        theme::FONT_CARD_TITLE,
        pal.text_secondary,
    );
    text(
        p,
        pos2(rect.center().x, rect.top() + 106.0),
        Align2::CENTER_CENTER,
        sub,
        theme::FONT_SMALL,
        pal.text_tertiary,
    );
}

/// 给内容区补一条水平分隔线
#[allow(dead_code)]
pub fn divider(ui: &mut Ui, pal: &Palette, inset: f32) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    ui.painter().hline(
        (rect.left() + inset)..=(rect.right() - inset),
        rect.center().y,
        Stroke::new(1.0, pal.border),
    );
}

/// 会话入口：点设备/记录后统一走这个，先弹密码框
pub fn ask_connect(st: &mut State, id: &str, name: &str) {
    st.dialog = Some(crate::app::ConnectDialog {
        id: id.to_string(),
        name: name.to_string(),
        pwd: String::new(),
        error: false,
        focus_password: true,
    });
}
