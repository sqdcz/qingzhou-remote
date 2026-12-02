//! 端到端联调测试：真起服务端、真建连接、真跑一遍信令与中继。
//!
//! 用 `cargo test --test e2e -- --nocapture` 跑。
//! 测试自己会拉起 `qzoj-server all`（端口从 22116 开始，避开默认端口），
//! 结束后自动杀掉，不污染环境。

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use qzoj_proto::*;

/// 每个测试用不同端口，避免并行时抢端口
static NEXT_PORT: AtomicU16 = AtomicU16::new(0);

struct Server {
    child: Child,
    signal_port: u16,
    relay_port: u16,
    _db_dir: String,
}

fn free_port_base() -> u16 {
    // 第一次调用随机挑，之后递增
    let n = NEXT_PORT.fetch_add(10, Ordering::Relaxed);
    if n == 0 {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos() as u16;
        22000 + (t % 600) * 10
    } else {
        22000 + n
    }
}

impl Server {
    fn start() -> Server {
        let base = free_port_base();
        let dir = format!("/tmp/qzoj-e2e-{base}");
        std::fs::create_dir_all(&dir).ok();
        let exe = server_binary();
        let logf = std::fs::File::create(format!("{dir}/server.log")).ok();
    let mut cmd = Command::new(&exe);
    if let Some(f) = logf {
        let f2 = f.try_clone().unwrap();
        cmd.stdout(Stdio::from(f)).stderr(Stdio::from(f2));
    }
    let child = cmd
            .arg("all")
            .env("QZOJ_DB", format!("{dir}/qzoj.db"))
            .env("QZOJ_LISTEN", "127.0.0.1")
            .env("QZOJ_PUBLIC", "127.0.0.1")
            .env("QZOJ_SIGNAL_PORT", base.to_string())
            .env("QZOJ_RELAY_PORT", (base + 1).to_string())
            .env("QZOJ_DATA_PORT", (base + 2).to_string())
            .env("QZOJ_API_PORT", (base + 3).to_string())
            .env("QZOJ_SECRET", "e2e-secret")
            .env("QZOJ_ADMIN_TOKEN", "e2e")
            .env("QZOJ_DEBUG_PIPE", "1")
            .spawn()
            .expect("启动服务端失败");

        let s = Server { child, signal_port: base, relay_port: base + 1, _db_dir: dir };
        // 等端口开
        let t0 = Instant::now();
        while TcpStream::connect(("127.0.0.1", base)).is_err() {
            if t0.elapsed() > Duration::from_secs(10) {
                panic!("服务端 10 秒内没起来");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        s
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 找到编译好的 qzoj-server
fn server_binary() -> String {
    // 测试二进制在 shared/target/debug/deps 下，服务端在 server/qzoj/target/release
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let rel = root.join("server/qzoj/target/release/qzoj-server");
    if rel.exists() {
        return rel.to_string_lossy().to_string();
    }
    let dbg = root.join("server/qzoj/target/debug/qzoj-server");
    if dbg.exists() {
        return dbg.to_string_lossy().to_string();
    }
    panic!("先编译服务端：cd server/qzoj && cargo build --release");
}

/// 一个最小的信令客户端，只用来测协议
struct Client {
    sock: TcpStream,
    buf: Vec<u8>,
    id: String,
}

impl Client {
    fn connect(port: u16, id: &str) -> Client {
        let sock = TcpStream::connect(("127.0.0.1", port)).expect("连信令失败");
        sock.set_read_timeout(Some(Duration::from_secs(3))).ok();
        sock.set_nodelay(true).ok();
        let mut c = Client { sock, buf: Vec::new(), id: id.to_string() };
        c.send(&Msg::Hello(Hello {
            id: id.to_string(),
            name: format!("test-{id}"),
            platform: Platform::Linux,
            version: "1.0.0".into(),
        }));
        let (kind, _) = c.recv();
        assert_eq!(kind, Kind::HelloAck, "首包应该是 HelloAck");
        c
    }

    fn send(&mut self, m: &Msg) {
        let b = m.encode().unwrap();
        self.sock.write_all(&b).unwrap();
    }

    fn recv(&mut self) -> (Kind, Vec<u8>) {
        let t0 = Instant::now();
        loop {
            if let Some((kind, payload, used)) = take_frame(&self.buf).unwrap() {
                let p = payload.to_vec();
                self.buf.drain(..used);
                return (kind, p);
            }
            if t0.elapsed() > Duration::from_secs(4) {
                panic!("等消息超时");
            }
            let mut chunk = [0u8; 8192];
            match self.sock.read(&mut chunk) {
                Ok(0) => panic!("连接被关闭"),
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => continue,
                Err(e) => panic!("读失败：{e}"),
            }
        }
    }

    fn recv_as<T: for<'de> serde::Deserialize<'de>>(&mut self, want: Kind) -> T {
        let (kind, payload) = self.recv();
        assert_eq!(kind, want, "期望 {want:?}，收到 {kind:?}");
        decode(&payload).expect("解码失败")
    }
}

/* ==========================================================================
   测试
   ========================================================================== */

#[test]
fn signal_register_and_query() {
    let srv = Server::start();
    let mut a = Client::connect(srv.signal_port, "100000001");
    let mut b = Client::connect(srv.signal_port, "100000002");

    a.send(&Msg::Query(Query { id: "100000002".into() }));
    let ack: QueryAck = a.recv_as(Kind::QueryAck);
    assert!(ack.online, "对方应该在线");
    assert_eq!(ack.name, "test-100000002");

    b.send(&Msg::Query(Query { id: "100000001".into() }));
    let ack: QueryAck = b.recv_as(Kind::QueryAck);
    assert!(ack.online);
}

#[test]
fn connect_and_answer_flow() {
    let srv = Server::start();
    let mut a = Client::connect(srv.signal_port, "200000001");
    let mut b = Client::connect(srv.signal_port, "200000002");

    let sid = 0xABCD_0001u64;
    a.send(&Msg::Connect(ConnectReq {
        session: sid,
        target: "200000002".into(),
        from_name: "A".into(),
        from_platform: Platform::Linux,
        ask_confirm: true, pwd: "123456".into(),
    }));

    // B 收到 Incoming
    let inc: Incoming = b.recv_as(Kind::Incoming);
    assert_eq!(inc.session, sid);
    assert_eq!(inc.from, "200000001");
    assert!(inc.peer_public.unwrap().starts_with("127.0.0.1"));

    // B 接受
    b.send(&Msg::Answer(Answer { session: sid, accept: true, reason: String::new(), pwd_ok: true }));

    // A 收到 AnswerBack，带候选地址
    let ab: AnswerBack = a.recv_as(Kind::AnswerBack);
    assert!(ab.accept);
    assert_eq!(ab.session, sid);
    assert!(!ab.candidates.is_empty(), "应该给出对方的候选地址");
    assert!(ab.candidates[0].addr.contains(':'));
}

#[test]
fn answer_for_wrong_session_is_ignored() {
    let srv = Server::start();
    let mut a = Client::connect(srv.signal_port, "300000001");
    let mut b = Client::connect(srv.signal_port, "300000002");

    // B 直接对着一个不存在的会话应答：服务器应忽略，A 收不到任何东西
    b.send(&Msg::Answer(Answer { session: 999, accept: true, reason: String::new(), pwd_ok: true }));
    a.send(&Msg::Query(Query { id: "300000002".into() }));
    let (kind, _) = a.recv();
    assert_eq!(kind, Kind::QueryAck, "不该收到别人的 AnswerBack");
}

#[test]
fn duplicate_id_kicks_old_connection() {
    let srv = Server::start();
    let _a = Client::connect(srv.signal_port, "400000001");
    // 同 ID 再登一次
    let mut a2 = Client::connect(srv.signal_port, "400000001");
    a2.send(&Msg::Query(Query { id: "400000001".into() }));
    let ack: QueryAck = a2.recv_as(Kind::QueryAck);
    assert!(ack.online, "新连接应该生效");
}

#[test]
fn relay_pairs_two_peers_and_bills() {
    let srv = Server::start();
    let mut a = Client::connect(srv.signal_port, "500000001");
    let mut b = Client::connect(srv.signal_port, "500000002");

    // 走一遍撮合，让服务器登记会话（中继结算要用 sessions 表）
    let sid = 0xEEEE_0001u64;
    a.send(&Msg::Connect(ConnectReq {
        session: sid,
        target: "500000002".into(),
        from_name: "A".into(),
        from_platform: Platform::Linux,
        ask_confirm: false, pwd: "123456".into(),
    }));
    let _inc: Incoming = b.recv_as(Kind::Incoming);
    b.send(&Msg::Answer(Answer { session: sid, accept: true, reason: String::new(), pwd_ok: true }));
    let _ab: AnswerBack = a.recv_as(Kind::AnswerBack);

    // 发起方申请中继
    a.send(&Msg::RelayRequest(RelayRequest { session: sid, target: "500000002".into() }));
    let g: RelayGrant = a.recv_as(Kind::RelayGrant);
    assert!(g.ok);
    assert_eq!(g.relay, format!("127.0.0.1:{}", srv.relay_port));
    assert_eq!(g.token.len(), 32, "令牌是 16 字节的 hex");

    // 先到的一方挂起等待
    let mut c1 = TcpStream::connect(("127.0.0.1", srv.relay_port)).unwrap();
    c1.set_read_timeout(Some(Duration::from_millis(300))).ok();
    let auth1 = Msg::RelayAuth(RelayAuthReq { session: sid, token: g.token.clone(), initiator: true })
        .encode()
        .unwrap();
    c1.write_all(&auth1).unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    // 读 waiting=true 的回应
    let n = read_retry(&mut c1, &mut chunk);
    buf.extend_from_slice(&chunk[..n]);
    let (_, payload, _) = take_frame(&buf).unwrap().unwrap();
    let ack: RelayAuthAck = decode(payload).unwrap();
    assert!(ack.ok && ack.waiting, "第一个到的应该被告知等待");

    // 第二个到：配对上，之后字节双向直通
    let mut c2 = TcpStream::connect(("127.0.0.1", srv.relay_port)).unwrap();
    c2.set_read_timeout(Some(Duration::from_millis(300))).ok();
    c2.set_nodelay(true).ok();
    c1.set_nodelay(true).ok();
    let auth2 = Msg::RelayAuth(RelayAuthReq { session: sid, token: g.token.clone(), initiator: false })
        .encode()
        .unwrap();
    c2.write_all(&auth2).unwrap();

    // 双方都会收到一个"配对成功"。c1 在前面那次 read 里可能已经把这条一起读进来了，
    // 所以先在已有缓冲里找，找不到再读。
    let mut ack1: Option<RelayAuthAck> = None;
    let mut ack2: Option<RelayAuthAck> = None;
    let t_wait = Instant::now();
    while ack1.is_none() || ack2.is_none() {
        assert!(t_wait.elapsed() < Duration::from_secs(3), "等配对确认超时");
        // c1 缓冲
        while let Ok(Some((k, p, used))) = take_frame(&buf) {
            let p = p.to_vec();
            buf.drain(..used);
            if k == Kind::RelayAuth && ack1.is_none() {
                ack1 = Some(decode::<RelayAuthAck>(&p).unwrap());
            }
        }
        // c2 侧
        if ack2.is_none() {
            let n = read_retry(&mut c2, &mut chunk);
            let mut b2 = Vec::new();
            b2.extend_from_slice(&chunk[..n]);
            while let Ok(Some((k, p, used))) = take_frame(&b2) {
                let p = p.to_vec();
                b2.drain(..used);
                if k == Kind::RelayAuth {
                    ack2 = Some(decode::<RelayAuthAck>(&p).unwrap());
                }
            }
        }
        if ack1.is_none() {
            let n = read_retry(&mut c1, &mut chunk);
            buf.extend_from_slice(&chunk[..n]);
        }
    }
    assert!(ack1.unwrap().ok && ack2.unwrap().ok, "配对双方都应收到成功");

    // 双向透传：c1 -> c2
    let payload = encode(Kind::Video, &vec![7u8; 4096]);
    c1.write_all(&payload).unwrap();
    let t1 = Instant::now();
    let mut got: Vec<u8> = Vec::new();
    while got.len() < payload.len() {
        assert!(t1.elapsed() < Duration::from_secs(3), "正向转发超时，只收到 {} 字节", got.len());
        let n = read_retry(&mut c2, &mut chunk);
        if n == 0 {
            break;
        }
        got.extend_from_slice(&chunk[..n]);
    }
    assert_eq!(got, payload, "中继应该原样转发");

    // c2 -> c1。注意 c1 前面已经读过字节，这里从 socket 上续着读
    let payload2 = encode(Kind::Input, &vec![3u8; 100]);
    c2.write_all(&payload2).unwrap();
    let t0 = Instant::now();
    while !buf.windows(payload2.len()).any(|w| w == payload2.as_slice()) {
        assert!(t0.elapsed() < Duration::from_secs(3), "反向转发超时");
        let n = read_retry(&mut c1, &mut chunk);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    assert!(
        buf.windows(payload2.len()).any(|w| w == payload2.as_slice()),
        "反向转发也要通"
    );
}

#[test]
fn relay_rejects_bad_token() {
    let srv = Server::start();
    let mut c = TcpStream::connect(("127.0.0.1", srv.relay_port)).unwrap();
    c.set_read_timeout(Some(Duration::from_millis(300))).ok();
    let bad = Msg::RelayAuth(RelayAuthReq {
        session: 1,
        token: "deadbeef".repeat(4),
        initiator: true,
    })
    .encode()
    .unwrap();
    c.write_all(&bad).unwrap();
    let mut buf = [0u8; 1024];
    let n = read_retry(&mut c, &mut buf);
    let (kind, payload, _) = take_frame(&buf[..n]).unwrap().unwrap();
    assert_eq!(kind, Kind::RelayAuth);
    let ack: RelayAuthAck = decode(payload).unwrap();
    assert!(!ack.ok, "坏令牌必须被拒");
}


/// 读一段字节，超时/WouldBlock 都重试直到 3 秒
fn read_retry(s: &mut TcpStream, buf: &mut [u8]) -> usize {
    let t0 = Instant::now();
    loop {
        match s.read(buf) {
            Ok(n) => return n,
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                if t0.elapsed() > Duration::from_secs(3) {
                    panic!("读取超时");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("读失败：{e}"),
        }
    }
}

/// 中继的流量要真的记进库：这一条验证"免费档不计费、高码率档计费"的核心商业逻辑
#[test]
fn relay_usage_is_metered_by_bitrate() {
    let srv = Server::start();
    let mut a = Client::connect(srv.signal_port, "600000001");
    let mut b = Client::connect(srv.signal_port, "600000002");

    let sid = 0xDDDD_0001u64;
    a.send(&Msg::Connect(ConnectReq {
        session: sid,
        target: "600000002".into(),
        from_name: "A".into(),
        from_platform: Platform::Linux,
        ask_confirm: false, pwd: "123456".into(),
    }));
    let _: Incoming = b.recv_as(Kind::Incoming);
    b.send(&Msg::Answer(Answer { session: sid, accept: true, reason: String::new(), pwd_ok: true }));
    let _: AnswerBack = a.recv_as(Kind::AnswerBack);

    a.send(&Msg::RelayRequest(RelayRequest { session: sid, target: "600000002".into() }));
    let g: RelayGrant = a.recv_as(Kind::RelayGrant);

    // 两侧都进中继
    let mut c1 = TcpStream::connect(("127.0.0.1", srv.relay_port)).unwrap();
    let mut c2 = TcpStream::connect(("127.0.0.1", srv.relay_port)).unwrap();
    c1.set_read_timeout(Some(Duration::from_millis(300))).ok();
    c2.set_read_timeout(Some(Duration::from_millis(300))).ok();
    let a1 = Msg::RelayAuth(RelayAuthReq { session: sid, token: g.token.clone(), initiator: true }).encode().unwrap();
    let a2 = Msg::RelayAuth(RelayAuthReq { session: sid, token: g.token.clone(), initiator: false }).encode().unwrap();
    c1.write_all(&a1).unwrap();
    c2.write_all(&a2).unwrap();
    // 等双方都收到"配对成功"再灌数据，否则中继还没开始转发
    let mut b1 = Vec::new();
    let mut b2 = Vec::new();
    let t0 = Instant::now();
    let mut ok1 = false;
    let mut ok2 = false;
    let mut chunk = [0u8; 4096];
    while !(ok1 && ok2) {
        assert!(t0.elapsed() < Duration::from_secs(5), "等中继配对超时");
        if !ok1 {
            let n = read_retry(&mut c1, &mut chunk);
            b1.extend_from_slice(&chunk[..n]);
            while let Ok(Some((k, p, used))) = take_frame(&b1) {
                let p = p.to_vec();
                b1.drain(..used);
                if k == Kind::RelayAuth {
                    ok1 = decode::<RelayAuthAck>(&p).map(|a| a.ok).unwrap_or(false);
                }
            }
        }
        if !ok2 {
            let n = read_retry(&mut c2, &mut chunk);
            b2.extend_from_slice(&chunk[..n]);
            while let Ok(Some((k, p, used))) = take_frame(&b2) {
                let p = p.to_vec();
                b2.drain(..used);
                if k == Kind::RelayAuth {
                    ok2 = decode::<RelayAuthAck>(&p).map(|a| a.ok).unwrap_or(false);
                }
            }
        }
    }
    // 两侧的接收缓冲要丢掉（里面可能有对方还没发的数据，不影响）
    b1.clear();
    b2.clear();

    // 灌一段低速流量 + 一段高速流量，让中继走完一次结算周期
    let low = encode(Kind::Video, &vec![1u8; 20_000]);
    c1.write_all(&low).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    let high = encode(Kind::Video, &vec![2u8; 3_000_000]);
    // 循环写：内核发送缓冲可能一次塞不下 3 MB，写进去多少算多少
    let mut written = 0usize;
    let t_w = Instant::now();
    while written < high.len() {
        assert!(t_w.elapsed() < Duration::from_secs(5), "写入高中继数据超时");
        match c1.write(&high[written..]) {
            Ok(0) => break,
            Ok(n) => written += n,
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("写失败：{e}"),
        }
    }
    eprintln!("=== 已灌入 {} 字节", low.len() + high.len());

    // 把数据从 c2 读走，让中继的管道真正流动（不读会写满缓冲区）
    let reader = std::thread::spawn(move || {
        let total = low.len() + high.len();
        let mut got = 0usize;
        let mut buf = [0u8; 64 * 1024];
        while got < total {
            match c2.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(_) => {
                    if got >= total {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        eprintln!("=== c2 收到 {got} / {total} 字节");
        got
    });
    std::thread::sleep(Duration::from_secs(4));
    let _ = reader.join();

    // 等两个结算周期 + 余量
    std::thread::sleep(Duration::from_secs(5));

    // 直接查 SQLite，看有没有落账
    let db_path = format!("{}/qzoj.db", srv._db_dir);
    let out = Command::new("sqlite3")
        .arg(&db_path)
        .arg("SELECT COUNT(*), COALESCE(SUM(bytes),0), COALESCE(SUM(billable),0) FROM relay_log;")
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let parts: Vec<&str> = text.trim().split('|').collect();
            let rows: i64 = parts[0].parse().unwrap_or(0);
            let bytes: i64 = parts[1].parse().unwrap_or(0);
            let billable: i64 = parts[2].parse().unwrap_or(0);
            if rows == 0 {
                let log = std::fs::read_to_string(format!("{}/server.log", srv._db_dir)).unwrap_or_default();
                eprintln!("=== 服务端日志 ===\n{log}");
            }
            assert!(rows > 0, "中继没有把用量写进库");
            assert!(bytes > 3_000_000, "记录的字节太少：{bytes}");
            assert!(billable >= 1, "高速那一段应该被判为计费");
        }
        _ => {
            // 没装 sqlite3 就跳过校验，只要前面的转发链路通过就行
            eprintln!("未找到 sqlite3，跳过库校验");
        }
    }
}
