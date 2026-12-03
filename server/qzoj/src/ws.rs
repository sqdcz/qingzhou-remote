//! WebSocket 桥接：让浏览器也能当客户端。
//!
//! ## 为什么要桥接而不是让浏览器直连信令
//!
//! 信令是裸 TCP + 自定义帧头，浏览器只能开 WebSocket（或 WebTransport），
//! 拿不到裸 socket。所以在管理接口的同一个端口上挂一个 `/ws` 路径，
//! 由服务端做一次转发：
//!
//! ```text
//!   浏览器 ──WebSocket 二进制帧──> 本模块 ──TCP 帧──> 信令（本机）
//! ```
//!
//! 每个 WebSocket 连接配一个到 `127.0.0.1:信令端口` 的 TCP 连接，
//! 两个方向各一个拷贝任务。
//!
//! ## 为什么自己写 WebSocket
//!
//! 只用到一个子集：二进制帧、无扩展、无压缩、服务端不做分段。
//! 引 `tokio-tungstenite` 会带进 http/rand/utf8 一堆依赖，
//! 编译时间翻倍，而这里总共不到 200 行。

use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::log;

/// WebSocket 帧的操作码
const OP_CONT: u8 = 0x0;
const OP_TEXT: u8 = 0x1;
const OP_BINARY: u8 = 0x2;
const OP_CLOSE: u8 = 0x8;
const OP_PING: u8 = 0x9;
const OP_PONG: u8 = 0xA;

/// 单条 WebSocket 消息上限。视频帧 1080p 高质量约 300 KB，
/// 留 8 MB 足够，也挡住恶意大包
const MAX_WS_MSG: usize = 8 * 1024 * 1024;

static BRIDGE_ID: AtomicU64 = AtomicU64::new(1);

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
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// 解析收到的 HTTP 握手请求头，取出 `Sec-WebSocket-Key`
pub fn find_key(head: &str) -> Option<String> {
    for line in head.lines() {
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("sec-websocket-key") {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

/// 从 TCP 流里读一个 WebSocket 帧（处理掩码、分片、控制帧）
struct WsReader<'a> {
    stream: &'a mut tokio::net::tcp::OwnedReadHalf,
    buf: Vec<u8>,
}

impl<'a> WsReader<'a> {
    async fn fill(&mut self) -> Result<bool, String> {
        let mut tmp = [0u8; 32 * 1024];
        let n = self.stream.read(&mut tmp).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(false);
        }
        self.buf.extend_from_slice(&tmp[..n]);
        Ok(true)
    }

    /// 读一条**完整消息**（自动拼接分片）。
    /// 返回 `(opcode, payload)`；`None` 表示对端关闭。
    async fn read_msg(&mut self) -> Result<Option<(u8, Vec<u8>)>, String> {
        let mut acc: Vec<u8> = Vec::new();
        let mut first_op: Option<u8> = None;

        loop {
            // 至少要有 2 字节头
            while self.buf.len() < 2 {
                if !self.fill().await? {
                    return Ok(None);
                }
            }
            let b0 = self.buf[0];
            let b1 = self.buf[1];
            let fin = b0 & 0x80 != 0;
            let op = b0 & 0x0F;
            let masked = b1 & 0x80 != 0;
            let len7 = (b1 & 0x7F) as usize;

            // 计算需要多少字节头
            let (len, head_len) = match len7 {
                126 => {
                    while self.buf.len() < 4 {
                        if !self.fill().await? {
                            return Ok(None);
                        }
                    }
                    (u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize, 4)
                }
                127 => {
                    while self.buf.len() < 10 {
                        if !self.fill().await? {
                            return Ok(None);
                        }
                    }
                    let mut a = [0u8; 8];
                    a.copy_from_slice(&self.buf[2..10]);
                    (u64::from_be_bytes(a) as usize, 10)
                }
                n => (n, 2),
            };

            // 控制帧（ping/pong/close）不能分片，且长度必须 ≤125
            if op >= 0x8 && (len > 125 || !fin) {
                return Err("控制帧格式非法".into());
            }
            if len > MAX_WS_MSG {
                return Err(format!("WebSocket 消息过大：{len}"));
            }

            let mask_len = if masked { 4 } else { 0 };
            let total = head_len + mask_len + len;
            while self.buf.len() < total {
                if !self.fill().await? {
                    return Ok(None);
                }
            }

            let mask: Option<[u8; 4]> = if masked {
                let mut m = [0u8; 4];
                m.copy_from_slice(&self.buf[head_len..head_len + 4]);
                Some(m)
            } else {
                None
            };
            let start = head_len + mask_len;
            let mut payload = self.buf[start..start + len].to_vec();
            if let Some(m) = mask {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i & 3];
                }
            }
            self.buf.drain(..total);

            match op {
                OP_PING | OP_PONG => {
                    // 控制帧直接交给调用方，不进累加缓冲
                    return Ok(Some((op, payload)));
                }
                OP_CLOSE => return Ok(Some((OP_CLOSE, payload))),
                OP_CONT => {
                    if first_op.is_none() {
                        return Err("收到孤立的续帧".into());
                    }
                    acc.extend_from_slice(&payload);
                    if fin {
                        return Ok(Some((first_op.unwrap(), acc)));
                    }
                }
                OP_TEXT | OP_BINARY => {
                    if first_op.is_some() {
                        return Err("上一条消息还没结束又来了新的".into());
                    }
                    if fin {
                        return Ok(Some((op, payload)));
                    }
                    first_op = Some(op);
                    acc.extend_from_slice(&payload);
                }
                _ => return Err(format!("未知操作码 {op}")),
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

/// 把一条已完成 WebSocket 握手的连接接到本机信令上，双向搬运直到任意一侧关闭。
///
/// `leftover` 是握手读完时多读进来的字节（可能已经带着第一帧数据），
/// 丢掉的话浏览器发的第一条 Hello 就没了，表现是"连上了但一直不上线"。
///
/// 为什么用 `split()` 而不是 `into_split()`：`WsReader` 和写帧都需要裸 `TcpStream`，
/// 而 `OwnedReadHalf` 没有 `write_all`。`split()` 给的借用半连接正好够用，
/// 两个任务的生命周期也不会跑出本函数。
pub async fn bridge(ws: TcpStream, leftover: Vec<u8>, signal_addr: String) -> Result<(), String> {
    let id = BRIDGE_ID.fetch_add(1, Ordering::Relaxed);
    let tcp = TcpStream::connect(&signal_addr)
        .await
        .map_err(|e| format!("桥接连接信令 {signal_addr} 失败：{e}"))?;
    tcp.set_nodelay(true).ok();
    ws.set_nodelay(true).ok();
    log::debug(&format!("Web 桥接 #{id} 已接通（{signal_addr}）"));

    let (mut tcp_r, mut tcp_w) = tcp.into_split();

    // WebSocket 的写端要两个方向共享（下行数据 + 读端回 pong），
    // 用 OwnedWriteHalf 包一层 Mutex：跨任务、'static、不用管借用生命周期。
    let (mut ws_owned_r, ws_owned_w) = ws.into_split();
    let ws_w = std::sync::Arc::new(tokio::sync::Mutex::new(ws_owned_w));

    // 上行：浏览器 -> 信令
    let up_w = ws_w.clone();
    let up = tokio::spawn(async move {
        let mut rd = WsReader { stream: &mut ws_owned_r, buf: leftover };
        loop {
            match rd.read_msg().await {
                Ok(Some((op, data))) => match op {
                    OP_BINARY | OP_TEXT => {
                        if tcp_w.write_all(&data).await.is_err() {
                            break;
                        }
                    }
                    OP_PING => {
                        // RFC 6455 要求回 pong，否则浏览器会以为连接死了
                        let mut w = up_w.lock().await;
                        if write_frame(&mut *w, OP_PONG, &data).await.is_err() {
                            break;
                        }
                    }
                    OP_PONG => continue,
                    OP_CLOSE => break,
                    _ => continue,
                },
                Ok(None) => break,
                Err(e) => {
                    log::debug(&format!("Web 桥接 #{id} 读端结束：{e}"));
                    break;
                }
            }
        }
        let _ = tcp_w.shutdown().await;
    });

    // 下行：信令 -> 浏览器
    let down_w = ws_w.clone();
    let down = tokio::spawn(async move {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            let n = match tcp_r.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let mut w = down_w.lock().await;
            if write_frame(&mut *w, OP_BINARY, &buf[..n]).await.is_err() {
                break;
            }
        }
        let mut w = down_w.lock().await;
        let _ = write_frame(&mut *w, OP_CLOSE, &[]).await;
    });

    tokio::select! {
        _ = up => {}
        _ = down => {}
    }
    log::debug(&format!("Web 桥接 #{id} 结束"));
    Ok(())
}
