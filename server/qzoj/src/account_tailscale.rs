//! Server-only OAuth client for an administrator's per-account device allowlist.
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::net::IpAddr;
use std::time::Duration;

const TOKEN_URL: &str = "https://api.tailscale.com/api/v2/oauth/token";
const DEVICES_URL: &str = "https://api.tailscale.com/api/v2/tailnet/-/devices?fields=default";
const SCOPE: &str = "devices:core:read";
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

type Reply = (u16, Value);
fn config_error() -> Reply {
    (503, json!({"error":"tailscale_configuration_error"}))
}
fn upstream_error() -> Reply {
    (502, json!({"error":"tailscale_upstream_error"}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    client_id: String,
    client_secret: String,
    node_ids: HashSet<String>,
}

fn read_json<T: serde::de::DeserializeOwned>(reader: impl Read, limit: usize) -> Option<T> {
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > limit {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn directory(
    config: Option<impl Read>,
    account: &str,
    fetch: impl FnOnce(&Source) -> Result<Value, Reply>,
) -> Reply {
    let missing = (200, json!({"configured":false,"devices":[]}));
    let Some(reader) = config else {
        return missing;
    };
    let Some(mut sources) = read_json::<HashMap<String, Source>>(reader, 1024 * 1024) else {
        return config_error();
    };
    let Some(source) = sources.remove(account) else {
        return missing;
    };
    if source.client_id.trim().is_empty()
        || source.client_secret.trim().is_empty()
        || source.node_ids.len() > 256
        || source
            .node_ids
            .iter()
            .any(|id| id.is_empty() || id.len() > 128)
    {
        return config_error();
    }
    if source.node_ids.is_empty() {
        return (200, json!({"configured":true,"devices":[]}));
    }
    match fetch(&source) {
        Ok(devices) => (200, json!({"configured":true,"devices":devices})),
        Err(err) => err,
    }
}

pub(crate) async fn devices(account: &str) -> Reply {
    let Some(path) = std::env::var_os("QZOJ_TAILSCALE_SOURCES_FILE") else {
        return (200, json!({"configured":false,"devices":[]}));
    };
    let account = account.to_owned();
    let Ok(slot) = SLOTS.try_acquire() else {
        return (503, json!({"error":"tailscale_busy"}));
    };
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let Ok(file) = std::fs::File::open(path) else {
            return config_error();
        };
        directory(Some(file), &account, |source| {
            let agent = ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(5))
                .build();
            fetch(source, &agent, TOKEN_URL, DEVICES_URL)
        })
    })
    .await
    .unwrap_or_else(|_| upstream_error())
}

#[derive(Deserialize)]
struct Device {
    #[serde(rename = "nodeId")]
    node_id: String,
    name: String,
    addresses: Vec<IpAddr>,
    os: String,
}

fn body(response: Result<ureq::Response, ureq::Error>, limit: usize) -> Result<Value, Reply> {
    let response = response.map_err(|_| upstream_error())?;
    if response.status() != 200 {
        return Err(upstream_error());
    }
    read_json(response.into_reader(), limit).ok_or_else(upstream_error)
}

fn fetch(
    source: &Source,
    agent: &ureq::Agent,
    token_url: &str,
    devices_url: &str,
) -> Result<Value, Reply> {
    let token = body(
        agent.post(token_url).send_form(&[
            ("grant_type", "client_credentials"),
            ("client_id", &source.client_id),
            ("client_secret", &source.client_secret),
            ("scope", SCOPE),
        ]),
        16 * 1024,
    )?;
    let bearer = token["access_token"]
        .as_str()
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(upstream_error)?;
    let response = body(
        agent
            .get(devices_url)
            .set("Authorization", &format!("Bearer {bearer}"))
            .call(),
        8 * 1024 * 1024,
    )?;
    let rows = response["devices"].as_array().ok_or_else(upstream_error)?;
    let mut devices = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        let Some(id) = row["nodeId"].as_str() else {
            continue;
        };
        if source.node_ids.contains(id) && seen.insert(id) {
            let device: Device =
                serde_json::from_value(row.clone()).map_err(|_| upstream_error())?;
            devices.push(json!({"id":device.node_id,"name":device.name,"addresses":device.addresses,"os":device.os}));
        }
    }
    Ok(Value::Array(devices))
}

#[cfg(test)]
#[path = "account_tailscale_tests.rs"]
mod tests;
