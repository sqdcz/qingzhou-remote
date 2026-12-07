use serde::{Deserialize, Serialize};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeConfig {
    pub nodes: Vec<String>,
    pub parallel: bool,
}

impl NodeConfig {
    pub fn single(addr: String) -> Self { Self { nodes: vec![addr], parallel: false } }

    pub fn validated(&self) -> Result<Self, String> {
        if self.nodes.len() > 16 { return Err("最多可启用 16 个信令节点".into()); }
        let mut nodes = Vec::new();
        for raw in &self.nodes {
            let (host, port) = crate::endpoint::parse(raw, None).ok_or_else(|| format!("无效的信令节点：{raw}"))?;
            let addr = format!("{}:{port}", host.to_ascii_lowercase());
            if !nodes.contains(&addr) { nodes.push(addr); }
        }
        if nodes.is_empty() { return Err("请先选择一个轻舟信令节点".into()); }
        Ok(Self { nodes, parallel: self.parallel })
    }

    /// Dial only configured endpoints. Register the real identity on one candidate at a time:
    /// two names may resolve to the same server, where a second Hello replaces the first.
    pub fn select<T>(&self, cancelled: &AtomicBool, mut verify: impl FnMut(&str, TcpStream) -> Result<T, String>) -> Result<T, String> {
        static DIALS: AtomicUsize = AtomicUsize::new(0);
        let config = self.validated()?;
        let mut last = String::from("没有可用的信令节点");
        for batch in config.nodes.chunks(if config.parallel { 3 } else { 1 }) {
            let deadline = Instant::now() + Duration::from_secs(4);
            let (tx, rx) = mpsc::channel();
            for addr in batch {
                if cancelled.load(Ordering::Acquire) { return Err("已取消".into()); }
                // OS DNS resolution can outlive the deadline. Cap outstanding workers across retries.
                if DIALS.fetch_add(1, Ordering::AcqRel) >= 16 {
                    DIALS.fetch_sub(1, Ordering::AcqRel);
                    last = "正在解析其他节点".into(); continue;
                }
                let addr = addr.clone();
                let tx = tx.clone();
                if let Err(e) = std::thread::Builder::new().name("qz-node-dial".into()).spawn(move || {
                    let stream = addr.to_socket_addrs().ok().into_iter().flatten().find_map(|ip| {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        TcpStream::connect_timeout(&ip, remaining).ok()
                    });
                    DIALS.fetch_sub(1, Ordering::AcqRel);
                    let _ = tx.send((addr, stream));
                }) { DIALS.fetch_sub(1, Ordering::AcqRel); last = e.to_string(); }
            }
            drop(tx);
            loop {
                if cancelled.load(Ordering::Acquire) { return Err("已取消".into()); }
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(100))) {
                    Ok((addr, Some(stream))) => match verify(&addr, stream) {
                        Ok(v) => return Ok(v), Err(e) => last = format!("{addr}：{e}"),
                    },
                    Ok((addr, None)) => last = format!("无法连接节点 {addr}"),
                    Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
                    Err(_) => break,
                }
            }
        }
        Err(last)
    }
}
