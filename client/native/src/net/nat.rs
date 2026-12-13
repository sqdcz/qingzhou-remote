//! 跨网直连：把"公网地址:端口真的能连上"这件事件变成现实。
//!
//! 背景：服务端能告诉对方的只有"你观察到的公网 IP"，而 NAT 后面的
//! 21118 端口根本没被映射出去。对方拨这个地址，要么连到别人家的设备
//! （TCP 握手成功但对面不是轻舟，就是老版本那个"假直连"），
//! 要么直接被拒。所以跨网一直是靠中继兜底。
//!
//! 数据面走的是 TCP，UDP 打洞打通的端口对 TCP 没用。对 TCP 真正有效的
//! 只有两条路，这里都做了：
//!
//! 1. **端口映射（UPnP IGD）**：主动请求路由器把 21118 映射到公网。
//!    成功之后服务端给的 `公网IP:21118` 就真的能连上了。
//! 2. **IPv6 直连**：有公网 IPv6 时根本不需要穿透，双方直接互连。
//!    国内移动/电信宽带普遍下发公网 v6，这条路的成功率比打洞高得多。
//!
//! STUN 在这里只用来**探测**：问一句"我在公网上长什么样"，用于判断
//! NAT 类型、给界面显示"能不能直连"，不参与数据面。

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

/* ==========================================================================
   STUN：问公网"我长什么样"
   ========================================================================== */

const STUN_MAGIC: u32 = 0x2112_A442;
const STUN_BINDING_REQUEST: u16 = 0x0001;
const STUN_BINDING_SUCCESS: u16 = 0x0101;

/// 编一个 Binding Request。公开函数是为了单测能检查字节布局。
pub fn stun_request(tx_id: [u8; 12]) -> Vec<u8> {
    let mut v = Vec::with_capacity(20);
    v.extend_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
    v.extend_from_slice(&0u16.to_be_bytes()); // 属性总长
    v.extend_from_slice(&STUN_MAGIC.to_be_bytes());
    v.extend_from_slice(&tx_id);
    v
}

/// 解析 Binding Response，取出公网映射地址（只认 IPv4 的 XOR-MAPPED-ADDRESS）
pub fn stun_parse(resp: &[u8]) -> Option<SocketAddr> {
    if resp.len() < 20 {
        return None;
    }
    let ty = u16::from_be_bytes([resp[0], resp[1]]);
    if ty != STUN_BINDING_SUCCESS {
        return None;
    }
    let magic = u32::from_be_bytes([resp[4], resp[5], resp[6], resp[7]]);
    if magic != STUN_MAGIC {
        return None;
    }
    let alen = u16::from_be_bytes([resp[2], resp[3]]) as usize;
    let body = resp.get(20..20 + alen)?;

    let mut i = 0usize;
    while i + 4 <= body.len() {
        let at = u16::from_be_bytes([body[i], body[i + 1]]);
        let al = u16::from_be_bytes([body[i + 2], body[i + 3]]) as usize;
        let val = body.get(i + 4..i + 4 + al)?;
        // 0x0020 = XOR-MAPPED-ADDRESS，0x0001 = MAPPED-ADDRESS（老服务器）
        if at == 0x0020 || at == 0x0001 {
            if val.len() < 8 || val[1] != 0x01 {
                i += 4 + al + ((4 - al % 4) % 4);
                continue;
            }
            let raw_port = u16::from_be_bytes([val[2], val[3]]);
            let raw_ip = u32::from_be_bytes([val[4], val[5], val[6], val[7]]);
            let (port, ip) = if at == 0x0020 {
                (
                    raw_port ^ (STUN_MAGIC >> 16) as u16,
                    Ipv4Addr::from(raw_ip ^ STUN_MAGIC),
                )
            } else {
                (raw_port, Ipv4Addr::from(raw_ip))
            };
            return Some(SocketAddr::from((ip, port)));
        }
        // 属性按 4 字节对齐
        i += 4 + al + ((4 - al % 4) % 4);
    }
    None
}

/// 去哪问。按顺序试，第一个有回应就算数。
const STUN_SERVERS: &[&str] = &[
    "stun.qq.com:3478",
    "stun.miwifi.com:3478",
    "stun.l.google.com:19302",
];

/// 探测本机的公网映射地址。失败返回 `None`（网络不通或被防火墙拦了）。
pub fn stun_probe() -> Option<SocketAddr> {
    for srv in STUN_SERVERS {
        if let Some(a) = stun_probe_one(srv) {
            return Some(a);
        }
    }
    None
}

fn stun_probe_one(server: &str) -> Option<SocketAddr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.set_read_timeout(Some(Duration::from_millis(600))).ok()?;
    let tx_id = random_tx_id();
    let req = stun_request(tx_id);
    let dest: SocketAddr = server.to_socket_addrs_first()?;

    // 重传三次：UDP 丢包在国内很常见，问一次就放弃会误判成"没有公网"
    for _ in 0..3 {
        sock.send_to(&req, dest).ok()?;
        let mut buf = [0u8; 512];
        match sock.recv_from(&mut buf) {
            Ok((n, _)) => {
                // transaction id 必须对得上，否则是别的会话的回包
                if n >= 20 && buf[8..20] == tx_id {
                    if let Some(addr) = stun_parse(&buf[..n]) {
                        return Some(addr);
                    }
                }
            }
            Err(_) => continue,
        }
    }
    None
}

fn random_tx_id() -> [u8; 12] {
    // 不引随机库：时间戳 + 地址散一下足够做事务号
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut id = [0u8; 12];
    let a = now.to_be_bytes();
    let b = (now.rotate_left(29) ^ 0x9E37_79B9_7F4A_7C15).to_be_bytes();
    id[..8].copy_from_slice(&a);
    id[8..].copy_from_slice(&b[..4]);
    id
}

/// `to_socket_addrs` 取第一个结果的小工具
trait FirstAddr {
    fn to_socket_addrs_first(&self) -> Option<SocketAddr>;
}

impl FirstAddr for str {
    fn to_socket_addrs_first(&self) -> Option<SocketAddr> {
        use std::net::ToSocketAddrs;
        self.to_socket_addrs().ok()?.next()
    }
}

/* ==========================================================================
   IPv6：有公网 v6 就不用穿透
   ========================================================================== */

/// GetIpAddrTable returns a DWORD count and MIB_IPADDRROW records (5 DWORDs,
/// then two WORDs). Keep the buffer aligned, and ignore deleted/disconnected rows.
#[cfg(windows)]
fn interface_ipv4() -> Vec<Ipv4Addr> {
    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetIpAddrTable(table: *mut u32, size: *mut u32, order: i32) -> u32;
    }
    let mut words = vec![0u32; 1 + 6 * 64];
    for _ in 0..2 {
        let mut size = (words.len() * 4) as u32;
        // SAFETY: the API writes at most size bytes into this DWORD-aligned allocation.
        match unsafe { GetIpAddrTable(words.as_mut_ptr(), &mut size, 0) } {
            0 => return words[1..].chunks_exact(6).take(words[0] as usize)
                .filter(|row| (row[5] >> 16) & (0x08 | 0x40) == 0)
                .map(|row| Ipv4Addr::from(row[0].to_ne_bytes())).collect(),
            122 if size <= 1024 * 1024 => words.resize((size as usize + 3) / 4, 0),
            _ => break,
        }
    }
    Vec::new()
}

pub fn add_lan_candidates(list: &mut String, port: u16) {
    #[cfg(windows)]
    append_private(list, port, interface_ipv4());
    #[cfg(not(windows))]
    let _ = (list, port);
}

#[cfg(any(windows, test))]
fn append_private(list: &mut String, port: u16, ips: Vec<Ipv4Addr>) {
    if port == 0 { return; }
    let mut count = list.split(',').filter_map(|s| s.parse::<SocketAddr>().ok()).count();
    for ip in ips.into_iter().filter(Ipv4Addr::is_private) {
        if count >= qzoj_proto::endpoint::MAX_DIRECT_CANDIDATES { break; }
        let address = SocketAddr::from((ip, port)).to_string();
        if list.split(',').any(|s| s == address) { continue; }
        if !list.is_empty() { list.push(','); }
        list.push_str(&address);
        count += 1;
    }
}

#[test]
fn multi_adapter_candidates_preserve_existing_routes_and_port() {
    let mut list = "192.168.1.9:21118,[2001:db8::1]:21118,qz-direct-race-v1".to_owned();
    let ips = ["127.0.0.1", "192.168.1.9", "10.0.0.3", "169.254.1.2", "203.0.113.1", "10.0.0.3"];
    append_private(&mut list, 21118, ips.map(|ip| ip.parse().unwrap()).to_vec());
    assert_eq!(list, "192.168.1.9:21118,[2001:db8::1]:21118,qz-direct-race-v1,10.0.0.3:21118");
}

/// 本机的全局 IPv6 地址（拿不到就 `None`）。
///
/// std 没有枚举网卡的接口，这里用 UDP connect 让内核挑出口网卡——
/// connect 一个 IPv6 目标地址不实际发包，只会选路并填好本地地址。
pub fn local_ipv6() -> Option<Ipv6Addr> {
    for probe in ["[2400:3200::1]:80", "[2402:4e00::1]:80", "[2001:4860:4860::8888]:80"] {
        let Ok(s) = UdpSocket::bind("[::]:0") else { continue };
        if s.connect(probe).is_err() {
            continue;
        }
        if let Ok(SocketAddr::V6(a)) = s.local_addr() {
            let ip = *a.ip();
            // 只要全局单播（2000::/3）。链路本地 fe80 和临时隐私地址之外的都排除
            let seg = ip.segments()[0];
            if (0x2000..=0x3fff).contains(&seg) {
                return Some(ip);
            }
        }
    }
    None
}

/* ==========================================================================
   UPnP：请路由器把端口映射出去
   ========================================================================== */

/// SSDP 组播发现网关
fn ssdp_find_gateway() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.set_read_timeout(Some(Duration::from_millis(900))).ok()?;
    let msg = "M-SEARCH * HTTP/1.1\r\n\
               HOST: 239.255.255.250:1900\r\n\
               MAN: \"ssdp:discover\"\r\n\
               MX: 2\r\n\
               ST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n";
    sock.send_to(msg.as_bytes(), "239.255.255.250:1900").ok()?;

    let mut buf = [0u8; 2048];
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let Ok((n, _)) = sock.recv_from(&mut buf) else { continue };
        let text = String::from_utf8_lossy(&buf[..n]);
        if let Some(loc) = header_value(&text, "location") {
            return Some(loc);
        }
    }
    None
}

fn header_value(resp: &str, key: &str) -> Option<String> {
    for line in resp.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case(key) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// 手写最小 HTTP/1.1 GET。不引 http 客户端，UPnP 只用到这一个请求形态。
fn http_get(url: &str) -> Option<String> {
    let (host_port, path) = split_url(url)?;
    let mut s = TcpStream::connect(host_port.as_str()).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    // 去掉响应头
    let body_at = out.find("\r\n\r\n").map(|i| i + 4).unwrap_or(0);
    Some(out[body_at..].to_string())
}

/// POST 一条 SOAP 动作
fn http_soap(host_port: &str, path: &str, action: &str, body: &str) -> Option<String> {
    let mut s = TcpStream::connect(host_port).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(4))).ok()?;
    let req = format!(
        "POST {path} HTTP/1.1\r\n\
         Host: {host_port}\r\n\
         Content-Type: text/xml; charset=\"utf-8\"\r\n\
         SOAPAction: \"{action}\"\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    Some(out)
}

fn split_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("http://")?;
    match rest.find('/') {
        Some(i) => Some((rest[..i].to_string(), rest[i..].to_string())),
        None => Some((rest.to_string(), "/".to_string())),
    }
}

/// 一次端口映射的结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    /// 公网地址，形如 `1.2.3.4:21118`
    pub addr: String,
    /// 网关地址，续约与撤销时要用
    pub control_host: String,
    /// 控制路径
    pub control_path: String,
    /// 内部地址（本机内网 IP）
    pub internal: String,
}

/// 从 IGD 描述文档里找出 WANIPConnection 的 controlURL
fn parse_control(doc: &str, base: &str) -> Option<(String, String)> {
    // 只找 WANIPConnection / WANPPPConnection 这两种服务
    for svc in ["WANIPConnection", "WANPPPConnection"] {
        let marker = format!("urn:schemas-upnp-org:service:{svc}:");
        let Some(p) = doc.find(&marker) else { continue };
        // 该服务块内最近的 controlURL
        let tail = &doc[p..];
        let end = tail.find("</service>").unwrap_or(tail.len());
        let block = &tail[..end];
        let Some(c) = block.find("<controlURL>") else { continue };
        let rest = &block[c + 12..];
        let Some(e) = rest.find("</controlURL>") else { continue };
        let ctrl = rest[..e].trim().to_string();
        let (host, path) = resolve_control(base, &ctrl)?;
        return Some((host, path));
    }
    None
}

/// controlURL 可能是相对路径，要拼回网关的 host
fn resolve_control(base: &str, ctrl: &str) -> Option<(String, String)> {
    let (host, _) = split_url(base)?;
    if let Some(rest) = ctrl.strip_prefix("http://") {
        return split_url(&format!("http://{rest}"));
    }
    let path = if ctrl.starts_with('/') {
        ctrl.to_string()
    } else {
        format!("/{ctrl}")
    };
    Some((host, path))
}

/// 请求路由器把 `port` 映射到本机。
///
/// 失败很正常：很多光猫默认关 UPnP、或者只允许内网管理。失败就返回 `None`，
/// 上层照旧走中继，不影响可用性。
pub fn upnp_map(port: u16) -> Option<Mapping> {
    let loc = ssdp_find_gateway()?;
    let doc = http_get(&loc)?;
    let (host, path) = parse_control(&doc, &loc)?;

    let internal = crate::net::transport::local_ipv4()?;
    let body = format!(
        "<?xml version=\"1.0\"?>\r\n\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
         <s:Body><u:AddPortMapping xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\">\
         <NewRemoteHost></NewRemoteHost>\
         <NewExternalPort>{port}</NewExternalPort>\
         <NewProtocol>TCP</NewProtocol>\
         <NewInternalPort>{port}</NewInternalPort>\
         <NewInternalClient>{internal}</NewInternalClient>\
         <NewEnabled>1</NewEnabled>\
         <NewPortDescription>qingzhou-remote</NewPortDescription>\
         <NewLeaseDuration>3600</NewLeaseDuration>\
         </u:AddPortMapping></s:Body></s:Envelope>"
    );
    let resp = http_soap(
        &host,
        &path,
        "urn:schemas-upnp-org:service:WANIPConnection:1#AddPortMapping",
        &body,
    )?;
    // 有 <errorCode> 就是被拒（常见 718 = 端口冲突，501 = 不支持）
    if resp.contains("<errorCode>") {
        return None;
    }

    // 再问一次公网 IP
    let ip_body = "<?xml version=\"1.0\"?>\r\n\
        <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
        s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
        <s:Body><u:GetExternalIPAddress xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\"/>\
        </s:Body></s:Envelope>";
    let ip_resp = http_soap(
        &host,
        &path,
        "urn:schemas-upnp-org:service:WANIPConnection:1#GetExternalIPAddress",
        ip_body,
    )?;
    let public = between(&ip_resp, "<NewExternalIPAddress>", "</NewExternalIPAddress>")?;
    if public.trim().is_empty() || public.trim() == "0.0.0.0" {
        return None;
    }

    Some(Mapping {
        addr: format!("{}:{port}", public.trim()),
        control_host: host,
        control_path: path,
        internal,
    })
}

/// 撤销映射（退出时用，别把用户的端口一直占着）
pub fn upnp_unmap(port: u16, m: &Mapping) {
    let body = format!(
        "<?xml version=\"1.0\"?>\r\n\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
         <s:Body><u:DeletePortMapping xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\">\
         <NewRemoteHost></NewRemoteHost><NewExternalPort>{port}</NewExternalPort>\
         <NewProtocol>TCP</NewProtocol></u:DeletePortMapping></s:Body></s:Envelope>"
    );
    let _ = http_soap(
        &m.control_host,
        &m.control_path,
        "urn:schemas-upnp-org:service:WANIPConnection:1#DeletePortMapping",
        &body,
    );
}

fn between(s: &str, a: &str, b: &str) -> Option<String> {
    let i = s.find(a)? + a.len();
    let j = s[i..].find(b)? + i;
    Some(s[i..j].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自己编的请求能被自己的解析器读懂（字节布局对齐）
    #[test]
    fn stun_request_layout() {
        let tx = [7u8; 12];
        let b = stun_request(tx);
        assert_eq!(b.len(), 20);
        assert_eq!(&b[..2], &[0x00, 0x01], "Binding Request 类型");
        assert_eq!(&b[2..4], &[0x00, 0x00], "属性长度为 0");
        assert_eq!(&b[4..8], &0x2112A442u32.to_be_bytes(), "magic cookie");
        assert_eq!(&b[8..], &tx);
    }

    /// 构造一个标准 XOR-MAPPED-ADDRESS 响应，验证解法
    #[test]
    fn stun_parse_xor_mapped() {
        let tx = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let ip = Ipv4Addr::new(203, 0, 113, 7);
        let port = 51234u16;

        let mut resp = Vec::new();
        resp.extend_from_slice(&0x0101u16.to_be_bytes());
        resp.extend_from_slice(&12u16.to_be_bytes()); // 一个属性，12 字节
        resp.extend_from_slice(&0x2112A442u32.to_be_bytes());
        resp.extend_from_slice(&tx);

        resp.extend_from_slice(&0x0020u16.to_be_bytes());
        resp.extend_from_slice(&8u16.to_be_bytes());
        resp.push(0); // reserved
        resp.push(0x01); // IPv4
        resp.extend_from_slice(&(port ^ 0x2112).to_be_bytes());
        let xip = u32::from(ip) ^ 0x2112A442;
        resp.extend_from_slice(&xip.to_be_bytes());

        let got = stun_parse(&resp).expect("应当解析出地址");
        assert_eq!(got.port(), port);
        assert_eq!(got.ip().to_string(), "203.0.113.7");
    }

    #[test]
    fn stun_rejects_garbage() {
        assert!(stun_parse(&[]).is_none());
        assert!(stun_parse(&[0u8; 19]).is_none());
        // 类型不对
        let mut r = stun_request([0u8; 12]);
        r[1] = 0x03;
        assert!(stun_parse(&r).is_none());
    }

    #[test]
    fn url_split_and_control_resolve() {
        assert_eq!(
            split_url("http://192.168.1.1:5000/desc.xml"),
            Some(("192.168.1.1:5000".into(), "/desc.xml".into()))
        );
        assert_eq!(
            resolve_control("http://192.168.1.1:5000/desc.xml", "/ctl/IPConn"),
            Some(("192.168.1.1:5000".into(), "/ctl/IPConn".into()))
        );
        // 相对路径要补前导斜杠
        assert_eq!(
            resolve_control("http://192.168.1.1:5000/desc.xml", "ctl/IPConn"),
            Some(("192.168.1.1:5000".into(), "/ctl/IPConn".into()))
        );
    }

    #[test]
    fn parse_igd_document() {
        let doc = r#"<root><device><serviceList><service>
            <serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
            <controlURL>/upnp/control/WANIPConn1</controlURL>
            </service></serviceList></device></root>"#;
        let (host, path) = parse_control(doc, "http://10.0.0.1:49152/rootDesc.xml").unwrap();
        assert_eq!(host, "10.0.0.1:49152");
        assert_eq!(path, "/upnp/control/WANIPConn1");
    }

    #[test]
    fn parse_igd_document_without_service() {
        let doc = "<root><device><serviceList></serviceList></device></root>";
        assert!(parse_control(doc, "http://10.0.0.1/d.xml").is_none());
    }
}

#[cfg(test)]
mod live_tests {
    /// 真网络探测。默认不跑（会依赖当时的路由器与网络环境），手动执行：
    ///   cargo test net_live -- --ignored --nocapture
    #[test]
    #[ignore = "需要真实网络环境"]
    fn net_live() {
        println!("本机 IPv6      = {:?}", super::local_ipv6());
        println!("STUN 观察地址  = {:?}", super::stun_probe());
        println!("UPnP 端口映射  = {:?}", super::upnp_map(21118));
    }
}
