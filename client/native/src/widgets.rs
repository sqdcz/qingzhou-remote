//! 自绘控件与图标。
//!
//! egui 自带的控件风格太"开发工具"，这里全部自己画：
//! 圆角卡片、开关、分段控件、进度条、线条图标。
//! 所有尺寸都以 `client/ui/*.css` 为基准，视觉上要和 HTML 原型一致。

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

use crate::theme::{self, Palette, CJK, MONO};

/* ==========================================================================
   图标
   ========================================================================== */

/// 图标种类。全部是 24×24 逻辑坐标里的线条，用描边绘制，风格统一。
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // 部分图标留给后续页面
pub enum Icon {
    Home,
    Clock,
    Devices,
    Transfer,
    Usage,
    Gear,
    Copy,
    Eye,
    EyeOff,
    Refresh,
    Sun,
    Moon,
    Min,
    Max,
    Restore,
    Close,
    Chevron,
    ChevronLeft,
    Check,
    Plus,
    Shield,
    Monitor,
    Phone,
    Tv,
    Info,
    Upload,
    Lock,
    Globe,
    /// 终端：一个方框 + 提示符
    Term,
}

fn arc_points(center: Pos2, r: f32, from: f32, to: f32, n: usize) -> Vec<Pos2> {
    (0..=n)
        .map(|i| {
            let t = from + (to - from) * (i as f32 / n as f32);
            pos2(center.x + r * t.cos(), center.y + r * t.sin())
        })
        .collect()
}

/// 在给定矩形里画一个图标。`stroke` 是线宽（像素）。
pub fn draw_icon(p: &Painter, rect: Rect, kind: Icon, color: Color32, stroke: f32) {
    let s = rect.width().min(rect.height()) / 24.0;
    let o = rect.min.to_vec2();
    // 把 24×24 逻辑坐标映射到实际矩形
    let pt = |x: f32, y: f32| -> Pos2 { pos2(o.x + x * s, o.y + y * s) };
    let st = Stroke::new(stroke, color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment([pt(a.0, a.1), pt(b.0, b.1)], st);
    };
    let poly = |pts: &[(f32, f32)]| {
        for w in pts.windows(2) {
            line(w[0], w[1]);
        }
    };

    match kind {
        Icon::Home => {
            poly(&[(3.0, 10.5), (12.0, 3.0), (21.0, 10.5)]);
            poly(&[(5.5, 9.5), (5.5, 20.0), (18.5, 20.0), (18.5, 9.5)]);
        }
        Icon::Clock => {
            p.circle_stroke(pt(12.0, 12.0), 9.0 * s, st);
            poly(&[(12.0, 7.5), (12.0, 12.0), (15.2, 14.0)]);
        }
        Icon::Devices => {
            p.rect_stroke(
                Rect::from_min_size(pt(3.0, 5.0), vec2(12.0 * s, 9.0 * s)),
                CornerRadius::same((1.6 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            p.rect_stroke(
                Rect::from_min_size(pt(17.0, 9.0), vec2(4.5 * s, 10.0 * s)),
                CornerRadius::same((1.3 * s) as u8),
                st,
                StrokeKind::Middle,
            );
        }
        Icon::Transfer => {
            poly(&[(4.0, 8.0), (17.0, 8.0)]);
            poly(&[(13.5, 4.5), (17.0, 8.0), (13.5, 11.5)]);
            poly(&[(20.0, 16.0), (7.0, 16.0)]);
            poly(&[(10.5, 12.5), (7.0, 16.0), (10.5, 19.5)]);
        }
        Icon::Usage => {
            poly(&[(5.0, 19.0), (5.0, 12.0)]);
            poly(&[(10.0, 19.0), (10.0, 6.0)]);
            poly(&[(15.0, 19.0), (15.0, 10.0)]);
            poly(&[(4.0, 19.0), (19.0, 19.0)]);
        }
        Icon::Gear => {
            p.circle_stroke(pt(12.0, 12.0), 3.2 * s, st);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let inner = 5.4;
                let outer = 8.4;
                line(
                    (12.0 + a.cos() * inner, 12.0 + a.sin() * inner),
                    (12.0 + a.cos() * outer, 12.0 + a.sin() * outer),
                );
            }
        }
        Icon::Copy => {
            p.rect_stroke(
                Rect::from_min_size(pt(8.5, 8.5), vec2(11.0 * s, 11.0 * s)),
                CornerRadius::same((2.0 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            poly(&[(15.5, 8.5), (15.5, 6.0), (6.0, 6.0), (6.0, 15.5), (8.5, 15.5)]);
        }
        Icon::Eye | Icon::EyeOff => {
            // 上下两条弧围成的眼形
            let top = arc_points(pt(12.0, 12.0), 8.5 * s, -2.55, -0.59, 16);
            let bottom = arc_points(pt(12.0, 12.0), 8.5 * s, 0.59, 2.55, 16);
            for w in [&top, &bottom] {
                for seg in w.windows(2) {
                    p.line_segment([seg[0], seg[1]], st);
                }
            }
            p.circle_stroke(pt(12.0, 12.0), 2.6 * s, st);
            if kind == Icon::EyeOff {
                line((5.0, 5.0), (19.0, 19.0));
            }
        }
        Icon::Refresh => {
            let pts = arc_points(pt(12.0, 12.0), 7.5 * s, -2.6, 0.9, 18);
            for seg in pts.windows(2) {
                p.line_segment([seg[0], seg[1]], st);
            }
            // 箭头
            let tip = pt(12.0 + 0.9f32.cos() * 7.5, 12.0 + 0.9f32.sin() * 7.5);
            p.line_segment([tip, tip + vec2(-1.2 * s, -3.4 * s)], st);
            p.line_segment([tip, tip + vec2(3.4 * s, -1.6 * s)], st);
        }
        Icon::Sun => {
            p.circle_stroke(pt(12.0, 12.0), 4.2 * s, st);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                line(
                    (12.0 + a.cos() * 6.6, 12.0 + a.sin() * 6.6),
                    (12.0 + a.cos() * 8.8, 12.0 + a.sin() * 8.8),
                );
            }
        }
        Icon::Moon => {
            // 用两段弧拼出月牙
            let outer = arc_points(pt(12.5, 12.0), 8.2 * s, -1.4, 1.4, 16);
            let inner = arc_points(pt(14.5, 12.0), 7.2 * s, 1.35, -1.35, 16);
            for w in [&outer, &inner] {
                for seg in w.windows(2) {
                    p.line_segment([seg[0], seg[1]], st);
                }
            }
        }
        Icon::Min => line((5.0, 12.0), (19.0, 12.0)),
        Icon::Max => {
            p.rect_stroke(
                Rect::from_min_size(pt(5.5, 5.5), vec2(13.0 * s, 13.0 * s)),
                CornerRadius::same((1.5 * s) as u8),
                st,
                StrokeKind::Middle,
            );
        }
        Icon::Restore => {
            p.rect_stroke(
                Rect::from_min_size(pt(5.5, 8.0), vec2(10.5 * s, 10.5 * s)),
                CornerRadius::same((1.5 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            poly(&[(8.5, 8.0), (8.5, 5.5), (18.5, 5.5), (18.5, 15.5), (16.0, 15.5)]);
        }
        Icon::Close => {
            line((6.0, 6.0), (18.0, 18.0));
            line((18.0, 6.0), (6.0, 18.0));
        }
        Icon::Chevron => poly(&[(8.5, 6.5), (14.5, 12.0), (8.5, 17.5)]),
        Icon::ChevronLeft => poly(&[(15.5, 6.5), (9.5, 12.0), (15.5, 17.5)]),
        Icon::Check => poly(&[(6.0, 12.5), (10.2, 16.5), (18.0, 7.5)]),
        Icon::Plus => {
            line((12.0, 5.0), (12.0, 19.0));
            line((5.0, 12.0), (19.0, 12.0));
        }
        Icon::Shield => {
            poly(&[(12.0, 3.0), (19.5, 6.0), (19.5, 12.0)]);
            poly(&[(12.0, 3.0), (4.5, 6.0), (4.5, 12.0)]);
            poly(&[(4.5, 12.0), (12.0, 21.0), (19.5, 12.0)]);
        }
        Icon::Monitor => {
            p.rect_stroke(
                Rect::from_min_size(pt(3.0, 4.5), vec2(18.0 * s, 12.0 * s)),
                CornerRadius::same((2.0 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            line((9.0, 20.0), (15.0, 20.0));
            line((12.0, 16.5), (12.0, 20.0));
        }
        Icon::Phone => {
            p.rect_stroke(
                Rect::from_min_size(pt(7.0, 2.5), vec2(10.0 * s, 19.0 * s)),
                CornerRadius::same((2.4 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            line((10.5, 18.0), (13.5, 18.0));
        }
        Icon::Tv => {
            p.rect_stroke(
                Rect::from_min_size(pt(3.0, 6.0), vec2(18.0 * s, 12.0 * s)),
                CornerRadius::same((2.0 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            poly(&[(8.0, 21.0), (16.0, 21.0)]);
        }
        Icon::Info => {
            p.circle_stroke(pt(12.0, 12.0), 9.0 * s, st);
            line((12.0, 11.0), (12.0, 16.5));
            p.circle_filled(pt(12.0, 7.8), 1.15 * s, color);
        }
        Icon::Upload => {
            poly(&[(12.0, 15.5), (12.0, 4.5)]);
            poly(&[(7.5, 9.0), (12.0, 4.5), (16.5, 9.0)]);
            poly(&[(4.5, 15.0), (4.5, 19.5), (19.5, 19.5), (19.5, 15.0)]);
        }
        Icon::Lock => {
            p.rect_stroke(
                Rect::from_min_size(pt(5.0, 10.5), vec2(14.0 * s, 9.5 * s)),
                CornerRadius::same((2.0 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            let pts = arc_points(pt(12.0, 10.5), 4.0 * s, std::f32::consts::PI, std::f32::consts::TAU, 12);
            for seg in pts.windows(2) {
                p.line_segment([seg[0], seg[1]], st);
            }
        }
        Icon::Globe => {
            p.circle_stroke(pt(12.0, 12.0), 9.0 * s, st);
            let el = arc_points(pt(12.0, 12.0), 9.0 * s, 0.0, std::f32::consts::TAU, 32);
            // 经线：椭圆近似
            for k in [0.35f32, 0.72] {
                let pts: Vec<Pos2> = (0..=32)
                    .map(|i| {
                        let a = i as f32 / 32.0 * std::f32::consts::TAU;
                        pt(12.0 + a.sin() * 9.0 * k, 12.0 - a.cos() * 9.0)
                    })
                    .collect();
                for seg in pts.windows(2) {
                    p.line_segment([seg[0], seg[1]], st);
                }
            }
            line((3.0, 12.0), (21.0, 12.0));
            let _ = el;
        }
        Icon::Term => {
            // 窗口 + 提示符 ">_"
            poly(&[(3.0, 4.5), (21.0, 4.5), (21.0, 19.5), (3.0, 19.5), (3.0, 4.5)]);
            poly(&[(6.5, 9.0), (9.5, 12.0), (6.5, 15.0)]);
            line((11.5, 15.5), (17.0, 15.5));
        }
    }
}

/* ==========================================================================
   基础文本
   ========================================================================== */

pub fn text(p: &Painter, at: Pos2, anchor: Align2, s: impl ToString, size: f32, color: Color32) {
    p.text(at, anchor, s, FontId::new(size, egui::FontFamily::Name(CJK.into())), color);
}

pub fn mono(p: &Painter, at: Pos2, anchor: Align2, s: impl ToString, size: f32, color: Color32) {
    p.text(at, anchor, s, FontId::new(size, egui::FontFamily::Name(MONO.into())), color);
}

/* ==========================================================================
   卡片
   ========================================================================== */

/// 卡片：白底 + 1px 边框 + 圆角 + 轻微投影，内部按 `pad` 留白。
///
/// 关键点是**先占位再回填**：先在 painter 里插一个空 shape 拿到索引，
/// 画完内容后再把背景填回去。否则后画的背景会盖住文字。
pub fn card_ret<R>(
    ui: &mut Ui,
    pal: &Palette,
    pad: egui::Margin,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let width = ui.available_width();
    let start = ui.cursor().min;
    let inner_w = width - pad.left as f32 - pad.right as f32;
    let inner_origin = start + vec2(pad.left as f32, pad.top as f32);

    let bg_idx = ui.painter().add(egui::Shape::Noop);

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(inner_origin, vec2(inner_w, 0.0)))
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    let ret = body(&mut child);
    let used = child.min_rect().height();

    let rect = Rect::from_min_size(
        start,
        vec2(width, used + pad.top as f32 + pad.bottom as f32),
    );

    let radius = CornerRadius::same(theme::CARD_RADIUS as u8);
    let shapes = vec![
        egui::Shape::rect_filled(rect.translate(vec2(0.0, 1.0)), radius, pal.shadow),
        egui::Shape::Rect(egui::epaint::RectShape::new(
            rect,
            radius,
            pal.card,
            Stroke::new(1.0, pal.border),
            StrokeKind::Inside,
        )),
    ];
    ui.painter().set(bg_idx, egui::Shape::Vec(shapes));

    ui.allocate_rect(rect, Sense::hover());
    ret
}

/* ==========================================================================
   按钮
   ========================================================================== */

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum BtnKind {
    Primary,
    Ghost,
    Quiet,
}

/// 自绘按钮。返回 Response，调用方看 `clicked()`。
pub fn button(ui: &mut Ui, pal: &Palette, label: &str, kind: BtnKind, size: Vec2) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();

    let hovered = resp.hovered();
    let (fill, fg, border) = match kind {
        BtnKind::Primary => {
            let f = if hovered { pal.brand_hover } else { pal.brand };
            (f, Color32::WHITE, Color32::TRANSPARENT)
        }
        BtnKind::Ghost => {
            let f = if hovered { pal.bg_hover } else { pal.card };
            (f, pal.text, pal.border_strong)
        }
        BtnKind::Quiet => {
            let f = if hovered { pal.bg_hover } else { Color32::TRANSPARENT };
            (f, pal.text_secondary, Color32::TRANSPARENT)
        }
    };

    p.rect(
        rect,
        CornerRadius::same(theme::SMALL_RADIUS as u8),
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    text(p, rect.center(), Align2::CENTER_CENTER, label, theme::FONT_BODY, fg);

    if kind == BtnKind::Primary && !resp.enabled() {
        p.rect_filled(
            rect,
            CornerRadius::same(theme::SMALL_RADIUS as u8),
            Color32::from_rgba_unmultiplied(160, 160, 160, 40),
        );
    }
    resp
}

/// 只画图标的方形按钮
pub fn icon_button(ui: &mut Ui, pal: &Palette, icon: Icon, size: f32, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(
            rect,
            CornerRadius::same(6),
            pal.bg_hover,
        );
    }
    let inner = Rect::from_center_size(rect.center(), Vec2::splat(size * 0.52));
    draw_icon(p, inner, icon, pal.text_secondary, 1.5);
    if !tip.is_empty() {
        resp.on_hover_text(tip)
    } else {
        resp
    }
}

/* ==========================================================================
   开关
   ========================================================================== */

/// iOS 风格开关：轨道 + 圆点，0.14 秒的滑动过渡。
pub fn switch(ui: &mut Ui, pal: &Palette, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let p = ui.painter();

    let track = if *on { pal.brand } else { pal.border_strong };
    p.rect_filled(rect, CornerRadius::same(11), track);

    let r = 9.0;
    let x = egui::lerp((rect.left() + r + 1.0)..=(rect.right() - r - 1.0), t);
    p.circle_filled(pos2(x, rect.center().y), r, Color32::WHITE);
    p.circle_stroke(
        pos2(x, rect.center().y),
        r,
        Stroke::new(0.5, Color32::from_black_alpha(20)),
    );
    resp
}

/* ==========================================================================
   分段控件
   ========================================================================== */

/// 2~3 段的分段选择器，返回是否有变化。首页连接身份卡使用这个 52px 段宽样式。
pub fn segmented(ui: &mut Ui, pal: &Palette, labels: &[&str], sel: &mut usize) -> bool {
    paint_segmented(ui, pal, labels, sel, 52.0, false)
}

/// 可指定段宽的分段选择器。段宽小一些时能塞进设置行右侧 124px 的区域。
pub fn segmented_w(ui: &mut Ui, pal: &Palette, labels: &[&str], sel: &mut usize, seg_w: f32) -> bool {
    paint_segmented(ui, pal, labels, sel, seg_w, true)
}

fn paint_segmented(
    ui: &mut Ui,
    pal: &Palette,
    labels: &[&str],
    sel: &mut usize,
    seg_w: f32,
    accented: bool,
) -> bool {
    let (radius, selected_fill, selected_border, selected_text) = if accented {
        (theme::CONTROL_RADIUS, pal.brand_subtle, pal.border_strong, pal.brand_text)
    } else {
        (theme::SMALL_RADIUS as u8, pal.card, pal.border, pal.text)
    };
    let track_radius = CornerRadius::same(radius);
    let segment_radius = CornerRadius::same(radius - 2);
    let h = 26.0;
    let width = seg_w * labels.len() as f32 + 4.0;
    // 关键：用 allocate 返回的 Response.id 作基础，它是本控件独占的 auto-id。
    // 之前用 ui.id().with(("seg", i))，多个分段控件在相邻行会拿到相同 ID，
    // egui 报 "First use / Second use of Widget ID" 红字并让点击落到错误控件。
    let (rect, base) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, track_radius, pal.bg_subtle);
    p.rect_stroke(
        rect,
        track_radius,
        Stroke::new(theme::OUTLINE_WIDTH, pal.border),
        StrokeKind::Inside,
    );

    let mut changed = false;
    for (i, label) in labels.iter().enumerate() {
        let r = Rect::from_min_size(
            pos2(rect.left() + 2.0 + i as f32 * seg_w, rect.top() + 2.0),
            vec2(seg_w, h - 4.0),
        );
        let resp = ui.interact(r, base.id.with(i), Sense::click());
        if resp.clicked() && *sel != i {
            *sel = i;
            changed = true;
        }
        if *sel == i {
            p.rect_filled(r, segment_radius, selected_fill);
            p.rect_stroke(
                r,
                segment_radius,
                Stroke::new(theme::OUTLINE_WIDTH, selected_border),
                StrokeKind::Inside,
            );
        } else if resp.hovered() {
            p.rect_filled(r, segment_radius, pal.bg_hover);
        }
        let fg = if *sel == i { selected_text } else { pal.text_secondary };
        text(p, r.center(), Align2::CENTER_CENTER, *label, theme::FONT_SMALL, fg);
    }
    changed
}

/* ==========================================================================
   滑杆（自由调节）
   ========================================================================== */

/// 自绘横向滑杆。返回是否有变化，并把新值写回 `value`。
/// 支持按住拖动、点击轨道跳转、左右方向键微调。
pub fn slider(
    ui: &mut Ui,
    pal: &Palette,
    value: &mut f32,
    min: f32,
    max: f32,
    width: f32,
) -> bool {
    let h = 26.0;
    let (rect, base) = ui.allocate_exact_size(vec2(width, h), Sense::click_and_drag());
    let p = ui.painter();
    let cy = rect.center().y;
    let ratio = ((*value - min) / (max - min)).clamp(0.0, 1.0);

    // 轨道
    let track = Rect::from_min_size(pos2(rect.left() + 7.0, cy - 3.0), vec2(rect.width() - 14.0, 6.0));
    p.rect(
        track,
        CornerRadius::same(3),
        pal.bg_subtle,
        Stroke::new(theme::OUTLINE_WIDTH, pal.border_strong),
        StrokeKind::Inside,
    );
    let filled_w = track.width() * ratio;
    if filled_w > 0.0 {
        p.rect_filled(
            Rect::from_min_size(track.min, vec2(filled_w, track.height())),
            CornerRadius::same(3),
            pal.brand,
        );
    }
    // 滑块圆点
    let knob_x = track.left() + filled_w;
    let knob_r = 8.0;
    p.circle_filled(
        pos2(knob_x, cy),
        knob_r,
        if base.hovered() || base.dragged() { pal.brand_hover } else { pal.brand },
    );
    p.circle_stroke(pos2(knob_x, cy), knob_r, Stroke::new(1.0, pal.card));

    // 交互：把指针 x 映射回数值
    let mut changed = false;
    let id = base.id;
    if base.clicked() || base.dragged() {
        if let Some(pos) = ui.ctx().pointer_interact_pos() {
            let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
            let new_v = min + t * (max - min);
            if (new_v - *value).abs() > 0.001 {
                *value = new_v;
                changed = true;
            }
        }
    }
    // 方向键微调（左右各 0.05）
    if ui.ctx().memory(|m| m.focused()) == Some(id) {
        let dir = if ui.ctx().input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
            -1.0
        } else if ui.ctx().input(|i| i.key_pressed(egui::Key::ArrowRight)) {
            1.0
        } else {
            0.0
        };
        if dir != 0.0 {
            *value = (*value + dir * 0.05).clamp(min, max);
            changed = true;
        }
    }
    let _ = id;
    changed
}

/* ==========================================================================
   进度条
   ========================================================================== */

pub fn progress(p: &Painter, rect: Rect, ratio: f32, pal: &Palette) {
    let r = rect.height() / 2.0;
    p.rect_filled(rect, CornerRadius::same(r as u8), pal.bg_subtle);
    let w = (rect.width() * ratio.clamp(0.0, 1.0)).max(if ratio > 0.0 { rect.height() } else { 0.0 });
    if w > 0.0 {
        p.rect_filled(
            Rect::from_min_size(rect.min, vec2(w, rect.height())),
            CornerRadius::same(r as u8),
            pal.brand,
        );
    }
}

/* ==========================================================================
   徽标 / 状态点
   ========================================================================== */

/// 圆角标签。`anchor` 决定 `at` 指向标签的哪个位置，默认左上角。
pub fn pill_at(
    p: &Painter,
    at: Pos2,
    anchor: Align2,
    label: &str,
    fg: Color32,
    bg: Color32,
    size: f32,
) -> Rect {
    let galley = p.layout_no_wrap(
        label.to_owned(),
        FontId::new(size, egui::FontFamily::Name(CJK.into())),
        fg,
    );
    let sz = galley.size() + vec2(14.0, 6.0);
    let r = anchor.anchor_size(at, sz);
    p.rect_filled(r, CornerRadius::same((r.height() / 2.0) as u8), bg);
    p.galley(r.min + vec2(7.0, 3.0), galley, fg);
    r
}

/// 左中锚点版本，调用最频繁
pub fn pill(p: &Painter, left_center: Pos2, label: &str, fg: Color32, bg: Color32, size: f32) -> Rect {
    pill_at(p, left_center, Align2::LEFT_CENTER, label, fg, bg, size)
}

pub fn dot(p: &Painter, center: Pos2, color: Color32, halo: Option<Color32>) {
    if let Some(h) = halo {
        p.circle_filled(center, 6.0, h);
    }
    p.circle_filled(center, 3.5, color);
}

/* ==========================================================================
   计时格式
   ========================================================================== */

pub fn fmt_id(id: &str) -> String {
    // 9 位 ID 分三段，和界面里的一致：169 913 983
    if id.len() == 9 {
        format!("{} {} {}", &id[0..3], &id[3..6], &id[6..9])
    } else {
        id.to_string()
    }
}


/// 画一个旋转的加载圈。
///
/// 用 24 段线段拼出渐变尾巴（透明度从尾到头递增），比单色圆弧更有"在转"的感觉。
/// `t` 传 `ctx.input(|i| i.time)`，靠时间驱动，不需要额外状态。
pub fn spinner(p: &egui::Painter, center: egui::Pos2, radius: f32, color: egui::Color32, t: f64) {
    let n = 24;
    // 每秒转 1.6 圈
    let base = (t * 3.2 * std::f64::consts::PI) as f32;
    let step = std::f32::consts::TAU / n as f32;
    for i in 0..n {
        let a0 = base + i as f32 * step;
        let a1 = a0 + step * 0.72;
        // 尾部淡、头部实
        let k = i as f32 / n as f32;
        let c = color.gamma_multiply(0.15 + 0.85 * k);
        let p0 = center + egui::vec2(a0.cos(), a0.sin()) * radius;
        let p1 = center + egui::vec2(a1.cos(), a1.sin()) * radius;
        p.line_segment([p0, p1], egui::Stroke::new(2.0, c));
    }
}
