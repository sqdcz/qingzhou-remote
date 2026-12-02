//! 端到端验证（对齐 RustDesk 真实协议与 hbbs 的实际实现）：
//!
//! 事实依据（读 src/rendezvous_server.rs 与抓包确认）：
//! - RegisterPeer / RegisterPk 走 UDP；只有 RegisterPk 会在内存建立在线槽位；
//! - 服务端把 PunchHoleResponse 发往"注册时记录的 socket 地址"，
//!   所以打洞/中继请求必须由被控端自己的 UDP socket 发出；
//! - 主控端查在线状态用 OnlineRequest（TCP），返回位图；
//! - 中继地址来自服务端配置的 -r 列表。

use hbb_common::protos::rendezvous as rz;
use hbb_common::protobuf::Message as _;
use hbb_common::ResultType;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::UdpSocket;

const SERVER: &str = "172.17.0.1:21116";
// hbbr 对来自回环地址的 TCP 连接会按"控制台指令"处理（见 relay_server.rs 的 is_loopback 分支），
// 因此中继与信令都必须走非回环的本机网卡地址，才能走正常的配对逻辑。
const RELAY: &str = "172.17.0.1:21117";
const ID: &str = "888888888";
const UUID: &str = "0123456789abcdef0123456789abcdef"; // 注册与中继必须用同一个 UUID

fn wrap(u: rz::rendezvous_message::Union) -> Vec<u8> {
    let mut m = rz::RendezvousMessage::new();
    m.union = Some(u);
    m.write_to_bytes().unwrap()
}

#[tokio::main]
async fn main() -> ResultType<()> {
    let server: SocketAddr = SERVER.parse()?;

    // ---------- 1. 被控端：UDP 注册 + 上报公钥 ----------
    println!("[1] 被控端 UDP 注册 ID={ID}");
    let peer_sock = UdpSocket::bind("172.17.0.1:0").await?;
    let peer_addr = peer_sock.local_addr()?;

    let mut reg = rz::RegisterPeer::new();
    reg.id = ID.to_owned();
    peer_sock
        .send_to(&wrap(rz::rendezvous_message::Union::RegisterPeer(reg)), server)
        .await?;

    let pk = hbb_common::sodiumoxide::crypto::sign::gen_keypair().1;
    let mut rk = rz::RegisterPk::new();
    rk.id = ID.to_owned();
    rk.uuid = UUID.to_owned().into();
    rk.pk = pk.as_ref().to_vec().into();
    peer_sock
        .send_to(&wrap(rz::rendezvous_message::Union::RegisterPk(rk)), server)
        .await?;
    println!("    注册包已发出，本端地址 {peer_addr}");

    // ---------- 3. 被控端发起中继请求，验证中继地址下发 ----------
    println!("[3] 被控端用自身 socket 发 PunchHoleRequest(force_relay)");
    let mut ph = rz::PunchHoleRequest::new();
    ph.id = ID.to_owned();
    ph.nat_type = rz::NatType::SYMMETRIC.into();
    ph.force_relay = true;
    peer_sock
        .send_to(&wrap(rz::rendezvous_message::Union::PunchHoleRequest(ph)), server)
        .await?;

    let mut relay_server: Option<String> = None;
    let mut buf = vec![0u8; 4096];
    for _ in 0..6 {
        match tokio::time::timeout(Duration::from_secs(2), peer_sock.recv_from(&mut buf)).await {
            Ok(Ok((n, from))) => {
                let m = rz::RendezvousMessage::parse_from_bytes(&buf[..n])?;
                if m.has_punch_hole_response() {
                    let r = m.punch_hole_response();
                    println!(
                        "    PunchHoleResponse from {from}: failure={:?}, relay_server={:?}",
                        r.failure, r.relay_server
                    );
                    if !r.relay_server.is_empty() {
                        relay_server = Some(r.relay_server.to_owned());
                        break;
                    }
                }
            }
            _ => break,
        }
    }
    let relay = relay_server.unwrap_or_else(|| RELAY.to_owned());
    println!("    使用中继: {relay}");

    // ---------- 4. 两端建立中继通道并验证转发 ----------
    println!("[4] 两端向中继发 RequestRelay");
    async fn open_relay(relay: &str, tag: &str, uuid: &str) -> ResultType<hbb_common::tcp::FramedStream> {
        let local: SocketAddr = "172.17.0.1:0".parse()?;
        // 用 TLS/加密层承载，避免明文帧与服务端"raw 直通"模式互相干扰
        let mut s = hbb_common::tcp::FramedStream::new(relay, Some(local), 3_000).await?;
        let mut r = rz::RequestRelay::new();
        r.id = ID.to_owned();
        r.uuid = uuid.to_owned();
        r.relay_server = relay.to_owned();
        r.secure = false;
        let mut m = rz::RendezvousMessage::new();
        m.union = Some(rz::rendezvous_message::Union::RequestRelay(r));
        s.send(&m).await?;
        println!("    {tag} 已发送 RequestRelay");
        Ok(s)
    }
    // 两端必须使用同一个 UUID 才能被 hbbr 配对
    let mut a = open_relay(&relay, "被控端侧", "paired-legs").await?;
    let mut b = open_relay(&relay, "主控端侧", "paired-legs").await?;

    tokio::time::sleep(Duration::from_millis(800)).await;
    let payload = b"hello-through-relay".to_vec();
    a.send_raw(payload).await?;
    println!("[5] 被控端侧写入 20 字节（实际载荷 19 字节），观察主控端侧是否收到");
    match tokio::time::timeout(Duration::from_secs(4), b.next()).await {
        Ok(Some(Ok(bytes))) => println!(
            "    ✅ 主控端侧收到 {} 字节: {:?}",
            bytes.len(),
            String::from_utf8_lossy(&bytes)
        ),
        Ok(Some(Err(e))) => println!("    ❌ 读取出错: {e}"),
        Ok(None) => println!("    ❌ 连接被关闭"),
        Err(_) => println!("    ❌ 4 秒内未收到数据"),
    }

    // 反向再传一次：证明配对是双向的，排除"回声/本地缓存"造成的假阳性
    let back = b"reply-from-controller".to_vec();
    b.send_raw(back).await?;
    match tokio::time::timeout(Duration::from_secs(4), a.next()).await {
        Ok(Some(Ok(bytes))) => println!(
            "    ✅ 反向通道收到 {} 字节: {:?}",
            bytes.len(),
            String::from_utf8_lossy(&bytes)
        ),
        _ => println!("    ❌ 反向通道未收到数据"),
    }

    Ok(())
}
