//! 主控端的终端与端口转发。
//!
//! 与 `term.rs` 分开放：那个文件是被控端"提供"能力（起 shell、连上游），
//! 这个文件是主控端"使用"能力（发命令、收输出、本地监听）。
//!
//! ## 终端界面为什么不嵌在 egui 里
//!
//! 终端要跑 vim / htop / ssh 这些全屏程序，得有一台**完整的终端模拟器**
//! （ANSI 解析、光标控制、滚动区、字符属性）。在 egui 里手写一个，
//! 工作量等于重写一个 alacritty，而且必然到处是坑。
//!
//! 所以走的是**标准做法**：本地起一个 `ssh -tt` 等价物——不，比那更直接：
//! 把远端的字节流接到本地一个终端窗口。当前版本接的是系统终端程序
//! （Windows Terminal / xterm / Terminal.app），靠一个本地 TCP 端口转发。
//!
//! 具体流程：
//! 1. 主控端在本机 127.0.0.1 随机端口监听
//! 2. 拉起系统终端，让它连这个端口（等价于用户自己 `nc` 进去）
//! 3. 端口上的数据全转到会话里的 TerminalMsg
//!
//! 好处是终端体验和本机终端完全一致（复制粘贴、滚轮、字体都原生），
//! 坏处是多一个进程。权衡下来值得。

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use qzoj_proto::{TerminalMsg, TunnelMsg, ChannelId};

use super::transport::Outbox;

/* ==========================================================================
   终端（主控端）
   ========================================================================== */

pub enum TermEvent {
    Opened { ok: bool, reason: String, shell: String },
    Output(Vec<u8>),
    Closed(String),
    /// 本地端口起来了，可以去连（UI 用来显示地址、复制命令）
    LocalReady(u16),
}

pub struct TermClient {
    to_remote: Arc<Mutex<Option<TcpStream>>>,
    stop: Arc<AtomicBool>,
    pub cols: u16,
    pub rows: u16,
}

impl TermClient {
    /// 开一个终端：发 Open，并在本机监听一个端口
    pub fn open(
        out: Outbox,
        cols: u16,
        rows: u16,
        events: Sender<TermEvent>,
    ) -> TermClient {
        let stop = Arc::new(AtomicBool::new(false));

        // 本机监听：端口给 0 让系统挑一个空闲的
        let listener = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(l) => l,
            Err(e) => {
                let _ = events.send(TermEvent::Opened {
                    ok: false,
                    reason: format!("本机端口监听失败：{e}"),
                    shell: String::new(),
                });
                return TermClient {
                    to_remote: Arc::new(Mutex::new(None)),
                    stop,
                    cols,
                    rows,
                };
            }
        };
        let to_remote: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));
        let msg = TerminalMsg::Open { cols, rows };
        if let Err(reason) = out.try_send_raw(qzoj_proto::Kind::Terminal, &qzoj_proto::serialize(&msg)) {
            let _ = events.send(TermEvent::Opened { ok: false, reason, shell: String::new() });
            return TermClient { to_remote, stop, cols, rows };
        }
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let _ = events.send(TermEvent::LocalReady(port));

        let tr = to_remote.clone();
        let st = stop.clone();
        let out_open = out.clone();

        // 接受一个本地连接（系统终端连进来），之后双向搬运
        std::thread::Builder::new()
            .name("qz-term-local".into())
            .spawn(move || {
                listener.set_nonblocking(false).ok();
                // 给 30 秒等用户那边的终端起来；超时就把监听关掉
                let deadline = std::time::Instant::now() + Duration::from_secs(30);
                let (sock, _) = loop {
                    if st.load(Ordering::Relaxed) {
                        return;
                    }
                    match listener.accept() {
                        Ok(v) => break v,
                        Err(_) => {
                            if std::time::Instant::now() > deadline {
                                let _ = events.send(TermEvent::Closed("等本地终端连接超时".into()));
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                };
                sock.set_nodelay(true).ok();
                let rd = match sock.try_clone() {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = events.send(TermEvent::Closed(format!("终端连接复制失败：{e}")));
                        return;
                    }
                };
                if let Ok(mut g) = tr.lock() {
                    *g = Some(sock);
                }

                // 本地终端 -> 远端
                let mut rd = rd;
                let mut buf = vec![0u8; 8 * 1024];
                loop {
                    if st.load(Ordering::Relaxed) {
                        break;
                    }
                    match rd.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let m = TerminalMsg::Data { bytes: buf[..n].to_vec() };
                            if out_open
                                .send_raw(qzoj_proto::Kind::Terminal, &qzoj_proto::serialize(&m))
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
                let m = TerminalMsg::Close { reason: "本地终端已关闭".into() };
                let _ = out_open.send_raw(qzoj_proto::Kind::Terminal, &qzoj_proto::serialize(&m));
                let _ = events.send(TermEvent::Closed("终端已断开".into()));
            })
            .ok();

        TermClient { to_remote, stop, cols, rows }
    }

    /// 收到远端输出，写进本地终端
    pub fn on_output(&self, bytes: &[u8]) {
        if let Ok(mut g) = self.to_remote.lock() {
            if let Some(s) = g.as_mut() {
                let _ = s.write_all(bytes);
            }
        }
    }

    pub fn resize(&self, cols: u16, rows: u16, out: &Outbox) {
        let m = TerminalMsg::Resize { cols, rows };
        let _ = out.send_raw(qzoj_proto::Kind::Terminal, &qzoj_proto::serialize(&m));
    }

    pub fn close(&self, out: &Outbox) {
        self.stop.store(true, Ordering::Relaxed);
        let m = TerminalMsg::Close { reason: "主控端已关闭".into() };
        let _ = out.send_raw(qzoj_proto::Kind::Terminal, &qzoj_proto::serialize(&m));
        if let Ok(mut g) = self.to_remote.lock() {
            g.take();
        }
    }

    /// 拉起本地终端去连 `127.0.0.1:port`。失败返回错误信息给 UI 显示
    pub fn launch_local(port: u16) -> Result<(), String> {
        crate::platform::launch_terminal(port)
    }
}

/* ==========================================================================
   端口转发（主控端）
   ========================================================================== */

/// 一条本地监听 -> 远端 host:port 的转发。
///
/// 本地每来一个连接就占一个子通道号 `ch = base + n`。
/// 为什么不用「一个通道塞多条连接」：远端要按通道维护 socket 表，
/// 多一层映射就多一处能错的地方；这里直接一个连接一个通道，远端代码最简。
pub struct Forward {
    /// 本转发的基准通道号（第一条连接的号）
    pub ch: ChannelId,
    /// base..base+max 是本转发的全部子通道
    pub base: ChannelId,
    pub local_port: u16,
    pub remote: String,
    stop: Arc<AtomicBool>,
    /// 子通道号 -> 本地 socket（收到远端数据往里写）
    conns: Arc<Mutex<HashMap<ChannelId, TcpStream>>>,
    next_off: Arc<std::sync::atomic::AtomicU32>,
    /// 同时允许几条本地连接。超了直接拒，避免被当跳板打爆
    pub max_conn: u32,
}

impl Forward {
    pub fn start(
        out: Outbox,
        base: ChannelId,
        bind_port: u16,
        host: &str,
        port: u16,
        events: Sender<String>,
    ) -> Result<Forward, String> {
        let listener = TcpListener::bind(("127.0.0.1", bind_port))
            .map_err(|e| format!("本机端口 {bind_port} 绑定失败：{e}"))?;
        let local_port = listener.local_addr().map(|a| a.port()).unwrap_or(bind_port);
        // 先拼好，再让 spawn 的闭包把 host 拿走
        let remote = format!("{host}:{port}");
        let host = host.to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let conns: Arc<Mutex<HashMap<ChannelId, TcpStream>>> = Arc::new(Mutex::new(HashMap::new()));
        let next_off = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let max_conn = 16u32;

        let st = stop.clone();
        let cs = conns.clone();
        let nc = next_off.clone();
        let out2 = out.clone();
        std::thread::Builder::new()
            .name(format!("qz-fwd-{base}"))
            .spawn(move || {
                for sock in listener.incoming() {
                    if st.load(Ordering::Relaxed) {
                        break;
                    }
                    let sock = match sock {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    let off = nc.fetch_add(1, Ordering::Relaxed);
                    if off >= max_conn {
                        // 拒绝：把 socket 直接丢掉，对方会看到连接被关
                        continue;
                    }
                    let ch = base + off;
                    sock.set_nodelay(true).ok();
                    let rd = match sock.try_clone() {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if let Ok(mut g) = cs.lock() {
                        g.insert(ch, sock);
                    }

                    // 先让远端连上游，再开始搬数据
                    let m = TunnelMsg::Open { ch, host: host.clone(), port };
                    let _ = out2.send_raw(qzoj_proto::Kind::Tunnel, &qzoj_proto::serialize(&m));

                    let out3 = out2.clone();
                    let cs2 = cs.clone();
                    let st2 = st.clone();
                    std::thread::Builder::new()
                        .name(format!("qz-fwd-{ch}"))
                        .spawn(move || {
                            let mut r = rd;
                            let mut buf = vec![0u8; 16 * 1024];
                            loop {
                                if st2.load(Ordering::Relaxed) {
                                    break;
                                }
                                match r.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        let m = TunnelMsg::Data { ch, bytes: buf[..n].to_vec() };
                                        if out3
                                            .send_raw(
                                                qzoj_proto::Kind::Tunnel,
                                                &qzoj_proto::serialize(&m),
                                            )
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                            }
                            let m = TunnelMsg::Close { ch, reason: "本机连接已关闭".into() };
                            let _ = out3.send_raw(qzoj_proto::Kind::Tunnel, &qzoj_proto::serialize(&m));
                            if let Ok(mut g) = cs2.lock() {
                                g.remove(&ch);
                            }
                        })
                        .ok();
                }
            })
            .ok();

        let _ = events.send(format!("本机 127.0.0.1:{local_port} → 对方 {remote}"));

        Ok(Forward {
            ch: base,
            base,
            local_port,
            remote,
            stop,
            conns,
            next_off,
            max_conn,
        })
    }

    /// 收到远端数据。`ch` 决定写进哪个本地连接
    pub fn on_data(&self, ch: ChannelId, bytes: &[u8]) {
        if let Ok(mut g) = self.conns.lock() {
            if let Some(s) = g.get_mut(&ch) {
                let _ = s.write_all(bytes);
            }
        }
    }

    pub fn on_remote_closed(&self, ch: ChannelId) {
        if let Ok(mut g) = self.conns.lock() {
            g.remove(&ch);
        }
    }

    pub fn close(&self, out: &Outbox) {
        self.stop.store(true, Ordering::Relaxed);
        let owned: Vec<ChannelId> = self.conns.lock().map(|g| g.keys().copied().collect()).unwrap_or_default();
        for ch in owned {
            let m = TunnelMsg::Close { ch, reason: "主控端已关闭".into() };
            let _ = out.send_raw(qzoj_proto::Kind::Tunnel, &qzoj_proto::serialize(&m));
        }
        if let Ok(mut g) = self.conns.lock() {
            g.clear();
        }
    }

    pub fn conn_count(&self) -> usize {
        self.conns.lock().map(|g| g.len()).unwrap_or(0)
    }

    pub fn next_ch(&self) -> ChannelId {
        self.base + self.next_off.load(Ordering::Relaxed)
    }
}

/* ==========================================================================
   本地中转：给"终端窗口"用的极简 TCP 服务器
   ========================================================================== */

/// 起一个只在 127.0.0.1 上监听的套接字，返回端口。
///
/// 抽出来是为了测试能直接连它，不用真去拉起一个终端窗口。
pub fn local_listener() -> Result<(TcpListener, u16), String> {
    let l = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let p = l.local_addr().map(|a| a.port()).unwrap_or(0);
    Ok((l, p))
}

/// 让 `mpsc` 的发送端在没有接收者时不 panic（会话结束时 UI 可能已经走了）
pub fn send_quiet<T>(tx: &Sender<T>, v: T) {
    let _ = tx.send(v);
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use super::*;

    #[test]
    fn local_listener_picks_a_free_port() {
        let (_l, p) = local_listener().unwrap();
        assert!(p > 0, "系统应该分配一个非零端口");
    }

    #[test]
    fn forward_binds_and_reports_port() {
        // 不真连远端，只验本地监听能起来、端口报得对
        let (tx, _rx) = mpsc::channel();
        let out = test_outbox();
        let f = Forward::start(out, 100, 0, "127.0.0.1", 65000, tx).unwrap();
        assert!(f.local_port > 0);
        assert_eq!(f.conn_count(), 0);
        assert_eq!(f.next_ch(), 100);
    }

    fn test_outbox() -> Outbox {
        Outbox::detached()
    }
}
