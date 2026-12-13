//! 连接前的密码确认框。

use egui::{vec2, RichText};

use crate::app::State;
use crate::widgets::{button, BtnKind};

pub fn show(ctx: &egui::Context, st: &mut State) {
    let pal = st.pal();
    let Some(dialog) = st.dialog.as_mut() else { return };
    let direct = qzoj_proto::endpoint::parse(&dialog.id, None).is_some();
    let busy = st.host_wait.is_some();
    let password_id = egui::Id::new("dlg-pwd-input");
    let focus_password = std::mem::take(&mut dialog.focus_password);
    let had_password_focus = !focus_password && ctx.memory(|memory| memory.has_focus(password_id));
    let mut connect = false;
    let mut cancel = false;

    let response = egui::Modal::new(egui::Id::new("connect-password")).show(ctx, |ui| {
        ui.set_width((ctx.screen_rect().width() - 48.0).clamp(1.0, 360.0));
        ui.heading(if direct { "地址直连" } else { "输入密码以连接" });
        if dialog.name != dialog.id {
            ui.strong(&dialog.name);
        }
        let target = if dialog.id.bytes().all(|byte| byte.is_ascii_digit()) {
            crate::widgets::fmt_id(&dialog.id)
        } else {
            dialog.id.clone()
        };
        ui.label(RichText::new(target).color(pal.text_secondary));
        if direct {
            ui.label("请使用一次性密码或协助码。若对方仅用固定密码，请对方在首页开启“本次局域网协助”并批准连接。");
        } else {
            ui.label("旧信令以明文传输连接密码。固定密码仅适合由双方信任的私有节点及网络，其他情况请用一次性密码或协助短码。");
        }
        ui.add_space(6.0);
        let password = ui.add(egui::TextEdit::singleline(&mut dialog.pwd)
            .id(password_id)
            .password(true)
            .hint_text(if direct { "一次性密码或协助短码" } else { "连接密码" })
            .desired_width(f32::INFINITY));
        if focus_password {
            password.request_focus();
        }
        if password.changed() {
            dialog.error = false;
        }
        if dialog.error {
            let error = if direct { "请输入 8 位一次性密码或带连字符的协助短码" } else { "请输入密码" };
            ui.label(RichText::new(error).color(pal.danger));
        }
        if busy {
            ui.label(RichText::new("本机正在等待对方接入，请先结束当前请求。").color(pal.warning));
        }
        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
        connect = !busy && had_password_focus && enter;
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            cancel = button(ui, &pal, "取消", BtnKind::Ghost, vec2(84.0, 30.0)).clicked();
            ui.add_enabled_ui(!busy, |ui| {
                connect |= button(ui, &pal, "连接", BtnKind::Primary, vec2(84.0, 30.0)).clicked();
            });
        });
    });

    if cancel || response.should_close() {
        st.dialog = None;
    } else if connect {
        if dialog.pwd.trim().is_empty() || (direct && crate::net_task::lan_code(&dialog.pwd).is_none()) {
            dialog.error = true;
            ctx.memory_mut(|memory| memory.request_focus(password_id));
        } else if let Some(dialog) = st.dialog.take() {
            st.pending_request = Some((dialog.id, dialog.name, dialog.pwd));
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod lan_ui_tests {
    use super::*;

    fn frame(ctx: &egui::Context, st: &mut State, events: Vec<egui::Event>) {
        let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add(egui::TextEdit::singleline(&mut st.lan_address).id(egui::Id::new("lan-address")));
            });
            show(ctx, st);
        });
    }

    fn enter() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn lan_password_takes_focus_from_address_and_requires_input() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut st = State::default();
        let address = "192.168.1.20:21118";
        frame(&ctx, &mut st, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("lan-address")));
        crate::views::ask_connect(&mut st, address, "电脑");
        frame(&ctx, &mut st, vec![enter()]);
        assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("dlg-pwd-input"))));
        assert!(!st.dialog.as_ref().unwrap().error);
        assert!(st.pending_request.is_none());

        frame(&ctx, &mut st, vec![enter()]);
        assert!(st.dialog.as_ref().unwrap().error);
        assert!(st.pending_request.is_none());

        frame(&ctx, &mut st, vec![egui::Event::Text("abcd-2345".into()), enter()]);
        assert!(st.dialog.is_none());
        assert_eq!(st.pending_request, Some((address.into(), "电脑".into(), "abcd-2345".into())));
    }
}
