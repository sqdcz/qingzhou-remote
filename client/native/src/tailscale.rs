use serde_json::Value;
use std::{net::IpAddr, path::PathBuf, process::{Command, Stdio}, sync::{mpsc, Mutex}, time::{Duration, Instant}};

#[derive(Default)]
pub struct Tailscale {
    pub message: String,
    pub peers: Vec<(String, IpAddr)>,
    events: Option<mpsc::Receiver<Event>>,
}

enum Event {
    Authorize(String),
    Done(Result<Status, String>, bool),
}

struct Status {
    state: String,
    auth_url: Option<String>,
    peers: Vec<(String, IpAddr)>,
    local_ips: Vec<IpAddr>,
}

fn parse_status(bytes: &[u8]) -> Result<Status, String> {
    let json: Value = serde_json::from_slice(bytes).map_err(|_| "无法读取 Tailscale 状态".to_owned())?;
    let state = json["BackendState"].as_str().ok_or("Tailscale 状态缺少 BackendState")?.to_string();
    let auth_url = json["AuthURL"].as_str().filter(|s| s.starts_with("https://login.tailscale.com/"))
        .map(str::to_owned);
    let mut peers = Vec::new();
    let mut local_ips = Vec::new();
    if state == "Running" {
        local_ips.extend(json["Self"]["TailscaleIPs"].as_array().into_iter().flatten()
            .filter_map(|value| value.as_str()?.parse::<IpAddr>().ok())
            .filter(|ip| qzoj_proto::endpoint::direct_network(*ip) == qzoj_proto::endpoint::DirectNetwork::Tailscale));
        for peer in json["Peer"].as_object().into_iter().flat_map(|peers| peers.values()) {
            if peer["Online"].as_bool() != Some(true) { continue; }
            let Some(ip) = peer["TailscaleIPs"].as_array().into_iter().flatten()
                .filter_map(|v| v.as_str()?.parse::<IpAddr>().ok()).next() else { continue };
            let name = ["HostName", "DNSName"].into_iter().find_map(|k| peer[k].as_str().filter(|s| !s.is_empty()))
                .unwrap_or("Tailscale 设备");
            peers.push((name.trim_end_matches('.').to_owned(), ip));
        }
    }
    peers.sort();
    Ok(Status { state, auth_url, peers, local_ips })
}

fn cli() -> Result<Command, String> {
    #[cfg(windows)]
    let paths: Vec<_> = {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let cwd = std::env::current_dir().ok();
        ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].into_iter().filter_map(std::env::var_os)
            .map(|p| PathBuf::from(p).join("Tailscale/tailscale.exe"))
            .chain(std::env::split_paths(&path).filter(|dir| dir.is_absolute() && Some(dir) != cwd.as_ref())
                .map(|dir| dir.join("tailscale.exe"))).collect()
    };
    #[cfg(not(windows))]
    let paths = [PathBuf::from("/usr/bin/tailscale"), PathBuf::from("/usr/local/bin/tailscale"),
        PathBuf::from("/Applications/Tailscale.app/Contents/MacOS/Tailscale")];
    let path = paths.into_iter().find(|p| p.is_absolute() && p.is_file()).ok_or("未检测到 Tailscale，请先安装官方客户端")?;
    #[allow(unused_mut)]
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(0x08000000); }
    Ok(cmd)
}

fn status() -> Result<Status, String> {
    let out = cli()?.args(["status", "--json"]).output().map_err(|e| e.to_string())?;
    parse_status(&out.stdout).map_err(|_| "无法读取 Tailscale 状态，请确认本机 Tailscale 服务正在运行".into())
}

struct AddressCache {
    ips: Vec<IpAddr>,
    updated: Option<Instant>,
    running: bool,
}

static ADDRESSES: Mutex<AddressCache> = Mutex::new(AddressCache {
    ips: Vec::new(), updated: None, running: false,
});

/// The connection advertisement runs on the UI thread, so refresh the CLI cache in the background.
pub fn local_ips() -> Vec<IpAddr> {
    let mut cache = ADDRESSES.lock().unwrap();
    let stale = cache.updated.map_or(true, |t| t.elapsed() >= Duration::from_secs(30));
    if stale && !cache.running {
        cache.running = std::thread::Builder::new().name("qz-tailscale-addresses".into()).spawn(|| {
            let ips = status().map(|status| status.local_ips).unwrap_or_default();
            let mut cache = ADDRESSES.lock().unwrap();
            cache.ips = ips;
            cache.updated = Some(Instant::now());
            cache.running = false;
        }).is_ok();
    }
    cache.ips.clone()
}

fn run(login: bool, events: &mpsc::Sender<Event>, ctx: &egui::Context) -> Result<Status, String> {
    let first = status()?;
    if !login || first.state == "Running" { return Ok(first); }
    let mut child = cli()?.args(["up", "--timeout=3m"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(185);
    let mut opened = None;
    let result = loop {
        let current = match status() { Ok(s) => s, Err(e) => break Err(e) };
        if current.state == "Running" { break Ok(current); }
        if let Some(url) = current.auth_url {
            if opened.as_ref() != Some(&url) {
                if events.send(Event::Authorize(url.clone())).is_err() { break Err("登录已结束".into()); }
                opened = Some(url);
                ctx.request_repaint();
            }
        }
        if Instant::now() >= deadline { break Err("登录超时，可重新登录或刷新设备".into()); }
        match child.try_wait() {
            Ok(Some(code)) if !code.success() => break Err("Tailscale 连接未完成，请检查官方客户端状态后重试".into()),
            Err(e) => break Err(e.to_string()),
            _ => (),
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

impl Tailscale {
    pub fn busy(&self) -> bool { self.events.is_some() }

    pub fn start(&mut self, login: bool, ctx: &egui::Context) {
        if self.busy() { return; }
        let (tx, rx) = mpsc::channel();
        let context = ctx.clone();
        self.message = if login { "正在连接本机 Tailscale…" } else { "正在读取 tailnet…" }.into();
        self.events = Some(rx);
        std::thread::spawn(move || {
            let result = run(login, &tx, &context);
            let _ = tx.send(Event::Done(result, login));
            context.request_repaint();
        });
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.events.as_ref() else { return };
        match rx.try_recv() {
            Ok(Event::Authorize(url)) => {
                ctx.open_url(egui::OpenUrl::new_tab(url));
                self.message = "请在浏览器完成 Tailscale 登录".into();
                ctx.request_repaint();
            }
            Ok(Event::Done(result, login)) => {
                self.events = None;
                self.peers.clear();
                self.message = match result {
                    Ok(s) if s.state == "Running" => {
                        let mut cache = ADDRESSES.lock().unwrap();
                        cache.ips = s.local_ips;
                        cache.updated = Some(Instant::now());
                        drop(cache);
                        self.peers = s.peers;
                        if login {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        }
                        format!("已连接 tailnet · {} 台在线设备", self.peers.len())
                    }
                    Ok(s) => format!("Tailscale 状态：{}", s.state),
                    Err(e) => e,
                };
            }
            Err(mpsc::TryRecvError::Disconnected) => { self.events = None; self.message = "Tailscale 状态读取已结束".into(); }
            Err(mpsc::TryRecvError::Empty) => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_authorization_returns_focus_and_discovered_devices_to_client() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut tailscale = Tailscale { events: Some(rx), ..Default::default() };
        tx.send(Event::Authorize("https://login.tailscale.com/a/test".into())).unwrap();
        let output = ctx.run(Default::default(), |ctx| tailscale.poll(ctx));
        assert!(output.platform_output.commands.iter().any(|cmd| matches!(cmd, egui::OutputCommand::OpenUrl(url)
            if url.url == "https://login.tailscale.com/a/test")));
        let peer = ("desk".to_owned(), "100.64.0.7".parse().unwrap());
        tx.send(Event::Done(Ok(Status { state: "Running".into(), auth_url: None, peers: vec![peer.clone()], local_ips: Vec::new() }), true)).unwrap();
        let output = ctx.run(Default::default(), |ctx| tailscale.poll(ctx));
        assert!(output.viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Focus))));
        assert_eq!(tailscale.peers, [peer]);
        assert!(!tailscale.busy());
    }

    #[test]
    fn discovers_only_online_tailnet_peers_and_official_login_urls() {
        let status = parse_status(br#"{"BackendState":"Running","Self":{"TailscaleIPs":["100.64.12.1","fd7a:115c:a1e0::1","127.0.0.1"]},"Peer":{"a":{"Online":true,"HostName":"office","TailscaleIPs":["100.64.12.8"]},"b":{"Online":false,"TailscaleIPs":["100.64.12.9"]}}}"#).unwrap();
        assert_eq!(status.peers, vec![("office".into(), "100.64.12.8".parse().unwrap())]);
        assert_eq!(status.local_ips, ["100.64.12.1".parse::<IpAddr>().unwrap(), "fd7a:115c:a1e0::1".parse().unwrap()]);
        let pending = parse_status(br#"{"BackendState":"NeedsLogin","AuthURL":"https://login.tailscale.com/a/test"}"#).unwrap();
        assert!(pending.auth_url.is_some());
        assert!(parse_status(br#"{"BackendState":"NeedsLogin","AuthURL":"https://login.tailscale.com.example.org/a"}"#).unwrap().auth_url.is_none());
    }
}
