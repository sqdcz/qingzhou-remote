//! Offline-pinned Ed25519 trust for the public community node directory.
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_SIGNALS: usize = 16;
pub const MAX_RELAYS: usize = 32;
pub const MAX_DIRECTORY_BYTES: usize = 64 * 1024;
pub const MAX_LIFETIME: u64 = 30 * 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryManifest {
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub signals: Vec<String>,
    pub relays: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

pub(crate) fn validate_endpoints(addresses: &mut [String], maximum: usize) -> Result<(), String> {
    if addresses.len() > maximum {
        return Err("节点清单超过数量限制".into());
    }
    let mut seen = HashSet::new();
    for address in addresses {
        if address.len() > 260 || address.trim() != address {
            return Err("节点地址无效".into());
        }
        let (host, port) = crate::endpoint::parse(address, None)
            .ok_or("节点地址无效")?;
        *address = format!("{}:{port}", host.trim_end_matches('.').to_ascii_lowercase());
        if !seen.insert(address.clone()) {
            return Err("节点地址重复".into());
        }
    }
    Ok(())
}

fn authenticated(bytes: &[u8], public_key: &[u8; 32]) -> Result<DirectoryManifest, String> {
    if bytes.len() > MAX_DIRECTORY_BYTES {
        return Err("节点清单超过大小限制".into());
    }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let payload = hex::decode(envelope.payload).map_err(|e| e.to_string())?;
    let signature = hex::decode(envelope.signature).map_err(|e| e.to_string())?;
    let signature = Signature::from_slice(&signature).map_err(|e| e.to_string())?;
    VerifyingKey::from_bytes(public_key).map_err(|e| e.to_string())?
        .verify_strict(&payload, &signature).map_err(|_| "节点清单签名无效")?;
    let mut manifest: DirectoryManifest = serde_json::from_slice(&payload).map_err(|e| e.to_string())?;
    if manifest.sequence == 0 || manifest.issued_at >= manifest.expires_at
        || manifest.expires_at - manifest.issued_at > MAX_LIFETIME {
        return Err("节点清单有效期或序列号无效".into());
    }
    validate_endpoints(&mut manifest.signals, MAX_SIGNALS)?;
    validate_endpoints(&mut manifest.relays, MAX_RELAYS)?;
    Ok(manifest)
}

fn current(manifest: &DirectoryManifest, now: u64) -> bool {
    manifest.issued_at <= now && now < manifest.expires_at
}

pub fn verify(bytes: &[u8], public_key: &[u8; 32], now: u64) -> Result<DirectoryManifest, String> {
    let manifest = authenticated(bytes, public_key)?;
    if !current(&manifest, now) {
        return Err("节点清单尚未生效或已过期".into());
    }
    Ok(manifest)
}

fn read_bounded(reader: impl Read) -> Result<Vec<u8>, String> {
    let mut result = Vec::new();
    reader.take(MAX_DIRECTORY_BYTES as u64 + 1).read_to_end(&mut result).map_err(|e| e.to_string())?;
    if result.len() > MAX_DIRECTORY_BYTES { return Err("节点清单超过大小限制".into()); }
    Ok(result)
}

/// Keep the latest authenticated envelope even after it expires so a restart cannot
/// accept an older still-valid revision. One instance owns a cache file per process.
pub struct DirectoryCache {
    path: PathBuf,
    key: [u8; 32],
    latest: Option<DirectoryManifest>,
}

impl DirectoryCache {
    pub fn open(path: impl Into<PathBuf>, key: [u8; 32]) -> Result<Self, String> {
        let path = path.into();
        let latest = match File::open(&path) {
            Ok(file) => Some(authenticated(&read_bounded(file)?, &key)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        Ok(Self { path, key, latest })
    }

    pub fn cached(&self, now: u64) -> Option<DirectoryManifest> {
        self.latest.as_ref().filter(|v| current(v, now)).cloned()
    }

    pub fn accept(&mut self, bytes: &[u8], now: u64) -> Result<DirectoryManifest, String> {
        let next = verify(bytes, &self.key, now)?;
        if let Some(previous) = &self.latest {
            if next.sequence < previous.sequence || (next.sequence == previous.sequence && next != *previous) {
                return Err("拒绝回滚或重复序列号对应的不同节点清单".into());
            }
            if next == *previous { return Ok(next); }
        }
        replace_file(&self.path, bytes)?;
        self.latest = Some(next.clone());
        Ok(next)
    }
}

fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".{}.{}.tmp", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()));
    let temporary = PathBuf::from(temporary);
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        // After rename the new revision is authoritative. A directory fsync
        // failure must not leave the in-memory rollback watermark behind it.
        #[cfg(unix)]
        let _ = File::open(parent).and_then(|directory| directory.sync_all());
        Ok::<(), std::io::Error>(())
    })();
    if result.is_err() { let _ = fs::remove_file(&temporary); }
    result.map_err(|e| e.to_string())
}

#[cfg(feature = "directory-fetch")]
pub mod background {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// A single background fetch in flight. Expired manifests are always hidden;
    /// transient network errors keep the last valid cache and use a retry delay.
    pub struct DirectoryRefresh {
        url: String,
        local_source: bool,
        cache: Arc<Mutex<DirectoryCache>>,
        state: Arc<Mutex<State>>,
    }

    struct State {
        latest: Option<DirectoryManifest>,
        busy: bool,
        next_attempt: Instant,
    }

    impl DirectoryRefresh {
        pub fn open(url: String, path: impl Into<PathBuf>, key: [u8; 32]) -> Result<Self, String> {
            if url.len() > 2048 { return Err("节点清单 URL 超过长度限制".into()); }
            let parsed = url::Url::parse(&url).map_err(|e| e.to_string())?;
            if parsed.scheme() != "https" || parsed.host().is_none() || !parsed.username().is_empty()
                || parsed.password().is_some() || parsed.fragment().is_some() {
                return Err("节点清单必须通过有效的 HTTPS URL 获取".into());
            }
            let verifying_key = VerifyingKey::from_bytes(&key).map_err(|e| e.to_string())?;
            if verifying_key.is_weak() { return Err("无效的离线公钥".into()); }
            let url = parsed.to_string();
            let cache = DirectoryCache::open(path, key)?;
            let latest = cache.latest.clone();
            Ok(Self {
                url,
                local_source: true,
                cache: Arc::new(Mutex::new(cache)),
                state: Arc::new(Mutex::new(State { latest, busy: false, next_attempt: Instant::now() })),
            })
        }

        /// A local trust decision may also be used with explicit self-hosted nodes.
        pub fn is_local(&self) -> bool { self.local_source }

        /// Call from a normal periodic client tick. Never performs network I/O on the caller.
        pub fn refresh(&self) {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.busy || Instant::now() < state.next_attempt { return; }
            state.busy = true;
            drop(state);
            let state = Arc::clone(&self.state);
            let cache = Arc::clone(&self.cache);
            let url = self.url.clone();
            let worker = std::thread::Builder::new().name("qz-directory".into()).spawn(move || {
                let result = fetch(&url).and_then(|bytes| {
                    cache.lock().unwrap_or_else(|e| e.into_inner()).accept(&bytes, unix_now())
                });
                let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                let delay = match result {
                    Ok(manifest) => {
                        let remaining = manifest.expires_at.saturating_sub(unix_now());
                        state.latest = Some(manifest);
                        (remaining / 2).clamp(1, 3600)
                    }
                    Err(_) => 60,
                };
                state.busy = false;
                state.next_attempt = Instant::now() + Duration::from_secs(delay);
            });
            if worker.is_err() {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.busy = false;
                state.next_attempt = Instant::now() + Duration::from_secs(60);
            }
        }

        pub fn cached(&self) -> Option<DirectoryManifest> {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).latest
                .as_ref().filter(|manifest| current(manifest, unix_now())).cloned()
        }
    }

    fn fetch(url: &str) -> Result<Vec<u8>, String> {
        let agent = ureq::AgentBuilder::new().redirects(0)
            .timeout(Duration::from_secs(15)).build();
        let response = agent.get(url).set("Accept", "application/json").call().map_err(|e| e.to_string())?;
        if response.status() != 200 { return Err("节点清单 HTTP 状态无效".into()); }
        read_bounded(response.into_reader())
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct DirectorySource {
        url: String,
        public_key: String,
    }

    /// A release can pin its own offline-generated public key and HTTPS URL at
    /// build time. Otherwise only an explicit local directory-source.json file
    /// in the client's trusted application data directory can enable downloads.
    /// The rollback watermark is scoped to the selected trust key.
    pub fn configured(path: impl Into<PathBuf>) -> Result<Option<DirectoryRefresh>, String> {
        let path = path.into();
        let (source, is_local) = match (option_env!("QZ_DIRECTORY_URL"), option_env!("QZ_DIRECTORY_PUBLIC_KEY")) {
            (None, None) => match File::open(path.with_file_name("directory-source.json")) {
                Ok(file) => (serde_json::from_slice(&read_bounded(file)?).map_err(|e| e.to_string())?, true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.to_string()),
            },
            (Some(url), Some(key)) => (DirectorySource { url: url.to_owned(), public_key: key.to_owned() }, false),
            _ => return Err("发布配置必须同时设置清单 HTTPS URL 和离线公钥".into()),
        };
        let key: [u8; 32] = hex::decode(&source.public_key).map_err(|e| e.to_string())?.try_into()
            .map_err(|_| "节点清单公钥必须为 32 字节")?;
        let mut cache = path.as_os_str().to_os_string();
        cache.push(format!(".{}", hex::encode(key)));
        let mut refresh = DirectoryRefresh::open(source.url, PathBuf::from(cache), key)?;
        refresh.local_source = is_local;
        Ok(Some(refresh))
    }
}
