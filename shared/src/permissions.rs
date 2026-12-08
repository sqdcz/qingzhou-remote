//! Extra privileges on a host-approved screen sharing session.
use serde::{Deserialize, Serialize};
use crate::Kind;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HostPermissions {
    pub input: bool,
    pub clipboard: bool,
    pub files: bool,
    pub terminal: bool,
    pub sunshine_stream: bool,
    pub port_forward: bool,
}

impl HostPermissions {
    pub fn allows(self, kind: Kind) -> bool {
        match kind {
            Kind::Control | Kind::Bye => true,
            Kind::Input => self.input,
            Kind::Clipboard => self.clipboard,
            Kind::FileOffer | Kind::FileChunk | Kind::FileAck => self.files,
            Kind::Terminal => self.terminal,
            Kind::Tunnel => self.port_forward,
            Kind::SunshineStream => self.sunshine_stream,
            _ => false,
        }
    }
}
