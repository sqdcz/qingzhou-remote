//! Windows 账号页。网络和系统凭据操作均在工作线程执行。
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

use crate::account_client::{AccountClient, DeviceList, TailscaleList};
use crate::app::{State, View};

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

pub fn summary(ui: &mut egui::Ui, st: &mut State) {
    st.account.poll(ui.ctx());
    if ui.link(format!("账号 · {}", st.account.status())).clicked() {
        st.view = View::Settings;
    }
}

pub fn settings(ui: &mut egui::Ui, st: &mut State) {
    let account = &mut st.account;
    account.poll(ui.ctx());
    ui.label(format!("轻舟账号 · {}", account.status()));
    ui.label("账号服务地址");
    ui.add_enabled(
        account.pending.is_none() && !account.signed_in,
        egui::TextEdit::singleline(&mut account.origin)
            .desired_width(ui.available_width())
            .hint_text("https://example.com"),
    );
    if let Some((code, url)) = &account.code {
        ui.label("在浏览器中输入此授权码，以读取账号设备。");
        ui.horizontal_wrapped(|ui| {
            ui.monospace(code);
            if ui.button("复制授权码").clicked() {
                ui.ctx().copy_text(code.clone());
            }
            ui.hyperlink_to("打开授权页", url);
            if ui.button("取消登录").clicked() {
                account.cancel.store(true, Ordering::Release);
            }
        });
    }
    if account.pending.is_some() {
        ui.weak("正在等待账号服务…");
    }
    if !account.error.is_empty() {
        ui.label(&account.error);
    }
    ui.add_enabled_ui(account.pending.is_none(), |ui| {
        ui.horizontal_wrapped(|ui| {
            if account.signed_in {
                if ui.button("查看账号设备").clicked() {
                    st.view = View::Devices;
                }
                if ui.button("退出登录").clicked() {
                    account.start(ui.ctx(), Request::Logout);
                }
            } else if ui
                .add_enabled(
                    !account.origin.trim().is_empty(),
                    egui::Button::new("登录轻舟账号"),
                )
                .clicked()
            {
                account.start(ui.ctx(), Request::Login);
            }
        });
    });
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
    let account = &mut st.account;
    account.poll(ui.ctx());
    let mut target = None;
    ui.strong("账号设备");
    if account.signed_in {
        ui.horizontal_wrapped(|ui| {
            ui.label(account.status());
            if ui
                .add_enabled(account.pending.is_none(), egui::Button::new("刷新设备"))
                .clicked()
            {
                account.start(ui.ctx(), Request::Refresh);
            }
        });
        if let Some(list) = &account.list {
            if list.devices.is_empty() {
                ui.weak("账号下暂无设备");
            }
            for d in &list.devices {
                ui.group(|ui| {
                    ui.strong(&d.name);
                    ui.label(format!(
                        "{} · {} · {}",
                        d.id,
                        d.platform,
                        if d.online { "在线" } else { "离线" }
                    ));
                    if d.id == st.id {
                        ui.small("本机");
                    } else if ui
                        .add_enabled(d.online, egui::Button::new("连接"))
                        .clicked()
                    {
                        target = Some((d.id.clone(), d.name.clone()));
                    }
                });
            }
        }
        ui.collapsing("Tailscale 管理员配置的只读设备", |ui| {
            if ui
                .add_enabled(
                    account.pending.is_none(),
                    egui::Button::new("读取 Tailscale 设备"),
                )
                .clicked()
            {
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
        });
    } else if ui.link("前往设置登录轻舟账号").clicked() {
        st.view = View::Settings;
    }
    if account.pending.is_some() {
        ui.weak("正在等待账号服务…");
    }
    if !account.error.is_empty() {
        ui.label(&account.error);
    }
    ui.collapsing("服务商账号页", |ui| {
        ui.weak("用系统浏览器登录，在服务商页面查看该账号的设备。");
        ui.horizontal_wrapped(|ui| {
            ui.hyperlink_to("Osmium 账号页", "https://web.osmiumremote.org/");
            ui.hyperlink_to("Tailscale 设备页", "https://login.tailscale.com/admin/machines");
        });
    });
    if let Some((id, name)) = target {
        super::ask_connect(st, &id, &name);
    }
    ui.separator();
}
