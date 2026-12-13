//! 网络层：信令、数据通道、编解码、会话两端。
//!
//! ```text
//!   signal.rs     信令长连接（注册 / 查询 / 撮合 / 中继申请）
//!   transport.rs  数据通道（直连 / 中继），帧读写、字节计数
//!   codec.rs      抓屏差分 + JPEG / H.264 编码
//!   jpegdec.rs    JPEG 解码
//!   videodec.rs   按协商结果选 JPEG / H.264 解码
//!   session.rs    被控端 Host、主控端 Viewer
//! ```
//!
//! 所有网络动作都发生在后台线程，UI 线程只碰 channel 和 `Arc<Mutex<_>>`，
//! 一次网络卡顿最多让某一帧画面晚到 30 ms，不会冻结界面。

#[cfg(test)]
pub mod codec;
#[cfg(test)]
pub mod jpegdec;
pub mod nat;
pub mod remote_tools;
pub mod session;
pub mod signal;
pub mod signal_pool;
pub mod transport;
#[cfg(test)]
pub mod videodec;

/// 首次启动和恢复官方服务器时使用的信令地址。
pub const DEFAULT_SIGNAL: &str = "xn--eprp19h.xn--0iv.gay:21116";
/// 直连端口，被控端监听、主控端去连
pub const DATA_PORT: u16 = 21118;
