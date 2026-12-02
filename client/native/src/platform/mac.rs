//! macOS 实现占位。
//!
//! 抓屏要调 CoreGraphics 的 CGDisplayCreateImage，注入要 CGEventPost，
//! 两者都在 CoreGraphics 框架里，用 `#[link]` 手写绑定能做，
//! 但没有 Mac 机器无法编译验证——**没验证过的代码不放进来**。
//!
//! 所以这里返回错误，界面会提示"当前平台暂不支持画面采集"，
//! 不影响其它页面使用。等有 Mac 环境再补实现。

use qzoj_proto::InputKind;

use super::{Capturer, Injector, RawFrame};

pub struct MacCapturer;
pub struct MacInjector;

impl MacCapturer {
    pub fn new() -> Result<Self, String> {
        Err("macOS 采集尚未实现".into())
    }
}

impl Capturer for MacCapturer {
    fn grab(&mut self) -> Result<RawFrame, String> {
        Err("macOS 采集尚未实现".into())
    }
    fn size(&mut self) -> (u32, u32) {
        (0, 0)
    }
    fn backend(&self) -> &'static str {
        "none"
    }
}

impl MacInjector {
    pub fn new() -> Result<Self, String> {
        Err("macOS 注入尚未实现".into())
    }
}

impl Injector for MacInjector {
    fn inject(&mut self, _ev: &InputKind) -> Result<(), String> {
        Err("macOS 注入尚未实现".into())
    }
    fn backend(&self) -> &'static str {
        "none"
    }
}
