//! 设计令牌：颜色、尺寸、字号。
//!
//! 和 `client/ui/tokens.css` 是同一套数值，改一处要对齐另一处。
//! 颜色用 u32 十六进制存，取用时转 `Color32`，方便和 CSS 对照。

use egui::Color32;

/// 浅色 / 深色两套皮肤
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    Light,
    Dark,
}

/// 一套完整的配色。字段名和 CSS 变量一一对应。
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub bg_sidebar: Color32,
    pub bg_subtle: Color32,
    pub bg_hover: Color32,
    pub bg_active: Color32,
    pub card: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    pub text_tertiary: Color32,
    pub brand: Color32,
    pub brand_hover: Color32,
    pub brand_subtle: Color32,
    pub brand_text: Color32,
    pub success: Color32,
    pub success_subtle: Color32,
    pub warning: Color32,
    pub warn_subtle: Color32,
    pub danger: Color32,
    /// 危险底色，预留
    #[allow(dead_code)]
    pub danger_subtle: Color32,
    /// 卡片投影用的黑，带透明度
    pub shadow: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb(
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

const fn rgba(hex: u32, a: u8) -> Color32 {
    Color32::from_rgba_premultiplied(
        (((hex >> 16) & 0xFF) as u8 as u32 * a as u32 / 255) as u8,
        (((hex >> 8) & 0xFF) as u8 as u32 * a as u32 / 255) as u8,
        ((hex & 0xFF) as u8 as u32 * a as u32 / 255) as u8,
        a,
    )
}

pub const LIGHT: Palette = Palette {
    bg: rgb(0xFFFFFF),
    bg_sidebar: rgb(0xFAFBFC),
    bg_subtle: rgb(0xF4F6F9),
    bg_hover: rgb(0xF0F2F6),
    bg_active: rgb(0xE9EEF8),
    card: rgb(0xFFFFFF),
    border: rgb(0xE7EAF0),
    border_strong: rgb(0xD5DAE3),
    text: rgb(0x171B22),
    text_secondary: rgb(0x5C6472),
    text_tertiary: rgb(0x636D7B),
    brand: rgb(0x2C6EF2),
    brand_hover: rgb(0x1F5CDC),
    brand_subtle: rgb(0xEBF1FE),
    brand_text: rgb(0x1F5CDC),
    success: rgb(0x18A058),
    success_subtle: rgb(0xE7F7EE),
    warning: rgb(0xD98600),
    warn_subtle: rgb(0xFDF3E3),
    danger: rgb(0xE5484D),
    danger_subtle: rgb(0xFDEDED),
    shadow: rgba(0x0F172A, 18),
};

pub const DARK: Palette = Palette {
    bg: rgb(0x16181C),
    bg_sidebar: rgb(0x131519),
    bg_subtle: rgb(0x1E2127),
    bg_hover: rgb(0x24272E),
    bg_active: rgb(0x2A2E37),
    card: rgb(0x1E2127),
    border: rgb(0x2F343D),
    border_strong: rgb(0x373C46),
    text: rgb(0xE8EAF0),
    text_secondary: rgb(0x9AA1AF),
    text_tertiary: rgb(0xA0A8B4),
    brand: rgb(0x4C86F7),
    brand_hover: rgb(0x6A9BFF),
    brand_subtle: rgb(0x1C2740),
    brand_text: rgb(0x7BA6FF),
    success: rgb(0x3DD68C),
    success_subtle: rgb(0x15291F),
    warning: rgb(0xF0B23E),
    warn_subtle: rgb(0x2C2418),
    danger: rgb(0xF26B70),
    danger_subtle: rgb(0x2E1A1C),
    shadow: rgba(0x000000, 90),
};

impl Theme {
    pub fn palette(&self) -> Palette {
        match self {
            Theme::Light => LIGHT,
            Theme::Dark => DARK,
        }
    }
    pub fn is_dark(&self) -> bool {
        matches!(self, Theme::Dark)
    }
}

/* ---------------- 尺寸 ---------------- */
// 和 shell.css 对齐
pub const SIDEBAR_W: f32 = 208.0;
pub const TITLEBAR_H: f32 = 44.0;
pub const CONTENT_MAX_W: f32 = 760.0;
pub const CARD_RADIUS: f32 = 10.0;
pub const SMALL_RADIUS: f32 = 7.0;
pub const CONTROL_RADIUS: u8 = 8;
pub const OUTLINE_WIDTH: f32 = 1.0;

/* ---------------- 字号 ---------------- */
pub const FONT_BODY: f32 = 12.5;
pub const FONT_SMALL: f32 = 11.5;
pub const FONT_TINY: f32 = 10.5;
pub const FONT_TITLE: f32 = 19.0;
pub const FONT_SUB: f32 = 12.5;
pub const FONT_CARD_TITLE: f32 = 13.0;
pub const FONT_BIG_ID: f32 = 22.0;

/// 等宽字体族名（ID、密码、数字用）
pub const MONO: &str = "mono";
/// 正文字体族名
pub const CJK: &str = "cjk";
