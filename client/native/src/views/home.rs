//! 首页：本机身份、连接入口、最近连接。

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::app::{IdentityMode, State};
use crate::theme::{self, Palette};
use crate::views::page_head;
use crate::widgets::{self, button, card_ret, draw_icon, icon_button, mono, segmented, text, BtnKind, Icon};

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(ui, &pal, "远程控制", "输入对方 ID 发起连接，或把本机 ID 发给对方");
    ui.add_space(2.0);

    crate::profile_ui::show(ui, st, true);
    ui.add_space(8.0);
    identity_card(ui, st);
    ui.add_space(10.0);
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
                egui::RichText::new("一次性密码 · 10 分钟有效")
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
                    crate::net_task::rotate_temporary(st);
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
        "发送设备 ID 和协助码，协助码可作一次性密码（10 分钟有效）",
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
        crate::net_task::rotate_temporary(st);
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
                        "设备 ID、协助码或主机:端口"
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

            let valid = st.remote_input.replace(' ', "").len() >= 6 || st.remote_input.trim().parse::<std::net::IpAddr>().is_ok() || qzoj_proto::endpoint::parse(&st.remote_input, None).is_some();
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
            match st.profiles.streaming().1 {
                "forced_relay" => "仅使用配置中指定的中继",
                "locked_signal" => "仅使用配置中指定的信令",
                _ => "设备 ID 或局域网 IP 均可连接",
            },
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

        if oresp.clicked() { st.view = crate::app::View::Settings; }
        if connect {
            let raw = st.remote_input.replace(' ', "");
            let id = raw.parse::<std::net::IpAddr>().map(|ip| std::net::SocketAddr::new(ip, crate::net::DATA_PORT).to_string()).unwrap_or(raw);
            if id.len() >= 6 || qzoj_proto::endpoint::parse(&id, None).is_some() {
                let name = id.clone();
                crate::views::ask_connect(st, &id, &name);
            }
        }
    });
}

/* ---------------- 连接状态 ---------------- */

pub(crate) fn outgoing_connection(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    if let Some(phase) = &st.phase {
        match outgoing_page(ui, &pal, phase, st.last_target.as_ref().map(|(id, _)| id.as_str())) {
            Some(PhaseAction::Cancel) => st.cancel_connect = true,
            Some(PhaseAction::Retry) => st.retry_connect = true,
            Some(PhaseAction::Password) => {
                if let Some((id, name)) = st.last_target.clone() { crate::views::ask_connect(st, &id, &name); }
            }
            Some(PhaseAction::Dismiss) => st.phase = None,
            None => {}
        }
    }
}

pub(crate) fn connection_status(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    if let Some(retry) = &st.session_retry {
        let remaining = retry.at.saturating_duration_since(std::time::Instant::now()).as_secs_f32().ceil() as u32;
        let message = format!("{} · {remaining} 秒后重新连接", retry.name);
        card_ret(ui, &pal, Margin::same(16), |ui| {
            connection_heading(ui, &pal, "会话中断", false);
            ui.label(message);
            if button(ui, &pal, "取消重连", BtnKind::Ghost, vec2(84.0, 30.0)).clicked() {
                st.session_retry = None;
            }
        });
        ui.add_space(10.0);
    }
    if let Some(wait) = st.host_wait.clone() {
        card_ret(ui, &pal, Margin::same(16), |ui| {
            connection_heading(ui, &pal, if wait.failed.is_some() { "对方接入失败" } else { "正在等待对方接入" }, wait.failed.is_some());
            ui.label(format!("{} · {}", wait.peer, wait.id));
            if let Some(reason) = wait.failed {
                ui.add(egui::Label::new(reason).wrap().selectable(true));
                if button(ui, &pal, "关闭", BtnKind::Ghost, vec2(64.0, 30.0)).clicked() {
                    st.host_wait = None;
                }
            } else {
                ui.label(wait.stage);
                ui.weak(format!("已等待 {} 秒", wait.started.elapsed().as_secs()));
            }
        });
        ui.add_space(10.0);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PhaseAction { Cancel, Retry, Password, Dismiss }

fn outgoing_page(ui: &mut Ui, pal: &Palette, phase: &crate::app::ConnectPhase, target: Option<&str>) -> Option<PhaseAction> {
    let bounds = ui.available_rect_before_wrap();
    let width = (bounds.width() - 32.0).clamp(1.0, 520.0);
    let top = bounds.top() + (bounds.height() * 0.12).min(72.0);
    let rect = Rect::from_min_max(pos2(bounds.center().x - width * 0.5, top), pos2(bounds.center().x + width * 0.5, bounds.bottom()));
    let mut page = ui.new_child(egui::UiBuilder::new().id_salt("outgoing-workspace").max_rect(rect));
    let mut action = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut page, |ui| {
        use crate::app::ConnectPhase;
        let failed = matches!(phase, ConnectPhase::Failed(_));
        let tone = if failed { pal.danger } else { pal.brand };
        let (icon, _) = ui.allocate_exact_size(Vec2::splat(42.0), Sense::hover());
        if failed {
            draw_icon(ui.painter(), icon.shrink(5.0), Icon::Info, tone, 2.0);
        } else {
            widgets::spinner(ui.painter(), icon.center(), 15.0, tone, ui.input(|i| i.time));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
        ui.add_space(10.0);
        ui.heading(if failed { "连接失败" } else { "正在连接" });
        if let Some(id) = target { ui.weak(format!("目标设备 · {id}")); }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        match phase {
            ConnectPhase::Connecting { peer, stage, started } => {
                if Some(peer.as_str()) != target { ui.strong(peer); }
                ui.label(stage);
                ui.weak(format!("当前阶段已用 {} 秒", started.elapsed().as_secs()));
                ui.add_space(16.0);
                if button(ui, pal, "取消连接", BtnKind::Ghost, vec2(92.0, 32.0)).clicked() { action = Some(PhaseAction::Cancel); }
            }
            ConnectPhase::Failed(reason) => {
                ui.add(egui::Label::new(reason).wrap().selectable(true));
                ui.add_space(16.0);
                ui.horizontal_wrapped(|ui| {
                    if target.is_some() {
                        if button(ui, pal, "重试", BtnKind::Primary, vec2(76.0, 32.0)).clicked() { action = Some(PhaseAction::Retry); }
                        if button(ui, pal, "重新输入密码", BtnKind::Ghost, vec2(112.0, 32.0)).clicked() { action = Some(PhaseAction::Password); }
                    }
                    if button(ui, pal, "返回", BtnKind::Ghost, vec2(68.0, 32.0)).clicked() { action = Some(PhaseAction::Dismiss); }
                });
            }
        }
    });
    action
}

fn connection_heading(ui: &mut Ui, pal: &Palette, title: &str, failed: bool) {
    ui.horizontal(|ui| {
        if failed {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            draw_icon(ui.painter(), r, Icon::Info, pal.danger, 1.6);
        } else {
            ui.add(egui::Spinner::new().size(18.0).color(pal.brand));
        }
        ui.label(egui::RichText::new(title).size(theme::FONT_CARD_TITLE).strong().color(pal.text));
    });
    ui.add_space(4.0);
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
#[cfg(test)]
mod workspace_ui_tests {
    use super::*;
    use crate::app::ConnectPhase;

    /// Drive a real egui press and release through the visible action's painted bounds.
    fn click_action(phase: ConnectPhase, label: &str) -> Option<PhaseAction> {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let pal = crate::theme::Theme::Light.palette();
        let mut action = None;
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(420.0, 340.0))),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| { action = outgoing_page(ui, &pal, &phase, Some("123456789")); });
            })
        };
        let output = frame(vec![]);
        let pos = output.shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => Some(clipped.shape.visual_bounding_rect().center()),
            _ => None,
        }).expect("action must be visible");
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            }]);
        }
        action
    }

    #[test]
    fn home_input_preserves_manual_direct_targets() {
        for target in ["node.example.ts.net:21118", "100.101.102.103:21118", "[fd7a:115c:a1e0::42]:21118"] {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            let mut st = State::default();
            let mut frame = |events| {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(540.0, 240.0))),
                    events, ..Default::default()
                };
                ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| connect_card(ui, &mut st));
                })
            };
            let _ = frame(vec![]);
            ctx.memory_mut(|m| m.request_focus(egui::Id::new("remote-id-input")));
            let output = frame(vec![egui::Event::Text(target.into())]);
            let pos = output.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Text(text) if text.galley.job.text == "连接" => Some(item.shape.visual_bounding_rect().center()),
                _ => None,
            }).expect("连接按钮应可见");
            for pressed in [true, false] {
                let _ = frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                }]);
            }
            assert_eq!(st.dialog.as_ref().map(|d| d.id.as_str()), Some(target));
        }
    }

    #[test]
    fn progress_cancel_and_failure_recovery_actions_are_clickable() {
        let connecting = ConnectPhase::Connecting { peer: "Test".into(), stage: "Waiting".into(), started: std::time::Instant::now() };
        assert_eq!(click_action(connecting, "取消连接"), Some(PhaseAction::Cancel));
        for (label, expected) in [("重试", PhaseAction::Retry), ("重新输入密码", PhaseAction::Password), ("返回", PhaseAction::Dismiss)] {
            assert_eq!(click_action(ConnectPhase::Failed("Denied".into()), label), Some(expected));
        }
    }
}