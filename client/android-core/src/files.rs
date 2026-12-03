//! 文件传输（Android 版）。
//!
//! 协议与桌面端完全一致：`FileOffer` → `FileAck` → 若干 `FileChunk`。
//! 但接收策略不同，这是刻意的：
//!
//! **桌面端**收到 offer 会写进用户的下载目录并自动接受；
//! **Android** 上没有"下载目录"这种默认位置（每个版本权限模型都不一样），
//! 所以统一落到 App 自己的外部目录，完成后告诉用户在哪儿、可以点开。
//!
//! 为什么不等用户确认再接受：发送端（桌面端）发完 `FileOffer` 就立刻开始推分片，
//! 不等 `FileAck`。如果这边先弹框问"要不要收"，这期间的 chunk 全丢。
//! 要么改协议加流控（老客户端不兼容），要么这里立刻接受——
//! 选了后者，代价是文件会直接落盘，所以加了大小上限和文件名清洗。

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use qzoj_proto::{FileAck, FileChunk, FileOffer, Kind, Msg};

use crate::transport::Outbox;

/// 与桌面端一致：64 KB 一片
const CHUNK: usize = 64 * 1024;
/// 单文件上限：2 GB。再大就该用别的工具了
const MAX_SIZE: u64 = 2 * 1024 * 1024 * 1024;

/// 事件回调：往 Core 的事件队列里塞一条 JSON
pub type Sink = Arc<Mutex<Vec<String>>>;

fn emit(sink: &Sink, json: String) {
    if let Ok(mut v) = sink.lock() {
        if v.len() < 500 {
            v.push(json);
        }
    }
}

fn jstr(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push(' '),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// 一个正在进行的传输（上行或下行）
pub struct Job {
    pub id: u64,
    pub name: String,
    pub total: u64,
    pub done: Arc<AtomicU64>,
    /// "up" / "down"
    pub dir: &'static str,
    /// 完成后落盘路径（下行才有）
    pub path: Option<PathBuf>,
    pub finished: Arc<Mutex<Option<String>>>,
}

pub struct Files {
    pub dir: Mutex<PathBuf>,
    pub jobs: Mutex<HashMap<u64, Arc<Job>>>,
    /// 下行：id → 已打开的写入句柄
    down: Mutex<HashMap<u64, File>>,
    sink: Sink,
    next_id: AtomicU64,
}

impl Files {
    pub fn new(dir: PathBuf, sink: Sink) -> Arc<Self> {
        Arc::new(Self {
            dir: Mutex::new(dir),
            jobs: Mutex::new(HashMap::new()),
            down: Mutex::new(HashMap::new()),
            sink,
            next_id: AtomicU64::new(1),
        })
    }

    /// 设置保存目录（Kotlin 在启动时传进来）
    pub fn set_dir(&self, dir: &str) {
        if let Ok(mut d) = self.dir.lock() {
            *d = PathBuf::from(dir);
            let _ = std::fs::create_dir_all(&*d);
        }
    }

    /* ---------------- 上行 ---------------- */

    /// 发送一个文件。返回文件 id（0 表示失败）
    pub fn send(self: &Arc<Self>, out: &Outbox, path: &str) -> u64 {
        let p = PathBuf::from(path);
        let meta = match std::fs::metadata(&p) {
            Ok(m) => m,
            Err(e) => {
                emit(
                    &self.sink,
                    format!("{{\"t\":\"file_failed\",\"reason\":{}}}", jstr(&format!("读不到文件：{e}"))),
                );
                return 0;
            }
        };
        if !meta.is_file() {
            emit(
                &self.sink,
                format!("{{\"t\":\"file_failed\",\"reason\":{}}}", jstr("只能发送单个文件")),
            );
            return 0;
        }
        let size = meta.len();
        if size > MAX_SIZE {
            emit(
                &self.sink,
                format!(
                    "{{\"t\":\"file_failed\",\"reason\":{}}}",
                    jstr("文件超过 2 GB，暂不支持")
                ),
            );
            return 0;
        }
        let name = p
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let done = Arc::new(AtomicU64::new(0));
        let finished = Arc::new(Mutex::new(None));
        let job = Arc::new(Job {
            id,
            name: name.clone(),
            total: size,
            done: done.clone(),
            dir: "up",
            path: Some(p.clone()),
            finished: finished.clone(),
        });
        self.jobs.lock().unwrap().insert(id, job);

        if let Err(e) = out.send(&Msg::FileOffer(FileOffer {
            id,
            name: name.clone(),
            size,
        })) {
            emit(
                &self.sink,
                format!("{{\"t\":\"file_failed\",\"id\":{id},\"reason\":{}}}", jstr(&e)),
            );
            self.jobs.lock().unwrap().remove(&id);
            return 0;
        }

        emit(
            &self.sink,
            format!(
                "{{\"t\":\"file_begin\",\"id\":{id},\"name\":{},\"total\":{size},\"dir\":\"up\"}}",
                jstr(&name)
            ),
        );

        let out2 = out.clone();
        let sink = self.sink.clone();
        let me = self.clone();
        thread::Builder::new()
            .name("qz-file-up".into())
            .spawn(move || {
                let mut f = match File::open(&p) {
                    Ok(f) => f,
                    Err(e) => {
                        emit(
                            &sink,
                            format!(
                                "{{\"t\":\"file_failed\",\"id\":{id},\"reason\":{}}}",
                                jstr(&format!("打开文件失败：{e}"))
                            ),
                        );
                        return;
                    }
                };
                let mut buf = vec![0u8; CHUNK];
                let mut sent = 0u64;
                loop {
                    let n = match f.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(_) => break,
                    };
                    let chunk = FileChunk {
                        id,
                        offset: sent,
                        data: buf[..n].to_vec(),
                    };
                    if out2.send(&Msg::FileChunk(chunk)).is_err() {
                        emit(
                            &sink,
                            format!(
                                "{{\"t\":\"file_failed\",\"id\":{id},\"reason\":{}}}",
                                jstr("连接已断开")
                            ),
                        );
                        return;
                    }
                    sent += n as u64;
                    done.store(sent, Ordering::Relaxed);
                }
                *finished.lock().unwrap() = Some("done".into());
                emit(
                    &sink,
                    format!("{{\"t\":\"file_done\",\"id\":{id},\"name\":{},\"total\":{sent},\"dir\":\"up\"}}", jstr(&name)),
                );
                me.jobs.lock().unwrap().remove(&id);
            })
            .ok();

        id
    }

    /* ---------------- 下行 ---------------- */

    /// 收到对方要发文件。立刻接受并建好文件，避免分片丢失。
    pub fn on_offer(&self, offer: FileOffer, out: &Outbox) {
        if offer.size > MAX_SIZE {
            let _ = out.send(&Msg::FileAck(FileAck {
                id: offer.id,
                received: 0,
                accept: false,
            }));
            emit(
                &self.sink,
                format!(
                    "{{\"t\":\"file_failed\",\"id\":{},\"reason\":{}}}",
                    offer.id,
                    jstr("对方发来的文件超过 2 GB")
                ),
            );
            return;
        }

        // 文件名清洗：不允许路径分隔符，也不允许 ".."
        let safe = sanitize(&offer.name);
        let dir = self.dir.lock().map(|d| d.clone()).unwrap_or_else(|_| PathBuf::from("."));
        let _ = std::fs::create_dir_all(&dir);
        let path = unique_path(&dir, &safe);

        let f = match OpenOptions::new().create(true).write(true).truncate(true).open(&path) {
            Ok(f) => f,
            Err(e) => {
                let _ = out.send(&Msg::FileAck(FileAck {
                    id: offer.id,
                    received: 0,
                    accept: false,
                }));
                emit(
                    &self.sink,
                    format!(
                        "{{\"t\":\"file_failed\",\"id\":{},\"reason\":{}}}",
                        offer.id,
                        jstr(&format!("无法保存：{e}"))
                    ),
                );
                return;
            }
        };

        let done = Arc::new(AtomicU64::new(0));
        let job = Arc::new(Job {
            id: offer.id,
            name: safe.clone(),
            total: offer.size,
            done,
            dir: "down",
            path: Some(path.clone()),
            finished: Arc::new(Mutex::new(None)),
        });
        self.jobs.lock().unwrap().insert(offer.id, job);
        self.down.lock().unwrap().insert(offer.id, f);

        let _ = out.send(&Msg::FileAck(FileAck {
            id: offer.id,
            received: 0,
            accept: true,
        }));
        emit(
            &self.sink,
            format!(
                "{{\"t\":\"file_begin\",\"id\":{},\"name\":{},\"total\":{},\"dir\":\"down\"}}",
                offer.id,
                jstr(&safe),
                offer.size
            ),
        );
    }

    pub fn on_chunk(&self, chunk: FileChunk) {
        let mut guard = match self.down.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let Some(f) = guard.get_mut(&chunk.id) else { return };
        if f.write_all(&chunk.data).is_err() {
            return;
        }
        let now = chunk.offset + chunk.data.len() as u64;

        // 进度信息在 jobs 里，注意别和上面的锁交叉
        let (total, path, name) = {
            let jobs = self.jobs.lock().unwrap();
            match jobs.get(&chunk.id) {
                Some(j) => {
                    j.done.store(now, Ordering::Relaxed);
                    (j.total, j.path.clone(), j.name.clone())
                }
                None => return,
            }
        };
        drop(guard);

        if total > 0 && now >= total {
            self.down.lock().unwrap().remove(&chunk.id);
            self.jobs.lock().unwrap().remove(&chunk.id);
            let p = path.map(|p| p.display().to_string()).unwrap_or_default();
            emit(
                &self.sink,
                format!(
                    "{{\"t\":\"file_done\",\"id\":{},\"name\":{},\"total\":{now},\"dir\":\"down\",\"path\":{}}}",
                    chunk.id,
                    jstr(&name),
                    jstr(&p)
                ),
            );
        }
    }

    /// 发送端收到对方拒绝
    pub fn on_ack(&self, ack: FileAck) {
        if ack.accept {
            return;
        }
        self.jobs.lock().unwrap().remove(&ack.id);
        emit(
            &self.sink,
            format!(
                "{{\"t\":\"file_failed\",\"id\":{},\"reason\":{}}}",
                ack.id,
                jstr("对方拒绝了文件")
            ),
        );
    }

    /// 每秒给 UI 报一次进行中的传输
    pub fn progress_json(&self) -> Vec<String> {
        let jobs = match self.jobs.lock() {
            Ok(j) => j,
            Err(_) => return Vec::new(),
        };
        jobs.values()
            .map(|j| {
                format!(
                    "{{\"t\":\"file_progress\",\"id\":{},\"name\":{},\"done\":{},\"total\":{},\"dir\":\"{}\"}}",
                    j.id,
                    jstr(&j.name),
                    j.done.load(Ordering::Relaxed),
                    j.total,
                    j.dir
                )
            })
            .collect()
    }

    pub fn busy(&self) -> bool {
        self.jobs.lock().map(|j| !j.is_empty()).unwrap_or(false)
    }
}

/// 文件名清洗：去掉路径成分和控制字符，防止写到目录外
fn sanitize(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .replace("..", "_");
    let cleaned: String = base
        .chars()
        .map(|c| if (c as u32) < 0x20 { '_' } else { c })
        .collect();
    if cleaned.trim().is_empty() {
        "file".into()
    } else {
        cleaned.chars().take(120).collect()
    }
}

/// 重名时加 (1)(2)，别把已有的文件覆盖掉
fn unique_path(dir: &std::path::Path, name: &str) -> PathBuf {
    let mut p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let stem = std::path::Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let ext = std::path::Path::new(name)
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    for i in 1..1000 {
        p = dir.join(format!("{stem}({i}){ext}"));
        if !p.exists() {
            return p;
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_blocks_path_traversal() {
        assert_eq!(sanitize("../../etc/passwd"), "passwd");
        assert_eq!(sanitize("C:\\Windows\\system32\\x.dll"), "x.dll");
        assert_eq!(sanitize("a/b/c.txt"), "c.txt");
        assert_eq!(sanitize(".."), "_");
        assert_eq!(sanitize(""), "file");
    }

    #[test]
    fn sanitize_strips_control_chars() {
        assert_eq!(sanitize("a\u{1}b.txt"), "a_b.txt");
    }

    #[test]
    fn unique_path_avoids_overwrite() {
        let dir = std::env::temp_dir().join(format!("qz-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        let p = unique_path(&dir, "a.txt");
        assert_ne!(p.file_name().unwrap(), "a.txt");
        assert!(p.to_string_lossy().contains("(1)"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
