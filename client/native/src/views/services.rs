use crate::app::State;
use egui::Ui;
use qzoj_proto::nodes::NodeConfig;
use serde_json::{json, Value};
use std::net::SocketAddr;

const EXTERNAL: [&str; 5] = ["Tailscale", "RustDesk", "Osmium", "CrossDesk", "EasyTier"];

#[derive(Clone)]
struct Entry {
    key: String,
    enabled: bool,
    open: bool,
}

struct Drag {
    key: String,
    origin_y: f32,
    slots: Vec<egui::Rect>,
    from: usize,
}

pub struct Services {
    drag: Option<Drag>,
    entries: Vec<Entry>,
    parallel: bool,
    new_addr: String,
    easytier_addr: String,
    pub reconnect: bool,
}

impl Default for Services {
    fn default() -> Self {
        let metadata = std::fs::read(crate::store::data_dir().join("service_list.json")).ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()).unwrap_or_default();
        Self::restore(&crate::store::load_node_config(), &metadata, crate::store::load_custom_server_addr())
    }
}

impl Services {
    fn restore(config: &NodeConfig, metadata: &Value, previous: Option<String>) -> Self {
        let normalized = |s: &str| crate::store::signal_endpoint(s).map(|addr| addr.to_ascii_lowercase());
        let active: Vec<_> = config.nodes.iter().filter_map(|addr| normalized(addr)).collect();
        let mut entries = Vec::<Entry>::new();
        for row in metadata.as_array().into_iter().flatten() {
            let Some(raw) = row["key"].as_str() else { continue };
            // Older versions added the official endpoint to metadata even when never selected.
            if raw == crate::net::DEFAULT_SIGNAL && row["enabled"] != true && !active.iter().any(|a| a == raw) { continue; }
            let (key, enabled) = if EXTERNAL.contains(&raw) {
                (raw.to_owned(), row["enabled"] == true)
            } else if let Some(addr) = normalized(raw) {
                let enabled = active.contains(&addr);
                (addr, enabled)
            } else { continue };
            if !entries.iter().any(|e| e.key == key) {
                entries.push(Entry { key, enabled, open: row["open"] == true });
            }
        }
        for key in active.iter().cloned().chain(previous.as_deref().and_then(normalized))
            .chain(EXTERNAL.iter().map(|s| s.to_string())) {
            if !entries.iter().any(|e| e.key == key) {
                let enabled = active.contains(&key) || EXTERNAL.contains(&key.as_str());
                entries.push(Entry { key, enabled, open: false });
            }
        }
        Self { drag: None, entries, parallel: config.parallel, new_addr: String::new(), easytier_addr: String::new(), reconnect: false }
    }

    fn config(&self) -> NodeConfig {
        NodeConfig { nodes: self.entries.iter().filter(|e| e.enabled && !EXTERNAL.contains(&e.key.as_str()))
            .map(|e| e.key.clone()).collect(), parallel: self.parallel }
    }

    fn add(&mut self, value: &str) -> Result<(), String> {
        let key = crate::store::signal_endpoint(value).ok_or("请输入有效的轻舟信令主机名或 IP，可带端口")?.to_ascii_lowercase();
        if let Some(entry) = self.entries.iter_mut().find(|e| e.key == key) {
            entry.enabled = true;
        } else {
            self.entries.push(Entry { key, enabled: true, open: false });
        }
        Ok(())
    }

    fn save(&mut self) -> Result<(), String> {
        let config = self.config();
        if !config.nodes.is_empty() { config.validated()?; }
        let dir = crate::store::data_dir();
        let rows: Vec<_> = self.entries.iter().map(|e| json!({ "key": e.key, "enabled": e.enabled, "open": e.open })).collect();
        let changed = config != crate::store::load_node_config();
        std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join("service_list.json"), json!(rows).to_string()))
            .map_err(|e| e.to_string())?;
        if config.nodes.is_empty() {
            if changed { crate::store::remove_active_profile()?; }
        } else { crate::store::save_node_config(&config).map_err(|e| e.to_string())?; }
        self.reconnect |= changed;
        Ok(())
    }
}

pub fn show(ui: &mut Ui, st: &mut State) {
    ui.collapsing("服务器与第三方服务", |ui| {
        ui.label("勾选启用的服务，拖动左侧手柄调整顺序。");
        let pointer = ui.input(|i| i.pointer.interact_pos());
        if let (Some(drag), Some(pos)) = (&st.services.drag, pointer) {
            let center = drag.slots[drag.from].center().y + pos.y - drag.origin_y;
            let mut target = drag.from;
            for (i, slot) in drag.slots.iter().enumerate() {
                if i < drag.from && center <= slot.center().y { target = i; break; }
                if i > drag.from && center >= slot.center().y { target = i; }
            }
            if let Some(current) = st.services.entries.iter().position(|e| e.key == drag.key) {
                if current != target {
                    let entry = st.services.entries.remove(current);
                    st.services.entries.insert(target, entry);
                }
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) { st.services.drag = None; }
        let mut started = None;
        let mut slots = Vec::new();
        let mut remove = None;
        for index in 0..st.services.entries.len() {
            let key = st.services.entries[index].key.clone();
            let title = &key;
            let dragging = st.services.drag.as_ref().is_some_and(|drag| drag.key == key);
            let layer = egui::LayerId::new(egui::Order::Tooltip, ui.id().with("moving-service"));
            let mut builder = egui::UiBuilder::new().id_salt(&key);
            if dragging { builder = builder.layer_id(layer); }
            let row = ui.scope_builder(builder, |ui| {
                let frame = egui::Frame::NONE.fill(if dragging { ui.visuals().panel_fill } else { egui::Color32::TRANSPARENT });
                let top = ui.next_widget_position().y;
                let duration = if st.services.drag.is_some() { ui.style().animation_time } else { 0.0 };
                let eased = ui.ctx().animate_value_with_time(ui.id().with("row-top"), top, duration);
                let offset = if dragging || duration == 0.0 { 0.0 } else { eased - top };
                let shift = egui::emath::TSTransform::from_translation(egui::vec2(0.0, offset));
                ui.with_visual_transform(shift, |ui| frame.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let handle = ui.add(egui::Label::new("☰").sense(egui::Sense::drag())).on_hover_cursor(egui::CursorIcon::Grab).on_hover_text("拖动排序");
                        if handle.drag_started() { started = Some(index); }
                        let entry = &mut st.services.entries[index];
                        ui.checkbox(&mut entry.enabled, "");
                        if ui.button(format!("{}  {title}", if entry.open { "▾" } else { "▸" })).clicked() { entry.open = !entry.open; }
                    });
                    let entry = &st.services.entries[index];
                    if !entry.open { return; }
                    let enabled = entry.enabled;
                    ui.indent((&key, "details"), |ui| {
                        ui.add_enabled_ui(enabled, |ui| match key.as_str() {
                            "RustDesk" => super::settings::rustdesk(ui, st),
                            "Tailscale" => tailscale(ui, st),
                            "EasyTier" => easytier(ui, st),
                            name @ ("CrossDesk" | "Osmium") => {
                                if ui.button(format!("打开 {name} 节点")).clicked() {
                                    if let Err(error) = crate::provider_host::open(&name.to_ascii_lowercase()) { st.toast(error); }
                                }
                            }
                            _ => { ui.label(format!("轻舟信令节点 · {key}")); }
                        });
                        if !EXTERNAL.contains(&key.as_str()) && ui.small_button("移除节点").clicked() {
                            remove = Some(index);
                        }
                    });
                }));
            }).response;
            slots.push(row.rect);
            if dragging {
                if let (Some(drag), Some(pos)) = (&st.services.drag, pointer) {
                    let y = drag.slots[drag.from].top() + pos.y - drag.origin_y - row.rect.top();
                    ui.ctx().transform_layer_shapes(layer, egui::emath::TSTransform::from_translation(egui::vec2(0.0, y)));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
            }
        }
        if let (Some(from), Some(origin)) = (started, ui.input(|i| i.pointer.press_origin())) {
            st.services.drag = Some(Drag { key: st.services.entries[from].key.clone(), slots, from, origin_y: origin.y });
            ui.ctx().request_repaint();
        }
        if let Some(i) = remove { st.services.entries.remove(i); }
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut st.services.new_addr).id_salt("server-addr-input")
                .hint_text("轻舟信令地址 · 默认端口 21116").desired_width(220.0));
            if ui.button("添加节点").clicked() {
                match st.services.add(&st.services.new_addr.clone()) {
                    Ok(()) => st.services.new_addr.clear(),
                    Err(e) => st.toast(e),
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("信令拨号");
            ui.selectable_value(&mut st.services.parallel, false, "按顺序");
            ui.selectable_value(&mut st.services.parallel, true, "并行");
            if ui.button("保存选择与顺序").clicked() {
                match st.services.save() {
                    Ok(()) => st.toast("服务配置已保存"),
                    Err(e) => st.toast(e),
                }
            }
        });
    });
    if !st.status.addr.is_empty() { ui.small(format!("{} · {}", if st.status.online { "当前信令" } else { "离线" }, st.status.addr)); }
}

fn tailscale(ui: &mut Ui, st: &mut State) {
    ui.horizontal_wrapped(|ui| {
        for (label, login) in [("登录 Tailscale", true), ("刷新设备", false)] {
            if ui.add_enabled(!st.tailscale.busy(), egui::Button::new(label)).clicked() { st.tailscale.start(login, ui.ctx()); }
        }
        ui.hyperlink_to("下载 Tailscale", "https://tailscale.com/download/windows");
    });
    if !st.tailscale.message.is_empty() { ui.label(&st.tailscale.message); }
    let mut connect = None;
    let mut add = None;
    for (name, ip) in &st.tailscale.peers {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{name} · {ip}"));
            if ui.small_button("连接轻舟设备").clicked() { connect = Some((SocketAddr::new(*ip, crate::net::DATA_PORT), name.clone())); }
            if ui.small_button("用作轻舟信令").clicked() { add = Some(SocketAddr::new(*ip, 21116)); }
        });
    }
    if let Some((addr, name)) = connect { super::ask_connect(st, &addr.to_string(), &name); }
    if let Some(addr) = add { st.services.new_addr = addr.to_string(); }
}

fn easytier(ui: &mut Ui, st: &mut State) {
    ui.label("请在 EasyTier 中加入同一网络，然后输入对方的虚拟 IP 或可解析的主机名。");
    ui.hyperlink_to("EasyTier 组网指南", "https://easytier.cn/guide/gui/basic.html");
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::TextEdit::singleline(&mut st.services.easytier_addr)
            .hint_text("例如 10.126.126.2，可带端口").desired_width(220.0));
        let has_address = !st.services.easytier_addr.trim().is_empty();
        if ui.add_enabled(has_address, egui::Button::new("直连轻舟设备"))
            .on_hover_text("默认端口 21118。请选择轻舟识别为局域网的虚拟网段（如 10.x），并在被控端启用局域网密码连接。")
            .clicked() {
            match super::devices::direct_address(&st.services.easytier_addr) {
                Some(addr) => super::ask_connect(st, &addr, &addr),
                None => st.toast("请输入有效的 EasyTier 虚拟 IP 或主机名，可带端口"),
            }
        }
        if ui.add_enabled(has_address, egui::Button::new("加入信令列表"))
            .on_hover_text("目标需运行轻舟信令服务，默认端口 21116").clicked() {
            let address = st.services.easytier_addr.clone();
            match st.services.add(&address) {
                Ok(()) => st.toast("已加入信令列表，请保存选择与顺序"),
                Err(error) => st.toast(error),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fresh_service_list_contains_only_external_tools() {
        let services = Services::restore(&NodeConfig { nodes: vec![], parallel: false }, &Value::Null, None);
        assert_eq!(services.entries.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), EXTERNAL);
    }

    #[test]
    fn settings_page_opens_each_enabled_service() {
        let mut state = State::default();
        state.services = Services::restore(&NodeConfig::single(crate::net::DEFAULT_SIGNAL.into()), &Value::Null, None);
        state.services.easytier_addr = "10.126.126.2".into();
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        ctx.style_mut(|style| style.animation_time = 0.0);
        let mut frame = |events| ctx.run(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO, egui::vec2(900.0, 2200.0))), events, ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| super::super::settings::show(ui, &mut state));
        });
        let locate = |output: &egui::FullOutput, label: &str| output.shapes.iter().find_map(|item| match &item.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => Some(item.shape.visual_bounding_rect().center()),
            _ => None,
        }).unwrap_or_else(|| panic!("missing service action {label}"));
        let mut click = |label: &str| {
            let pos = locate(&frame(vec![]), label);
            for pressed in [true, false] {
                frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {pos,
                    button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE}]);
            }
        };
        click("连接");
        click("服务器与第三方服务");
        for service in EXTERNAL { click(&format!("▸  {service}")); }
        click("直连轻舟设备");
        click("加入信令列表");
        let output = frame(vec![]);
        for action in ["登录 Tailscale", "刷新设备", "打开本机 RustDesk", "打开 Osmium 节点", "打开 CrossDesk 节点", "保存选择与顺序"] {
            locate(&output, action);
        }
        assert_eq!(state.dialog.as_ref().unwrap().id, "10.126.126.2:21118");
        assert_eq!(state.services.config().nodes, [crate::net::DEFAULT_SIGNAL, "10.126.126.2:21116"]);
    }

    #[test]
    fn normal_settings_drag_moves_row_and_neighbor_before_release() {
        const CHILD: &str = "QZ_SETTINGS_DRAG_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let dir = std::env::temp_dir().join(format!("qz-drag-test-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "views::services::tests::normal_settings_drag_moves_row_and_neighbor_before_release", "--nocapture"])
                .env(CHILD, "1").env("LOCALAPPDATA", &dir).env("XDG_DATA_HOME", &dir).env("HOME", &dir)
                .status().unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            assert!(result.success());
            return;
        }
        let mut state = State::default();
        let config = NodeConfig { nodes: vec![crate::net::DEFAULT_SIGNAL.into(), "localhost:39867".into()], parallel: false };
        state.services = Services::restore(&config, &Value::Null, None);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        ctx.style_mut(|style| style.animation_time = 0.0);
        let mut frame = |events| ctx.run(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO, egui::vec2(900.0, 2200.0))), events, ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| super::super::settings::show(ui, &mut state));
        });
        let labels = |output: &egui::FullOutput, label: &str| output.shapes.iter().filter_map(|item| match &item.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => Some(item.shape.visual_bounding_rect().center()),
            _ => None,
        }).collect::<Vec<_>>();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
            pressed, modifiers: egui::Modifiers::NONE };
        let connection = labels(&frame(vec![]), "连接")[0];
        frame(vec![egui::Event::PointerMoved(connection), button(connection, true)]);
        frame(vec![button(connection, false)]);
        let header = labels(&frame(vec![]), "服务器与第三方服务")[0];
        frame(vec![egui::Event::PointerMoved(header), button(header, true)]);
        frame(vec![button(header, false)]);
        for (index, moving, neighbor) in [
            (2, "▸  Tailscale".to_owned(), "▸  RustDesk".to_owned()),
            (0, format!("▸  {}", crate::net::DEFAULT_SIGNAL), "▸  localhost:39867".to_owned()),
        ] {
            let initial = frame(vec![]);
            let handles = labels(&initial, "☰");
            let origin = handles[index];
            let initial_y = labels(&initial, &moving)[0].y;
            let neighbor_y = labels(&initial, &neighbor)[0].y;
            let slot_delta = handles[index + 1].y - origin.y;
            let dest = egui::pos2(origin.x, origin.y + slot_delta + 5.0);
            frame(vec![egui::Event::PointerMoved(origin), button(origin, true)]);
            frame(vec![egui::Event::PointerMoved(dest)]);
            let held = frame(vec![]);
            assert!((labels(&held, &moving)[0].y - initial_y - (dest.y - origin.y)).abs() < 1.0);
            // Different labels have different glyph bounds. Measure each label's
            // own movement against the distance between the identical handles.
            let neighbor_offset = labels(&held, &neighbor)[0].y - neighbor_y;
            assert!((neighbor_offset + slot_delta).abs() < 1.0,
                "{neighbor} moved {neighbor_offset} points, expected {}", -slot_delta);
            frame(vec![button(dest, false)]);
            let dropped = frame(vec![]);
            let moving_offset = labels(&dropped, &moving)[0].y - initial_y;
            assert!((moving_offset - slot_delta).abs() < 1.0,
                "{moving} moved {moving_offset} points, expected {slot_delta}");
        }
        let save = labels(&frame(vec![]), "保存选择与顺序")[0];
        frame(vec![egui::Event::PointerMoved(save), button(save, true)]);
        frame(vec![button(save, false)]);
        let restored = Services::default();
        assert_eq!(restored.config().nodes, ["localhost:39867", crate::net::DEFAULT_SIGNAL]);
        assert_eq!((&restored.entries[2].key[..], &restored.entries[3].key[..]), ("RustDesk", "Tailscale"));
    }

    #[test]
    fn restores_all_services_and_routes_only_enabled_signal_nodes_in_order() {
        let meta = json!([{"key":"RustDesk","enabled":false},{"key":"b:21116","open":true},{"key":"Tailscale","enabled":true},{"key":"a:21116"},{"key":"c:21116"}]);
        let config = NodeConfig { nodes: vec!["b:21116".into(), "a:21116".into()], parallel: true };
        let mut s = Services::restore(&config, &meta, None);
        assert_eq!(s.config(), config);
        assert!(!s.entries[0].enabled && s.entries[1].open);
        s.entries.swap(1,3);
        s.add("[fd7a:115c:a1e0::1]:29964").unwrap();
        assert_eq!(s.config().nodes, ["a:21116", "b:21116", "[fd7a:115c:a1e0::1]:29964"]);
    }
}
