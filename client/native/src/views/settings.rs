//! 本机设置与关于页。

#[cfg(windows)]
pub(crate) mod sunshine;

use egui::{pos2, vec2, Align, Align2, Layout, Margin, Rect, Sense, Stroke, Ui};

use crate::app::State;
use crate::theme::{self, Palette, Theme};
use crate::views::page_head;
use crate::widgets::{self, button, card_ret, segmented, slider, switch, text, BtnKind};

const WEBSITE: &str = "https://xn--eprp19h.xn--0iv.gay/";
pub(crate) const UPDATES_URL: &str = concat!(
    "https://xn--eprp19h.xn--0iv.gay/?installed=",
    env!("CARGO_PKG_VERSION"),
    "#updates"
);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Group {
    #[default]
    Security,
    #[cfg(windows)]
    Account,
    Connection,
    Streaming,
    General,
}

fn open_group(ui: &Ui, st: &mut State, group: Group) {
    ui.data_mut(|data| data.insert_temp(egui::Id::new("settings-request"), group));
    st.view = crate::app::View::Settings;
    ui.ctx().request_repaint();
}

pub(super) fn open_connection(ui: &Ui, st: &mut State) {
    open_group(ui, st, Group::Connection);
}

pub(super) fn open_fixed_password(ui: &Ui, st: &mut State) {
    open_group(ui, st, Group::Security);
}

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let about_id = ui.make_persistent_id("settings-about");
    let group_id = ui.make_persistent_id("settings-group");
    let request = ui.data_mut(|data| data.remove_temp::<Group>(egui::Id::new("settings-request")));
    let mut group = request.or_else(|| ui.data(|data| data.get_temp::<Group>(group_id)))
        .unwrap_or_default();
    if request.is_some() {
        ui.data_mut(|data| data.insert_temp(about_id, false));
        ui.scroll_to_cursor(Some(Align::TOP));
    }
    if ui.data(|data| data.get_temp::<bool>(about_id).unwrap_or_default()) {
        if about(ui, &pal) {
            ui.data_mut(|data| data.insert_temp(about_id, false));
            ui.ctx().request_repaint();
        }
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.heading("设置");
        if button(ui, &pal, "关于轻舟远程", BtnKind::Ghost, vec2(124.0, 32.0)).clicked() {
            ui.data_mut(|data| data.insert_temp(about_id, true));
            ui.ctx().request_repaint();
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (key, title) in [
            (Group::Security, "安全"),
            #[cfg(windows)]
            (Group::Account, "账号"),
            (Group::Connection, "连接"),
            (Group::Streaming, "串流"),
            (Group::General, "通用"),
        ] {
            ui.selectable_value(&mut group, key, title);
        }
    });
    ui.data_mut(|data| data.insert_temp(group_id, group));
    ui.add_space(8.0);
    match group {
        Group::Security => {
            fixed_password_card(ui, st, request == Some(Group::Security));
            section_title(ui, &pal, "客户端安全");
            security(ui, st);
        }
        #[cfg(windows)]
        Group::Account => {
            card_ret(ui, &pal, Margin::same(16), |ui| super::account::settings(ui, st));
        }
        Group::Connection => connection(ui, st),
        Group::Streaming => {
            #[cfg(windows)]
            streaming(ui, st);
            section_title(ui, &pal, "画面与流畅度");
            picture(ui, st);
        }
        Group::General => {
            section_title(ui, &pal, "启动");
            startup(ui, st);
            section_title(ui, &pal, "外观");
            appearance(ui, st);
        }
    }
}

fn connection(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    crate::profile_ui::show(ui, st, false);
    super::services::show(ui, st);
    ui.collapsing("连接诊断", |ui| {
        if button(ui, &pal, "读取当前诊断", BtnKind::Ghost, vec2(114.0, 32.0)).clicked() {
            st.route_report_requested = true;
        }
        if !st.route_report.is_empty() {
            ui.monospace(&st.route_report);
            if button(ui, &pal, "复制诊断", BtnKind::Ghost, vec2(86.0, 32.0)).clicked() {
                ui.ctx().copy_text(st.route_report.clone());
            }
        }
    });
    ui.add_space(14.0);

    section_title(ui, &pal, "端口转发");
    forward_group(ui, st);
    ui.add_space(14.0);
}

#[cfg(windows)]
pub(super) fn streaming_home(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    ui.horizontal_wrapped(|ui| {
        for (role, title) in ["地址直连", "本机共享设置"].iter().enumerate() {
            if button(ui, &pal, title, BtnKind::Ghost, vec2(132.0, 32.0)).clicked() {
                ui.data_mut(|d| d.insert_temp(egui::Id::new("streaming-home-role"), role));
                open_group(ui, st, Group::Streaming);
            }
        }
    });
}

#[cfg(windows)]
fn streaming(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let id = egui::Id::new("streaming-home-role");
    let mut role = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(0);
    let width = ((ui.available_width() - 4.0) / 2.0).clamp(1.0, 154.0);
    if widgets::segmented_w(ui, &pal, &["连接电脑", "共享本机"], &mut role, width) {
        ui.data_mut(|d| d.insert_temp(id, role));
    }
    ui.add_space(8.0);
    if role == 1 {
        sunshine::show(ui, &pal);
    } else {
        let (hosts, mode) = st.profiles.streaming();
        card_ret(ui, &pal, Margin::same(14), |ui| {
            crate::moonlight::settings(ui, hosts, mode, st.video_settings, &mut st.player);
        });
    }
}

fn about(ui: &mut Ui, pal: &Palette) -> bool {
    let back = button(ui, pal, "返回设置", BtnKind::Ghost, vec2(92.0, 32.0)).clicked();
    ui.add_space(8.0);
    page_head(ui, pal, "关于轻舟远程", &format!("当前版本 {}", env!("CARGO_PKG_VERSION")));
    ui.small("串流组件：Sunshine 与 Moonlight。许可与源码说明随安装包提供。");
    card_ret(ui, pal, Margin::same(16), |ui| {
        ui.horizontal_wrapped(|ui| {
            #[cfg(windows)]
            crate::update::show(ui, pal);
            #[cfg(not(windows))]
            link_button(ui, pal, "检查软件更新", UPDATES_URL, BtnKind::Primary, 114.0);
            #[cfg(windows)]
            link_button(ui, pal, "官网更新页", UPDATES_URL, BtnKind::Ghost, 104.0);
            link_button(ui, pal, "访问官网", WEBSITE, BtnKind::Ghost, 90.0);
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            link_button(ui, pal, "GitHub 仓库", "https://github.com/sqdcz/qingzhou-remote", BtnKind::Ghost, 108.0);
            link_button(ui, pal, "哔哩哔哩", "https://space.bilibili.com/1219488529", BtnKind::Ghost, 90.0);
        });
    });
    back
}

fn link_button(ui: &mut Ui, pal: &Palette, label: &str, url: impl Into<String>, kind: BtnKind, width: f32) {
    if button(ui, pal, label, kind, vec2(width, 32.0)).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url.into()));
    }
}

fn section_title(ui: &mut Ui, pal: &Palette, s: &str) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    text(
        ui.painter(),
        pos2(rect.left() + 2.0, rect.center().y),
        Align2::LEFT_CENTER,
        s,
        theme::FONT_SMALL,
        pal.text_tertiary,
    );
    ui.add_space(4.0);
}

/// 一行设置项：左标题+说明，右控件。返回这一行的高度。
fn row(ui: &mut Ui, pal: &Palette, title: &str, desc: &str, right: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    if w < 460.0 {
        ui.label(egui::RichText::new(title).strong().color(pal.text));
        if !desc.is_empty() { ui.small(desc); }
        ui.horizontal_wrapped(right);
        return;
    }
    let h = if desc.is_empty() { 44.0 } else { 52.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());

    let p = ui.painter();
    text(
        p,
        pos2(rect.left(), rect.top() + 14.0),
        Align2::LEFT_TOP,
        title,
        theme::FONT_CARD_TITLE,
        pal.text,
    );
    if !desc.is_empty() {
        text(
            p,
            pos2(rect.left(), rect.top() + 32.0),
            Align2::LEFT_TOP,
            desc,
            theme::FONT_SMALL,
            pal.text_tertiary,
        );
    }

    // 右侧控件区域，右对齐
    let right_rect = Rect::from_min_size(pos2(rect.right() - 124.0, rect.top()), vec2(124.0, h));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(right_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    right(&mut child);
}

fn hr(ui: &mut Ui, pal: &Palette) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, pal.border));
}

/// 自动锁定子项：总开关关闭时整行置灰且无法点击。
fn sub_switch(
    ui: &mut Ui,
    pal: &Palette,
    dim: bool,
    title: &str,
    desc: &str,
    value: bool,
    on_change: impl FnOnce(bool),
) {
    let mut v = value;
    let mut changed = false;
    ui.add_enabled_ui(!dim, |ui| {
        row(ui, pal, title, desc, |ui| {
            changed = switch(ui, pal, &mut v).changed();
        });
    });
    if changed {
        on_change(v);
    }
}

pub(super) fn lan_assist(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let Some(pass) = &st.lan_pass else {
        ui.small("仅供局域网地址直连，10 分钟内可用一次，仍需本机批准。");
        if button(ui, &pal, "开启本次局域网协助", BtnKind::Ghost, vec2(170.0, 32.0)).clicked() {
            crate::net_task::LanPass::open(st);
        }
        return;
    };
    let seconds = pass.remaining().as_secs();
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    let mut close = false;
    ui.horizontal_wrapped(|ui| {
        if let Some(code) = &pass.code {
            ui.label(format!("局域网一次性密码 · {}:{:02}", seconds / 60, seconds % 60));
            ui.label(egui::RichText::new(code).monospace().size(20.0).color(pal.brand_text));
            if ui.button("复制").clicked() {
                ui.ctx().copy_text(code.clone());
            }
        } else {
            ui.label("一次性密码已使用，等待本机批准。");
        }
        close = ui.button("关闭本次协助").clicked();
    });
    if close {
        st.lan_pass = None;
        st.toast("本次局域网协助已关闭");
    }
}

fn fixed_password_card(ui: &mut Ui, st: &mut State, open_editor: bool) {
    let pal = st.pal();
    let feedback_id = ui.make_persistent_id("fixed-password-feedback");
    if open_editor {
        st.editing_fixed_pwd = true;
        ui.data_mut(|data| data.remove::<(String, bool)>(feedback_id));
    }

    card_ret(ui, &pal, Margin::same(16), |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("固定密码");
            ui.label(egui::RichText::new(if st.fixed_pwd_set { "已设置" } else { "未设置" })
                .color(if st.fixed_pwd_set { pal.success } else { pal.text_secondary }));
        });
        use crate::store::PasswordMode;
        ui.label("接入密码模式");
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [
                (PasswordMode::Custom, "仅自定义密码"),
                (PasswordMode::OneTime, "仅一次性密码"),
                (PasswordMode::Mixed, "混合"),
            ] {
                let selected = st.password_mode() == Some(mode);
                let enabled = !mode.allows_fixed() || st.fixed_pwd_set;
                let response = ui.add_enabled_ui(enabled, |ui| ui.selectable_label(selected, label));
                if response.inner.clicked() {
                    let feedback = match st.set_password_mode(mode) {
                        Ok(()) => ("接入密码模式已保存。".into(), true),
                        Err(error) => (format!("接入密码模式保存失败（{error}）。"), false),
                    };
                    ui.data_mut(|data| data.insert_temp(feedback_id, feedback));
                }
            }
        });
        let description = match st.password_mode() {
            Some(PasswordMode::Custom) if !st.fixed_pwd_set => "请设置固定密码或选择其他模式以恢复接入。",
            Some(PasswordMode::Custom) => "设备 ID 连接只接受固定密码。需要局域网直连时，可单独生成一次性密码。",
            Some(PasswordMode::OneTime) => "接入使用一次性密码或协助码，两者均可用于局域网地址直连。",
            Some(PasswordMode::Mixed) if !st.fixed_pwd_set => "一次性密码和协助码可用。设置固定密码后即可在此模式中使用。",
            Some(PasswordMode::Mixed) => "设备 ID 连接可使用固定密码、一次性密码或协助码。局域网地址直连仅支持临时代码。",
            None => "无法读取接入密码模式，请重新选择。",
        };
        ui.add(egui::Label::new(description).wrap());
        if st.password_mode() == Some(PasswordMode::Custom) && st.fixed_pwd_set {
            lan_assist(ui, st);
        }
        ui.add(egui::Label::new(egui::RichText::new("白名单外的设备需要本机批准。固定密码也用于客户端解锁。旧信令以明文传输密码，固定密码仅在双方信任的私有节点和网络中使用。公开节点请用一次性密码或协助码。").small().color(pal.text_secondary)).wrap());
        ui.add_space(6.0);

        if st.editing_fixed_pwd {
            let feedback = pwd_editor(ui, st, &pal);
            if let Some(feedback) = feedback {
                ui.data_mut(|data| data.insert_temp(feedback_id, feedback));
            }
        } else {
            let label = if st.fixed_pwd_set { "管理固定密码" } else { "设置固定密码" };
            if button(ui, &pal, label, BtnKind::Primary, vec2(108.0, 32.0)).clicked() {
                st.editing_fixed_pwd = true;
                ui.data_mut(|data| data.remove::<(String, bool)>(feedback_id));
            }
        }
        let feedback = ui.data(|data| data.get_temp::<(String, bool)>(feedback_id));
        if let Some((message, ok)) = feedback.filter(|(message, _)| !message.is_empty()) {
            ui.add(
                egui::Label::new(egui::RichText::new(message)
                    .color(if ok { pal.success } else { pal.danger }))
                .wrap(),
            );
        }
    });
}

fn pwd_editor(ui: &mut Ui, st: &mut State, pal: &Palette) -> Option<(String, bool)> {
    let min_chars = crate::store::MIN_FIXED_PASSWORD_CHARS;
    ui.small(format!("至少 {min_chars} 个字符，首尾空白会被忽略。"));
    let width = (ui.available_width().min(380.0) - 20.0).max(1.0);
    for (password, label) in [(&mut st.fixed_pwd, "输入新密码"), (&mut st.pwd_new, "确认新密码")] {
        let label_response = ui.label(label);
        ui.add(
            egui::TextEdit::singleline(password)
                .password(true)
                .desired_width(width)
                .margin(Margin::symmetric(10, 6)),
        ).labelled_by(label_response.id);
    }
    ui.add_space(6.0);
    let (mut save, mut cancel, mut clear) = (false, false, false);
    ui.horizontal_wrapped(|ui| {
        save = button(ui, pal, "保存密码", BtnKind::Primary, vec2(82.0, 32.0)).clicked();
        cancel = button(ui, pal, "取消", BtnKind::Ghost, vec2(62.0, 32.0)).clicked();
        if st.fixed_pwd_set {
            clear = button(ui, pal, "清除固定密码", BtnKind::Ghost, vec2(108.0, 32.0)).clicked();
        }
    });

    let success = if save {
        let password = st.fixed_pwd.trim();
        if password.chars().count() < min_chars {
            return Some((format!("固定密码至少需要 {min_chars} 个字符。"), false));
        }
        if password != st.pwd_new.trim() {
            return Some(("两次输入的密码不一致。".into(), false));
        }
        if let Err(error) = crate::store::set_fixed_pwd(password) {
            return Some((format!("固定密码保存失败，请检查本地数据目录是否可写（{error}）。"), false));
        }
        st.lan_pass = None;
        st.fixed_pwd_set = true;
        crate::store::audit("设置固定密码", "设置页");
        "固定密码已保存。"
    } else if clear {
        if let Err(error) = crate::store::set_fixed_pwd("") {
            return Some((format!("固定密码清除失败，请检查本地数据目录是否可写（{error}）。"), false));
        }
        st.lan_pass = None;
        st.fixed_pwd_set = false;
        st.locked = false;
        if st.lock_on {
            st.lock_on = false;
            crate::store::save_lock_flag("lock_on", false);
        }
        crate::store::audit("清除固定密码", "设置页");
        "固定密码已清除，客户端锁定已关闭。"
    } else if cancel {
        // An empty message replaces any previous validation error.
        ""
    } else {
        return None;
    };
    st.fixed_pwd.clear();
    st.pwd_new.clear();
    st.editing_fixed_pwd = false;
    Some((success.into(), true))
}

// Only an explicitly entered numeric RustDesk ID is passed to the installed client.
fn launch_rustdesk(peer_id: &str) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    let paths = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].into_iter()
        .filter_map(std::env::var_os).map(|root| std::path::PathBuf::from(root).join("RustDesk/rustdesk.exe"))
        .chain(std::iter::once_with(verified_portable_rustdesk).flatten());
    #[cfg(target_os = "macos")]
    let paths = [std::path::PathBuf::from("/Applications/RustDesk.app/Contents/MacOS/RustDesk")].into_iter();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let paths = ["/usr/bin/rustdesk", "/usr/local/bin/rustdesk"].map(std::path::PathBuf::from).into_iter();
    for path in paths {
        if path.is_absolute() && path.is_file() {
            let mut cmd = std::process::Command::new(path);
            if !peer_id.is_empty() {
                if !peer_id.bytes().all(|b| b.is_ascii_digit()) { return Err(std::io::ErrorKind::InvalidInput.into()); }
                cmd.args(["--connect", peer_id]);
            }
            let mut child = cmd.spawn()?;
            std::thread::spawn(move || { let _ = child.wait(); });
            return Ok(());
        }
    }
    Err(std::io::ErrorKind::NotFound.into())
}

/// The optional portable engine must match the upstream GitHub release asset.
#[cfg(target_os = "windows")]
fn verified_portable_rustdesk() -> Option<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let path = std::env::current_exe().ok()?.parent()?.join("rustdesk-1.5.3-x86_64.exe");
    let mut input = std::fs::File::open(&path).ok()?;
    if input.metadata().ok()?.len() != 26_233_712 { return None; }
    let mut digest = Sha256::new();
    let mut block = [0u8; 65536];
    loop {
        let len = input.read(&mut block).ok()?;
        if len == 0 { break; }
        digest.update(&block[..len]);
    }
    (hex::encode(digest.finalize()) == "523ba0efbf62a21739961b62c7daaffb44d3da86139c546b364fd4e1333ed249").then_some(path)
}

pub(super) fn rustdesk(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin::same(16), |ui| {
        ui.label("在独立的 RustDesk 客户端中使用已获授权的服务器和设备 ID。");
        ui.add(egui::TextEdit::singleline(&mut st.rustdesk_peer_edit)
            .hint_text("RustDesk 数字设备 ID（可选）")
            .char_limit(24)
            .margin(Margin::symmetric(10, 8)));
        let id = st.rustdesk_peer_edit.split_whitespace().collect::<String>();
        let valid = id.is_empty() || id.bytes().all(|b| b.is_ascii_digit());
        if !valid { ui.label("请输入数字设备 ID，或留空打开客户端。"); }
        ui.horizontal_wrapped(|ui| {
            let label = if id.is_empty() { "打开本机 RustDesk" } else { "通过 RustDesk 连接" };
            let launch = ui.add_enabled_ui(valid && st.rustdesk_launch.is_none(), |ui| {
                button(ui, &pal, label, BtnKind::Primary, vec2(156.0, 32.0)).clicked()
            });
            if launch.inner {
                let (sender, receiver) = std::sync::mpsc::channel();
                let ctx = ui.ctx().clone();
                match std::thread::Builder::new().name("rustdesk-launch".into()).spawn(move || {
                    let result = launch_rustdesk(&id);
                    let _ = sender.send(result);
                    ctx.request_repaint();
                }) {
                    Ok(_) => st.rustdesk_launch = Some(receiver),
                    Err(error) => st.toast(format!("无法启动 RustDesk：{error}")),
                }
            }
            link_button(ui, &pal, "RustDesk 官网", "https://rustdesk.com/", BtnKind::Ghost, 114.0);
        });
    });
}

/// 端口转发行三个控件的宽度分配。
///
/// 单独抽出来是因为这里踩过坑：原来直接 `avail - add - gap*2 - local` 相减，
/// 既没算 TextEdit 的内边距（左右各 10），也没算 horizontal 自动插入的
/// item_spacing，结果整行比卡片宽 30 多像素，「添加」按钮被挤到卡片外面。
/// 现在把算式集中到一处，并且有单测守着"总宽不超过可用宽度"。
///
/// 返回 `(对方地址框宽, 本机端口框宽, 按钮宽)`，都已经是**含内边距**的实际宽度。
fn fwd_row_widths(avail: f32) -> (f32, f32, f32) {
    const GAP: f32 = 8.0;
    const ADD_W: f32 = 72.0;
    const LOCAL_W: f32 = 96.0;
    let target_w = (avail - ADD_W - LOCAL_W - GAP * 2.0).max(100.0);
    (target_w, LOCAL_W, ADD_W)
}

/// 端口转发：把对方内网的某个服务映射到本机 127.0.0.1:端口。
///
/// 典型用法是对方机器上跑着只监听 127.0.0.1 的数据库或网页，
/// 建一条转发后，本机就能像本地服务一样直接访问。
fn forward_group(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 12, top: 10, bottom: 10 }, |ui| {
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
        {
            let p = ui.painter();
            text(p, pos2(head.left(), head.center().y), Align2::LEFT_CENTER,
                 "端口转发", theme::FONT_CARD_TITLE, pal.text);
            let n = st.forwards.len();
            text(p, pos2(head.right(), head.center().y), Align2::RIGHT_CENTER,
                 if n == 0 { "未启用" } else { "运行中" },
                 theme::FONT_SMALL,
                 if n == 0 { pal.text_tertiary } else { pal.success });
        }
        ui.add(egui::Label::new(egui::RichText::new("将对方服务转发到本机 127.0.0.1 端口。对方地址仅支持 IP，会话断开后转发结束。").size(theme::FONT_SMALL).color(pal.text_tertiary)).wrap());
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            // 关键：TextEdit 的 desired_width 只算文本框本身，不含内边距（左右各 10），
            // 而 horizontal 还会自动插入 item_spacing。原来按 add_w + gap*2 + l_w 直接
            // 相减，两处都没算进去，加起来正好超出卡片 30 多像素——「添加」按钮被挤到
            // 卡片右边界外面。这里把间距归零、自己 add_space，并把内边距一并扣掉。
            ui.spacing_mut().item_spacing.x = 0.0;
            let avail = ui.available_width();
            let (target_w, local_w, add_w) = fwd_row_widths(avail);
            let gap = 8.0;
            let edit_pad = 20.0; // TextEdit 左右 margin 各 10
            let t_w = (target_w - edit_pad).max(80.0);
            let l_w = (local_w - edit_pad).max(48.0);
            ui.add(
                egui::TextEdit::singleline(&mut st.fwd_target_edit)
                    .id(egui::Id::new("fwd-target"))
                    .hint_text("对方 IP:端口，如 10.0.0.5:3306")
                    .desired_width(t_w)
                    .margin(Margin::symmetric(10, 8)),
            );
            ui.add_space(gap);
            ui.add(
                egui::TextEdit::singleline(&mut st.fwd_local_edit)
                    .id(egui::Id::new("fwd-local"))
                    .hint_text("本机端口")
                    .desired_width(l_w)
                    .margin(Margin::symmetric(10, 8)),
            );
            ui.add_space(gap);
            if button(ui, &pal, "添加", BtnKind::Primary, vec2(add_w, 32.0)).clicked() {
                st.fwd_add = true;
            }
        });

        if let Some((msg, ok)) = st.fwd_msg.clone() {
            ui.add_space(4.0);
            let (r, _) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
            text(ui.painter(), pos2(r.left(), r.center().y), Align2::LEFT_CENTER,
                 &msg, theme::FONT_SMALL,
                 if ok { pal.success } else { pal.danger });
        }

        // 已有转发列表
        let rows = st.forwards.clone();
        if !rows.is_empty() {
            ui.add_space(6.0);
            for f in rows.iter() {
                let (r, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
                let p = ui.painter();
                p.rect_filled(r, egui::CornerRadius::same(5), pal.bg);
                let label = format!("本机 127.0.0.1:{}  →  {}", f.local_port, f.remote);
                text(p, pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER,
                     &label, theme::FONT_SMALL, pal.text);
                text(p, pos2(r.right() - 66.0, r.center().y), Align2::RIGHT_CENTER,
                     &format!("{} 连接", f.conns), theme::FONT_TINY, pal.text_tertiary);
                let del = Rect::from_min_size(pos2(r.right() - 56.0, r.center().y - 11.0), vec2(46.0, 22.0));
                let dr = ui.interact(del, ui.id().with(("fwd-del", f.ch)), Sense::click());
                if dr.hovered() {
                    p.rect_filled(del, egui::CornerRadius::same(5), pal.bg_hover);
                }
                text(p, del.center(), Align2::CENTER_CENTER, "删除", theme::FONT_TINY,
                     if dr.hovered() { pal.danger } else { pal.text_tertiary });
                if dr.clicked() {
                    st.fwd_remove = Some(f.ch);
                }
            }
        }
    });
}

/// 界面大小：整行滑杆，自由调节 0.8~2.0，实时生效并持久化。
fn scale_row(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    let (head, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    {
        let p = ui.painter();
        text(p, pos2(head.left(), head.center().y), Align2::LEFT_CENTER,
             "界面大小", theme::FONT_CARD_TITLE, pal.text);
        let pct = format!("{}%", (st.ui_scale * 100.0).round() as i32);
        text(p, pos2(head.right(), head.center().y), Align2::RIGHT_CENTER,
             &pct, theme::FONT_CARD_TITLE, pal.brand_text);
    }
    // 说明
    let (desc, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
    text(ui.painter(), pos2(desc.left(), desc.center().y), Align2::LEFT_CENTER,
         "自由调节字号与按钮，标准 100%", theme::FONT_SMALL, pal.text_tertiary);
    // 滑杆横跨整行
    let mut v = st.ui_scale;
    if slider(ui, &pal, &mut v, 0.8, 2.0, w) {
        // 吸附到 5% 的整数倍，避免显示跳变
        v = ((v * 20.0).round() / 20.0 * 100.0).round() / 100.0;
        st.ui_scale = v;
        ui.ctx().set_zoom_factor(v);
        crate::store::save_ui_scale(v);
    }
}

/// 启动行为：开机自启 + 关闭时最小化到托盘。
///
/// 这两项放一起是有原因的：它们共同决定"这个程序在用户不看着的时候
/// 以什么形态存在"。开机自启必然配合托盘——不然每次开机都弹一个窗口，
/// 用户第一件事就是去关掉自启。
fn startup(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 12, top: 8, bottom: 8 }, |ui| {
        if crate::autostart::supported() {
            row(
                ui,
                &pal,
                "开机自动启动",
                "登录系统后静默启动到托盘，不弹窗口",
                |ui| {
                    let mut v = st.autostart;
                    if switch(ui, &pal, &mut v).changed() {
                        match crate::autostart::set(v) {
                            Ok(()) => {
                                st.autostart = v;
                                st.autostart_msg = Some((
                                    if v { "已设为开机自启".into() } else { "已取消开机自启".into() },
                                    true,
                                ));
                                crate::store::audit(
                                    if v { "开启开机自启" } else { "关闭开机自启" },
                                    "",
                                );
                            }
                            Err(e) => {
                                // 失败时不要把开关拨过去，否则用户以为成功
                                st.autostart_msg = Some((e, false));
                            }
                        }
                    }
                },
            );
        } else {
            row(ui, &pal, "开机自动启动", "当前平台暂不支持", |ui| {
                let _ = ui;
            });
        }

        if let Some((msg, ok)) = st.autostart_msg.take() {
            if ok {
                st.toast(msg);
            } else {
                st.toast(format!("设置失败：{msg}"));
            }
        }

        hr(ui, &pal);
        row(
            ui,
            &pal,
            "关闭时最小化到托盘",
            "开启后点 × 隐藏到托盘；默认关闭，点 × 直接退出",
            |ui| {
                let mut v = st.minimize_to_tray;
                if switch(ui, &pal, &mut v).changed() {
                    st.minimize_to_tray = v;
                    crate::store::save_minimize_to_tray(v);
                    if v && !crate::tray::is_ready() {
                        st.toast("托盘未就绪，关闭窗口仍会直接退出");
                    }
                }
            },
        );
    });
}

fn appearance(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 12, top: 8, bottom: 8 }, |ui| {
        row(ui, &pal, "主题", "浅色适合明亮环境，深色更护眼", |ui| {
            let labels = ["浅色", "深色"];
            let mut sel = if st.theme.is_dark() { 1 } else { 0 };
            if segmented(ui, &pal, &labels, &mut sel) {
                st.theme = if sel == 0 { Theme::Light } else { Theme::Dark };
                st.theme_choice = sel;
                st.toggles.follow_system = false;
                super::super::app::apply_theme_pub(ui.ctx(), st.theme);
            }
        });
        hr(ui, &pal);
        row(ui, &pal, "跟随系统", "系统切换深浅色时自动跟随", |ui| {
            let mut v = st.toggles.follow_system;
            if switch(ui, &pal, &mut v).changed() {
                st.toggles.follow_system = v;
            }
        });
        hr(ui, &pal);
        // 界面缩放：自由滑杆，0.8~2.0 连续可调，实时生效并记住
        scale_row(ui, st);

    });
}

fn picture(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 12, top: 8, bottom: 8 }, |ui| {
        let mut device = st.video_device.clone();
        egui::ComboBox::from_label("设备画质").selected_text(if device.is_empty() { "新设备默认值" } else { &device }).show_ui(ui, |ui| {
            ui.selectable_value(&mut device, String::new(), "新设备默认值");
            for r in &st.recent { ui.selectable_value(&mut device, r.id.clone(), format!("{} · {}", r.name, r.id)); }
        });
        if device != st.video_device { st.video_settings = crate::video_settings::VideoSettings::load(&device); st.video_device = device; }
        crate::video_settings::controls(ui, st);
        ui.small("下次串流时应用画质设置。");
    });
}

fn security(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();

    card_ret(ui, &pal, Margin { left: 16, right: 12, top: 8, bottom: 8 }, |ui| {
        row(ui, &pal, "客户端锁定", "防止客户端设置被修改，保障数据与使用安全", |ui| {
            let mut v = st.lock_on;
            if switch(ui, &pal, &mut v).changed() {
                st.lock_on = v;
                crate::store::save_lock_flag("lock_on", v);
                if v && !st.fixed_pwd_set {
                    // 开了但没密码：立刻引导设置，避免"开了却锁不住"
                    st.lock_guide = true;
                } else if !v {
                    // 关掉总开关：解锁，别把人锁在外面
                    st.locked = false;
                    st.lock_guide = false;
                }
            }
        });
        hr(ui, &pal);

        // 三个自动锁定子项：总开关关着时置灰且不可点
        let en = st.lock_on;
        let dim = !en;
        sub_switch(ui, &pal, dim, "远程协助本设备期间，自动锁定客户端", "远程协助结束后，客户端将自动解锁", st.lock_on_remote, |v| {
            st.lock_on_remote = v;
            crate::store::save_lock_flag("lock_on_remote", v);
        });
        hr(ui, &pal);
        sub_switch(ui, &pal, dim, "启动时自动锁定客户端", "每次打开程序先进锁定态，需密码解锁", st.lock_on_start, |v| {
            st.lock_on_start = v;
            crate::store::save_lock_flag("lock_on_start", v);
        });
        hr(ui, &pal);
        sub_switch(ui, &pal, dim, "最小化时自动锁定客户端", "窗口最小化或隐藏到托盘时自动上锁", st.lock_on_min, |v| {
            st.lock_on_min = v;
            crate::store::save_lock_flag("lock_on_min", v);
        });
        hr(ui, &pal);

        // 立即锁定：不等自动触发，随手锁一下
        row(ui, &pal, "立即锁定", if en { "马上锁住界面，需固定密码解锁" } else { "需先开启「客户端锁定」" }, |ui| {
            ui.add_enabled_ui(en, |ui| {
                if button(ui, &pal, "锁定", BtnKind::Primary, vec2(76.0, 30.0)).clicked() {
                    st.lock_now = true;
                }
            });
        });
    });
    ui.add_space(14.0);

    card_ret(ui, &pal, Margin { left: 16, right: 12, top: 8, bottom: 8 }, |ui| {
        row(ui, &pal, "连接确认", "新设备需本机确认；已绑定设备须验证密钥", |ui| { ui.label("已启用"); });
        hr(ui, &pal);
        row(ui, &pal, "会话加密", "画面、输入及已授权操作均在数据通道中加密", |ui| { ui.label("已启用"); });
        hr(ui, &pal);
        row(ui, &pal, "隐私模式", "共享时在屏幕边缘显示醒目提示，提醒旁边的人注意", |ui| {
            let mut v = st.toggles.privacy;
            if switch(ui, &pal, &mut v).changed() {
                st.toggles.privacy = v;
                let _ = crate::platform::set_privacy(v);
                crate::store::audit("切换隐私模式", if v { "开" } else { "关" });
            }
        });
        hr(ui, &pal);
        row(ui, &pal, "显示器", &format!("检测到 {} 个显示器（多屏切换需真机验证）", crate::platform::display_count()), |ui| {
            ui.label("1 / 1");
        });
        hr(ui, &pal);
        row(ui, &pal, "全屏打开会话", "进入远程会话时自动全屏", |ui| {
            let mut v = st.toggles.fullscreen;
            if switch(ui, &pal, &mut v).changed() {
                st.toggles.fullscreen = v;
            }
        });
        hr(ui, &pal);
        // 信任设备：点「管理」展开内联列表，可逐条移除
        let trusted = crate::store::trusted_devices();
        row(
            ui,
            &pal,
            "设备白名单",
            &format!("已保存 {} 台 · 可随时撤销", trusted.len()),
            |ui| {
                if button(ui, &pal, if st.show_trusted { "收起" } else { "管理" }, BtnKind::Ghost, vec2(76.0, 30.0)).clicked() {
                    st.show_trusted = !st.show_trusted;
                }
            },
        );
        if st.show_trusted {
            ui.add_space(4.0);
            if trusted.is_empty() {
                text(
                    ui.painter(),
                    pos2(ui.cursor().min.x + 4.0, ui.cursor().min.y + 10.0),
                    egui::Align2::LEFT_TOP,
                    "首次接受设备 ID 连接时，可勾选「以后自动批准」。",
                    theme::FONT_SMALL,
                    pal.text_tertiary,
                );
                ui.add_space(30.0);
            } else {
                let mut remove: Option<String> = None;
                for (id, saved, verified) in &trusted {
                    let w = ui.available_width();
                    let (r, _) = ui.allocate_exact_size(vec2(w, 32.0), egui::Sense::hover());
                    text(
                        ui.painter(),
                        pos2(r.left() + 4.0, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("{} · {}", widgets::fmt_id(id), if crate::store::account_bound(id) { "同账号验证" } else if crate::store::automatic_grant(id).is_some() { "自动批准" } else if *verified { "已验证，需确认" } else { "需确认" }),
                        theme::FONT_SMALL,
                        pal.text_secondary,
                    );
                    let br = Rect::from_min_size(pos2(r.right() - 60.0, r.top() + 3.0), vec2(60.0, 26.0));
                    let mut bc = ui.new_child(egui::UiBuilder::new().max_rect(br).layout(egui::Layout::top_down(egui::Align::LEFT)));
                    if button(&mut bc, &pal, "移除", BtnKind::Ghost, vec2(60.0, 26.0)).clicked() {
                        remove = Some(id.clone());
                    }
                    let mut permissions = *saved;
                    if super::incoming::permission_fields(ui, &mut permissions) {
                        if let Some(g) = &st.host_grant { g.revoke_device(id); }
                        match crate::store::set_trust(id, Some(permissions)) {
                            Ok(()) => st.toast("已更新权限，自动批准已关闭，请重新确认"),
                            Err(_) => st.toast("保存权限失败"),
                        }
                    }
                }
                if let Some(id) = remove {
                    if let Some(g) = &st.host_grant { g.revoke_device(&id); }
                    match crate::store::set_trust(&id, None) {
                        Ok(()) => { st.toast("已撤销设备信任"); crate::store::audit("撤销设备信任", &id); }
                        Err(_) => st.toast("撤销设备信任写入失败"),
                    }
                }
            }
        }
    });
}

#[allow(unused_imports)]
use widgets::Icon as _Icon;

#[cfg(test)]
mod layout_tests {
    use super::{fwd_row_widths, show, State, UPDATES_URL, WEBSITE};

    #[cfg(windows)]
    #[test]
    fn narrow_streaming_shortcuts_and_settings_groups_are_clickable() {
        use crate::app::View;
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 640.0));
        for (shortcut, expected) in [("本机共享设置", "本机共享"), ("地址直连", "主机地址")] {
            let mut st = State { view: View::Home, ..State::default() };
            let mut frame = |events| {
                ctx.run(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if st.view == View::Home {
                            super::streaming_home(ui, &mut st);
                        } else {
                            show(ui, &mut st);
                        }
                    });
                })
            };
            let find = |output: &egui::FullOutput, title: &str| {
                output.shapes.iter().find_map(|item| match &item.shape {
                    egui::Shape::Text(text) if text.galley.job.text == title => {
                        let bounds = item.shape.visual_bounding_rect();
                        assert!(screen.contains_rect(bounds), "{title} 超出窄屏 {bounds:?}");
                        Some(bounds.center())
                    }
                    _ => None,
                }).unwrap_or_else(|| panic!("找不到 {title}"))
            };
            let mut output = frame(vec![]);
            for (action, visible) in [(shortcut, expected), ("通用", "启动"), ("安全", "固定密码"), ("串流", expected)] {
                let pos = find(&output, action);
                for pressed in [true, false] {
                    let _ = frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                        pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                    }]);
                }
                output = frame(vec![]);
                find(&output, visible);
            }
        }
    }

    #[test]
    fn about_page_opens_official_links_and_returns_to_settings() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut state = State::default();
        let mut frame = |events| {
            ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| show(ui, &mut state));
            })
        };
        let find = |frame: &egui::FullOutput, label: &str| {
            frame.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Text(shape) if shape.galley.job.text == label => {
                    Some(item.shape.visual_bounding_rect().center())
                }
                _ => None,
            })
        };
        let mut click = |pos| {
            frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE,
            }]);
            let released = frame(vec![egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE,
            }]);
            (released, frame(Vec::new()))
        };

        let (root, _) = click(egui::pos2(0.0, 0.0));
        assert!(find(&root, "检查软件更新").is_none());
        let (_, mut about) = click(find(&root, "关于轻舟远程").unwrap());
        assert!(find(&about, "GitHub 仓库").is_some());
        assert!(find(&about, &format!("当前版本 {}", env!("CARGO_PKG_VERSION"))).is_some());
        assert_eq!(UPDATES_URL, format!("{WEBSITE}?installed={}#updates", env!("CARGO_PKG_VERSION")));
        assert!(find(&about, "检查软件更新").is_some());
        let web_update = if cfg!(windows) { "官网更新页" } else { "检查软件更新" };
        for (label, url) in [("访问官网", WEBSITE), (web_update, UPDATES_URL)] {
            let (released, next) = click(find(&about, label).unwrap());
            assert!(released.platform_output.commands.iter().any(|command| {
                matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == url)
            }));
            about = next;
        }
        let (_, root) = click(find(&about, "返回设置").unwrap());
        assert!(find(&root, "设置").is_some());
        assert!(find(&root, "检查软件更新").is_none());
    }

    /// 端口转发行三个控件的实际占宽（含 TextEdit 内边距）不得超过可用宽度。
    ///
    /// 这条护栏守着一次真实事故：「添加」按钮被算宽的误差顶到卡片外面，
    /// 在 1000 像素宽的窗口里肉眼可见。
    #[test]
    fn forward_row_fits_in_available_width() {
        for avail in [300.0_f32, 420.0, 560.0, 696.0, 900.0, 1200.0] {
            let (target_w, local_w, add_w) = fwd_row_widths(avail);
            let gap = 8.0;
            // TextEdit 的 desired_width 不含内边距，实际占宽要加回 20
            let used = target_w + local_w + add_w + gap * 2.0;
            assert!(
                used <= avail + 0.5,
                "可用 {avail} 时整行占 {used}，超出 {}",
                used - avail
            );
        }
    }

    /// 极窄窗口下也不能算出负数宽度把布局撑坏
    #[test]
    fn forward_row_clamps_on_narrow_window() {
        let (target_w, local_w, add_w) = fwd_row_widths(180.0);
        assert!(target_w > 0.0 && local_w > 0.0 && add_w > 0.0);
        assert!(target_w >= 100.0, "地址框不能窄到没法输入");
    }
}
