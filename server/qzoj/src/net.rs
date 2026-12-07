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
    use super::{endpoint, relay_host};
    use tokio::net::{TcpListener, TcpStream};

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
            let n = self.stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(None);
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
