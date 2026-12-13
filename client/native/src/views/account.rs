//! Windows 账号页。网络和系统凭据操作均在工作线程执行。
use std::sync::mpsc;

use qzoj_proto::profile::{NodeProfile, SelectionPolicy};

use crate::account_client::{
    AccountClient, AccountSession, DeviceList, EmailChallenge, ProfileSave, SyncedProfile,
    TailscaleList, OFFICIAL_ORIGIN,
};
use crate::app::State;
use crate::widgets::{button, card_ret, BtnKind};

enum Request {
    Restore,
    SelectOfficial,
    RequestEmail(String),
    VerifyEmail {
        challenge: EmailChallenge,
        code: String,
    },
    Refresh,
    Logout,
    Tailscale,
    ReadProfile,
    SaveProfile {
        revision: u64,
        profile: NodeProfile,
    },
    Sessions,
    Revoke(String),
}

enum ProfileConfirmation {
    Publish { revision: u64, profile: NodeProfile },
    Restore(NodeProfile),
}
enum Event {
    EmailChallenge(EmailChallenge),
    HasToken(bool),
    OfficialSignIn,
    Devices(DeviceList),
    Tailscale(TailscaleList),
    Profile(Option<SyncedProfile>),
    Sessions(Vec<AccountSession>),
    Revoked(String),
    Notice(&'static str),
    Finished(Result<(), String>),
}

pub struct AccountPanel {
    origin: String,
    restore: bool,
    signed_in: bool,
    refresh_at: Option<std::time::Instant>,
    select_official: bool,
    list: Option<DeviceList>,
    tailscale: Option<TailscaleList>,
    profile: Option<SyncedProfile>,
    profile_confirmation: Option<ProfileConfirmation>,
    sessions: Option<Vec<AccountSession>>,
    notice: &'static str,
    pending: Option<mpsc::Receiver<Event>>,
    logging_out: bool,
    email: String,
    email_challenge: Option<EmailChallenge>,
    email_code: String,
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
            origin: if origin.trim().is_empty() {
                OFFICIAL_ORIGIN.into()
            } else {
                origin
            },
            signed_in: false,
            refresh_at: None,
            select_official: false,
            list: None,
            tailscale: None,
            profile: None,
            profile_confirmation: None,
            sessions: None,
            notice: "",
            pending: None,
            logging_out: false,
            email: String::new(),
            email_challenge: None,
            email_code: String::new(),
            error: String::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_identity(&mut self, owner: &str) {
        self.restore = false;
        self.signed_in = true;
        self.list = Some(DeviceList { account: owner.into(), devices: vec![] });
    }

    pub(crate) fn signed_identity(&self) -> Option<(String, String)> {
        if !self.signed_in || self.logging_out { return None; }
        let owner = self.list.as_ref()?.account.clone();
        (!owner.is_empty()).then(|| (self.origin.trim().to_owned(), owner))
    }

    fn start(&mut self, ctx: &egui::Context, request: Request) {
        if self.pending.is_some() {
            return;
        }
        self.error.clear();
        self.notice = "";
        let origin = self.origin.trim().to_owned();
        let (tx, rx) = mpsc::channel();
        self.logging_out = matches!(request, Request::Logout);
        self.pending = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let emit = |event| {
                let _ = tx.send(event);
                ctx.request_repaint();
            };
            let result = AccountClient::new(&origin).and_then(|client| {
                let save_origin = || {
                    crate::store::write_atomic(
                        &crate::store::data_dir().join("account-origin.txt"),
                        origin.as_bytes(),
                    )
                    .map_err(|e| format!("保存账号服务地址失败：{e}"))
                };
                let result = (|| match request {
                    Request::RequestEmail(email) => {
                        emit(Event::EmailChallenge(client.request_email(&email)?));
                        Ok(())
                    }
                    Request::VerifyEmail { challenge, code } => {
                        save_origin()?;
                        client.verify_email(&challenge, &code)?;
                        emit(Event::HasToken(true));
                        if is_official_origin(&origin) { emit(Event::OfficialSignIn); }
                        emit(Event::Devices(client.refresh_devices()?));
                        Ok(())
                    }
                    Request::Logout => {
                        client.logout()?;
                        emit(Event::HasToken(false));
                        emit(Event::Notice("当前账号会话已撤销"));
                        Ok(())
                    }
                    Request::Tailscale => {
                        emit(Event::Tailscale(client.tailscale_devices()?));
                        Ok(())
                    }
                    Request::ReadProfile => {
                        emit(Event::Profile(None));
                        emit(Event::Profile(Some(client.profile()?)));
                        Ok(())
                    }
                    Request::SaveProfile { revision, profile } => {
                        // A lost response may follow a successful write. Read the revision before retrying.
                        emit(Event::Profile(None));
                        match client.save_profile(revision, &profile)? {
                            ProfileSave::Saved(profile) => {
                                emit(Event::Profile(Some(profile)));
                                emit(Event::Notice("本机节点配置已上传"));
                                Ok(())
                            }
                            ProfileSave::Conflict => match client.profile() {
                                Ok(profile) => {
                                    emit(Event::Profile(Some(profile)));
                                    Err("服务器配置已更新。请查看最新配置后再决定是否覆盖。".into())
                                }
                                Err(error) => {
                                    Err(format!("服务器配置已更新，读取最新配置失败：{error}"))
                                }
                            },
                        }
                    }
                    Request::Sessions => {
                        emit(Event::Sessions(client.sessions()?));
                        Ok(())
                    }
                    Request::Revoke(id) => {
                        client.revoke(&id)?;
                        emit(Event::Revoked(id));
                        emit(Event::Notice("所选账号会话已撤销"));
                        emit(Event::Devices(client.devices()?));
                        Ok(())
                    }
                    Request::Refresh | Request::Restore | Request::SelectOfficial => {
                        let present = client.has_token()?;
                        if present && matches!(request, Request::SelectOfficial) {
                            save_origin()?;
                        }
                        emit(Event::HasToken(present));
                        if present && matches!(request, Request::SelectOfficial) { emit(Event::OfficialSignIn); }
                        if present {
                            emit(Event::Devices(client.refresh_devices()?));
                        }
                        Ok(())
                    }
                })();
                if result.is_err() && matches!(client.has_token(), Ok(false)) {
                    emit(Event::HasToken(false));
                }
                result
            });
            emit(Event::Finished(result));
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.restore) {
            self.start(ctx, Request::Restore);
        } else if self.signed_in && self.pending.is_none()
            && self.refresh_at.is_some_and(|due| std::time::Instant::now() >= due)
        {
            self.refresh_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(6 * 3600));
            self.start(ctx, Request::Refresh);
        }
        while let Some(rx) = self.pending.as_ref() {
            match rx.try_recv() {
                Ok(Event::EmailChallenge(challenge)) => {
                    self.email_challenge = Some(challenge);
                    self.email_code.clear();
                    self.notice = "请查收邮件并输入验证码";
                }
                Ok(Event::HasToken(signed_in)) => {
                    self.signed_in = signed_in;
                    self.refresh_at = signed_in.then(|| std::time::Instant::now() + std::time::Duration::from_secs(6 * 3600));
                    if signed_in {
                        self.email.clear();
                        self.email_challenge = None;
                        self.email_code.clear();
                    } else {
                        self.select_official = false;
                        self.list = None;
                        self.tailscale = None;
                        self.profile = None;
                        self.profile_confirmation = None;
                        self.sessions = None;
                    }
                }
                Ok(Event::OfficialSignIn) => self.select_official = true,
                Ok(Event::Devices(list)) => self.list = Some(list),
                Ok(Event::Tailscale(list)) => self.tailscale = Some(list),
                Ok(Event::Profile(profile)) => self.profile = profile,
                Ok(Event::Sessions(sessions)) => self.sessions = Some(sessions),
                Ok(Event::Revoked(id)) => {
                    if let Some(sessions) = &mut self.sessions {
                        sessions.retain(|session| session.id != id);
                    }
                }
                Ok(Event::Notice(notice)) => self.notice = notice,
                Ok(Event::Finished(result)) => {
                    self.error = result.err().unwrap_or_default();
                    self.pending = None;
                    self.logging_out = false;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = "账号请求意外结束，请重试".into();
                    self.pending = None;
                    self.logging_out = false;
                }
            }
        }
    }

    pub(crate) fn apply_official_selection(&mut self, ctx: &egui::Context, idle: bool) -> bool {
        self.poll(ctx);
        if !idle || !std::mem::take(&mut self.select_official) || !self.signed_in || !is_official_origin(&self.origin) {
            return false;
        }
        match crate::store::select_official_profile() {
            Ok(changed) => {
                self.notice = "已选择官方信令服务器";
                changed
            }
            Err(error) => {
                self.error = format!("官服节点切换失败：{error}");
                false
            }
        }
    }

    fn official_switch_button(&mut self, ui: &mut egui::Ui) {
        if self.signed_in && is_official_origin(&self.origin)
            && ui.add_enabled(self.pending.is_none(), egui::Button::new("切到官方信令")).clicked()
        {
            self.select_official = true;
            ui.ctx().request_repaint();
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
        account.official_switch_button(ui);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if ui.button("管理设备、节点和会话").clicked() {
                super::devices::open_account(st);
            } else if ui
                .add_enabled(
                    st.account.pending.is_none(),
                    egui::Button::new("退出并撤销本机会话"),
                )
                .clicked()
            {
                st.account.start(ui.ctx(), Request::Logout);
            }
        });
    } else {
        login_form(ui, account);
    }
    request_status(ui, &st.account);
}

fn login_form(ui: &mut egui::Ui, account: &mut AccountPanel) {
    ui.label("账号网关");
    ui.horizontal(|ui| {
        let available = account.pending.is_none();
        let official = egui::Button::new("官方 HTTPS");
        let width = (ui.available_width() - 105.0).clamp(60.0, 420.0);
        if ui
            .add_enabled(
                available,
                egui::TextEdit::singleline(&mut account.origin)
                    .desired_width(width)
                    .hint_text("https://remote.example.com"),
            )
            .changed()
        {
            account.email_challenge = None;
            account.email_code.clear();
            account.notice = "";
            account.error.clear();
        }
        if ui
            .add_enabled(available, official)
            .on_hover_text(OFFICIAL_ORIGIN)
            .clicked()
        {
            if !is_official_origin(&account.origin) {
                account.email_challenge = None;
                account.email_code.clear();
            }
            account.origin = OFFICIAL_ORIGIN.into();
            account.start(ui.ctx(), Request::SelectOfficial);
        }
    });
    ui.add_enabled_ui(account.pending.is_none(), |ui| {
        email_login_form(ui, account)
    });
}

fn is_official_origin(origin: &str) -> bool {
    url::Url::parse(origin.trim()).is_ok_and(|url| {
        url.origin().ascii_serialization() == OFFICIAL_ORIGIN && url.path() == "/"
            && url.username().is_empty() && url.password().is_none()
            && url.query().is_none() && url.fragment().is_none()
    })
}

fn email_login_form(ui: &mut egui::Ui, account: &mut AccountPanel) {
    ui.label("使用邮箱登录，授权读取设备、同步节点和管理会话。");
    let width = ui.available_width().min(320.0);
    if ui
        .add(
            egui::TextEdit::singleline(&mut account.email)
                .desired_width(width)
                .hint_text("邮箱地址"),
        )
        .changed()
    {
        account.email_challenge = None;
        account.email_code.clear();
        account.notice = "";
        account.error.clear();
    }
    let send_label = if account.email_challenge.is_some() {
        "重新发送验证码"
    } else {
        "发送邮件验证码"
    };
    if ui
        .add_enabled(
            !account.email.trim().is_empty(),
            egui::Button::new(send_label),
        )
        .clicked()
    {
        account.start(ui.ctx(), Request::RequestEmail(account.email.clone()));
    }
    if let Some(challenge) = account.email_challenge.clone() {
        let remaining = challenge.remaining();
        if remaining.is_zero() {
            ui.label("邮件验证码已过期，请重新发送。");
            return;
        }
        ui.ctx().request_repaint_after(remaining);
        ui.add(
            egui::TextEdit::singleline(&mut account.email_code)
                .password(true)
                .desired_width(width)
                .hint_text("邮件验证码"),
        );
        if ui
            .add_enabled(
                !account.email_code.trim().is_empty(),
                egui::Button::new("验证并登录"),
            )
            .clicked()
        {
            let code = std::mem::take(&mut account.email_code);
            account.start(ui.ctx(), Request::VerifyEmail { challenge, code });
        }
    }
}

fn request_status(ui: &mut egui::Ui, account: &AccountPanel) {
    if account.pending.is_some() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.spinner();
            ui.weak("正在等待账号服务…");
        });
    }
    if !account.error.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, &account.error);
    } else if !account.notice.is_empty() {
        ui.label(account.notice);
    }
}

#[cfg(test)]
mod account_ui_tests {
    use super::*;
    use crate::account_client::Device;

    #[test]
    fn account_identity_survives_device_refresh_but_is_hidden_during_logout() {
        let mut account = AccountPanel::from_origin(OFFICIAL_ORIGIN.into());
        account.fixture_identity("test-user");
        let (_sender, receiver) = mpsc::channel();
        account.pending = Some(receiver);
        assert_eq!(
            account.signed_identity(),
            Some((OFFICIAL_ORIGIN.into(), "test-user".into()))
        );
        account.logging_out = true;
        assert_eq!(account.signed_identity(), None);
    }

    #[test]
    fn official_and_self_hosted_gateways_offer_email_login() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        for origin in [OFFICIAL_ORIGIN, "https://private.example.org"] {
            let mut account = AccountPanel::from_origin(origin.into());
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 400.0));
            let frame = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| login_form(ui, &mut account));
                },
            );
            let visible = |label| {
                frame.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text)
                        if text.galley.job.text == label
                            && screen.contains_rect(shape.shape.visual_bounding_rect()))
                })
            };
            assert!(visible("官方 HTTPS"));
            assert!(visible("发送邮件验证码"));
            assert!(!visible("浏览器登录（兼容）"));
        }
    }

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

fn show_profile(ui: &mut egui::Ui, profile: &NodeProfile) {
    ui.strong(&profile.name);
    ui.label(format!("信令：{}", profile.signals.join("、")));
    if !profile.relays.is_empty() {
        ui.label(format!("中继：{}", profile.relays.join("、")));
    }
    if !profile.sunshine_hosts.is_empty() {
        ui.label(format!(
            "Sunshine 候选地址：{}",
            profile.sunshine_hosts.join("、")
        ));
    }
    let policy = match &profile.policy {
        SelectionPolicy::Automatic => "自动".into(),
        SelectionPolicy::Ordered => "按顺序".into(),
        SelectionPolicy::LockedSignal { address } => format!("锁定信令 {address}"),
        SelectionPolicy::ForcedRelay { address } => format!("强制中继 {address}"),
    };
    ui.label(format!("选路：{policy}"));
}

fn profile_sync(ui: &mut egui::Ui, account: &mut AccountPanel) -> Option<NodeProfile> {
    ui.strong("节点配置同步");
    ui.label("同步当前节点配置、地址顺序和选路策略。远控密码、授权凭据和设备权限仍由各端管理。");
    let mut action = None;
    let mut restore = None;
    ui.add_enabled_ui(account.pending.is_none(), |ui| {
        if let Some(cloud) = &account.profile {
            if let Some(profile) = &cloud.profile {
                ui.collapsing(
                    format!("服务器配置 · 版本 {}", cloud.revision),
                    |ui| {
                        show_profile(ui, profile);
                    },
                );
            } else {
                ui.weak("服务器暂无节点配置");
            }
        }
        if let Some(confirmation) = &account.profile_confirmation {
            match confirmation {
                ProfileConfirmation::Publish { revision, profile } => {
                    ui.label(if *revision == 0 {
                        "将以下本机配置保存到账号服务。"
                    } else {
                        "将以下本机配置覆盖服务器配置。"
                    });
                    show_profile(ui, profile);
                    if ui.button("确认上传本机配置").clicked() {
                        action = Some(Request::SaveProfile {
                            revision: *revision,
                            profile: profile.clone(),
                        });
                    }
                }
                ProfileConfirmation::Restore(profile) => {
                    ui.label("将激活下列配置，覆盖本机同名配置，并重新连接信令。");
                    show_profile(ui, profile);
                    if ui.button("确认恢复并应用").clicked() {
                        restore = Some(profile.clone());
                    }
                }
            }
            if action.is_some() || restore.is_some() || ui.small_button("取消").clicked() {
                account.profile_confirmation = None;
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                if ui.button("读取服务器配置").clicked() {
                    action = Some(Request::ReadProfile);
                }
                if let Some(cloud) = &account.profile {
                    if ui.button("上传本机配置…").clicked() {
                        match crate::store::load_active_profile() {
                            Ok(profile) => {
                                account.error.clear();
                                account.notice = "";
                                account.profile_confirmation = Some(ProfileConfirmation::Publish {
                                    revision: cloud.revision,
                                    profile,
                                });
                            }
                            Err(error) => account.error = error,
                        }
                    }
                    if let Some(profile) = &cloud.profile {
                        if ui.button("恢复服务器配置…").clicked() {
                            account.error.clear();
                            account.notice = "";
                            account.profile_confirmation =
                                Some(ProfileConfirmation::Restore(profile.clone()));
                        }
                    }
                }
            });
        }
    });
    if let Some(request) = action {
        account.start(ui.ctx(), request);
    }
    restore
}

fn session_duration(seconds: i64) -> String {
    if seconds >= 3600 {
        format!("{} 小时", seconds / 3600)
    } else if seconds >= 60 {
        format!("{} 分钟", seconds / 60)
    } else {
        format!("{seconds} 秒")
    }
}

fn account_sessions(ui: &mut egui::Ui, account: &mut AccountPanel) {
    ui.strong("账号登录会话");
    let mut action = None;
    ui.add_enabled_ui(account.pending.is_none(), |ui| {
        if ui.button("刷新会话列表").clicked() {
            action = Some(Request::Sessions);
        }
        let Some(sessions) = &account.sessions else {
            return;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        for session in sessions {
            ui.push_id(&session.id, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if session.current {
                        ui.strong("本机会话");
                    } else {
                        ui.label("其他会话");
                        ui.monospace(&session.id);
                    }
                    let scope = if session
                        .scope
                        .split_whitespace()
                        .any(|s| s == "profiles:sync")
                    {
                        "读取设备、同步节点、管理会话"
                    } else {
                        "读取设备"
                    };
                    ui.weak(scope);
                    let age = session_duration(now.saturating_sub(session.created_at).max(0));
                    let remaining = session_duration(session.expires_at.saturating_sub(now).max(0));
                    ui.weak(format!("创建于 {age}前 · {remaining}后到期"));
                    let label = if session.current {
                        "退出并撤销本机会话"
                    } else {
                        "撤销"
                    };
                    if ui.button(label).clicked() {
                        action = Some(if session.current {
                            Request::Logout
                        } else {
                            Request::Revoke(session.id.clone())
                        });
                    }
                });
            });
        }
    });
    if let Some(request) = action {
        account.start(ui.ctx(), request);
    }
}

pub fn devices(ui: &mut egui::Ui, st: &mut State) {
    let pal = st.pal();
    let account = &mut st.account;
    account.poll(ui.ctx());
    let mut target = None;
    card_ret(ui, &pal, egui::Margin::same(16), |ui| {
        ui.label(
            egui::RichText::new("轻舟账号设备")
                .size(17.0)
                .strong()
                .color(pal.text),
        );
        if account.signed_in {
            account.official_switch_button(ui);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.label(account.status());
                ui.add_enabled_ui(account.pending.is_none(), |ui| {
                    if ui.button("刷新设备").clicked() {
                        account.start(ui.ctx(), Request::Refresh);
                    }
                    if ui.button("退出并撤销本机会话").clicked() {
                        account.start(ui.ctx(), Request::Logout);
                    }
                });
            });
            if let Some(list) = &account.list {
                if list.devices.is_empty() {
                    ui.strong("此账号暂无设备。");
                    ui.label("请在其他设备登录同一账号，或刷新列表重试。需要核对时可复制本机设备 ID。");
                    if ui.button("复制本机设备 ID").clicked() {
                        ui.ctx().copy_text(st.id.clone());
                        account.notice = "已复制本机设备 ID";
                    }
                }
                for d in &list.devices {
                    egui::Frame::new()
                        .fill(pal.bg_subtle)
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.strong(&d.name);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.weak(&d.id);
                                if !d.platform.is_empty() {
                                    ui.weak(&d.platform);
                                }
                                ui.colored_label(
                                    if d.online {
                                        pal.success
                                    } else {
                                        pal.text_secondary
                                    },
                                    if d.online {
                                        "在线"
                                    } else if d.last_seen > 0 {
                                        "离线"
                                    } else {
                                        "此网关尚无信令记录"
                                    },
                                );
                                if d.id == st.id {
                                    ui.small("本机");
                                } else if ui
                                    .add_enabled(d.online, egui::Button::new("连接"))
                                    .clicked()
                                {
                                    target = Some((d.id.clone(), d.name.clone()));
                                }
                            });
                        });
                }
            }
        } else {
            ui.label(
                egui::RichText::new("登录后可查看此账号的设备。").color(pal.text_secondary),
            );
            ui.add_space(6.0);
            login_form(ui, account);
        }
    });

    if account.signed_in {
        ui.add_space(12.0);
        let restored = card_ret(ui, &pal, egui::Margin::same(16), |ui| {
            profile_sync(ui, account)
        });
        if let Some(profile) = restored {
            match crate::store::activate_profile(&profile) {
                Ok(()) => {
                    st.services.reconnect = true;
                    account.notice = "服务器节点配置已应用";
                }
                Err(error) => account.error = error,
            }
        }
        ui.add_space(12.0);
        card_ret(ui, &pal, egui::Margin::same(16), |ui| {
            account_sessions(ui, account)
        });
    }
    request_status(ui, account);

    ui.add_space(12.0);
    card_ret(ui, &pal, egui::Margin::same(16), |ui| {
        ui.label(
            egui::RichText::new("第三方设备入口")
                .size(17.0)
                .strong()
                .color(pal.text),
        );
        ui.strong("Osmium");
        ui.label("在 Osmium 网页登录，账号设备在该网页查看。");
        ui.hyperlink_to("打开 Osmium 账号页", "https://web.osmiumremote.org/");
        ui.strong("CrossDesk");
        ui.label("在设置的「服务器与第三方服务」打开 CrossDesk 节点，使用设备 ID 和密码配对。");
        ui.strong("Tailscale");
        ui.label("管理员可将 tailnet 设备分配给你的轻舟账号，供只读查看。");
        ui.hyperlink_to(
            "打开 Tailscale 设备页",
            "https://login.tailscale.com/admin/machines",
        );
        if account.signed_in {
            ui.add_space(6.0);
            ui.separator();
            ui.label("管理员配置的 Tailscale 只读目录");
            if ui
                .add_enabled_ui(account.pending.is_none(), |ui| {
                    button(
                        ui,
                        &pal,
                        "读取 Tailscale 设备",
                        BtnKind::Ghost,
                        egui::vec2(145.0, 30.0),
                    )
                    .clicked()
                })
                .inner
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
        }
    });
    if let Some((id, name)) = target {
        super::ask_connect(st, &id, &name);
    }
}
