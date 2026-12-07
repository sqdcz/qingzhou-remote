use crate::app::State;
use egui::Ui;
use qzoj_proto::nodes::NodeConfig;
use serde_json::{json, Value};
use std::net::SocketAddr;

const EXTERNAL: [&str; 3] = ["Tailscale", "RustDesk", "Osmium"];

#[derive(Clone)]
struct Entry {
    key: String,
    enabled: bool,
    open: bool,
}

pub struct Services {
    entries: Vec<Entry>,
    parallel: bool,
    new_addr: String,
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
            .chain(std::iter::once(crate::net::DEFAULT_SIGNAL.into())).chain(EXTERNAL.iter().map(|s| s.to_string())) {
            if !entries.iter().any(|e| e.key == key) {
                let enabled = active.contains(&key) || EXTERNAL.contains(&key.as_str());
                entries.push(Entry { key, enabled, open: false });
            }
        }
        Self { entries, parallel: config.parallel, new_addr: String::new(), reconnect: false }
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
        let config = self.config().validated()?;
        let dir = crate::store::data_dir();
        let rows: Vec<_> = self.entries.iter().map(|e| json!({ "key": e.key, "enabled": e.enabled, "open": e.open })).collect();
        let changed = config != crate::store::load_node_config();
        std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join("service_list.json"), json!(rows).to_string()))
            .map_err(|e| e.to_string())?;
        crate::store::save_node_config(&config).map_err(|e| e.to_string())?;
        self.reconnect |= changed;
        Ok(())
    }
}

pub fn show(ui: &mut Ui, st: &mut State) {
    ui.collapsing("服务器与第三方服务", |ui| {
        ui.label("勾选启用的服务，拖动左侧手柄调整顺序。");
        let mut reorder = None;
        let mut remove = None;
        for index in 0..st.services.entries.len() {
            let key = st.services.entries[index].key.clone();
            let title = if key == crate::net::DEFAULT_SIGNAL { format!("轻舟官方 · {key}") } else { key.clone() };
            let row = ui.push_id(&key, |ui| ui.horizontal(|ui| {
                ui.dnd_drag_source(ui.id().with("handle"), index, |ui| ui.label("☰")).response.on_hover_text("拖动排序");
                let entry = &mut st.services.entries[index];
                ui.checkbox(&mut entry.enabled, "");
                if ui.button(format!("{}  {title}", if entry.open { "▾" } else { "▸" })).clicked() { entry.open = !entry.open; }
            })).inner.response;
            if let Some(from) = row.dnd_release_payload::<usize>() { reorder = Some((*from, index)); }
            let entry = &st.services.entries[index];
            if !entry.open { continue; }
            let enabled = entry.enabled;
            ui.indent((&key, "details"), |ui| {
                ui.add_enabled_ui(enabled, |ui| match key.as_str() {
                    "RustDesk" => super::settings::rustdesk(ui, st),
                    "Tailscale" => tailscale(ui, st),
                    "Osmium" => {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("打开 Osmium").clicked() {
                                if let Err(e) = crate::osmium::launch_installed() { st.toast(e); }
                            }
                            ui.hyperlink_to("Osmium 网页主控", "https://web.osmiumremote.org/");
                            ui.hyperlink_to("下载", "https://www.osmiumremote.org/");
                        });
                    }
                    _ => { ui.label(format!("轻舟信令节点 · {key}")); }
                });
                if !EXTERNAL.contains(&key.as_str()) && key != crate::net::DEFAULT_SIGNAL && ui.small_button("移除节点").clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some((from, to)) = reorder {
            if from != to && from < st.services.entries.len() {
                let entry = st.services.entries.remove(from);
                st.services.entries.insert(to, entry);
            }
        } else if let Some(i) = remove { st.services.entries.remove(i); }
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
    ui.small(format!("{} · {}", if st.status.online { "当前信令" } else { "正在连接" }, st.status.addr));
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_page_opens_each_enabled_service() {
        let mut state = State::default();
        state.services = Services::restore(&NodeConfig::single(crate::net::DEFAULT_SIGNAL.into()), &Value::Null, None);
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
        click("服务器与第三方服务");
        for service in EXTERNAL { click(&format!("▸  {service}")); }
        let output = frame(vec![]);
        for action in ["登录 Tailscale", "刷新设备", "打开本机 RustDesk", "打开 Osmium", "Osmium 网页主控", "保存选择与顺序"] {
            locate(&output, action);
        }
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
