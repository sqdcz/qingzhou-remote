//! X11 实现：XGetImage 抓屏 + XTest 注入。
//!
//! 全部走动态加载（`dlopen libX11.so.6`），**不引入任何 crate 依赖**。
//! 好处是编译快、二进制小，坏处是函数签名得自己写对——
//! 所以下面每个 `unsafe extern "C"` 都对着 Xlib 头文件抄了一遍。
//!
//! 为什么不用 SHM：XShmGetImage 要多链 libXext、还要处理 Completion 事件，
//! 一套下来代码量翻倍，而 1080p 整屏 XGetImage 实测只要 2–4 ms，
//! 30 fps 下远没到瓶颈。等真上 4K 再换。

use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};
use std::ptr;

use qzoj_proto::{InputKind, MouseButton, MouseKind};

use super::{Capturer, Injector, RawFrame};

/* ==========================================================================
   Xlib 最小绑定
   ========================================================================== */

type Display = c_void;
type Window = c_ulong;
type Drawable = c_ulong;

#[repr(C)]
struct XImage {
    width: c_int,
    height: c_int,
    xoffset: c_int,
    format: c_int,
    data: *mut u8,
    byte_order: c_int,
    bitmap_unit: c_int,
    bitmap_bit_order: c_int,
    bitmap_pad: c_int,
    depth: c_int,
    bytes_per_line: c_int,
    bits_per_pixel: c_int,
    red_mask: c_ulong,
    green_mask: c_ulong,
    blue_mask: c_ulong,
    obdata: *mut c_void,
    f: [*mut c_void; 6],
}

#[repr(C)]
struct XWindowAttributes {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    depth: c_int,
    visual: *mut c_void,
    root: Window,
    class: c_int,
    bit_gravity: c_int,
    win_gravity: c_int,
    backing_store: c_int,
    backing_planes: c_ulong,
    backing_pixel: c_ulong,
    save_under: c_int,
    colormap: c_ulong,
    map_installed: c_int,
    map_state: c_int,
    all_event_masks: c_long,
    your_event_mask: c_long,
    do_not_propagate_mask: c_long,
    override_redirect: c_int,
    screen: *mut c_void,
}

#[repr(C)]
#[derive(Default)]
struct XKeyEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    button: c_uint,
    same_screen: c_int,
}

#[repr(C)]
#[derive(Default)]
struct XButtonEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    button: c_uint,
    same_screen: c_int,
}

#[repr(C)]
#[derive(Default)]
struct XMotionEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    is_hint: c_char,
    same_screen: c_int,
}

// XTest 的 FakeInput 两个函数签名相同，合并成一个函数指针类型
type FakeInput = unsafe extern "C" fn(*mut Display, c_uint, c_uint, c_long) -> c_int;

struct Xlib {
    _lib: *mut c_void,
    _libx: *mut c_void,
    open: unsafe extern "C" fn(*const c_char) -> *mut Display,
    close: unsafe extern "C" fn(*mut Display) -> c_int,
    default_root: unsafe extern "C" fn(*mut Display, c_int) -> Window,
    default_screen: unsafe extern "C" fn(*mut Display) -> c_int,
    display_width: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    display_height: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    /// XGetImage(display, drawable, x, y, width, height, plane_mask, format)
    get_image: unsafe extern "C" fn(*mut Display, Drawable, c_int, c_int, c_uint, c_uint, c_ulong, c_int) -> *mut XImage,
    destroy_image: unsafe extern "C" fn(*mut XImage) -> c_int,
    get_window_attributes: unsafe extern "C" fn(*mut Display, Window, *mut XWindowAttributes) -> c_int,
    sync: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    flush: unsafe extern "C" fn(*mut Display) -> c_int,
    xtest_button: Option<FakeInput>,
    xtest_key: Option<FakeInput>,
    xtest_motion: Option<unsafe extern "C" fn(*mut Display, c_int, c_int, c_int, c_ulong) -> c_int>,
}

unsafe fn sym<T>(lib: *mut c_void, name: &str) -> Result<T, String> {
    let cname = CString::new(name).map_err(|e| e.to_string())?;
    let p = dl_sym(lib, cname.as_ptr());
    if p.is_null() {
        return Err(format!("{name} 未找到"));
    }
    Ok(std::mem::transmute_copy(&p))
}

unsafe fn dl_open(name: &str) -> *mut c_void {
    let c = CString::new(name).unwrap();
    dl_open_c(c.as_ptr())
}

impl Xlib {
    fn load() -> Result<Xlib, String> {
        unsafe {
            let lib = dl_open("libX11.so.6");
            if lib.is_null() {
                return Err("找不到 libX11.so.6".into());
            }
            let xtst = dl_open("libXtst.so.6");

            // XTestFakeMotionEvent(display, screen, x, y, delay) 是 5 个参数
            let motion: Option<unsafe extern "C" fn(*mut Display, c_int, c_int, c_int, c_ulong) -> c_int> =
                if xtst.is_null() { None } else { sym(xtst, "XTestFakeMotionEvent").ok() };

            Ok(Xlib {
                _lib: lib,
                _libx: xtst,
                open: sym(lib, "XOpenDisplay")?,
                close: sym(lib, "XCloseDisplay")?,
                default_root: sym(lib, "XDefaultRootWindow")?,
                default_screen: sym(lib, "XDefaultScreen")?,
                display_width: sym(lib, "XDisplayWidth")?,
                display_height: sym(lib, "XDisplayHeight")?,
                get_image: sym(lib, "XGetImage")?,
                destroy_image: sym(lib, "XDestroyImage")?,
                get_window_attributes: sym(lib, "XGetWindowAttributes")?,
                sync: sym(lib, "XSync")?,
                flush: sym(lib, "XFlush")?,
                xtest_button: if xtst.is_null() { None } else { sym::<FakeInput>(xtst, "XTestFakeButtonEvent").ok() },
                xtest_key: if xtst.is_null() { None } else { sym::<FakeInput>(xtst, "XTestFakeKeyEvent").ok() },
                xtest_motion: motion,
            })
        }
    }
}

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

unsafe fn dl_open_c(p: *const c_char) -> *mut c_void {
    dlopen(p, 2 /* RTLD_NOW */)
}

unsafe fn dl_sym(h: *mut c_void, p: *const c_char) -> *mut c_void {
    dlsym(h, p)
}

/// 显示连接是线程不安全的，两边各持一个，用 Mutex 串起来
fn dpy_lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(|| std::sync::Mutex::new(()))
}

/* ==========================================================================
   采集
   ========================================================================== */

pub struct X11Capturer {
    x: Xlib,
    dpy: *mut Display,
    root: Window,
    depth: c_int,
}

// 裸指针不能自动 Send，但我们用全局 Mutex 保证了串行访问
unsafe impl Send for X11Capturer {}

impl X11Capturer {
    pub fn new() -> Result<Self, String> {
        let x = Xlib::load()?;
        unsafe {
            let dpy = (x.open)(ptr::null());
            if dpy.is_null() {
                return Err("XOpenDisplay 失败：没有可用的 DISPLAY".into());
            }
            let scr = (x.default_screen)(dpy);
            let root = (x.default_root)(dpy, scr);
            let mut attr: XWindowAttributes = std::mem::zeroed();
            if (x.get_window_attributes)(dpy, root, &mut attr) == 0 {
                return Err("拿不到根窗口属性".into());
            }
            Ok(Self { x, dpy, root, depth: attr.depth })
        }
    }
}

impl Drop for X11Capturer {
    fn drop(&mut self) {
        unsafe {
            let _g = dpy_lock().lock().unwrap();
            (self.x.close)(self.dpy);
        }
    }
}

/// 把 XImage 的像素转成 RGBA8
///
/// X 在 24/32 位 TrueColor 下常见两种字节序：
/// - `byte_order == LSBFirst` 且 bpp=32：内存里是 BGRX
/// - `byte_order == MSBFirst` 且 bpp=32：内存里是 XRGB
/// 这里按 bpp 与掩码判断，不做 PNG 编码，交给上层统一压 JPEG。
unsafe fn image_to_rgba(img: *mut XImage) -> RawFrame {
    let im = &*img;
    let w = im.width as u32;
    let h = im.height as u32;
    let mut out = vec![0u8; (w * h * 4) as usize];
    let stride = im.bytes_per_line as usize;
    let src = std::slice::from_raw_parts(im.data, stride * h as usize);
    let bpp = im.bits_per_pixel as usize;

    let masks = (im.red_mask, im.green_mask, im.blue_mask);
    // 掩码的位置与宽度，用来把任意通道提取到 0..=255
    let unpack = |v: u32, mask: c_ulong| -> u8 {
        if mask == 0 {
            return 0;
        }
        let shift = (mask as u32).trailing_zeros();
        let bits = (mask as u32).count_ones();
        let raw = (v & mask as u32) >> shift;
        let max = (1u32 << bits.min(8)) - 1;
        if max == 0 {
            0
        } else {
            ((raw.min(max) * 255) / max) as u8
        }
    };
    let has_masks = masks.0 | masks.1 | masks.2 != 0;

    for y in 0..h as usize {
        let row = &src[y * stride..y * stride + stride];
        for x in 0..w as usize {
            let o = (y * w as usize + x) * 4;
            match bpp {
                32 => {
                    let p = x * 4;
                    let (r, g, b) = if has_masks {
                        // 掩码可用：按掩码解，最稳
                        // LSBFirst 时内存是 B,G,R,X（小端 u32）
                        let v = u32::from_le_bytes([row[p], row[p + 1], row[p + 2], row[p + 3]]);
                        (unpack(v, masks.0), unpack(v, masks.1), unpack(v, masks.2))
                    } else if im.byte_order == 0 {
                        (row[p + 2], row[p + 1], row[p])
                    } else {
                        (row[p + 1], row[p + 2], row[p + 3])
                    };
                    out[o] = r;
                    out[o + 1] = g;
                    out[o + 2] = b;
                    out[o + 3] = 255;
                }
                24 => {
                    let p = x * 3;
                    if im.byte_order == 0 {
                        out[o] = row[p + 2];
                        out[o + 1] = row[p + 1];
                        out[o + 2] = row[p];
                    } else {
                        out[o] = row[p];
                        out[o + 1] = row[p + 1];
                        out[o + 2] = row[p + 2];
                    }
                    out[o + 3] = 255;
                }
                _ => {
                    // 16 位及以下：直接铺灰，保证不崩
                    let p = x * (bpp / 8).max(1);
                    let v = row.get(p).copied().unwrap_or(0);
                    out[o] = v;
                    out[o + 1] = v;
                    out[o + 2] = v;
                    out[o + 3] = 255;
                }
            }
        }
    }
    let _ = im.depth;
    RawFrame { width: w, height: h, pixels: out }
}

impl Capturer for X11Capturer {
    fn grab(&mut self) -> Result<RawFrame, String> {
        let _g = dpy_lock().lock().unwrap();
        unsafe {
            let scr = (self.x.default_screen)(self.dpy);
            let sw = (self.x.display_width)(self.dpy, scr) as c_uint;
            let sh = (self.x.display_height)(self.dpy, scr) as c_uint;
            if sw == 0 || sh == 0 {
                return Err("显示器尺寸为 0".into());
            }
            // ZPixmap(2)，全掩码（不过滤平面）
            let img = (self.x.get_image)(self.dpy, self.root, 0, 0, sw, sh, !0u64 as c_ulong, 2);
            if img.is_null() {
                return Err("XGetImage 返回空".into());
            }
            let frame = image_to_rgba(img);
            (self.x.destroy_image)(img);
            Ok(frame)
        }
    }

    fn size(&mut self) -> (u32, u32) {
        let _g = dpy_lock().lock().unwrap();
        unsafe {
            let scr = (self.x.default_screen)(self.dpy);
            (
                (self.x.display_width)(self.dpy, scr) as u32,
                (self.x.display_height)(self.dpy, scr) as u32,
            )
        }
    }

    fn backend(&self) -> &'static str {
        "X11"
    }
}

/* ==========================================================================
   注入
   ========================================================================== */

pub struct X11Injector {
    x: Xlib,
    dpy: *mut Display,
    root: Window,
}

unsafe impl Send for X11Injector {}

impl X11Injector {
    pub fn new() -> Result<Self, String> {
        let x = Xlib::load()?;
        if x.xtest_motion.is_none() {
            return Err("libXtst 不可用，无法注入输入".into());
        }
        unsafe {
            let dpy = (x.open)(ptr::null());
            if dpy.is_null() {
                return Err("XOpenDisplay 失败".into());
            }
            let scr = (x.default_screen)(dpy);
            let root = (x.default_root)(dpy, scr);
            Ok(Self { x, dpy, root })
        }
    }
}

impl Drop for X11Injector {
    fn drop(&mut self) {
        unsafe {
            let _g = dpy_lock().lock().unwrap();
            (self.x.close)(self.dpy);
        }
    }
}

/// 协议里的键码就是 X keysym，Windows 端发的是 VK，转换在 win.rs 里做
impl Injector for X11Injector {
    fn inject(&mut self, ev: &InputKind) -> Result<(), String> {
        let _g = dpy_lock().lock().unwrap();
        unsafe {
            match ev {
                InputKind::Mouse { x, y, action } => match action {
                    MouseKind::Move => {
                        if let Some(f) = self.x.xtest_motion {
                            f(self.dpy, -1, *x, *y, 0);
                        }
                    }
                    MouseKind::Down(b) | MouseKind::Up(b) => {
                        if let Some(f) = self.x.xtest_motion {
                            f(self.dpy, -1, *x, *y, 0);
                        }
                        if let Some(f) = self.x.xtest_button {
                            let btn = match b {
                                MouseButton::Left => 1,
                                MouseButton::Middle => 2,
                                MouseButton::Right => 3,
                            };
                            f(self.dpy, btn, if matches!(action, MouseKind::Down(_)) { 1 } else { 0 }, 0);
                        }
                    }
                    MouseKind::Wheel(dy) => {
                        // X 的滚轮是按键 4/5，一格 1 次
                        if let Some(f) = self.x.xtest_button {
                            let btn = if *dy > 0 { 4 } else { 5 };
                            for _ in 0..(*dy).unsigned_abs().min(10) {
                                f(self.dpy, btn, 1, 0);
                                f(self.dpy, btn, 0, 0);
                            }
                        }
                    }
                },
                InputKind::Key { code, down } => {
                    if let Some(f) = self.x.xtest_key {
                        f(self.dpy, *code, if *down { 1 } else { 0 }, 0);
                    }
                }
                InputKind::Text(s) => {
                    inject_text(self, s);
                }
            }
            (self.x.flush)(self.dpy);
        }
        Ok(())
    }

    fn backend(&self) -> &'static str {
        "XTest"
    }
}

/// 把一段文本按 keysym 逐个敲进去。
///
/// 只处理 ASCII 可打印字符——中文得靠被控端输入法，这里先不支持，
/// 上层会把 Text 事件过滤成"中文跳过并提示"。
fn inject_text(this: &X11Injector, s: &str) {
    unsafe {
        let Some(key_f) = this.x.xtest_key else { return };
        for ch in s.chars() {
            // keysym 直接用 ASCII 码，X 就是这么定的
            if ch.is_ascii_graphic() || ch == ' ' {
                let keysym = ch as c_uint;
                // keysym -> keycode 需要 XKeysymToKeycode，这里没链，
                // 用 XTestFakeKeyEvent 传 keysym 是错的，所以改走映射表
                let code = ascii_to_keycode(ch);
                if let Some(kc) = code {
                    key_f(this.dpy, kc, 1, 0);
                    key_f(this.dpy, kc, 0, 0);
                }
                let _ = keysym;
            }
        }
    }
}

/// US 键盘布局下 ASCII 字符的 keycode（X11 约定：keycode = evdev 码 + 8）
fn ascii_to_keycode(ch: char) -> Option<c_uint> {
    let lower = ch.to_ascii_lowercase();
    let base = match lower {
        'a'..='z' => 38 + (lower as u32 - 'a' as u32),
        '1'..='9' => 10 + (lower as u32 - '1' as u32),
        '0' => 19,
        '-' => 20,
        '=' => 21,
        '[' => 34,
        ']' => 35,
        ';' => 47,
        '\'' => 48,
        ',' => 59,
        '.' => 60,
        '/' => 61,
        '`' => 49,
        '\\' => 51,
        ' ' => 65,
        '\n' => 36,
        '\t' => 23,
        _ => return None,
    };
    Some(base)
}
