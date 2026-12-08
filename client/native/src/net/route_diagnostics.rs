use std::collections::VecDeque;
use std::path::PathBuf;
use serde_json::{json, Value};

#[derive(Default)]
pub struct RouteDiagnostics {
    pub stage: &'static str,
    pub signal: String,
    pub relay: String,
    last_failure: Option<Value>,
    history: VecDeque<Value>,
    file: Option<PathBuf>,
    salt: u64,
}

/// The original session stays authorized, but the new data channel needs a distinct key.
pub fn resume_handshake(password: &str, context: &str) -> Option<(u64, String)> {
    let nonce = context.strip_prefix("resume-v1:")?;
    if nonce.len() != 64 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    let pair_id = u64::from_str_radix(&nonce[..16], 16).ok()?;
    Some((pair_id, format!("qz-resume-v1:{nonce}:{}", password.trim())))
}

fn endpoint(s: &str) -> String {
    qzoj_proto::endpoint::parse(s, None).map(|(host, port)| format!("{host}:{port}")).unwrap_or_default()
}

fn route(path: &str, signal: &str, relay: &str) -> Option<Value> {
    if !matches!(path, "局域网" | "P2P" | "Tailscale" | "中继" | "—") { return None; }
    Some(json!({"path":path, "signal":endpoint(signal), "relay":endpoint(relay)}))
}

impl RouteDiagnostics {
    pub fn load(&mut self, file: PathBuf) {
        if self.file.as_ref() == Some(&file) { return; }
        self.history.clear();
        self.salt = u64::from_be_bytes(qzoj_proto::crypto::random_secret()[..8].try_into().unwrap());
        if std::fs::metadata(&file).is_ok_and(|m| m.len() <= 32768) {
            if let Some(data) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
                if let Some(salt) = data["salt"].as_u64() { self.salt = salt; }
                if let Some(entries) = data["history"].as_array().or_else(|| data.as_array()) {
                    self.history.extend(entries.iter().take(16).filter_map(|e| {
                        let mut record = route(e["path"].as_str()?, e["signal"].as_str()?, e["relay"].as_str()?)?;
                        record["device"] = e["device"].as_str().filter(|s| s.len()==64 && s.bytes().all(|b| b.is_ascii_hexdigit())).into();
                        Some(record)
                    }));
                }
            }
        }
        self.file = Some(file);
    }

    pub fn failed(&mut self) {
        self.last_failure = Some(json!({"stage": self.stage, "signal": endpoint(&self.signal), "relay": endpoint(&self.relay)}));
    }

    fn device_key(&self, device: &str) -> String {
        qzoj_proto::crypto::auth_digest(device, self.salt).iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn preferred(&self, device: &str) -> Option<(String, String)> {
        let key = self.device_key(device);
        let row = self.history.iter().find(|r| r["device"].as_str() == Some(&key))?;
        Some((row["signal"].as_str()?.to_owned(), row["relay"].as_str()?.to_owned()))
    }

    pub fn success(&mut self, device: &str, signal: &str, path: &str) {
        let Some(mut record) = route(path, signal, &self.relay) else { return };
        record["device"] = self.device_key(device).into();
        self.stage = "已收到首帧";
        self.history.push_front(record);
        self.history.truncate(16);
        if let Some(file) = &self.file {
            let temp = file.with_extension(format!("{}.tmp", std::process::id()));
            if let Ok(bytes) = serde_json::to_vec(&json!({"salt":self.salt,"history":self.history})) {
                if std::fs::write(&temp, bytes).is_ok() { let _ = std::fs::rename(temp, file); }
            }
        }
    }

    pub fn export(&self) -> String {
        let history: Vec<_> = self.history.iter().map(|row| json!({"path":row["path"],"signal":row["signal"],"relay":row["relay"]})).collect();
        json!({"stage":self.stage,"last_failure":self.last_failure,"history":history}).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_excludes_credentials_and_unknown_route_labels() {
        let mut diagnostics = RouteDiagnostics::default();
        diagnostics.relay = "token@node.example:21117".into();
        diagnostics.success("device-secret", "user:secret@node.example:21116", "中继");
        diagnostics.success("device-secret", "", "untrusted password");
        assert!(diagnostics.preferred("another").is_none());
        assert!(diagnostics.preferred("device-secret").is_some());
        diagnostics.failed();
        let text = diagnostics.export();
        assert!(!text.contains("secret") && !text.contains("token") && !text.contains("password"));
        assert_eq!(diagnostics.history.len(), 1);
    }

    #[test]
    fn recovery_key_requires_fresh_context() {
        assert!(resume_handshake("pwd", "").is_none());
        let a = resume_handshake("pwd", &format!("resume-v1:{}", "a".repeat(64))).unwrap();
        let b = resume_handshake("pwd", &format!("resume-v1:{}", "b".repeat(64))).unwrap();
        assert_ne!(qzoj_proto::crypto::derive_key(&a.1, 1), qzoj_proto::crypto::derive_key(&b.1, 1));
    }
}
