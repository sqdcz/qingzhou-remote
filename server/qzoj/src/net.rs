//! 带帧的 TCP 读写。
//!
//! 协议见 `qzoj_proto`：4 字节长度 + 1 字节类型 + 负载。

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use qzoj_proto::{take_frame, Kind, MAX_FRAME_LEN};

/// 环境变量只包含主机部分，协议中的 IPv6 端点需要方括号。
pub(crate) fn endpoint(host: &str, port: u16) -> String {
    use std::net::{Ipv6Addr, SocketAddr};
    let host = host.trim();
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    match bare.parse::<Ipv6Addr>() {
        Ok(ip) => SocketAddr::new(ip.into(), port).to_string(),
        Err(_) => format!("{host}:{port}"),
    }
}

pub(crate) fn bind_error(service: &str, addr: &str, port: u16, port_var: &str, error: &std::io::Error) -> String {
    let detail = if cfg!(windows) {
        match error.raw_os_error() {
            Some(10013) => "（WSAEACCES：可能是 Windows 排除或保留了此端口、其他程序独占了此端口，或本机安全策略拒绝绑定）",
            Some(10048) => "（WSAEADDRINUSE：绑定地址或端口已被占用）",
            _ => "",
        }
    } else {
        ""
    };
    let mut message = format!("{service} TCP {addr} 绑定失败：{error}{detail}");
    if !detail.is_empty() {
        message.push_str(&format!("。查看占用：Get-NetTCPConnection -LocalPort {port}"));
        if error.raw_os_error() == Some(10013) {
            message.push_str("。查看 TCP 排除范围：netsh interface ipv4 show excludedportrange protocol=tcp；IPv6 使用 ipv6");
        }
    }
    message.push_str(&format!("。如需更换监听端口，请设置 {port_var}"));
    message
}

/// 根据已接收信令连接的本地目的 IP 选择通告。反向代理入口沿用公网配置。
pub(crate) fn relay_host<'a>(local: std::net::IpAddr, public: &'a str, tailnet: Option<&'a str>) -> &'a str {
    use std::net::IpAddr;
    let local = local.to_canonical();
    let tailscale_ip = match local {
        IpAddr::V4(v4) => u32::from(v4) >> 22 == u32::from_be_bytes([100, 64, 0, 0]) >> 22,
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    };
    if tailscale_ip { tailnet.unwrap_or(public) } else { public }
}

#[cfg(test)]
mod endpoint_tests {
    use super::{bind_error, endpoint, relay_host};
    use tokio::net::{TcpListener, TcpStream};

    #[test]
    fn bind_error_preserves_endpoint_and_names_port_override() {
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "test error");
        let message = bind_error("中继端口", "[::]:32117", 32117, "QZOJ_RELAY_PORT", &error);
        assert!(message.contains("中继端口 TCP [::]:32117"));
        assert!(message.contains("test error"));
        assert!(message.contains("QZOJ_RELAY_PORT"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_bind_error_distinguishes_denial_and_port_in_use() {
        let diagnostic = |code| {
            let error = std::io::Error::from_raw_os_error(code);
            bind_error("信令端口", "0.0.0.0:21116", 21116, "QZOJ_SIGNAL_PORT", &error)
        };
        let denied = diagnostic(10013);
        assert!(denied.contains("WSAEACCES"));
        assert!(denied.contains("10013"));
        assert!(denied.contains("Get-NetTCPConnection -LocalPort 21116"));
        assert!(denied.contains("netsh interface ipv4 show excludedportrange protocol=tcp"));
        let in_use = diagnostic(10048);
        assert!(in_use.contains("WSAEADDRINUSE"));
        assert!(in_use.contains("10048"));
        assert!(in_use.contains("Get-NetTCPConnection -LocalPort 21116"));
        assert!(!in_use.contains("excludedportrange"));
    }

    #[test]
    fn endpoint_formats_all_supported_hosts() {
        for (host, expected) in [
            ("100.101.102.103", "100.101.102.103:21117"),
            ("qz", "qz:21117"),
            ("qz.example.ts.net", "qz.example.ts.net:21117"),
            ("fd7a:115c:a1e0::42", "[fd7a:115c:a1e0::42]:21117"),
            ("[fd7a:115c:a1e0::42]", "[fd7a:115c:a1e0::42]:21117"),
            ("203.0.113.42", "203.0.113.42:21117"),
        ] {
            assert_eq!(endpoint(host, 21117), expected);
        }
    }

    #[test]
    fn relay_uses_each_participants_signal_destination() {
        for (addr, expected) in [
            ("100.63.255.255", "public"), ("100.64.0.0", "tail"),
            ("100.127.255.255", "tail"), ("100.128.0.0", "public"),
            ("::ffff:100.100.1.2", "tail"), ("fd7a:115c:a1e0::1", "tail"),
            ("fd7a:115c:a1e1::1", "public"), ("203.0.113.42", "public"),
        ] {
            let ip = addr.parse().unwrap();
            assert_eq!(relay_host(ip, "public", Some("tail")), expected);
            assert_eq!(relay_host(ip, "public", None), "public");
        }
    }

    #[tokio::test]
    async fn socket_handoff_keeps_the_frame_after_a_coalesced_handshake() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use qzoj_proto::{encode, Kind};
        for (hello, follow) in [(Kind::Hello, Kind::Connect), (Kind::RelayAuth, Kind::Auth)] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut sender = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let (socket, _) = listener.accept().await.unwrap();
            let next = encode(follow, b"next");
            sender.write_all(&[encode(hello, b"hello"), next.clone()].concat()).await.unwrap();
            sender.shutdown().await.unwrap();
            let mut framed = super::Framed::new(socket);
            assert_eq!(framed.read().await.unwrap(), Some((hello, b"hello".to_vec())));
            let mut rest = Vec::new();
            framed.into_stream().read_to_end(&mut rest).await.unwrap();
            assert_eq!(rest, next);
        }
    }

    #[tokio::test]
    async fn loopback_bind_and_connect_with_ephemeral_ports() {
        for host in ["127.0.0.1", "::1", "[::1]", "localhost"] {
            let listener = TcpListener::bind(endpoint(host, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let stream = TcpStream::connect(endpoint(host, port)).await.unwrap();
            assert_eq!(stream.peer_addr().unwrap(), listener.local_addr().unwrap());
        }
    }
}

pub struct Framed {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl Framed {
    pub fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            buf: Vec::with_capacity(8 * 1024),
        }
    }

    /// 读一帧。返回 `None` 表示对端正常关闭。
    pub async fn read(&mut self) -> Result<Option<(Kind, Vec<u8>)>, String> {
        self.read_limited(MAX_FRAME_LEN).await
    }

    pub(crate) async fn read_limited(&mut self, max_frame_len: usize) -> Result<Option<(Kind, Vec<u8>)>, String> {
        loop {
            // 先尝试从已有缓冲里切一帧
            if let Some((kind, payload, used)) = take_frame(&self.buf)? {
                let payload = payload.to_vec();
                self.buf.drain(..used);
                return Ok(Some((kind, payload)));
            }

            if self.buf.len() > MAX_FRAME_LEN + 8 {
                return Err("缓冲超限，可能是畸形数据".into());
            }

            let mut chunk = [0u8; 16 * 1024];
            // After the handshake the socket moves to another reader (or the raw relay).
            // Leave the following frame on the socket even when both arrived in one write.
            let remaining = if self.buf.len() < 4 {
                4 - self.buf.len()
            } else {
                let length = u32::from_be_bytes(self.buf[..4].try_into().unwrap()) as usize;
                if !(1..=max_frame_len).contains(&length) { return Err("帧长度无效".into()); }
                4 + length - self.buf.len()
            };
            let limit = chunk.len().min(remaining);
            let n = self.stream.read(&mut chunk[..limit]).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return if self.buf.is_empty() { Ok(None) } else { Err("握手帧提前结束".into()) };
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    pub async fn write(&mut self, kind: Kind, payload: &[u8]) -> Result<(), String> {
        let bytes = qzoj_proto::encode(kind, payload);
        self.stream.write_all(&bytes).await.map_err(|e| e.to_string())
    }

    /// 取出底层 TcpStream（中继配对后要直接接管字节流）
    pub fn into_stream(self) -> TcpStream {
        self.stream
    }

    pub fn into_parts(self) -> (tokio::net::tcp::OwnedReadHalf, tokio::net::tcp::OwnedWriteHalf, Vec<u8>) {
        let (r, w) = self.stream.into_split();
        (r, w, self.buf)
    }
}
