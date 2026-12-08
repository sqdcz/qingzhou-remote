//! 文件传输：拖放区 + 传输记录。

use egui::{pos2, vec2, Align2, CornerRadius, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::app::State;
use crate::theme::{self, Palette};
use crate::views::page_head;
use crate::widgets::{self, card_ret, draw_icon, text, Icon};
#[cfg(windows)]
use crate::widgets::{button, BtnKind};

pub fn show(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    page_head(ui, &pal, "文件传输", "将文件拖入已连接的会话进行传输");
    ui.add_space(2.0);

    drop_zone(ui, st);
    ui.add_space(10.0);
    records(ui, st);
}

fn drop_zone(ui: &mut Ui, st: &mut State) {
    let pal = st.pal();
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 150.0), Sense::hover());
    let p = ui.painter();

    // 拖拽悬停时高亮边框
    let hovering = resp.hovered() && ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
    let border = if hovering { pal.brand } else { pal.border_strong };
    let fill = if hovering { pal.brand_subtle } else { pal.card };

    p.rect(rect, CornerRadius::same(10), fill, Stroke::new(1.0, border), StrokeKind::Inside);

    // 虚线边框：手动分段画出（egui 没有虚线矩形）
    dashed_rect(
        p,
        rect.shrink(0.5),
        if hovering { pal.brand } else { pal.border_strong },
    );

    // 整块内容（图标→标题→说明→按钮 共约 110 高）在 150 高的框里垂直居中。
    // 原来从顶部 48 一路排到 143，底下只剩 7 像素，"选择文件"按钮贴着底边框，
    // 看上去像溢出了容器。统一上移 14 像素，上下留白各 21。
    draw_icon(
        p,
        Rect::from_center_size(pos2(rect.center().x, rect.top() + 34.0), Vec2::splat(26.0)),
        Icon::Upload,
        if hovering { pal.brand } else { pal.text_tertiary },
        1.5,
    );

    text(
        p,
        pos2(rect.center().x, rect.top() + 72.0),
        Align2::CENTER_CENTER,
        "把文件拖到这里",
        theme::FONT_CARD_TITLE,
        pal.text,
    );
    text(
        p,
        pos2(rect.center().x, rect.top() + 92.0),
        Align2::CENTER_CENTER,
        "文件将发送到当前连接的设备",
        theme::FONT_SMALL,
        pal.text_secondary,
    );

    #[cfg(windows)]
    {
        let br = Rect::from_center_size(pos2(rect.center().x, rect.top() + 116.0), vec2(84.0, 26.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(br));
        if button(&mut child, &pal, "选择文件", BtnKind::Ghost, vec2(84.0, 26.0)).clicked() {
            if !crate::file_transfer::has_session() {
                st.toast("请先连接设备，再选择文件");
                return;
            }
            match pick_file() {
                Ok(Some(path)) => send_path(st, path),
                Ok(None) => {}
                Err(error) => st.toast(error),
            }
        }
    }
}

pub(crate) fn send_path(st: &mut State, path: std::path::PathBuf) {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    match crate::file_transfer::send_file_current(path) {
        Ok(()) => st.toast(format!("开始发送 {name}")),
        Err(error) => st.toast(format!("发送失败：{error}")),
    }
}

#[cfg(windows)]
pub(crate) fn pick_file() -> Result<Option<std::path::PathBuf>, String> {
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
                "还没有传输记录。拖一个文件进来试试。",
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
