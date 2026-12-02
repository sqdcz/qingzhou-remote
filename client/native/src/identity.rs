//! 本机身份：ID、一次性密码、协助短码。
//!
//! 和 `client/shell/src/kernel.rs` 用同一套规则：首次运行生成，
//! 存进用户数据目录，之后永久不变。这样"把 ID 发给对方"才有意义。

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn data_dir() -> PathBuf {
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

fn seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(12345)
}

fn rand_str(len: usize, alphabet: &[u8], mut x: u64) -> String {
    let mut s = String::with_capacity(len);
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.push(alphabet[(x % alphabet.len() as u64) as usize] as char);
    }
    s
}

fn derive_id(mut x: u64) -> String {
    x ^= 0x5DEECE66D;
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    let n = (x % 900_000_000) + 100_000_000;
    n.to_string()
}

const LOWER: &[u8] = b"abcdefghijkmnpqrstuvwxyz";
const DIGITS: &[u8] = b"23456789";

/// 返回 (ID, 一次性密码, 协助短码)
pub fn load_or_create() -> (String, String, String) {
    let dir = data_dir();
    let path = dir.join("identity.json");
    let x = seed();

    if let Ok(text) = std::fs::read_to_string(&path) {
        let id = extract(&text, "id");
        let pwd = extract(&text, "password");
        if !id.is_empty() && !pwd.is_empty() {
            return (id, pwd, quick_code(x));
        }
    }

    let id = derive_id(x);
    let pwd = rand_str(6, &[LOWER, DIGITS].concat(), x ^ 0x9E37);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        &path,
        format!("{{\n  \"id\": \"{id}\",\n  \"password\": \"{pwd}\"\n}}\n"),
    );
    (id, pwd, quick_code(x))
}

fn quick_code(mut x: u64) -> String {
    x ^= 0x2545F491;
    let s = rand_str(6, &[LOWER, DIGITS].concat(), x);
    format!("{}-{}", &s[0..3].to_uppercase(), &s[3..6].to_uppercase())
}

/// 极简 JSON 取值：只认平铺的字符串字段，够用就行
fn extract(text: &str, key: &str) -> String {
    let pat = format!("\"{key}\"");
    let Some(i) = text.find(&pat) else { return String::new() };
    let rest = &text[i + pat.len()..];
    let Some(c) = rest.find(':') else { return String::new() };
    let rest = &rest[c + 1..];
    let Some(q1) = rest.find('"') else { return String::new() };
    let rest = &rest[q1 + 1..];
    let Some(q2) = rest.find('"') else { return String::new() };
    rest[..q2].to_string()
}

pub fn random_pwd() -> String {
    rand_str(6, &[LOWER, DIGITS].concat(), seed())
}
