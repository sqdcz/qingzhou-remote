//! Windows 账号页。网络和系统凭据操作均在工作线程执行。
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

use crate::account_client::{AccountClient, DeviceList, TailscaleList};
use crate::app::State;
use crate::widgets::{button, card_ret, BtnKind};

enum Request {
    Restore,
    Login,
    Refresh,
    Logout,
    Tailscale,
}
enum Event {
    Code(String, String),
    HasToken(bool),
    Devices(DeviceList),
    Tailscale(TailscaleList),
    Finished(Result<(), String>),
}

pub struct AccountPanel {
    origin: String,
    restore: bool,
    signed_in: bool,
    list: Option<DeviceList>,
    tailscale: Option<TailscaleList>,
    pending: Option<mpsc::Receiver<Event>>,
    cancel: Arc<AtomicBool>,
    code: Option<(String, String)>,
    error: String,
}

impl Default for AccountPanel {
    fn default() -> Self {
        let origin = std::fs::read_to_string(crate::store::data_dir().join("account-origin.txt"))
            .unwrap_or_default();
        Self::from_origin(origin)
    }
}

impl AccountPanel {
    pub(crate) fn from_origin(origin: String) -> Self {
        Self {
            restore: !origin.is_empty(),
            origin,
            signed_in: false,
            list: None,
            tailscale: None,
            pending: None,
            cancel: Default::default(),
            code: None,
            error: String::new(),
        }
    }

    fn start(&mut self, ctx: &egui::Context, request: Request) {
        if self.pending.is_some() {
            return;
        }
        self.error.clear();
        let origin = self.origin.trim().to_owned();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let emit = |event| {
                let _ = tx.send(event);
                ctx.request_repaint();
            };
            let result = (|| {
                let client = AccountClient::new(&origin)?;
                match request {
                    Request::Login => {
                        crate::store::write_atomic(
                            &crate::store::data_dir().join("account-origin.txt"),
                            origin.as_bytes(),
                        )
                        .map_err(|e| format!("保存账号服务地址失败：{e}"))?;
                        let challenge = client.start()?;
                        emit(Event::Code(
                            challenge.user_code.clone(),
                            challenge.verification_url.clone(),
                        ));
                        client.wait(&challenge, &cancel)?;
                    }
                    Request::Logout => {
                        let result = client.logout();
                        emit(Event::HasToken(client.has_token()?));
                        return result;
                    }
                    Request::Tailscale => {
                        let devices = client.tailscale_devices();
                        if devices.is_err() {
                            emit(Event::HasToken(client.has_token()?));
                        }
                        emit(Event::Tailscale(devices?));
                        return Ok(());
                    }
                    Request::Refresh | Request::Restore => {}
                }
                let present = client.has_token()?;
                emit(Event::HasToken(present));
                if present {
                    let devices = client.devices();
                    if devices.is_err() {
                        emit(Event::HasToken(client.has_token()?));
                    }
                    emit(Event::Devices(devices?));
                }
                Ok(())
            })();
            emit(Event::Finished(result));
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.restore) {
            self.start(ctx, Request::Restore);
        }
        while let Some(rx) = self.pending.as_ref() {
            match rx.try_recv() {
                Ok(Event::Code(code, url)) => self.code = Some((code, url)),
                Ok(Event::HasToken(signed_in)) => {
                    self.signed_in = signed_in;
                    if !signed_in {
                        self.list = None;
                        self.tailscale = None;
                    }
                }
                Ok(Event::Devices(list)) => self.list = Some(list),
                Ok(Event::Tailscale(list)) => self.tailscale = Some(list),
                Ok(Event::Finished(result)) => {
                    self.error = result.err().unwrap_or_default();
                    self.code = None;
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = "账号请求意外结束，请重试".into();
                    self.pending = None;
                    self.code = None;
                }
            }
        }
    }

    fn status(&self) -> &str {
        if let Some(list) = &self.list {
            &list.account
        } else if self.signed_in {
            "已登录"
        } else {
            "未登录"
        }
    }
}

pub(super) fn workspace_status(ctx: &egui::Context, st: &mut State) -> String {
    let account = &mut st.account;
    account.poll(ctx);
    if let Some(list) = &account.list {
        format!("{} 台已授权设备", list.devices.len())
    } else if account.pending.is_some() {
        "正在读取账号状态".into()
    } else if account.signed_in {
        "查看已授权设备".into()
    } else {
        "登录并查看授权设备".into()
    }
}

pub fn settings(ui: &mut egui::Ui, st: &mut State) {
    let pal = st.pal();
    let account = &mut st.account;
    account.poll(ui.ctx());
    ui.label(egui::RichText::new("轻舟账号").strong().color(pal.text));
    if account.signed_in {
        ui.label(account.status());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if ui.button("查看账号设备").clicked() {
                super::devices::open_account(st);
            } else if ui.add_enabled(st.account.pending.is_none(), egui::Button::new("退出登录")).clicked() {
                st.account.start(ui.ctx(), Request::Logout);
            }
        });
    } else {
        login_form(ui, account);
    }
    request_status(ui, &st.account);
}

fn login_form(ui: &mut egui::Ui, account: &mut AccountPanel) {
    ui.label("输入管理员提供的账号服务地址，再在浏览器中确认授权。");
    ui.label("账号服务地址");
    ui.add_enabled(
        account.pending.is_none(),
        egui::TextEdit::singleline(&mut account.origin)
            .desired_width(ui.available_width().min(420.0))
            .hint_text("https://remote.example.com"),
    );
    if let Some((code, url)) = &account.code {
        ui.label("在授权页中核对并输入以下授权码。");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.monospace(code);
            if ui.button("复制授权码").clicked() {
                ui.ctx().copy_text(code.clone());
            }
            ui.hyperlink_to("打开授权页", url);
            if ui.button("取消登录").clicked() {
                account.cancel.store(true, Ordering::Release);
            }
        });
    } else if ui.add_enabled(
        account.pending.is_none() && !account.origin.trim().is_empty(),
        egui::Button::new("登录轻舟账号"),
    ).clicked() {
        account.start(ui.ctx(), Request::Login);
    }
}

fn request_status(ui: &mut egui::Ui, account: &AccountPanel) {
    if account.pending.is_some() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.spinner();
            ui.weak(if account.code.is_some() { "正在等待浏览器授权…" } else { "正在等待账号服务…" });
        });
    }
    if !account.error.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, &account.error);
    }
}

#[cfg(test)]
mod account_ui_tests {
    use super::*;
    use crate::account_client::Device;

    #[test]
    fn account_device_click_uses_existing_password_dialog() {
        for width in [360.0, 720.0] {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            let mut st = State::default();
            st.account.restore = false;
            st.account.signed_in = true;
            st.account.list = Some(DeviceList {
                account: "test-user".into(),
                devices: vec![Device {
                    id: "987654321".into(),
                    name: "测试电脑".into(),
                    platform: "Windows".into(),
                    online: true,
                    last_seen: 0,
                }],
            });
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0));
            let mut frame = |events| {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| devices(ui, &mut st));
                    },
                )
            };
            let out = frame(vec![]);
            let pos = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t)
                        if t.galley.job.text == "连接"
                            && screen.contains_rect(s.shape.visual_bounding_rect()) =>
                    {
                        Some(s.shape.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("连接按钮应完整可见");
            for pressed in [true, false] {
                let _ = frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            assert_eq!(
                st.dialog.as_ref().map(|d| (d.id.as_str(), d.name.as_str())),
                Some(("987654321", "测试电脑"))
            );
        }
    }
}

pub fn devices(ui: &mut egui::Ui, st: &mut State) {
    let pal = st.pal();
    let account = &mut st.account;
    account.poll(ui.ctx());
    let mut target = None;
    card_ret(ui, &pal, egui::Margin::same(16), |ui| {
        ui.label(egui::RichText::new("轻舟账号设备").size(17.0).strong().color(pal.text));
        if account.signed_in {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.label(account.status());
                ui.add_enabled_ui(account.pending.is_none(), |ui| {
                    if ui.button("刷新设备").clicked() {
                        account.start(ui.ctx(), Request::Refresh);
                    }
                    if ui.button("退出登录").clicked() {
                        account.start(ui.ctx(), Request::Logout);
                    }
                });
            });
            if let Some(list) = &account.list {
                if list.devices.is_empty() {
                    ui.strong("此账号暂无设备");
                    ui.label("请管理员将设备绑定到此账号，完成后点击刷新设备。");
                }
                for d in &list.devices {
                    egui::Frame::new().fill(pal.bg_subtle).corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.strong(&d.name);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.weak(format!("{} · {}", d.id, d.platform));
                                ui.colored_label(if d.online { pal.success } else { pal.text_secondary }, if d.online { "在线" } else { "离线" });
                                if d.id == st.id {
                                    ui.small("本机");
                                } else if ui.add_enabled(d.online, egui::Button::new("连接")).clicked() {
                                    target = Some((d.id.clone(), d.name.clone()));
                                }
                            });
                        });
                }
            }
        } else {
            ui.label(egui::RichText::new("登录后可查看管理员分配给你的设备。").color(pal.text_secondary));
            ui.add_space(6.0);
            login_form(ui, account);
        }
        request_status(ui, account);
    });

    ui.add_space(12.0);
    card_ret(ui, &pal, egui::Margin::same(16), |ui| {
        ui.label(egui::RichText::new("第三方设备入口").size(17.0).strong().color(pal.text));
        ui.label(egui::RichText::new("在服务商页面登录后查看各自的设备。").color(pal.text_secondary));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.hyperlink_to("打开 Osmium 账号页", "https://web.osmiumremote.org/");
            ui.hyperlink_to("打开 Tailscale 设备页", "https://login.tailscale.com/admin/machines");
        });
        if account.signed_in {
            ui.add_space(6.0);
            ui.separator();
            ui.label("管理员配置的 Tailscale 只读目录");
            if ui.add_enabled_ui(account.pending.is_none(), |ui| {
                button(ui, &pal, "读取 Tailscale 设备", BtnKind::Ghost, egui::vec2(145.0, 30.0)).clicked()
            }).inner {
                account.start(ui.ctx(), Request::Tailscale);
            }
            if let Some(list) = &account.tailscale {
                if !list.configured {
                    ui.weak("管理员尚未配置只读来源");
                } else if list.devices.is_empty() {
                    ui.weak("暂无 Tailscale 设备");
                }
                for device in &list.devices {
                    ui.label(format!("{} · {}", device.name, device.os));
                    ui.monospace(device.addresses.join("、"));
                }
            }
        }
    });
    if let Some((id, name)) = target {
        super::ask_connect(st, &id, &name);
    }
}
