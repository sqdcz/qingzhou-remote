//! 系统剪贴板读写（纯文本）。
//!
//! Windows 用 Win32 API，无外部依赖；macOS 用系统自带的 pbcopy/pbpaste；
//! Linux X11 用 xclip（绝大多数桌面都有），Wayland 用 wl-copy。
//! 读不到就返回空串，绝不因为剪贴板问题让会话崩掉。

use std::io::Write;
use std::process::{Command, Stdio};

/// 读剪贴板文本
pub fn get() -> String {
    #[cfg(target_os = "windows")]
    {
        win_get()
    }
    #[cfg(target_os = "macos")]
    {
        run_out("pbpaste", &[])
    }
    #[cfg(target_os = "linux")]
    {
        // 先看是不是 Wayland
        if std::env::var("WAYLAND_DISPLAY").is_ok() {
            let s = run_out("wl-paste", &["-n"]);
            if !s.is_empty() { return s; }
        }
        let s = run_out("xclip", &["-selection", "clipboard", "-o"]);
        if !s.is_empty() { return s; }
        run_out("xsel", &["--clipboard", "--output"])
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        String::new()
    }
}

/// 写剪贴板文本
pub fn set(text: &str) {
    if text.is_empty() { return; }
    #[cfg(target_os = "windows")]
    {
        win_set(text);
    }
    #[cfg(target_os = "macos")]
    {
        run_in("pbcopy", &[], text);
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var("WAYLAND_DISPLAY").is_ok() {
            if run_in("wl-copy", &[], text) { return; }
        }
        if !run_in("xclip", &["-selection", "clipboard"], text) {
            let _ = run_in("xsel", &["--clipboard", "--input"], text);
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = text;
    }
}

/// 跑外部命令拿 stdout
fn run_out(prog: &str, args: &[&str]) -> String {
    Command::new(prog)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// 跑外部命令，把文本喂给 stdin
fn run_in(prog: &str, args: &[&str], text: &str) -> bool {
    let mut child = match Command::new(prog)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    if let Some(stdin) = child.stdin.as_mut() {
        if stdin.write_all(text.as_bytes()).is_err() { return false; }
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

/* ---------------- Win32 实现 ---------------- */

#[cfg(target_os = "windows")]
fn win_get() -> String {
    use std::ffi::c_void;
    extern "system" {
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
        fn GlobalLock(h: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h: *mut c_void) -> i32;
    }
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 { return String::new(); }
        let h = GetClipboardData(CF_UNICODETEXT);
        if h.is_null() {
            CloseClipboard();
            return String::new();
        }
        let p = GlobalLock(h) as *const u16;
        let mut s = String::new();
        if !p.is_null() {
            let mut i = 0;
            while *p.add(i) != 0 {
                s.push(char::from_u32(*p.add(i) as u32).unwrap_or('\u{fffd}'));
                i += 1;
            }
            GlobalUnlock(h);
        }
        CloseClipboard();
        s
    }
}

#[cfg(target_os = "windows")]
fn win_set(text: &str) {
    use std::ffi::c_void;
    extern "system" {
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, h: *mut c_void) -> *mut c_void;
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(h: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h: *mut c_void) -> i32;
    }
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x2;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 { return; }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        if !h.is_null() {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                GlobalUnlock(h);
                SetClipboardData(CF_UNICODETEXT, h);
            }
        }
        CloseClipboard();
    }
}
