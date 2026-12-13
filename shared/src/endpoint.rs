use std::collections::{hash_map::RandomState, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::{Kind, RelayProbeOffer, RelayProbeReport, RelayProbeResult, MAX_RELAY_PROBE_CANDIDATES};

/// 解析主机和可选端口，返回的 IPv6 主机已带方括号，可以直接拼端口。
pub fn parse(input: &str, default_port: Option<u16>) -> Option<(String, u16)> {
    let input = input.trim();
    if let Ok(addr) = input.parse::<SocketAddr>() {
        return (addr.port() != 0).then(|| (host_text(addr.ip()), addr.port()));
    }
    if let Some(bare) = input.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Some((host_text(bare.parse::<Ipv6Addr>().ok()?.into()), default_port?));
    }
    if let Ok(ip) = input.parse::<IpAddr>() {
        return Some((host_text(ip), default_port?));
    }
    let (host, port) = match input.rsplit_once(':') {
        Some((host, raw)) => (host, raw.parse::<u16>().ok().filter(|p| *p != 0)?),
        None => (input, default_port?),
    };
    let name = host.strip_suffix('.').unwrap_or(host);
    if name.len() > 253 || !name.bytes().any(|b| b.is_ascii_alphabetic()) ||
        !name.split('.').all(|label| !label.is_empty() && label.len() <= 63 &&
            !label.starts_with('-') && !label.ends_with('-') &&
            label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
        return None;
    }
    Some((host.to_owned(), port))
}

fn host_text(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    }
}

/// 仅用于用户主动输入的目标，在线程中解析；信令对端发送的候选仍限 IP 字面量。
pub fn resolve_direct(input: &str) -> Vec<String> {
    let Some((host, port)) = parse(input, None) else { return Vec::new() };
    format!("{host}:{port}").to_socket_addrs().into_iter().flatten().map(|a| a.to_string()).collect()
}

/// Limits the work spawned for lists received over signaling or supplied by DNS.
pub const MAX_DIRECT_CANDIDATES: usize = 8;
const DIRECT_CONNECT_TIMEOUT: Duration = Duration::from_millis(1200);

/// Tag a data-address advertisement when its listener can hold idle race sockets.
/// Older clients already ignore entries that are not IP literals.
pub const PARALLEL_DIRECT: &str = "qz-direct-race-v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectNetwork {
    Lan,
    Wan,
    Tailscale,
}

pub fn direct_network(ip: IpAddr) -> DirectNetwork {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            if a == 100 && (64..=127).contains(&b) {
                DirectNetwork::Tailscale
            } else if ip.is_private() || ip.is_loopback() || ip.is_link_local() {
                DirectNetwork::Lan
            } else {
                DirectNetwork::Wan
            }
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return direct_network(v4.into());
            }
            let [a, b, c, ..] = ip.segments();
            if [a, b, c] == [0xfd7a, 0x115c, 0xa1e0] {
                DirectNetwork::Tailscale
            } else if ip.is_loopback() || a & 0xfe00 == 0xfc00 || a & 0xffc0 == 0xfe80 {
                DirectNetwork::Lan
            } else {
                DirectNetwork::Wan
            }
        }
    }
}

/// Keep accepting the host reply for one TCP timeout after the public head start.
/// Poll only when no authentication is in flight. A final empty batch means relay.
pub struct DirectPlan {
    started: Instant,
    public: Vec<String>,
    attempted: HashSet<SocketAddr>,
    reply: Option<String>,
}

impl DirectPlan {
    const HEAD_START: Duration = Duration::from_millis(400);

    pub fn new(public: Vec<String>) -> Self {
        Self { started: Instant::now(), public, attempted: HashSet::new(), reply: None }
    }

    pub fn reply(&mut self, addresses: String) {
        if self.reply.is_none() && self.started.elapsed() <= Self::HEAD_START + DIRECT_CONNECT_TIMEOUT {
            self.reply = Some(addresses);
        }
    }

    pub fn poll(&mut self) -> Option<DirectBatch> {
        self.poll_at(self.started.elapsed())
    }

    fn poll_at(&mut self, elapsed: Duration) -> Option<DirectBatch> {
        let replied = self.reply.is_some();
        let expired = elapsed >= Self::HEAD_START + DIRECT_CONNECT_TIMEOUT;
        if !replied && !expired && (elapsed < Self::HEAD_START || self.public.is_empty()) {
            return None;
        }
        let late = !self.attempted.is_empty();
        let reply = self.reply.take().unwrap_or_default();
        let mut parallel = false;
        let mut addresses = Vec::new();
        let public = std::mem::take(&mut self.public);
        for entry in reply.split(',').chain(public.iter().map(String::as_str)) {
            let entry = entry.trim();
            if entry == PARALLEL_DIRECT { parallel = true; continue; }
            let Ok(addr) = entry.parse::<SocketAddr>() else { continue };
            if addr.port() != 0 && self.attempted.len() < MAX_DIRECT_CANDIDATES && self.attempted.insert(addr) {
                addresses.push(addr);
            }
        }
        addresses.sort_by_key(|addr| direct_network(addr.ip()) != DirectNetwork::Lan);
        let count = addresses.len();
        let finished = replied || expired || self.attempted.len() == MAX_DIRECT_CANDIDATES;
        if count == 0 && !finished { return None; }
        let mut candidates: Vec<_> = addresses.iter().map(ToString::to_string).collect();
        if parallel && count > 1 { candidates.push(PARALLEL_DIRECT.to_owned()); }
        let stage = if late { "补试" } else if replied { "收到应答" } else { "等待超时" };
        let diagnostic = format!("TCP 直连{stage}，耗时 {} ms，新增 {count}，累计 {}", elapsed.as_millis(), self.attempted.len());
        Some(DirectBatch { candidates, finished, diagnostic })
    }
}

pub struct DirectBatch {
    pub candidates: Vec<String>,
    pub finished: bool,
    pub diagnostic: String,
}

/// Deliver successful TCP connections in completion order. The caller authenticates
/// one stream at a time. Legacy listeners accept one socket immediately, so use
/// synchronous lazy dialing until the peer advertises parallel direct support.
pub fn direct_connections(candidates: &[String]) -> impl Iterator<Item = (TcpStream, Instant)> {
    let mut seen = HashSet::new();
    let addrs: Vec<SocketAddr> = candidates.iter()
        .filter_map(|address| address.trim().parse().ok())
        .filter(|address: &SocketAddr| address.port() != 0 && seen.insert(*address))
        .take(MAX_DIRECT_CANDIDATES)
        .collect();
    let parallel = candidates.iter().any(|address| address == PARALLEL_DIRECT);
    let (tx, rx) = mpsc::channel();
    let mut sequential = if parallel {
        for addr in addrs {
            let tx = tx.clone();
            let _ = std::thread::Builder::new().name("qz-direct-dial".into()).spawn(move || {
                if let Some(connection) = connect_direct(addr) {
                    let _ = tx.send(connection);
                }
            });
        }
        Vec::new().into_iter()
    } else {
        addrs.into_iter()
    };
    drop(tx);
    std::iter::from_fn(move || {
        if parallel { rx.recv().ok() } else { sequential.find_map(connect_direct) }
    })
}

fn connect_direct(addr: SocketAddr) -> Option<(TcpStream, Instant)> {
    let start = Instant::now();
    TcpStream::connect_timeout(&addr, DIRECT_CONNECT_TIMEOUT).ok().map(|stream| (stream, start))
}

const RELAY_PROBE_BUDGET: Duration = Duration::from_millis(1100);

/// Measure the actual client-to-relay path using one short, unpaired TCP connection.
/// DNS time counts against the budget, and only a valid relay echo counts as a result.
pub fn probe_relays(offer: RelayProbeOffer, signal_peer: IpAddr) -> RelayProbeReport {
    let deadline = Instant::now() + RELAY_PROBE_BUDGET;
    let (tx, rx) = mpsc::channel();
    let mut seen = HashSet::new();
    for candidate in offer.candidates.into_iter().take(MAX_RELAY_PROBE_CANDIDATES) {
        let Some((host, port)) = parse(&candidate.addr, None) else { continue };
        if !seen.insert(candidate.id.clone()) { continue; }
        let tx = tx.clone();
        let _ = std::thread::Builder::new().name("qz-relay-probe".into()).spawn(move || {
            if let Some(rtt_ms) = probe_relay(&format!("{host}:{port}"), signal_peer, deadline) {
                let _ = tx.send(RelayProbeResult { id: candidate.id, rtt_ms });
            }
        });
    }
    drop(tx);
    let mut results = Vec::new();
    while let Ok(result) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        results.push(result);
    }
    RelayProbeReport { session: offer.session, results }
}

fn probe_relay(address: &str, signal_peer: IpAddr, deadline: Instant) -> Option<u32> {
    let addresses = address.to_socket_addrs().ok()?;
    for addr in addresses.take(4).filter(|addr| relay_probe_allowed(addr.ip(), signal_peer)) {
        let start = Instant::now();
        let timeout = deadline.checked_duration_since(start)?.min(Duration::from_millis(500));
        let Ok(mut socket) = TcpStream::connect_timeout(&addr, timeout) else { continue };
        let nonce = RandomState::new().build_hasher().finish();
        let request = crate::encode_msg(Kind::RelayProbe, &nonce);
        if relay_echo(&mut socket, &request, deadline).is_some() {
            return Some((start.elapsed().as_micros().div_ceil(1_000)).max(1) as u32);
        }
    }
    None
}

/// A signaling server may nominate public relays and relays on its own private
/// network. Check each resolved address before creating a socket.
fn relay_probe_allowed(relay: IpAddr, signal_peer: IpAddr) -> bool {
    match (relay.to_canonical(), signal_peer.to_canonical()) {
        (IpAddr::V4(ip), peer) => {
            let [a, b, c, _] = ip.octets();
            if matches!(a, 0 | 224..=255) || ip.is_link_local() || ip.is_documentation()
                || (a == 192 && b == 0 && c == 0) || (a == 198 && (b == 18 || b == 19)) {
                return false;
            }
            if ip.is_loopback() { return peer.is_loopback(); }
            if direct_network(ip.into()) == DirectNetwork::Tailscale {
                return direct_network(peer) == DirectNetwork::Tailscale;
            }
            if ip.is_private() {
                return matches!(peer, IpAddr::V4(peer) if peer.octets()[..3] == [a, b, c]);
            }
            true
        }
        (IpAddr::V6(ip), peer) => {
            if ip.is_loopback() { return peer.is_loopback(); }
            if direct_network(ip.into()) == DirectNetwork::Tailscale {
                return direct_network(peer) == DirectNetwork::Tailscale;
            }
            let segments = ip.segments();
            if segments[0] & 0xfe00 == 0xfc00 {
                return matches!(peer, IpAddr::V6(peer) if peer.segments()[..4] == segments[..4]);
            }
            segments[0] & 0xe000 == 0x2000 && segments[0] != 0x2002
                && !(segments[0] == 0x2001 && (segments[1] == 0 || segments[1] == 0xdb8))
        }
    }
}

fn relay_echo(socket: &mut TcpStream, request: &[u8], deadline: Instant) -> Option<()> {
    socket.set_nodelay(true).ok()?;
    socket.set_write_timeout(Some(deadline.checked_duration_since(Instant::now())?)).ok()?;
    socket.write_all(request).ok()?;
    let mut reply = [0; crate::HEADER_LEN + std::mem::size_of::<u64>()];
    let mut received = 0;
    while received < reply.len() {
        socket.set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?)).ok()?;
        let n = socket.read(&mut reply[received..]).ok()?;
        if n == 0 { return None; }
        received += n;
    }
    (reply == request).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn probe_capability_keeps_legacy_hello_readable() {
        let hello = crate::Hello {
            id: "123456789".into(), name: "viewer".into(), platform: crate::Platform::Android, version: "legacy".into(),
        };
        let bytes = crate::encode_probe_hello(&hello);
        let (kind, payload, length) = crate::take_frame(&bytes).unwrap().unwrap();
        assert_eq!(kind, Kind::Hello);
        assert_eq!(length, bytes.len());
        let legacy: crate::Hello = bincode::deserialize(payload).unwrap();
        assert_eq!(legacy.id, hello.id);
        assert_eq!(legacy.name, hello.name);
        assert_eq!(legacy.platform, hello.platform);
        assert_eq!(legacy.version, hello.version);
        assert!(crate::hello_supports_relay_probe(&legacy, payload));
        assert!(!crate::hello_supports_relay_probe(&legacy, &crate::serialize(&legacy)));
    }

    #[test]
    fn direct_plan_fast_reply_preserves_lan_priority_and_parallel_capability() {
        let mut plan = DirectPlan::new(vec!["203.0.113.1:21118".into()]);
        plan.reply(format!("bad,192.168.0.5:21118,192.168.0.5:21118,{PARALLEL_DIRECT}"));
        let batch = plan.poll_at(Duration::ZERO).unwrap();
        assert_eq!(batch.candidates, ["192.168.0.5:21118", "203.0.113.1:21118", PARALLEL_DIRECT]);
        assert!(batch.finished);
        assert!(!batch.diagnostic.contains("192.168"));
    }

    #[test]
    fn direct_plan_late_reply_survives_slow_public_attempt() {
        let public = "203.0.113.8:21118";
        let mut plan = DirectPlan::new(vec![public.into()]);
        assert!(plan.poll_at(Duration::from_millis(399)).is_none());
        let first = plan.poll_at(Duration::from_millis(400)).unwrap();
        assert_eq!(first.candidates, [public]);
        assert!(!first.finished);
        assert!(plan.poll_at(Duration::from_millis(600)).is_none());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let lan = listener.local_addr().unwrap().to_string();
        plan.reply(format!("{public},{lan}"));
        let retry = plan.poll_at(Duration::from_secs(2)).unwrap();
        assert!(retry.finished);
        assert_eq!(retry.candidates, [lan]);
        let (stream, _) = direct_connections(&retry.candidates).next().unwrap();
        assert_eq!(stream.peer_addr().unwrap(), listener.local_addr().unwrap());
    }

    #[test]
    fn direct_plan_bounds_wait_and_total_candidates() {
        let mut empty = DirectPlan::new(vec![]);
        assert!(empty.poll_at(Duration::from_millis(1599)).is_none());
        let timeout = empty.poll_at(Duration::from_millis(1600)).unwrap();
        assert!(timeout.finished && timeout.candidates.is_empty());
        let mut plan = DirectPlan::new(vec!["203.0.113.1:21118".into()]);
        assert!(!plan.poll_at(Duration::from_millis(500)).unwrap().finished);
        plan.reply((1..=12).map(|n| format!("192.168.1.{n}:21118")).collect::<Vec<_>>().join(","));
        assert_eq!(plan.poll().unwrap().candidates.len(), MAX_DIRECT_CANDIDATES - 1);
    }

    #[test]
    fn parallel_direct_dials_all_candidates_before_authentication() {
        let first = TcpListener::bind("127.0.0.1:0").unwrap();
        let second = TcpListener::bind("127.0.0.1:0").unwrap();
        let candidates = [first.local_addr().unwrap().to_string(), second.local_addr().unwrap().to_string(), PARALLEL_DIRECT.into()];
        let mut connections = direct_connections(&candidates);
        let (winner, _) = connections.next().unwrap();
        // The unselected TCP route can complete while the winner is still open and idle.
        let (other, _) = connections.next().unwrap();
        assert_ne!(winner.peer_addr().unwrap(), other.peer_addr().unwrap());
        assert!(connections.next().is_none());
    }

    #[test]
    fn probes_require_a_matching_relay_echo() {
        let good = TcpListener::bind("127.0.0.1:0").unwrap();
        let bad = TcpListener::bind("127.0.0.1:0").unwrap();
        let candidate = |id: &str, listener: &TcpListener| crate::RelayProbeCandidate {
            id: id.into(), addr: listener.local_addr().unwrap().to_string(),
        };
        let offer = RelayProbeOffer {
            session: 42,
            candidates: vec![candidate("valid", &good), candidate("wrong-echo", &bad)],
        };
        let fake_relay = |listener: TcpListener, valid: bool| {
            std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut frame = [0; crate::HEADER_LEN + std::mem::size_of::<u64>()];
                socket.read_exact(&mut frame).unwrap();
                assert_eq!(frame[4], Kind::RelayProbe as u8);
                if !valid { frame[5] ^= 1; }
                socket.write_all(&frame).unwrap();
            })
        };
        let good = fake_relay(good, true);
        let bad = fake_relay(bad, false);
        let report = probe_relays(offer, "127.0.0.1".parse().unwrap());
        good.join().unwrap();
        bad.join().unwrap();
        assert_eq!(report.session, 42);
        assert_eq!(report.results.len(), 1);
        assert_eq!(report.results[0].id, "valid");
        assert!(report.results[0].rtt_ms >= 1);
    }

    #[test]
    fn public_signaling_cannot_select_internal_probe_targets() {
        let public = "1.1.1.1".parse().unwrap();
        for target in ["127.0.0.1", "::ffff:127.0.0.1", "::1", "169.254.169.254", "192.168.1.10", "fd00::1", "100.64.1.1"] {
            assert!(!relay_probe_allowed(target.parse().unwrap(), public), "{target}");
        }
        assert!(relay_probe_allowed("8.8.8.8".parse().unwrap(), public));
        assert!(relay_probe_allowed("192.168.1.10".parse().unwrap(), "192.168.1.11".parse().unwrap()));
        assert!(!relay_probe_allowed("192.168.2.10".parse().unwrap(), "192.168.1.11".parse().unwrap()));
        assert!(relay_probe_allowed("fd7a:115c:a1e0::1".parse().unwrap(), "100.64.1.1".parse().unwrap()));
    }

    #[test]
    fn manual_and_signal_addresses() {
        for (raw, host, port) in [
            ("qz.example.ts.net:12345", "qz.example.ts.net", 12345),
            ("qz", "qz", 21116), ("100.100.0.1", "100.100.0.1", 21116),
            ("fd7a:115c:a1e0::1", "[fd7a:115c:a1e0::1]", 21116),
            ("[fd7a:115c:a1e0::1]", "[fd7a:115c:a1e0::1]", 21116),
            ("[fd7a:115c:a1e0::1]:21118", "[fd7a:115c:a1e0::1]", 21118),
        ] { assert_eq!(parse(raw, Some(21116)), Some((host.to_owned(), port))); }
        for invalid in ["123456789", "123456789:21118", "node:0", "x:65536", "x:55/path", "u@x:9", "[::1]", "node"] {
            assert!(parse(invalid, None).is_none(), "{invalid}");
        }
        assert!(resolve_direct("localhost:21118").iter().any(|s| s.parse::<SocketAddr>().unwrap().ip().is_loopback()));
    }
}
