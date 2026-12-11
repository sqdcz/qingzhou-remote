//! Windows notification icon and single-instance activation endpoint.
//!
//! The icon window has its own message pump. Activation callbacks queue actions
//! and signal the wake worker, which reveals the root HWND and requests a frame.
//! Each popup runs on a separate thread with its own owner window. Quit can
//! therefore clean up the tray even when the application's UI stops pumping.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

/// 托盘图标是否真的挂上去了。App 据此决定「关闭窗口」是隐藏还是真退出。
static READY: AtomicBool = AtomicBool::new(false);
/// 托盘线程是否还活着（退出后为 false）
#[cfg(target_os = "windows")]
static ALIVE: AtomicBool = AtomicBool::new(false);

pub fn is_ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// 托盘菜单动作
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub enum TrayAction {
    Show,      // 显示主界面
    Lock,      // 安全锁定
    Help,      // 帮助与反馈
    Update,    // 检查更新
    TrayClick, // 左键点图标
}

static TX: OnceLock<Sender<TrayAction>> = OnceLock::new();
static RX: OnceLock<std::sync::Mutex<Receiver<TrayAction>>> = OnceLock::new();
/// egui 的 Context（线程安全）。托盘线程发动作后主动唤醒界面，
/// 否则窗口隐藏且在线、没有 toast 时主循环完全不重绘，
/// update() 里的 try_recv() 永远跑不到——表现就是「托盘用久了点不动」。
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// 在 App::new 里把 egui Context 交给托盘模块，用于主动唤醒。
pub fn attach_context(ctx: egui::Context) {
    let _ = CTX.set(ctx);
}

/// App 每帧调用，取出托盘动作。一次尽量取干净，避免快速连点堆积后动作对不上。
pub fn try_recv() -> Option<TrayAction> {
    let rx = RX.get()?;
    // 锁只护着 try_recv 这一次调用，拿到就放，不会跨帧持有
    let guard = rx.try_lock().ok()?;
    guard.try_recv().ok()
}

// Only the root viewport is registered. Earlier requests remain queued for its first frame.
#[cfg(windows)]
static MAIN_WINDOW: OnceLock<isize> = OnceLock::new();

#[cfg(windows)]
pub fn attach_window(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = cc.window_handle() {
        if let RawWindowHandle::Win32(window) = handle.as_raw() {
            let _ = MAIN_WINDOW.set(window.hwnd.get());
        }
    }
}

#[cfg(windows)]
pub fn window_in_background() -> bool {
    MAIN_WINDOW.get().is_some_and(|&handle| unsafe {
        let hwnd = handle as win::HWND;
        win::IsWindowVisible(hwnd) == 0 || win::IsIconic(hwnd) != 0
            || win::GetForegroundWindow() != hwnd
    })
}

#[cfg(windows)]
pub(crate) fn minimize_window() -> bool {
    MAIN_WINDOW.get().is_some_and(|&handle| unsafe {
        let hwnd = handle as win::HWND;
        win::IsWindowVisible(hwnd) == 0 || win::IsIconic(hwnd) != 0
            || win::ShowWindowAsync(hwnd, 6 /* SW_MINIMIZE */) != 0
    })
}

#[cfg(windows)]
pub fn show_consent_request() {
    ACTIVATE.store(true, Ordering::Release);
    wake();
}

#[cfg(windows)]
fn reveal_window() {
    if let Some(&handle) = MAIN_WINDOW.get() {
        unsafe {
            let hwnd = handle as win::HWND;
            // Hidden windows may not redraw until Windows makes them visible again.
            let command = if win::IsIconic(hwnd) != 0 { 9 /* SW_RESTORE */ } else { 5 /* SW_SHOW */ };
            win::ShowWindowAsync(hwnd, command);
            // App::show_main_window requests focus from the UI thread.
        }
    }
}

#[cfg(windows)]
static WAKE: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();

// The GUI may hold egui's context lock or stop pumping its Win32 queue.
// Never wait for either while handling notification icon messages.
fn wake() {
    #[cfg(windows)]
    if let Some(tx) = WAKE.get() {
        let _ = tx.try_send(());
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn send(a: TrayAction) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(a);
    }
    wake();
}

/* ---------------- 重复启动 → 唤醒已有窗口 ---------------- */

/// 第二个进程通过窗口消息告诉本进程「用户又双击了图标」。
static ACTIVATE: AtomicBool = AtomicBool::new(false);

pub fn take_activate_request() -> bool {
    ACTIVATE.swap(false, Ordering::Relaxed)
}

pub fn activate_pending() -> bool {
    ACTIVATE.load(Ordering::Relaxed)
}

/// 唤醒信号用的是托盘线程那个隐藏窗口上的 `WM_APP + 1`。
/// 窗口标题固定 `QINGZHOU_TRAY_WINDOW`，新进程用 `FindWindowW` 找它即可——
/// 这比命名事件更可靠：窗口在 `DestroyWindow` 之后必然找不到了，不会误判。
#[cfg(target_os = "windows")]
pub(crate) const WM_QZ_ACTIVATE: u32 = 0x8000 + 1; // WM_APP + 1
#[cfg(all(windows, test))]
const TRAY_WINDOW_TITLE: &str = "QINGZHOU_TRAY_TEST_WINDOW";
#[cfg(all(windows, not(test)))]
const TRAY_WINDOW_TITLE: &str = "QINGZHOU_TRAY_WINDOW";
/// 通知图标回调消息
#[cfg(target_os = "windows")]
const WM_QZ_TRAY: u32 = 0x8000 + 2; // WM_APP + 2
#[cfg(target_os = "windows")]
const TRAY_UID: u32 = 1;

/* ================= Windows 实现 ================= */

#[cfg(target_os = "windows")]
#[allow(unused_imports)]
mod win {
    use super::*;
    use std::ffi::c_void;

    pub type HWND = *mut c_void;
    pub type HICON = *mut c_void;
    pub type HMENU = *mut c_void;
    pub type HINSTANCE = *mut c_void;
    pub type WPARAM = usize;
    pub type LPARAM = isize;
    pub type LRESULT = isize;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct POINT {
        pub x: i32,
        pub y: i32,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct MSG {
        pub hwnd: HWND,
        pub message: u32,
        pub wparam: WPARAM,
        pub lparam: LPARAM,
        pub time: u32,
        pub pt: POINT,
        pub l_private: u32,
    }
    #[repr(C)]
    pub struct WNDCLASSW {
        pub style: u32,
        pub lpfn_wnd_proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
        pub cb_cls_extra: i32,
        pub cb_wnd_extra: i32,
        pub h_instance: HINSTANCE,
        pub h_icon: HICON,
        pub h_cursor: *mut c_void,
        pub hbr_background: *mut c_void,
        pub lpsz_menu_name: *const u16,
        pub lpsz_class_name: *const u16,
    }
    #[repr(C)]
    pub struct NOTIFYICONDATAW {
        pub cb_size: u32,
        pub hwnd: HWND,
        pub u_id: u32,
        pub u_flags: u32,
        pub u_callback_message: u32,
        pub h_icon: HICON,
        pub sz_tip: [u16; 128],
        pub dw_state: u32,
        pub dw_state_mask: u32,
        pub sz_info: [u16; 256],
        pub u_timeout_or_version: u32,
        pub sz_info_title: [u16; 64],
        pub dw_info_flags: u32,
        pub guid_item: [u8; 16],
        pub h_balloon_icon: HICON,
    }

    pub const NIM_ADD: u32 = 0;
    pub const NIM_MODIFY: u32 = 1;
    pub const NIM_DELETE: u32 = 2;
    pub const NIM_SETVERSION: u32 = 4;
    pub const NIF_MESSAGE: u32 = 0x1;
    pub const NIF_ICON: u32 = 0x2;
    pub const NIF_TIP: u32 = 0x4;
    pub const NIF_SHOWTIP: u32 = 0x80;

    pub const WM_DESTROY: u32 = 0x0002;
    pub const WM_CLOSE: u32 = 0x0010;
    pub const WM_CONTEXTMENU: u32 = 0x007B;
    pub const NIN_SELECT: u32 = 0x0400;
    pub const NIN_KEYSELECT: u32 = 0x0401;
    pub const WM_LBUTTONUP: u32 = 0x0202;
    pub const WM_LBUTTONDBLCLK: u32 = 0x0203;
    pub const WM_RBUTTONUP: u32 = 0x0205;
    pub const WM_TIMER: u32 = 0x0113;
    /// 心跳周期 60 秒：兜底图标被 explorer 吞掉但 TaskbarCreated 没来的情况
    pub const TRAY_TIMER_ID: usize = 1;
    pub const TRAY_HEARTBEAT_MS: u32 = 60_000;

    pub const MF_STRING: u32 = 0x0000;
    pub const MF_SEPARATOR: u32 = 0x0800;
    pub const TPM_LEFTALIGN: u32 = 0x0000;
    pub const TPM_BOTTOMALIGN: u32 = 0x0020;
    pub const TPM_RETURNCMD: u32 = 0x0100;
    pub const TPM_NONOTIFY: u32 = 0x0080;

    pub const ID_SHOW: usize = 1001;
    pub const ID_LOCK: usize = 1002;
    pub const ID_HELP: usize = 1003;
    pub const ID_UPDATE: usize = 1004;
    pub const ID_QUIT: usize = 1005;

    pub const SM_CXSMICON: i32 = 49;
    pub const SM_CYSMICON: i32 = 50;
    pub const IMAGE_ICON: u32 = 1;
    pub const LR_DEFAULTCOLOR: u32 = 0;

    extern "system" {
        pub fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
        pub fn RegisterClassW(class: *const WNDCLASSW) -> u16;
        pub fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: HWND,
            menu: HMENU,
            instance: HINSTANCE,
            param: *mut c_void,
        ) -> HWND;
        pub fn DestroyWindow(hwnd: HWND) -> i32;
        pub fn DefWindowProcW(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT;
        pub fn GetMessageW(msg: *mut MSG, hwnd: HWND, min: u32, max: u32) -> i32;
        pub fn TranslateMessage(msg: *const MSG) -> i32;
        pub fn DispatchMessageW(msg: *const MSG) -> LRESULT;
        pub fn PostMessageW(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> i32;
        pub fn PostQuitMessage(exit_code: i32);
        pub fn SetTimer(hwnd: HWND, id_event: usize, elapse: u32, proc: *const c_void) -> usize;
        pub fn KillTimer(hwnd: HWND, id_event: usize) -> i32;

        pub fn Shell_NotifyIconW(message: u32, data: *mut NOTIFYICONDATAW) -> i32;

        pub fn CreatePopupMenu() -> HMENU;
        pub fn AppendMenuW(menu: HMENU, flags: u32, id: usize, text: *const u16) -> i32;
        pub fn DestroyMenu(menu: HMENU) -> i32;
        pub fn TrackPopupMenu(
            menu: HMENU,
            flags: u32,
            x: i32,
            y: i32,
            reserved: i32,
            hwnd: HWND,
            rect: *const c_void,
        ) -> i32;
        pub fn GetCursorPos(pt: *mut POINT) -> i32;
        pub fn SetForegroundWindow(hwnd: HWND) -> i32;
        pub fn GetForegroundWindow() -> HWND;
        pub fn IsWindowVisible(hwnd: HWND) -> i32;
        pub fn IsIconic(hwnd: HWND) -> i32;
        pub fn ShowWindowAsync(hwnd: HWND, command: i32) -> i32;

        pub fn RegisterWindowMessageW(name: *const u16) -> u32;
        pub fn GetSystemMetrics(index: i32) -> i32;
        pub fn LoadImageW(
            instance: HINSTANCE,
            name: *const u16,
            ty: u32,
            cx: i32,
            cy: i32,
            load: u32,
        ) -> *mut c_void;
        pub fn CreateIconIndirect(info: *const ICONINFO) -> HICON;
        pub fn DestroyIcon(icon: HICON) -> i32;
        pub fn CreateDIBSection(
            dc: *mut c_void,
            bmi: *const BITMAPINFOHEADER,
            usage: u32,
            bits: *mut *mut c_void,
            section: *mut c_void,
            offset: u32,
        ) -> *mut c_void;
        pub fn CreateBitmap(
            w: i32,
            h: i32,
            planes: u32,
            bits_per_pixel: u32,
            bits: *const c_void,
        ) -> *mut c_void;
        pub fn GetDC(hwnd: HWND) -> *mut c_void;
        pub fn ReleaseDC(hwnd: HWND, dc: *mut c_void) -> i32;
        pub fn DeleteObject(obj: *mut c_void) -> i32;
        pub fn GetLastError() -> u32;
    }

    #[repr(C)]
    pub struct ICONINFO {
        pub f_icon: i32,
        pub x_hotspot: u32,
        pub y_hotspot: u32,
        pub hbm_mask: *mut c_void,
        pub hbm_color: *mut c_void,
    }

    #[repr(C)]
    pub struct BITMAPINFOHEADER {
        pub bi_size: u32,
        pub bi_width: i32,
        pub bi_height: i32,
        pub bi_planes: u16,
        pub bi_bit_count: u16,
        pub bi_compression: u32,
        pub bi_size_image: u32,
        pub bi_x_pels: i32,
        pub bi_y_pels: i32,
        pub bi_clr_used: u32,
        pub bi_clr_important: u32,
    }

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 画一个 32bpp 图标：蓝色圆角方块 + 白色圆点，外围留透明边。
    ///
    /// 直接用 DIB section 写 BGRA，比 GDI 画字更可控，也不依赖字体。
    pub fn make_hicon(size: i32) -> HICON {
        unsafe {
            let bmi = BITMAPINFOHEADER {
                bi_size: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                bi_width: size,
                // DIB 高度写负数 = 自上而下，避免坐标翻转的坑
                bi_height: -size,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0, // BI_RGB
                bi_size_image: 0,
                bi_x_pels: 0,
                bi_y_pels: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let hdc = GetDC(std::ptr::null_mut());
            let hbm_color = CreateDIBSection(
                hdc,
                &bmi,
                0,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            ReleaseDC(std::ptr::null_mut(), hdc);
            if hbm_color.is_null() || bits.is_null() {
                return std::ptr::null_mut();
            }

            let n = (size * size) as usize;
            let px = std::slice::from_raw_parts_mut(bits as *mut u8, n * 4);
            let f = |v: i32| v as f32 / size as f32;

            let radius = 0.22f32;
            for y in 0..size {
                for x in 0..size {
                    let i = ((y * size + x) * 4) as usize;
                    // 归一化到 0..1，并把像素中心对齐，避免边缘锯齿太硬
                    let px_x = f(x) + 0.5 / size as f32;
                    let px_y = f(y) + 0.5 / size as f32;
                    // 圆角矩形：先算到四条边的距离，再判断是否在圆角区
                    let d_left = px_x;
                    let d_right = 1.0 - px_x;
                    let d_top = px_y;
                    let d_bottom = 1.0 - px_y;
                    let in_body = d_left > 0.04
                        && d_right > 0.04
                        && d_top > 0.04
                        && d_bottom > 0.04;
                    let corner_ok = if d_left < radius && d_top < radius {
                        (radius - d_left).powi(2) + (radius - d_top).powi(2) <= radius * radius
                    } else if d_right < radius && d_top < radius {
                        (radius - d_right).powi(2) + (radius - d_top).powi(2) <= radius * radius
                    } else if d_left < radius && d_bottom < radius {
                        (radius - d_left).powi(2) + (radius - d_bottom).powi(2) <= radius * radius
                    } else if d_right < radius && d_bottom < radius {
                        (radius - d_right).powi(2) + (radius - d_bottom).powi(2) <= radius * radius
                    } else {
                        true
                    };
                    let in_body = in_body && corner_ok;

                    // 白色圆点在中心偏左，右边一道弧，像一把「轻舟」的桨
                    let dot = (px_x - 0.40).powi(2) + (px_y - 0.50).powi(2) < 0.055;
                    let arc = {
                        let dx = px_x - 0.56;
                        let dy = px_y - 0.50;
                        let r = (dx * dx + dy * dy).sqrt();
                        (r - 0.155).abs() < 0.033 && dx > -0.02
                    };

                    let (b, g, r, a) = if !in_body {
                        (0u8, 0u8, 0u8, 0u8)
                    } else if dot || arc {
                        (255, 255, 255, 255)
                    } else {
                        // 竖向渐变：上浅下深，跟界面主色一致
                        let t = f(y);
                        let r = (0x2C as f32 + (0x1A as f32 - 0x2C as f32) * t) as u8;
                        let g = (0x6E as f32 + (0x45 as f32 - 0x6E as f32) * t) as u8;
                        let b = (0xF2 as f32 + (0xD8 as f32 - 0xF2 as f32) * t) as u8;
                        (b, g, r, 255)
                    };
                    px[i] = b; // BGRA
                    px[i + 1] = g;
                    px[i + 2] = r;
                    px[i + 3] = a;
                }
            }

            // 掩码位图：全 0 = 完全由 alpha 决定（32bpp 图标的常规做法）
            let mask_bits = vec![0u8; (((size + 15) / 16) * 2 * size) as usize];
            let hbm_mask = CreateBitmap(size, size, 1, 1, mask_bits.as_ptr() as *const c_void);

            let info = ICONINFO {
                f_icon: 1,
                x_hotspot: 0,
                y_hotspot: 0,
                hbm_mask,
                hbm_color,
            };
            let hicon = CreateIconIndirect(&info);
            // 位图归图标所有，创建成功后由 DestroyIcon 一起释放；
            // 但 CreateDIBSection / CreateBitmap 的句柄引用计数为 1，
            // 交给 ICONINFO 之后要各自 DeleteObject，否则泄漏 GDI 句柄。
            DeleteObject(hbm_color);
            DeleteObject(hbm_mask);
            hicon
        }
    }

    /// 用 exe 自带图标（安装包会嵌 32×32），拿不到再用画出来的。
    pub fn load_app_icon() -> HICON {
        unsafe {
            let cx = GetSystemMetrics(SM_CXSMICON);
            let cy = GetSystemMetrics(SM_CYSMICON);
            let inst = GetModuleHandleW(std::ptr::null());
            // IDI_APPLICATION 是系统兜底图标，这里只取资源 id 1（exe 图标）
            let h = LoadImageW(inst, 1usize as *const u16, IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR);
            if !h.is_null() {
                return h as HICON;
            }
            make_hicon(cx.max(16))
        }
    }
}

#[cfg(target_os = "windows")]
static TRAY_HWND: std::sync::atomic::AtomicPtr<std::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
/// 图标句柄只创建一次，全程复用。重建/心跳都用它，避免反复 LoadImage 泄漏 GDI 句柄。
#[cfg(target_os = "windows")]
static mut TRAY_HICON: win::HICON = std::ptr::null_mut();

// NOTIFYICON_VERSION_4 packs the icon ID in HIWORD(lParam).
#[cfg(any(target_os = "windows", test))]
fn tray_event(lparam: isize) -> u32 {
    (lparam as u32) & 0xffff
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn tray_wnd_proc(
    hwnd: win::HWND,
    msg: u32,
    wparam: win::WPARAM,
    lparam: win::LPARAM,
) -> win::LRESULT {
    use win::*;

    // 资源管理器重启 → 图标被系统丢掉，要重新挂回去。
    // 这个消息在任何一次 explorer 崩溃后都会来，不处理的话托盘里就空了。
    let taskbar_created = {
        static REG: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        *REG.get_or_init(|| RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()))
    };
    if msg == taskbar_created && taskbar_created != 0 {
        reinstall_icon(hwnd);
        return 0;
    }
    // 心跳兜底：TaskbarCreated 不一定每次任务栏刷新都发。
    if msg == WM_TIMER && wparam == TRAY_TIMER_ID {
        ensure_icon(hwnd);
        return 0;
    }

    match msg {
        WM_QZ_ACTIVATE => {
            // 另一个进程双击了图标，让我们把窗口叫出来。
            // 先通知 Windows 异步显示窗口，再让 egui 同步视图状态。
            ACTIVATE.store(true, Ordering::Relaxed);
            wake();
            0
        }
        WM_QZ_TRAY => {
            // 低字是鼠标事件类型
            match tray_event(lparam) {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_SELECT | NIN_KEYSELECT => {
                    send(TrayAction::TrayClick);
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    open_menu();
                }
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            // 我们自己发起的退出：停心跳、摘图标、销毁窗口、结束消息循环
            KillTimer(hwnd, TRAY_TIMER_ID);
            let mut nid = make_nid(hwnd);
            Shell_NotifyIconW(NIM_DELETE, &mut nid);
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            // 兜底：非正常关闭路径也要停心跳，免得定时器空转
            KillTimer(hwnd, TRAY_TIMER_ID);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// A popup has its own modal loop and may wait on a foreground input queue.
// Give it an owner on a separate thread so the tray endpoint keeps pumping.
#[cfg(windows)]
static MENU_OPEN: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
unsafe fn open_menu() {
    use win::*;
    if MENU_OPEN.swap(true, Ordering::AcqRel) {
        return;
    }
    let mut pt = POINT::default();
    GetCursorPos(&mut pt);
    let spawned = std::thread::Builder::new().name("qz-tray-menu".into()).spawn(move || {
        let owner = CreateWindowExW(0, wide("STATIC").as_ptr(), std::ptr::null(),
            0x80000000, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()), std::ptr::null_mut());
        if !owner.is_null() {
            show_menu(owner, pt);
            DestroyWindow(owner);
        }
        MENU_OPEN.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        MENU_OPEN.store(false, Ordering::Release);
    }
}

#[cfg(windows)]
unsafe fn show_menu(hwnd: win::HWND, pt: win::POINT) {
    use win::*;
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    AppendMenuW(menu, MF_STRING, ID_SHOW, wide("显示主界面").as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, ID_LOCK, wide("安全锁定").as_ptr());
    AppendMenuW(menu, MF_STRING, ID_HELP, wide("帮助与反馈").as_ptr());
    AppendMenuW(menu, MF_STRING, ID_UPDATE, wide("检查更新").as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, ID_QUIT, wide("退出").as_ptr());

    // 官方文档要求：弹出前必须把宿主窗口设为前台，
    // 否则点菜单外面菜单不消失（这是 shell 通知图标的经典坑）。
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    );
    // 菜单关掉后补一个空消息，把「菜单模式」收干净
    PostMessageW(hwnd, 0 /* WM_NULL */, 0, 0);
    DestroyMenu(menu);

    dispatch_menu_command(cmd as usize);
}

#[cfg(windows)]
fn dispatch_menu_command(cmd: usize) {
    use win::*;
    match cmd {
        ID_SHOW => send(TrayAction::Show),
        ID_LOCK => send(TrayAction::Lock),
        ID_HELP => send(TrayAction::Help),
        ID_UPDATE => send(TrayAction::Update),
        ID_QUIT => crate::app::quit_now(),
        _ => {}
    }
}

#[cfg(target_os = "windows")]
fn make_nid(hwnd: win::HWND) -> win::NOTIFYICONDATAW {
    let mut nid: win::NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cb_size = std::mem::size_of::<win::NOTIFYICONDATAW>() as u32;
    nid.hwnd = hwnd;
    nid.u_id = TRAY_UID;
    nid.u_flags = win::NIF_MESSAGE | win::NIF_ICON | win::NIF_TIP | win::NIF_SHOWTIP;
    nid.u_callback_message = WM_QZ_TRAY;
    // 关键：任何一次 NIM_ADD / NIM_MODIFY 都必须带图标。
    // 之前 TaskbarCreated 重建漏了这一句，explorer 重启后图标变空白。
    nid.h_icon = unsafe { TRAY_HICON };
    let tip = win::wide("轻舟远程");
    let n = tip.len().min(128);
    nid.sz_tip[..n].copy_from_slice(&tip[..n]);
    nid
}

/// 完整重装图标。explorer 重启后必须走这条：只 NIM_ADD 不够，
/// Vista+ 还要重新 NIM_SETVERSION，否则鼠标回调消息按老版本发，
/// 表现就是「图标在，但点不动」。先 DELETE 是为了幂等，重复 ADD 会出现两个图标。
#[cfg(target_os = "windows")]
unsafe fn reinstall_icon(hwnd: win::HWND) {
    use win::*;
    let mut old = make_nid(hwnd);
    Shell_NotifyIconW(NIM_DELETE, &mut old); // 图标可能已被系统清掉，失败无所谓

    let mut nid = make_nid(hwnd);
    if Shell_NotifyIconW(NIM_ADD, &mut nid) == 0 {
        READY.store(false, Ordering::Release);
        SetTimer(hwnd, TRAY_TIMER_ID, 1000, std::ptr::null());
        crate::app::log_line_raw("托盘图标重建失败（NIM_ADD）");
        return;
    }
    let mut nid_v = make_nid(hwnd);
    nid_v.u_flags = 0;
    nid_v.u_timeout_or_version = 4;
    Shell_NotifyIconW(NIM_SETVERSION, &mut nid_v);
    READY.store(true, Ordering::Release);
    SetTimer(hwnd, TRAY_TIMER_ID, TRAY_HEARTBEAT_MS, std::ptr::null());
    crate::app::log_line_raw("托盘图标已就绪");
}

/// 心跳：探测图标是否还在。NIM_MODIFY 对已存在的图标是幂等刷新，
/// 不闪烁；图标被吞掉时它会失败，这时才完整重装。
#[cfg(target_os = "windows")]
unsafe fn ensure_icon(hwnd: win::HWND) {
    use win::*;
    let mut nid = make_nid(hwnd);
    if Shell_NotifyIconW(NIM_MODIFY, &mut nid) == 0 {
        reinstall_icon(hwnd);
    } else {
        READY.store(true, Ordering::Release);
    }
}

/// 起托盘线程。只在 Windows 上真正干活；其它平台空实现。
#[cfg(target_os = "windows")]
pub fn init() {
    use win::*;
    let (tx, rx) = mpsc::channel::<TrayAction>();
    let _ = TX.set(tx);
    let _ = RX.set(std::sync::Mutex::new(rx));

    let (wake_tx, wake_rx) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new().name("qz-window-wake".into()).spawn(move || {
        while wake_rx.recv().is_ok() {
            reveal_window();
            if let Some(ctx) = CTX.get() {
                ctx.request_repaint();
            }
        }
    });
    if worker.is_err() {
        crate::app::log_line_raw("托盘唤醒线程启动失败");
        return;
    }
    let _ = WAKE.set(wake_tx);

    let spawned = std::thread::Builder::new()
        .name("qz-tray".into())
        .spawn(|| unsafe {
            let class = wide("QingzhouTrayWindow");
            let inst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: 0,
                lpfn_wnd_proc: Some(tray_wnd_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: inst,
                h_icon: std::ptr::null_mut(),
                h_cursor: std::ptr::null_mut(),
                hbr_background: std::ptr::null_mut(),
                lpsz_menu_name: std::ptr::null(),
                lpsz_class_name: class.as_ptr(),
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                wide(TRAY_WINDOW_TITLE).as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                inst,
                std::ptr::null_mut(),
            );
            if hwnd.is_null() {
                crate::app::log_line_raw(&format!(
                    "托盘窗口创建失败（GetLastError={}）",
                    GetLastError()
                ));
                return;
            }
            TRAY_HWND.store(hwnd, Ordering::Release);

            TRAY_HICON = load_app_icon();
            // Explorer may still be starting. Keep the activation window and timer alive.
            reinstall_icon(hwnd);
            ALIVE.store(true, Ordering::Release);
            crate::app::log_line_raw("托盘消息窗口已启动（60 秒心跳）");

            // 自己的消息泵：菜单、鼠标、TaskbarCreated 全在这一条线程上处理
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if !TRAY_HICON.is_null() {
                DestroyIcon(TRAY_HICON);
                TRAY_HICON = std::ptr::null_mut();
            }
            TRAY_HWND.store(std::ptr::null_mut(), Ordering::Release);
            ALIVE.store(false, Ordering::Release);
            READY.store(false, Ordering::Relaxed);
        });

    if spawned.is_err() {
        crate::app::log_line_raw("托盘线程启动失败");
    }
}

#[cfg(not(target_os = "windows"))]
pub fn init() {
    let (tx, rx) = mpsc::channel::<TrayAction>();
    let _ = TX.set(tx);
    let _ = RX.set(std::sync::Mutex::new(rx));
}

/// 让托盘线程自己收摊：PostMessage(WM_CLOSE) → 它执行 NIM_DELETE + DestroyWindow。
///
/// 最多等 600ms，等不到也不再等——`process::exit` 马上就来，
/// 残留图标会被系统在鼠标划过通知区域时回收。宁可少等，也不能让「退出」看起来卡住。
#[cfg(target_os = "windows")]
pub fn shutdown() {
    if !ALIVE.load(Ordering::Acquire) {
        return;
    }
    unsafe {
        let hwnd = TRAY_HWND.load(Ordering::Acquire);
        if hwnd.is_null() {
            return;
        }
        win::PostMessageW(hwnd, win::WM_CLOSE, 0, 0);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(600);
    while std::time::Instant::now() < deadline {
        if !ALIVE.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    crate::app::log_line_raw("托盘线程未在 600ms 内退出，继续退出流程");
}

#[cfg(not(target_os = "windows"))]
pub fn shutdown() {}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_legacy_and_version_four_tray_events() {
        for event in [0x0202, 0x0203, 0x007b, 0x0400, 0x0401] {
            assert_eq!(super::tray_event(event), event as u32);
            assert_eq!(super::tray_event((1 << 16) | event), event as u32);
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "requires an interactive Windows desktop with Explorer"]
    fn shell_callbacks_restore_a_hidden_window() {
        use super::{win::*, *};
        use std::{ptr, time::{Duration, Instant}};
        extern "system" {
            fn PeekMessageW(msg: *mut MSG, hwnd: HWND, min: u32, max: u32, remove: u32) -> i32;
            fn ShowWindow(hwnd: HWND, command: i32) -> i32;
            fn FindWindowExW(parent: HWND, after: HWND, class: *const u16, title: *const u16) -> HWND;
            fn GetWindowThreadProcessId(hwnd: HWND, pid: *mut u32) -> u32;
        }
        fn wait_for(label: &str, mut condition: impl FnMut() -> bool) {
            let start = Instant::now();
            while !condition() {
                assert!(start.elapsed() < Duration::from_secs(4), "timed out: {label}");
                std::thread::sleep(Duration::from_millis(5));
            }
            eprintln!("{label}: {:?}", start.elapsed());
        }
        // Quit must terminate even without an egui frame. Run the real quit path
        // in a child test harness with its own data directory and test-only tray title.
        const CHILD: &str = "QZ_TRAY_QUIT_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let dir = std::env::temp_dir().join(format!("qz-tray-test-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "tray::tests::shell_callbacks_restore_a_hidden_window", "--nocapture"])
                .env(CHILD, "1").env("LOCALAPPDATA", &dir).status().unwrap();
            let logged_quit = std::fs::read_to_string(dir.join("轻舟远程").join("启动日志.txt"))
                .unwrap_or_default().contains("=== 进程退出 ===");
            std::fs::remove_dir_all(dir).unwrap();
            assert!(result.success() && logged_quit, "test child did not complete the Quit path: {result}");
            return;
        }
        // Also bound a regression that deadlocks a synchronous Win32 call in this child.
        std::thread::spawn(|| { std::thread::sleep(Duration::from_secs(25)); std::process::exit(124); });
        unsafe {
            init();
            wait_for("shell icon ready before main HWND", is_ready);
            let tray = TRAY_HWND.load(Ordering::Acquire);
            assert_ne!(PostMessageW(tray, WM_QZ_ACTIVATE, 0, 0), 0);
            wait_for("activation queued before UI startup", take_activate_request);
            let window = CreateWindowExW(0, wide("STATIC").as_ptr(), wide("Qingzhou tray test").as_ptr(),
                0, 0, 0, 64, 64, ptr::null_mut(), ptr::null_mut(), GetModuleHandleW(ptr::null()), ptr::null_mut());
            assert!(!window.is_null());
            MAIN_WINDOW.set(window as isize).unwrap();
            for (msg, param, minimized) in [(WM_QZ_TRAY, ((TRAY_UID << 16) | WM_LBUTTONDBLCLK) as isize, false),
                (WM_QZ_TRAY, ((TRAY_UID << 16) | NIN_KEYSELECT) as isize, true), (WM_QZ_ACTIVATE, 0, false)] {
                ShowWindow(window, if minimized { 6 } else { 0 });
                assert!(IsWindowVisible(window) == 0 || IsIconic(window) != 0);
                assert_ne!(PostMessageW(tray, msg, 0, param), 0);
                // Deliberately do not pump this window until the action reaches the app queue.
                wait_for("tray delivered while UI stalled", || if msg == WM_QZ_ACTIVATE {
                    take_activate_request()
                } else { try_recv() == Some(TrayAction::TrayClick) });
                wait_for("root visible and restored", || {
                    let mut event: MSG = std::mem::zeroed();
                    while PeekMessageW(&mut event, ptr::null_mut(), 0, 0, 1) != 0 {
                        TranslateMessage(&event);
                        DispatchMessageW(&event);
                    }
                    IsWindowVisible(window) != 0 && IsIconic(window) == 0
                });
            }
            ShowWindow(window, 0);
            assert_ne!(PostMessageW(tray, WM_QZ_TRAY, 0, ((TRAY_UID << 16) | WM_CONTEXTMENU) as isize), 0);
            wait_for("native popup opened", || {
                let class = wide("#32768");
                let mut candidate = ptr::null_mut();
                loop {
                    candidate = FindWindowExW(ptr::null_mut(), candidate, class.as_ptr(), ptr::null());
                    if candidate.is_null() { return false; }
                    let mut pid = 0;
                    GetWindowThreadProcessId(candidate, &mut pid);
                    if pid == std::process::id() && IsWindowVisible(candidate) != 0 {
                        return true;
                    }
                }
            });
            assert_ne!(PostMessageW(tray, WM_QZ_ACTIVATE, 0, 0), 0);
            wait_for("activation while popup open and UI stalled", take_activate_request);
            // Exercise the same command returned by TrackPopupMenu, with the
            // UI thread still asleep. The parent verifies that the process exits.
            std::thread::spawn(|| dispatch_menu_command(ID_QUIT));
            std::thread::sleep(Duration::from_secs(4));
            panic!("Quit required a UI frame");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn notify_icon_layout_matches_windows_sdk() {
        use super::win::NOTIFYICONDATAW;
        let (size, version_offset) = if cfg!(target_pointer_width = "64") {
            (976, 816)
        } else {
            (956, 800)
        };
        assert_eq!(std::mem::size_of::<NOTIFYICONDATAW>(), size);
        assert_eq!(std::mem::offset_of!(NOTIFYICONDATAW, u_timeout_or_version), version_offset);
    }
}
