//! 数据通道：一条 TCP 上跑帧协议。
//!
//! 三种建立方式，对上层完全透明：
//!
//! ```text
//!   1. 被控端监听 21118，主控端直接连过来         ← P2P（同网段最常见）
//!   2. 连对方公网地址:21118                        ← P2P（打洞成功）
//!   3. 连中继，报令牌，中继把两条连接对接起来      ← 中继（兜底）
//! ```
//!
//! 上层拿到 `Conn` 后只管 `send` / `try_recv`，不用关心是哪条路。
//! 实际走的是哪条由 [`Path`] 记录，会话状态条上要显示。

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use qzoj_proto::crypto::Cipher;
use qzoj_proto::endpoint::{direct_network, DirectNetwork};
use qzoj_proto::{encode, take_frame, Kind, Msg, SessionId};

/// 是否需要端到端加密（kind 保持明文，中继据此计费）。
///
/// `Auth`/`AuthAck` 必须排除：握手要在双方还没谈好密钥时完成，
/// 这两条报文被加密就没人解得开，握手永远失败。报文体里只有密码摘要，无明文密码。
fn needs_e2ee(kind: Kind) -> bool {
    matches!(kind, Kind::SunshineStream | Kind::Terminal | Kind::Tunnel | Kind::Video | Kind::Input | Kind::Clipboard | Kind::Control | Kind::FileOffer | Kind::FileChunk | Kind::FileAck)
}

/// 这条会话实际走的链路
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Path {
    /// 同一局域网内直连
    Lan,
    /// 公网直连（打洞成功）
    P2p,
    /// Tailscale 地址直连
    Tailscale,
    /// 服务器中继
    Relay,
    /// 还没定
    Unknown,
}

impl Path {
    pub fn label(&self) -> &'static str {
        match self {
            Path::Lan => "局域网",
            Path::P2p => "P2P",
            Path::Tailscale => "Tailscale",
            Path::Relay => "中继",
            Path::Unknown => "—",
        }
    }
}

/// 原子计数器，读的时候顺手清零（算区间码率）
pub struct AtomicCounter(std::sync::atomic::AtomicU64);

impl AtomicCounter {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Arc<Self> {
        Arc::new(Self(std::sync::atomic::AtomicU64::new(0)))
    }
    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }
    pub fn total(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
    /// 取出并复位
    pub fn take(&self) -> u64 {
        self.0.swap(0, Ordering::Relaxed)
    }
}

/// 只负责写的半条连接。可以随便克隆给多个线程。
#[derive(Clone)]
pub struct Outbox {
    stream_pending: Arc<std::sync::atomic::AtomicUsize>,
    // Keep nonce allocation and enqueue in one order across producers.
    send_order: Arc<Mutex<()>>,
    tx: mpsc::SyncSender<Vec<u8>>,
    /// 端到端加密器（None = 不加密，信令通道就是 None）
    cipher: Arc<Mutex<Option<Cipher>>>,
}

/// 发送队列满时，普通发送会等待写线程。会话关闭使用非阻塞的 Bye。
const OUTBOX_CAP: usize = 8192;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

impl Outbox {
    /// Bound GameStream latency and memory independently of the session writer.
    pub fn send_sunshine(&self, payload: &[u8]) -> Result<(),String> {
        let until = std::time::Instant::now() + Duration::from_millis(15);
        let _order = loop {
            if let Ok(order) = self.send_order.try_lock() { break order; }
            if std::time::Instant::now() >= until { return Err("串流发送繁忙".into()); }
            std::thread::sleep(Duration::from_micros(200));
        };
        if self.stream_pending.load(Ordering::Acquire) >= 64 { return Err("串流发送队列已满".into()); }
        let mut guard = self.cipher.lock().unwrap();
        let c = guard.as_mut().ok_or("串流需要已加密认证的会话")?;
        let bytes = encode(Kind::SunshineStream, &c.encrypt(payload));
        self.stream_pending.fetch_add(1, Ordering::AcqRel);
        self.tx.try_send(bytes).map_err(|_| {
            self.stream_pending.fetch_sub(1, Ordering::AcqRel);
            "串流发送队列不可用".into()
        })
    }

    pub fn send(&self, msg: &Msg) -> Result<(), String> {
        let _order = self.send_order.lock().unwrap();
        let kind = msg.kind();
        let bytes = {
            let mut guard = self.cipher.lock().unwrap();
            if needs_e2ee(kind) {
                if let Some(c) = guard.as_mut() {
                    let enc = c.encrypt(&msg.serialize_payload()?);
                    encode(kind, &enc)
                } else {
                    msg.encode()?
                }
            } else {
                msg.encode()?
            }
        };
        self.tx.send(bytes).map_err(|_| "连接已关闭".to_string())
    }

    pub fn try_send_bye(&self) {
        // Bye is unencrypted. A reset must not wait on encryption or a full write queue.
        let _ = self.tx.try_send(encode(Kind::Bye, &[]));
    }

    pub fn send_raw(&self, kind: Kind, payload: &[u8]) -> Result<(), String> {
        if kind == Kind::SunshineStream { return self.send_sunshine(payload); }
        let _order = self.send_order.lock().unwrap();
        let bytes = {
            let mut guard = self.cipher.lock().unwrap();
            if needs_e2ee(kind) {
                if let Some(c) = guard.as_mut() {
                    let enc = c.encrypt(payload);
                    encode(kind, &enc)
                } else {
                    encode(kind, payload)
                }
            } else {
                encode(kind, payload)
            }
        };
        self.tx.send(bytes).map_err(|_| "连接已关闭".to_string())
    }
}

pub struct Conn {
    /// 写端，可克隆
    pub out: Outbox,
    /// 端到端加密器（与 Outbox/读线程共享）
    cipher: Arc<Mutex<Option<Cipher>>>,
    rx: Receiver<(Kind, Vec<u8>)>,
    closer: Arc<AtomicBool>,
    pub path: Path,
    pub peer: String,
    /// 已经发出去 / 收进来的字节数，用来算码率
    pub sent: Arc<AtomicCounter>,
    pub recv: Arc<AtomicCounter>,
    closed: bool,
}

impl Conn {
    pub fn is_encrypted(&self) -> bool {
        self.cipher.lock().map(|cipher| cipher.is_some()).unwrap_or(false)
    }

    /// 接管一条已经建立的 TCP 连接。
    /// 返回的第二个值是"发送端"，可以克隆给别的线程用。
    pub fn adopt(stream: TcpStream, path: Path) -> Self {
        stream.set_nodelay(true).ok();
        let write_timeout = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        let peer = stream
            .peer_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| "未知".into());
        let (out_tx, out_rx) = mpsc::sync_channel::<Vec<u8>>(OUTBOX_CAP);
        let (in_tx, in_rx) = mpsc::sync_channel::<(Kind, Vec<u8>)>(32);
        let closer = Arc::new(AtomicBool::new(false));
        let sent = AtomicCounter::new();
        let recv = AtomicCounter::new();
        // 端到端加密器：默认关闭，数据通道建好后由 enable_e2ee 打开
        let cipher: Arc<Mutex<Option<Cipher>>> = Arc::new(Mutex::new(None));

        // 拷贝 fd 给读线程。
        //
        // 这里**不能用 unwrap**：fd 耗尽时 try_clone 会失败，panic 发生在
        // 后台线程里，上层只会看到"连接超时"——比错误本身更难查。
        // 失败时不建读线程，让 closer 立刻置位，由上层收到一个"秒断"的会话。
        let rd = stream.try_clone().ok();
        let mut wr = stream;
        if rd.is_none() {
            crate::warn("TCP 句柄复制失败（fd 可能耗尽），会话立即标记为断开");
            closer.store(true, Ordering::Relaxed);
        }
        if let Err(error) = write_timeout {
            crate::warn(&format!("无法设置 TCP 写入超时：{error}"));
            closer.store(true, Ordering::Relaxed);
        }

        // 读线程
        if let Some(mut rd) = rd {
            let in_tx = in_tx.clone();
            let closer = closer.clone();
            let recv = recv.clone();
            let cipher = cipher.clone();
            thread::Builder::new()
                .name("qz-recv".into())
                .spawn(move || {
                    let mut buf: Vec<u8> = Vec::with_capacity(256 * 1024);
                    let mut chunk = vec![0u8; 64 * 1024];
                    rd.set_read_timeout(Some(Duration::from_millis(200))).ok();
                    while !closer.load(Ordering::Relaxed) {
                        match rd.read(&mut chunk) {
                            Ok(0) => break,
                            Ok(n) => {
                                recv.add(n as u64);
                                buf.extend_from_slice(&chunk[..n]);
                                loop {
                                    match take_frame(&buf) {
                                        Ok(Some((kind, payload, used))) => {
                                            let mut payload = payload.to_vec();
                                            buf.drain(..used);
                                            // 加密的消息先解密再交给上层
                                            if needs_e2ee(kind) {
                                                let mut guard = cipher.lock().unwrap();
                                                if kind == Kind::SunshineStream && guard.is_none() { continue; }
                                                if let Some(c) = guard.as_mut() {
                                                    match c.decrypt(&payload) {
                                                        Ok(p) => payload = p,
                                                        Err(e) => {
                                                            crate::warn(&format!("解密失败：{e}"));
                                                            continue;
                                                        }
                                                    }
                                                }
                                            }
                                            if in_tx.send((kind, payload)).is_err() {
                                                return;
                                            }
                                        }
                                        Ok(None) => break,
                                        Err(_) => {
                                            closer.store(true, Ordering::Relaxed);
                                            return;
                                        }
                                    }
                                }
                            }
                            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                                continue;
                            }
                            Err(_) => break,
                        }
                    }
                    closer.store(true, Ordering::Relaxed);
                })
                .ok();
        }

        let stream_pending = Arc::<std::sync::atomic::AtomicUsize>::default();
        // 写线程
        {
            let closer = closer.clone();
            let sent = sent.clone();
            let stream_pending = stream_pending.clone();
            thread::Builder::new()
                .name("qz-send".into())
                .spawn(move || {
                    'outer: while !closer.load(Ordering::Relaxed) {
                        // 先等一条，然后把队列里已有的都取出来合成一次写，
                        // 小包场景下能省掉大量 write 系统调用
                        let first = match out_rx.recv_timeout(Duration::from_millis(200)) {
                            Ok(b) => b,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(_) => break,
                        };
                        let mut stream_packets = usize::from(first.get(4) == Some(&(Kind::SunshineStream as u8)));
                        let mut batch = first;
                        while batch.len() < 64 * 1024 {
                            let Ok(bytes) = out_rx.try_recv() else { break };
                            stream_packets += usize::from(bytes.get(4) == Some(&(Kind::SunshineStream as u8)));
                            batch.extend_from_slice(&bytes);
                        }
                        if let Err(error) = wr.write_all(&batch) {
                            crate::warn(&format!("TCP 写入失败，会话已断开：{error}"));
                            break 'outer;
                        }
                        stream_pending.fetch_sub(stream_packets, Ordering::AcqRel);
                        sent.add(batch.len() as u64);
                    }
                    closer.store(true, Ordering::Relaxed);
                    let _ = wr.shutdown(std::net::Shutdown::Both);
                })
                .ok();
        }

        Self {
            out: Outbox { stream_pending, send_order: Arc::new(Mutex::new(())), tx: out_tx, cipher: cipher.clone() },
            cipher,
            rx: in_rx,
            closer,
            path,
            peer,
            sent,
            recv,
            closed: false,
        }
    }

    pub fn send(&self, msg: &Msg) -> Result<(), String> {
        self.out.send(msg)
    }

    /// 发原始帧（中继转发用，不解析内容）
    pub fn send_raw(&self, kind: Kind, payload: &[u8]) -> Result<(), String> {
        self.out.send_raw(kind, payload)
    }

    /// 取出写端交给别的线程
    pub fn outbox(&self) -> Outbox {
        self.out.clone()
    }

    /// 启用端到端加密。双方必须用同一个密码和会话号派生密钥。
    pub fn enable_e2ee(&self, key: &[u8; 32], initiator: bool) {
        *self.cipher.lock().unwrap() = Some(Cipher::new(key, initiator));
    }

    /// 把接收队列搬走。`Conn` 只能有一个读者，换线程读时用这个。
    pub fn take_rx(&mut self) -> Receiver<(Kind, Vec<u8>)> {
        std::mem::replace(&mut self.rx, mpsc::channel().1)
    }

    /// 等待握手报文。读线程退出后，仍先交付已经入队的最后一条应答。
    pub fn recv_timeout(&self, timeout: Duration) -> Result<(Kind, Vec<u8>), mpsc::RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    /// 非阻塞取一条消息
    pub fn try_recv(&mut self) -> Option<(Kind, Vec<u8>)> {
        match self.rx.try_recv() {
            Ok(v) => Some(v),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.closed = true;
                None
            }
        }
    }

    pub fn alive(&self) -> bool {
        !self.closed && !self.closer.load(Ordering::Relaxed)
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.closer.store(true, Ordering::Relaxed);
    }
}

/// 带超时的 TCP 连接，用于"试一下能不能直连"
pub fn dial(addr: &str, timeout: Duration) -> Result<TcpStream, String> {
    let addrs: Vec<SocketAddr> = addr
        .to_socket_addrs()
        .map_err(|e| format!("地址解析失败 {addr}：{e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("地址解析为空：{addr}"));
    }
    let mut last = String::new();
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("连接 {addr} 失败：{last}"))
}

/// 进中继：握手 + 等对方
///
/// 中继在两边都到齐后才回 `waiting = false`，所以这里可能要等一会儿。
pub fn join_relay(
    relay_addr: &str,
    session: SessionId,
    token: &str,
    initiator: bool,
    timeout: Duration,
) -> Result<Conn, String> {
    let stream = dial(relay_addr, timeout)?;
    stream.set_nodelay(true).ok();
    let mut conn = Conn::adopt(stream, Path::Relay);

    conn.send(&Msg::RelayAuth(qzoj_proto::RelayAuthReq {
        session,
        token: token.to_string(),
        initiator,
    }))?;

    let deadline = std::time::Instant::now() + timeout;
    loop {
        if std::time::Instant::now() > deadline {
            conn.close();
            return Err("中继配对超时".into());
        }
        match conn.try_recv() {
            Some((Kind::RelayAuth, payload)) => {
                let ack: qzoj_proto::RelayAuthAck =
                    qzoj_proto::decode(&payload).map_err(|e| e.to_string())?;
                if !ack.ok {
                    conn.close();
                    return Err(format!("中继拒绝：{}", ack.reason));
                }
                if ack.waiting {
                    // 对方还没到，继续等
                    thread::sleep(Duration::from_millis(50));
                    continue;
                }
                return Ok(conn);
            }
            Some(_) => continue,
            None => {
                if !conn.alive() {
                    return Err("中继连接中断".into());
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

/// 被控端监听器：后台接受直连，每个连上来的交给 UI 线程
pub struct Listener {
    stop: Arc<AtomicBool>,
    pub port: u16,
    /// 新连接进这里，由 UI 线程取走
    rx: Receiver<TcpStream>,
}

impl Listener {
    /// 绑定数据端口。`port` 传 0 表示由系统分配（多开时用）。
    pub fn bind(port: u16) -> Result<Self, String> {
        let listener = std::net::TcpListener::bind(("0.0.0.0", port))
            .map_err(|e| format!("数据端口 {port} 绑定失败：{e}"))?;
        listener.set_nonblocking(true).ok();
        let actual = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();

        let s2 = stop.clone();
        thread::Builder::new()
            .name("qz-listen".into())
            .spawn(move || {
                while !s2.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((s, _addr)) => {
                            s.set_nonblocking(false).ok();
                            if tx.send(s).is_err() {
                                break;
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(80));
                        }
                        Err(_) => thread::sleep(Duration::from_millis(200)),
                    }
                }
            })
            .ok();

        Ok(Self { stop, port: actual, rx })
    }

    pub fn accept(&self) -> Option<TcpStream> {
        self.rx.try_recv().ok()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/* ---------------- 直连尝试 ---------------- */

/// 默认直连端口，与桌面端一致
pub const DATA_PORT: u16 = 21118;

/// 按顺序试候选地址，全部失败返回 `None`。
///
/// 每个地址限 1.2 秒：三个候选全失败也只用 3.6 秒，
/// 用户感知是"卡一下然后切中继"，比一直转圈好。
/// 数据通道握手（主控端）。
///
/// 只验证 TCP 通是不够的：跨网时服务端给的公网地址在 NAT 后面，端口往往指向
/// 别人家的设备，TCP 三次握手照样成功，但对面根本不是轻舟。
/// 握手用"会话号 + 密码摘要"确认身份，也能拿到被控端真实屏幕尺寸。
pub fn handshake_viewer(
    conn: &mut Conn,
    session: SessionId,
    pwd: &str,
    viewer_name: &str,
    timeout: Duration,
) -> Result<(u32, u32, u8), String> {
    handshake_viewer_with_codecs(conn, session, pwd, viewer_name, qzoj_proto::CODEC_SUNSHINE, timeout)
}

pub fn handshake_viewer_with_codecs(
    conn: &mut Conn,
    session: SessionId,
    pwd: &str,
    viewer_name: &str,
    codecs: u8,
    timeout: Duration,
) -> Result<(u32, u32, u8), String> {
    if codecs != qzoj_proto::CODEC_SUNSHINE {
        return Err("仅支持 Sunshine 串流通道".into());
    }
    // 先装加密器再发 Auth：被控端校验通过后会立刻开始发加密帧
    let key = qzoj_proto::crypto::derive_key(pwd, session);
    conn.enable_e2ee(&key, true);

    conn.send(&Msg::Auth(qzoj_proto::Auth {
        session,
        digest: qzoj_proto::crypto::auth_digest(pwd, session),
        viewer_name: viewer_name.to_string(),
        viewer_platform: qzoj_proto::Platform::current(),
        codecs,
    }))?;

    let deadline = std::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err("握手超时：对方没有回应认证".into());
        }
        match conn.recv_timeout(remaining) {
            Ok((Kind::AuthAck, payload)) => {
                let ack: qzoj_proto::AuthAck =
                    qzoj_proto::decode(&payload).map_err(|e| format!("认证应答解析失败：{e}"))?;
                if !ack.ok {
                    return Err(if ack.reason.is_empty() {
                        "对方拒绝了本次连接".into()
                    } else {
                        ack.reason
                    });
                }
                if ack.codec != qzoj_proto::CODEC_SUNSHINE || ack.screen != (0, 0) {
                    return Err("对方不支持纯 Sunshine 通道，请更新电脑端轻舟".into());
                }
                return Ok((0, 0, ack.codec));
            }
            Ok((Kind::Bye, _)) => return Err("对方已断开".into()),
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("握手期间连接断开".into()),
        }
    }
}

/// Direct transports share the caller's authorization and authenticate one socket at a time.
pub fn try_direct(
    candidates: &[String],
    session: SessionId,
    pwd: &str,
    viewer_name: &str,
) -> Option<(Conn, (u32, u32), u8, std::time::Instant)> {
    try_direct_with_codecs(candidates, session, pwd, viewer_name, qzoj_proto::CODEC_SUNSHINE)
}

pub fn try_direct_with_codecs(
    candidates: &[String],
    session: SessionId,
    pwd: &str,
    viewer_name: &str,
    codecs: u8,
) -> Option<(Conn, (u32, u32), u8, std::time::Instant)> {
    direct_with_failure(candidates, session, pwd, viewer_name, codecs).ok()
}

pub(crate) enum DirectFailure { Unreachable, Authentication, TemporaryDisabled }

pub(crate) fn direct_with_failure(
    candidates: &[String],
    session: SessionId,
    pwd: &str,
    viewer_name: &str,
    codecs: u8,
) -> Result<(Conn, (u32, u32), u8, std::time::Instant), DirectFailure> {
    let mut failure = DirectFailure::Unreachable;
    for (stream, started) in qzoj_proto::endpoint::direct_connections(candidates) {
        let Ok(peer) = stream.peer_addr() else { continue };
        let path = match direct_network(peer.ip()) {
            DirectNetwork::Lan => Path::Lan,
            DirectNetwork::Wan => Path::P2p,
            DirectNetwork::Tailscale => Path::Tailscale,
        };
        let mut conn = Conn::adopt(stream, path);
        match handshake_viewer_with_codecs(&mut conn, session, pwd, viewer_name, codecs, Duration::from_millis(1500)) {
            Ok((w, h, codec)) => return Ok((conn, (w, h), codec, started)),
            Err(reason) => {
                conn.close();
                if reason == qzoj_proto::lan_auth::LAN_TEMPORARY_DISABLED {
                    return Err(DirectFailure::TemporaryDisabled);
                }
                failure = DirectFailure::Authentication;
            }
        }
    }
    Err(failure)
}

pub fn is_private(addr: &str) -> bool {
    addr.parse::<SocketAddr>().is_ok_and(|addr| direct_network(addr.ip()) == DirectNetwork::Lan)
}

#[cfg(test)]
mod handshake_tests {
    use super::*;
    use qzoj_proto::{Auth, AuthAck, CODEC_SUNSHINE};
    use std::net::{Shutdown, TcpListener};

    const SESSION: SessionId = 73;
    const PASSWORD: &str = "test-session";
    const TIMEOUT: Duration = Duration::from_secs(3);

    fn peer(response: Vec<u8>) -> (Conn, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let peer = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(TIMEOUT)).unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 256];
            loop {
                let n = socket.read(&mut chunk).unwrap();
                assert_ne!(n, 0);
                request.extend_from_slice(&chunk[..n]);
                if let Some((kind, payload, _)) = take_frame(&request).unwrap() {
                    assert_eq!(kind, Kind::Auth);
                    let auth: Auth = qzoj_proto::decode(payload).unwrap();
                    assert_eq!(auth.codecs, CODEC_SUNSHINE);
                    assert_eq!(auth.digest, qzoj_proto::crypto::auth_digest(PASSWORD, SESSION));
                    break;
                }
            }
            socket.write_all(&response).unwrap();
            socket.shutdown(Shutdown::Write).unwrap();
        });
        (Conn::adopt(stream, Path::Relay), peer)
    }

    #[test]
    fn stalled_writer_closes_connection_and_allows_a_fresh_one() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let conn = Conn::adopt(TcpStream::connect(addr).unwrap(), Path::Lan);
        let (mut peer, _) = listener.accept().unwrap();

        // Keep the peer open and send downstream traffic without reading.
        // Multiple batches build up backpressure even on Windows loopback,
        // where the first write can fit despite its size.
        let out = conn.out.clone();
        let writer = thread::spawn(move || {
            for _ in 0..1024 {
                if out.tx.send(vec![0; 64 * 1024]).is_err() {
                    break;
                }
            }
        });
        peer.write_all(&encode(Kind::Video, b"still receiving")).unwrap();
        assert_eq!(conn.recv_timeout(TIMEOUT).unwrap(), (Kind::Video, b"still receiving".to_vec()));
        writer.join().unwrap();
        let deadline = std::time::Instant::now() + WRITE_TIMEOUT * 3;
        while conn.alive() {
            assert!(std::time::Instant::now() < deadline, "blocked writer kept the connection alive");
            thread::sleep(Duration::from_millis(10));
        }

        let retry = Conn::adopt(TcpStream::connect(addr).unwrap(), Path::Lan);
        let (peer, _) = listener.accept().unwrap();
        let peer = Conn::adopt(peer, Path::Lan);
        retry.send_raw(Kind::Input, b"new session input").unwrap();
        assert_eq!(peer.recv_timeout(TIMEOUT).unwrap(), (Kind::Input, b"new session input".to_vec()));
    }

    #[test]
    fn disconnect_does_not_wait_for_a_busy_outbox() {
        let (tx, rx) = mpsc::sync_channel(1);
        let out = Outbox {
            stream_pending: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            send_order: Arc::new(Mutex::new(())),
            cipher: Arc::new(Mutex::new(None)),
            tx,
        };
        out.tx.send(vec![1]).unwrap();
        let order = out.send_order.lock().unwrap();
        let bye = out.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let cleanup = thread::spawn(move || {
            bye.try_send_bye();
            done_tx.send(()).unwrap();
        });
        done_rx.recv_timeout(TIMEOUT).unwrap();
        cleanup.join().unwrap();
        assert_eq!(rx.try_recv().unwrap(), vec![1]);
        out.try_send_bye();
        assert_eq!(rx.try_recv().unwrap(), encode(Kind::Bye, &[]));
        drop(order);
    }

    #[test]
    fn refuses_legacy_and_mixed_acknowledgements() {
        for (codec, screen) in [(1, (0, 0)), (2, (0, 0)), (0x81, (0, 0)), (CODEC_SUNSHINE, (8, 4))] {
            let response = Msg::AuthAck(AuthAck { ok: true, reason: String::new(), screen, codec }).encode().unwrap();
            let (mut conn, peer) = peer(response);
            let err = handshake_viewer_with_codecs(&mut conn, SESSION, PASSWORD, "viewer", CODEC_SUNSHINE, TIMEOUT).unwrap_err();
            peer.join().unwrap();
            assert!(err.contains("Sunshine"));
        }
    }

    #[test]
    fn coalesced_ack_and_encrypted_control_survive_handshake() {
        let mut response = Msg::AuthAck(AuthAck {
            ok: true, reason: String::new(), screen: (0, 0), codec: CODEC_SUNSHINE,
        }).encode().unwrap();
        let key = qzoj_proto::crypto::derive_key(PASSWORD, SESSION);
        let mut host = Cipher::new(&key, false);
        for payload in [b"first".as_slice(), b"second"] {
            response.extend(encode(Kind::Control, &host.encrypt(payload)));
        }
        let (mut conn, peer) = peer(response);
        let negotiated = handshake_viewer_with_codecs(&mut conn, SESSION, PASSWORD, "viewer", CODEC_SUNSHINE, TIMEOUT);
        peer.join().unwrap();
        assert_eq!(negotiated.unwrap(), (0, 0, CODEC_SUNSHINE));
        let rx = conn.take_rx();
        for payload in [b"first".as_slice(), b"second"] {
            assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), (Kind::Control, payload.to_vec()));
        }
    }

    #[test]
    fn rejection_followed_by_eof_preserves_reason() {
        let response = Msg::AuthAck(AuthAck {
            ok: false, reason: "denied".into(), screen: (0, 0), codec: CODEC_SUNSHINE,
        }).encode().unwrap();
        let (mut conn, peer) = peer(response);
        let result = handshake_viewer_with_codecs(&mut conn, SESSION, PASSWORD, "viewer", CODEC_SUNSHINE, TIMEOUT);
        peer.join().unwrap();
        assert_eq!(result.unwrap_err(), "denied");
    }
}
