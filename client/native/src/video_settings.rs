use egui::{ComboBox, DragValue, Ui};
use qzoj_proto::Control;

const RESOLUTIONS: [(u16, &str); 5] = [
    (1280, "720p"),
    (1920, "1080p"),
    (2560, "1440p"),
    (3840, "4K"),
    (7680, "8K"),
];
const BITRATES: [u32; 7] = [1, 2, 4, 8, 12, 20, 50];

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VideoSettings {
    mode: u8,
    quality: u8,
    max_edge: u16,
    bitrate_kbps: u32,
    custom_edge: bool,
    custom_rate: bool,
    fps: u8,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            mode: 1,
            quality: 1,
            max_edge: 1920,
            bitrate_kbps: 4000,
            custom_edge: false,
            custom_rate: false,
            fps: 30,
        }
    }
}

impl VideoSettings {
    fn path(device: &str) -> std::path::PathBuf {
        use sha2::{Digest, Sha256};
        crate::store::data_dir().join("video").join(format!(
            "{}.json",
            hex::encode(Sha256::digest(device.as_bytes()))
        ))
    }

    pub fn load(device: &str) -> Self {
        fn read(device: &str) -> Option<VideoSettings> {
            let settings: VideoSettings =
                serde_json::from_slice(&std::fs::read(VideoSettings::path(device)).ok()?).ok()?;
            ((640..=7680).contains(&settings.max_edge)
                && (500..=100_000).contains(&settings.bitrate_kbps)
                && (10..=60).contains(&settings.fps)
                && settings.mode <= 2
                && settings.quality <= 2)
                .then_some(settings)
        }
        read(device).or_else(|| read("")).unwrap_or_default()
    }

    fn save(&self, device: &str) -> std::io::Result<()> {
        let data = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        crate::store::write_atomic(&Self::path(device), &data)
    }

    fn preset(mode: u8) -> Self {
        match mode {
            0 => Self {
                mode,
                quality: 0,
                max_edge: 1280,
                bitrate_kbps: 2000,
                fps: 60,
                ..Self::default()
            },
            2 => Self {
                mode,
                quality: 2,
                max_edge: 2560,
                bitrate_kbps: 12000,
                fps: 60,
                ..Self::default()
            },
            _ => Self::default(),
        }
    }

    fn resolution_label(self) -> String {
        if !self.custom_edge {
            if let Some((_, label)) = RESOLUTIONS.iter().find(|(edge, _)| *edge == self.max_edge) {
                return label.to_string();
            }
        }
        format!("{} px", self.max_edge)
    }

    pub fn summary(self) -> String {
        format!(
            "目标 {} · {} Mbps",
            self.resolution_label(),
            self.bitrate_kbps as f64 / 1000.0
        )
    }

    pub fn mode(self) -> u8 {
        self.mode
    }

    #[cfg(windows)]
    pub(crate) fn streaming_preset(self, choice: usize) -> Self {
        match choice {
            1 => Self { max_edge: 1920, bitrate_kbps: 20_000, fps: 60, ..self },
            2 => Self { max_edge: 1280, bitrate_kbps: 5_000, fps: 60, ..self },
            _ => self,
        }
    }

    pub fn limits(self) -> (u16, u32, u8, u8, u8) {
        (
            self.max_edge,
            self.bitrate_kbps,
            self.fps,
            self.quality,
            self.mode,
        )
    }

    pub fn controls(self) -> [Control; 3] {
        let quality = self.quality;
        [
            Control::VideoPref {
                quality,
                fps: self.fps,
            },
            Control::VideoCustom {
                max_edge: self.max_edge,
                bitrate_kbps: self.bitrate_kbps,
                fps: self.fps,
            },
            Control::VideoMode(self.mode()),
        ]
    }

    pub fn show(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [(0, "低延迟"), (1, "均衡"), (2, "高画质")] {
                if ui.selectable_label(self.mode == mode, label).clicked() {
                    *self = Self::preset(mode);
                }
            }
        });
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.label("分辨率")
                .on_hover_text("保持原屏比例，按最长边限制输出尺寸。");
            ComboBox::from_id_salt("resolution")
                .width(ui.available_width().min(140.0))
                .selected_text(if self.custom_edge {
                    "自定义".into()
                } else {
                    self.resolution_label()
                })
                .show_ui(ui, |ui| {
                    for (edge, label) in RESOLUTIONS {
                        if ui
                            .selectable_label(!self.custom_edge && self.max_edge == edge, label)
                            .clicked()
                        {
                            self.max_edge = edge;
                            self.custom_edge = false;
                        }
                    }
                    ui.selectable_value(&mut self.custom_edge, true, "自定义");
                });
            if self.custom_edge {
                ui.small("最长边");
                ui.add(
                    DragValue::new(&mut self.max_edge)
                        .range(640..=7680)
                        .suffix(" px")
                        .update_while_editing(false),
                );
            }
            let ui = &mut cols[1];
            ui.label("目标码率");
            let mut mbps = self.bitrate_kbps as f64 / 1000.0;
            ComboBox::from_id_salt("bitrate")
                .width(ui.available_width().min(140.0))
                .selected_text(if self.custom_rate {
                    "自定义".into()
                } else {
                    format!("{mbps} Mbps")
                })
                .show_ui(ui, |ui| {
                    for rate in BITRATES {
                        if ui
                            .selectable_label(
                                !self.custom_rate && self.bitrate_kbps == rate * 1000,
                                format!("{rate} Mbps"),
                            )
                            .clicked()
                        {
                            self.bitrate_kbps = rate * 1000;
                            self.custom_rate = false;
                        }
                    }
                    ui.selectable_value(&mut self.custom_rate, true, "自定义");
                });
            if self.custom_rate
                && ui
                    .add(
                        DragValue::new(&mut mbps)
                            .range(0.5..=100.0)
                            .speed(0.1)
                            .suffix(" Mbps")
                            .update_while_editing(false),
                    )
                    .changed()
            {
                self.bitrate_kbps = (mbps * 1000.0).round() as u32;
            }
        });
        ui.horizontal(|ui| {
            ui.label("目标帧率");
            ui.add(
                DragValue::new(&mut self.fps)
                    .range(10..=60)
                    .suffix(" fps")
                    .update_while_editing(false),
            );
        });
        ComboBox::from_label("编码质量")
            .selected_text(["快速", "标准", "精细"][self.quality as usize])
            .show_ui(ui, |ui| {
                for (quality, label) in [(0, "快速"), (1, "标准"), (2, "精细")] {
                    ui.selectable_value(&mut self.quality, quality, label);
                }
            });
    }
}

pub fn controls(ui: &mut Ui, st: &mut crate::app::State) {
    let before = st.video_settings;
    st.video_settings.show(ui);
    if before != st.video_settings {
        if let Err(e) = st.video_settings.save(&st.video_device) {
            st.toast(format!("保存画质失败：{e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_profiles_keep_overrides_and_inherit_defaults() {
        const CHILD: &str = "QZ_VIDEO_DISK_TEST";
        if std::env::var_os(CHILD).is_none() {
            let tmp = tempfile::tempdir().unwrap();
            let exit = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "video_settings::tests::device_profiles_keep_overrides_and_inherit_defaults",
                ])
                .env(CHILD, "1")
                .env("LOCALAPPDATA", tmp.path())
                .env("HOME", tmp.path())
                .env("XDG_DATA_HOME", tmp.path())
                .status()
                .unwrap();
            assert!(exit.success());
            return;
        }
        let default = VideoSettings::preset(2);
        let custom = VideoSettings {
            fps: 24,
            quality: 2,
            max_edge: 2304,
            bitrate_kbps: 4567,
            ..VideoSettings::preset(0)
        };
        default.save("").unwrap();
        custom.save("[::1]:21118").unwrap();
        assert!(VideoSettings::load("[::1]:21118") == custom);
        assert!(VideoSettings::load("another device") == default);
        assert!(VideoSettings::load("") == default);
    }

    #[test]
    fn independent_limits_reach_the_encoder_with_a_legacy_fallback() {
        for (max_edge, quality) in [
            (640, 0),
            (1280, 0),
            (1920, 1),
            (2304, 2),
            (2560, 2),
            (3840, 2),
            (7680, 2),
        ] {
            for bitrate_kbps in [500, 1000, 2000, 4000, 8000, 12345, 20000, 50000, 100000] {
                let settings = VideoSettings {
                    max_edge,
                    bitrate_kbps,
                    quality,
                    ..Default::default()
                };
                let [legacy, exact, mode] = settings.controls();
                assert!(matches!(mode, Control::VideoMode(1)));
                assert!(
                    matches!(legacy, Control::VideoPref { quality: q, fps: 30 } if q == quality)
                );
                assert!(
                    matches!(exact, Control::VideoCustom { max_edge: e, bitrate_kbps: b, fps: 30 }
                    if e == max_edge && b == bitrate_kbps)
                );
            }
        }
    }
}
