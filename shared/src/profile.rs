//! Portable node profiles. See docs/节点配置格式.md for the JSON and invitation wire format.
use crate::directory::{validate_endpoints, MAX_RELAYS, MAX_SIGNALS};
use crate::nodes::NodeConfig;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};

pub const PROFILE_VERSION: u32 = 1;
pub const INVITE_PREFIX: &str = "qingzhou://profile/v1/";
pub const MAX_JSON_BYTES: usize = 32 * 1024;
/// Version 40 QR, byte mode, medium error correction.
pub const MAX_QR_BYTES: usize = 2331;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeProfile {
    pub version: u32,
    pub name: String,
    pub signals: Vec<String>,
    pub relays: Vec<String>,
    pub policy: SelectionPolicy,
    /// Candidate GameStream addresses for one host. Pairing stays in Moonlight.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sunshine_hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", from = "WirePolicy")]
pub enum SelectionPolicy {
    Automatic,
    Ordered,
    LockedSignal { address: String },
    ForcedRelay { address: String },
}

// Struct variants, including the two empty variants, reject all unexpected fields.
#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum WirePolicy {
    Automatic {},
    Ordered {},
    LockedSignal { address: String },
    ForcedRelay { address: String },
}

impl From<WirePolicy> for SelectionPolicy {
    fn from(value: WirePolicy) -> Self {
        match value {
            WirePolicy::Automatic {} => Self::Automatic,
            WirePolicy::Ordered {} => Self::Ordered,
            WirePolicy::LockedSignal { address } => Self::LockedSignal { address },
            WirePolicy::ForcedRelay { address } => Self::ForcedRelay { address },
        }
    }
}

impl NodeProfile {
    pub fn validated(&self) -> Result<Self, String> {
        if self.version != PROFILE_VERSION {
            return Err("不支持此节点配置版本".into());
        }
        if self.name.trim().is_empty()
            || self.name.len() > 128
            || self.name.chars().any(char::is_control)
        {
            return Err("配置名称不能为空、含控制字符或超过 128 字节".into());
        }
        if self.signals.is_empty() {
            return Err("至少需要一个信令地址".into());
        }
        let mut profile = self.clone();
        profile.name = profile.name.trim().into();
        validate_endpoints(&mut profile.signals, MAX_SIGNALS)?;
        validate_endpoints(&mut profile.relays, MAX_RELAYS)?;
        validate_endpoints(&mut profile.sunshine_hosts, MAX_SIGNALS)?;
        let selected = match &mut profile.policy {
            SelectionPolicy::LockedSignal { address } => Some((address, &profile.signals)),
            SelectionPolicy::ForcedRelay { address } => Some((address, &profile.relays)),
            _ => None,
        };
        if let Some((address, candidates)) = selected {
            validate_endpoints(std::slice::from_mut(address), 1)?;
            if !candidates.contains(address) {
                return Err("锁定的地址必须出现在对应节点列表中".into());
            }
        }
        Ok(profile)
    }

    /// Accept the JSON file contents or the exact invitation text from a clipboard/QR scanner.
    pub fn import(input: &str) -> Result<Self, String> {
        if input.len() > INVITE_PREFIX.len() + (MAX_JSON_BYTES * 4).div_ceil(3) {
            return Err("节点配置超过大小限制".into());
        }
        let text = input.trim();
        let decoded;
        let bytes = if let Some(data) = text.strip_prefix(INVITE_PREFIX) {
            decoded = URL_SAFE_NO_PAD
                .decode(data)
                .map_err(|_| "邀请链接编码无效")?;
            decoded.as_slice()
        } else {
            input.as_bytes()
        };
        if bytes.len() > MAX_JSON_BYTES {
            return Err("节点配置超过大小限制".into());
        }
        let profile: Self =
            serde_json::from_slice(bytes).map_err(|_| "节点配置 JSON 格式或字段无效")?;
        profile.validated()
    }

    pub fn export_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.validated()?).map_err(|e| e.to_string())
    }

    pub fn invite_link(&self) -> Result<String, String> {
        Ok(format!(
            "{INVITE_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(self.export_json()?)
        ))
    }

    pub fn qr_payload(&self) -> Result<String, String> {
        let link = self.invite_link()?;
        if link.len() > MAX_QR_BYTES {
            return Err("节点较多，超过二维码容量，请分享链接或 JSON 配置".into());
        }
        Ok(link)
    }

    pub fn from_legacy(name: &str, legacy: &NodeConfig) -> Result<Self, String> {
        let mut config = legacy.clone();
        // Old node lists kept the first occurrence of each equivalent address.
        for address in &mut config.nodes {
            *address = address.trim().to_owned();
            validate_endpoints(std::slice::from_mut(address), 1)?;
        }
        let config = config.validated()?;
        Self {
            version: PROFILE_VERSION,
            name: name.into(),
            signals: config.nodes,
            relays: Vec::new(),
            sunshine_hosts: Vec::new(),
            policy: if config.parallel {
                SelectionPolicy::Automatic
            } else {
                SelectionPolicy::Ordered
            },
        }
        .validated()
    }

    pub fn signal_config(&self) -> Result<NodeConfig, String> {
        let profile = self.validated()?;
        Ok(match profile.policy {
            SelectionPolicy::LockedSignal { address } => NodeConfig::single(address),
            policy => NodeConfig {
                nodes: profile.signals,
                parallel: policy != SelectionPolicy::Ordered,
            },
        })
    }

    /// Use on a validated profile alongside signal_config() to issue a pinned relay request.
    pub fn forced_relay(&self) -> Option<&str> {
        match &self.policy {
            SelectionPolicy::ForcedRelay { address } => Some(address),
            _ => None,
        }
    }
}
