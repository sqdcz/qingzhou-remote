use crate::{app::State, store};
use egui::Ui;
use qzoj_proto::profile::{NodeProfile, SelectionPolicy};

pub struct Profiles {
    saved: Vec<NodeProfile>,
    input: String,
    pending: Option<NodeProfile>,
    signals: String,
    relays: String,
    sunshine: String,
    message: String,
    qr: Option<egui::TextureHandle>,
    scan: Option<std::sync::mpsc::Receiver<Result<NodeProfile, String>>>,
}

impl Default for Profiles {
    fn default() -> Self {
        let (saved, message) = match store::profiles() {
            Ok(p) => (p, String::new()),
            Err(e) => (vec![], e),
        };
        Self {
            saved,
            input: String::new(),
            pending: None,
            signals: String::new(),
            relays: String::new(),
            sunshine: String::new(),
            message,
            qr: None,
            scan: None,
        }
    }
}

impl Profiles {
    pub fn streaming(&self) -> (&[String], &'static str) {
        let Some(active) = self.saved.first() else {
            return (&[], "automatic");
        };
        let mode = match active.policy {
            SelectionPolicy::Automatic => "automatic",
            SelectionPolicy::Ordered => "ordered",
            SelectionPolicy::LockedSignal { .. } => "locked_signal",
            SelectionPolicy::ForcedRelay { .. } => "forced_relay",
        };
        (&active.sunshine_hosts, mode)
    }
}

fn policy_name(policy: &SelectionPolicy) -> &'static str {
    match policy {
        SelectionPolicy::Automatic => "自动",
        SelectionPolicy::Ordered => "按顺序",
        SelectionPolicy::LockedSignal { .. } => "锁定信令",
        SelectionPolicy::ForcedRelay { .. } => "强制中继",
    }
}

fn parse_input(text: &str) -> Result<NodeProfile, String> {
    let text = text.trim();
    if text.starts_with('{') || text.starts_with("qingzhou://") {
        return NodeProfile::import(text);
    }
    let address = store::signal_endpoint(text).ok_or("请输入信令地址或轻舟邀请链接")?;
    NodeProfile::from_legacy(
        &address,
        &qzoj_proto::nodes::NodeConfig::single(address.clone()),
    )
}

fn decode_qr(path: &std::path::Path) -> Result<NodeProfile, String> {
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 << 20);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| e.to_string())?.into_luma8();
    scan_image(image)
}

fn scan_image(image: image::GrayImage) -> Result<NodeProfile, String> {
    let mut scanner = rqrr::PreparedImage::prepare(image);
    for grid in scanner.detect_grids() {
        if let Ok((_, text)) = grid.decode() {
            if let Ok(profile) = NodeProfile::import(&text) {
                return Ok(profile);
            }
        }
    }
    Err("未识别到轻舟节点配置二维码".into())
}

fn qr_image(profile: &NodeProfile) -> Result<egui::ColorImage, String> {
    let code = qrcode::QrCode::new(profile.qr_payload()?.as_bytes()).map_err(|e| e.to_string())?;
    let width = code.width() + 8;
    let mut image = egui::ColorImage::new([width, width], egui::Color32::WHITE);
    for y in 0..code.width() {
        for x in 0..code.width() {
            if code[(x, y)] == qrcode::Color::Dark {
                image[(x + 4, y + 4)] = egui::Color32::BLACK;
            }
        }
    }
    Ok(image)
}

#[cfg(windows)]
fn save_dialog() -> Result<Option<std::path::PathBuf>, String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::GetActiveWindow};
    let mut name = vec![0u16; 32768];
    for (dest, ch) in name.iter_mut().zip("qingzhou-profile.json".encode_utf16()) {
        *dest = ch;
    }
    let ext: Vec<u16> = "json\0".encode_utf16().collect();
    let mut dialog: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    dialog.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    dialog.hwndOwner = unsafe { GetActiveWindow() };
    dialog.lpstrFile = name.as_mut_ptr();
    dialog.nMaxFile = name.len() as u32;
    dialog.lpstrDefExt = ext.as_ptr();
    dialog.Flags = OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST;
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        return if code == 0 {
            Ok(None)
        } else {
            Err(format!("文件选择器错误 {code:#x}"))
        };
    }
    Ok(Some(
        std::ffi::OsString::from_wide(
            &name[..name.iter().position(|c| *c == 0).unwrap_or(name.len())],
        )
        .into(),
    ))
}

impl Profiles {
    fn preview(&mut self, profile: Result<NodeProfile, String>) {
        self.pending = None;
        match profile {
            Ok(profile) => {
                self.signals = profile.signals.join("\n");
                self.relays = profile.relays.join("\n");
                self.sunshine = profile.sunshine_hosts.join("\n");
                self.pending = Some(profile);
                self.message.clear();
            }
            Err(e) => self.message = e,
        }
    }

    fn editor(&mut self, ui: &mut Ui) -> Option<NodeProfile> {
        if let Some(rx) = &self.scan {
            match rx.try_recv() {
                Ok(result) => {
                    self.scan = None;
                    self.preview(result);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.scan = None;
                    self.message = "扫码已中断".into();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .hint_text("信令地址或邀请链接")
                    .desired_width(220.0),
            );
            if ui.button("预览配置").clicked() {
                self.preview(parse_input(&self.input));
            }
            if ui.button("粘贴链接").clicked() {
                self.preview(NodeProfile::import(&crate::clipboard::get()));
            }
            #[cfg(windows)]
            if ui
                .add_enabled(self.scan.is_none(), egui::Button::new("扫屏幕二维码"))
                .on_hover_text("读取当前屏幕中的节点二维码，预览后应用")
                .clicked()
            {
                let (tx, rx) = std::sync::mpsc::channel();
                self.scan = Some(rx);
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let result = crate::platform::capturer().grab().and_then(|frame| {
                        let image =
                            image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels)
                                .ok_or("无法读取屏幕画面")?;
                        scan_image(image::DynamicImage::ImageRgba8(image).into_luma8())
                    });
                    let _ = tx.send(result);
                    ctx.request_repaint();
                });
            }
            #[cfg(windows)]
            for (label, scan) in [("扫描二维码图片", true), ("导入文件", false)] {
                if ui.button(label).clicked() {
                    match crate::views::transfer::pick_file() {
                        Ok(Some(path)) => {
                            let result = if scan {
                                decode_qr(&path)
                            } else {
                                (|| {
                                    use std::io::Read;
                                    let mut text = String::new();
                                    std::fs::File::open(&path)?
                                        .take(65536)
                                        .read_to_string(&mut text)?;
                                    Ok::<_, std::io::Error>(text)
                                })()
                                .map_err(|e| e.to_string())
                                .and_then(|text| NodeProfile::import(&text))
                            };
                            self.preview(result);
                        }
                        Ok(None) => (),
                        Err(e) => self.message = e,
                    }
                }
            }
        });
        if let Some(profile) = &mut self.pending {
            ui.horizontal(|ui| {
                ui.label("配置名称");
                ui.text_edit_singleline(&mut profile.name);
            });
            ui.label(format!("信令：{}", profile.signals.join("、")));
            if !profile.relays.is_empty() {
                ui.label(format!("中继：{}", profile.relays.join("、")));
            }
            ui.collapsing("编辑节点地址", |ui| {
                for (label, value) in [
                    ("信令地址（每行一个）", &mut self.signals),
                    ("中继地址（含端口）", &mut self.relays),
                    (
                        "Sunshine 候选地址（同一主机，每行一个）",
                        &mut self.sunshine,
                    ),
                ] {
                    ui.label(label);
                    ui.add(egui::TextEdit::multiline(value).desired_rows(2));
                }
            });
            let entries = |text: &str| -> Vec<String> {
                text.lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            };
            profile.signals = entries(&self.signals)
                .into_iter()
                .map(|s| store::signal_endpoint(&s).unwrap_or(s))
                .collect();
            profile.relays = entries(&self.relays);
            profile.sunshine_hosts = entries(&self.sunshine)
                .into_iter()
                .map(|s| {
                    qzoj_proto::endpoint::parse(&s, Some(47989))
                        .map(|(host, port)| format!("{host}:{port}"))
                        .unwrap_or(s)
                })
                .collect();
            policy_editor(ui, profile);
            if self
                .saved
                .iter()
                .any(|p| p.name == profile.name && p != profile)
            {
                ui.small("应用后将更新本机的同名配置");
            }
            if ui.button("应用此配置").clicked() {
                return Some(profile.clone());
            }
            if ui.small_button("取消预览").clicked() {
                self.pending = None;
            }
        }
        None
    }
}

fn policy_editor(ui: &mut Ui, profile: &mut NodeProfile) {
    egui::ComboBox::from_label("连接策略")
        .selected_text(policy_name(&profile.policy))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut profile.policy, SelectionPolicy::Automatic, "自动");
            ui.selectable_value(&mut profile.policy, SelectionPolicy::Ordered, "按顺序");
            for address in &profile.signals {
                ui.selectable_value(
                    &mut profile.policy,
                    SelectionPolicy::LockedSignal {
                        address: address.clone(),
                    },
                    format!("锁定信令 {address}"),
                );
            }
            for address in &profile.relays {
                ui.selectable_value(
                    &mut profile.policy,
                    SelectionPolicy::ForcedRelay {
                        address: address.clone(),
                    },
                    format!("强制中继 {address}"),
                );
            }
        });
    match &profile.policy {
        SelectionPolicy::LockedSignal { address } | SelectionPolicy::ForcedRelay { address } => {
            ui.small(address);
        }
        _ => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_launch_and_profile_switch_survive_restart() {
        const FLAG: &str = "QZ_ISOLATED_PROFILE_TEST";
        if std::env::var_os(FLAG).is_none() {
            let tmp = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "profile_ui::tests::first_launch_and_profile_switch_survive_restart",
                ])
                .env(FLAG, "1")
                .env("LOCALAPPDATA", tmp.path())
                .env("HOME", tmp.path())
                .env("XDG_DATA_HOME", tmp.path())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        assert_eq!(store::load_active_profile().unwrap(), store::official_profile());
        assert_eq!(store::load_node_config().nodes, [crate::net::DEFAULT_SIGNAL]);
        store::save_server_addr("127.0.0.1:21116").unwrap();
        let old = store::load_active_profile().unwrap();
        let new = parse_input("192.0.2.19").unwrap();
        store::activate_profile(&new).unwrap();
        assert_eq!(Profiles::default().saved, [new.clone(), old.clone()]);
        store::activate_profile(&old).unwrap();
        assert_eq!(Profiles::default().saved, [old.clone(), new.clone()]);
        assert!(store::select_official_profile().unwrap());
        assert!(!store::select_official_profile().unwrap());
        assert_eq!(Profiles::default().saved, [store::official_profile(), old, new.clone()]);
        let same_name = NodeProfile { name: store::official_profile().name, ..new };
        store::activate_profile(&same_name).unwrap();
        assert!(store::select_official_profile().unwrap());
        let saved = Profiles::default().saved;
        assert_eq!(saved[0].signals, [crate::net::DEFAULT_SIGNAL]);
        assert_ne!(saved[0].name, same_name.name);
        assert_eq!(saved[1], same_name);
        for _ in 0..saved.len() { store::remove_active_profile().unwrap(); }
        assert!(store::load_active_profile().is_err());
    }

    #[test]
    fn qr_image_roundtrips_through_file_scanner() {
        let profile = parse_input("192.0.2.19").unwrap();
        assert_eq!(profile.signals, ["192.0.2.19:21116"]);
        let image = qr_image(&profile).unwrap();
        let bitmap =
            image::GrayImage::from_fn(image.size[0] as u32, image.size[1] as u32, |x, y| {
                image::Luma([image[(x as usize, y as usize)].r()])
            });
        let enlarged = image::imageops::resize(
            &bitmap,
            bitmap.width() * 4,
            bitmap.height() * 4,
            image::imageops::FilterType::Nearest,
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.png");
        enlarged.save(&path).unwrap();
        assert_eq!(decode_qr(&path).unwrap(), profile);
    }
}

pub fn show(ui: &mut Ui, st: &mut State, home: bool) {
    let panel = &mut st.profiles;
    let current = panel.saved.first().cloned();
    let mut activate = None;
    if let Some(p) = &current {
        ui.horizontal_wrapped(|ui| {
            ui.label("节点配置");
            egui::ComboBox::from_id_salt("active-profile")
                .selected_text(&p.name)
                .show_ui(ui, |ui| {
                    for profile in &panel.saved {
                        if ui.selectable_label(p == profile, &profile.name).clicked()
                            && p != profile
                        {
                            activate = Some(profile.clone());
                        }
                    }
                });
            ui.small(policy_name(&p.policy));
            if home && ui.button("管理配置").clicked() {
                st.view = crate::app::View::Settings;
            }
        });
    } else {
        ui.strong("添加节点配置");
        ui.small("输入一个服务器地址即可开始。局域网可直接使用对方 IP 连接。");
    }
    if !home || current.is_none() {
        if ui.button("恢复官方服务器").clicked() {
            match store::select_official_profile() {
                Ok(changed) => {
                    *panel = Profiles::default();
                    st.services.reconnect |= changed;
                    return;
                }
                Err(error) => panel.message = error,
            }
        }
        if let Some(profile) = panel.editor(ui) {
            activate = Some(profile);
        }
        if let Some(p) = current {
            ui.horizontal_wrapped(|ui| {
                if ui.button("编辑当前配置").clicked() {
                    panel.preview(Ok(p.clone()));
                }
                if ui.button("复制邀请链接").clicked() {
                    match p.invite_link() {
                        Ok(link) => {
                            ui.ctx().copy_text(link);
                            panel.message = "已复制邀请链接".into();
                        }
                        Err(e) => panel.message = e,
                    }
                }
                if ui.button("分享二维码").clicked() {
                    panel.qr = if panel.qr.is_some() {
                        None
                    } else {
                        match qr_image(&p) {
                            Ok(image) => Some(ui.ctx().load_texture(
                                "node-profile-qr",
                                image,
                                egui::TextureOptions::NEAREST,
                            )),
                            Err(e) => {
                                panel.message = e;
                                None
                            }
                        }
                    };
                }
                #[cfg(windows)]
                if ui.button("导出文件").clicked() {
                    match save_dialog() {
                        Ok(Some(path)) => match p.export_json().and_then(|text| {
                            store::write_atomic(&path, text.as_bytes()).map_err(|e| e.to_string())
                        }) {
                            Ok(()) => panel.message = "配置已导出".into(),
                            Err(e) => panel.message = e,
                        },
                        Ok(None) => (),
                        Err(e) => panel.message = e,
                    }
                }
            });
            if let Some(qr) = &panel.qr {
                let side = ui.available_width().min(320.0);
                ui.image((qr.id(), egui::Vec2::splat(side)));
            }
        }
    }
    if !panel.message.is_empty() {
        ui.label(&panel.message);
    }
    if let Some(profile) = activate {
        match store::activate_profile(&profile) {
            Ok(()) => {
                st.profiles = Profiles::default();
                st.services = Default::default();
                st.services.reconnect = true;
            }
            Err(e) => panel.message = e,
        }
    }
}
