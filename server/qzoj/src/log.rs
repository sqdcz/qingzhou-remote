//! 极简日志：stderr + 可选文件，按天截断。

use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

static FILE: OnceLock<std::sync::Mutex<std::fs::File>> = OnceLock::new();

/// 日志级别：0=ERROR 1=WARN 2=INFO 3=DEBUG
///
/// 默认 INFO。排查连接问题（"为什么连不上""中继怎么分配的"）时设
/// `QZOJ_LOG_LEVEL=debug`，能把每一步都打出来。
static LEVEL: AtomicU8 = AtomicU8::new(2);

pub fn init(path: Option<&str>) {
    if let Ok(v) = std::env::var("QZOJ_LOG_LEVEL") {
        let lv = match v.to_ascii_lowercase().as_str() {
            "error" => 0,
            "warn" | "warning" => 1,
            "info" => 2,
            "debug" | "trace" => 3,
            other => other.parse::<u8>().unwrap_or(2).min(3),
        };
        LEVEL.store(lv, Ordering::Relaxed);
    }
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

fn write(lv: u8, level: &str, msg: &str) {
    if lv > LEVEL.load(Ordering::Relaxed) {
        return;
    }
    let line = format!("[{}] {:<5} {}\n", stamp(), level, msg);
    eprint!("{line}");
    if let Some(f) = FILE.get() {
        if let Ok(mut f) = f.lock() {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

pub fn info(msg: &str) {
    write(2, "INFO", msg);
}

pub fn warn(msg: &str) {
    write(1, "WARN", msg);
}

pub fn error(msg: &str) {
    write(0, "ERROR", msg);
}

/// 排查用：QZOJ_LOG_LEVEL=debug 才输出
pub fn debug(msg: &str) {
    write(3, "DEBUG", msg);
}

/// 当前级别名，给后台展示用
pub fn level_name() -> String {
    match LEVEL.load(Ordering::Relaxed) {
        0 => "error",
        1 => "warn",
        2 => "info",
        _ => "debug",
    }
    .to_string()
}

/// 运行时改级别。后台点一下就能开 debug，不用重启进程——
/// 排查"为什么连不上"这类问题时，重启往往就把现场丢了。
pub fn set_level_name(name: &str) -> bool {
    let lv = match name.to_ascii_lowercase().as_str() {
        "error" => 0,
        "warn" | "warning" => 1,
        "info" => 2,
        "debug" | "trace" => 3,
        _ => return false,
    };
    LEVEL.store(lv, Ordering::Relaxed);
    true
}
