//! Admin-only access log projection and the desired Nginx blocklist.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const TAIL_BYTES: u64 = 512 * 1024;
const MAX_LOG_LINE: usize = 8 * 1024;
const MAX_ROWS: usize = 200;
const MAX_BLOCK_BYTES: u64 = 96 * 1024;
const MAX_BLOCKED: usize = 2048;
pub(crate) const MAX_BODY: usize = 512;

pub(crate) struct WebTraffic {
    access_log: Option<PathBuf>,
    block_file: Option<PathBuf>,
    block_write: Mutex<()>,
}

impl WebTraffic {
    pub(crate) fn from_env() -> Self {
        Self {
            access_log: configured_path("QZOJ_WEB_ACCESS_LOG"),
            block_file: configured_path("QZOJ_WEB_BLOCK_FILE"),
            block_write: Mutex::new(()),
        }
    }

    pub(crate) fn report(&self) -> Value {
        let rows = self
            .access_log
            .as_deref()
            .and_then(|path| read_tail(path).ok());
        let blocked = self
            .block_file
            .as_deref()
            .and_then(|path| read_blocked(path).ok());
        json!({
            "log_available": rows.is_some(),
            "block_available": blocked.is_some(),
            "rows": rows.unwrap_or_default(),
            "blocked": blocked.unwrap_or_default(),
        })
    }

    pub(crate) fn change(&self, body: &[u8], blocked: bool) -> (u16, Value) {
        if body.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
            return (400, json!({"error":"invalid_request"}));
        }
        let Ok(request) = serde_json::from_slice::<BlockRequest>(body) else {
            return (400, json!({"error":"invalid_request"}));
        };
        let Some(ip) = block_ip(&request.ip) else {
            return (400, json!({"error":"invalid_ip"}));
        };
        let unavailable = || (503, json!({"error":"block_unavailable"}));
        let Some(path) = self.block_file.as_deref() else {
            return unavailable();
        };
        // One qzoj process owns writes. The root consumer only reads published snapshots.
        let Ok(_write) = self.block_write.lock() else {
            return unavailable();
        };
        let Ok(mut entries) = read_blocked(path) else {
            return unavailable();
        };
        let changed = if blocked {
            entries.insert(ip)
        } else {
            entries.remove(&ip)
        };
        if entries.len() > MAX_BLOCKED {
            return (409, json!({"error":"block_list_full"}));
        }
        let result = if changed {
            replace_blocked(path, &entries)
        } else {
            // A prior request may have replaced the file before a sync error.
            block_parent(path).and_then(sync_parent)
        };
        if result.is_err() {
            return unavailable();
        }
        (
            200,
            json!({"ok":true,"ip":ip,"blocked":blocked,"changed":changed}),
        )
    }
}

fn configured_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlockRequest {
    ip: String,
}

fn canonical_ip(text: &str) -> Option<IpAddr> {
    match text.parse().ok()? {
        IpAddr::V6(ip) => Some(ip.to_ipv4_mapped().map_or(IpAddr::V6(ip), IpAddr::V4)),
        ip => Some(ip),
    }
}

fn block_ip(text: &str) -> Option<IpAddr> {
    canonical_ip(text).filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

#[derive(Deserialize)]
struct LogRecord {
    time: String,
    ip: String,
    path: Option<String>,
    method: Option<String>,
    status: LogNumber,
    bytes: Option<LogNumber>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LogNumber {
    Integer(u64),
    Text(String),
}

impl LogNumber {
    fn value(self) -> Option<u64> {
        match self {
            Self::Integer(number) => Some(number),
            Self::Text(text) => text.parse().ok(),
        }
    }
}

#[derive(Serialize)]
struct TrafficRow {
    time: String,
    ip: IpAddr,
    path: &'static str,
    method: Option<&'static str>,
    status: u64,
    bytes: Option<u64>,
}

fn read_tail(path: &Path) -> io::Result<Vec<TrafficRow>> {
    if !fs::metadata(path)?.is_file() {
        return Err(invalid_file());
    }
    let mut file = File::open(path)?;
    let end = file.metadata()?.len();
    let start = end.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    file.take(end - start).read_to_end(&mut tail)?;
    // Ignore a line intersected by the initial seek and any line still being written.
    let first = if start == 0 {
        0
    } else {
        tail.iter()
            .position(|byte| *byte == b'\n')
            .map_or(tail.len(), |index| index + 1)
    };
    let last = tail
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1);
    if first >= last {
        return Ok(Vec::new());
    }
    Ok(tail[first..last]
        .rsplit(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty() && line.len() <= MAX_LOG_LINE)
        .filter_map(project_row)
        .take(MAX_ROWS)
        .collect())
}

fn project_row(line: &[u8]) -> Option<TrafficRow> {
    let entry: LogRecord = serde_json::from_slice(line).ok()?;
    let ip = canonical_ip(&entry.ip)?;
    let status = entry
        .status
        .value()
        .filter(|status| (100..=599).contains(status))?;
    // Nginx $time_iso8601. Accept UTC with Z as well as the Nginx numeric offset.
    let time = entry.time.as_bytes();
    let format = match time.len() {
        20 => b"0000-00-00T00:00:00Z".as_slice(),
        25 => b"0000-00-00T00:00:00+00:00".as_slice(),
        _ => return None,
    };
    if !time
        .iter()
        .zip(format)
        .all(|(&byte, &expected)| match expected {
            b'0' => byte.is_ascii_digit(),
            b'+' => matches!(byte, b'+' | b'-'),
            _ => byte == expected,
        })
    {
        return None;
    }
    Some(TrafficRow {
        time: entry.time,
        ip,
        path: public_path(entry.path.as_deref().unwrap_or_default()),
        method: match entry.method.as_deref() {
            Some("GET") => Some("GET"),
            Some("HEAD") => Some("HEAD"),
            Some("POST") => Some("POST"),
            Some("PUT") => Some("PUT"),
            Some("PATCH") => Some("PATCH"),
            Some("DELETE") => Some("DELETE"),
            Some("OPTIONS") => Some("OPTIONS"),
            _ => None,
        },
        status,
        bytes: entry.bytes.and_then(LogNumber::value),
    })
}

fn public_path(path: &str) -> &'static str {
    // Path segments can contain identifiers or credentials even without a query string.
    match path.split(['?', '#']).next().unwrap_or_default() {
        "/" | "/index.html" => "/",
        "/web" | "/web/" | "/web/index.html" => "/web",
        "/viewer" | "/viewer/" | "/viewer.html" => "/viewer",
        "/experience" | "/experience/" | "/experience/index.html" => "/experience/",
        "/providers/nodes/" | "/providers/nodes/index.html" => "/providers/nodes/",
        "/ws" => "/ws",
        "/relay-ws" => "/relay-ws",
        path if path.starts_with("/api/") => "/api/*",
        path if path.starts_with("/account/") => "/account/*",
        _ => "/*",
    }
}

fn invalid_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid web traffic file")
}

fn block_parent(path: &Path) -> io::Result<&Path> {
    path.file_name().ok_or_else(invalid_file)?;
    Ok(path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new(".")))
}

fn read_blocked(path: &Path) -> io::Result<BTreeSet<IpAddr>> {
    if !fs::metadata(block_parent(path)?)?.is_dir() {
        return Err(invalid_file());
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_BLOCK_BYTES => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => return Err(error),
        _ => return Err(invalid_file()),
    }
    let mut content = String::new();
    File::open(path)?
        .take(MAX_BLOCK_BYTES + 1)
        .read_to_string(&mut content)?;
    if content.len() as u64 > MAX_BLOCK_BYTES {
        return Err(invalid_file());
    }
    let mut entries = BTreeSet::new();
    for line in content.split_terminator('\n') {
        let ip = block_ip(line).ok_or_else(invalid_file)?;
        if !entries.insert(ip) || entries.len() > MAX_BLOCKED {
            return Err(invalid_file());
        }
    }
    Ok(entries)
}

fn replace_blocked(path: &Path, entries: &BTreeSet<IpAddr>) -> io::Result<()> {
    let parent = block_parent(path)?;
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce)
        .map_err(|_| io::Error::other("could not name blocklist temporary file"))?;
    let temporary = parent.join(format!(".qzoj-web-blocks-{}.tmp", hex::encode(nonce)));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut writer = BufWriter::new(options.open(&temporary)?);
    let result = (|| {
        for ip in entries {
            writeln!(writer, "{ip}")?;
        }
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        fs::rename(&temporary, path)?;
        sync_parent(parent)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_parent(_path: &Path) -> io::Result<()> {
    Ok(())
}
