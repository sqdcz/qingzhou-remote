//! Isolated WebView2 window for a user-selected provider.
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{open, run_child};
#[cfg(not(windows))]
pub fn open(_: &str) -> Result<(), String> {
    Err("当前平台不支持应用内控制窗口".into())
}
