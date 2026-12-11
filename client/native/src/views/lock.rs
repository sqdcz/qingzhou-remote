//! 安全锁定遮罩。
//!
//! 参考 UU 远程 / ToDesk 的做法，分两种形态：
//!
//! 1. **已设密码**（`State::is_locked()`）：全屏盖住，中间一张卡片
//!    「客户端已锁定 / 防止客户端设置被修改，保障数据与使用安全 / 密码框 / 立即解锁」。
//! 2. **未设密码**（`State::lock_guide`）：不允许直接锁（锁了就永远进不来），
//!    改为要求先「设置密码 + 确认密码」，设好之后留在锁定态。
//!
//! 布局一律用 `Area + Frame + 垂直布局`，控件交给 egui 正常排版。
//! 绝不再「手画卡片坐标 + 把控件按屏幕坐标塞进去」——两套坐标系会打架，
//! 输入框被推出卡片外，用户看到的就是「让输密码却没有输入框」。

use egui::{vec2, Align2, Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke};

use crate::app::State;
use crate::theme;
use crate::widgets::{self, BtnKind, Icon};

pub fn show(ctx: &egui::Context, st: &mut State) {
    // 引导态优先：总开关开着但没密码时，只显示"设密码"
    let setup_mode = !st.fixed_pwd_set;
    if !setup_mode && !st.locked {
        return;
    }

    let pal = st.pal();
    let screen = ctx.screen_rect();

    // 锁屏期间不让底层输入框霸占键盘焦点，否则 Tab / 打字都跑到主界面去了
    if let Some(id) = ctx.memory(|m| m.focused()) {
        if id != egui::Id::new("lock-pwd-input") && id != egui::Id::new("lock-confirm-input") {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
    }

    // 遮罩和卡片必须同层。
    // 曾经写成「遮罩 Order::Foreground + 卡片 Area 也是 Foreground」，
    // 同层里遮罩后画（Area 在 frame 末尾统一绘制），直接把卡片盖成一片深色，
    // 用户看到的就是「让输密码却没有输入框」。改成 Middle 后就正常了。
    let mask = egui::LayerId::new(egui::Order::Middle, egui::Id::new("lock-mask"));
    ctx.layer_painter(mask).rect_filled(
        screen,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(16, 20, 30, 246),
    );

    let mut do_unlock = false;
    let mut do_setup = false;
    let mut cancel_guide = false;

    egui::Area::new(egui::Id::new("lock-card"))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            Frame::new()
                .fill(pal.card)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::symmetric(28, 26))
                .show(ui, |ui| {
                    // 固定卡片宽度，避免输入框随内容抖动
                    ui.set_width(372.0);

                    ui.vertical_centered(|ui| {
                        // 图标
                        let (ir, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                        crate::widgets::draw_icon(
                            ui.painter(),
                            ir,
                            Icon::Lock,
                            pal.brand,
                            1.8,
                        );
                        ui.add_space(12.0);

                        // 标题
                        ui.label(
                            RichText::new(if setup_mode {
                                "设置锁定密码"
                            } else {
                                "客户端已锁定"
                            })
                            .size(theme::FONT_TITLE)
                            .strong()
                            .color(pal.text),
                        );
                        ui.add_space(6.0);

                        // 说明
                        ui.label(
                            RichText::new(if setup_mode {
                                "请设置用于客户端解锁的固定密码。接入密码模式可在设置中调整。"
                            } else {
                                "防止客户端设置被修改，保障数据与使用安全"
                            })
                            .size(theme::FONT_SMALL)
                            .color(pal.text_tertiary),
                        );
                        ui.add_space(18.0);
                    });

                    // 密码输入（Form 内左对齐，宽度撑满）
                    ui.vertical(|ui| {
                        let pw = egui::TextEdit::singleline(&mut st.lock_pwd)
                            .id(egui::Id::new("lock-pwd-input"))
                            .password(true)
                            .hint_text(if setup_mode { format!("至少 {} 个字符", crate::store::MIN_FIXED_PASSWORD_CHARS) } else { "输入密码".into() })
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(12, 10));
                        let r1 = ui.add(pw);
                        // 卡片一出现就把光标放进密码框，不用用户先点一下
                        if r1.gained_focus() {
                            st.lock_err.clear();
                        }
                        if ctx.memory(|m| m.focused().is_none()) {
                            r1.request_focus();
                        }

                        // 引导态多一个确认框
                        if setup_mode {
                            ui.add_space(10.0);
                            let pw2 = egui::TextEdit::singleline(&mut st.lock_confirm)
                                .id(egui::Id::new("lock-confirm-input"))
                                .password(true)
                                .hint_text("确认密码（再输一次）")
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(12, 10));
                            let r2 = ui.add(pw2);
                            if r2.gained_focus() {
                                st.lock_err.clear();
                            }
                        }

                        // 错误提示：占位固定高度，出错时不把下面的按钮顶下去
                        ui.add_space(8.0);
                        ui.allocate_ui(vec2(ui.available_width(), 20.0), |ui| {
                            if !st.lock_err.is_empty() {
                                ui.label(
                                    RichText::new(&st.lock_err)
                                        .size(theme::FONT_SMALL)
                                        .color(pal.danger),
                                );
                            }
                        });

                        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
                        let label = if setup_mode { "设置并锁定" } else { "立即解锁" };
                        let w = ui.available_width();
                        if widgets::button(ui, &pal, label, BtnKind::Primary, vec2(w, 38.0))
                            .clicked()
                            || enter
                        {
                            if setup_mode {
                                do_setup = true;
                            } else {
                                do_unlock = true;
                            }
                        }

                        // 引导态允许"算了，先不锁"——不能把用户硬按在这里
                        if setup_mode {
                            ui.add_space(10.0);
                            if ui
                                .add(
                                    egui::Label::new(
                                        RichText::new("暂不设置，关闭客户端锁定")
                                            .size(theme::FONT_SMALL)
                                            .color(pal.text_tertiary),
                                    )
                                    .sense(Sense::click()),
                                )
                                .clicked()
                            {
                                cancel_guide = true;
                            }
                        }
                    });
                });
        });

    // —— 引导态：保存密码，保存后仍保持锁定，用户再用它解锁 ——
    if do_setup {
        let p = st.lock_pwd.trim();
        let c = st.lock_confirm.trim();
        if p.chars().count() < crate::store::MIN_FIXED_PASSWORD_CHARS {
            st.lock_err = format!("密码至少 {} 个字符", crate::store::MIN_FIXED_PASSWORD_CHARS);
        } else if p != c {
            st.lock_err = "两次输入的密码不一致".into();
            crate::app::log_line("锁定引导：两次密码不一致被拒");
        } else if crate::store::set_fixed_pwd(p).is_err() {
            st.lock_err = "固定密码保存失败，请检查本地数据目录的写入权限".into();
        } else {
            st.fixed_pwd_set = true;
            st.lock_pwd.clear();
            st.lock_confirm.clear();
            st.lock_err.clear();
            st.lock_guide = false;
            st.locked = true;
            crate::store::audit("设置固定密码", "锁定引导");
            st.toast("密码已设置，客户端已锁定");
            crate::app::log_line("安全锁定：密码设置完成，进入锁定态");
        }
    }

    // —— 解锁 ——
    if do_unlock {
        use crate::store::UnlockResult;
        match crate::store::unlock_fixed_pwd(&st.lock_pwd) {
            Err(_) => st.lock_err = "无法读取固定密码记录，请检查本地数据目录".into(),
            Ok(UnlockResult::Invalid) => st.lock_err = "密码不正确，请重试".into(),
            Ok(result) => {
                st.locked = false;
                st.lock_by_remote = false;
                st.lock_pwd.clear();
                st.lock_confirm.clear();
                st.lock_err.clear();
                st.toast(if matches!(result, UnlockResult::LegacyUpgradeFailed) {
                    "已解锁，固定密码记录升级失败，请检查本地数据目录的写入权限"
                } else {
                    "已解锁"
                });
                crate::store::audit("解除安全锁定", "");
            }
        }
    }

    // —— 放弃设置：同时把总开关关掉，否则下一帧又会弹出来 ——
    if cancel_guide {
        st.lock_guide = false;
        st.lock_on = false;
        st.lock_pwd.clear();
        st.lock_confirm.clear();
        st.lock_err.clear();
        crate::store::save_lock_flag("lock_on", false);
        st.toast("已关闭客户端锁定");
    }
}
