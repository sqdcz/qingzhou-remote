//! 我的设备：按类型分组，本机固定第一，底部放常用操作。

use egui::{pos2, vec2, Align2, CornerRadius, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::app::{State, View};
use crate::theme::{self};
use crate::views::{device_row, page_head};
use crate::widgets::{self, button, card_ret, draw_icon, text, BtnKind, Icon};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceTab {
    #[default]
    Nearby,
    #[cfg(windows)]
    Account,
}

pub(super) fn open_nearby(st: &mut State) {
    st.device_tab = DeviceTab::Nearby;
    st.view = View::Devices;
}

#[cfg(windows)]
pub(super) fn open_account(st: &mut State) {
    st.device_tab = DeviceTab::Account;
    st.view = View::Devices;
}

pub(super) fn lan_count(st: &State) -> usize {
    st.groups.iter().find(|group| group.key == "lan").map_or(0, |group| group.items.len())
}

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(ui, &pal, "设备", "选择一台设备以发起连接。");
    #[cfg(windows)]
    {
        let mut tab = usize::from(st.device_tab == DeviceTab::Account);
        if widgets::segmented_w(ui, &pal, &["本机与局域网", "账号设备"], &mut tab, 104.0) {
            st.device_tab = if tab == 0 { DeviceTab::Nearby } else { DeviceTab::Account };
        }
        ui.add_space(10.0);
        if st.device_tab == DeviceTab::Account {
            super::account::devices(ui, st);
            return;
        }
    }
    nearby(ui, st);
}

fn nearby(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    ui.label("选择已发现的设备，或直接输入对方的地址。局域网直连无需配置公网节点。");
    ui.add_space(6.0);
    if st.guide_open {
        guide(ui, st);
        ui.add_space(10.0);
    }

    // 分组
    let mut selected: Option<(String, String)> = None;
    let group_count = st.groups.len();
    for gi in 0..group_count {
        if st.groups[gi].items.is_empty() { continue; }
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
                    &if st.groups[gi].key == "lan" {
                        format!("{}  ·  {}", dev.id, dev.platform)
                    } else {
                        format!("{}  ·  {}", widgets::fmt_id(&dev.id), dev.platform)
                    },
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
    if lan_count(st) == 0 {
        card_ret(ui, &pal, Margin::same(16), |ui| {
            ui.strong("尚未发现局域网设备");
            ui.label("请让另一台设备连接同一网络并打开轻舟。自动发现可能需要几秒。");
        });
        ui.add_space(10.0);
    }
    address_card(ui, st);
    ui.add_space(10.0);
    super::home::recent_card(ui, st);
    quick_actions(ui, st);
}

pub(super) fn direct_address(input: &str) -> Option<String> {
    let (host, port) = qzoj_proto::endpoint::parse(input, Some(crate::net::DATA_PORT))?;
    Some(format!("{host}:{port}"))
}

fn address_card(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let mut target = None;
    card_ret(ui, &pal, Margin::same(16), |ui| {
        ui.strong("按地址直连");
        ui.label(format!("输入对方的 IP 或计算机名。默认端口为 {}。", crate::net::DATA_PORT));
        let connect = ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x - 68.0).max(1.0);
            let id = egui::Id::new("lan-address");
            let had_focus = ui.memory(|memory| memory.has_focus(id));
            let field = ui.add(egui::TextEdit::singleline(&mut st.lan_address)
                .id(id)
                .hint_text("例如 192.168.1.20")
                .desired_width(width));
            if field.changed() { st.lan_address_error = false; }
            let clicked = ui.add_enabled_ui(!st.lan_address.trim().is_empty(), |ui| {
                button(ui, &pal, "连接", BtnKind::Primary, vec2(68.0, 28.0)).clicked()
            }).inner;
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            clicked || ((had_focus || field.lost_focus()) && enter)
        }).inner;
        if connect {
            target = direct_address(&st.lan_address);
            st.lan_address_error = target.is_none();
        }
        if st.lan_address_error {
            ui.label(egui::RichText::new("请输入有效的 IP 或计算机名。IPv6 指定端口时请使用 [地址]:端口。").color(pal.danger));
        }
    });
    if let Some(address) = target {
        super::ask_connect(st, &address, &address);
    }
}

#[cfg(test)]
mod lan_ui_tests {
    use super::*;

    #[test]
    fn lan_address_defaults_and_normalizes_without_signal_config() {
        for (input, address) in [
            (" 192.168.1.20 ", "192.168.1.20:21118"),
            ("desktop", "desktop:21118"),
            ("desktop.local:21188", "desktop.local:21188"),
            ("fd00::1", "[fd00::1]:21118"),
            ("[fd00::1]:21188", "[fd00::1]:21188"),
        ] {
            assert_eq!(direct_address(input).as_deref(), Some(address));
        }
        for input in ["", "123456789", "192.168.1.20:0", "desktop:65536", "https://desktop"] {
            assert_eq!(direct_address(input), None, "{input}");
        }
    }

    #[test]
    fn discovered_device_opens_password_for_its_advertised_address() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut st = State::default();
        let address = "192.168.1.20:21188";
        let name = "会议室电脑";
        st.groups.push(crate::app::DeviceGroup {
            key: "lan",
            name: "局域网设备",
            icon: Icon::Devices,
            collapsed: false,
            items: vec![crate::app::Device {
                id: address.into(), name: name.into(), platform: "Windows".into(),
                online: true, rt: None, tag: Some("局域网"), is_self: false,
            }],
        });
        let frame = |st: &mut State, events| {
            ctx.run(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(620.0, 580.0))),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| nearby(ui, st));
            })
        };
        let screen = frame(&mut st, vec![]);
        let point = screen.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == name => Some(shape.shape.visual_bounding_rect().center()),
            _ => None,
        }).expect("discovered device is visible");
        for pressed in [true, false] {
            let _ = frame(&mut st, vec![egui::Event::PointerMoved(point), egui::Event::PointerButton {
                pos: point, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            }]);
        }
        let dialog = st.dialog.as_ref().expect("device click should open password prompt");
        assert_eq!((&*dialog.id, &*dialog.name), (address, name));
        assert!(st.pending_request.is_none());
    }

    #[test]
    fn lan_address_form_reports_invalid_input_and_opens_password_on_enter() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut st = State::default();
        st.lan_address = "192.168.1.20:0".into();

        fn frame(ctx: &egui::Context, st: &mut State, enter: bool) {
            let mut input = egui::RawInput::default();
            if enter {
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("lan-address")));
                input.events.push(egui::Event::Key {
                    key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| address_card(ui, st));
            });
        }

        frame(&ctx, &mut st, false);
        frame(&ctx, &mut st, true);
        frame(&ctx, &mut st, false);
        assert!(st.lan_address_error);
        assert!(st.dialog.is_none());
        assert!(st.pending_request.is_none());

        st.lan_address = "192.168.1.20".into();
        frame(&ctx, &mut st, true);
        let dialog = st.dialog.as_ref().expect("valid address should open password prompt");
        assert_eq!(dialog.id, "192.168.1.20:21118");
        assert!(!st.lan_address_error);
        assert!(st.pending_request.is_none());
    }
}

fn guide(ui: &mut Ui, st: &mut State) {
    ui.horizontal_wrapped(|ui| {
        if ui.button("如何添加设备").clicked() {
            st.toast("在另一台设备安装轻舟远程，输入对方设备 ID 即可发起连接");
        }
        if ui.small_button("关闭提示").clicked() { st.guide_open = false; }
    });
}

fn quick_actions(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    let gap = 10.0;
    let stacked = w < 480.0;
    let cw = if stacked { w } else { (w - gap * 2.0) / 3.0 };

    let (rect, _) = ui.allocate_exact_size(vec2(w, if stacked { 212.0 } else { 64.0 }), Sense::hover());
    let items = [
        (Icon::Plus, "发起连接", "输入 ID 直接连"),
        (Icon::Lock, "临时协助", "给一个短码即可"),
        (Icon::Transfer, "传文件", "拖进来就能发"),
    ];

    for (i, (icon, title, sub)) in items.iter().enumerate() {
        let offset = if stacked { vec2(0.0, i as f32 * 74.0) } else { vec2(i as f32 * (cw + gap), 0.0) };
        let r = Rect::from_min_size(rect.min + offset, vec2(cw, 64.0));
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
