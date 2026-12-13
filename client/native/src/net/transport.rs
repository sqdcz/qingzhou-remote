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
use std::time::{Duration, Instant};

use qzoj_proto::crypto::Cipher;
use qzoj_proto::endpoint::{direct_network, DirectNetwork, PARALLEL_DIRECT};
use qzoj_proto::{encode, take_frame, Kind, Msg, SessionId};

/// 是否需要端到端加密（kind 保持明文，中继据此计费）
///
/// `Auth` / `AuthAck` 必须排除在外。握手要在"双方还没谈好密钥"的阶段完成：
/// 主控端连上就发 Auth，被控端校验通过才启用加密。如果这两条也加密，
/// 先开加密的一方发出去的对端解不开，握手会永远失败。
/// 握手报文体里只有密码摘要（sha256），没有明文密码，明文传输是可接受的。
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
    pub fn direct(ip: std::net::IpAddr) -> Self {
        match direct_network(ip) {
            DirectNetwork::Lan => Self::Lan,
            DirectNetwork::Wan => Self::P2p,
            DirectNetwork::Tailscale => Self::Tailscale,
        }
    }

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
    // Allocate the encrypted sequence number and enqueue in the same order.
    send_order: Arc<Mutex<()>>,
    tx: mpsc::SyncSender<OutboundPacket>,
    flow: Arc<OutboundFlow>,
    closer: Arc<AtomicBool>,
    cipher: Arc<Mutex<Option<Cipher>>>,
}

#[derive(Clone, Copy)]
enum SendClass { Bulk, Control, Input, Sunshine, Session }

// Include packets still being written to TCP in these limits. A saturated file
// or video producer waits before taking send_order, leaving room for input.
const SEND_LIMITS: [usize; 5] = [8, 16, 32, 64, 32];
const OUTBOX_CAP: usize = SEND_LIMITS[0] + SEND_LIMITS[1] + SEND_LIMITS[2] + SEND_LIMITS[3] + SEND_LIMITS[4];
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

impl SendClass {
    fn for_kind(kind: Kind) -> Self {
        match kind {
            Kind::Input => Self::Input,
            Kind::Control | Kind::FileOffer | Kind::FileAck | Kind::Bye => Self::Control,
            Kind::SunshineStream => Self::Sunshine,
            Kind::Video | Kind::FileChunk => Self::Bulk,
            _ => Self::Session,
        }
    }
}

#[derive(Default)]
struct OutboundFlow {
    pending: Mutex<[usize; SEND_LIMITS.len()]>,
    available: std::sync::Condvar,
}

struct SendPermit {
    flow: Arc<OutboundFlow>,
    class: usize,
}

impl Drop for SendPermit {
    fn drop(&mut self) {
        self.flow.pending.lock().unwrap()[self.class] -= 1;
        self.flow.available.notify_all();
    }
}

struct OutboundPacket {
    bytes: Vec<u8>,
    permit: SendPermit,
}

impl Outbox {
    fn new(tx: mpsc::SyncSender<OutboundPacket>, cipher: Arc<Mutex<Option<Cipher>>>, closer: Arc<AtomicBool>) -> Self {
        Self { send_order: Arc::new(Mutex::new(())), tx, flow: Arc::new(OutboundFlow::default()), closer, cipher }
    }

    fn reserve(&self, class: SendClass, wait: bool) -> Result<SendPermit, String> {
        let class = class as usize;
        let mut pending = self.flow.pending.lock().unwrap();
        loop {
            if self.closer.load(Ordering::Acquire) { return Err("连接已关闭".into()); }
            if pending[class] < SEND_LIMITS[class] {
                pending[class] += 1;
                return Ok(SendPermit { flow: self.flow.clone(), class });
            }
            if !wait { return Err("发送队列繁忙".into()); }
            pending = self.flow.available.wait_timeout(pending, Duration::from_millis(200)).unwrap().0;
        }
    }

    /// Bound GameStream latency and memory independently of the session writer.
    pub fn send_sunshine(&self, payload: &[u8]) -> Result<(), String> {
        let permit = self.reserve(SendClass::Sunshine, false)?;
        let until = Instant::now() + Duration::from_millis(15);
        let _order = loop {
            if let Ok(order) = self.send_order.try_lock() { break order; }
            if Instant::now() >= until { return Err("串流发送繁忙".into()); }
            thread::sleep(Duration::from_micros(200));
        };
        let mut guard = self.cipher.lock().unwrap();
        let c = guard.as_mut().ok_or("串流需要已加密认证的会话")?;
        self.enqueue(encode(Kind::SunshineStream, &c.encrypt(payload)), permit)
    }

    /// 一个"什么都发不出去"的发件箱，专给测试用。
    pub fn detached() -> Outbox {
        let (tx, rx) = mpsc::sync_channel(1);
        drop(rx);
        Self::new(tx, Arc::default(), Arc::default())
    }

    pub fn send(&self, msg: &Msg) -> Result<(), String> {
        let kind = msg.kind();
        let payload = msg.serialize_payload()?;
        self.send_raw(kind, &payload)
    }

    pub fn capture_backpressured(&self) -> bool {
        // Only media and file data can create a sustained backlog of large packets.
        // Small control and input messages should not suppress capture.
        self.flow.pending.lock().unwrap()[SendClass::Bulk as usize] >= 2
    }

    fn enqueue(&self, bytes: Vec<u8>, permit: SendPermit) -> Result<(), String> {
        if self.closer.load(Ordering::Acquire) { return Err("连接已关闭".into()); }
        // The sum of the class limits fits in the channel, including this permit.
        self.tx.try_send(OutboundPacket { bytes, permit }).map_err(|e| e.to_string())
    }

    pub fn send_raw(&self, kind: Kind, payload: &[u8]) -> Result<(), String> {
        self.send_raw_with_capacity(kind, payload, kind != Kind::Bye)
    }

    /// Submit a packet from the UI without waiting for send capacity.
    pub fn try_send_raw(&self, kind: Kind, payload: &[u8]) -> Result<(), String> {
        self.send_raw_with_capacity(kind, payload, false)
    }

    fn send_raw_with_capacity(&self, kind: Kind, payload: &[u8], wait: bool) -> Result<(), String> {
        if kind == Kind::SunshineStream { return self.send_sunshine(payload); }
        let permit = self.reserve(SendClass::for_kind(kind), wait)?;
        let _order = self.send_order.lock().unwrap();
        let bytes = {
            let mut cipher = self.cipher.lock().unwrap();
            match cipher.as_mut().filter(|_| needs_e2ee(kind)) {
                Some(cipher) => encode(kind, &cipher.encrypt(payload)),
                None => encode(kind, payload),
            }
        };
        self.enqueue(bytes, permit)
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
    pub local: Option<SocketAddr>,
    /// 已经发出去 / 收进来的字节数，用来算码率
    pub sent: Arc<AtomicCounter>,
    pub recv: Arc<AtomicCounter>,
    closed: bool,
}

impl Conn {
    /// 接管一条已经建立的 TCP 连接。
    /// 返回的第二个值是"发送端"，可以克隆给别的线程用。
    pub fn adopt(stream: TcpStream, path: Path) -> Self {
        stream.set_nodelay(true).ok();
        let local = stream.local_addr().ok();
        let peer = stream
            .peer_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| "未知".into());
        let (out_tx, out_rx) = mpsc::sync_channel(OUTBOX_CAP);
        let (in_tx, in_rx) = mpsc::sync_channel::<(Kind, Vec<u8>)>(32);
        let closer = Arc::new(AtomicBool::new(false));
        let sent = AtomicCounter::new();
        let recv = AtomicCounter::new();
        // 端到端加密器：默认关闭，数据通道建好后由 enable_e2ee 打开
        let cipher: Arc<Mutex<Option<Cipher>>> = Arc::new(Mutex::new(None));

        let mut rd = stream.try_clone().map_err(|_| ()).unwrap();
        let mut wr = stream;

        // 读线程
        {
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
                                // A read can contain many small frames. Shift the unread
                                // suffix once, after handing off every complete frame in order.
                                let mut consumed = 0;
                                loop {
                                    match take_frame(&buf[consumed..]) {
                                        Ok(Some((kind, payload, used))) => {
                                            let mut payload = payload.to_vec();
                                            consumed += used;
                                            // 加密的消息先解密再交给上层
                                            if needs_e2ee(kind) {
                                                let mut guard = cipher.lock().unwrap();
                                                if let Some(c) = guard.as_mut() {
                                                    match c.decrypt(&payload) {
                                                        Ok(p) => payload = p,
                                                        Err(e) => {
                                                            drop(guard);
                                                            crate::app::log_line(&format!("解密失败：{e}"));
                                                            continue;
                                                        }
                                                    }
                                                } else {
                                                    // Application data is admissible only after the authenticated handshake.
                                                    continue;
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
                                buf.drain(..consumed);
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

        // The read half stays responsive while writes are backpressured. A
        // fully stalled socket eventually closes and releases waiting producers.
        {
            let closer = closer.clone();
            let sent = sent.clone();
            thread::Builder::new()
                .name("qz-send".into())
                .spawn(move || {
                    wr.set_write_timeout(Some(WRITE_TIMEOUT)).ok();
                    while !closer.load(Ordering::Acquire) {
                        let first: OutboundPacket = match out_rx.recv_timeout(Duration::from_millis(200)) {
                            Ok(packet) => packet,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        };
                        let mut batch = first.bytes;
                        let mut permits = vec![first.permit];
                        while batch.len() < 64 * 1024 {
                            let Ok(packet) = out_rx.try_recv() else { break };
                            batch.extend_from_slice(&packet.bytes);
                            permits.push(packet.permit);
                        }
                        if wr.write_all(&batch).is_err() { break; }
                        sent.add(batch.len() as u64);
                    }
                    closer.store(true, Ordering::Release);
                    let _ = wr.shutdown(std::net::Shutdown::Both);
                })
                .ok();
        }

        Self {
            out: Outbox::new(out_tx, cipher.clone(), closer.clone()),
            cipher,
            rx: in_rx,
            closer,
            path,
            peer,
            local,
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


/// 本机出口网卡的 IPv4 地址。
///
/// 这是局域网直连的关键：同网段的两台机器，服务端只知道彼此的公网 IP，
/// 而公网 IP + 内网端口在 NAT 后面根本连不通（这是"局域网也连不上"的真因）。
/// 用 UDP connect 让内核挑出口网卡，不实际发包。
pub fn local_ipv4() -> Option<String> {
    for probe in ["223.5.5.5:80", "8.8.8.8:80"] {
        let Ok(s) = std::net::UdpSocket::bind("0.0.0.0:0") else { continue };
        if s.connect(probe).is_err() {
            continue;
        }
        if let Ok(a) = s.local_addr() {
            let ip = a.ip();
            if !ip.is_loopback() && !ip.is_unspecified() {
                return Some(ip.to_string());
            }
        }
    }
    None
}

/// 通告内网、公网 IPv6、UPnP、公网观测和 Tailscale 直连地址。
/// 旧版对端按地址顺序尝试。支持竞速的对端同时拨号。
pub fn data_addr_list(
    port: u16,
    public_ip: Option<&str>,
    mapped: Option<&str>,
    v6: Option<&str>,
) -> String {
    let mut v: Vec<String> = Vec::new();
    let mut push = |a: String| {
        if !a.is_empty() && !v.contains(&a) {
            v.push(a);
        }
    };
    if let Some(ip) = local_ipv4() {
        push(format!("{ip}:{port}"));
    }
    if let Some(a) = v6 {
        push(a.to_string());
    }
    if let Some(a) = mapped {
        push(a.to_string());
    }
    if let Some(ip) = public_ip.and_then(|ip| ip.trim().parse().ok()) {
        push(SocketAddr::new(ip, port).to_string());
    }
    for ip in crate::tailscale::local_ips() {
        push(SocketAddr::new(ip, port).to_string());
    }
    if port != 0 && !v.is_empty() {
        v.push(PARALLEL_DIRECT.to_owned());
    }
    v.join(",")
}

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
    ///
    /// **必须同时监听 IPv6。** 原来只绑 `0.0.0.0`，等于只有 IPv4 入站；
    /// 而跨网直连在国内最靠谱的一条路就是 IPv6（公网 v6 不需要穿透），
    /// 只绑 v4 等于把这条路自己堵死，白拿了 IPv6 地址对方也连不进来。
    ///
    /// 顺序有讲究：先绑 `[::]`。Windows 默认 `IPV6_V6ONLY=0`，一个 socket
    /// 同时收 v4/v6；若再绑 `0.0.0.0` 会报「地址已被占用」，正好当作"已是双栈"的信号。
    /// Linux 上若 `bindv6only=1`，v4 那边能单独绑成功，两条一起用。
    pub fn bind(port: u16) -> Result<Self, String> {
        let mut socks: Vec<std::net::TcpListener> = Vec::new();
        let mut actual = port;
        let mut last_err = String::new();

        match std::net::TcpListener::bind(("::", port)) {
            Ok(l) => {
                actual = l.local_addr().map(|a| a.port()).unwrap_or(port);
                socks.push(l);
            }
            Err(e) => last_err = format!("[::]:{port} 绑定失败：{e}"),
        }
        match std::net::TcpListener::bind(("0.0.0.0", actual)) {
            Ok(l) => socks.push(l),
            Err(e) => {
                if socks.is_empty() {
                    return Err(format!("数据端口 {actual} 绑定失败：{e}（{last_err}）"));
                }
                // 双栈 socket 已经覆盖 v4，这里报占用是正常的
            }
        }

        socks.retain(|listener| listener.set_nonblocking(true).is_ok());
        if socks.is_empty() {
            return Err("无法将数据监听套接字设为非阻塞".into());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel(16);
        let stopping = stop.clone();
        thread::Builder::new()
            .name("qz-listen".into())
            .spawn(move || {
                const MAX_PENDING: usize = 64;
                const FIRST_PACKET_TIMEOUT: Duration = Duration::from_secs(15);
                // A TCP candidate may be idle while the viewer attempts Auth on another.
                // Keep these sockets here so the application's single authorization slot stays free.
                let mut pending = Vec::new();
                let mut header = [0; qzoj_proto::HEADER_LEN];
                while !stopping.load(Ordering::Relaxed) {
                    for listener in &socks {
                        while pending.len() < MAX_PENDING {
                            let Ok((socket, _)) = listener.accept() else { break };
                            if socket.set_nonblocking(true).is_ok() {
                                pending.push((socket, Instant::now()));
                            }
                        }
                    }
                    let mut i = 0;
                    while i < pending.len() {
                        let (socket, accepted) = &pending[i];
                        let ready = match socket.peek(&mut header) {
                            Ok(n) if n == header.len() => {
                                let len = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
                                if header[4] != Kind::Auth as u8 || !(2..=qzoj_proto::MAX_FRAME_LEN).contains(&len) {
                                    pending.swap_remove(i);
                                    continue;
                                }
                                true
                            }
                            Ok(0) => { pending.swap_remove(i); continue; }
                            Ok(_) => false,
                            Err(e) if e.kind() == ErrorKind::WouldBlock => false,
                            Err(_) => { pending.swap_remove(i); continue; }
                        };
                        if ready {
                            let (socket, _) = pending.swap_remove(i);
                            if socket.set_nonblocking(false).is_ok() {
                                if let Err(mpsc::TrySendError::Disconnected(_)) = tx.try_send(socket) {
                                    return;
                                }
                            }
                        } else if accepted.elapsed() >= FIRST_PACKET_TIMEOUT {
                            pending.swap_remove(i);
                        } else {
                            i += 1;
                        }
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            })
            .map_err(|e| format!("启动数据监听失败：{e}"))?;
        let _ = crate::tailscale::local_ips();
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

#[cfg(test)]
mod listener_tests {
    use super::*;

    #[test]
    fn capture_backpressure_ignores_small_interactive_packets() {
        let (tx, rx) = mpsc::sync_channel(OUTBOX_CAP);
        let out = Outbox::new(tx, Arc::default(), Arc::default());
        out.send_raw(Kind::Control, b"control").unwrap();
        out.send_raw(Kind::Input, b"input").unwrap();
        assert!(!out.capture_backpressured());

        out.send_raw(Kind::Video, b"video").unwrap();
        assert!(!out.capture_backpressured());
        out.send_raw(Kind::FileChunk, b"file").unwrap();
        assert!(out.capture_backpressured());
        for _ in 0..3 { rx.recv().unwrap(); }
        assert!(!out.capture_backpressured());
    }

    #[test]
    fn stalled_bulk_does_not_own_the_input_send_lock() {
        let (tx, rx) = mpsc::sync_channel(OUTBOX_CAP);
        let key = [23; 32];
        let closer = Arc::new(AtomicBool::new(false));
        let out = Outbox::new(tx, Arc::new(Mutex::new(Some(Cipher::new(&key, true)))), closer.clone());
        for _ in 0..SEND_LIMITS[SendClass::Bulk as usize] {
            out.send_raw(Kind::FileChunk, b"bulk").unwrap();
        }
        let bulk_out = out.clone();
        let (bulk_done, bulk_result) = mpsc::channel();
        let bulk_sender = thread::spawn(move || {
            bulk_done.send(bulk_out.send_raw(Kind::FileChunk, b"more bulk")).unwrap();
        });
        assert!(bulk_result.recv_timeout(Duration::from_millis(50)).is_err());
        let (input_done, input_result) = mpsc::channel();
        let input_sender = thread::spawn(move || {
            input_done.send((|| {
                out.try_send_raw(Kind::FileOffer, b"offer")?;
                out.try_send_raw(Kind::Terminal, b"open")?;
                out.send_raw(Kind::Input, b"down")?;
                out.send_raw(Kind::Input, b"up")
            })()).unwrap();
        });
        let result = input_result.recv_timeout(Duration::from_secs(2));
        // Shut down waiting producers before checking assertions.
        closer.store(true, Ordering::Release);
        bulk_sender.join().unwrap();
        input_sender.join().unwrap();
        assert!(bulk_result.recv().unwrap().is_err());
        result.unwrap().unwrap();
        let mut cipher = Cipher::new(&key, false);
        let mut inputs = Vec::new();
        for packet in rx.try_iter() {
            let (kind, payload, _) = take_frame(&packet.bytes).unwrap().unwrap();
            let plain = cipher.decrypt(payload).unwrap();
            if kind == Kind::Input { inputs.push(plain); }
        }
        assert_eq!(inputs, [b"down".to_vec(), b"up".to_vec()]);
    }

    #[test]
    fn reader_preserves_order_and_reassembles_the_unread_suffix() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let mut conn = Conn::adopt(stream, Path::Lan);
        let key = [7; 32];
        conn.enable_e2ee(&key, false);
        let mut cipher = Cipher::new(&key, true);
        let mut packet = |payload: &[u8]| encode(Kind::Input, &cipher.encrypt(payload));
        let mut first_read = packet(b"first");
        first_read.extend(packet(b"second"));
        let tail = packet(b"split payload");
        first_read.extend_from_slice(&tail[..7]);
        peer.write_all(&first_read).unwrap();

        let timeout = Duration::from_secs(2);
        for expected in [b"first".as_slice(), b"second".as_slice()] {
            assert_eq!(conn.recv_timeout(timeout).unwrap(), (Kind::Input, expected.to_vec()));
        }
        assert!(conn.try_recv().is_none());
        peer.write_all(&tail[7..]).unwrap();
        assert_eq!(conn.recv_timeout(timeout).unwrap(), (Kind::Input, b"split payload".to_vec()));
        conn.close();
    }

    #[test]
    fn idle_parallel_candidate_does_not_take_the_auth_slot() {
        let listener = Listener::bind(0).unwrap();
        let addr = SocketAddr::from(([127, 0, 0, 1], listener.port));
        let _idle = TcpStream::connect(addr).unwrap();
        let mut viewer = TcpStream::connect(addr).unwrap();
        let auth = Msg::Auth(qzoj_proto::Auth {
            session: 7,
            digest: [0; 32],
            viewer_name: "test viewer".into(),
            viewer_platform: qzoj_proto::Platform::current(),
            codecs: qzoj_proto::CODEC_JPEG,
        }).encode().unwrap();
        viewer.write_all(&auth).unwrap();
        let mut chosen = listener.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(chosen.peer_addr().unwrap().port(), viewer.local_addr().unwrap().port());
        chosen.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut forwarded = vec![0; auth.len()];
        chosen.read_exact(&mut forwarded).unwrap();
        assert_eq!(forwarded, auth);
        assert!(listener.accept().is_none());
    }
}
