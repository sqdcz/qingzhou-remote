use egui::{ComboBox, DragValue, Ui};
use qzoj_proto::Control;

const RESOLUTIONS: [(u16, &str); 5] = [
    (1280, "720p"), (1920, "1080p"), (2560, "1440p"), (3840, "4K"), (7680, "8K"),
];
const BITRATES: [u32; 7] = [1, 2, 4, 8, 12, 20, 50];

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct VideoSettings {
    max_edge: u16,
    bitrate_kbps: u32,
    custom_edge: bool,
    custom_rate: bool,
    fps: u8,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self { max_edge: 1920, bitrate_kbps: 4000, custom_edge: false, custom_rate: false, fps: 30 }
    }
}

impl VideoSettings {
    fn resolution_label(self) -> String {
        if !self.custom_edge {
            if let Some((_, label)) = RESOLUTIONS.iter().find(|(edge, _)| *edge == self.max_edge) {
                return label.to_string();
            }
        }
        format!("{} px", self.max_edge)
    }

    pub fn summary(self) -> String {
        format!("目标 {} · {} Mbps", self.resolution_label(), self.bitrate_kbps as f64 / 1000.0)
    }

    pub fn limits(self) -> (u16, u32, u8) {
        (self.max_edge, self.bitrate_kbps, self.fps)
    }

    pub fn controls(self) -> [Control; 2] {
        let quality = match self.max_edge { ..=1280 => 0, ..=1920 => 1, _ => 2 };
        [
            Control::VideoPref { quality, fps: self.fps },
            Control::VideoCustom { max_edge: self.max_edge, bitrate_kbps: self.bitrate_kbps, fps: self.fps },
        ]
    }

    pub fn show(&mut self, ui: &mut Ui) {
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.label("分辨率").on_hover_text("保持原屏比例，按最长边限制输出尺寸。");
            ComboBox::from_id_salt("resolution").width(ui.available_width().min(140.0))
                .selected_text(if self.custom_edge { "自定义".into() } else { self.resolution_label() })
                .show_ui(ui, |ui| {
                    for (edge, label) in RESOLUTIONS {
                        if ui.selectable_label(!self.custom_edge && self.max_edge == edge, label).clicked() {
                            self.max_edge = edge;
                            self.custom_edge = false;
                        }
                    }
                    ui.selectable_value(&mut self.custom_edge, true, "自定义");
                });
            if self.custom_edge {
                ui.small("最长边");
                ui.add(DragValue::new(&mut self.max_edge).range(640..=7680).suffix(" px").update_while_editing(false));
            }
            let ui = &mut cols[1];
            ui.label("目标码率");
            let mut mbps = self.bitrate_kbps as f64 / 1000.0;
            ComboBox::from_id_salt("bitrate").width(ui.available_width().min(140.0))
                .selected_text(if self.custom_rate { "自定义".into() } else { format!("{mbps} Mbps") })
                .show_ui(ui, |ui| {
                    for rate in BITRATES {
                        if ui.selectable_label(!self.custom_rate && self.bitrate_kbps == rate * 1000, format!("{rate} Mbps")).clicked() {
                            self.bitrate_kbps = rate * 1000;
                            self.custom_rate = false;
                        }
                    }
                    ui.selectable_value(&mut self.custom_rate, true, "自定义");
                });
            if self.custom_rate && ui.add(DragValue::new(&mut mbps).range(0.5..=100.0).speed(0.1)
                .suffix(" Mbps").update_while_editing(false)).changed() {
                self.bitrate_kbps = (mbps * 1000.0).round() as u32;
            }
        });
        ui.horizontal(|ui| {
            ui.label("目标帧率");
            ui.add(DragValue::new(&mut self.fps).range(10..=60).suffix(" fps").update_while_editing(false));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_limits_reach_the_encoder_with_a_legacy_fallback() {
        for (max_edge, quality) in [(640, 0), (1280, 0), (1920, 1), (2304, 2), (2560, 2), (3840, 2), (7680, 2)] {
            for bitrate_kbps in [500, 1000, 2000, 4000, 8000, 12345, 20000, 50000, 100000] {
                let settings = VideoSettings { max_edge, bitrate_kbps, ..Default::default() };
                let [legacy, exact] = settings.controls();
                assert!(matches!(legacy, Control::VideoPref { quality: q, fps: 30 } if q == quality));
                assert!(matches!(exact, Control::VideoCustom { max_edge: e, bitrate_kbps: b, fps: 30 }
                    if e == max_edge && b == bitrate_kbps));
            }
        }
    }
}
