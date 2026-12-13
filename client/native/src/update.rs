//! 手动更新。信任范围仅为内置官网 HTTPS 清单，不接受账号或自建节点指定的地址。
use crate::{
    theme::Palette,
    widgets::{button, BtnKind},
};
use egui::{vec2, Ui};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::TempPath;

const SITE: &str = "https://xn--eprp19h.xn--0iv.gay/";
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_SETUP: u64 = 512 * 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Manifest {
    version: String,
    packages: Packages,
}
#[derive(Deserialize)]
struct Packages {
    windows: Package,
}
#[derive(Deserialize)]
struct Package {
    url: String,
    size: u64,
    sha256: String,
}

// 发行渠道使用 x.y.z-beta.N 和 x.y.z，正式版排在同版本号的所有 beta 之后。
fn version(s: &str) -> Result<([u32; 3], bool, u32)> {
    const INVALID: &str = "版本号格式不受支持";
    fn number(s: &str) -> Result<u32> {
        if !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
            return Err(INVALID);
        }
        s.parse().map_err(|_| INVALID)
    }
    let (core, stable, beta) = match s.split_once("-beta.") {
        Some((core, n)) => (core, false, number(n)?),
        None => (s, true, 0),
    };
    let mut parts = core.split('.');
    let mut next = || number(parts.next().ok_or(INVALID)?);
    let nums = [next()?, next()?, next()?];
    if parts.next().is_some() {
        return Err(INVALID);
    }
    Ok((nums, stable, beta))
}

fn parse(bytes: &[u8], installed: &str) -> Result<Option<Manifest>> {
    const INVALID: &str = "官网更新清单无效";
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(INVALID);
    }
    let m: Manifest = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let v = &m.version;
    let newer = version(v)? > version(installed)?;
    let p = &m.packages.windows;
    // 精确匹配相对路径，避免对任意 URL 做拼接、解码或跳转。
    if p.url != format!("previews/v{v}/QingzhouRemote-Setup-{v}.exe")
        || !(1..=MAX_SETUP).contains(&p.size)
        || p.sha256.len() != 64
        || !p
            .sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(INVALID);
    }
    Ok(newer.then_some(m))
}

fn get(path: &str, seconds: u64) -> Result<ureq::Response> {
    let response = ureq::AgentBuilder::new()
        .https_only(true)
        .redirects(0)
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(seconds))
        .build()
        .get(&format!("{SITE}{path}"))
        .set("Accept-Encoding", "identity")
        .set("Cache-Control", "no-cache")
        .call()
        .map_err(|_| "无法获取官网更新，请检查网络或稍后重试")?;
    if response.status() != 200 {
        return Err("官网响应异常，已停止更新");
    }
    Ok(response)
}

fn check() -> Result<Stage> {
    let mut bytes = Vec::new();
    get("client-update.json", 20)?
        .into_reader()
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "读取更新清单失败")?;
    Ok(match parse(&bytes, env!("CARGO_PKG_VERSION"))? {
        Some(m) => Stage::Available(m),
        None => Stage::Message("当前已是最新版本"),
    })
}

fn verify(
    mut input: impl Read,
    mut output: impl Write,
    p: &Package,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0;
    loop {
        let n = input.read(&mut buf).map_err(|_| "读取安装包失败")?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > p.size {
            return Err("安装包超过清单长度");
        }
        hash.update(&buf[..n]);
        output
            .write_all(&buf[..n])
            .map_err(|_| "写入安装包失败，请检查磁盘空间")?;
        progress(total);
    }
    if total != p.size || hex::encode(hash.finalize()) != p.sha256 {
        return Err("安装包长度或 SHA-256 校验失败");
    }
    Ok(())
}

fn download(m: Manifest, state: &Shared) -> Result<Stage> {
    let p = &m.packages.windows;
    let response = get(&p.url, 600)?;
    if let Some(length) = response.header("Content-Length") {
        if length.parse::<u64>().ok() != Some(p.size) {
            return Err("安装包长度不符");
        }
    }
    let mut file = tempfile::Builder::new()
        .prefix("QingzhouRemote-Setup-")
        .suffix(".exe")
        .tempfile()
        .map_err(|_| "无法创建临时安装包")?;
    verify(response.into_reader(), &mut file, p, |n| {
        *state.lock().unwrap() = Stage::Downloading(n, p.size);
    })?;
    Ok(Stage::Ready(m, file.into_temp_path()))
}

fn install(m: Manifest, path: TempPath) -> Result<Stage> {
    // 从重新校验到创建进程一直持有只允许其他读取者的句柄。
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .map_err(|_| "无法重新打开安装包，请重新下载")?;
    verify(&mut file, io::sink(), &m.packages.windows, |_| {})?;
    let mut child = Command::new(path.as_os_str())
        .spawn()
        .map_err(|_| "无法启动安装程序，请重试或前往官网")?;
    drop(file);
    let _ = child.wait();
    Ok(Stage::Message("安装向导已关闭"))
}

enum Stage {
    Message(&'static str),
    Busy(&'static str),
    Available(Manifest),
    Downloading(u64, u64),
    Ready(Manifest, TempPath),
}
type Shared = Arc<Mutex<Stage>>;

fn start(ui: &Ui, shared: &Shared, job: impl FnOnce(&Shared) -> Result<Stage> + Send + 'static) {
    let state = Arc::clone(shared);
    let ctx = ui.ctx().clone();
    if std::thread::Builder::new()
        .name("client-update".into())
        .spawn(move || {
            let result = job(&state).unwrap_or_else(Stage::Message);
            *state.lock().unwrap() = result;
            ctx.request_repaint();
        })
        .is_err()
    {
        *shared.lock().unwrap() = Stage::Message("无法启动更新任务");
    }
    ui.ctx().request_repaint();
}

pub(crate) fn show(ui: &mut Ui, pal: &Palette) {
    let id = ui.make_persistent_id("windows-updater");
    let shared = ui.data_mut(|d| {
        d.get_temp_mut_or_insert_with(id, || Arc::new(Mutex::new(Stage::Message(""))))
            .clone()
    });
    let mut state = shared.lock().unwrap();
    let primary =
        |ui: &mut Ui, label| button(ui, pal, label, BtnKind::Primary, vec2(124.0, 32.0)).clicked();
    let cancel = |ui: &mut Ui| button(ui, pal, "取消", BtnKind::Ghost, vec2(72.0, 32.0)).clicked();
    match &*state {
        Stage::Message(msg) => {
            if primary(ui, "检查软件更新") {
                *state = Stage::Busy("正在检查官网更新…");
                drop(state);
                start(ui, &shared, |_| check());
            } else if !msg.is_empty() {
                ui.label(*msg);
            }
        }
        Stage::Busy(msg) => {
            ui.label(*msg);
        }
        Stage::Downloading(done, size) => {
            ui.label(format!("正在下载 {}%", done * 100 / size));
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        Stage::Available(m) => {
            ui.label(format!(
                "发现新版 {}（{:.1} MiB）",
                m.version,
                m.packages.windows.size as f64 / 1048576.0
            ));
            if primary(ui, "下载安装包") {
                let busy = Stage::Downloading(0, m.packages.windows.size);
                if let Stage::Available(m) = std::mem::replace(&mut *state, busy) {
                    drop(state);
                    start(ui, &shared, move |s| download(m, s));
                }
            } else if cancel(ui) {
                *state = Stage::Message("");
            }
        }
        Stage::Ready(m, _) => {
            ui.label(format!("{} 安装包已通过长度和 SHA-256 校验。启动安装向导后，请先结束会话，再从托盘退出轻舟远程。", m.version));
            if primary(ui, "确认启动安装") {
                let busy = Stage::Busy(
                    "正在复核安装包，启动后请按安装向导操作。请自行结束会话并从托盘退出。",
                );
                if let Stage::Ready(m, path) = std::mem::replace(&mut *state, busy) {
                    drop(state);
                    start(ui, &shared, move |_| install(m, path));
                }
            } else if cancel(ui) {
                *state = Stage::Message("");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_legacy_and_stable_versions() {
        let versions = [
            "1.0.0",
            "1.0.1-beta.9",
            "1.0.1-beta.10",
            "1.0.1-beta.23",
            "1.0.1-beta.24",
            "1.0.1",
            "1.0.2-beta.1",
        ];
        for pair in versions.windows(2) {
            assert!(version(pair[0]).unwrap() < version(pair[1]).unwrap());
        }
        for bad in [
            "1.0",
            "1.0.1.2",
            "1.0.1-beta.-1",
            "1.0.1-beta.01",
            "1.0.1-beta.4294967296",
            "1.0.1/../x",
        ] {
            assert!(version(bad).is_err());
        }
    }

    fn fixture() -> serde_json::Value {
        serde_json::json!({"version":"1.0.1-beta.24","packages":{"windows":{
            "url":"previews/v1.0.1-beta.24/QingzhouRemote-Setup-1.0.1-beta.24.exe",
            "size":3, "sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        }, "android":{}}})
    }

    #[test]
    fn refuses_downgrade_and_untrusted_packages() {
        let bytes = fixture().to_string();
        assert!(parse(bytes.as_bytes(), "1.0.1-beta.23").unwrap().is_some());
        for current in ["1.0.1-beta.24", "1.0.1-beta.25", "1.0.1"] {
            assert!(parse(bytes.as_bytes(), current).unwrap().is_none());
        }
        for url in [
            "https://example.com/setup.exe",
            "//example.com",
            "../setup.exe",
            "previews/v1.0.1-beta.23/QingzhouRemote-Setup-1.0.1-beta.23.exe",
        ] {
            let mut data = fixture();
            data["packages"]["windows"]["url"] = url.into();
            assert!(parse(data.to_string().as_bytes(), "1.0.0").is_err());
        }
        for (key, value) in [
            ("size", 0.into()),
            ("size", (MAX_SETUP + 1).into()),
            ("size", 1.5.into()),
            ("sha256", "A".repeat(64).into()),
            ("sha256", "a".into()),
        ] {
            let mut data = fixture();
            data["packages"]["windows"][key] = value;
            assert!(parse(data.to_string().as_bytes(), "1.0.0").is_err());
        }
    }

    #[test]
    fn rejects_short_long_and_tampered_content() {
        let p = parse(fixture().to_string().as_bytes(), "1.0.0")
            .unwrap()
            .unwrap()
            .packages
            .windows;
        let mut out = vec![];
        verify(&b"abc"[..], &mut out, &p, |_| {}).unwrap();
        assert_eq!(out, b"abc");
        for bytes in ["ab", "abcd", "abd"] {
            assert!(verify(bytes.as_bytes(), io::sink(), &p, |_| {}).is_err());
        }
    }
}
