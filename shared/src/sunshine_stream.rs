//! Session-scoped GameStream transport. Addresses never cross the wire.
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub const HTTP_PORT: u16 = 47989;
const TCP: &[u16] = &[47984, HTTP_PORT, 48010];
const UDP: &[u16] = &[47998, 47999, 48000, 48002, 48010];
const LOOP: Ipv4Addr = Ipv4Addr::LOCALHOST;
const HELLO: u8 = 1;
const READY: u8 = 2;
const OPEN: u8 = 3;
const DATA: u8 = 4;
const FIN: u8 = 5;
const CLOSE: u8 = 6;
const DATAGRAM: u8 = 7;
const MAGIC: &[u8] = b"QZS1";
const HEADER: usize = 11;
pub const MAX_PACKET: usize = HEADER + 65_507;
const MAX_TCP: usize = 32;
const QUEUE: usize = 32;
const CONTROL_RESERVE: usize = 4;
const UDP_BATCH: usize = 16;
const CHUNK: usize = 16384;
const WAIT: Duration = Duration::from_secs(3);
const IDLE: Duration = Duration::from_secs(120);

type SendWire = Arc<dyn Fn(&[u8]) -> Result<(), String> + Send + Sync>;
type Reply = mpsc::Sender<Result<(), String>>;
enum Event {
    Start(Reply),
    Packet(Vec<u8>),
}
impl Event {
    fn is_datagram(&self) -> bool {
        matches!(self, Self::Packet(p) if p[4] == DATAGRAM)
    }
}

/// Each established viewer or explicitly authorized host owns one endpoint.
/// Only a local start request or a valid host-side HELLO creates its worker.
#[derive(Clone)]
pub struct Endpoint {
    host: bool,
    stop: Arc<AtomicBool>,
    send: SendWire,
    worker: Arc<Mutex<Option<Worker>>>,
}

struct Worker {
    thread: std::thread::JoinHandle<()>,
    tx: mpsc::SyncSender<Event>,
    submitted: usize,
    consumed: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}
impl Endpoint {
    pub fn new(
        host: bool,
        stop: Arc<AtomicBool>,
        send: impl Fn(&[u8]) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            host,
            stop,
            send: Arc::new(send),
            worker: Default::default(),
        }
    }
    fn submit(&self, event: Event, create: bool) -> Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err("会话已结束".into());
        }
        let mut slot = self.worker.lock().unwrap();
        if slot.as_ref().is_some_and(|w| w.thread.is_finished()) {
            *slot = None;
        }
        if slot.is_none() && create {
            let (tx, rx) = mpsc::sync_channel(QUEUE);
            let mut relay = Relay::new(self.host, self.send.clone());
            let stop = self.stop.clone();
            let cancelled = relay.cancelled.clone();
            let consumed = relay.consumed.clone();
            let thread = std::thread::Builder::new()
                .name("qz-sunshine".into())
                .spawn(move || relay.run(rx, stop))
                .map_err(|e| e.to_string())?;
            *slot = Some(Worker {
                thread,
                tx,
                submitted: 0,
                consumed,
                cancelled,
            });
        }
        let worker = slot.as_mut().ok_or("串流未启动")?;
        if worker.cancelled.load(Ordering::Acquire) {
            return Err("串流关闭中".into());
        }
        // Producers are serialized by the worker lock. Keep FIFO order and
        // leave room for reliable events even when media arrives in bursts.
        if event.is_datagram()
            && worker
                .submitted
                .wrapping_sub(worker.consumed.load(Ordering::Relaxed))
                >= QUEUE - CONTROL_RESERVE
        {
            return Ok(());
        }
        match worker.tx.try_send(event) {
            Ok(()) => {
                worker.submitted = worker.submitted.wrapping_add(1);
                Ok(())
            }
            Err(mpsc::TrySendError::Full(Event::Packet(p))) if p[4] == DATAGRAM => Ok(()),
            Err(mpsc::TrySendError::Full(Event::Start(_))) => {
                Err("串流正在处理数据，请稍后重试".into())
            }
            Err(_) => {
                worker.cancelled.store(true, Ordering::Release);
                Err("串流队列已满或连接已关闭".into())
            }
        }
    }
    pub fn start(&self) -> mpsc::Receiver<Result<(), String>> {
        let (tx, rx) = mpsc::channel();
        if let Err(e) = self.submit(Event::Start(tx.clone()), !self.host) {
            let _ = tx.send(Err(e));
        }
        rx
    }
    pub fn receive(&self, packet: Vec<u8>) {
        if !valid(&packet) {
            return;
        }
        let create = self.host && packet[4] == HELLO;
        let _ = self.submit(Event::Packet(packet), create);
    }
}

fn valid(p: &[u8]) -> bool {
    if !(HEADER..=MAX_PACKET).contains(&p.len()) || !p.starts_with(MAGIC) {
        return false;
    }
    let id = u32::from_be_bytes(p[5..9].try_into().unwrap());
    let port = u16::from_be_bytes(p[9..11].try_into().unwrap());
    match p[4] {
        HELLO | READY => id != 0 && port == 0 && p.len() == HEADER,
        OPEN => id != 0 && TCP.contains(&port) && p.len() == HEADER,
        DATA => id != 0 && port == 0 && (1..=CHUNK).contains(&(p.len() - HEADER)),
        FIN | CLOSE => id != 0 && port == 0 && p.len() == HEADER,
        DATAGRAM => id == 0 && UDP.contains(&port),
        _ => false,
    }
}
fn emit(send: &SendWire, op: u8, id: u32, port: u16, data: &[u8]) -> Result<(), String> {
    let mut p = Vec::with_capacity(HEADER + data.len());
    p.extend(MAGIC);
    p.push(op);
    p.extend(id.to_be_bytes());
    p.extend(port.to_be_bytes());
    p.extend(data);
    send(&p)
}
fn addr(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(LOOP, port)
}
struct Stream {
    socket: TcpStream,
    last: Instant,
    read_done: bool,
    write_done: bool,
    pending: std::collections::VecDeque<u8>,
}
impl Stream {
    fn new(socket: TcpStream) -> io::Result<Self> {
        socket.set_nodelay(true)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            last: Instant::now(),
            read_done: false,
            write_done: false,
            pending: Default::default(),
        })
    }
}
struct Datagram {
    socket: UdpSocket,
    client: Option<(SocketAddr, Instant)>,
    last: Instant,
}
#[derive(Default)]
struct Ports {
    listeners: Vec<(u16, TcpListener)>,
    udp: HashMap<u16, Datagram>,
}
impl Ports {
    fn bind(ip: Ipv4Addr) -> Result<Self, String> {
        let mut ports = Self::default();
        for &port in TCP {
            let s = TcpListener::bind((ip, port))
                .map_err(|e| format!("TCP {ip}:{port} 绑定失败：{e}"))?;
            s.set_nonblocking(true).map_err(|e| e.to_string())?;
            ports.listeners.push((port, s));
        }
        for &port in UDP {
            let s = UdpSocket::bind((ip, port))
                .map_err(|e| format!("UDP {ip}:{port} 绑定失败：{e}"))?;
            s.set_nonblocking(true).map_err(|e| e.to_string())?;
            ports.udp.insert(
                port,
                Datagram {
                    socket: s,
                    client: None,
                    last: Instant::now(),
                },
            );
        }
        Ok(ports)
    }
}
struct Relay {
    consumed: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
    host: bool,
    send: SendWire,
    active: bool,
    id: u32,
    pending: Option<(Reply, Instant, u32)>,
    ports: Ports,
    streams: HashMap<u32, Stream>,
    buffer: Vec<u8>,
    bind_ip: Ipv4Addr,
}
impl Relay {
    fn new(host: bool, send: SendWire) -> Self {
        Self {
            consumed: Arc::new(AtomicUsize::new(0)),
            cancelled: Arc::new(AtomicBool::new(false)),
            host,
            send,
            active: false,
            id: 0,
            pending: None,
            ports: Ports::default(),
            streams: HashMap::new(),
            buffer: vec![0; 65536],
            bind_ip: LOOP,
        }
    }
    fn run(&mut self, rx: mpsc::Receiver<Event>, stop: Arc<AtomicBool>) {
        let mut backlog = false;
        while !stop.load(Ordering::Acquire) && !self.cancelled.load(Ordering::Acquire) {
            let wait = if backlog {
                Duration::ZERO
            } else if self.active
                && (!self.host || !self.streams.is_empty() || !self.ports.udp.is_empty())
            {
                Duration::from_millis(1)
            } else {
                Duration::from_millis(100)
            };
            match rx.recv_timeout(wait) {
                Ok(first) => {
                    // Bound socket scan overhead without delaying TCP flushes
                    // or starving traffic in the opposite direction.
                    for event in std::iter::once(first).chain(rx.try_iter()).take(UDP_BATCH) {
                        if stop.load(Ordering::Acquire) || self.cancelled.load(Ordering::Acquire) {
                            return;
                        }
                        self.consumed.fetch_add(1, Ordering::Relaxed);
                        let media = event.is_datagram();
                        self.event(event);
                        if !media {
                            break;
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
            if self
                .pending
                .as_ref()
                .is_some_and(|(_, t, _)| t.elapsed() >= WAIT)
            {
                let (reply, _, _) = self.pending.take().unwrap();
                let _ = reply.send(Err("对端未确认 Sunshine 串流授权（旧版本或未授权）".into()));
            }
            if self.active && !stop.load(Ordering::Acquire) {
                backlog = self.poll(&stop);
            }
        }
    }
    fn next_id(&mut self) -> u32 {
        self.id = self.id.wrapping_add(1).max(1);
        self.id
    }
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(reply) => {
                if self.active {
                    let _ = reply.send(Ok(()));
                    return;
                }
                if self.pending.is_some() {
                    let _ = reply.send(Err("串流启动中".into()));
                    return;
                }
                let id = self.next_id();
                match emit(&self.send, HELLO, id, 0, &[]) {
                    Ok(()) => self.pending = Some((reply, Instant::now(), id)),
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            Event::Packet(p) => {
                let id = u32::from_be_bytes(p[5..9].try_into().unwrap());
                let port = u16::from_be_bytes(p[9..11].try_into().unwrap());
                let data = &p[HEADER..];
                match p[4] {
                    HELLO if self.host => {
                        self.active = true;
                        let _ = emit(&self.send, READY, id, 0, &[]);
                    }
                    READY
                        if !self.host
                            && self
                                .pending
                                .as_ref()
                                .is_some_and(|(_, t, i)| *i == id && t.elapsed() < WAIT) =>
                    {
                        let (reply, _, _) = self.pending.take().unwrap();
                        let result = Ports::bind(self.bind_ip).map(|ports| {
                            self.ports = ports;
                            self.active = true;
                        });
                        let _ = reply.send(result);
                    }
                    _ if !self.active => (),
                    OPEN if self.host => {
                        if self.streams.contains_key(&id) {
                            self.close(id);
                            return;
                        }
                        if self.streams.len() < MAX_TCP {
                            if let Ok(s) = TcpStream::connect_timeout(
                                &addr(port).into(),
                                Duration::from_millis(150),
                            )
                            .and_then(Stream::new)
                            {
                                self.streams.insert(id, s);
                                return;
                            }
                        }
                        self.close(id);
                    }
                    DATA => {
                        if let Some(s) = self.streams.get_mut(&id) {
                            if s.write_done || s.pending.len() + data.len() > CHUNK * 8 {
                                self.close(id);
                            } else {
                                s.pending.extend(data);
                            }
                        }
                    }
                    FIN => {
                        if let Some(s) = self.streams.get_mut(&id) {
                            s.write_done = true;
                            if s.pending.is_empty() {
                                let _ = s.socket.shutdown(Shutdown::Write);
                                if s.read_done {
                                    self.streams.remove(&id);
                                }
                            }
                        }
                    }
                    CLOSE => {
                        self.streams.remove(&id);
                    }
                    DATAGRAM => self.datagram(port, data),
                    _ => (),
                }
            }
        }
    }
    fn close(&mut self, id: u32) {
        self.streams.remove(&id);
        let _ = emit(&self.send, CLOSE, id, 0, &[]);
    }
    fn datagram(&mut self, port: u16, data: &[u8]) {
        if self.host {
            if !self.ports.udp.contains_key(&port) {
                let Ok(s) = UdpSocket::bind(addr(0)) else {
                    return;
                };
                if s.connect(addr(port)).is_err() || s.set_nonblocking(true).is_err() {
                    return;
                }
                self.ports.udp.insert(
                    port,
                    Datagram {
                        socket: s,
                        client: None,
                        last: Instant::now(),
                    },
                );
            }
            if let Some(d) = self.ports.udp.get_mut(&port) {
                d.last = Instant::now();
                let _ = d.socket.send(data);
            }
        } else if let Some(d) = self.ports.udp.get_mut(&port) {
            if let Some((peer, time)) = &mut d.client {
                if time.elapsed() < IDLE {
                    let _ = d.socket.send_to(data, *peer);
                    *time = Instant::now();
                }
            }
        }
    }
    fn poll(&mut self, stop: &AtomicBool) -> bool {
        let mut backlog = false;
        for (port, listener) in &self.ports.listeners {
            if let Ok((s, peer)) = listener.accept() {
                if !peer.ip().is_loopback() || self.streams.len() >= MAX_TCP {
                    continue;
                }
                self.id = self.id.wrapping_add(1).max(1);
                if let Ok(stream) = Stream::new(s) {
                    if emit(&self.send, OPEN, self.id, *port, &[]).is_ok() {
                        self.streams.insert(self.id, stream);
                    }
                }
            }
        }
        let send = &self.send;
        let buf = &mut self.buffer;
        self.streams.retain(|id, s| {
            let mut keep = s.last.elapsed() < IDLE;
            if keep && !s.pending.is_empty() {
                match s.socket.write(s.pending.as_slices().0) {
                    Ok(0) => keep = false,
                    Ok(n) => {
                        s.pending.drain(..n);
                        s.last = Instant::now();
                        if s.pending.is_empty() && s.write_done {
                            let _ = s.socket.shutdown(Shutdown::Write);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                    Err(_) => keep = false,
                }
            }
            if s.read_done && s.write_done && s.pending.is_empty() {
                return false;
            }
            if keep && !s.read_done {
                match s.socket.read(&mut buf[..CHUNK]) {
                    Ok(0) => {
                        s.read_done = true;
                        keep = emit(send, FIN, *id, 0, &[]).is_ok()
                            && (!s.write_done || !s.pending.is_empty());
                    }
                    Ok(n) => {
                        s.last = Instant::now();
                        keep = emit(send, DATA, *id, 0, &buf[..n]).is_ok();
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                    Err(_) => keep = false,
                }
            }
            if !keep && !(s.read_done && s.write_done) {
                let _ = emit(send, CLOSE, *id, 0, &[]);
            }
            keep
        });
        if self.host {
            self.ports.udp.retain(|_, d| d.last.elapsed() < IDLE);
        }
        for (&port, d) in &mut self.ports.udp {
            for i in 0..UDP_BATCH {
                if stop.load(Ordering::Acquire) || self.cancelled.load(Ordering::Acquire) {
                    return false;
                }
                let Ok((n, peer)) = d.socket.recv_from(buf) else {
                    break;
                };
                if !peer.ip().is_loopback() || n > 65507 {
                    continue;
                }
                if self.host {
                    if peer != SocketAddr::V4(addr(port)) {
                        continue;
                    }
                    d.last = Instant::now();
                } else {
                    if d.client
                        .is_some_and(|(bound, t)| bound != peer && t.elapsed() < IDLE)
                    {
                        continue;
                    }
                    d.client = Some((peer, Instant::now()));
                }
                let _ = emit(send, DATAGRAM, 0, port, &buf[..n]);
                // Revisit a busy socket after giving other ports and the wire a turn.
                backlog |= i + 1 == UDP_BATCH;
            }
        }
        backlog
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn rejects_unlisted_ports_and_unsolicited_host_open() {
        let stop = Arc::new(AtomicBool::new(false));
        let host = Endpoint::new(true, stop, |_| panic!("unsolicited reply"));
        let mut p = MAGIC.to_vec();
        p.push(OPEN);
        p.extend(1u32.to_be_bytes());
        p.extend(47990u16.to_be_bytes());
        assert!(!valid(&p));
        p[9..].copy_from_slice(&47989u16.to_be_bytes());
        assert!(valid(&p));
        host.receive(p);
        assert!(host.worker.lock().unwrap().is_none());
    }

    #[test]
    fn datagram_burst_leaves_room_for_reliable_events() {
        let (entered, ready) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let resume = Mutex::new(resume);
        let host = Endpoint::new(true, Arc::new(AtomicBool::new(false)), move |p| {
            assert_eq!(p[4], READY);
            entered.send(()).unwrap();
            resume.lock().unwrap().recv_timeout(WAIT).unwrap();
            Ok(())
        });
        let mut hello = MAGIC.to_vec();
        hello.push(HELLO);
        hello.extend(1u32.to_be_bytes());
        hello.extend(0u16.to_be_bytes());
        host.receive(hello.clone());
        ready.recv_timeout(WAIT).unwrap();
        let mut udp = hello.clone();
        udp[4] = DATAGRAM;
        udp[5..9].fill(0);
        udp[9..].copy_from_slice(&47998u16.to_be_bytes());
        for _ in 0..128 {
            host.receive(udp.clone());
        }
        hello[4] = FIN;
        host.receive(hello);
        let worker = host.worker.lock().unwrap().take().unwrap();
        let cancelled = worker.cancelled.swap(true, Ordering::AcqRel);
        release.send(()).unwrap();
        assert!(!cancelled, "UDP overload cancelled the bridge on FIN");
    }

    #[test]
    fn saturated_socket_requests_immediate_repoll() {
        let (tx, rx) = mpsc::channel();
        let mut relay = Relay::new(
            false,
            Arc::new(move |p| {
                tx.send(p[HEADER]).unwrap();
                Ok(())
            }),
        );
        let socket = UdpSocket::bind(addr(0)).unwrap();
        socket.set_nonblocking(true).unwrap();
        let target = socket.local_addr().unwrap();
        relay.ports.udp.insert(
            47998,
            Datagram {
                socket,
                client: None,
                last: Instant::now(),
            },
        );
        let sender = UdpSocket::bind(addr(0)).unwrap();
        for i in 0..=UDP_BATCH {
            sender.send_to(&[i as u8], target).unwrap();
        }
        let stop = AtomicBool::new(false);
        assert!(relay.poll(&stop));
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            (0..UDP_BATCH as u8).collect::<Vec<_>>()
        );
        assert!(!relay.poll(&stop));
        assert_eq!(rx.try_recv().unwrap(), UDP_BATCH as u8);
    }

    #[test]
    fn concurrent_tcp_half_close_udp_boundaries_conflict_and_release() {
        // Put the two ends on distinct loopback addresses on this one machine.
        let viewer_ip = Ipv4Addr::new(127, 0, 0, 2);
        let upstream = TcpListener::bind(addr(47989)).unwrap();
        upstream.set_nonblocking(true).unwrap();
        let media = UdpSocket::bind(addr(47998)).unwrap();
        media.set_read_timeout(Some(WAIT)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (to_host, host_rx) = mpsc::sync_channel(32);
        let (to_view, view_rx) = mpsc::sync_channel(32);
        let mut host = Relay::new(
            true,
            Arc::new(move |p| {
                to_view
                    .send(Event::Packet(p.to_vec()))
                    .map_err(|e| e.to_string())
            }),
        );
        let host_stop = stop.clone();
        let ht = thread::spawn(move || host.run(host_rx, host_stop));
        let mut view = Relay::new(
            false,
            Arc::new(move |p| {
                to_host
                    .send(Event::Packet(p.to_vec()))
                    .map_err(|e| e.to_string())
            }),
        );
        view.bind_ip = viewer_ip;
        let (tx, rx) = mpsc::channel();
        let conflict = UdpSocket::bind((viewer_ip, 48000)).unwrap();
        let (events, requests) = mpsc::sync_channel(32);
        // Forward viewer events and host replies to the same worker queue.
        let relay_tx = events.clone();
        let bridge = thread::spawn(move || {
            while let Ok(event) = view_rx.recv() {
                if relay_tx.send(event).is_err() {
                    break;
                }
            }
        });
        let view_stop = stop.clone();
        let vt = thread::spawn(move || view.run(requests, view_stop));
        events.send(Event::Start(tx.clone())).unwrap();
        assert!(rx
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap_err()
            .contains("48000"));
        drop(conflict);
        events.send(Event::Start(tx)).unwrap();
        rx.recv_timeout(WAIT).unwrap().unwrap();
        let mut clients = Vec::new();
        for byte in [0x11, 0x22] {
            let mut c = TcpStream::connect((viewer_ip, 47989)).unwrap();
            c.set_read_timeout(Some(WAIT)).unwrap();
            c.write_all(&[byte; 2048]).unwrap();
            c.shutdown(Shutdown::Write).unwrap();
            clients.push((byte, c));
        }
        for _ in 0..2 {
            let deadline = Instant::now() + WAIT;
            let (mut s, peer) = loop {
                match upstream.accept() {
                    Ok(pair) => break pair,
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(1))
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            assert!(peer.ip().is_loopback());
            s.set_nonblocking(false).unwrap();
            s.set_read_timeout(Some(WAIT)).unwrap();
            let mut data = Vec::new();
            s.read_to_end(&mut data).unwrap();
            assert_eq!(data.len(), 2048);
            s.write_all(&data).unwrap();
        }
        for (b, mut c) in clients {
            let mut data = Vec::new();
            c.read_to_end(&mut data).unwrap();
            assert_eq!(data, vec![b; 2048]);
        }
        let local = UdpSocket::bind(addr(0)).unwrap();
        local.set_read_timeout(Some(WAIT)).unwrap();
        let mut buf = [0; 2048];
        for data in [&b"PING"[..], &[42; 1400][..], &[][..]] {
            local.send_to(data, (viewer_ip, 47998)).unwrap();
            let (n, back) = media.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..n], data);
            media.send_to(data, back).unwrap();
            let (n, source) = local.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..n], data);
            assert_eq!(source, SocketAddrV4::new(viewer_ip, 47998).into());
        }
        let other = UdpSocket::bind(addr(0)).unwrap();
        other
            .send_to(b"foreign client", (viewer_ip, 47998))
            .unwrap();
        local.send_to(b"expected", (viewer_ip, 47998)).unwrap();
        let (n, back) = media.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"expected");
        other.send_to(b"foreign upstream", back).unwrap();
        media.send_to(b"expected reply", back).unwrap();
        let (n, _) = local.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"expected reply");
        stop.store(true, Ordering::Release);
        vt.join().unwrap();
        ht.join().unwrap();
        bridge.join().unwrap();
        Ports::bind(viewer_ip).unwrap();
    }
}
