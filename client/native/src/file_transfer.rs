//! 文件传输：分片发送 + 接收写盘。
//!
//! 走数据通道的 FileOffer / FileChunk / FileAck 消息，
//! 与画面共用一条连接，但用独立的 id 区分多个文件。

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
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

fn update(pm: &ProgressMap, id: u64, incoming: bool, sent: u64, done: bool, failed: bool) {
    let mut list = pm.lock().unwrap();
    if let Some(p) = list.iter_mut().find(|p| p.id == id && p.incoming == incoming) {
        p.sent = sent;
        p.done = done;
        p.failed = failed;
    }
}

fn push(pm: &ProgressMap, p: Progress) {
    let mut list = pm.lock().unwrap();
    list.retain(|x| x.id != p.id || x.incoming != p.incoming);
    list.push(p);
}

#[derive(Default)]
enum AckState {
    #[default]
    Pending,
    Received(u64),
    Rejected,
}

#[derive(Default)]
struct SendAck {
    state: Mutex<AckState>,
    changed: Condvar,
}

impl SendAck {
    fn record(&self, ack: FileAck) {
        let mut state = self.state.lock().unwrap();
        *state = match *state {
            AckState::Rejected => return,
            _ if !ack.accept => AckState::Rejected,
            AckState::Pending => AckState::Received(ack.received),
            AckState::Received(previous) => AckState::Received(previous.max(ack.received)),
        };
        self.changed.notify_all();
    }

    fn wait_for(&self, target: u64, timeout: Duration) -> bool {
        let state = self.state.lock().unwrap();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |state| match *state {
                AckState::Pending => true,
                AckState::Received(received) => received < target,
                AckState::Rejected => false,
            })
            .unwrap();
        matches!(*state, AckState::Received(received) if received >= target)
    }
}

type AckMap = Mutex<HashMap<u64, Arc<SendAck>>>;
static ACKS: OnceLock<AckMap> = OnceLock::new();

fn ack_map() -> &'static AckMap {
    ACKS.get_or_init(Default::default)
}

/// 发送一个文件（在独立线程里跑，不卡 UI）
pub fn send_file(out: Outbox, pm: ProgressMap, path: PathBuf, id: u64) -> Result<(), String> {
    let mut file = File::open(&path).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("只能发送单个文件".into());
    }
    let size = metadata.len();
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    push(&pm, Progress { id, name: name.clone(), sent: 0, total: size, done: false, incoming: false, failed: false });
    crate::store::audit("发送文件", &format!("{name} ({size} 字节)"));

    let ack = Arc::new(SendAck::default());
    ack_map().lock().unwrap().insert(id, ack.clone());
    let offer = qzoj_proto::serialize(&FileOffer { id, name: name.clone(), size });
    if let Err(error) = out.try_send_raw(qzoj_proto::Kind::FileOffer, &offer) {
        ack_map().lock().unwrap().remove(&id);
        update(&pm, id, false, 0, true, true);
        return Err(error);
    }

    let worker_progress = pm.clone();
    let worker = thread::Builder::new()
        .name("qz-file-send".into())
        .spawn(move || {
            let mut buf = vec![0u8; CHUNK];
            let mut sent = 0;
            let mut failed = !ack.wait_for(0, Duration::from_secs(15));
            while !failed && sent < size {
                let chunk_size = (size - sent).min(CHUNK as u64) as usize;
                if file.read_exact(&mut buf[..chunk_size]).is_err() {
                    failed = true;
                    break;
                }
                let chunk = FileChunk { id, offset: sent, data: buf[..chunk_size].to_vec() };
                if out.send(&Msg::FileChunk(chunk)).is_err() {
                    failed = true;
                    break;
                }
                sent += chunk_size as u64;
                update(&worker_progress, id, false, sent, false, false);

                // 每次最多领先对端已确认进度 2 MiB。
                let target = sent.saturating_sub(2 * 1024 * 1024);
                if !ack.wait_for(target, Duration::from_secs(15)) {
                    failed = true;
                    break;
                }
            }
            if !failed {
                failed = !ack.wait_for(size, Duration::from_secs(30));
            }
            drop(file);
            ack_map().lock().unwrap().remove(&id);
            update(&worker_progress, id, false, sent, true, failed);
            let action = if failed { "文件发送失败" } else { "文件发送完成" };
            crate::store::audit(action, &format!("{name} ({sent}/{size} 字节)"));
        });
    if let Err(error) = worker {
        ack_map().lock().unwrap().remove(&id);
        update(&pm, id, false, 0, true, true);
        return Err(error.to_string());
    }
    Ok(())
}

/// 接收端状态：当前在写哪个文件
pub struct Receiver {
    pm: ProgressMap,
    dir: PathBuf,
    files: HashMap<u64, RecvFile>,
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
        Self { pm, dir, files: HashMap::new() }
    }

    pub fn on_offer(&mut self, offer: FileOffer, out: &Outbox) {
        let name = safe_file_name(&offer.name);
        let final_path = unique_path(&self.dir, &name);
        let temp_path = partial_path(&final_path);
        push(&self.pm, Progress {
            id: offer.id, name: name.clone(), sent: 0, total: offer.size,
            done: false, incoming: true, failed: false,
        });
        let file = match OpenOptions::new().create_new(true).write(true).open(&temp_path) {
            Ok(file) => file,
            Err(error) => {
                update(&self.pm, offer.id, true, 0, true, true);
                crate::store::audit("文件落盘失败", &format!("{name}: {error}"));
                let _ = out.send(&Msg::FileAck(FileAck { id: offer.id, received: 0, accept: false }));
                return;
            }
        };
        crate::store::audit("接收文件", &format!("{name} ({})", offer.size));
        let transfer = RecvFile {
            name, final_path, temp_path, file, received: 0, total: offer.size, last_ack: 0,
        };
        if offer.size == 0 {
            self.finish_receive(offer.id, transfer, Ok(()), out);
        } else {
            self.files.insert(offer.id, transfer);
            let _ = out.send(&Msg::FileAck(FileAck { id: offer.id, received: 0, accept: true }));
        }
    }

    pub fn on_chunk(&mut self, chunk: FileChunk, out: &Outbox) {
        let Some(transfer) = self.files.get_mut(&chunk.id) else { return };
        let Some(end) = chunk.offset.checked_add(chunk.data.len() as u64) else { return };
        if end > transfer.total {
            return;
        }
        let written = transfer.file.seek(SeekFrom::Start(chunk.offset))
            .and_then(|_| transfer.file.write_all(&chunk.data));
        if written.is_ok() && chunk.offset <= transfer.received {
            transfer.received = transfer.received.max(end);
        }
        if written.is_err() || transfer.received == transfer.total {
            let transfer = self.files.remove(&chunk.id).unwrap();
            self.finish_receive(chunk.id, transfer, written, out);
            return;
        }
        let received = transfer.received;
        let send_ack = received - transfer.last_ack >= 512 * 1024;
        if send_ack {
            transfer.last_ack = received;
        }
        update(&self.pm, chunk.id, true, received, false, false);
        if send_ack {
            let _ = out.send(&Msg::FileAck(FileAck { id: chunk.id, received, accept: true }));
        }
    }

    fn finish_receive(&self, id: u64, transfer: RecvFile, written: std::io::Result<()>, out: &Outbox) {
        let RecvFile { name, final_path, temp_path, mut file, received, .. } = transfer;
        let synced = written.and_then(|_| file.flush()).and_then(|_| file.sync_all());
        drop(file);
        let saved = synced.and_then(|_| std::fs::rename(&temp_path, &final_path));
        update(&self.pm, id, true, received, true, saved.is_err());
        let accept = saved.is_ok();
        // 旧客户端也不能把失败回执误认成已收完。
        let confirmed = if accept { received } else { 0 };
        let _ = out.send(&Msg::FileAck(FileAck { id, received: confirmed, accept }));
        match saved {
            Ok(()) => crate::store::audit("文件接收完成", &name),
            Err(error) => {
                let _ = std::fs::remove_file(temp_path);
                crate::store::audit("文件落盘失败", &format!("{name}: {error}"));
            }
        }
    }

    pub fn on_ack(&mut self, ack: FileAck) {
        if let Some(state) = ack_map().lock().unwrap().get(&ack.id) {
            state.record(ack);
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        for (id, transfer) in self.files.drain() {
            let RecvFile { file, temp_path, received, .. } = transfer;
            drop(file);
            let _ = std::fs::remove_file(temp_path);
            update(&self.pm, id, true, received, true, true);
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

fn partial_path(path: &std::path::Path) -> PathBuf {
    path.with_file_name(format!(".{}.part", path.file_name().unwrap_or_default().to_string_lossy()))
}

fn unique_path(dir: &std::path::Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() && !partial_path(&first).exists() { return first; }
    let p = std::path::Path::new(name);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for i in 1..10000 {
        let candidate = dir.join(format!("{stem} ({i}){ext}"));
        if !candidate.exists() && !partial_path(&candidate).exists() { return candidate; }
    }
    dir.join(format!("{stem} ({}){ext}", std::process::id()))
}

/* ---------------- 全局进度表（UI 与传输线程共用） ---------------- */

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
        progress: if p.total > 0 { p.sent as f32 / p.total as f32 } else if p.done && !p.failed { 1.0 } else { 0.0 },
        done: p.done,
        failed: p.failed,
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
    fn ack_tracks_highest_offset_and_rejection_is_terminal() {
        let state = SendAck::default();
        assert!(!state.wait_for(0, Duration::ZERO));
        state.record(FileAck { id: 1, received: 0, accept: true });
        assert!(state.wait_for(0, Duration::ZERO));
        state.record(FileAck { id: 1, received: 2048, accept: true });
        state.record(FileAck { id: 1, received: 512, accept: true });
        assert!(state.wait_for(2048, Duration::ZERO));
        assert!(!state.wait_for(2049, Duration::ZERO));
        state.record(FileAck { id: 1, received: 2048, accept: false });
        state.record(FileAck { id: 1, received: 4096, accept: true });
        assert!(!state.wait_for(0, Duration::ZERO));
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
    fn disconnected_receiver_discards_partial_file() {
        let dir = std::env::temp_dir().join(format!("qz-recv-disconnect-{}", std::process::id()));
        let pm = ProgressMap::default();
        let out = Outbox::detached();
        let mut receiver = Receiver::with_dir(pm.clone(), dir.clone());
        let name = "retry.bin";
        let target = dir.join(name);
        receiver.on_offer(FileOffer { id: 1, name: name.into(), size: 2 }, &out);
        receiver.on_chunk(FileChunk { id: 1, offset: 0, data: vec![42] }, &out);
        assert!(partial_path(&target).exists());

        drop(receiver);
        assert!(!partial_path(&target).exists());
        assert!(!target.exists());
        assert!(pm.lock().unwrap()[0].failed);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn check_transfer(id: u64, payload: &[u8], block_destination: bool) {
        use crate::net::transport::{Conn, Path};
        use std::net::{TcpListener, TcpStream};
        use std::time::Instant;

        let dir = std::env::temp_dir().join(format!("qz-transfer-{id}-{}", std::process::id()));
        let source_dir = dir.join("source");
        let destination = dir.join("destination");
        std::fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join("transfer.bin");
        let target = destination.join("transfer.bin");
        std::fs::write(&source, payload).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        let mut sender_conn = Conn::adopt(stream, Path::Lan);
        let mut receiver_conn = Conn::adopt(peer, Path::Lan);
        let key = qzoj_proto::crypto::random_secret();
        sender_conn.enable_e2ee(&key, true);
        receiver_conn.enable_e2ee(&key, false);
        let send_progress = ProgressMap::default();
        let receive_progress = ProgressMap::default();
        let mut sender = Receiver::with_dir(send_progress.clone(), source_dir);
        let mut receiver = Receiver::with_dir(receive_progress.clone(), destination);
        send_file(sender_conn.outbox(), send_progress.clone(), source, id).unwrap();

        let timeout = Duration::from_secs(5);
        let receiver_rx = receiver_conn.take_rx();
        let sender_rx = sender_conn.take_rx();
        let (kind, bytes) = receiver_rx.recv_timeout(timeout).unwrap();
        assert_eq!(kind, Kind::FileOffer);
        let offer: FileOffer = decode(&bytes).unwrap();
        receiver.on_offer(offer, &receiver_conn.outbox());
        let (kind, bytes) = sender_rx.recv_timeout(timeout).unwrap();
        assert_eq!(kind, Kind::FileAck);
        let ack: FileAck = decode(&bytes).unwrap();
        assert!(ack.accept);
        assert_eq!(ack.received, 0);
        if payload.is_empty() {
            assert!(target.is_file(), "空文件必须在确认前已保存");
        }
        sender.on_ack(ack);

        if !payload.is_empty() {
            if block_destination {
                std::fs::create_dir(&target).unwrap();
            }
            let (kind, bytes) = receiver_rx.recv_timeout(timeout).unwrap();
            assert_eq!(kind, Kind::FileChunk);
            receiver.on_chunk(decode(&bytes).unwrap(), &receiver_conn.outbox());
            let (kind, bytes) = sender_rx.recv_timeout(timeout).unwrap();
            assert_eq!(kind, Kind::FileAck);
            let ack: FileAck = decode(&bytes).unwrap();
            assert_eq!(ack.accept, !block_destination);
            let confirmed = if block_destination { 0 } else { payload.len() as u64 };
            assert_eq!(ack.received, confirmed);
            sender.on_ack(ack);
        }

        let deadline = Instant::now() + timeout;
        while !send_progress.lock().unwrap()[0].done {
            assert!(Instant::now() < deadline, "发送端未结束传输");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(send_progress.lock().unwrap()[0].failed, block_destination);
        let received = &receive_progress.lock().unwrap()[0];
        assert!(received.done);
        assert_eq!(received.failed, block_destination);
        assert!(!partial_path(&target).exists());
        if !block_destination {
            assert_eq!(std::fs::read(target).unwrap(), payload);
        }
        sender_conn.close();
        receiver_conn.close();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn empty_file_is_saved_before_sender_is_confirmed() {
        check_transfer(12345, b"", false);
    }

    #[test]
    fn nonempty_file_is_saved_and_confirmed() {
        check_transfer(34567, b"content", false);
    }

    #[test]
    fn rename_failure_is_reported_on_both_sides() {
        check_transfer(45678, b"content", true);
    }
}
