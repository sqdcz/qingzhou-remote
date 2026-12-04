//! Win32 实现：BitBlt 抓屏 + SendInput 注入。
//!
//! 全部走 `#[link(name = "user32")]` / `#[link(name = "gdi32")]`，
//! 不依赖 windows-rs（那个 crate 编译一次要几十秒，我们用到的只有十余个函数）。
//!
//! 抓屏用虚拟屏幕（SM_XVIRTUALSCREEN 等），多显示器能一次抓全；
//! 注入的坐标也是虚拟屏幕坐标，和协议里"整屏坐标系"一致。

use std::ffi::c_void;

use qzoj_proto::{InputKind, MouseButton, MouseKind};

use super::{Capturer, Injector, RawFrame};

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels: i32,
    y_pels: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct MouseInput {
    dx: i32,
    dy: i32,
    mouse_data: u32,
    flags: u32,
    time: u32,
    extra: usize,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyInput {
    vk: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}

#[repr(C)]
union InputUnion {
    mouse: MouseInput,
    key: KeyInput,
    _pad: [u8; 32],
}

#[repr(C)]
struct Input {
    kind: u32,
    u: InputUnion,
}

#[link(name = "user32")]
extern "system" {
    fn GetDC(hwnd: *mut c_void) -> *mut c_void;
    fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    fn SetCursorPos(x: i32, y: i32) -> i32;
    fn SystemParametersInfoW(action: u32, param: u32, out: *mut c_void, win_ini: u32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn CreateCompatibleBitmap(hdc: *mut c_void, w: i32, h: i32) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, obj: *mut c_void) -> *mut c_void;
    fn BitBlt(dst: *mut c_void, x: i32, y: i32, w: i32, h: i32, src: *mut c_void, sx: i32, sy: i32, rop: u32) -> i32;
    fn GetDIBits(hdc: *mut c_void, bmp: *mut c_void, start: u32, lines: u32, bits: *mut c_void, bi: *mut BitmapInfo, usage: u32) -> i32;
    fn DeleteObject(obj: *mut c_void) -> i32;
    fn DeleteDC(hdc: *mut c_void) -> i32;
}

const SM_XVIRTUALSCREEN: i32 = 76;
const SM_YVIRTUALSCREEN: i32 = 77;
const SM_CXVIRTUALSCREEN: i32 = 78;
const SM_CYVIRTUALSCREEN: i32 = 79;
const SRCCOPY: u32 = 0x00CC_0020;
const BI_RGB: u32 = 0;
const INPUT_MOUSE: u32 = 0;
const INPUT_KEYBOARD: u32 = 1;
const MOUSEEVENTF_MOVE: u32 = 0x0001;
const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
const MOUSEEVENTF_WHEEL: u32 = 0x0800;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const KEYEVENTF_UNICODE: u32 = 0x0004;

pub struct WinCapturer {
    w: i32,
    h: i32,
}

impl WinCapturer {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if w <= 0 || h <= 0 {
                return Err("拿不到屏幕尺寸".into());
            }
            Ok(Self { w, h })
        }
    }
}

impl Capturer for WinCapturer {
    fn grab(&mut self) -> Result<RawFrame, String> {
        unsafe {
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            let ox = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let oy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            if w <= 0 || h <= 0 {
                return Err("虚拟屏幕尺寸为 0".into());
            }
            self.w = w;
            self.h = h;

            let screen = GetDC(std::ptr::null_mut());
            if screen.is_null() {
                return Err("GetDC 失败".into());
            }
            let mem = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp);
            let ok = BitBlt(mem, 0, 0, w, h, screen, ox, oy, SRCCOPY);
            if ok == 0 {
                SelectObject(mem, old);
                DeleteObject(bmp);
                DeleteDC(mem);
                ReleaseDC(std::ptr::null_mut(), screen);
                return Err("BitBlt 失败".into());
            }

            let mut bi = BitmapInfo {
                header: BitmapInfoHeader {
                    size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    width: w,
                    // 负高度 = 自上而下，省一次翻转
                    height: -h,
                    planes: 1,
                    bit_count: 32,
                    compression: BI_RGB,
                    size_image: 0,
                    x_pels: 0,
                    y_pels: 0,
                    clr_used: 0,
                    clr_important: 0,
                },
                colors: [0],
            };
            // Windows 的 32 位 DIB 在内存里就是 BGRA，和 GL 的纹理顺序一致
            let mut buf = vec![0u8; (w * h * 4) as usize];
            let lines = GetDIBits(mem, bmp, 0, h as u32, buf.as_mut_ptr() as *mut c_void, &mut bi, 0);

            SelectObject(mem, old);
            DeleteObject(bmp);
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);

            if lines == 0 {
                return Err("GetDIBits 失败".into());
            }
            // BGRA -> RGBA
            for px in buf.chunks_exact_mut(4) {
                px.swap(0, 2);
                px[3] = 255;
            }
            Ok(RawFrame { width: w as u32, height: h as u32, pixels: buf })
        }
    }

    fn size(&mut self) -> (u32, u32) {
        unsafe {
            (
                GetSystemMetrics(SM_CXVIRTUALSCREEN) as u32,
                GetSystemMetrics(SM_CYVIRTUALSCREEN) as u32,
            )
        }
    }

    fn backend(&self) -> &'static str {
        "GDI"
    }
}

pub struct WinInjector;

impl WinInjector {
    pub fn new() -> Result<Self, String> {
        Ok(Self)
    }
}

fn send(input: Input) {
    unsafe {
        SendInput(1, &input, std::mem::size_of::<Input>() as i32);
    }
}

fn mouse(flags: u32, data: u32) {
    send(Input {
        kind: INPUT_MOUSE,
        u: InputUnion { mouse: MouseInput { dx: 0, dy: 0, mouse_data: data, flags: flags | MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, time: 0, extra: 0 } },
    });
}

impl Injector for WinInjector {
    fn inject(&mut self, ev: &InputKind) -> Result<(), String> {
        unsafe {
            match ev {
                InputKind::Mouse { x, y, action } => {
                    let (vw, vh) = (
                        GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
                        GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
                    );
                    // SendInput 要求归一化到 0..65535
                    let nx = ((*x as i64 * 65535) / vw as i64).clamp(0, 65535) as u32;
                    let ny = ((*y as i64 * 65535) / vh as i64).clamp(0, 65535) as u32;
                    let abs = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
                    match action {
                        // 移动用 SetCursorPos 而不是 SendInput。
                        //
                        // SendInput 受 UIPI 限制：当前前台窗口如果是管理员权限进程，
                        // 非提权的我们会注入失败，而且是**静默失败**——手机这边照常
                        // 画光标，电脑那边一动不动，看起来就是"控制不了"。
                        // SetCursorPos 是直接设光标位置，不受这条限制。
                        MouseKind::Move => {
                            SetCursorPos(*x, *y);
                        }
                        MouseKind::Down(b) | MouseKind::Up(b) => {
                            // 先确保光标在目标位置，再发按键
                            SetCursorPos(*x, *y);
                            let _ = (nx, ny, abs);
                            let f = match (b, matches!(action, MouseKind::Down(_))) {
                                (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
                                (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
                                (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
                                (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
                                (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
                                (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
                            };
                            send(Input {
                                kind: INPUT_MOUSE,
                                u: InputUnion { mouse: MouseInput { dx: 0, dy: 0, mouse_data: 0, flags: f, time: 0, extra: 0 } },
                            });
                        }
                        MouseKind::Wheel(dy) => {
                            let _ = nx;
                            // 一格 120
                            send(Input {
                                kind: INPUT_MOUSE,
                                u: InputUnion { mouse: MouseInput { dx: 0, dy: 0, mouse_data: (*dy as i32 * 120) as u32, flags: MOUSEEVENTF_WHEEL, time: 0, extra: 0 } },
                            });
                        }
                    }
                }
                InputKind::Key { code, down } => {
                    send(Input {
                        kind: INPUT_KEYBOARD,
                        u: InputUnion { key: KeyInput { vk: *code as u16, scan: 0, flags: if *down { 0 } else { KEYEVENTF_KEYUP }, time: 0, extra: 0 } },
                    });
                }
                InputKind::Text(s) => {
                    // Unicode 方式发送，中文也能进
                    for unit in s.encode_utf16() {
                        send(Input {
                            kind: INPUT_KEYBOARD,
                            u: InputUnion { key: KeyInput { vk: 0, scan: unit, flags: KEYEVENTF_UNICODE, time: 0, extra: 0 } },
                        });
                        send(Input {
                            kind: INPUT_KEYBOARD,
                            u: InputUnion { key: KeyInput { vk: 0, scan: unit, flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, time: 0, extra: 0 } },
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn backend(&self) -> &'static str {
        "SendInput"
    }
}

#[allow(dead_code)]
fn _unused() {
    // 保留一个暂时没用到但排查问题会用的 API
    unsafe {
        let mut t = 0u32;
        SystemParametersInfoW(0x0010, 0, &mut t as *mut u32 as *mut c_void, 0);
    }
}

/// 枚举显示器数量（Windows）
pub fn display_count() -> u8 {
    use std::ffi::c_void;
    extern "system" {
        fn EnumDisplayMonitors(
            hdc: *mut c_void,
            clip: *mut c_void,
            // 第 4 个参数是 LPARAM（指针宽度）。之前写成 i32，在 64 位 Windows 上
            // 会把指针截断成 32 位，回调里当成 *mut u32 写入就崩溃 —— 这就是
            // 「一进设置就闪退」的真凶（设置页会调 display_count）。
            callback: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> i32,
            data: *mut c_void,
        ) -> i32;
    }
    unsafe extern "system" fn count_monitor(
        _hmon: *mut c_void, _hdc: *mut c_void, _rect: *mut c_void, data: *mut c_void,
    ) -> i32 {
        let p = data as *mut u32;
        if !p.is_null() { *p += 1; }
        1 // 继续枚举
    }
    let mut n: u32 = 0;
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            count_monitor,
            &mut n as *mut u32 as *mut c_void,
        );
    }
    // 兜底：枚举异常导致结果为 0 时按 1 个屏处理，不影响设置页显示
    let count = n.min(u8::MAX as u32) as u8;
    if count == 0 { 1 } else { count }
}

/// 把主窗口强行提到最前（托盘点了「显示主界面」时用）。
///
/// 为什么单靠 egui 的 `ViewportCommand::Focus` 不够：
/// Windows 有前台锁定规则——不是当前前台的进程调用 `SetForegroundWindow`
/// 会被系统忽略，任务栏按钮闪一下但窗口不上来。用户看到的就是"点了没反应"。
///
/// 这里的组合拳是标准做法：
///   1. 最小化就先 `ShowWindow(SW_RESTORE)`
///   2. `SetWindowPos` 置顶再取消置顶，绕过前台锁
///   3. 最后 `SetForegroundWindow` 拿焦点
pub fn force_foreground() {
    use std::ffi::c_void;

    type HWND = *mut c_void;
    const SW_RESTORE: i32 = 9;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const HWND_TOPMOST: HWND = -1isize as HWND;
    const HWND_NOTOPMOST: HWND = -2isize as HWND;

    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> HWND;
        fn IsIconic(hwnd: HWND) -> i32;
        fn ShowWindow(hwnd: HWND, cmd: i32) -> i32;
        fn SetForegroundWindow(hwnd: HWND) -> i32;
        fn SetWindowPos(
            hwnd: HWND,
            insert_after: HWND,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    let title: Vec<u16> = "轻舟远程\0".encode_utf16().collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        SetForegroundWindow(hwnd);
        // 有些系统上焦点还是抢不过来，补一次带激活的置顶
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// 把本进程的窗口从屏幕采集里排除掉。
///
/// 不这样做会出一个很难看的问题：被控端一旦开始共享，界面会切到一块
/// 黑底的「正在共享」面板，而采集器抓的是整个屏幕——于是主控端看到的
/// 就是这块黑面板本身，等于看黑屏。实测（手机连电脑）就是这么黑掉的。
///
/// `WDA_EXCLUDEFROMCAPTURE` 是 Win10 2004+ 的能力：窗口对用户照常显示，
/// 但 DWM 在 BitBlt / DXGI 捕获时会把它当透明。旧系统上会失败（返回 0），
/// 这里不报错也不影响主流程——那时至少还能看见桌面，只是多一块面板。
pub fn exclude_self_from_capture(on: bool) {
    use std::ffi::c_void;
    extern "system" {
        fn EnumWindows(
            cb: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
            lparam: *mut c_void,
        ) -> i32;
        fn GetWindowThreadProcessId(h: *mut c_void, pid: *mut u32) -> u32;
        fn IsWindowVisible(h: *mut c_void) -> i32;
        fn SetWindowDisplayAffinity(h: *mut c_void, affinity: u32) -> i32;
    }
    const WDA_NONE: u32 = 0x0;
    const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;

    let me = std::process::id();

    unsafe extern "system" fn pick(h: *mut c_void, data: *mut c_void) -> i32 {
        // data 指向 [u64; 2]：第 0 格是本进程 pid，第 1 格用来回填 hwnd
        let p = data as *mut u64;
        let me = *p;
        let mut pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
        }
        if pid as u64 == me && IsWindowVisible(h) != 0 {
            unsafe {
                *p.add(1) = h as u64;
            }
            return 0; // 找到即停止枚举
        }
        1
    }

    // data 前 4 字节放 pid，后面 8 字节放找到的 hwnd
    let mut buf = [0u64; 2];
    buf[0] = me as u64;
    unsafe {
        EnumWindows(pick, buf.as_mut_ptr() as *mut c_void);
    }
    let hwnd = buf[1] as *mut c_void;
    if hwnd.is_null() {
        return;
    }
    let aff = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    unsafe {
        SetWindowDisplayAffinity(hwnd, aff);
    }
}
