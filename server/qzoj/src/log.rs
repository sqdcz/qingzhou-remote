//! 极简日志：stderr + 可选文件，按天截断。

use std::io::Write;
use std::sync::OnceLock;

static FILE: OnceLock<std::sync::Mutex<std::fs::File>> = OnceLock::new();

pub fn init(path: Option<&str>) {
    if let Some(p) = path {
        if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = FILE.set(std::sync::Mutex::new(f));
        }
    }
}

fn stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // 只给 Unix 秒，运维看时序够用，避免引 chrono
    format!("{now}")
}

fn write(level: &str, msg: &str) {
    let line = format!("[{}] {:<5} {}\n", stamp(), level, msg);
    eprint!("{line}");
    if let Some(f) = FILE.get() {
        if let Ok(mut f) = f.lock() {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

pub fn info(msg: &str) {
    write("INFO", msg);
}

pub fn warn(msg: &str) {
    write("WARN", msg);
}

pub fn error(msg: &str) {
    write("ERROR", msg);
}
