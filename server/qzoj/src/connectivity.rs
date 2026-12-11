//! Connection details for the operator. The probes only target local service listeners.

use std::{net::{IpAddr, SocketAddr}, time::Duration};

use qrcode::{render::svg, EcLevel, QrCode};
use qzoj_proto::profile::{NodeProfile, SelectionPolicy, PROFILE_VERSION};
use serde_json::{json, Value};
use tokio::net::TcpStream;

fn endpoints(public_host: &str, signal_port: u16, relay_port: u16) -> Option<(String, String, bool)> {
    let signal = crate::net::endpoint(public_host, signal_port);
    let relay = crate::net::endpoint(public_host, relay_port);
    let (host, _) = qzoj_proto::endpoint::parse(&signal, None)?;
    qzoj_proto::endpoint::parse(&relay, None)?;
    let hostname = host.trim_matches(&['[', ']'][..]).trim_end_matches('.');
    let configured = !hostname.eq_ignore_ascii_case("localhost")
        && !hostname.parse::<IpAddr>().is_ok_and(|ip| {
            let ip = ip.to_canonical();
            ip.is_loopback() || ip.is_unspecified()
        });
    Some((signal, relay, configured))
}

fn invitation(signal: &str, relay: &str) -> Option<(String, String)> {
    let profile = NodeProfile {
        version: PROFILE_VERSION,
        name: "自托管轻舟".into(),
        signals: vec![signal.into()],
        relays: vec![relay.into()],
        policy: SelectionPolicy::Automatic,
        sunshine_hosts: Vec::new(),
    };
    let link = profile.qr_payload().ok()?;
    let qr = QrCode::with_error_correction_level(link.as_bytes(), EcLevel::M).ok()?;
    Some((link, qr.render::<svg::Color>().min_dimensions(256, 256).build()))
}

async fn listening(addr: SocketAddr) -> bool {
    tokio::time::timeout(Duration::from_millis(650), TcpStream::connect(addr))
        .await.is_ok_and(|result| result.is_ok())
}

pub(crate) async fn report(public_host: &str, local: IpAddr, signal_port: u16, relay_port: u16) -> Value {
    let (signal_listening, relay_listening) = tokio::join!(
        listening(SocketAddr::new(local, signal_port)),
        listening(SocketAddr::new(local, relay_port)),
    );
    let (signal, relay, configured) = endpoints(public_host, signal_port, relay_port).unwrap_or_default();
    let (invite, qr_svg) = configured.then(|| invitation(&signal, &relay)).flatten().unzip();
    json!({"signal":signal,"relay":relay,"configured":configured,
           "signal_listening":signal_listening,"relay_listening":relay_listening,
           "invite":invite,"qr_svg":qr_svg})
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn invitation_preserves_ports_and_never_exports_local_placeholder() {
        for host in ["127.0.0.1", "[::1]", "localhost.", "0.0.0.0", "::ffff:127.0.0.1"] {
            assert!(!endpoints(host, 21116, 21117).unwrap().2);
        }
        assert!(endpoints("https://host.example", 21116, 21117).is_none());
        let (signal, relay, configured) = endpoints("fd00::4", 31001, 31002).unwrap();
        assert!(configured);
        let (link, svg) = invitation(&signal, &relay).unwrap();
        let profile = NodeProfile::import(&link).unwrap();
        assert_eq!(profile.signals, ["[fd00::4]:31001"]);
        assert_eq!(profile.relays, ["[fd00::4]:31002"]);
        assert!(svg.contains("<svg"));
    }

    #[tokio::test]
    async fn checks_only_local_listeners_even_with_unresolvable_public_host() {
        let signal = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let result = report("qz.example.invalid", "127.0.0.1".parse().unwrap(), signal.local_addr().unwrap().port(), 0).await;
        assert_eq!(result["signal_listening"], true);
        assert_eq!(result["relay_listening"], false);
    }
}
