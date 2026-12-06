//! 设置：外观、画面、安全三组。

use egui::{pos2, vec2, Align, Align2, Layout, Margin, Rect, Sense, Stroke, Ui};

use crate::app::State;
use crate::theme::{self, Palette, Theme};
use crate::views::page_head;
use crate::widgets::{self, button, card_ret, segmented, slider, switch, text, BtnKind};

pub(crate) const UPDATES_URL: &str = concat!("http://120.220.76.234:81/?installed=", env!("CARGO_PKG_VERSION"), "#updates");

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(ui, &pal, "设置", "本机偏好与安全选项");
    ui.add_space(2.0);

    section_title(ui, &pal, "启动");
    startup(ui, st);
    ui.add_space(14.0);

    section_title(ui, &pal, "连接");
    server_group(ui, st);
    ui.add_space(14.0);

    section_title(ui, &pal, "RustDesk 协议");
    card_ret(ui, &pal, Margin::same(16), |ui| {
        ui.label("在独立的 RustDesk 客户端中使用已获授权的服务器和设备 ID。");
        ui.add(egui::TextEdit::singleline(&mut st.rustdesk_peer_edit)
            .hint_text("RustDesk 数字设备 ID（可选）").char_limit(24));
        let id = st.rustdesk_peer_edit.split_whitespace().collect::<String>();
        let valid = id.is_empty() || id.bytes().all(|b| b.is_ascii_digit());
        if !valid { ui.label("请输入数字设备 ID，或留空打开客户端。"); }
        ui.horizontal_wrapped(|ui| {
            let label = if id.is_empty() { "打开本机 RustDesk" } else { "通过 RustDesk 连接" };
            if ui.add_enabled(valid && st.rustdesk_launch.is_none(), egui::Button::new(label)).clicked() {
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
            ui.hyperlink_to("RustDesk 官网", "https://rustdesk.com/");
        });
    });
    ui.add_space(14.0);

    section_title(ui, &pal, "端口转发");
    forward_group(ui, st);
    ui.add_space(14.0);

    section_title(ui, &pal, "外观");
    appearance(ui, st);
    ui.add_space(14.0);

    section_title(ui, &pal, "画面");
    picture(ui, st);
    ui.add_space(14.0);

    section_title(ui, &pal, "安全");
    security(ui, st);
    ui.add_space(14.0);

    section_title(ui, &pal, "关于轻舟远程");
    card_ret(ui, &pal, Margin::same(16), |ui| {
        ui.label(format!("当前版本 {}", env!("CARGO_PKG_VERSION")));
        ui.hyperlink_to("查看官方软件更新", UPDATES_URL);
        ui.horizontal_wrapped(|ui| {
            ui.hyperlink_to("官方网站", "http://120.220.76.234:81/");
            ui.hyperlink_to("GitHub 仓库", "https://github.com/sqdcz/qingzhou-remote");
            ui.hyperlink_to("哔哩哔哩", "https://space.bilibili.com/1219488529");
        });
    });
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

/// 小徽标（如「✓ 已设置」）。画在右侧控件区里，右对齐排布。
fn badge(ui: &mut Ui, pal: &Palette, label: &str) {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(theme::FONT_SMALL),
        pal.success,
    );
    let size = vec2(galley.size().x + 16.0, 22.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(4), pal.success_subtle);
    p.galley(
        pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0),
        galley,
        pal.success,
    );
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

/// 安全密码内联编辑器：新密码 + 确认密码，两次一致且至少 4 位才保存。
fn pwd_editor(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    ui.add_space(2.0);
    // 换个底色把它和普通行区分开，一眼看出「正在编辑」
    let w = ui.available_width();
    let h = 96.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(8), pal.bg_subtle);

    let inner = rect.shrink2(vec2(12.0, 10.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    let c = &mut child;
    let row_w = c.available_width();
    c.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut st.fixed_pwd)
                .id(egui::Id::new("lock-pwd-new"))
                .password(true)
                .hint_text("设置密码（至少 4 位）")
                .desired_width(row_w * 0.42)
                .margin(Margin::symmetric(8, 6)),
        );
        ui.add(
            egui::TextEdit::singleline(&mut st.pwd_new)
                .id(egui::Id::new("lock-pwd-confirm"))
                .password(true)
                .hint_text("确认密码")
                .desired_width(row_w * 0.42)
                .margin(Margin::symmetric(8, 6)),
        );
    });
    c.add_space(6.0);
    c.horizontal(|ui| {
        let p = st.fixed_pwd.trim().to_string();
        let q = st.pwd_new.trim().to_string();
        let save = button(ui, &pal, "保存", BtnKind::Primary, vec2(66.0, 28.0)).clicked();
        let cancel = button(ui, &pal, "取消", BtnKind::Ghost, vec2(66.0, 28.0)).clicked();

        if save {
            if p.len() < 4 {
                crate::app::log_line("设置页：密码少于 4 位被拒");
                st.toast("密码至少 4 位");
            } else if p != q {
                crate::app::log_line("设置页：两次密码不一致被拒");
                st.toast("两次输入的密码不一致");
            } else {
                crate::store::set_fixed_pwd(&p);
                st.fixed_pwd_set = true;
                st.fixed_pwd.clear();
                st.pwd_new.clear();
                st.editing_fixed_pwd = false;
                st.toast("安全密码已保存");
                crate::store::audit("设置固定密码", "设置页");
            }
        }
        if st.fixed_pwd_set {
            if button(ui, &pal, "清除", BtnKind::Ghost, vec2(66.0, 28.0)).clicked() {
                crate::store::set_fixed_pwd("");
                st.fixed_pwd_set = false;
                st.locked = false;
                st.fixed_pwd.clear();
                st.pwd_new.clear();
                st.editing_fixed_pwd = false;
                st.toast("已清除安全密码，客户端锁定已随之关闭");
                crate::store::audit("清除固定密码", "设置页");
                // 没密码就不能再维持锁定态，否则一开总开关就锁死
                if st.lock_on {
                    st.lock_on = false;
                    crate::store::save_lock_flag("lock_on", false);
                }
            }
        }
        if cancel {
            st.fixed_pwd.clear();
            st.pwd_new.clear();
            st.editing_fixed_pwd = false;
        }
    });
    ui.add_space(2.0);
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

fn server_group(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    card_ret(ui, &pal, Margin { left: 16, right: 12, top: 10, bottom: 10 }, |ui| {
        let w = ui.available_width();
        // 标题行 + 当前状态
        let (head, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
        {
            let p = ui.painter();
            text(p, pos2(head.left(), head.center().y), Align2::LEFT_CENTER,
                 "轻舟协议 · 信令服务器", theme::FONT_CARD_TITLE, pal.text);
            let (txt, col) = if st.status.online {
                ("已连接", pal.success)
            } else {
                ("未连接", pal.danger)
            };
            text(p, pos2(head.right(), head.center().y), Align2::RIGHT_CENTER,
                 txt, theme::FONT_SMALL, col);
        }
        let (desc, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
        text(ui.painter(), pos2(desc.left(), desc.center().y), Align2::LEFT_CENTER,
             "输入自托管轻舟服务器的地址，默认端口为 21116",
             theme::FONT_SMALL, pal.text_tertiary);
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            let btn_w = 104.0;
            let input_w = (ui.available_width() - btn_w - 8.0).max(120.0);
            let address_field = ui.add(
                egui::TextEdit::singleline(&mut st.server_addr_edit)
                    .id(egui::Id::new("server-addr-input"))
                    .hint_text(crate::net::DEFAULT_SIGNAL)
                    .desired_width(input_w)
                    .margin(Margin::symmetric(10, 8)),
            );
            let enter = address_field.lost_focus() && ui.ctx().input(|i| i.key_pressed(egui::Key::Enter));
            if st.server_busy {
                // 正在重连：按钮位置换成转圈 + 文字，别让人以为点了没反应
                let (r, _) = ui.allocate_exact_size(vec2(btn_w, 32.0), Sense::hover());
                let t = ui.ctx().input(|i| i.time);
                widgets::spinner(ui.painter(), pos2(r.left() + 16.0, r.center().y), 7.0, pal.brand, t);
                text(ui.painter(), pos2(r.left() + 30.0, r.center().y), Align2::LEFT_CENTER,
                     "重连中…", theme::FONT_SMALL, pal.text_secondary);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
            } else if button(ui, &pal, "保存并重连", BtnKind::Primary, vec2(btn_w, 32.0)).clicked() || enter {
                st.server_addr_apply = Some(st.server_addr_edit.clone());
                st.server_busy = true;
                st.server_busy_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(8));
            }
        });

        if ui.add_enabled(!st.server_busy, egui::Button::new(format!("使用轻舟官方节点 · {}", crate::net::DEFAULT_SIGNAL))).clicked() {
            st.server_addr_apply = Some(crate::net::DEFAULT_SIGNAL.to_owned());
        }

        // 实际连的地址（含端口）。不论成功与否都显示目标地址，
        // 用户改完地址一眼能确认"确实换成新地址了"。
        ui.add_space(4.0);
        let (foot, _) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
        let label = if st.status.online {
            format!("当前信令：{}", st.status.addr)
        } else {
            format!("连接目标：{}（未连上，正在自动重试）", st.status.addr)
        };
        text(ui.painter(), pos2(foot.left(), foot.center().y), Align2::LEFT_CENTER,
             &label, theme::FONT_SMALL, pal.text_tertiary);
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
        let (desc, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
        text(ui.painter(), pos2(desc.left(), desc.center().y), Align2::LEFT_CENTER,
             "把对方机器上的服务搬到本机：本机 127.0.0.1:端口 → 对方 主机:端口。只接受 IP，会话断开即失效",
             theme::FONT_SMALL, pal.text_tertiary);
        ui.add_space(6.0);

        ui.horizontal(|ui| {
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
        // 画质下拉（用分段模拟三档，原生下拉后续再补）
        row(ui, &pal, "画质", "清晰档更耗带宽，流畅档更省流量", |ui| {
            let labels = ["流畅", "均衡", "清晰"];
            let mut sel = st.quality;
            if segmented(ui, &pal, &labels, &mut sel) {
                st.quality = sel;
            }
        });
        hr(ui, &pal);
        row(ui, &pal, "自适应码率", "网络变差时自动降码率，避免卡顿和流量超支", |ui| {
            let mut v = st.toggles.adaptive;
            if switch(ui, &pal, &mut v).changed() {
                st.toggles.adaptive = v;
            }
        });
        hr(ui, &pal);
        row(ui, &pal, "硬件编解码", "开启后 CPU 占用更低，部分老显卡可能花屏", |ui| {
            let mut v = st.toggles.hwcodec;
            if switch(ui, &pal, &mut v).changed() {
                st.toggles.hwcodec = v;
            }
        });
    });
}

fn security(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();

    /* —— 客户端锁定：与 UU 远程对齐的「总开关 + 子项」结构 —— */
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

        // 安全密码：已设置显示「✓ 已设置」徽标 + 「修改」按钮
        row(
            ui,
            &pal,
            "安全密码",
            if st.fixed_pwd_set {
                "已设置，解锁客户端时使用（加盐存储，不保存明文）"
            } else {
                "尚未设置，开启锁定前必须先设一个"
            },
            |ui| {
                if st.fixed_pwd_set {
                    badge(ui, &pal, "已设置");
                }
                let label = if st.fixed_pwd_set { "修改" } else { "设置" };
                if button(ui, &pal, label, BtnKind::Ghost, vec2(66.0, 30.0)).clicked() {
                    st.editing_fixed_pwd = !st.editing_fixed_pwd;
                    st.fixed_pwd.clear();
                    st.pwd_new.clear();
                }
            },
        );

        // 内联编辑：新密码 + 确认密码（两次一致才能保存）
        if st.editing_fixed_pwd {
            pwd_editor(ui, st);
        }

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
        row(ui, &pal, "立即锁定", if en { "马上锁住界面，需安全密码解锁" } else { "需先开启「客户端锁定」" }, |ui| {
            ui.add_enabled_ui(en, |ui| {
                if button(ui, &pal, "锁定", BtnKind::Primary, vec2(76.0, 30.0)).clicked() {
                    st.lock_now = true;
                }
            });
        });
    });
    ui.add_space(14.0);

    card_ret(ui, &pal, Margin { left: 16, right: 12, top: 8, bottom: 8 }, |ui| {
        row(ui, &pal, "连接前需要确认", "有人连接本机时弹窗询问，避免被静默控制", |ui| {
            let mut v = st.toggles.confirm;
            if switch(ui, &pal, &mut v).changed() {
                st.toggles.confirm = v;
            }
        });
        hr(ui, &pal);
        row(ui, &pal, "端到端加密", "画面与输入在两端加密，中继只转发密文", |ui| {
            let mut v = st.toggles.e2ee;
            if switch(ui, &pal, &mut v).changed() {
                st.toggles.e2ee = v;
                if !v {
                    st.toast("关闭后中继节点可看到画面内容，不建议");
                }
            }
        });
        hr(ui, &pal);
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
        row(ui, &pal, "始终走中继", "P2P 不通时的保底方案，强制开启用于排查", |ui| {
            let mut v = st.toggles.force_relay;
            if switch(ui, &pal, &mut v).changed() {
                st.toggles.force_relay = v;
            }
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
            "信任的设备",
            &format!("已信任 {} 台，信任后对方连接不再弹确认", trusted.len()),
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
                    "暂无信任设备。在被控端连接确认框勾选「信任此设备」即可添加。",
                    theme::FONT_SMALL,
                    pal.text_tertiary,
                );
                ui.add_space(30.0);
            } else {
                let mut remove: Option<String> = None;
                for id in &trusted {
                    let w = ui.available_width();
                    let (r, _) = ui.allocate_exact_size(vec2(w, 32.0), egui::Sense::hover());
                    text(
                        ui.painter(),
                        pos2(r.left() + 4.0, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        widgets::fmt_id(id),
                        theme::FONT_SMALL,
                        pal.text_secondary,
                    );
                    let br = Rect::from_min_size(pos2(r.right() - 60.0, r.top() + 3.0), vec2(60.0, 26.0));
                    let mut bc = ui.new_child(egui::UiBuilder::new().max_rect(br).layout(egui::Layout::top_down(egui::Align::LEFT)));
                    if button(&mut bc, &pal, "移除", BtnKind::Ghost, vec2(60.0, 26.0)).clicked() {
                        remove = Some(id.clone());
                    }
                }
                if let Some(id) = remove {
                    crate::store::remove_trusted(&id);
                    st.toast("已移除信任设备");
                    crate::store::audit("移除信任设备", &id);
                }
            }
        }
    });
}

#[allow(unused_imports)]
use widgets::Icon as _Icon;

#[cfg(test)]
mod layout_tests {
    use super::fwd_row_widths;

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
