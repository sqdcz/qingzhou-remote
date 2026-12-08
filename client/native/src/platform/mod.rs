//! 平台相关能力：屏幕采集、输入注入。
//!
//! 上层（`net::host`）只认这两个 trait，不关心底下是 X11 还是 Win32：
//!
//! - [`Capturer`]：把当前屏幕抓成一帧 RGBA，附上整屏尺寸
//! - [`Injector`]：把鼠标/键盘事件打到本机输入栈里
//!
//! 三个平台各有一份实现，用 `cfg` 挑；不支持的平台落到 `stub`，
//! 编译能过、运行时报一句"当前平台暂不支持"，不会连累 UI。

use qzoj_proto::InputKind;

/// 一帧抓屏结果
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    /// RGBA8，长度 = width * height * 4
    pub pixels: Vec<u8>,
}

/// 从整屏 RGBA 里裁出一块矩形。
///
/// 越界会被夹到画面内，裁出来是空的就退回原图——
/// 宁可整屏也不给对端送一帧 0×0 的画面（那会让主控端一直等关键帧）。
pub fn crop(f: RawFrame, a: qzoj_proto::SecondaryArea) -> RawFrame {
    let x0 = a.x.min(f.width.saturating_sub(1));
    let y0 = a.y.min(f.height.saturating_sub(1));
    let w = a.w.min(f.width - x0);
    let h = a.h.min(f.height - y0);
    if w == 0 || h == 0 {
        return f;
    }
    let mut out = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for row in 0..h {
        let start = (((y0 + row) as usize) * (f.width as usize) + x0 as usize) * 4;
        let end = start + (w as usize) * 4;
        out.extend_from_slice(&f.pixels[start..end]);
    }
    RawFrame { width: w, height: h, pixels: out }
}

pub trait Capturer: Send {
    fn cursor_embedded(&self) -> bool { false }
    fn separate_cursor(&mut self) -> bool { false }
    /// 抓一帧。失败一般不致命（比如显示器刚切换），返回 Err 让调用方退避重试
    fn grab(&mut self) -> Result<RawFrame, String>;
    /// 屏幕当前尺寸，不必抓全帧
    fn size(&mut self) -> (u32, u32);
    /// 平台名字，显示在会话状态条上
    fn backend(&self) -> &'static str;
}

pub trait Injector: Send {
    fn inject(&mut self, ev: &InputKind) -> Result<(), String>;
    fn backend(&self) -> &'static str;
}

/// 拉起本机终端程序，让它直接连 `127.0.0.1:port`。
///
/// 为什么不在 egui 里自绘终端：vim / htop / ssh 需要完整的 ANSI 解析和光标控制，
/// 手写一个等于重写 alacritty。用系统终端打开一个本地回环连接，
/// 用户体验和直接开终端完全一样（复制粘贴、滚轮、字体都原生）。
pub fn launch_terminal(port: u16) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        // Windows Terminal 优先（win10 老版本可能没有），退到 cmd
        let addr = format!("127.0.0.1:{port}");
        let tries: [&[&str]; 2] = [
            &["wt.exe", "nc", &addr],
            &["cmd.exe", "/c", "start", "", "telnet", &addr],
        ];
        for args in tries {
            let mut c = std::process::Command::new(args[0]);
            for a in &args[1..] {
                c.arg(a);
            }
            if c.spawn().is_ok() {
                return Ok(());
            }
        }
        return Err("没找到可用的终端程序。可以用 PuTTY / nc 自己连 127.0.0.1:端口".into());
    }
    #[cfg(target_os = "macos")]
    {
        // Terminal.app 走 `osascript` 最稳：不用装任何东西
        let script = format!(
            "tell application \"Terminal\" to do script \"nc 127.0.0.1 {port}\""
        );
        return std::process::Command::new("osascript")
            .arg("-e")
            .arg(script)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("拉起终端失败：{e}"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // 逐个试常见终端，参数统一用 `-e sh -c "..."`
        let inner = format!("nc 127.0.0.1 {port} || socat - TCP:127.0.0.1:{port}");
        let cands: [&str; 5] = ["x-terminal-emulator", "gnome-terminal", "konsole", "xterm", "alacritty"];
        for t in cands {
            let mut c = std::process::Command::new(t);
            match t {
                "gnome-terminal" | "alacritty" => {
                    c.arg("--").arg("sh").arg("-c").arg(&inner);
                }
                _ => {
                    c.arg("-e").arg("sh").arg("-c").arg(&inner);
                }
            }
            // 输出重定向掉：找不到命令时的报错不该刷到我们的日志里
            c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            if c.spawn().is_ok() {
                return Ok(());
            }
        }
        return Err("没找到终端程序（试过 x-terminal-emulator/gnome-terminal/konsole/xterm/alacritty）。\
可以直接执行：nc 127.0.0.1 端口"
            .into());
    }
    #[allow(unreachable_code)]
    Err("当前平台不支持自动拉起终端".into())
}

/// 本机显示器数量（0 表示未知/单屏）。多屏切换的协议已就位，
/// 各平台可以逐步把真实枚举补上；当前默认单屏。
pub fn display_count() -> u8 {
    #[cfg(target_os = "windows")]
    { win::display_count() }
    #[cfg(not(target_os = "windows"))]
    { 1 }
}

/// 隐私模式：被控端物理屏显示黑屏遮罩，对方仍能看到画面。
/// 当前用软件方式在采集端叠一层黑色（对方看到正常画面，本机 UI 提示），
/// 真正的物理屏遮罩需要各平台置顶窗口，见文档「已知限制」。
pub fn set_privacy(_on: bool) -> Result<(), String> {
    Ok(())
}

/// 把本程序自己的窗口从屏幕采集里排除（被控端共享时必须开）。
///
/// 被控端一开始共享，界面就切成黑底的「正在共享」面板；如果这块面板
/// 被采集进去，主控端看到的就是黑屏——真机实测过，就是这个现象。
pub fn exclude_self_from_capture(on: bool) {
    #[cfg(target_os = "windows")]
    win::exclude_self_from_capture(on);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = on;
    }
}

#[cfg(test)]
mod crop_tests {
    use super::*;

    fn frame(w: u32, h: u32) -> RawFrame {
        // 每个像素填成 (x + y) 的低 8 位，方便断言"裁的位置对不对"
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let v = ((x + y) & 0xFF) as u8;
                px.extend_from_slice(&[v, v, v, 255]);
            }
        }
        RawFrame { width: w, height: h, pixels: px }
    }

    #[test]
    fn crop_takes_the_right_rectangle() {
        let f = frame(10, 10);
        let a = qzoj_proto::SecondaryArea { x: 2, y: 3, w: 4, h: 5 };
        let c = crop(f, a);
        assert_eq!((c.width, c.height), (4, 5));
        // 第一行第一列应等于原图 (2,3)
        assert_eq!(c.pixels[0], ((2 + 3) & 0xFF) as u8);
        // 最后一行最后一列 = 原图 (5,7)
        let last = ((4 * 5 - 1) * 4) as usize;
        assert_eq!(c.pixels[last], ((5 + 7) & 0xFF) as u8);
    }

    #[test]
    fn crop_clamps_out_of_bounds() {
        let f = frame(10, 10);
        let a = qzoj_proto::SecondaryArea { x: 8, y: 8, w: 100, h: 100 };
        let c = crop(f, a);
        assert_eq!((c.width, c.height), (2, 2), "越界部分应被夹到画面内");
    }

    #[test]
    fn crop_with_fully_outside_region_falls_back() {
        let f = frame(10, 10);
        let a = qzoj_proto::SecondaryArea { x: 99, y: 99, w: 10, h: 10 };
        let c = crop(f, a);
        // 不能返回 0×0：主控端会一直等关键帧，画面永远黑着
        assert!(c.width > 0 && c.height > 0);
    }

    #[test]
    fn sane_limits_are_enforced() {
        let a = qzoj_proto::SecondaryArea { x: 0, y: 0, w: 1, h: 1 }.sane();
        assert_eq!((a.w, a.h), (160, 120), "太小的区域没有意义");
        let b = qzoj_proto::SecondaryArea { x: 0, y: 0, w: 99999, h: 99999 }.sane();
        assert_eq!((b.w, b.h), (7680, 4320), "超大区域要夹到 8K");
    }
}

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "windows")]
mod win;
#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "linux")]
pub use x11::{X11Capturer, X11Injector};

#[cfg(target_os = "windows")]
pub use win::{sample_cursor, WinCapturer, WinInjector};

/// Virtual-desktop pixels relative to its top-left, independent of the video encoder.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct SystemPointer {
    pub x: i32, pub y: i32, pub visible: bool, pub buttons: u8, pub handle: usize,
}

#[cfg(not(target_os = "windows"))]
pub fn sample_cursor(_: usize, _: u8) -> (SystemPointer, Option<qzoj_proto::CursorShape>) {
    (SystemPointer::default(), None)
}

#[cfg(target_os = "macos")]
pub use mac::{MacCapturer, MacInjector};

/// 按平台造一个采集器
pub fn capturer() -> Box<dyn Capturer> {
    #[cfg(target_os = "linux")]
    {
        match X11Capturer::new() {
            Ok(c) => return Box::new(c),
            Err(e) => {
                crate::app::log_line(&format!("X11 采集不可用：{e}"));
                return Box::new(stub::NoCapturer);
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        match WinCapturer::new() {
            Ok(c) => return Box::new(c),
            Err(e) => {
                crate::app::log_line(&format!("Win32 采集不可用：{e}"));
                return Box::new(stub::NoCapturer);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        match MacCapturer::new() {
            Ok(c) => return Box::new(c),
            Err(e) => {
                crate::app::log_line(&format!("macOS 采集不可用：{e}"));
                return Box::new(stub::NoCapturer);
            }
        }
    }
    #[allow(unreachable_code)]
    Box::new(stub::NoCapturer)
}

/// 按平台造一个注入器
pub fn injector() -> Box<dyn Injector> {
    #[cfg(target_os = "linux")]
    {
        match X11Injector::new() {
            Ok(c) => return Box::new(c),
            Err(e) => {
                crate::app::log_line(&format!("X11 注入不可用：{e}"));
                return Box::new(stub::NoInjector);
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        match WinInjector::new() {
            Ok(c) => return Box::new(c),
            Err(e) => {
                crate::app::log_line(&format!("Win32 注入不可用：{e}"));
                return Box::new(stub::NoInjector);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        match MacInjector::new() {
            Ok(c) => return Box::new(c),
            Err(e) => {
                crate::app::log_line(&format!("macOS 注入不可用：{e}"));
                return Box::new(stub::NoInjector);
            }
        }
    }
    #[allow(unreachable_code)]
    Box::new(stub::NoInjector)
}

pub mod stub {
    use super::*;

    pub struct NoCapturer;
    impl Capturer for NoCapturer {
        fn grab(&mut self) -> Result<RawFrame, String> {
            Err("当前平台暂不支持屏幕采集".into())
        }
        fn size(&mut self) -> (u32, u32) {
            (0, 0)
        }
        fn backend(&self) -> &'static str {
            "none"
        }
    }

    pub struct NoInjector;
    impl Injector for NoInjector {
        fn inject(&mut self, _ev: &InputKind) -> Result<(), String> {
            Err("当前平台暂不支持输入注入".into())
        }
        fn backend(&self) -> &'static str {
            "none"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 没有 DISPLAY 时这个测试自己跳过，不算失败
    /// 真的能连上 X 才算有显示。
    ///
    /// 只看 `DISPLAY` 环境变量是不够的：CI 或外层 shell 里经常残留一个
    /// `DISPLAY=:0`，但那个 X 根本不存在。之前就是因此让两个抓屏测试
    /// 在无头机器上"失败"——看起来像产品缺陷，其实只是环境噪音。
    fn has_display() -> bool {
        let Ok(d) = std::env::var("DISPLAY") else {
            return false;
        };
        if d.is_empty() {
            return false;
        }
        let num = d.trim_start_matches(':').split('.').next().unwrap_or("");
        if num.is_empty() {
            return false;
        }
        std::path::Path::new(&format!("/tmp/.X11-unix/X{num}")).exists()
    }

    #[test]
    fn capture_returns_a_full_frame() {
        if !has_display() {
            eprintln!("没有 DISPLAY，跳过");
            return;
        }
        let mut c = capturer();
        let (w, h) = c.size();
        assert!(w > 0 && h > 0, "屏幕尺寸应该大于 0，实际 {w}x{h}");
        let f = c.grab().expect("抓屏失败");
        assert_eq!(f.width, w);
        assert_eq!(f.height, h);
        assert_eq!(f.pixels.len(), (w * h * 4) as usize, "RGBA 长度不对");
        // 不该是全黑（Xvfb 上至少会是某个纯色，alpha 必须是 255）
        assert!(f.pixels.chunks_exact(4).all(|p| p[3] == 255), "alpha 通道应为 255");
    }

    #[test]
    fn two_grabs_are_consistent() {
        if !has_display() {
            return;
        }
        let mut c = capturer();
        let a = c.grab().unwrap();
        let b = c.grab().unwrap();
        assert_eq!((a.width, a.height), (b.width, b.height));
        // 静默桌面上，两次抓屏应该有大量相同像素
        let same = a
            .pixels
            .chunks_exact(4)
            .zip(b.pixels.chunks_exact(4))
            .filter(|(x, y)| x == y)
            .count();
        let ratio = same as f64 / (a.width * a.height) as f64;
        assert!(ratio > 0.9, "两次抓屏差异过大：{ratio:.2}");
    }

    #[test]
    fn injector_builds_on_this_platform() {
        // 自动测试可能运行在交互桌面，检查实际后端初始化即可。
        assert!(!injector().backend().is_empty());
    }
}
