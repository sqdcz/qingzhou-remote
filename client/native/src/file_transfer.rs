//! 文件传输：分片发送 + 接收写盘。
//!
//! 走数据通道的 FileOffer / FileChunk / FileAck 消息，
//! 与画面共用一条连接，但用独立的 id 区分多个文件。

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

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
    pub failed: bool,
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

/// id → 对端已确认字节数。发送线程靠它做窗口流控，避免把大文件一次性塞进队列。
static ACKS: OnceLock<Mutex<std::collections::HashMap<u64, Arc<std::sync::atomic::AtomicU64>>>> = OnceLock::new();

fn ack_map() -> &'static Mutex<std::collections::HashMap<u64, Arc<std::sync::atomic::AtomicU64>>> {
    ACKS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn wait_ack(ack: &std::sync::atomic::AtomicU64, target: u64, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while ack.load(std::sync::atomic::Ordering::Acquire) < target {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    true
}

/// 发送一个文件（在独立线程里跑，不卡 UI）
pub fn send_file(out: Outbox, pm: ProgressMap, path: PathBuf, id: u64) -> Result<(), String> {
    let mut f = File::open(&path).map_err(|e| e.to_string())?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    push(&pm, Progress { id, name: name.clone(), sent: 0, total: size, done: false, incoming: false, failed: false });
    crate::store::audit("发送文件", &format!("{name} ({size} 字节)"));

    out.send(&Msg::FileOffer(FileOffer { id, name: name.clone(), size }))?;
    let ack = Arc::new(std::sync::atomic::AtomicU64::new(0));
    ack_map().lock().unwrap().insert(id, ack.clone());
    thread::Builder::new()
        .name("qz-file-send".into())
        .spawn(move || {
            let mut buf = vec![0u8; CHUNK];
            let mut sent = 0u64;
            let mut failed = false;
            loop {
                match f.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = FileChunk { id, offset: sent, data: buf[..n].to_vec() };
                        if out.send(&Msg::FileChunk(chunk)).is_err() { failed = true; break; }
                        sent += n as u64;
                        update(&pm, id, sent, false);
                        // 2 MiB 窗口：既不会把 GB 级文件全塞内存，也不会一包一等导致龟速
                        if sent - ack.load(std::sync::atomic::Ordering::Acquire) >= 2 * 1024 * 1024 {
                            if !wait_ack(&ack, sent - 1024 * 1024, std::time::Duration::from_secs(15)) {
                                failed = true; break;
                            }
                        }
                    }
                    Err(_) => { failed = true; break; }
                }
            }
            // 只有对端确认收完才算传完；否则界面上的 100% 是假的。
            if !failed && size > 0 && !wait_ack(&ack, size, std::time::Duration::from_secs(30)) {
                failed = true;
            }
            ack_map().lock().unwrap().remove(&id);
            if failed {
                if let Some(p) = pm.lock().unwrap().iter_mut().find(|p| p.id == id) {
                    p.done = true;
                    p.failed = true;
                }
                crate::store::audit("文件发送失败", &format!("{name}，已确认 {}/{} 字节", ack.load(std::sync::atomic::Ordering::Acquire), size));
            } else {
                update(&pm, id, sent, true);
                crate::store::audit("文件发送完成", &format!("{name} ({size} 字节)"));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// 接收端状态：当前在写哪个文件
pub struct Receiver {
    pm: ProgressMap,
    dir: PathBuf,
    files: Arc<Mutex<std::collections::HashMap<u64, RecvFile>>>,
}

struct RecvFile {
    name: String,
    final_path: PathBuf,
    temp_path: PathBuf,
    file: File,
    received: u64,
    total: u64,
    last_ack: u64,
}

impl Receiver {
    pub fn new(pm: ProgressMap) -> Self {
        Self::with_dir(pm, download_dir())
    }

    /// 指定接收目录。UI 使用默认下载目录，测试注入临时目录。
    pub fn with_dir(pm: ProgressMap, dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self { pm, dir, files: Arc::new(Mutex::new(std::collections::HashMap::new())) }
    }

    pub fn on_offer(&mut self, offer: FileOffer, out: &Outbox) {
        let safe = safe_file_name(&offer.name);
        let dir = self.dir.clone();
        let final_path = unique_path(&dir, &safe);
        let temp_path = final_path.with_file_name(format!(
            ".{}.part", final_path.file_name().unwrap_or_default().to_string_lossy()
        ));
        match OpenOptions::new().create(true).write(true).truncate(true).open(&temp_path) {
            Ok(f) => {
                push(&self.pm, Progress {
                    id: offer.id, name: safe.clone(), sent: 0, total: offer.size,
                    done: false, incoming: true, failed: false,
                });
                crate::store::audit("接收文件", &format!("{safe} ({})", offer.size));
                self.files.lock().unwrap().insert(offer.id, RecvFile {
                    name: safe, final_path, temp_path, file: f,
                    received: 0, total: offer.size, last_ack: 0,
                });
                let _ = out.send(&Msg::FileAck(FileAck { id: offer.id, received: 0, accept: true }));
            }
            Err(_) => {
                let _ = out.send(&Msg::FileAck(FileAck { id: offer.id, received: 0, accept: false }));
            }
        }
    }

    pub fn on_chunk(&mut self, chunk: FileChunk, out: &Outbox) {
        let mut finished: Option<(String, PathBuf, PathBuf)> = None;
        {
            let mut files = self.files.lock().unwrap();
            let Some(r) = files.get_mut(&chunk.id) else { return };
            if chunk.offset > r.total || chunk.offset + chunk.data.len() as u64 > r.total {
                return;
            }
            // 按 offset 写入而不是盲目追加：重复包不会把文件写坏，乱序包也能恢复。
            if r.file.seek(SeekFrom::Start(chunk.offset)).and_then(|_| r.file.write_all(&chunk.data)).is_err() {
                return;
            }
            // 只能按「连续已收」推进：乱序收到末尾包时不能直接把 received 顶到总数，
            // 否则会误判传完、提前落盘，前面没到的包就全丢了。
            if chunk.offset <= r.received {
                r.received = r.received.max(chunk.offset + chunk.data.len() as u64);
            }
            let done = r.total > 0 && r.received >= r.total;
            if done || r.received - r.last_ack >= 512 * 1024 {
                r.last_ack = r.received;
                let _ = out.send(&Msg::FileAck(FileAck { id: chunk.id, received: r.received, accept: true }));
            }
            if done {
                let _ = r.file.flush();
                let _ = r.file.sync_all();
                finished = Some((r.name.clone(), r.final_path.clone(), r.temp_path.clone()));
            }
        }
        if let Some((name, final_path, temp_path)) = finished {
            self.files.lock().unwrap().remove(&chunk.id);
            let ok = std::fs::rename(&temp_path, &final_path).is_ok();
            // 不能在同一语句里先锁 pm 取 total、再调内部还会锁 pm 的 update：
            // 同一个 Mutex 被同线程重入会死锁（真机文件传到 100% 时卡住就是这里）。
            let total = self.pm.lock().unwrap().iter().find(|p| p.id == chunk.id).map(|p| p.total).unwrap_or(0);
            drop(self.files.lock().unwrap());
            update(&self.pm, chunk.id, total, true);
            crate::store::audit(if ok { "文件接收完成" } else { "文件落盘失败" }, &name);
        } else {
            let received = self.files.lock().unwrap().get(&chunk.id).map(|r| r.received).unwrap_or(0);
            update(&self.pm, chunk.id, received, false);
        }
    }

    pub fn on_ack(&mut self, ack: FileAck) {
        if let Some(v) = ack_map().lock().unwrap().get(&ack.id) {
            v.fetch_max(ack.received, std::sync::atomic::Ordering::Release);
        }
        if !ack.accept {
            let list = self.pm.lock().unwrap();
            if let Some(p) = list.iter().find(|p| p.id == ack.id) {
                crate::store::audit("对方拒绝文件", &p.name);
            }
        }
    }
}

fn safe_file_name(name: &str) -> String {
    let base = std::path::Path::new(name).file_name().unwrap_or_default().to_string_lossy();
    let mut s: String = base.chars().map(|c| match c {
        '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
        c if (c as u32) < 32 => '_',
        c => c,
    }).collect();
    s = s.trim_matches(['.', ' ']).to_string();
    if s.is_empty() { "file".into() } else { s }
}

fn unique_path(dir: &std::path::Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() { return first; }
    let p = std::path::Path::new(name);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for i in 1..10000 {
        let candidate = dir.join(format!("{stem} ({i}){ext}"));
        if !candidate.exists() { return candidate; }
    }
    dir.join(format!("{stem} ({}){ext}", std::process::id()))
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
        detail: format!("{:.1} / {:.1} MB{}{}", p.sent as f64 / 1e6, p.total as f64 / 1e6,
            if p.incoming { " · 接收" } else { " · 发送" }, if p.failed { " · 失败" } else { "" }),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_name_strips_paths_and_windows_invalid_chars() {
        assert_eq!(safe_file_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_file_name("C://Windows//a:b?.txt"), "a_b_.txt");
        assert_eq!(safe_file_name(".."), "file");
        assert_eq!(safe_file_name("中文 文件.txt"), "中文 文件.txt");
    }

    #[test]
    fn unique_path_never_overwrites_existing_file() {
        let dir = std::env::temp_dir().join(format!("qz-native-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"old").unwrap();
        let p = unique_path(&dir, "a.txt");
        assert_ne!(p, dir.join("a.txt"));
        assert!(p.to_string_lossy().contains("(1)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ack_registry_tracks_highest_confirmed_offset() {
        let id = 998877u64;
        let ack = Arc::new(std::sync::atomic::AtomicU64::new(0));
        ack_map().lock().unwrap().insert(id, ack.clone());
        ack.store(1024, std::sync::atomic::Ordering::Release);
        ack.fetch_max(2048, std::sync::atomic::Ordering::Release);
        ack.fetch_max(512, std::sync::atomic::Ordering::Release);
        assert_eq!(ack.load(std::sync::atomic::Ordering::Acquire), 2048);
        ack_map().lock().unwrap().remove(&id);
    }
}

#[cfg(test)]
mod transfer_e2e {
    use super::*;
    use qzoj_proto::{FileAck, FileChunk, FileOffer};

    #[test]
    fn receiver_writes_by_offset_and_renames_atomically() {
        let dir = std::env::temp_dir().join(format!("qz-recv-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pm = ProgressMap::default();
        let mut r = Receiver::with_dir(pm.clone(), dir.clone());

        let name = "中文 测试 文件.bin";
        let payload = vec![0xA5u8; 200_000];
        r.on_offer(FileOffer { id: 77, name: name.into(), size: payload.len() as u64 }, &Outbox::detached());

        // 乱序 + 重复包：按 offset 写，最终内容必须逐字节正确
        r.on_chunk(FileChunk { id: 77, offset: 100_000, data: payload[100_000..].to_vec() }, &Outbox::detached());
        r.on_chunk(FileChunk { id: 77, offset: 0, data: payload[..100_000].to_vec() }, &Outbox::detached());
        r.on_chunk(FileChunk { id: 77, offset: 100_000, data: payload[100_000..].to_vec() }, &Outbox::detached());

        let got = std::fs::read(dir.join(name)).unwrap();
        assert_eq!(got, payload, "乱序与重复包不得损坏文件");
        assert!(pm.lock().unwrap().iter().any(|p| p.id == 77 && p.done));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_names_do_not_overwrite_existing_file() {
        let dir = std::env::temp_dir().join(format!("qz-recv-dup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pm = ProgressMap::default();
        let mut r = Receiver::with_dir(pm.clone(), dir.clone());
        r.on_offer(FileOffer { id: 1, name: "a.txt".into(), size: 3 }, &Outbox::detached());
        r.on_chunk(FileChunk { id: 1, offset: 0, data: b"one".to_vec() }, &Outbox::detached());
        r.on_offer(FileOffer { id: 2, name: "a.txt".into(), size: 3 }, &Outbox::detached());
        r.on_chunk(FileChunk { id: 2, offset: 0, data: b"two".to_vec() }, &Outbox::detached());
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"one");
        assert_eq!(std::fs::read(dir.join("a (1).txt")).unwrap(), b"two");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ack_advances_send_window() {
        let id = 12345u64;
        let ack = Arc::new(std::sync::atomic::AtomicU64::new(0));
        ack_map().lock().unwrap().insert(id, ack.clone());
        let mut r = Receiver::with_dir(ProgressMap::default(), std::env::temp_dir());
        r.on_ack(FileAck { id, received: 4096, accept: true });
        assert_eq!(ack.load(std::sync::atomic::Ordering::Acquire), 4096);
        ack_map().lock().unwrap().remove(&id);
    }
}
