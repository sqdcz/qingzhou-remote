//! 文件传输：分片发送 + 接收写盘。
//!
//! 走数据通道的 FileOffer / FileChunk / FileAck 消息，
//! 与画面共用一条连接，但用独立的 id 区分多个文件。

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use qzoj_proto::*;

use crate::net::transport::Outbox;

/// 分片大小：64 KB。TCP 上足够大，又不至于让单帧超过中继缓冲
const CHUNK: usize = 64 * 1024;

/// UI 侧看到的传输进度
#[derive(Debug, Clone)]
pub struct Progress {
    pub id: u64,
    pub name: String,
    pub sent: u64,
    pub total: u64,
    pub done: bool,
    pub incoming: bool,
}

/// 共享进度表：UI 读，传输线程写
pub type ProgressMap = Arc<Mutex<Vec<Progress>>>;

/// 接收端把文件写哪：用户数据目录/downloads
fn download_dir() -> PathBuf {
    let dir = dirs_fallback();
    let d = dir.join("downloads");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn dirs_fallback() -> PathBuf {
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

fn update(pm: &ProgressMap, id: u64, sent: u64, done: bool) {
    let mut list = pm.lock().unwrap();
    if let Some(p) = list.iter_mut().find(|p| p.id == id) {
        p.sent = sent;
        p.done = done;
    }
}

fn push(pm: &ProgressMap, p: Progress) {
    let mut list = pm.lock().unwrap();
    list.retain(|x| x.id != p.id);
    list.push(p);
}

/// 发送一个文件（在独立线程里跑，不卡 UI）
pub fn send_file(out: Outbox, pm: ProgressMap, path: PathBuf, id: u64) -> Result<(), String> {
    let mut f = File::open(&path).map_err(|e| e.to_string())?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    push(&pm, Progress { id, name: name.clone(), sent: 0, total: size, done: false, incoming: false });
    crate::store::audit("发送文件", &format!("{name} ({size} 字节)"));

    out.send(&Msg::FileOffer(FileOffer { id, name, size }))?;
    thread::Builder::new()
        .name("qz-file-send".into())
        .spawn(move || {
            let mut buf = vec![0u8; CHUNK];
            let mut sent = 0u64;
            loop {
                match f.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = FileChunk { id, offset: sent, data: buf[..n].to_vec() };
                        if out.send(&Msg::FileChunk(chunk)).is_err() {
                            break;
                        }
                        sent += n as u64;
                        update(&pm, id, sent, false);
                    }
                    Err(_) => break,
                }
            }
            update(&pm, id, sent, true);
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// 接收端状态：当前在写哪个文件
pub struct Receiver {
    pm: ProgressMap,
    files: Arc<Mutex<std::collections::HashMap<u64, (String, File, u64)>>>,
}

impl Receiver {
    pub fn new(pm: ProgressMap) -> Self {
        Self { pm, files: Arc::new(Mutex::new(std::collections::HashMap::new())) }
    }

    pub fn on_offer(&mut self, offer: FileOffer, out: &Outbox) {
        // 安全检查：文件名不能带路径分隔符
        let safe = offer.name.replace(['/', '\\'], "_").replace("..", "_");
        let path = download_dir().join(&safe);
        match OpenOptions::new().create(true).write(true).truncate(true).open(&path) {
            Ok(f) => {
                push(&self.pm, Progress {
                    id: offer.id, name: safe.clone(), sent: 0, total: offer.size,
                    done: false, incoming: true,
                });
                crate::store::audit("接收文件", &format!("{safe} ({})", offer.size));
                self.files.lock().unwrap().insert(offer.id, (safe, f, 0));
                let _ = out.send(&Msg::FileAck(FileAck { id: offer.id, received: 0, accept: true }));
            }
            Err(_) => {
                let _ = out.send(&Msg::FileAck(FileAck { id: offer.id, received: 0, accept: false }));
            }
        }
    }

    pub fn on_chunk(&mut self, chunk: FileChunk) {
        let (done, received, name) = {
            let mut files = self.files.lock().unwrap();
            let Some((name, f, received)) = files.get_mut(&chunk.id) else { return };
            if f.write_all(&chunk.data).is_err() { return; }
            *received = chunk.offset + chunk.data.len() as u64;
            let total = self.pm.lock().unwrap()
                .iter().find(|p| p.id == chunk.id).map(|p| p.total).unwrap_or(0);
            (*received >= total && total > 0, *received, name.clone())
        };
        update(&self.pm, chunk.id, received, done);
        if done {
            crate::store::audit("文件接收完成", &name);
        }
    }

    pub fn on_ack(&mut self, ack: FileAck) {
        if !ack.accept {
            let list = self.pm.lock().unwrap();
            if let Some(p) = list.iter().find(|p| p.id == ack.id) {
                crate::store::audit("对方拒绝文件", &p.name);
            }
        }
    }
}

/* ---------------- 全局进度表（UI 与传输线程共用） ---------------- */

use std::sync::OnceLock;

static GLOBAL_PM: OnceLock<ProgressMap> = OnceLock::new();

pub fn progress_map() -> ProgressMap {
    GLOBAL_PM.get_or_init(|| Arc::new(Mutex::new(Vec::new()))).clone()
}

/// UI 拉取并转成界面显示结构
pub fn ui_progress() -> Vec<crate::app::Transfer> {
    let list = progress_map();
    let guard = list.lock().unwrap();
    guard.iter().map(|p| crate::app::Transfer {
        name: p.name.clone(),
        detail: format!("{:.1} / {:.1} MB{}", p.sent as f64 / 1e6, p.total as f64 / 1e6,
            if p.incoming { " · 接收" } else { " · 发送" }),
        progress: if p.total > 0 { p.sent as f32 / p.total as f32 } else { 0.0 },
        done: p.done,
    }).collect()
}

/* ---------------- 当前会话的发件箱（供 UI 直接发文件） ---------------- */

static CURRENT_OUTBOX: OnceLock<Mutex<Option<Outbox>>> = OnceLock::new();

fn current_outbox() -> &'static Mutex<Option<Outbox>> {
    CURRENT_OUTBOX.get_or_init(|| Mutex::new(None))
}

pub fn set_current_outbox(out: Outbox) {
    *current_outbox().lock().unwrap() = Some(out);
}

pub fn clear_current_outbox() {
    *current_outbox().lock().unwrap() = None;
}

/// UI 直接调用：给当前会话发文件
pub fn send_file_current(path: PathBuf) -> Result<(), String> {
    let out = current_outbox().lock().unwrap().clone().ok_or("没有连接中的会话")?;
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    send_file(out, progress_map(), path, id)
}

pub fn has_session() -> bool {
    current_outbox().lock().unwrap().is_some()
}
