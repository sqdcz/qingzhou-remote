use std::net::{IpAddr, Ipv6Addr, SocketAddr, ToSocketAddrs};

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

#[cfg(test)]
mod tests {
    use super::*;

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
