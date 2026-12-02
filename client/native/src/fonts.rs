//! 字体加载。
//!
//! **不内嵌字体文件**——中文字体动辄 10–20 MB，一嵌进去"体积小"就没了。
//! 改为运行时从系统里找，按优先级尝试常见中文字体路径。
//!
//! 三个平台的候选顺序：
//!   Windows：微软雅黑 -> 思源黑体 -> 黑体
//!   macOS：  苹方 -> 冬青黑体
//!   Linux：  Noto Sans CJK -> 文泉驿 -> 思源黑体
//!
//! 全都找不到就退回 egui 自带字体（中文会显示成方块，但程序不崩）。

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

use crate::theme::{CJK, MONO};

/// 平台上可能存在的简体中文字体，(路径, ttc 内索引)
const CANDIDATES: &[(&str, u32)] = &[
    // Windows
    (r"C:\Windows\Fonts\msyh.ttc", 0),      // 微软雅黑
    (r"C:\Windows\Fonts\msyh.ttf", 0),      // 老版本 Windows
    (r"C:\Windows\Fonts\Deng.ttf", 0),      // 等线
    (r"C:\Windows\Fonts\simhei.ttf", 0),    // 黑体
    // macOS
    ("/System/Library/Fonts/PingFang.ttc", 0),
    ("/System/Library/Fonts/STHeiti Light.ttc", 0),
    ("/Library/Fonts/Arial Unicode.ttf", 0),
    // Linux
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
    ("/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf", 0),
    ("/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc", 2),
    ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
    ("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc", 0),
    ("/usr/share/fonts/truetype/arphic/uming.ttc", 0),
];

/// 桌面端常见等宽字体，(路径, 索引)
const MONO_CANDIDATES: &[(&str, u32)] = &[
    (r"C:\Windows\Fonts\consola.ttf", 0),
    (r"C:\Windows\Fonts\cour.ttf", 0),
    ("/System/Library/Fonts/Menlo.ttc", 0),
    ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 0),
    ("/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf", 0),
    ("/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf", 0),
];

fn load_first(candidates: &[(&str, u32)]) -> Option<(Vec<u8>, u32, String)> {
    for (path, index) in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            // 空文件或读坏了直接跳过，别让启动挂在这
            if bytes.len() < 1024 {
                continue;
            }
            return Some((bytes, *index, (*path).to_string()));
        }
    }
    None
}

/// 装上字体，返回实际用到的中文字体路径（供日志和设置页展示）
pub fn install(ctx: &egui::Context) -> Option<String> {
    let mut fonts = FontDefinitions::default();

    let mut used = None;
    if let Some((bytes, index, path)) = load_first(CANDIDATES) {
        let key = "cjk-primary".to_owned();
        fonts
            .font_data
            .insert(
                key.clone(),
                Arc::new(FontData {
                    index,
                    ..FontData::from_owned(bytes)
                }),
            );

        // 放在比例字体族最前面：中文优先用系统字体，Latin 仍走 egui 自带
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, key.clone());

        // 等宽族末尾追加一份：ID 里的数字用等宽好看，中文也还得能显示
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(key);
        used = Some(path);
    }

    if let Some((bytes, index, _)) = load_first(MONO_CANDIDATES) {
        let key = "lz-mono".to_owned();
        fonts
            .font_data
            .insert(
                key.clone(),
                Arc::new(FontData {
                    index,
                    ..FontData::from_owned(bytes)
                }),
            );
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, key);
    }

    // 自定义族名，UI 里直接按名字引用
    fonts.families.insert(
        FontFamily::Name(CJK.into()),
        fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default(),
    );
    fonts.families.insert(
        FontFamily::Name(MONO.into()),
        fonts
            .families
            .get(&FontFamily::Monospace)
            .cloned()
            .unwrap_or_default(),
    );

    ctx.set_fonts(fonts);
    used
}

/// 判断一个字体路径在当前平台上是否"原生自带"
#[allow(dead_code)]
pub fn is_system_font(path: &str) -> bool {
    CANDIDATES.iter().any(|(p, _)| *p == path)
}
