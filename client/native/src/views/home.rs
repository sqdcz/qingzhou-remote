//! 首页：本机身份、连接入口、最近连接。

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::app::{IdentityMode, State, View};
use crate::theme::{self, Palette};
use crate::widgets::{self, button, card_ret, draw_icon, icon_button, segmented, text, BtnKind, Icon};

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    workspace_header(ui, st);
    ui.add_space(12.0);
    #[cfg(windows)]
    {
        let id = egui::Id::new("home-connection-engine");
        let mut engine = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(0);
        let width = ((ui.available_width() - 4.0) / 2.0).clamp(1.0, 154.0);
        if widgets::segmented_w(ui, &pal, &["轻舟远控", "高性能串流"], &mut engine, width) {
            ui.data_mut(|d| d.insert_temp(id, engine));
        }
        ui.add_space(10.0);
        if engine == 1 {
            super::settings::streaming_home(ui, st);
            return;
        }
    }

    responsive_pair(ui, 480.0, |ui, left| {
        if left {
            connect_card(ui, st);
        } else {
            identity_card(ui, st);
        }
    });

    ui.add_space(16.0);
    ui.label(egui::RichText::new("设备与账号").size(17.0).strong().color(pal.text));
    let count = super::devices::lan_count(st);
    #[cfg(windows)]
    let account_status = super::account::workspace_status(ui.ctx(), st);
    responsive_pair(ui, 480.0, |ui, left| {
        if left {
            let detail = if count == 0 { "自动发现或输入地址连接".into() } else { format!("已发现 {count} 台 · 支持地址直连") };
            if device_entry(ui, &pal, Icon::Devices, "附近设备", &detail) {
                super::devices::open_nearby(st);
            }
        } else {
            #[cfg(windows)]
            if device_entry(ui, &pal, Icon::Shield, "账号设备", &account_status) {
                super::devices::open_account(st);
            }
            #[cfg(not(windows))]
            if device_entry(ui, &pal, Icon::Clock, "最近记录", "查看曾经连接过的设备") {
                st.view = View::Recent;
            }
        }
    });

    ui.add_space(12.0);
    recent_card(ui, st);
    ui.add_space(12.0);
    card_ret(ui, &pal, Margin::same(16), |ui| crate::profile_ui::show(ui, st, true));
}

fn responsive_pair(ui: &mut Ui, min_width: f32, mut show: impl FnMut(&mut Ui, bool)) {
    if ui.available_width() >= min_width {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.columns(2, |columns| {
                show(&mut columns[0], true);
                show(&mut columns[1], false);
            });
        });
    } else {
        show(ui, true);
        ui.add_space(8.0);
        show(ui, false);
    }
}

fn workspace_header(ui: &mut Ui, st: &State) {
    let wide = ui.available_width() >= 500.0;
    egui::Frame::new()
        .fill(Color32::from_rgb(17, 37, 55))
        .corner_radius(14)
        .inner_margin(Margin::same(20))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_min_width(width);
            ui.set_min_height(89.0);
            let bounds = ui.available_rect_before_wrap();
            let teal = Color32::from_rgb(124, 226, 202);
            if wide {
                let center = pos2(bounds.right() - 91.0, bounds.top() + 44.0);
                let painter = ui.painter().with_clip_rect(bounds.expand(18.0));
                for radius in [37.0, 52.0, 68.0] {
                    painter.circle_stroke(center, radius, Stroke::new(1.0, Color32::from_rgb(37, 69, 83)));
                }
                let monitor = Rect::from_center_size(center - vec2(17.0, 3.0), Vec2::splat(47.0));
                draw_icon(&painter, monitor, Icon::Monitor, teal, 1.7);
                let phone = Rect::from_center_size(center + vec2(21.0, 11.0), Vec2::splat(33.0));
                draw_icon(&painter, phone, Icon::Phone, Color32::from_rgb(183, 209, 224), 1.5);
                painter.circle_filled(center + vec2(55.0, -23.0), 3.0, teal);
            }
            let (status, color) = if st.status.checking_until.is_some() {
                ("正在检测信令", Color32::from_rgb(255, 206, 134))
            } else if st.status.online {
                ("信令已连接", teal)
            } else {
                ("信令未连接", Color32::from_rgb(255, 206, 134))
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.0, color);
                ui.label(egui::RichText::new(status).size(theme::FONT_SMALL).color(color));
            });
            ui.label(egui::RichText::new("远程工作区").size(29.0).strong().color(Color32::WHITE));
            ui.label(egui::RichText::new("发起远程连接，或邀请对方协助本机。").size(13.0).color(Color32::from_rgb(195, 213, 226)));
        });
}

fn device_entry(ui: &mut Ui, pal: &Palette, icon: Icon, title: &str, detail: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::click());
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(10),
        if response.hovered() { pal.brand_subtle } else { pal.card },
        Stroke::new(1.0, if response.hovered() { pal.brand } else { pal.border }),
        StrokeKind::Inside,
    );
    let badge = Rect::from_center_size(pos2(rect.left() + 31.0, rect.center().y), Vec2::splat(34.0));
    painter.rect_filled(badge, 8, pal.brand_subtle);
    draw_icon(painter, badge.shrink(7.0), icon, pal.brand_text, 1.5);
    let body = painter.with_clip_rect(Rect::from_min_max(rect.min, pos2(rect.right() - 34.0, rect.bottom())));
    text(&body, pos2(badge.right() + 12.0, rect.center().y - 10.0), Align2::LEFT_CENTER, title, 14.0, pal.text);
    text(&body, pos2(badge.right() + 12.0, rect.center().y + 11.0), Align2::LEFT_CENTER, detail, theme::FONT_SMALL, pal.text_secondary);
    let arrow = Rect::from_center_size(pos2(rect.right() - 19.0, rect.center().y), Vec2::splat(15.0));
    draw_icon(painter, arrow, Icon::Chevron, pal.brand_text, 1.4);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn identity_card(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin::same(16), |ui| {
        ui.set_min_height(190.0);
        ui.label(egui::RichText::new("允许对方连接").size(17.0).strong().color(pal.text));
        if st.allows_temporary_password() {
            let mut sel = usize::from(st.mode == IdentityMode::Quick);
            if segmented(ui, &pal, &["设备 ID", "临时协助"], &mut sel) {
                st.mode = if sel == 0 { IdentityMode::Id } else { IdentityMode::Quick };
            }
            match st.mode {
                IdentityMode::Id => {
                    local_id(ui, st);
                    temporary_password(ui, st);
                }
                IdentityMode::Quick => quick_block(ui, st),
            }
        } else {
            local_id(ui, st);
            if st.allows_fixed_password() {
                ui.label("仅自定义密码。请通过双方信任的私有信令节点使用设备 ID 连接。");
                super::settings::lan_assist(ui, st);
            } else {
                ui.label("请在设置中选择可用的接入密码模式。");
            }
        }
        ui.add_space(6.0);
        let label = if st.fixed_pwd_set { "管理固定密码" } else { "设置固定密码" };
        if button(ui, &pal, label, BtnKind::Ghost, vec2(108.0, 32.0)).clicked() {
            super::settings::open_fixed_password(ui, st);
        }
    });
}

fn local_id(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    ui.label(
        egui::RichText::new("本机 ID")
            .size(theme::FONT_SMALL)
            .color(pal.text_tertiary),
    );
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
}

fn temporary_password(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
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
}

fn quick_block(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    ui.label("发送设备 ID 和协助码，协助码在 10 分钟内有效。");
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(&st.quick_code).monospace().size(24.0).color(pal.brand_text));
        if icon_button(ui, &pal, Icon::Refresh, 30.0, "换一个").clicked() {
            crate::net_task::rotate_temporary(st);
            st.toast("已生成新的协助码");
        }
        if button(ui, &pal, "复制", BtnKind::Primary, vec2(76.0, 30.0)).clicked() {
            ui.ctx().copy_text(st.quick_code.clone());
            st.toast("已复制协助码");
        }
    });
}

/* ---------------- 连接对方 ---------------- */

fn connect_card(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin::same(16), |ui| {
        ui.set_min_height(190.0);
        ui.label(egui::RichText::new("连接对方").size(17.0).strong().color(pal.text));
        ui.label(egui::RichText::new("输入对方提供的设备 ID、协助码或网络地址。").color(pal.text_secondary));
        ui.add_space(3.0);

        let w = ui.available_width();
        let input_w = (w - 84.0).max(1.0);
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
            let id = egui::Id::new("remote-id-input");
            let had_focus = ui.memory(|memory| memory.has_focus(id));
            let edit = egui::TextEdit::singleline(&mut st.remote_input)
                .id(id)
                .hint_text(
                    egui::RichText::new("设备 ID、协助码或 IP 地址")
                    .size(theme::FONT_BODY)
                    .color(pal.text_tertiary),
                )
                .frame(false)
                .desired_width(inner.width())
                .font(egui::FontId::new(theme::FONT_BODY, egui::FontFamily::Name(theme::CJK.into())))
                .text_color(pal.text)
                .margin(Margin::ZERO);
            let r = child.add(edit);
            if (had_focus || r.lost_focus()) && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                connect = true;
            }

            ui.add_space(10.0);

            let raw = st.remote_input.trim();
            let valid = raw.replace(' ', "").len() >= 6
                || (raw.contains(['.', ':', '[', ']']) && super::devices::direct_address(raw).is_some());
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

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(egui::RichText::new(match st.profiles.streaming().1 {
                "forced_relay" => "仅使用配置中指定的中继",
                "locked_signal" => "仅使用配置中指定的信令",
                _ => "支持局域网 IP 直连",
            }).size(theme::FONT_SMALL).color(pal.text_secondary));
            if ui.link("附近设备与地址直连").clicked() {
                super::devices::open_nearby(st);
            }
            if ui.link("连接选项").clicked() {
                st.view = View::Settings;
            }
        });

        if connect {
            let raw = st.remote_input.trim();
            if raw.contains(['.', ':', '[', ']']) {
                if let Some(address) = super::devices::direct_address(raw) {
                    super::ask_connect(st, &address, &address);
                } else {
                    st.toast("地址格式无效，请检查 IP 和端口");
                }
            } else {
                let id = raw.replace(' ', "");
                if id.len() >= 6 {
                    super::ask_connect(st, &id, &id);
                }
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
            Some(PhaseAction::CopyReport) => {
                ui.ctx().copy_text(st.failure_report.clone());
                st.toast("已复制连接诊断");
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
enum PhaseAction { Cancel, Retry, Password, CopyReport, Dismiss }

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
        let direct = target.is_some_and(|id| qzoj_proto::endpoint::parse(id, None).is_some());
        if let Some(id) = target { ui.weak(format!("{} · {id}", if direct { "直连地址" } else { "目标设备" })); }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        match phase {
            ConnectPhase::Connecting { peer, stage, started } => {
                if Some(peer.as_str()) != target { ui.strong(peer); }
                ui.label(stage);
                if stage == "正在查询设备或等待对方批准" {
                    ui.label("如果对方收到连接请求，请让对方在轻舟中选择「接受」。");
                }
                ui.weak(format!("当前阶段已用 {} 秒", started.elapsed().as_secs()));
                ui.add_space(16.0);
                if button(ui, pal, "取消连接", BtnKind::Ghost, vec2(92.0, 32.0)).clicked() { action = Some(PhaseAction::Cancel); }
            }
            ConnectPhase::Failed(reason) => {
                ui.add(egui::Label::new(reason).wrap().selectable(true));
                if let Some(help) = connection_failure_help(reason) {
                    ui.label(help);
                }
                ui.add_space(16.0);
                ui.horizontal_wrapped(|ui| {
                    if target.is_some() {
                        if button(ui, pal, "重试", BtnKind::Primary, vec2(76.0, 32.0)).clicked() { action = Some(PhaseAction::Retry); }
                        if button(ui, pal, "重新输入密码", BtnKind::Ghost, vec2(112.0, 32.0)).clicked() { action = Some(PhaseAction::Password); }
                    }
                    if button(ui, pal, "复制诊断", BtnKind::Ghost, vec2(88.0, 32.0)).clicked() { action = Some(PhaseAction::CopyReport); }
                    if button(ui, pal, "返回", BtnKind::Ghost, vec2(68.0, 32.0)).clicked() { action = Some(PhaseAction::Dismiss); }
                });
            }
        }
    });
    action
}

fn connection_failure_help(reason: &str) -> Option<&'static str> {
    // 局域网拨号失败与信令节点返回的原因可能带有前缀。
    let message = reason.rsplit_once('：').map_or(reason, |(_, message)| message);
    match message {
        "无法连接地址，请确认对方已打开轻舟且地址、端口可达" => Some(
            "请让对方重新发来当前的直连地址和端口，并确认两台设备所在的网络可以互通。",
        ),
        "在可用信令节点未找到对方" | "对方不在线" | "对方未在此节点上线" => Some(
            "请让对方打开轻舟，核对对方当前显示的设备 ID，再重新连接。",
        ),
        "对方已关闭临时密码，无法通过局域网地址直连" => Some(
            "请让对方启用一次性密码或协助码，或在双方信任的私有信令节点上通过设备 ID 连接。",
        ),
        "等待对方批准超时" => Some(
            "重试后，请让对方在轻舟的连接请求中选择「接受」。",
        ),
        "对方已批准，数据通道在收到首帧前断开"
        | "对方已批准，屏幕共享未在限时内送达首帧" => Some(
            "重试时，请让对方保持设备唤醒，并确认轻舟开始共享屏幕。",
        ),
        _ => None,
    }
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

pub(super) fn recent_card(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 16, top: 12, bottom: 8 }, |ui| {
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
        let p = ui.painter();
        text(p, pos2(head.left(), head.center().y), Align2::LEFT_CENTER, "最近记录", theme::FONT_CARD_TITLE, pal.text);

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
        if rows.is_empty() {
            ui.add_space(3.0);
            ui.label(egui::RichText::new("完成首次连接后，设备会显示在这里。").color(pal.text_secondary));
            ui.add_space(5.0);
        }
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
    let body = p.with_clip_rect(Rect::from_min_max(rect.min, pos2(rect.right() - 64.0, rect.bottom())));
    text(&body, pos2(nx, rect.center().y - 8.0), Align2::LEFT_CENTER, &r.name, theme::FONT_CARD_TITLE, pal.text);

    // 第二行 ID · 延迟
    let sub = format!("{}  ·  {}  ·  {}ms", widgets::fmt_id(&r.id), r.time, r.rt);
    body.text(
        pos2(nx, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        sub,
        egui::FontId::new(theme::FONT_SMALL, egui::FontFamily::Name(theme::MONO.into())),
        pal.text_tertiary,
    );

    // 右侧：「中继/P2P」标签固定靠右，「离线」摆在它左边
    let tag_col = if r.tag == "P2P" { pal.success } else { pal.warning };
    let tag_bg = if r.tag == "P2P" { pal.success_subtle } else { pal.warn_subtle };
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

    #[cfg(windows)]
    #[test]
    fn fixed_password_home_entry_opens_narrow_editor_with_inline_validation() {
        // Run with a process-local data directory so a failed save can never touch real credentials.
        const FIXTURE: &str = "QZ_FIXED_PASSWORD_UI_FIXTURE";
        if std::env::var_os(FIXTURE).is_none() {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("qingzhou-remote"), "blocks directory creation").unwrap();
            let module = module_path!().split_once("::").unwrap().1;
            let test_name = format!("{module}::fixed_password_home_entry_opens_narrow_editor_with_inline_validation");
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test_name, "--nocapture"])
                .env(FIXTURE, root.path())
                .env("LOCALAPPDATA", root.path())
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert!(result.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&result.stderr));
            return;
        }
        let root = std::path::PathBuf::from(std::env::var_os(FIXTURE).unwrap());
        assert_eq!(crate::store::data_dir(), root.join("qingzhou-remote"));
        assert!(crate::store::data_dir().is_file());
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut state = State { view: View::Home, mode: IdentityMode::Id, fixed_pwd_set: true, ..State::default() };
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(240.0, 640.0));
        let frame = |state: &mut State, events| {
            ctx.run(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if state.view == View::Home {
                        identity_card(ui, state);
                    } else {
                        super::super::settings::show(ui, state);
                    }
                });
            })
        };
        let find_text = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    let bounds = item.shape.visual_bounding_rect();
                    assert!(screen.contains_rect(bounds), "{label} is clipped: {bounds:?}");
                    Some(bounds.center())
                }
                _ => None,
            })
        };
        let click = |state: &mut State, pos| {
            for pressed in [true, false] {
                let _ = frame(state, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                }]);
            }
            frame(state, vec![])
        };

        let home = frame(&mut state, vec![]);
        assert!(find_text(&home, "一次性密码 · 10 分钟有效").is_some());
        let entry = find_text(&home, "管理固定密码").expect("首页应显示固定密码入口");
        let editor = click(&mut state, entry);
        assert!(state.view == View::Settings);
        for label in ["输入新密码", "确认新密码", "清除固定密码"] {
            assert!(find_text(&editor, label).is_some(), "缺少 {label}");
        }
        let save = find_text(&editor, "保存密码").expect("窄窗内应显示保存按钮");
        let failed = click(&mut state, save);
        assert!(find_text(&failed, "固定密码至少需要 8 个字符。").is_some());
        assert!(state.editing_fixed_pwd && state.fixed_pwd_set);

        state.fixed_pwd = "密码字符长度已足够".into();
        state.pwd_new = "different".into();
        let failed = click(&mut state, save);
        assert!(find_text(&failed, "两次输入的密码不一致。").is_some());
        assert_eq!(state.fixed_pwd, "密码字符长度已足够");

        state.pwd_new = state.fixed_pwd.clone();
        let failed = click(&mut state, save);
        let has_write_error = |output: &egui::FullOutput| output.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Text(text) if text.galley.job.text.starts_with("固定密码保存失败"))
        });
        assert!(has_write_error(&failed));
        assert!(state.editing_fixed_pwd && state.fixed_pwd_set);
        assert_eq!(state.fixed_pwd, "密码字符长度已足够");
        let cancel = find_text(&failed, "取消").unwrap();
        let cancelled = click(&mut state, cancel);
        assert!(!has_write_error(&cancelled));
        assert!(state.fixed_pwd.is_empty() && state.pwd_new.is_empty());
        assert!(!state.editing_fixed_pwd && state.fixed_pwd_set);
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
        for (label, expected) in [("重试", PhaseAction::Retry), ("重新输入密码", PhaseAction::Password), ("复制诊断", PhaseAction::CopyReport), ("返回", PhaseAction::Dismiss)] {
            assert_eq!(click_action(ConnectPhase::Failed("Denied".into()), label), Some(expected));
        }
    }
}
