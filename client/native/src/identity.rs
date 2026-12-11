//! 本机身份：ID、一次性密码、协助短码。
//!
//! 设备 ID 存在用户数据目录。随机密码和协助短码只在运行期间保留。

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



fn derive_id(mut x: u64) -> String {
    x ^= 0x5DEECE66D;
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    let n = (x % 900_000_000) + 100_000_000;
    n.to_string()
}

const PASSWORD_ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
const PASSWORD_LENGTH: usize = 8;

/// 返回 (ID, 一次性密码, 协助短码)
pub fn load_or_create() -> (String, String, String) {
    let dir = data_dir();
    let path = dir.join("identity.json");
    let x = seed();

    if let Ok(text) = std::fs::read_to_string(&path) {
        let id = extract(&text, "id");
        if !id.is_empty() {
            return (id, random_pwd(), quick_code());
        }
    }

    let id = derive_id(x);
    let pwd = random_pwd();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        &path,
        serde_json::json!({ "id": id }).to_string(),
    );
    (id, pwd, quick_code())
}

pub fn quick_code() -> String {
    let s = random_pwd();
    format!("{}-{}", &s[..4].to_uppercase(), &s[4..].to_uppercase())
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

/// The signing seed never leaves the viewer's per-user application data directory.
pub fn sign_challenge(challenge: &[u8; 32]) -> std::io::Result<qzoj_proto::Control> {
    use std::io::Write;
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("device-signing-key");
    let mut opts = std::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)] {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let seed = match opts.open(&path) {
        Ok(mut file) => { let key = qzoj_proto::crypto::random_secret(); file.write_all(&key)?; file.sync_all()?; key }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => std::fs::read(&path)?.try_into()
            .map_err(|_| std::io::ErrorKind::InvalidData)?,
        Err(err) => return Err(err),
    };
    Ok(qzoj_proto::crypto::sign_device_challenge(&seed, challenge))
}

pub fn random_pwd() -> String {
    let limit = 256 - (256 % PASSWORD_ALPHABET.len());
    let mut password = String::with_capacity(PASSWORD_LENGTH);
    loop {
        for byte in qzoj_proto::crypto::random_secret() {
            let index = usize::from(byte);
            if index < limit {
                password.push(PASSWORD_ALPHABET[index % PASSWORD_ALPHABET.len()] as char);
                if password.len() == PASSWORD_LENGTH {
                    return password;
                }
            }
        }
    }
}
