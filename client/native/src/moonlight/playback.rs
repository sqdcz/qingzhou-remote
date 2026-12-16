//! Moonlight Qt stream options. Keep pairing profiles and connection settings independent.
use std::{fs, path::PathBuf, process::Command};

#[derive(Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Preferences {
    absolute: bool,
    swap_buttons: bool,
    reverse_scroll: bool,
    capture_keys: bool,
    performance: bool,
}

impl Preferences {
    fn path() -> PathBuf {
        crate::store::data_dir().join("moonlight-playback.json")
    }

    fn load() -> Option<Self> {
        serde_json::from_slice(&fs::read(Self::path()).ok()?).ok()
    }

    fn save(&self) -> std::io::Result<()> {
        let data = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        crate::store::write_atomic(&Self::path(), &data)
    }

    // app/cli/commandlineparser.cpp defines paired --foo/--no-foo switches.
    // Our outer window can be fullscreen, but the SDL child stays windowed.
    fn apply(&self, command: &mut Command) {
        for (name, enabled) in [
            ("absolute-mouse", self.absolute),
            ("mouse-buttons-swap", self.swap_buttons),
            ("reverse-scroll-direction", self.reverse_scroll),
            ("performance-overlay", self.performance),
        ] {
            command.arg(if enabled {
                format!("--{name}")
            } else {
                format!("--no-{name}")
            });
        }
        command.args([
            "--capture-system-keys",
            if self.capture_keys { "always" } else { "never" },
        ]);
    }
}

pub(super) fn configure(command: &mut Command) {
    // Leave the official portable profile untouched until the user opts in.
    if let Some(settings) = Preferences::load() {
        settings.apply(command);
    }
}

#[derive(Clone, Default)]
struct Editor {
    settings: Preferences,
    error: Option<String>,
}

pub(crate) fn controls(ui: &mut egui::Ui) {
    let id = egui::Id::new("moonlight-playback-options");
    let mut editor = ui
        .data(|data| data.get_temp::<Editor>(id))
        .unwrap_or_else(|| Editor {
            settings: Preferences::load().unwrap_or_default(),
            error: None,
        });
    let opts = &mut editor.settings;
    let before = *opts;
    ui.strong("鼠标模式");
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut opts.absolute, true, "桌面 · 绝对");
        ui.selectable_value(&mut opts.absolute, false, "游戏 · 相对");
    });
    ui.small(if opts.absolute {
        "按画面位置定位，适合点击和拖放。"
    } else {
        "按移动距离控制，适合持续转动视角。"
    });
    ui.collapsing("按键与滚轮", |ui| {
        ui.checkbox(&mut opts.swap_buttons, "交换鼠标左右键");
        ui.checkbox(&mut opts.reverse_scroll, "反向滚动");
    });
    ui.strong("键盘");
    ui.checkbox(&mut opts.capture_keys, "将系统组合键交给远端");
    ui.small("仅在画面聚焦时生效。Windows 保留的组合键仍由本机处理。");
    ui.checkbox(&mut opts.performance, "启动时显示性能统计");
    ui.small("以上设置自动保存，下次串流生效。");
    if *opts != before || (editor.error.is_some() && ui.button("重新保存").clicked()) {
        editor.error = opts.save().err().map(|e| format!("设置未保存：{e}"));
    }
    if let Some(error) = &editor.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    ui.data_mut(|data| data.insert_temp(id, editor));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_options_enable_and_disable_official_switches() {
        let args = |prefs: Preferences| {
            let mut cmd = Command::new("unused");
            prefs.apply(&mut cmd);
            cmd.get_args()
                .map(|a| a.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            args(Preferences::default()),
            [
                "--no-absolute-mouse",
                "--no-mouse-buttons-swap",
                "--no-reverse-scroll-direction",
                "--no-performance-overlay",
                "--capture-system-keys",
                "never",
            ]
        );
        let prefs = Preferences {
            absolute: true,
            swap_buttons: true,
            reverse_scroll: true,
            capture_keys: true,
            performance: true,
        };
        assert_eq!(
            args(prefs),
            [
                "--absolute-mouse",
                "--mouse-buttons-swap",
                "--reverse-scroll-direction",
                "--performance-overlay",
                "--capture-system-keys",
                "always",
            ]
        );
    }
}
