//! 桥接浏览器 WebSocket 与本机信令或中继协议。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use bincode::Options;
use qzoj_proto::{Kind, RelayAuthAck, RelayAuthReq, SessionId};
use rusqlite::OptionalExtension;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedReadHalf;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::db::{self, Db};

const OP_CONT: u8 = 0x0;
const OP_TEXT: u8 = 0x1;
const OP_BINARY: u8 = 0x2;
const OP_CLOSE: u8 = 0x8;
const OP_PING: u8 = 0x9;
const OP_PONG: u8 = 0xA;

const MAX_WS_MSG: usize = qzoj_proto::MAX_FRAME_LEN + 4;
const MAX_RELAY_AUTH: usize = 64;
const RELAY_AUTH_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const RELAY_ACCEPT_WINDOW: Duration = Duration::from_secs(120);

/// 计算 Sec-WebSocket-Accept 需要的 SHA-1。
/// 只用于握手，不承担任何安全职责，所以自己写 80 行比引一个 crate 划算。
mod sha1 {
    pub fn digest(data: &[u8]) -> [u8; 20] {
        let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
        let ml = (data.len() as u64) * 8;
        let mut msg = data.to_vec();
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&ml.to_be_bytes());

        for chunk in msg.chunks(64) {
            let mut w = [0u32; 80];
            for i in 0..16 {
                w[i] = u32::from_be_bytes([
                    chunk[i * 4],
                    chunk[i * 4 + 1],
                    chunk[i * 4 + 2],
                    chunk[i * 4 + 3],
                ]);
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
            for i in 0..80 {
                let (f, k) = match i {
                    0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                    20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                    _ => (b ^ c ^ d, 0xCA62C1D6),
                };
                let tmp = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(w[i]);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = tmp;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }

        let mut out = [0u8; 20];
        for (i, v) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

/// 握手响应里要回的 `Sec-WebSocket-Accept`
pub fn accept_key(client_key: &str) -> String {
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let joined = format!("{client_key}{GUID}");
    base64(&sha1::digest(joined.as_bytes()))
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HandshakeError {
    Invalid,
    Origin,
}

pub(crate) fn handshake_key(
    head: &str,
    require_same_origin: bool,
    local_proxy: bool,
) -> Result<&str, HandshakeError> {
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split_whitespace();
    if request.next() != Some("GET")
        || request.next().is_none()
        || request.next() != Some("HTTP/1.1")
        || request.next().is_some()
    {
        return Err(HandshakeError::Invalid);
    }

    let mut headers = HashMap::new();
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(HandshakeError::Invalid)?;
        let name = name.to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "connection"
                | "host"
                | "origin"
                | "upgrade"
                | "sec-websocket-key"
                | "sec-websocket-version"
                | "x-forwarded-proto"
        ) && headers.insert(name, value.trim()).is_some()
        {
            return Err(HandshakeError::Invalid);
        }
    }
    let key = *headers
        .get("sec-websocket-key")
        .ok_or(HandshakeError::Invalid)?;
    let host = *headers.get("host").ok_or(HandshakeError::Invalid)?;
    if !headers.get("connection").is_some_and(|value| {
        value
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    }) || !headers
        .get("upgrade")
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
        || headers.get("sec-websocket-version") != Some(&"13")
        || !valid_key(key)
        || !valid_authority(host)
    {
        return Err(HandshakeError::Invalid);
    }

    if require_same_origin {
        // The HTTP listener can sit behind a local TLS terminator which preserves Host.
        let scheme = if local_proxy && headers.get("x-forwarded-proto") == Some(&"https") {
            "https"
        } else {
            "http"
        };
        let origin = headers.get("origin").ok_or(HandshakeError::Origin)?;
        let (origin_scheme, authority) = origin.split_once("://").ok_or(HandshakeError::Origin)?;
        let default_port = if scheme == "https" { ":443" } else { ":80" };
        if origin_scheme != scheme
            || !valid_authority(authority)
            || !host
                .strip_suffix(default_port)
                .unwrap_or(host)
                .eq_ignore_ascii_case(authority.strip_suffix(default_port).unwrap_or(authority))
        {
            return Err(HandshakeError::Origin);
        }
    }
    Ok(key)
}

fn valid_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() == 24
        && &bytes[22..] == b"=="
        && matches!(bytes[21], b'A' | b'Q' | b'g' | b'w')
        && bytes[..21]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(b))
}

fn valid_authority(authority: &str) -> bool {
    !authority.is_empty()
        && authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
}

pub(crate) async fn upgrade(sock: &mut TcpStream, key: &str) -> Result<(), String> {
    let accept = accept_key(key);
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    sock.write_all(response.as_bytes())
        .await
        .map_err(|e| e.to_string())
}

struct WsReader {
    stream: OwnedReadHalf,
    buf: Vec<u8>,
    fragmented: Option<(u8, Vec<u8>)>,
}

impl WsReader {
    async fn fill(&mut self, len: usize) -> Result<bool, String> {
        let mut chunk = [0; 32 * 1024];
        while self.buf.len() < len {
            let n = self
                .stream
                .read(&mut chunk)
                .await
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(false);
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
        Ok(true)
    }

    async fn read_msg(&mut self, limit: usize) -> Result<Option<(u8, Vec<u8>)>, String> {
        loop {
            if !self.fill(2).await? {
                return Ok(None);
            }
            let first = self.buf[0];
            let fin = first & 0x80 != 0;
            let opcode = first & 0x0f;
            let length_code = self.buf[1] & 0x7f;
            let control = matches!(opcode, OP_CLOSE | OP_PING | OP_PONG);
            if first & 0x70 != 0
                || self.buf[1] & 0x80 == 0
                || (control && (!fin || length_code > 125))
            {
                return Err("非法 WebSocket 帧头".into());
            }

            let head_len = match length_code {
                126 => 4,
                127 => 10,
                _ => 2,
            };
            if !self.fill(head_len).await? {
                return Ok(None);
            }
            let len = match length_code {
                126 => u64::from(u16::from_be_bytes(self.buf[2..4].try_into().unwrap())),
                127 => u64::from_be_bytes(self.buf[2..10].try_into().unwrap()),
                n => u64::from(n),
            };
            let accumulated = self.fragmented.as_ref().map_or(0, |(_, data)| data.len());
            if !control && len > limit.saturating_sub(accumulated) as u64 {
                return Err("WebSocket 消息过大".into());
            }
            if (length_code == 126 && len < 126) || (length_code == 127 && len <= 65535) {
                return Err("非法 WebSocket 帧长度".into());
            }
            let start = head_len + 4;
            let end = start + len as usize;
            if !self.fill(end).await? {
                return Ok(None);
            }
            let mask: [u8; 4] = self.buf[head_len..start].try_into().unwrap();
            let payload: Vec<u8> = self.buf[start..end]
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ mask[i % 4])
                .collect();
            self.buf.drain(..end);

            match opcode {
                OP_CLOSE if payload.len() == 1 => return Err("非法 WebSocket 关闭帧".into()),
                OP_CLOSE | OP_PING | OP_PONG => return Ok(Some((opcode, payload))),
                OP_CONT => {
                    let Some((_, data)) = self.fragmented.as_mut() else {
                        return Err("收到孤立的续帧".into());
                    };
                    data.extend_from_slice(&payload);
                    if fin {
                        return Ok(self.fragmented.take());
                    }
                }
                OP_TEXT | OP_BINARY if self.fragmented.is_none() => {
                    if fin {
                        return Ok(Some((opcode, payload)));
                    }
                    self.fragmented = Some((opcode, payload));
                }
                _ => return Err("非法 WebSocket 操作码".into()),
            }
        }
    }
}

/// 写一个 WebSocket 帧。服务端 → 浏览器**不加掩码**（RFC 6455 规定）。
pub async fn write_frame<W>(stream: &mut W, op: u8, payload: &[u8]) -> Result<(), String>
where
    W: AsyncWriteExt + Unpin,
{
    let mut head = Vec::with_capacity(10);
    head.push(0x80 | op); // FIN + opcode
    let n = payload.len();
    if n < 126 {
        head.push(n as u8);
    } else if n <= 0xFFFF {
        head.push(126);
        head.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        head.push(127);
        head.extend_from_slice(&(n as u64).to_be_bytes());
    }
    stream.write_all(&head).await.map_err(|e| e.to_string())?;
    stream.write_all(payload).await.map_err(|e| e.to_string())
}

pub(crate) async fn signal_bridge(
    ws: TcpStream,
    leftover: Vec<u8>,
    backend: SocketAddr,
) -> Result<(), String> {
    ws.set_nodelay(true).ok();
    let (stream, mut writer) = ws.into_split();
    let mut reader = WsReader { stream, buf: leftover, fragmented: None };
    let hello = timeout(RELAY_AUTH_TIMEOUT, read_web_hello(&mut reader, &mut writer))
        .await.map_err(|_| "网页信令注册超时".to_string())??;
    let Some(hello) = hello else { return Ok(()) };
    let mut tcp = connect_backend(backend).await?;
    tcp.write_all(&qzoj_proto::encode_msg(Kind::Hello, &hello)).await.map_err(|e| e.to_string())?;
    transport(reader, writer, tcp, true).await

}

async fn read_web_hello<W: AsyncWriteExt + Unpin>(reader: &mut WsReader, writer: &mut W)
    -> Result<Option<qzoj_proto::Hello>, String>
{
    const LIMIT: usize = 4096;
    let mut bytes = Vec::new();
    while let Some((op, data)) = reader.read_msg(LIMIT).await? {
        match op {
            OP_BINARY => {
                if bytes.len() + data.len() > LIMIT { return Err("网页注册帧过大".into()); }
                bytes.extend_from_slice(&data);
                if let Some((kind, payload, used)) = qzoj_proto::take_frame(&bytes)? {
                    if kind != Kind::Hello || used != bytes.len() { return Err("首条必须是单独的网页注册帧".into()); }
                    let mut hello: qzoj_proto::Hello = bincode::DefaultOptions::new()
                        .with_fixint_encoding().with_limit(LIMIT as u64)
                        .deserialize(payload).map_err(|e| e.to_string())?;
                    hello.platform = qzoj_proto::Platform::Web;
                    return Ok(Some(hello));
                }
            }
            OP_PING => write_frame(writer, OP_PONG, &data).await?,
            OP_PONG => {},
            OP_CLOSE => { write_frame(writer, OP_CLOSE, &data).await?; return Ok(None); },
            _ => return Err("网页注册需要二进制帧".into()),
        }
    }
    Ok(None)
}

pub(crate) async fn relay_bridge(
    ws: TcpStream,
    leftover: Vec<u8>,
    backend: SocketAddr,
    secret: &str,
    db: &Db,
) -> Result<(), String> {
    ws.set_nodelay(true).ok();
    let (stream, mut writer) = ws.into_split();
    let mut reader = WsReader {
        stream,
        buf: leftover,
        fragmented: None,
    };
    let auth = timeout(
        RELAY_AUTH_TIMEOUT,
        read_relay_auth(&mut reader, &mut writer),
    )
    .await;
    let (req, packet) = match auth {
        Ok(Ok(Some(auth))) => auth,
        Ok(Ok(None)) => return Ok(()),
        _ => return write_frame(&mut writer, OP_CLOSE, &1008u16.to_be_bytes()).await,
    };
    if !valid_relay_token(secret, &req) || !accepted_session(db, req.session).await? {
        let denied = RelayAuthAck {
            ok: false,
            reason: "中继授权无效或已过期".into(),
            waiting: false,
        };
        write_frame(
            &mut writer,
            OP_BINARY,
            &qzoj_proto::encode_msg(Kind::RelayAuth, &denied),
        )
        .await?;
        return write_frame(&mut writer, OP_CLOSE, &1008u16.to_be_bytes()).await;
    }

    // Connect only after checking the role, session and token. The native relay still
    // validates the same frame and handles rendezvous, metering and the pairing timeout.
    let mut tcp = connect_backend(backend).await?;
    tcp.write_all(&packet).await.map_err(|e| e.to_string())?;
    transport(reader, writer, tcp, true).await
}

async fn read_relay_auth<W: AsyncWriteExt + Unpin>(
    reader: &mut WsReader,
    writer: &mut W,
) -> Result<Option<(RelayAuthReq, Vec<u8>)>, String> {
    let mut packet = Vec::with_capacity(MAX_RELAY_AUTH);
    loop {
        let Some((op, data)) = reader.read_msg(MAX_RELAY_AUTH).await? else {
            return Ok(None);
        };
        match op {
            OP_BINARY => {
                if packet.len() + data.len() > MAX_RELAY_AUTH {
                    return Err("中继授权帧过大".into());
                }
                packet.extend_from_slice(&data);
                if let Some(req) = parse_relay_auth(&packet)? {
                    return Ok(Some((req, packet)));
                }
            }
            OP_PING => write_frame(writer, OP_PONG, &data).await?,
            OP_PONG => {}
            OP_CLOSE => {
                write_frame(writer, OP_CLOSE, &data).await?;
                return Ok(None);
            }
            _ => return Err("中继授权需要二进制帧".into()),
        }
    }
}

fn parse_relay_auth(packet: &[u8]) -> Result<Option<RelayAuthReq>, String> {
    if packet.len() >= 4
        && u32::from_be_bytes(packet[..4].try_into().unwrap()) as usize > MAX_RELAY_AUTH - 4
    {
        return Err("中继授权帧过大".into());
    }
    let Some((kind, payload, used)) = qzoj_proto::take_frame(packet)? else {
        return Ok(None);
    };
    if kind != Kind::RelayAuth || used != packet.len() {
        return Err("首个消息必须是单条 RelayAuth".into());
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_RELAY_AUTH as u64)
        .deserialize(payload)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn valid_relay_token(secret: &str, req: &RelayAuthReq) -> bool {
    let token = crate::make_relay_token(secret, req.session);
    req.token.len() == token.len()
        && req
            .token
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |difference, (a, b)| difference | (a ^ b))
            == 0
}

async fn accepted_session(db: &Db, session: SessionId) -> Result<bool, String> {
    let db = db.clone();
    tokio::task::spawn_blocking(move || {
        let now = db::now();
        let conn = db.lock().map_err(|e| e.to_string())?;
        let recent: Option<bool> = conn
            .query_row(
                "SELECT ended_at IS NULL AND started_at BETWEEN ?2 AND ?3
             FROM sessions WHERE sid=?1 ORDER BY id DESC LIMIT 1",
                rusqlite::params![
                    session as i64,
                    now - RELAY_ACCEPT_WINDOW.as_secs() as i64,
                    now
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(recent.unwrap_or(false))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn connect_backend(backend: SocketAddr) -> Result<TcpStream, String> {
    let stream = timeout(
        RELAY_AUTH_TIMEOUT,
        TcpStream::connect(backend),
    )
    .await
    .map_err(|_| "本机协议服务连接超时".to_string())?
    .map_err(|e| format!("本机协议服务 {backend} 连接失败：{e}"))?;
    stream.set_nodelay(true).ok();
    Ok(stream)
}

async fn transport(
    mut reader: WsReader,
    writer: tokio::net::tcp::OwnedWriteHalf,
    tcp: TcpStream,
    binary_only: bool,
) -> Result<(), String> {
    let writer = Mutex::new(writer);
    let (mut tcp_r, mut tcp_w) = tcp.into_split();
    let up = async {
        while let Some((op, data)) = reader.read_msg(MAX_WS_MSG).await? {
            match op {
                OP_BINARY | OP_TEXT if op == OP_BINARY || !binary_only => {
                    tcp_w.write_all(&data).await.map_err(|e| e.to_string())?;
                }
                OP_PING => write_frame(&mut *writer.lock().await, OP_PONG, &data).await?,
                OP_CLOSE => return write_frame(&mut *writer.lock().await, OP_CLOSE, &data).await,
                OP_PONG => {}
                _ => return Err("中继仅支持二进制消息".into()),
            }
        }
        Ok(())
    };
    let down = async {
        let mut buf = vec![0; 32 * 1024];
        loop {
            let n = tcp_r.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return write_frame(&mut *writer.lock().await, OP_CLOSE, &[]).await;
            }
            write_frame(&mut *writer.lock().await, OP_BINARY, &buf[..n]).await?;
        }
    };
    tokio::select! {
        result = up => result,
        result = down => result,
    }
}

#[cfg(test)]
#[path = "ws_tests.rs"]
mod tests;
