//! 局域网设备发现。
//!
//! 数据通道仍走 TCP 21118；这里只负责在局域网里广播“我是谁、我的数据端口是多少”，
//! 让两端在信令服务器不可用时也能找到彼此。广播不承担认证，真正的认证仍在数据通道
//! 的 `Auth` / `AuthAck` 握手里完成。
//!
//! 用 UDP 而不是 mDNS，是为了不引入新的平台库：Windows、Android、Linux 都能用
//! `std::net::UdpSocket` 广播和接收，同一个二进制即可工作。

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// 局域网发现端口。与数据端口分开，避免视频流量把发现包冲掉。
pub const DISCOVERY_PORT: u16 = 21119;
/// 发现包标识，防止把其它 UDP 流量当成轻舟设备。
pub const MAGIC: [u8; 4] = *b"QZLD";
/// 设备过期时间：连续三个广播周期没看到就移除。
pub const DEVICE_TTL: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Advert {
    pub id: String,
    pub name: String,
    pub platform: super::Platform,
    pub version: String,
    /// 被控端 TCP 数据端口；0 表示本机只扫描、不接受直连。
    pub data_port: u16,
}

#[derive(Debug, Clone)]
pub struct Device {
    pub advert: Advert,
    /// 发现包来源地址，拼接 `advert.data_port` 即为可拨号地址。
    pub source: SocketAddr,
    pub last_seen: Instant,
}

impl Device {
    pub fn addr(&self) -> String {
        if self.advert.data_port == 0 {
            String::new()
        } else {
            format!("{}", SocketAddr::new(self.source.ip(), self.advert.data_port))
        }
    }
}

pub fn encode(advert: &Advert) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&super::serialize(advert));
    out
}

pub fn decode(packet: &[u8]) -> Option<Advert> {
    if packet.len() < 4 || packet[..4] != MAGIC {
        return None;
    }
    super::decode(&packet[4..]).ok()
}

/// 后台发现服务。持有时广播线程和接收线程都在跑，Drop 后停止。
pub struct Discovery {
    stop: Arc<AtomicBool>,
    rx: Receiver<Device>,
}

impl Discovery {
    /// `data_port = 0` 时只监听，不对外广播（Android 主控端用）。
    pub fn start(advert: Advert) -> Result<Self, String> {
        let socket = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT))
            .map_err(|e| format!("局域网发现端口 {DISCOVERY_PORT} 绑定失败：{e}"))?;
        socket.set_broadcast(true).map_err(|e| e.to_string())?;
        socket.set_read_timeout(Some(Duration::from_millis(200))).ok();
        socket.set_write_timeout(Some(Duration::from_millis(200))).ok();

        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();

        // 广播线程。只广播本机真正能接受直连的端口。
        if advert.data_port != 0 {
            let socket = socket.try_clone().map_err(|e| e.to_string())?;
            let stop = stop.clone();
            let advert = advert.clone();
            thread::Builder::new()
                .name("qz-lan-advert".into())
                .spawn(move || {
                    let packet = encode(&advert);
                    let broadcast = SocketAddr::new(Ipv4Addr::BROADCAST.into(), DISCOVERY_PORT);
                    while !stop.load(Ordering::Relaxed) {
                        let _ = socket.send_to(&packet, broadcast);
                        thread::sleep(Duration::from_secs(2));
                    }
                })
                .map_err(|e| e.to_string())?;
        }

        // 接收线程。发现包只上报“新增或地址变化”，避免 UI 每 2 秒重复刷新同一设备。
        let stop2 = stop.clone();
        thread::Builder::new()
            .name("qz-lan-recv".into())
            .spawn(move || {
                let mut seen: HashMap<String, (String, Instant)> = HashMap::new();
                let mut buf = vec![0u8; 1024];
                while !stop2.load(Ordering::Relaxed) {
                    let Ok((n, source)) = socket.recv_from(&mut buf) else { continue };
                    let Some(found) = decode(&buf[..n]) else { continue };
                    // 自己广播的自己不需要显示。
                    if found.id == advert.id {
                        continue;
                    }
                    let addr = if found.data_port == 0 {
                        String::new()
                    } else {
                        SocketAddr::new(source.ip(), found.data_port).to_string()
                    };
                    let changed = seen.get(&found.id).map(|(a, _)| a != &addr).unwrap_or(true);
                    seen.insert(found.id.clone(), (addr, Instant::now()));
                    if changed {
                        let _ = tx.send(Device {
                            advert: found,
                            source,
                            last_seen: Instant::now(),
                        });
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(Self { stop, rx })
    }

    pub fn poll(&self) -> Option<Device> {
        self.rx.try_recv().ok()
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Platform;

    fn advert() -> Advert {
        Advert {
            id: "123456789".into(),
            name: "测试电脑".into(),
            platform: Platform::Windows,
            version: "1.0.1".into(),
            data_port: 21118,
        }
    }

    #[test]
    fn advert_roundtrip() {
        let a = advert();
        let back = decode(&encode(&a)).unwrap();
        assert_eq!(back.id, a.id);
        assert_eq!(back.name, a.name);
        assert_eq!(back.data_port, 21118);
    }

    #[test]
    fn rejects_garbage_and_short_packet() {
        assert!(decode(b"not a qingzhou packet").is_none());
        assert!(decode(&MAGIC).is_none());
    }

    #[test]
    fn discovery_addr_uses_source_ip_and_advertised_port() {
        let d = Device {
            advert: advert(),
            source: "192.168.1.24:45678".parse().unwrap(),
            last_seen: Instant::now(),
        };
        assert_eq!(d.addr(), "192.168.1.24:21118");
    }

    #[test]
    fn scan_only_device_has_no_dial_addr() {
        let mut a = advert();
        a.data_port = 0;
        let d = Device {
            advert: a,
            source: "192.168.1.24:45678".parse().unwrap(),
            last_seen: Instant::now(),
        };
        assert!(d.addr().is_empty());
    }
}
