//! 文件传输：拖放区 + 传输记录。

use std::path::PathBuf;

use egui::{pos2, vec2, Align2, CornerRadius, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use qzoj_proto::permissions::HostPermissions;

use crate::app::State;
use crate::net_task::Active;
use crate::theme::{self, Palette};
use crate::views::page_head;
use crate::widgets::{self, card_ret, draw_icon, text, Icon};

const NO_SESSION: &str = "请先连接设备，再将文件拖入会话窗口";
const PERMISSION_PENDING: &str = "对方尚未通告文件传输权限";
const PERMISSION_DENIED: &str = "对方未授予文件传输权限";
pub(crate) const RECEIVE_LOCATION: &str =
    "文件保存到对方客户端的接收目录。Windows 原生端默认使用 %LOCALAPPDATA%\\qingzhou-remote\\downloads。";

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(ui, &pal, "文件传输", "在会话窗口发送文件，在此查看传输记录");
    ui.add_space(2.0);

    drop_zone(ui, &pal);
    ui.add_space(10.0);
    records(ui, st);
}

fn drop_zone(ui: &mut Ui, pal: &Palette) {
    let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
    let border = if hovering { pal.danger } else { pal.border_strong };
    let fill = if hovering { pal.danger_subtle } else { pal.card };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 110.0), Sense::hover());
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(10), fill, Stroke::new(1.0, border), StrokeKind::Inside);
    dashed_rect(p, rect.shrink(0.5), border);
    draw_icon(
        p,
        Rect::from_center_size(pos2(rect.center().x, rect.top() + 34.0), Vec2::splat(26.0)),
        Icon::Upload,
        if hovering { pal.danger } else { pal.text_tertiary },
        1.5,
    );
    text(
        p,
        pos2(rect.center().x, rect.top() + 72.0),
        Align2::CENTER_CENTER,
        NO_SESSION,
        theme::FONT_CARD_TITLE,
        if hovering { pal.danger } else { pal.text },
    );
}

pub(crate) fn send_permission(
    st: &State,
    active: Option<&Active>,
    ctx: &egui::Context,
) -> Result<(), &'static str> {
    if st.is_locked() || st.lock_guide {
        return Err("请先解锁客户端");
    }
    if st.term_open || st.dialog.is_some() || st.incoming.is_some() || ctx.memory(|m| m.any_popup_open()) {
        return Err("请关闭当前面板后再发送文件");
    }
    match active {
        Some(Active::Viewing { viewer, .. }) => viewing_permission(viewer.host_permissions()),
        // 共享端只在本机批准了文件权限时注册发件箱。
        Some(Active::Hosting { .. }) if crate::file_transfer::has_session() => Ok(()),
        Some(Active::Hosting { .. }) => Err("本次共享未开启文件传输权限"),
        None => Err(NO_SESSION),
    }
}

fn viewing_permission(permissions: Option<HostPermissions>) -> Result<(), &'static str> {
    match permissions {
        Some(permissions) if permissions.files => Ok(()),
        Some(_) => Err(PERMISSION_DENIED),
        None => Err(PERMISSION_PENDING),
    }
}

pub(crate) fn send_files(
    st: &mut State,
    permission: Result<(), &'static str>,
    paths: impl IntoIterator<Item = Option<PathBuf>>,
) {
    let result = queue_files(permission, paths, crate::file_transfer::send_file_current);
    let message = match result {
        Err(reason) => reason.to_owned(),
        Ok((0, Some(error))) => format!("发送失败：{error}"),
        Ok((count, Some(error))) => format!("已提交 {count} 个文件，部分文件未发送：{error}"),
        Ok((count, None)) => format!("已提交 {count} 个文件，等待对方接收"),
    };
    st.toast(message);
}

fn queue_files(
    permission: Result<(), &'static str>,
    paths: impl IntoIterator<Item = Option<PathBuf>>,
    mut send: impl FnMut(PathBuf) -> Result<(), String>,
) -> Result<(usize, Option<String>), &'static str> {
    permission?;
    let mut count = 0;
    let mut first_error = None;
    for path in paths {
        let result = path.ok_or_else(|| "无法读取拖入的文件路径".to_owned()).and_then(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            // send_file_current 在返回前提交 FileOffer，后续文件的数据分片可并行发送。
            send(path).map_err(|error| format!("{name}：{error}"))
        });
        match result {
            Ok(()) => count += 1,
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    Ok((count, first_error))
}

#[cfg(windows)]
pub(crate) fn choose_file(st: &mut State, active: Option<&Active>, ctx: &egui::Context) {
    if let Err(reason) = send_permission(st, active, ctx) {
        st.toast(reason);
        return;
    }
    match pick_file() {
        Ok(Some(path)) => {
            let permission = send_permission(st, active, ctx);
            send_files(st, permission, [Some(path)]);
        }
        Ok(None) => {}
        Err(error) => st.toast(error),
    }
}

#[cfg(windows)]
pub(crate) fn pick_file() -> Result<Option<PathBuf>, String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

    let mut buffer = vec![0u16; 32768];
    let mut dialog: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    dialog.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    dialog.hwndOwner = unsafe { GetActiveWindow() };
    dialog.lpstrFile = buffer.as_mut_ptr();
    dialog.nMaxFile = buffer.len() as u32;
    dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY;
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        return if code == 0 { Ok(None) } else { Err(format!("文件选择器错误 {code:#x}")) };
    }
    let length = buffer.iter().position(|&ch| ch == 0).unwrap_or(buffer.len());
    Ok(Some(std::ffi::OsString::from_wide(&buffer[..length]).into()))
}

fn dashed_rect(p: &egui::Painter, rect: Rect, color: egui::Color32) {
    let dash = 5.0;
    let gap = 4.0;
    let stroke = Stroke::new(1.0, color);
    let mut x = rect.left();
    while x < rect.right() {
        let x2 = (x + dash).min(rect.right());
        p.line_segment([pos2(x, rect.top()), pos2(x2, rect.top())], stroke);
        p.line_segment([pos2(x, rect.bottom()), pos2(x2, rect.bottom())], stroke);
        x += dash + gap;
    }
    let mut y = rect.top();
    while y < rect.bottom() {
        let y2 = (y + dash).min(rect.bottom());
        p.line_segment([pos2(rect.left(), y), pos2(rect.left(), y2)], stroke);
        p.line_segment([pos2(rect.right(), y), pos2(rect.right(), y2)], stroke);
        y += dash + gap;
    }
}

fn records(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    let (head, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    text(
        ui.painter(),
        pos2(head.left() + 2.0, head.center().y),
        Align2::LEFT_CENTER,
        "传输记录",
        theme::FONT_SMALL,
        pal.text_tertiary,
    );
    ui.add_space(4.0);

    card_ret(ui, &pal, Margin { left: 14, right: 14, top: 10, bottom: 10 }, |ui| {
        // 没有任何记录时给一行占位说明。原实现什么都不画，
        // 空卡片会缩成一个空心小圆角条，看着像渲染坏了。
        if st.transfers.is_empty() {
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2(w, 44.0), Sense::hover());
            text(
                ui.painter(),
                pos2(r.left() + 4.0, r.center().y),
                Align2::LEFT_CENTER,
                "还没有传输记录。",
                theme::FONT_SMALL,
                pal.text_tertiary,
            );
            return;
        }
        for (i, t) in st.transfers.iter().enumerate() {
            if i > 0 {
                let w = ui.available_width();
                let (d, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                ui.painter().hline(
                    d.x_range(),
                    d.center().y,
                    Stroke::new(1.0, pal.border),
                );
            }
            item(ui, &pal, t);
        }
    });
}

fn item(ui: &mut Ui, pal: &Palette, t: &crate::app::Transfer) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 58.0), Sense::hover());
    let p = ui.painter();

    // 文件图标块
    let ib = Rect::from_min_size(pos2(rect.left() + 2.0, rect.top() + 12.0), Vec2::splat(28.0));
    p.rect_filled(ib, CornerRadius::same(7), pal.bg_subtle);
    draw_icon(p, Rect::from_center_size(ib.center(), Vec2::splat(15.0)), Icon::Transfer, pal.text_secondary, 1.4);

    let nx = ib.right() + 10.0;
    text(p, pos2(nx, rect.top() + 16.0), Align2::LEFT_CENTER, &t.name, theme::FONT_CARD_TITLE, pal.text);
    text(
        p,
        pos2(nx, rect.top() + 36.0),
        Align2::LEFT_CENTER,
        &t.detail,
        theme::FONT_SMALL,
        pal.text_tertiary,
    );

    // 右侧状态
    let (label, col, bg) = if t.failed {
        ("传输失败", pal.danger, pal.danger_subtle)
    } else if t.done {
        ("已完成", pal.success, pal.success_subtle)
    } else {
        ("传输中", pal.brand_text, pal.brand_subtle)
    };
    widgets::pill(p, pos2(rect.right() - 52.0, rect.top() + 10.0), label, col, bg, theme::FONT_TINY);

    // 进度条
    let bar = Rect::from_min_size(
        pos2(nx, rect.top() + 48.0),
        vec2(rect.right() - nx - 40.0, 3.0),
    );
    widgets::progress(p, bar, t.progress, pal);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_or_denied_file_permission_submits_nothing() {
        for (permissions, reason) in [
            (None, PERMISSION_PENDING),
            (Some(HostPermissions { files: false, ..HostPermissions::default() }), PERMISSION_DENIED),
        ] {
            let result = queue_files(viewing_permission(permissions), [Some("file.txt".into())], |_| {
                panic!("file submission requires an explicit grant");
            });
            assert_eq!(result, Err(reason));
        }
    }

    #[test]
    fn dropped_files_are_submitted_in_given_order_and_report_errors() {
        let permissions = HostPermissions { files: true, ..HostPermissions::default() };
        let mut submitted = Vec::new();
        let paths = [Some("z.txt".into()), None, Some("m.txt".into()), Some("a.txt".into())];
        let result = queue_files(viewing_permission(Some(permissions)), paths, |path| {
            let accepted = path != std::path::Path::new("m.txt");
            submitted.push(path);
            if accepted { Ok(()) } else { Err("无法打开文件".to_owned()) }
        });
        assert_eq!(submitted, [PathBuf::from("z.txt"), PathBuf::from("m.txt"), PathBuf::from("a.txt")]);
        assert_eq!(result, Ok((2, Some("无法读取拖入的文件路径".to_owned()))));
    }
}
