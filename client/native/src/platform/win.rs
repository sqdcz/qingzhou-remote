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
    fn GetCursorInfo(info: *mut CursorInfo) -> i32;
    fn GetIconInfo(cursor: *mut c_void, info: *mut IconInfo) -> i32;
    fn DrawIconEx(dc: *mut c_void, x: i32, y: i32, cursor: *mut c_void, w: i32, h: i32, step: u32, brush: *mut c_void, flags: u32) -> i32;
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
const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
const MOUSEEVENTF_WHEEL: u32 = 0x0800;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const KEYEVENTF_UNICODE: u32 = 0x0004;

#[repr(C)]
struct CursorInfo {
    size: u32,
    flags: u32,
    cursor: *mut c_void,
    x: i32,
    y: i32,
}

#[repr(C)]
struct IconInfo {
    is_icon: i32,
    hotspot_x: u32,
    hotspot_y: u32,
    mask: *mut c_void,
    color: *mut c_void,
}

unsafe fn draw_cursor(dc: *mut c_void, ox: i32, oy: i32) {
    let mut cursor: CursorInfo = std::mem::zeroed();
    cursor.size = std::mem::size_of::<CursorInfo>() as u32;
    if GetCursorInfo(&mut cursor) == 0 || cursor.flags != 1 { return; }
    draw_cursor_icon(dc, cursor.cursor, cursor.x - ox, cursor.y - oy);
}

unsafe fn draw_cursor_icon(dc: *mut c_void, cursor: *mut c_void, x: i32, y: i32) {
    let mut icon: IconInfo = std::mem::zeroed();
    if GetIconInfo(cursor, &mut icon) == 0 { return; }
    DrawIconEx(dc, x - icon.hotspot_x as i32, y - icon.hotspot_y as i32,
        cursor, 0, 0, 0, std::ptr::null_mut(), 3);
    if !icon.mask.is_null() { DeleteObject(icon.mask); }
    if !icon.color.is_null() { DeleteObject(icon.color); }
}

mod cursor;
pub use cursor::sample_cursor;

pub struct WinCapturer {
    w: i32,
    h: i32,
    embed_cursor: bool,
}

impl WinCapturer {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if w <= 0 || h <= 0 {
                return Err("拿不到屏幕尺寸".into());
            }
            Ok(Self { w, h, embed_cursor: true })
        }
    }
}

impl Capturer for WinCapturer {
    fn cursor_embedded(&self) -> bool { self.embed_cursor }
    fn separate_cursor(&mut self) -> bool { self.embed_cursor = false; true }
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
            // Include layered windows so visible hit targets are also visible to the viewer.
            const CAPTUREBLT: u32 = 0x4000_0000;
            let mut ok = BitBlt(mem, 0, 0, w, h, screen, ox, oy, SRCCOPY | CAPTUREBLT);
            if ok == 0 {
                ok = BitBlt(mem, 0, 0, w, h, screen, ox, oy, SRCCOPY);
            }
            if ok == 0 {
                SelectObject(mem, old);
                DeleteObject(bmp);
                DeleteDC(mem);
                ReleaseDC(std::ptr::null_mut(), screen);
                return Err("BitBlt 失败".into());
            }

            if self.embed_cursor { draw_cursor(mem, ox, oy); }
            // GetDIBits requires a bitmap deselected from its DC.
            SelectObject(mem, old);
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

pub struct WinInjector {
    held: Vec<MouseButton>,
    held_keys: Vec<u16>,
}

impl WinInjector {
    pub fn new() -> Result<Self, String> {
        Ok(Self { held: Vec::new(), held_keys: Vec::new() })
    }

    fn button(&mut self, button: MouseButton, down: bool, deliver: impl FnOnce(Input) -> Result<(), String>) -> Result<(), String> {
        deliver(button_input(button, down))?;
        self.held.retain(|held| *held != button);
        if down { self.held.push(button); }
        Ok(())
    }

    fn mouse_at(&mut self, x: i32, y: i32, action: &MouseKind,
        position: impl FnOnce(i32, i32) -> Result<(), String>, deliver: impl FnOnce(Input) -> Result<(), String>) -> Result<(), String> {
        if let Err(error) = position(x, y) {
            if let MouseKind::Up(button) = action {
                if self.held.contains(button) { self.button(*button, false, deliver)?; }
            }
            return Err(error);
        }
        match action {
            MouseKind::Move => Ok(()),
            MouseKind::Down(b) | MouseKind::Up(b) => self.button(*b, matches!(action, MouseKind::Down(_)), deliver),
            MouseKind::Wheel(dy) => deliver(Input {
                kind: INPUT_MOUSE,
                u: InputUnion { mouse: MouseInput { mouse_data: dy.saturating_mul(120) as u32, flags: MOUSEEVENTF_WHEEL, ..Default::default() } },
            }),
        }
    }

    fn key(&mut self, key: u16, down: bool, deliver: impl FnOnce(Input) -> Result<(), String>) -> Result<(), String> {
        deliver(key_input(key, down))?;
        self.held_keys.retain(|held| *held != key);
        if down { self.held_keys.push(key); }
        Ok(())
    }

    fn release_held_input(&mut self, mut deliver: impl FnMut(Input) -> Result<(), String>) {
        for button in self.held.drain(..) { let _ = deliver(button_input(button, false)); }
        for key in self.held_keys.drain(..).rev() { let _ = deliver(key_input(key, false)); }
    }
}

fn button_input(button: MouseButton, down: bool) -> Input {
    let flags = match (button, down) {
        (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
        (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
        (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
    };
    Input { kind: INPUT_MOUSE, u: InputUnion { mouse: MouseInput { flags, ..Default::default() } } }
}

fn key_input(vk: u16, down: bool) -> Input {
    Input {
        kind: INPUT_KEYBOARD,
        u: InputUnion { key: KeyInput { vk, scan: 0, flags: if down { 0 } else { KEYEVENTF_KEYUP }, time: 0, extra: 0 } },
    }
}

impl Drop for WinInjector {
    fn drop(&mut self) {
        self.release_held_input(send);
    }
}

fn send(input: Input) -> Result<(), String> {
    if unsafe { SendInput(1, &input, std::mem::size_of::<Input>() as i32) } == 1 {
        Ok(())
    } else {
        Err(format!("SendInput 失败：{}", std::io::Error::last_os_error()))
    }
}

fn desktop_coordinate(pixel: i32, origin: i32, extent: i32) -> i32 {
    origin.saturating_add(pixel.clamp(0, extent.max(1) - 1))
}

impl Injector for WinInjector {
    fn inject(&mut self, ev: &InputKind) -> Result<(), String> {
        unsafe {
            match ev {
                InputKind::Mouse { x, y, action } => {
                    let dx = desktop_coordinate(*x, GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN));
                    let dy = desktop_coordinate(*y, GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
                    self.mouse_at(dx, dy, action, |x, y| {
                        if SetCursorPos(x, y) != 0 { Ok(()) } else {
                            Err(format!("SetCursorPos 失败：{}", std::io::Error::last_os_error()))
                        }
                    }, send)?;
                }
                InputKind::Key { code, down } => {
                    self.key(*code as u16, *down, send)?;
                }
                InputKind::Text(s) => {
                    // Unicode 方式发送，中文也能进
                    for unit in s.encode_utf16() {
                        send(Input {
                            kind: INPUT_KEYBOARD,
                            u: InputUnion { key: KeyInput { vk: 0, scan: unit, flags: KEYEVENTF_UNICODE, time: 0, extra: 0 } },
                        })?;
                        send(Input {
                            kind: INPUT_KEYBOARD,
                            u: InputUnion { key: KeyInput { vk: 0, scan: unit, flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, time: 0, extra: 0 } },
                        })?;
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

#[cfg(test)]
mod pointer_tests {
    use super::*;

    #[test]
    fn virtual_desktop_maps_both_edges_and_negative_origin() {
        assert_eq!(desktop_coordinate(-1, -2560, 6400), -2560);
        assert_eq!(desktop_coordinate(2560, -2560, 6400), 0);
        assert_eq!(desktop_coordinate(6500, -2560, 6400), 3839);
    }

    #[test]
    fn move_and_click_apply_to_isolated_pointer_backend() {
        let mut injector = WinInjector::new().unwrap();
        let mut point = (0, 0);
        let mut flags = Vec::new();
        for action in [MouseKind::Move, MouseKind::Down(MouseButton::Left), MouseKind::Up(MouseButton::Left)] {
            injector.mouse_at(-56, 132, &action,
                |x, y| { point = (x, y); Ok(()) },
                |input| { flags.push(unsafe { input.u.mouse.flags }); Ok(()) }).unwrap();
        }
        assert_eq!(point, (-56, 132));
        assert_eq!(flags, [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP]);
        assert!(injector.held.is_empty());
    }

    #[test]
    fn disconnect_releases_only_successful_unmatched_downs() {
        for _ in 0..1024 {
            let mut injector = WinInjector::new().unwrap();
            injector.button(MouseButton::Middle, true, |_| Err("denied".into())).unwrap_err();
            for button in [MouseButton::Left, MouseButton::Right, MouseButton::Right] {
                injector.button(button, true, |_| Ok(())).unwrap();
            }
            injector.button(MouseButton::Left, false, |_| Ok(())).unwrap();
            let mut flags = Vec::new();
            injector.release_held_input(|input| { flags.push(unsafe { input.u.mouse.flags }); Ok(()) });
            assert_eq!(flags, [MOUSEEVENTF_RIGHTUP]);
        }
    }

    #[test]
    fn losing_cursor_access_still_releases_a_held_button() {
        let mut injector = WinInjector::new().unwrap();
        injector.button(MouseButton::Left, true, |_| Ok(())).unwrap();
        let mut flags = Vec::new();
        injector.mouse_at(0, 0, &MouseKind::Up(MouseButton::Left),
            |_, _| Err("desktop unavailable".into()),
            |input| { flags.push(unsafe { input.u.mouse.flags }); Ok(()) }).unwrap_err();
        assert_eq!(flags, [MOUSEEVENTF_LEFTUP]);
        assert!(injector.held.is_empty());
    }

    #[test]
    fn disconnect_releases_keys_in_reverse_order() {
        let mut injector = WinInjector::new().unwrap();
        injector.key(0x12, true, |_| Err("denied".into())).unwrap_err();
        for key in [0x10, 0x11, 0x43, 0x43] {
            injector.key(key, true, |_| Ok(())).unwrap();
        }
        injector.key(0x11, false, |_| Ok(())).unwrap();
        let mut released = Vec::new();
        injector.release_held_input(|input| {
            let key = unsafe { input.u.key };
            assert_eq!(key.flags, KEYEVENTF_KEYUP);
            released.push(key.vk);
            Ok(())
        });
        assert_eq!(released, [0x43, 0x10]);
    }

    // A one-pixel cursor with a nonzero hotspot detects offset and DPI rescaling.
    #[test]
    fn gdi_draws_cursor_hotspot_at_the_requested_frame_pixel() {
        #[link(name = "user32")]
        extern "system" {
            fn CreateCursor(instance: *mut c_void, x: i32, y: i32, w: i32, h: i32, and_mask: *const u8, xor_mask: *const u8) -> *mut c_void;
            fn DestroyCursor(cursor: *mut c_void) -> i32;
        }
        #[link(name = "gdi32")]
        extern "system" {
            fn PatBlt(dc: *mut c_void, x: i32, y: i32, w: i32, h: i32, rop: u32) -> i32;
            fn SetPixelV(dc: *mut c_void, x: i32, y: i32, color: u32) -> i32;
            fn GetPixel(dc: *mut c_void, x: i32, y: i32) -> u32;
        }
        unsafe {
            let mut and_mask = [0xff; 128];
            let mut xor_mask = [0; 128];
            // (5, 7) in a 32x32 one-bit bitmap.
            and_mask[7 * 4] &= !0x04;
            xor_mask[7 * 4] = 0x06; // white at (5,7), invert at (6,7)
            and_mask[7 * 4] &= !0x01; // black at (7,7)
            let cursor = CreateCursor(std::ptr::null_mut(), 5, 7, 32, 32, and_mask.as_ptr(), xor_mask.as_ptr());
            assert!(!cursor.is_null());
            let extracted = cursor::read_shape(cursor).expect("extract private GDI cursor");
            assert_eq!((extracted.width, extracted.height, extracted.hot_x, extracted.hot_y), (32, 32, 5, 7));
            let pixel = (7 * 32 + 5) * 4;
            assert_eq!(&extracted.rgba[pixel..pixel+4], &[255, 255, 255, 255]);
            assert_eq!(extracted.rgba[pixel-1], 0);
            let screen = GetDC(std::ptr::null_mut());
            let dc = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, 64, 64);
            let old = SelectObject(dc, bitmap);
            let cleared = PatBlt(dc, 0, 0, 64, 64, 0x42); // BLACKNESS
            draw_cursor_icon(dc, cursor, 26, 33);
            // Compare all 1024 pixels over a nonuniform color background against GDI.
            let background = |x: u32, y: u32| (x * 7) | ((y * 5) << 8) | (((x + y) * 3) << 16);
            for y in 0..32 { for x in 0..32 {
                assert_ne!(SetPixelV(dc, 21+x, 26+y, background(x as u32,y as u32)), 0);
            }}
            draw_cursor_icon(dc, cursor, 26, 33);
            for y in 0..32 { for x in 0..32 {
                let i = ((y * 32 + x) * 4) as usize;
                let rgba = &extracted.rgba[i..i+4];
                let rgb = u32::from_le_bytes([rgba[0],rgba[1],rgba[2],0]);
                let expected = if rgba[3] == 0 { background(x,y) ^ rgb } else { rgb };
                assert_eq!(GetPixel(dc, 21+x as i32, 26+y as i32), expected, "({x},{y})");
            }}
            let hotspot = GetPixel(dc, 26, 33);
            let beside = GetPixel(dc, 25, 33);
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            ReleaseDC(std::ptr::null_mut(), screen);
            DestroyCursor(cursor);
            assert_ne!(cleared, 0);
            assert_eq!((hotspot, beside), (0x00ff_ffff, background(4, 7)));
        }
    }

    #[test]
    fn sendinput_abi_matches_windows_pointer_width() {
        assert_eq!(std::mem::size_of::<Input>(), if cfg!(target_pointer_width = "64") { 40 } else { 28 });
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
