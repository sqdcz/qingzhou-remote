//! GameStream /serverinfo only identifies a candidate. Moonlight verifies its paired TLS certificate.
use crate::{
    endpoint::{self, DirectNetwork},
    sunshine_stream::HTTP_PORT,
};
use std::{
    collections::VecDeque,
    io::Read,
    net::IpAddr,
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};
use xml::reader::{EventReader, XmlEvent};

pub const BRIDGE: &str = "127.0.0.1:47989";
const TIMEOUT: Duration = Duration::from_millis(1400);
const BRIDGE_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_XML: usize = 64 * 1024;

fn identity(xml: &[u8]) -> Result<String, String> {
    let mut depth = 0;
    let mut root_ok = false;
    let mut in_id = false;
    let mut unique = None;
    for event in EventReader::new(xml) {
        match event.map_err(|_| "Sunshine 的 XML 响应无效")? {
            XmlEvent::StartElement {
                name, attributes, ..
            } => {
                if in_id {
                    return Err("Sunshine 主机标识无效".into());
                }
                depth += 1;
                if depth == 1 {
                    root_ok = name.local_name == "root"
                        && attributes
                            .iter()
                            .any(|a| a.name.local_name == "status_code" && a.value == "200");
                } else if depth == 2 && name.local_name == "uniqueid" {
                    if unique.is_some() {
                        return Err("Sunshine 主机标识重复".into());
                    }
                    unique = Some(String::new());
                    in_id = true;
                }
            }
            XmlEvent::Characters(s) | XmlEvent::CData(s) if in_id => {
                unique.as_mut().unwrap().push_str(&s)
            }
            XmlEvent::EndElement { .. } => {
                if depth == 2 {
                    in_id = false;
                }
                depth -= 1;
            }
            _ => (),
        }
    }
    unique
        .filter(|id| {
            root_ok
                && !id.is_empty()
                && id.len() <= 128
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .ok_or_else(|| "Sunshine 未返回成功状态和有效的主机标识".into())
}

#[derive(Debug)]
pub enum ProbeError {
    Transport(&'static str),
    Response(String),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(message) => f.write_str(message),
            Self::Response(message) => f.write_str(message),
        }
    }
}

pub fn probe(host: &str) -> Result<String, String> {
    let timeout = if host == BRIDGE {
        BRIDGE_TIMEOUT
    } else {
        TIMEOUT
    };
    probe_endpoint(host, timeout)
        .map(|(id, _)| id)
        .map_err(|e| e.to_string())
}

pub fn probe_local(port: u16) -> Result<String, ProbeError> {
    probe_endpoint(&format!("127.0.0.1:{port}"), TIMEOUT).map(|(id, _)| id)
}

pub fn probe_bridge() -> Result<String, ProbeError> {
    probe_endpoint(BRIDGE, BRIDGE_TIMEOUT).map(|(id, _)| id)
}

fn probe_endpoint(host: &str, timeout: Duration) -> Result<(String, DirectNetwork), ProbeError> {
    let (name, port) = endpoint::parse(host, Some(HTTP_PORT))
        .ok_or_else(|| ProbeError::Response("Sunshine 主机地址无效".into()))?;
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(timeout)
        .build();
    let response = agent
        .get(&format!("http://{name}:{port}/serverinfo"))
        .set("Connection", "close")
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(status, _) => {
                ProbeError::Response(format!("Sunshine 返回 HTTP {status}"))
            }
            ureq::Error::Transport(_) => ProbeError::Transport("无法读取 Sunshine 主机信息"),
        })?;
    if response.status() != 200 {
        return Err(ProbeError::Response(format!(
            "Sunshine 返回 HTTP {}",
            response.status()
        )));
    }
    let network = endpoint::direct_network(response.remote_addr().ip());
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take((MAX_XML + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ProbeError::Transport("Sunshine 响应不完整"))?;
    if bytes.len() > MAX_XML {
        return Err(ProbeError::Response("Sunshine 响应过大".into()));
    }
    let id = identity(&bytes).map_err(ProbeError::Response)?;
    Ok((id, network))
}

fn lan(host: &str) -> bool {
    endpoint::parse(host, Some(HTTP_PORT)).is_some_and(|(name, _)| {
        let addr = name.trim_matches(['[', ']']);
        addr.parse::<IpAddr>()
            .map(|ip| endpoint::direct_network(ip) == DirectNetwork::Lan)
            .unwrap_or_else(|_| {
                !addr.contains('.') || addr.to_ascii_lowercase().ends_with(".local")
            })
    })
}

pub fn locked(mode: &str) -> bool {
    !matches!(mode, "automatic" | "ordered" | "locked_signal")
}

/// A direct result is eligible only after the user has bound the expected host ID.
/// None asks the caller to open its authenticated, permission-checked session bridge.
pub fn direct(hosts: &[String], mode: &str, expected: &str) -> Option<String> {
    if locked(mode) || expected.is_empty() {
        return None;
    }
    let ordered = mode == "ordered";
    let deadline = Instant::now() + TIMEOUT * 3;
    let mut targets: Vec<_> = hosts
        .iter()
        .take(16)
        .filter(|s| endpoint::parse(s, Some(HTTP_PORT)).is_some())
        .cloned()
        .collect();
    if !ordered {
        // Repeated aliases of one stalled endpoint must not monopolize
        // the probe pool. Keep the original spelling of the first match.
        let mut seen = std::collections::HashSet::new();
        targets.retain(|host| {
            endpoint::parse(host, Some(HTTP_PORT))
                .is_some_and(|(name, port)| seen.insert((name.to_ascii_lowercase(), port)))
        });
        targets.sort_by_key(|host| !lan(host));
    }
    let lan_candidates = targets.iter().take_while(|host| lan(host)).count();
    let mut finished = vec![false; targets.len()];
    let queue = Arc::new(Mutex::new(
        targets.into_iter().enumerate().collect::<VecDeque<_>>(),
    ));
    let (send, receive) = mpsc::channel();
    // Sixteen candidates fit in two timeout windows, with one window of slack.
    for _ in 0..8.min(finished.len()) {
        let queue = queue.clone();
        let send = send.clone();
        let expected = expected.to_owned();
        let _ = std::thread::Builder::new().spawn(move || loop {
            let Some((index, host)) = queue.lock().unwrap().pop_front() else {
                break;
            };
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let matched = probe_endpoint(&host, remaining.min(TIMEOUT))
                .ok()
                .filter(|(id, _)| id.eq_ignore_ascii_case(&expected))
                .map(|(_, network)| (host, network));
            if Instant::now() >= deadline {
                break;
            }
            // All earlier indices are already in flight. Only pending LAN probes
            // can improve a non-LAN result in automatic mode.
            if let Some((_, network)) = &matched {
                let mut pending = queue.lock().unwrap();
                if ordered || *network == DirectNetwork::Lan {
                    pending.clear();
                } else {
                    pending.retain(|(i, _)| *i < lan_candidates);
                }
            }
            if send.send((index, matched)).is_err() {
                break;
            }
        });
    }
    drop(send);
    let mut best: Option<(usize, String)> = None;
    while let Ok((index, result)) =
        receive.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        finished[index] = true;
        if let Some((host, network)) = result {
            if !ordered && network == DirectNetwork::Lan {
                return Some(host);
            }
            if best
                .as_ref()
                .map_or(true, |(prior, _)| ordered && index < *prior)
            {
                best = Some((index, host));
            }
        }
        if best.as_ref().is_some_and(|(index, _)| {
            let wait_for = if ordered { *index } else { lan_candidates };
            finished[..wait_for].iter().all(|done| *done)
        }) {
            break;
        }
    }
    best.map(|(_, host)| host)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_success_and_unique_direct_child() {
        assert_eq!(identity(br#"<root status_code="200"><hostname>PC</hostname><uniqueid>a-b</uniqueid></root>"#).unwrap(), "a-b");
        for body in [
            r#"<root status_code="401"><uniqueid>a</uniqueid></root>"#,
            r#"<root status_code="200"><wrap><uniqueid>a</uniqueid></wrap></root>"#,
            r#"<root status_code="200"><uniqueid>a</uniqueid><uniqueid>b</uniqueid></root>"#,
        ] {
            assert!(identity(body.as_bytes()).is_err());
        }
    }
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };
    fn serve(id: &'static str, delay: Duration) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = listener.local_addr().unwrap().to_string();
        (
            target,
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = BufReader::new(&stream);
                let mut line = String::new();
                request.read_line(&mut line).unwrap();
                assert_eq!(line.trim(), "GET /serverinfo HTTP/1.1");
                loop {
                    line.clear();
                    request.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                }
                std::thread::sleep(delay);
                let body = format!(r#"<root status_code="200"><uniqueid>{id}</uniqueid></root>"#);
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }),
        )
    }
    #[test]
    fn duplicate_stalls_do_not_occupy_all_probe_workers() {
        let stalled = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut hosts = vec![stalled.local_addr().unwrap().to_string(); 8];
        let (ready, server) = serve("bound-id", Duration::ZERO);
        hosts.push(ready.clone());
        let start = Instant::now();
        assert_eq!(direct(&hosts, "automatic", "bound-id"), Some(ready));
        let elapsed = start.elapsed();
        server.join().unwrap();
        eprintln!("automatic, eight duplicate stalls: {elapsed:?}");
        assert!(elapsed < TIMEOUT);
    }

    #[test]
    fn automatic_reaches_last_candidate_after_stalled_probes() {
        let stalled: Vec<_> = (0..15)
            .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
            .collect();
        let mut hosts: Vec<_> = stalled
            .iter()
            .map(|s| s.local_addr().unwrap().to_string())
            .collect();
        let (last, server) = serve("bound-id", Duration::from_millis(80));
        hosts.push(last.clone());
        assert_eq!(direct(&hosts, "automatic", "bound-id"), Some(last));
        server.join().unwrap();
    }
    #[test]
    fn ordered_waits_for_earlier_match_while_automatic_races() {
        for mode in ["ordered", "automatic", "locked_signal"] {
            let (first, slow) = serve("bound-id", Duration::from_millis(200));
            let (second, fast) = serve("BOUND-ID", Duration::ZERO);
            let hosts = [first, second];
            let winner = if mode == "ordered" { 0 } else { 1 };
            assert_eq!(
                direct(&hosts, mode, "bound-id"),
                Some(hosts[winner].clone())
            );
            slow.join().unwrap();
            fast.join().unwrap();
        }
    }
    #[test]
    fn matching_serverinfo_selects_only_the_bound_host() {
        let (wrong, wrong_server) = serve("different-id", Duration::ZERO);
        let (right, right_server) = serve("bound-id", Duration::ZERO);
        assert_eq!(
            direct(&[wrong, right.clone()], "ordered", "BOUND-ID"),
            Some(right)
        );
        wrong_server.join().unwrap();
        right_server.join().unwrap();
    }
    #[test]
    fn stalled_serverinfo_times_out() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = listener.local_addr().unwrap().to_string();
        // The listening socket completes the TCP handshake but never returns an HTTP response.
        let start = Instant::now();
        assert!(probe(&target).is_err());
        assert!(start.elapsed() < TIMEOUT + Duration::from_secs(3));
    }
    #[test]
    fn fallback_preserves_locks_and_binding() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let hosts = [listener.local_addr().unwrap().to_string()];
        assert!(!locked("locked_signal"));
        for mode in ["forced_relay", "unknown"] {
            assert!(direct(&hosts, mode, "abc").is_none());
        }
        assert!(direct(&hosts, "automatic", "").is_none());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn mismatched_identity_falls_back() {
        let (wrong, server) = serve("other-id", Duration::ZERO);
        assert_eq!(direct(&[wrong], "automatic", "bound-id"), None);
        server.join().unwrap();
    }
}
