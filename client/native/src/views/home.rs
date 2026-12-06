//! 首页：本机身份、连接入口、最近连接。

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::app::{IdentityMode, State};
use crate::identity;
use crate::theme::{self, Palette};
use crate::views::page_head;
use crate::widgets::{self, button, card_ret, draw_icon, icon_button, mono, segmented, text, BtnKind, Icon};

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(ui, &pal, "远程控制", "输入对方 ID 发起连接，或把本机 ID 发给对方");
    ui.add_space(2.0);

    identity_card(ui, st);
    ui.add_space(10.0);
    // 连接进行中 / 失败时，在这里插一张状态卡，否则用户不知道发生了什么
    if st.phase.is_some() {
        phase_card(ui, st);
        ui.add_space(10.0);
    }
    // 被控端：已接受、还没真正连上（等直连 / 中继配对）时，
    // 明确显示「谁在接入、走到哪一步了」，别看着像没事。
    if st.host_wait.is_some() {
        host_wait_card(ui, st);
        ui.add_space(10.0);
    }
    connect_card(ui, st);
    ui.add_space(10.0);
    recent_card(ui, st);
}

/* ---------------- 本机身份 ---------------- */

fn identity_card(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 16, top: 12, bottom: 14 }, |ui| {
        // 顶行：标题 + 模式切换
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
        let p = ui.painter();

        draw_icon(
            p,
            Rect::from_min_size(pos2(head.left(), head.center().y - 7.0), Vec2::splat(14.0)),
            Icon::Monitor,
            pal.text_secondary,
            1.4,
        );
        text(
            p,
            pos2(head.left() + 20.0, head.center().y),
            Align2::LEFT_CENTER,
            "本机",
            theme::FONT_CARD_TITLE,
            pal.text,
        );

        // 右侧分段：ID 连接 / 临时协助
        let mut sel = if st.mode == IdentityMode::Id { 0 } else { 1 };
        let seg_rect = Rect::from_min_size(pos2(head.right() - 108.0, head.center().y - 13.0), vec2(108.0, 26.0));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(seg_rect)
                .layout(Layout::top_down(Align::LEFT)),
        );
        if segmented(&mut child, &pal, &["ID 连接", "临时协助"], &mut sel) {
            st.mode = if sel == 0 { IdentityMode::Id } else { IdentityMode::Quick };
        }

        ui.add_space(12.0);

        match st.mode {
            IdentityMode::Id => id_block(ui, st),
            IdentityMode::Quick => quick_block(ui, st),
        }
    });
}

fn id_block(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    let half = (w - 24.0) / 2.0;

    // 两列各占一半，用固定矩形排版，保证左右基线对齐
    ui.horizontal(|ui| {
        let (lrect, _) = ui.allocate_exact_size(vec2(half, 56.0), Sense::hover());
        let (rrect, _) = ui.allocate_exact_size(vec2(half, 56.0), Sense::hover());

        // 左：本机 ID
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(lrect).layout(Layout::top_down(Align::LEFT)),
            |ui| {
            ui.label(
                egui::RichText::new("本机 ID")
                    .size(theme::FONT_SMALL)
                    .color(pal.text_tertiary),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(widgets::fmt_id(&st.id))
                        .size(theme::FONT_BIG_ID)
                        .family(egui::FontFamily::Name(theme::MONO.into()))
                        .color(pal.text),
                );
                ui.add_space(2.0);
                if icon_button(ui, &pal, Icon::Copy, 24.0, "复制 ID").clicked() {
                    ui.ctx().copy_text(st.id.clone());
                    st.toast("已复制本机 ID");
                }
            });
        });

        // 右：一次性密码
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(rrect).layout(Layout::top_down(Align::LEFT)),
            |ui| {
            ui.label(
                egui::RichText::new("一次性密码")
                    .size(theme::FONT_SMALL)
                    .color(pal.text_tertiary),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let shown = if st.pwd_visible { st.pwd.clone() } else { "••••••".to_string() };
                ui.label(
                    egui::RichText::new(shown)
                        .size(theme::FONT_BIG_ID)
                        .family(egui::FontFamily::Name(theme::MONO.into()))
                        .color(pal.text),
                );
                ui.add_space(2.0);
                let eye_icon = if st.pwd_visible { Icon::Eye } else { Icon::EyeOff };
                if icon_button(ui, &pal, eye_icon, 24.0, "显示/隐藏").clicked() {
                    st.pwd_visible = !st.pwd_visible;
                }
                if icon_button(ui, &pal, Icon::Copy, 24.0, "复制密码").clicked() {
                    ui.ctx().copy_text(st.pwd.clone());
                    st.toast("已复制密码");
                }
                if icon_button(ui, &pal, Icon::Refresh, 24.0, "换一个").clicked() {
                    st.pwd = identity::random_pwd();
                    st.pwd_visible = true;
                    st.toast("已生成新的一次性密码");
                }
            });
        });
    });
}

fn quick_block(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 74.0), Sense::hover());
    let p = ui.painter();

    let box_rect = Rect::from_min_size(rect.min, vec2(w, 74.0));
    p.rect_filled(box_rect, CornerRadius::same(8), pal.brand_subtle);

    text(
        p,
        pos2(box_rect.left() + 16.0, box_rect.top() + 16.0),
        Align2::LEFT_TOP,
        "把这个短码发给对方，对方输入后即可连接",
        theme::FONT_SMALL,
        pal.text_secondary,
    );

    mono(
        p,
        pos2(box_rect.left() + 16.0, box_rect.top() + 42.0),
        Align2::LEFT_CENTER,
        st.quick_code.clone(),
        24.0,
        pal.brand_text,
    );

    // 右侧按钮
    let bw = 76.0;
    let br = Rect::from_min_size(pos2(box_rect.right() - 16.0 - bw, box_rect.center().y - 15.0), vec2(bw, 30.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new().max_rect(br).layout(Layout::top_down(Align::LEFT)),
    );
    if button(&mut child, &pal, "复制", BtnKind::Primary, vec2(bw, 30.0)).clicked() {
        ui.ctx().copy_text(st.quick_code.clone());
        st.toast("已复制协助码");
    }

    let rw = 30.0;
    let rr = Rect::from_min_size(pos2(br.left() - 8.0 - rw, br.top()), vec2(rw, 30.0));
    let mut child2 = ui.new_child(
        egui::UiBuilder::new().max_rect(rr).layout(Layout::top_down(Align::LEFT)),
    );
    if icon_button(&mut child2, &pal, Icon::Refresh, 30.0, "换一个").clicked() {
        st.quick_code = crate::identity::random_pwd().to_uppercase();
        st.toast("已生成新的协助码");
    }
}

/* ---------------- 连接对方 ---------------- */

fn connect_card(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 16, top: 14, bottom: 14 }, |ui| {
        ui.label(
            egui::RichText::new("连接对方")
                .size(theme::FONT_SMALL)
                .color(pal.text_tertiary),
        );
        ui.add_space(6.0);

        let w = ui.available_width();
        let input_w = w - 84.0;
        let mut connect = false;

        ui.horizontal(|ui| {
            // 输入框：自绘外框 + 内部 TextEdit
            let (outer, resp) = ui.allocate_exact_size(vec2(input_w, 36.0), Sense::hover());
            ui.painter().rect(
                outer,
                CornerRadius::same(7),
                pal.card,
                Stroke::new(1.0, if resp.hovered() { pal.border_strong } else { pal.border }),
                StrokeKind::Inside,
            );

            let inner = outer.shrink2(vec2(11.0, 0.0));
            let mut child = ui.new_child(
                egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)),
            );
            let edit = egui::TextEdit::singleline(&mut st.remote_input)
                // 显式固定 id。不指定的话 egui 用 "上一个控件 id + auto_id_salt" 推，
                // 而给 TextEdit 预留内部控件又会消耗 salt，id 在帧之间来回变，
                // 上一帧的文本就被当成"新输入"再插一遍（683176280 -> 683176280683176280）。
                .id(egui::Id::new("remote-id-input"))
                .hint_text(
                    egui::RichText::new(if st.mode == IdentityMode::Id {
                        "输入对方 ID 或协助码"
                    } else {
                        "输入对方的协助码"
                    })
                    .size(theme::FONT_BODY)
                    .color(pal.text_tertiary),
                )
                .frame(false)
                .desired_width(inner.width())
                .font(egui::FontId::new(theme::FONT_BODY, egui::FontFamily::Name(theme::CJK.into())))
                .text_color(pal.text)
                .margin(Margin::ZERO);
            let r = child.add(edit);
            if r.lost_focus() && ui.ctx().input(|i| i.key_pressed(egui::Key::Enter)) {
                connect = true;
            }

            ui.add_space(10.0);

            let valid = st.remote_input.replace(' ', "").len() >= 6;
            let br = Rect::from_min_size(pos2(outer.right() + 10.0, outer.top() + 3.0), vec2(74.0, 30.0));
            let mut child2 = ui.new_child(
                egui::UiBuilder::new().max_rect(br).layout(Layout::top_down(Align::LEFT)),
            );
            let resp = button(
                &mut child2,
                &pal,
                "连接",
                if valid { BtnKind::Primary } else { BtnKind::Ghost },
                vec2(74.0, 30.0),
            );
            if valid && resp.clicked() {
                connect = true;
            }
        });

        ui.add_space(10.0);

        // 提示行
        let w2 = ui.available_width();
        let (line, _) = ui.allocate_exact_size(vec2(w2, 16.0), Sense::hover());
        let p = ui.painter();
        // 勾选标记
        let c = pos2(line.left() + 6.0, line.center().y);
        p.circle_stroke(c, 6.0, Stroke::new(1.2, pal.success));
        let pts = [pos2(c.x - 3.0, c.y), pos2(c.x - 0.8, c.y + 2.2), pos2(c.x + 3.2, c.y - 2.4)];
        p.line_segment([pts[0], pts[1]], Stroke::new(1.2, pal.success));
        p.line_segment([pts[1], pts[2]], Stroke::new(1.2, pal.success));
        text(
            p,
            pos2(line.left() + 18.0, line.center().y),
            Align2::LEFT_CENTER,
            "优先 P2P 直连，失败自动走中继",
            theme::FONT_SMALL,
            pal.text_secondary,
        );

        // 右侧「连接选项」
        let opt = Rect::from_min_size(pos2(line.right() - 58.0, line.top()), vec2(58.0, 16.0));
        let oresp = ui.interact(opt, ui.id().with("conn-opt"), Sense::click());
        text(
            p,
            pos2(opt.right(), opt.center().y),
            Align2::RIGHT_CENTER,
            "连接选项",
            theme::FONT_SMALL,
            if oresp.hovered() { pal.brand_text } else { pal.text_tertiary },
        );

        if connect {
            let id = st.remote_input.replace(' ', "");
            if id.len() >= 6 {
                let name = id.clone();
                crate::views::ask_connect(st, &id, &name);
            }
        }
    });
}

/* ---------------- 连接状态 ---------------- */

/// 连接进行中：显示阶段 + 进度条 + 取消；失败：显示原因 + 重试
fn phase_card(ui: &mut Ui, st: &mut State) {
    use crate::app::ConnectPhase;
    let pal = st.pal();
    let Some(phase) = st.phase.clone() else { return };

    card_ret(ui, &pal, Margin { left: 16, right: 16, top: 14, bottom: 14 }, |ui| {
        let w = ui.available_width();

        match phase {
            ConnectPhase::Connecting { peer, stage, started } => {
                let (head, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                let p = ui.painter();
                text(
                    p,
                    pos2(head.left(), head.center().y),
                    Align2::LEFT_CENTER,
                    format!("正在连接 {peer}"),
                    theme::FONT_CARD_TITLE,
                    pal.text,
                );
                // 右侧取消
                let cr = Rect::from_min_size(pos2(head.right() - 44.0, head.center().y - 11.0), vec2(44.0, 22.0));
                let resp = ui.interact(cr, ui.id().with("phase-cancel"), Sense::click());
                text(
                    p,
                    cr.center(),
                    Align2::CENTER_CENTER,
                    "取消",
                    theme::FONT_SMALL,
                    if resp.hovered() { pal.danger } else { pal.text_tertiary },
                );
                if resp.clicked() {
                    st.cancel_connect = true;
                }

                ui.add_space(8.0);
                let secs = started.elapsed().as_secs_f32();
                let (bar, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                let t = ui.ctx().input(|i| i.time);
                widgets::spinner(ui.painter(), pos2(bar.left() + 9.0, bar.center().y), 7.0, pal.brand, t);
                text(ui.painter(), pos2(bar.left() + 24.0, bar.center().y), Align2::LEFT_CENTER,
                     "等待远端会话就绪", theme::FONT_SMALL, pal.text_secondary);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));

                ui.add_space(8.0);
                let (line, _) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
                let p = ui.painter();
                text(
                    p,
                    pos2(line.left(), line.center().y),
                    Align2::LEFT_CENTER,
                    stage,
                    theme::FONT_SMALL,
                    pal.text_secondary,
                );
                text(
                    p,
                    pos2(line.right(), line.center().y),
                    Align2::RIGHT_CENTER,
                    format!("{:.0} 秒", secs),
                    theme::FONT_SMALL,
                    pal.text_tertiary,
                );
            }
            ConnectPhase::Failed(reason) => {
                let (head, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                let p = ui.painter();
                widgets::draw_icon(
                    p,
                    Rect::from_min_size(pos2(head.left(), head.center().y - 8.0), Vec2::splat(16.0)),
                    Icon::Info,
                    pal.danger,
                    1.5,
                );
                text(
                    p,
                    pos2(head.left() + 22.0, head.center().y),
                    Align2::LEFT_CENTER,
                    "连接失败",
                    theme::FONT_CARD_TITLE,
                    pal.text,
                );

                ui.add_space(6.0);
                let (line, _) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
                text(
                    ui.painter(),
                    pos2(line.left() + 22.0, line.center().y),
                    Align2::LEFT_CENTER,
                    &reason,
                    theme::FONT_SMALL,
                    pal.text_secondary,
                );

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if button(ui, &pal, "重试", BtnKind::Primary, vec2(74.0, 28.0)).clicked() {
                        st.retry_connect = true;
                    }
                    ui.add_space(8.0);
                    if button(ui, &pal, "知道了", BtnKind::Ghost, vec2(74.0, 28.0)).clicked() {
                        st.phase = None;
                    }
                });
            }
        }
    });
}

/* ---------------- 被控端等待对方接入 ---------------- */

/// 被控端点了「接受」、但数据通道还没建起来时显示。
/// 告诉用户「谁在接入、现在走到哪一步、已经等了多久」，失败时显示红色原因。
fn host_wait_card(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let Some(w) = st.host_wait.clone() else { return };
    let failed = w.failed.clone();

    card_ret(ui, &pal, Margin { left: 16, right: 16, top: 14, bottom: 14 }, |ui| {
        let full = ui.available_width();

        // 标题行：图标 + 「正在被接入」+ 用时
        let (head, _) = ui.allocate_exact_size(vec2(full, 20.0), Sense::hover());
        let p = ui.painter();
        let tone = if failed.is_some() { pal.danger } else { pal.brand };
        draw_icon(
            p,
            Rect::from_min_size(pos2(head.left(), head.center().y - 8.0), Vec2::splat(16.0)),
            Icon::Monitor,
            tone,
            1.5,
        );
        let secs = w.started.elapsed().as_secs_f32();
        text(
            p,
            pos2(head.left() + 24.0, head.center().y),
            Align2::LEFT_CENTER,
            if failed.is_some() { "接入未完成" } else { "正在被接入" },
            theme::FONT_CARD_TITLE,
            pal.text,
        );
        text(
            p,
            pos2(head.right(), head.center().y),
            Align2::RIGHT_CENTER,
            format!("{secs:.0} 秒"),
            theme::FONT_SMALL,
            pal.text_tertiary,
        );

        ui.add_space(6.0);
        // 对方是谁：设备名 + ID
        let (who, _) = ui.allocate_exact_size(vec2(full, 18.0), Sense::hover());
        text(
            ui.painter(),
            pos2(who.left(), who.center().y),
            Align2::LEFT_CENTER,
            format!("对方：{} · ID {}", w.peer, w.id),
            theme::FONT_SMALL,
            pal.text_secondary,
        );

        ui.add_space(6.0);
        // 阶段文案（失败时红色）
        let (line, _) = ui.allocate_exact_size(vec2(full, 16.0), Sense::hover());
        let stage = failed.clone().unwrap_or_else(|| w.stage.clone());
        text(
            ui.painter(),
            pos2(line.left(), line.center().y),
            Align2::LEFT_CENTER,
            stage,
            theme::FONT_SMALL,
            if failed.is_some() { pal.danger } else { pal.text_secondary },
        );

        // 没失败时画一个进度条，让用户知道系统在动，不是卡死
        if failed.is_none() {
            ui.add_space(8.0);
            let (bar, _) = ui.allocate_exact_size(vec2(full, 6.0), Sense::hover());
            // 以 25 秒超时折算，最多 92%
            let ratio = (secs / 25.0).min(0.92);
            widgets::progress(ui.painter(), bar, ratio, &pal);
        } else {
            ui.add_space(8.0);
            ui.allocate_exact_size(vec2(full, 28.0), Sense::hover());
            if button(ui, &pal, "知道了", BtnKind::Ghost, vec2(80.0, 28.0)).clicked() {
                st.host_wait = None;
            }
        }
    });
}

/* ---------------- 最近连接 ---------------- */

fn recent_card(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 16, top: 12, bottom: 8 }, |ui| {
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
        let p = ui.painter();
        text(p, pos2(head.left(), head.center().y), Align2::LEFT_CENTER, "最近连接", theme::FONT_CARD_TITLE, pal.text);

        // 「全部」入口
        let all = Rect::from_min_size(pos2(head.right() - 30.0, head.top()), vec2(30.0, 20.0));
        let aresp = ui.interact(all, ui.id().with("recent-all"), Sense::click());
        text(
            p,
            pos2(all.right(), all.center().y),
            Align2::RIGHT_CENTER,
            "全部",
            theme::FONT_SMALL,
            if aresp.hovered() { pal.brand_text } else { pal.text_tertiary },
        );
        if aresp.clicked() {
            st.view = crate::app::View::Recent;
        }

        ui.add_space(4.0);

        let rows: Vec<_> = st.recent.iter().take(3).cloned().collect();
        for r in rows {
            let clicked = row(ui, &pal, &r);
            if clicked {
                crate::views::ask_connect(st, &r.id, &r.name);
            }
        }
    });
}

fn row(ui: &mut Ui, pal: &Palette, r: &crate::app::Recent) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 46.0), Sense::click());
    let p = ui.painter();

    if resp.hovered() {
        p.rect_filled(rect.shrink2(vec2(6.0, 1.0)), CornerRadius::same(7), pal.bg_hover);
    }

    // 首字母头像
    let av = Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - 15.0), Vec2::splat(30.0));
    let hue_colors = [
        Color32::from_rgb(124, 92, 255),
        Color32::from_rgb(16, 165, 196),
        Color32::from_rgb(47, 163, 107),
        Color32::from_rgb(224, 138, 46),
    ];
    let idx = r.name.chars().next().map(|c| c as usize).unwrap_or(0) % hue_colors.len();
    p.rect_filled(av, CornerRadius::same(8), hue_colors[idx]);
    let ch = r.name.chars().next().unwrap_or('?').to_string();
    text(p, av.center(), Align2::CENTER_CENTER, ch, 13.0, Color32::WHITE);

    // 名称
    let nx = av.right() + 11.0;
    text(p, pos2(nx, rect.center().y - 8.0), Align2::LEFT_CENTER, &r.name, theme::FONT_CARD_TITLE, pal.text);

    // 第二行 ID · 延迟
    let sub = format!("{}  ·  {}ms", widgets::fmt_id(&r.id), r.rt);
    p.text(
        pos2(nx, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        sub,
        egui::FontId::new(theme::FONT_SMALL, egui::FontFamily::Name(theme::MONO.into())),
        pal.text_tertiary,
    );

    // 右侧：「中继/P2P」标签固定靠右，「离线」摆在它左边
    let tag_col = if r.tag == "P2P" { pal.success } else { pal.warning };
    let tag_bg = if r.tag == "P2P" { pal.success_subtle } else { pal.warn_subtle };
    let tag_rect = widgets::pill_at(
        p,
        pos2(rect.right() - 10.0, rect.center().y),
        Align2::RIGHT_CENTER,
        r.tag,
        tag_col,
        tag_bg,
        theme::FONT_TINY,
    );

    if !r.online {
        let g = p.layout_no_wrap(
            "离线".to_owned(),
            egui::FontId::new(theme::FONT_TINY, egui::FontFamily::Name(theme::CJK.into())),
            pal.text_tertiary,
        );
        let bw = g.size().x + 12.0;
        let badge = Rect::from_min_size(
            pos2(tag_rect.left() - 6.0 - bw, rect.center().y - 9.0),
            vec2(bw, 18.0),
        );
        p.rect_filled(badge, CornerRadius::same(9), pal.bg_subtle);
        p.galley(badge.min + vec2(6.0, 2.5), g, pal.text_tertiary);
    }

    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}
