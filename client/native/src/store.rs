//! 本地轻量持久化：最近连接、设备备注。
//!
//! 不引第三方 JSON 库，沿用 identity.rs 的"极简取值"思路：
//! 每条记录一行，字段用 `\x1f`（单元分隔符）隔开，转义反斜杠和分隔符。
//! 用户数据目录与 identity.rs 一致。

use std::path::PathBuf;

use crate::app::Recent;

pub(crate) fn data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(base) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(base).join("qingzhou-remote");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Library/Application Support/qingzhou-remote");
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Ok(base) = std::env::var("XDG_DATA_HOME") {
            return PathBuf::from(base).join("qingzhou-remote");
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(".local/share/qingzhou-remote");
        }
    }
    std::env::temp_dir().join("qingzhou-remote")
}

const SEP: char = '\x1f';

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace(SEP, "\\u001f")
}

fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('\\') => out.push('\\'),
                Some('u') => {
                    let hex: String = it.by_ref().take(4).collect();
                    if let Ok(n) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(n) { out.push(ch) }
                    }
                }
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn recent_path() -> PathBuf {
    data_dir().join("recent.txt")
}

/// 界面缩放配置文件。存一个 f32 文本，如 "1.2"
fn ui_scale_path() -> PathBuf {
    data_dir().join("ui_scale.txt")
}

/// 读取界面缩放，缺省 1.0（标准字号）。用户可在设置里自由调到 0.8~2.0。
/// 只允许 0.8~2.0，防止误写坏配置把界面撑爆。
pub fn load_ui_scale() -> f32 {
    let Ok(text) = std::fs::read_to_string(ui_scale_path()) else {
        return 1.0;
    };
    text.trim().parse::<f32>().ok().map(|v| v.clamp(0.8, 2.0)).unwrap_or(1.0)
}

/// 保存界面缩放
pub fn save_ui_scale(scale: f32) {
    let v = scale.clamp(0.8, 2.0);
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(ui_scale_path(), format!("{v:.2}"));
}

/// 关闭窗口时是否最小化到托盘。默认 false——托盘在部分机器上不可用，
/// 默认直接退出才能保证"点 × 一定能关掉"，不让用户被困在后台进程里。
pub fn load_minimize_to_tray() -> bool {
    let Ok(text) = std::fs::read_to_string(data_dir().join("minimize_to_tray.txt")) else {
        return false;
    };
    text.trim() == "1"
}

/// 保存"关闭窗口时最小化到托盘"偏好
pub fn save_minimize_to_tray(on: bool) {
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(data_dir().join("minimize_to_tray.txt"), if on { "1" } else { "0" });
}

pub fn signal_endpoint(input: &str) -> Option<String> {
    let (official, official_port) = crate::net::DEFAULT_SIGNAL.rsplit_once(':')?;
    let default_port = if input.trim() == official { official_port.parse().ok()? } else { 21116 };
    let (host, port) = qzoj_proto::endpoint::parse(input, Some(default_port))?;
    Some(format!("{host}:{port}"))
}

/// 读取信令服务器地址。没配过时返回 None，由调用方用默认值。
pub fn load_server_addr() -> Option<String> {
    let text = std::fs::read_to_string(data_dir().join("server_addr.txt")).ok()?;
    let s = text.trim().to_string();
    if s.is_empty() { None } else { signal_endpoint(&s).or(Some(s)) }
}

/// Older versions stored just the active endpoint. Keep it available in the custom editor.
pub fn load_custom_server_addr() -> Option<String> {
    load_server_addr().filter(|addr| addr != crate::net::DEFAULT_SIGNAL).or_else(|| {
        std::fs::read_to_string(data_dir().join("custom_server_addr.txt")).ok()
            .map(|addr| addr.trim().to_owned()).filter(|addr| !addr.is_empty())
    })
}

/// 保存信令服务器地址。传空串表示恢复默认（删除配置）。
pub fn save_server_addr(addr: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir())?;
    let path = data_dir().join("server_addr.txt");
    // Keep a legacy custom endpoint when switching to the official preset for the first time.
    let addr = addr.trim();
    if addr.is_empty() || addr == crate::net::DEFAULT_SIGNAL {
        if let Some(previous) = load_server_addr().filter(|s| s != crate::net::DEFAULT_SIGNAL) {
            std::fs::write(data_dir().join("custom_server_addr.txt"), previous)?;
        }
    }
    if addr.is_empty() {
        match std::fs::remove_file(path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    } else {
        std::fs::write(path, addr)
    }
}

pub fn write_atomic(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(contents)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

use qzoj_proto::profile::{NodeProfile, SelectionPolicy};

pub fn official_profile() -> NodeProfile {
    NodeProfile {
        version: qzoj_proto::profile::PROFILE_VERSION,
        name: "官方服务器".into(),
        signals: vec![crate::net::DEFAULT_SIGNAL.into()],
        relays: Vec::new(),
        policy: SelectionPolicy::Automatic,
        sunshine_hosts: Vec::new(),
    }
}

pub fn profiles() -> Result<Vec<NodeProfile>, String> {
    let path = data_dir().join("profiles.json");
    match std::fs::read(path) {
        Ok(bytes) => {
            let profiles: Vec<NodeProfile> = serde_json::from_slice(&bytes).map_err(|e| format!("读取配置失败：{e}"))?;
            profiles.iter().map(NodeProfile::validated).collect()
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let legacy = legacy_node_config();
            if legacy.nodes.is_empty() {
                if data_dir().join("signal_nodes.txt").exists() || data_dir().join("server_addr.txt").exists() {
                    Ok(Vec::new())
                } else {
                    Ok(vec![official_profile()])
                }
            }
            else { Ok(vec![NodeProfile::from_legacy("已有配置", &legacy)?]) }
        }
        Err(e) => Err(e.to_string()),
    }
}

pub fn load_active_profile() -> Result<NodeProfile, String> {
    profiles()?.into_iter().next().ok_or_else(|| "请先选择节点配置".into())
}

pub fn activate_profile(profile: &NodeProfile) -> Result<(), String> {
    let profile = profile.validated()?;
    let mut profiles = profiles()?;
    profiles.retain(|p| p.name != profile.name);
    profiles.insert(0, profile);
    write_atomic(&data_dir().join("profiles.json"), &serde_json::to_vec(&profiles).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

pub fn remove_active_profile() -> Result<(), String> {
    let mut remaining = profiles()?;
    if !remaining.is_empty() { remaining.remove(0); }
    write_atomic(&data_dir().join("profiles.json"), &serde_json::to_vec(&remaining).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

pub fn load_node_config() -> qzoj_proto::nodes::NodeConfig {
    use qzoj_proto::nodes::NodeConfig;
    load_active_profile().map(|p| NodeConfig { nodes: p.signals, parallel: matches!(p.policy, SelectionPolicy::Automatic) })
        .unwrap_or_else(|_| NodeConfig { nodes: Vec::new(), parallel: false })
}

fn legacy_node_config() -> qzoj_proto::nodes::NodeConfig {
    use qzoj_proto::nodes::NodeConfig;
    if let Ok(text) = std::fs::read_to_string(data_dir().join("signal_nodes.txt")) {
        let mut lines = text.lines();
        let parallel = lines.next() == Some("parallel");
        return NodeConfig { nodes: lines.map(str::to_owned).collect(), parallel };
    }
    NodeConfig { nodes: load_server_addr().into_iter().collect(), parallel: false }
}

pub fn save_node_config(config: &qzoj_proto::nodes::NodeConfig) -> std::io::Result<()> {
    let valid = config.validated().map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let mut profile = load_active_profile().or_else(|_| NodeProfile::from_legacy("我的配置", &valid)).map_err(std::io::Error::other)?;
    if matches!(profile.policy, SelectionPolicy::Automatic | SelectionPolicy::Ordered) {
        profile.policy = if valid.parallel { SelectionPolicy::Automatic } else { SelectionPolicy::Ordered };
    }
    profile.signals = valid.nodes;
    activate_profile(&profile).map_err(std::io::Error::other)
}

/// 启动时读最近连接：最多 50 条，按时间倒序（写的时候就是倒序）
pub fn load_recent() -> Vec<Recent> {
    let Ok(text) = std::fs::read_to_string(recent_path()) else { return Vec::new() };
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split(SEP).collect();
        if f.len() < 6 { continue; }
        out.push(Recent {
            id: unesc(f[0]),
            name: unesc(f[1]),
            rt: f[2].parse().unwrap_or(0),
            time: unesc(f[3]),
            online: f[4] == "1",
            tag: Box::leak(unesc(f[5]).into_boxed_str()),
        });
        if out.len() >= 50 { break; }
    }
    out
}

/// 连接建立后记一条。同一个 ID 只保留最新一条。
pub fn push_recent(id: &str, name: &str, rt: u32, path: &str) {
    let mut list = load_recent();
    list.retain(|r| r.id != id);
    let now = chrono_like_now();
    list.insert(0, Recent {
        id: id.to_string(),
        name: if name.is_empty() { "未命名设备".into() } else { name.to_string() },
        rt,
        time: now,
        online: true,
        tag: Box::leak(path.to_string().into_boxed_str()),
    });
    list.truncate(50);
    let mut text = String::new();
    for r in &list {
        text.push_str(&format!(
            "{}{}{}{}{}{}{}{}{}{}{}\n",
            esc(&r.id), SEP, esc(&r.name), SEP, r.rt, SEP,
            esc(&r.time), SEP, if r.online { "1" } else { "0" }, SEP, esc(r.tag),
        ));
    }
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(recent_path(), text);
}

/// 清空最近连接记录
pub fn clear_recent() {
    let _ = std::fs::remove_file(recent_path());
}

/// 用量快照（服务端 QuotaView 的客户端镜像）
#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub trial_total: u64,
    pub trial_used: u64,
    pub trial_left: u64,
    pub paid_left: u64,
    pub total_left: u64,
    pub over: bool,
    /// 是否成功从服务端取到（false 时界面显示离线占位）
    pub loaded: bool,
}

/// 极简 HTTP GET。连不上就返回 None，不阻塞界面太久（1.5s 超时）。
pub fn fetch_usage(signal_addr: &str, id: &str) -> Option<Usage> {
    use std::io::{Read, Write};
    use std::net::{TcpStream, ToSocketAddrs};
    use std::time::Duration;

    let (host, _) = qzoj_proto::endpoint::parse(signal_addr, Some(21116))?;
    let addr = format!("{host}:8080");
    let mut s = addr.to_socket_addrs().ok()?.find_map(|a| {
        TcpStream::connect_timeout(&a, Duration::from_millis(1200)).ok()
    })?;
    s.set_read_timeout(Some(Duration::from_millis(1500))).ok()?;
    s.set_write_timeout(Some(Duration::from_millis(1500))).ok()?;
    let req = format!("GET /api/client/usage?id={id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).ok()?;
    let mut buf = String::new();
    s.read_to_string(&mut buf).ok()?;
    let body = buf.split_once("\r\n\r\n")?.1;
    let num = |k: &str| -> u64 {
        let pat = format!("\"{k}\":");
        body.find(&pat)
            .and_then(|i| body[i + pat.len()..].trim_start().split(|c: char| !c.is_ascii_digit()).next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    Some(Usage {
        trial_total: num("trial_total"),
        trial_used: num("trial_used"),
        trial_left: num("trial_left"),
        paid_left: num("paid_left"),
        total_left: num("total_left"),
        over: body.contains("\"over\":true"),
        loaded: true,
    })
}

/// 不依赖 chrono：本地时间 HH:MM，够界面显示用
fn chrono_like_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // 取本地时区偏移：这里简化为 UTC+8（产品主要面向国内用户）
    let t = (secs + 8 * 3600) % 86400;
    format!("{:02}:{:02}", t / 3600, (t % 3600) / 60)
}

/* ==========================================================================
   安全：固定密码（加盐 SHA256）、设备白名单、审计日志
   ========================================================================== */

use sha2::{Digest, Sha256};

/// 固定密码存硬盘的格式：salt(hex) + hash(hex)，中间一个 \x1f
fn security_path() -> PathBuf { data_dir().join("security.txt") }

/// 用盐和明文算 SHA256
fn hash_pwd(salt_hex: &str, pwd: &str) -> String {
    let salt = hex::decode(salt_hex).unwrap_or_default();
    let mut h = Sha256::new();
    h.update(&salt);
    h.update(pwd.as_bytes());
    hex::encode(&h.finalize())
}

/// 生成随机盐（用系统时间 + 进程 ID 派生，够本地用）
fn new_salt() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let seed = SystemTime::now().duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64).unwrap_or(1)
        ^ (std::process::id() as u64).wrapping_mul(0x9E3779B9);
    let mut h = Sha256::new();
    h.update(seed.to_be_bytes());
    hex::encode(&h.finalize()[..16])
}

/// 设置固定密码：存盐和哈希，不存明文。传空串表示清除。
pub fn set_fixed_pwd(pwd: &str) {
    let path = security_path();
    if pwd.is_empty() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let salt = new_salt();
    let hash = hash_pwd(&salt, pwd.trim());
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(&path, format!("{salt}\x1f{hash}\n"));
}

/// 校验固定密码
pub fn check_fixed_pwd(pwd: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(security_path()) else { return false };
    let line = text.lines().next().unwrap_or("");
    let mut it = line.split('\x1f');
    let (Some(salt), Some(hash)) = (it.next(), it.next()) else { return false };
    hash_pwd(salt, pwd.trim()) == hash
}

/// 是否设了固定密码
pub fn has_fixed_pwd() -> bool {
    std::fs::metadata(security_path()).is_ok()
}

/// 读取一个布尔型锁定开关（如 lock_on_start）。缺省时用 `default`。
pub fn load_lock_flag(name: &str, default: bool) -> bool {
    match std::fs::read_to_string(data_dir().join(format!("{name}.txt"))) {
        Ok(t) => t.trim() == "1",
        Err(_) => default,
    }
}

/// 保存一个布尔型锁定开关
pub fn save_lock_flag(name: &str, on: bool) {
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(
        data_dir().join(format!("{name}.txt")),
        if on { "1" } else { "0" },
    );
}

/* ---------------- 设备白名单 ---------------- */

fn whitelist_path() -> PathBuf { data_dir().join("whitelist.txt") }

use qzoj_proto::permissions::HostPermissions;

type TrustRecord = (HostPermissions, Option<[u8; 32]>);

fn trust_list() -> std::collections::BTreeMap<String, TrustRecord> {
    let text = std::fs::read_to_string(whitelist_path()).unwrap_or_default();
    text.lines().filter_map(|line| {
        let (id, grants) = match line.split_once('\t') {
            Some((id, json)) => (id, serde_json::from_str(json).ok()?),
            None => (line.trim(), (HostPermissions::default(), None)),
        };
        valid_trust_id(id).then(|| (id.to_owned(), grants))
    }).collect()
}

fn valid_trust_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn trusted_permissions(id: &str) -> Option<HostPermissions> { trust_list().get(id).map(|r| r.0) }
pub fn device_key(id: &str) -> Option<[u8; 32]> { trust_list().get(id)?.1 }
pub fn trusted_devices() -> Vec<(String, HostPermissions, bool)> {
    trust_list().into_iter().map(|(id, (permissions, key))| (id, permissions, key.is_some())).collect()
}

pub fn set_trust(id: &str, permissions: Option<HostPermissions>) -> std::io::Result<()> {
    let key = device_key(id);
    write_trust(id, permissions.map(|p| (p, key)))
}

pub fn save_verified_device(id: &str, permissions: HostPermissions, key: [u8; 32]) -> std::io::Result<()> {
    write_trust(id, Some((permissions, Some(key))))
}

fn write_trust(id: &str, permissions: Option<TrustRecord>) -> std::io::Result<()> {
    if !valid_trust_id(id) { return Err(std::io::ErrorKind::InvalidInput.into()); }
    let mut list = trust_list();
    match permissions {
        Some(p) => { list.insert(id.to_owned(), p); }
        None => { list.remove(id); }
    }
    let mut text = String::new();
    for (id, p) in list {
        text.push_str(&format!("{}\t{}\n", id, serde_json::to_string(&p)?));
    }
    write_atomic(&whitelist_path(), text.as_bytes())
}

#[cfg(test)]
mod trust_regression {
    use super::*;

    #[test]
    fn permission_gate_persisted_pairing_and_revocation() {
        const CHILD: &str = "QZ_TRUST_TEST_DIR";
        if std::env::var_os(CHILD).is_none() {
            let data = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "store::trust_regression::permission_gate_persisted_pairing_and_revocation"])
                .env(CHILD, data.path()).env("LOCALAPPDATA", data.path())
                .env("XDG_DATA_HOME", data.path()).env("HOME", data.path()).status().unwrap();
            assert!(status.success());
            return;
        }
        std::fs::create_dir_all(data_dir()).unwrap();
        std::fs::write(whitelist_path(), "123456789\n").unwrap();
        assert_eq!(trusted_permissions("123456789"), Some(HostPermissions::default()));
        assert_eq!(device_key("123456789"), None);
        let allowed = HostPermissions { files: true, ..Default::default() };
        set_trust("123456789", Some(allowed)).unwrap();
        save_verified_device("123456789", allowed, [7; 32]).unwrap();
        assert_eq!(device_key("123456789"), Some([7; 32]));
        assert_eq!(trusted_permissions("123456789"), Some(allowed));
        assert_eq!(trusted_permissions("987654321"), None);
        set_trust("123456789", None).unwrap();
        assert_eq!(trusted_permissions("123456789"), None);
        assert_eq!(device_key("123456789"), None);
    }
}

/* ---------------- 审计日志（本地，不上传） ---------------- */

fn audit_path() -> PathBuf { data_dir().join("audit.log") }

/// 记一条审计：时间 + 事件 + 详情
pub fn audit(event: &str, detail: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let t = (secs + 8 * 3600) % 86400;
    let stamp = format!("{:02}:{:02}:{:02}", t / 3600, (t % 3600) / 60, t % 60);
    let line = format!("{}  {}  {}\n", stamp, event, detail.replace('\n', " "));
    let _ = std::fs::create_dir_all(data_dir());
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(audit_path()) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// 最近 N 条审计（新到旧）
pub fn audit_recent(n: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(audit_path()) else { return Vec::new() };
    let mut lines: Vec<String> = text.lines().rev().take(n).map(|s| s.to_string()).collect();
    lines.truncate(n);
    lines
}
