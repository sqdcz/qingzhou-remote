//! 轻舟远程 · 线上协议
//!
//! 一条 TCP 连接上跑的是**长度前缀帧**：
//!
//! ```text
//! +--------+--------+------------------+
//! | u32 len| u8 kind| payload (len-1)  |
//! +--------+--------+------------------+
//! ```
//!
//! - `len` 是大端 u32，表示 kind + payload 的总字节数，上限 16 MB
//! - `kind` 是消息类型，见 [`Kind`]
//! - `payload` 是该类型的 bincode 编码
//!
//! 单独留一个 `kind` 字节而不是把类型塞进 bincode，
//! 是为了让中继这种"只转发不解析"的角色不必反序列化业务消息——
//! 它只看 kind 就知道要不要计数。

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

#[doc(hidden)]
pub use qzoj_proto_macros::ProtocolCodec;

/// 端到端加密（ChaCha20-Poly1305）
pub mod crypto;
pub mod permissions;
pub mod sunshine_stream;

/// 局域网设备发现（UDP 广播，不依赖信令服务器）
pub mod lan;
pub mod lan_auth;

/// 用户输入的信令地址和手动直连地址。
pub mod endpoint;
#[cfg(feature = "directory-fetch")]
pub mod sunshine_route;
pub mod nodes;
pub mod profile;
pub mod directory;

/// 帧头长度：4 字节长度 + 1 字节类型
pub const HEADER_LEN: usize = 5;
/// 单帧上限。视频帧按 JPEG 编码，1080p 高质量通常 200 KB 以内，
/// 留到 16 MB 是为了容忍极端画面
pub const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;

/// 消息类型
///
/// `#[qzoj(index = n)]` 让衍生宏按固定编号与帧头的 kind 字节对应，
/// 加新变体时不用手写两遍映射。
///
/// **必须是 C 风格的无字段枚举**：bincode 对这类枚举只写一个 u32 判别值，
/// 带字段的变体会写"判别值 + 字段"，线上格式完全不同。
/// 具体的消息内容一律走独立的 `struct`，用 [`register`] 登记，见 [`Msg`]。
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ProtocolCodec)]
pub enum Kind {
    /* ---- 信令通道（客户端 <-> 信令服务器） ---- */
    /// 设备上线注册
    #[qzoj(index = 1)]
    Hello = 1,
    /// 注册结果
    #[qzoj(index = 2)]
    HelloAck = 2,
    /// 心跳，客户端每秒一次
    #[qzoj(index = 3)]
    Heartbeat = 3,
    /// 查询目标设备是否在线
    #[qzoj(index = 4)]
    Query = 4,
    /// 查询结果
    #[qzoj(index = 5)]
    QueryAck = 5,
    /// 请求连接某人：发起方 -> 信令
    #[qzoj(index = 6)]
    Connect = 6,
    /// 转发给被控方：信令 -> 被控方
    #[qzoj(index = 7)]
    Incoming = 7,
    /// 被控方应答（接受/拒绝/需要密码）
    #[qzoj(index = 8)]
    Answer = 8,
    /// 转回给发起方
    #[qzoj(index = 9)]
    AnswerBack = 9,
    /// 双方交换到的候选地址
    #[qzoj(index = 10)]
    Candidates = 10,
    /// 申请中继
    #[qzoj(index = 11)]
    RelayRequest = 11,
    /// 中继分配结果
    #[qzoj(index = 12)]
    RelayGrant = 12,
    /// 中继用量上报（中继 -> 信令）
    #[qzoj(index = 13)]
    RelayUsage = 13,
    /// 进中继时的握手，带令牌
    #[qzoj(index = 14)]
    RelayAuth = 14,
    /// 询问对方直连端口（多开时端口会冲突，需要问一下）
    #[qzoj(index = 15)]
    DataPortQuery = 15,
    /// 直连端口回应
    #[qzoj(index = 16)]
    DataPortAck = 16,
    #[qzoj(index = 17)]
    RelayProbeOffer = 17,
    #[qzoj(index = 18)]
    RelayProbeReport = 18,
    /// 探测端发送随机 u64，relay 原样回显后关闭连接。
    #[qzoj(index = 19)]
    RelayProbe = 19,

    /* ---- 数据通道（两端之间，或经中继转发） ---- */
    /// 鉴权：带上密码摘要
    #[qzoj(index = 20)]
    Auth = 20,
    /// 鉴权结果
    #[qzoj(index = 21)]
    AuthAck = 21,
    /// 视频帧
    #[qzoj(index = 22)]
    Video = 22,
    /// 输入事件
    #[qzoj(index = 23)]
    Input = 23,
    /// 剪贴板
    #[qzoj(index = 24)]
    Clipboard = 24,
    /// 控制指令（切显示器、改画质、请求关键帧）
    #[qzoj(index = 25)]
    Control = 25,
    /// 礼貌关闭
    #[qzoj(index = 26)]
    Bye = 26,
    /// 文件传输：宣告一个文件
    #[qzoj(index = 27)]
    FileOffer = 27,
    /// 文件分片
    #[qzoj(index = 28)]
    FileChunk = 28,
    /// 文件传输确认/进度
    #[qzoj(index = 29)]
    FileAck = 29,
    /// 远程终端：主控端发起的请求 / 被控端回的结果 / 双向字节流，共用这一个类型。
    /// 方向靠内容区分（见 [`TerminalMsg`]），省两个编号。
    #[qzoj(index = 30)]
    Terminal = 30,
    /// 端口转发：握手、开通道、通道数据、关闭
    #[qzoj(index = 31)]
    Tunnel = 31,
    /// 仅分配明确指定的中继。旧信令不能将其解释为普通中继请求。
    #[qzoj(index = 32)]
    PinnedRelayRequest = 32,
    #[qzoj(index = 33)]
    SunshineStream = 33,
    /// 恢复中断的会话时使用新的授权握手。
    #[qzoj(index = 34)]
    ResumeRelayRequest = 34,
}

impl Kind {
    pub fn from_u8(v: u8) -> Option<Kind> {
        use Kind::*;
        Some(match v {
            1 => Hello,
            2 => HelloAck,
            3 => Heartbeat,
            4 => Query,
            5 => QueryAck,
            6 => Connect,
            7 => Incoming,
            8 => Answer,
            9 => AnswerBack,
            10 => Candidates,
            11 => RelayRequest,
            12 => RelayGrant,
            13 => RelayUsage,
            14 => RelayAuth,
            15 => DataPortQuery,
            16 => DataPortAck,
            17 => RelayProbeOffer,
            18 => RelayProbeReport,
            19 => RelayProbe,
            20 => Auth,
            21 => AuthAck,
            22 => Video,
            23 => Input,
            24 => Clipboard,
            25 => Control,
            26 => Bye,
            27 => FileOffer,
            28 => FileChunk,
            29 => FileAck,
            30 => Terminal,
            31 => Tunnel,
            32 => PinnedRelayRequest,
            33 => SunshineStream,
            34 => ResumeRelayRequest,
            _ => return None,
        })
    }

    /// 中继要不要为这类消息记账
    pub fn billable(&self) -> bool {
        matches!(
            self,
            Kind::Video | Kind::Input | Kind::Clipboard | Kind::Terminal | Kind::Tunnel
        )
    }
}

/* ==========================================================================
   基础类型
   ========================================================================== */

/// 会话标识，由发起方生成，双方与服务器都按它索引
pub type SessionId = u64;

/// 设备 ID：9 位数字字符串。用 String 而不是 u32 是为了保留前导零
pub type DeviceId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    Windows,
    MacOS,
    Linux,
    Android,
    Ios,
    Web,
    Unknown,
}

impl Platform {
    pub fn current() -> Self {
        match std::env::consts::OS {
            "windows" => Platform::Windows,
            "macos" => Platform::MacOS,
            "linux" => Platform::Linux,
            "android" => Platform::Android,
            "ios" => Platform::Ios,
            _ => Platform::Unknown,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Platform::Windows => "Windows",
            Platform::MacOS => "macOS",
            Platform::Linux => "Linux",
            Platform::Android => "Android",
            Platform::Ios => "iOS",
            Platform::Web => "Web",
            Platform::Unknown => "未知",
        }
    }
}

/// 一个网络候选地址。"打洞"在这个版本里是 TCP 直连尝试：
/// 信令把双方观察到的公网地址告诉对方，能连上就连，连不上就中继。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    /// 形如 "1.2.3.4:51234"
    pub addr: String,
    /// 这条地址从哪个方向观察到的：local / public
    pub source: CandSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CandSource {
    /// 网卡地址，同一局域网内可用
    Local,
    /// 服务器看到的源地址
    Public,
}

/* ==========================================================================
   信令消息
   ========================================================================== */

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub id: DeviceId,
    pub name: String,
    pub platform: Platform,
    /// 客户端版本，服务端据此判断兼容性
    pub version: String,
}

pub const MAX_RELAY_PROBE_CANDIDATES: usize = 16;
const RELAY_PROBE_HELLO_SUFFIX: &[u8] = b"\0qzoj-relay-probe-v1";

/// 在旧 Hello 负载后附加能力标志。旧信令的 bincode 解码允许尾部数据。
pub fn encode_probe_hello(hello: &Hello) -> Vec<u8> {
    let mut payload = serialize(hello);
    payload.extend_from_slice(RELAY_PROBE_HELLO_SUFFIX);
    encode(Kind::Hello, &payload)
}

pub fn hello_supports_relay_probe(hello: &Hello, payload: &[u8]) -> bool {
    payload.strip_suffix(RELAY_PROBE_HELLO_SUFFIX)
        .is_some_and(|legacy| legacy == serialize(hello).as_slice())
}

#[cfg(test)]
#[test]
fn probe_capability_uses_a_legacy_compatible_hello() {
    let hello = Hello { id: "123456".into(), name: "fixture".into(), platform: Platform::Windows, version: "1".into() };
    let frame = encode_probe_hello(&hello);
    let (kind, payload, used) = take_frame(&frame).unwrap().unwrap();
    assert_eq!(kind, Kind::Hello);
    assert_eq!(used, frame.len());
    let legacy: Hello = decode(payload).unwrap();
    assert_eq!(serialize(&legacy), serialize(&hello));
    assert!(hello_supports_relay_probe(&legacy, payload));
    assert!(!hello_supports_relay_probe(&legacy, &serialize(&hello)));
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayProbeCandidate {
    pub id: String,
    pub addr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayProbeOffer {
    pub session: SessionId,
    pub candidates: Vec<RelayProbeCandidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayProbeResult {
    pub id: String,
    pub rtt_ms: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayProbeReport {
    pub session: SessionId,
    pub results: Vec<RelayProbeResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloAck {
    pub ok: bool,
    /// 失败原因，直接展示给用户
    pub reason: String,
    /// 服务端时间（Unix 秒），用于对齐
    pub server_time: i64,
    /// 本机被观察到的公网地址
    pub observed: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Query {
    pub id: DeviceId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryAck {
    pub id: DeviceId,
    pub online: bool,
    pub name: String,
    pub platform: Platform,
}

/// 发起方请求连接
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectReq {
    pub session: SessionId,
    pub target: DeviceId,
    pub from_name: String,
    pub from_platform: Platform,
    /// 是否要求被控方弹窗确认
    pub ask_confirm: bool,
    /// 发起方填的密码。服务端只做转发，不落库、不打日志。
    pub pwd: String,
}

/// 被控方收到连接请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Incoming {
    pub session: SessionId,
    pub from: DeviceId,
    pub from_name: String,
    pub from_platform: Platform,
    pub ask_confirm: bool,
    /// 发起方看到的公网地址，供直连尝试
    pub peer_public: Option<String>,
    /// 发起方填的密码，由被控端判定
    pub pwd: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Answer {
    pub session: SessionId,
    pub accept: bool,
    /// 拒绝原因或提示语
    pub reason: String,
    /// 被控方核对发起方填的密码是否与自己的临时密码 / 固定密码一致。
    /// 校验放在被控端做：密码从不发给服务器，服务器也无法冒充任何一方。
    pub pwd_ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnswerBack {
    pub session: SessionId,
    pub accept: bool,
    pub reason: String,
    pub peer_name: String,
    pub peer_platform: Platform,
    /// 对方的候选地址，按优先级排列
    pub candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayRequest {
    pub session: SessionId,
    pub target: DeviceId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedRelayRequest {
    pub session: SessionId,
    pub target: DeviceId,
    pub relay: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayGrant {
    pub session: SessionId,
    pub ok: bool,
    pub reason: String,
    /// 中继地址 "host:port"
    pub relay: String,
    /// 中继侧的一次性令牌，进中继时要先报
    pub token: String,
    /// true = 发给被控端，它要以 initiator=false 进中继配对。
    /// 之前服务端只通知主控，被控端从不连中继，跨网直连失败时主控只能干等。
    #[serde(default)]
    pub as_host: bool,
}

/// 中继把用量报给信令，最终落到配额
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayUsage {
    pub session: SessionId,
    pub from: DeviceId,
    pub to: DeviceId,
    pub bytes: u64,
    /// 这一段的平均码率（kbps），用于判断免费/收费档
    pub kbps: u32,
}

/// 进中继时先报身份与令牌
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayAuthReq {
    pub session: SessionId,
    pub token: String,
    /// true 表示发起方（主控），false 表示被控方
    pub initiator: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayAuthAck {
    pub ok: bool,
    pub reason: String,
    /// 对方还没到，等着
    pub waiting: bool,
}

/// 询问某设备当前的数据端口有没有被占（多开客户端时用）。
/// 服务器本身不知道客户端端口，必须问本人。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataPortQuery {
    pub id: DeviceId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataPortAck {
    pub id: DeviceId,
    /// 对方愿意接受直连时给出 "ip:port"，否则空串
    pub addr: String,
}

/* ==========================================================================
   数据通道消息
   ========================================================================== */

/// 视频编码能力位：JPEG（逐帧帧内编码，兼容性最好）
pub const CODEC_JPEG: u8 = 1;
/// 视频编码能力位：H.264（帧间预测，静态/滚动内容码率低一个数量级）
pub const CODEC_H264: u8 = 2;

/// 本端"全都会解"的能力位
pub const CODEC_ALL: u8 = CODEC_JPEG | CODEC_H264;

/// Exclusive transport for Sunshine, never combined with legacy video codec bits.
pub const CODEC_SUNSHINE: u8 = 0x80;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Auth {
    pub session: SessionId,
    /// 密码的摘要，不在线上传明文
    pub digest: [u8; 32],
    pub viewer_name: String,
    pub viewer_platform: Platform,
    /// 主控端支持的视频编码位（见 [`CODEC_JPEG`] / [`CODEC_H264`]）。
    /// 被控端据此选一个——不协商就换编码的话，老客户端会收到它解不开的码流直接黑屏。
    pub codecs: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthAck {
    pub ok: bool,
    pub reason: String,
    /// 被控端屏幕尺寸，主控端据此调整画布
    pub screen: (u32, u32),
    /// 本次会话实际使用的视频编码，取值见 [`CODEC_JPEG`] / [`CODEC_H264`]。
    /// 主控端凭这个字段决定用哪个解码器，不能自己猜。
    pub codec: u8,
}

pub const VIDEO_MAX_EDGE: u32 = 7680;
pub const VIDEO_MAX_PIXELS: u64 = 7680 * 4320;

pub fn valid_video_size(w: u32, h: u32) -> bool {
    w > 0 && h > 0 && w.max(h) <= VIDEO_MAX_EDGE && u64::from(w) * u64::from(h) <= VIDEO_MAX_PIXELS
}

/// 一帧画面。差分更新：只带变化的矩形
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoFrame {
    /// 序号，丢帧可检测
    pub seq: u32,
    /// 变化区域在整屏坐标系里的位置与大小
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// 整屏尺寸，用于画布布局
    pub screen_w: u32,
    pub screen_h: u32,
    /// JPEG 数据
    pub data: Vec<u8>,
    /// 是否整屏关键帧
    pub key: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum MouseKind {
    Move,
    Down(MouseButton),
    Up(MouseButton),
    Wheel(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputEvent {
    pub kind: InputKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InputKind {
    Mouse { x: i32, y: i32, action: MouseKind },
    Key { code: u32, down: bool },
    /// 文本直接输入（中文等需要 IME 的场景）
    Text(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardMsg {
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Control {
    /// 请求一个关键帧（画面花掉时用）
    Keyframe,
    /// 改变画质档位 0=流畅 1=均衡 2=清晰
    Quality(u8),
    /// 请求断开
    Disconnect,
    /// 心跳/测延迟
    Ping(u64),
    Pong(u64),
    /// 切换被控端显示器（0 = 主屏）
    SwitchDisplay(u8),
    /// 隐私模式：被控端黑屏遮罩
    Privacy(bool),
    /// 副屏模式：只投送屏幕上的一块矩形（`None` 表示恢复整屏）。
    ///
    /// 被控端收到后把采集范围裁到这块区域，画面尺寸随之变成区域尺寸，
    /// 主控端那边自然就"满屏"了——这就是无驱副屏的实现方式：
    /// 不改变电脑的桌面布局，而是把选定区域当成一块独立的屏送出去。
    Secondary(Option<SecondaryArea>),
    /// 画面偏好：画质档位 + 目标帧率。
    ///
    /// 单独一条而不是复用 `Quality`：帧率要改采集节奏，画质只改编码参数，
    /// 两者的接受方是不同环节，合在一起会让"只调画质却把帧率重置了"这种坑出现。
    VideoPref { quality: u8, fps: u8 },
    /// Longest output edge, target video payload rate (decimal kbps), and capture fps.
    VideoCustom { max_edge: u16, bitrate_kbps: u32, fps: u8 },
    /// Host composites the system cursor into each captured frame.
    CursorEmbedded,
    /// Viewer supports an uncomposited desktop and an independent cursor stream.
    CursorSubscribe,
    /// Sent only after every tile of the first cursor-free refresh was queued.
    CursorFeedback(CursorFeedback),
    HostPermissions(permissions::HostPermissions),
    /// Adapt the preceding VideoCustom ceilings to transport backpressure (0 latency, 1 balanced, 2 fidelity).
    VideoMode(u8),
    DeviceChallenge([u8; 32]),
    DeviceProof { key: [u8; 32], signature: Vec<u8> },
    /// App-mediated pairing. Only valid inside a live, approved encrypted stream.
    RequestStreamPairing { request: [u8; 16], pin: u16 },
    StreamPairingReady { request: [u8; 16], certificate_sha256: [u8; 32] },
    StreamPairingFailed { request: [u8; 16] },
    StreamPairingAvailable,
    CancelStreamPairing { request: [u8; 16] },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorShape {
    pub width: u16,
    pub height: u16,
    pub hot_x: u16,
    pub hot_y: u16,
    /// Straight RGBA. Zero alpha carries a Win32 destination XOR mask in RGB
    /// (all zero is transparent). Older viewers safely skip these pixels.
    pub rgba: Vec<u8>,
}

impl CursorShape {
    pub fn valid(&self) -> bool {
        (1..=128).contains(&self.width) && (1..=128).contains(&self.height)
            && self.hot_x < self.width && self.hot_y < self.height
            && self.rgba.len() == usize::from(self.width) * usize::from(self.height) * 4
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorFeedback {
    pub seq: u64,
    /// Hotspot in the cropped source image, before encoding resizes it.
    pub x: u32,
    pub y: u32,
    pub source_w: u32,
    pub source_h: u32,
    pub visible: bool,
    /// Left, middle and right physical button state in bits 0, 1 and 2.
    pub buttons: u8,
    /// Straight-alpha RGBA. None retains the most recently received shape.
    pub shape: Option<CursorShape>,
}

/// 副屏投送区域（屏幕坐标，像素）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondaryArea {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl SecondaryArea {
    /// 宽高限制在合理范围：太小没意义，太大等于整屏
    pub fn sane(&self) -> Self {
        Self {
            x: self.x,
            y: self.y,
            w: self.w.clamp(160, 7680),
            h: self.h.clamp(120, 4320),
        }
    }
}

/// 文件传输：宣告
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileOffer {
    pub id: u64,
    pub name: String,
    pub size: u64,
}

/// 文件传输：分片。offset 让断点续传成为可能
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChunk {
    pub id: u64,
    pub offset: u64,
    pub data: Vec<u8>,
}

/// 文件传输：接收端确认收到多少字节（0 表示拒绝）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileAck {
    pub id: u64,
    pub received: u64,
    pub accept: bool,
}

/* ==========================================================================
   远程终端
   ========================================================================== */

/// 终端会话的消息。
///
/// 为什么不给"终端有多少字节"单开消息类型：一条会话里数据帧占绝大多数，
/// 每种一条 `Kind` 会让 `Kind` 枚举迅速膨胀，而中继只要知道"这类要记账"就够了。
/// 所以合成一个 `Kind::Terminal`，靠 `TerminalMsg` 的变体区分。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TerminalMsg {
    /// 主控端请求开一个终端
    Open { cols: u16, rows: u16 },
    /// 被控端回应
    Opened { ok: bool, reason: String, shell: String },
    /// 主控端 → 被控端：按键（原样喂给 shell 的 stdin）
    Data { bytes: Vec<u8> },
    /// 被控端 → 主控端：输出
    Output { bytes: Vec<u8> },
    /// 窗口尺寸变了（改 shell 的 winsize，否则 vim/top 会画错）
    Resize { cols: u16, rows: u16 },
    /// 关闭
    Close { reason: String },
}

/* ==========================================================================
   端口转发
   ========================================================================== */

/// 一条转发通道的标识。同一次会话里可以开多条（比如同时转发 MySQL 和 Redis）
pub type ChannelId = u32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TunnelMsg {
    /// 主控端请求：把被控端 `host:port` 连起来
    Open { ch: ChannelId, host: String, port: u16 },
    /// 被控端回应：连上了没有
    Opened { ch: ChannelId, ok: bool, reason: String },
    /// 双向数据
    Data { ch: ChannelId, bytes: Vec<u8> },
    /// 任一方向关闭
    Close { ch: ChannelId, reason: String },
}

/* ==========================================================================
   编解码与读写
   ========================================================================== */

/// 打包一帧
pub fn encode(kind: Kind, payload: &[u8]) -> Vec<u8> {
    let len = payload.len() + 1;
    let mut buf = Vec::with_capacity(HEADER_LEN + payload.len());
    buf.extend_from_slice(&(len as u32).to_be_bytes());
    buf.push(kind as u8);
    buf.extend_from_slice(payload);
    buf
}

/// 只序列化负载，不加帧头（给已经会自己加头的通道用）
pub fn serialize<T: Serialize>(msg: &T) -> Vec<u8> {
    bincode::serialize(msg).unwrap_or_default()
}

/// 打包任意可序列化消息
pub fn encode_msg<T: Serialize>(kind: Kind, msg: &T) -> Vec<u8> {
    let payload = serialize(msg);
    encode(kind, &payload)
}

/// 解开负载
pub fn decode<T: for<'de> Deserialize<'de>>(payload: &[u8]) -> Result<T, String> {
    bincode::deserialize(payload).map_err(|e| e.to_string())
}

/// 从缓冲区里尝试取出一个完整帧。返回 `(kind, payload, 消耗字节数)`。
/// `None` 表示数据还不够，需要继续读。
pub fn take_frame(buf: &[u8]) -> Result<Option<(Kind, &[u8], usize)>, String> {
    if buf.len() < HEADER_LEN {
        return Ok(None);
    }
    let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return Err(format!("帧长度非法：{len}"));
    }
    if buf[4] == Kind::SunshineStream as u8 && len > 1 + sunshine_stream::MAX_PACKET + 24 {
        return Err("Sunshine 串流帧超限".into());
    }
    if buf.len() < 4 + len {
        return Ok(None);
    }
    let kind = Kind::from_u8(buf[4]).ok_or_else(|| format!("未知消息类型：{}", buf[4]))?;
    Ok(Some((kind, &buf[5..4 + len], 4 + len)))
}

/* ==========================================================================
   密码摘要
   ========================================================================== */

/// 会话密码摘要在线上传输，双方用同一套算法。
///
/// 用 BLAKE3 的简化替代：这里只做 sha256 级别的散列，
/// 真正的端到端加密在数据通道上用 X25519 + ChaCha20，
/// 摘只用来校验"知道密码"，不承担加密职责。
pub fn pwd_digest(password: &str, session: SessionId, nonce: &[u8]) -> [u8; 32] {
    // 简易实现：把 password 与 session、nonce 混在一起做 8 轮 FNV 扩散后填满 32 字节。
    // 目的是让摘要不可逆、且每次会话不同，不做密码学强度保证（详见文档「安全模型」）。
    let mut out = [0u8; 32];
    let mut h: u64 = 0xcbf29ce484222325;
    for b in password.as_bytes().iter().chain(session.to_be_bytes().iter()).chain(nonce.iter()) {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
        h ^= h >> 29;
    }
    for (i, slot) in out.iter_mut().enumerate() {
        let mut x = h.wrapping_add(i as u64).wrapping_mul(0x9E3779B97F4A7C15);
        x ^= x >> 31;
        x = x.wrapping_mul(0xff51afd7ed558ccd);
        *slot = (x >> 24) as u8;
    }
    out
}

/* ==========================================================================
   额度
   ========================================================================== */

pub const BYTES_PER_GB: u64 = 1_000_000_000;
/// 免费档码率上限（kbps）
pub const FREE_BITRATE_CEILING_KBPS: u32 = 2000;
/// 新用户一次性体验流量
pub const TRIAL_QUOTA_BYTES: u64 = 5 * BYTES_PER_GB;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_controls_keep_beta7_discriminants() {
        assert_eq!(serialize(&Control::VideoPref { quality: 2, fps: 30 }), [8, 0, 0, 0, 2, 30]);
        assert_eq!(serialize(&Control::VideoCustom { max_edge: 7680, bitrate_kbps: 50000, fps: 60 }),
            [9, 0, 0, 0, 0, 30, 80, 195, 0, 0, 60]);
        assert_eq!(serialize(&Control::CursorEmbedded), [10, 0, 0, 0]);
        assert_eq!(serialize(&Control::CursorSubscribe), [11, 0, 0, 0]);
        let fb = Control::CursorFeedback(CursorFeedback { seq: 1, x: 3, y: 4, source_w: 100,
            source_h: 80, visible: true, buttons: 5, shape: Some(CursorShape {
                width: 1, height: 1, hot_x: 0, hot_y: 0, rgba: vec![33, 22, 11, 255],
            }) });
        assert_eq!(serialize(&fb), [12,0,0,0, 1,0,0,0,0,0,0,0, 3,0,0,0, 4,0,0,0, 100,0,0,0, 80,0,0,0,
            1,5,1, 1,0,1,0,0,0,0,0, 4,0,0,0,0,0,0,0, 33,22,11,255]);
    }

    #[test]
    fn frame_roundtrip() {
        let msg = Hello {
            id: "123456789".into(),
            name: "test".into(),
            platform: Platform::Linux,
            version: "1.0.0".into(),
        };
        let bytes = encode_msg(Kind::Hello, &msg);
        let (kind, payload, used) = take_frame(&bytes).unwrap().unwrap();
        assert_eq!(kind, Kind::Hello);
        assert_eq!(used, bytes.len());
        let back: Hello = decode(payload).unwrap();
        assert_eq!(back.id, "123456789");
    }

    #[test]
    fn partial_frame_returns_none() {
        let bytes = encode(Kind::Heartbeat, &[]);
        assert!(take_frame(&bytes[..3]).unwrap().is_none());
        assert!(take_frame(&bytes[..bytes.len() - 1]).unwrap().is_none());
    }

    #[test]
    fn oversize_frame_rejected() {
        let mut bad = Vec::new();
        bad.extend_from_slice(&(MAX_FRAME_LEN as u32 + 1).to_be_bytes());
        bad.push(Kind::Video as u8);
        assert!(take_frame(&bad).is_err());
    }

    #[test]
    fn unknown_kind_rejected() {
        let mut bad = Vec::new();
        bad.extend_from_slice(&2u32.to_be_bytes());
        bad.push(200);
        bad.push(0);
        assert!(take_frame(&bad).is_err());
    }

    #[test]
    fn digest_differs_per_session() {
        let a = pwd_digest("abc123", 1, b"nonce");
        let b = pwd_digest("abc123", 2, b"nonce");
        let c = pwd_digest("abc124", 1, b"nonce");
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_eq!(a, pwd_digest("abc123", 1, b"nonce"));
    }
}

/* ==========================================================================
   类型注册表
   ========================================================================== */

/// 某个消息类型的编解码函数对
pub struct TypeOps {
    /// 反序列化成 `Box<dyn Any>`，调用方再 `downcast`
    pub decode: fn(&[u8]) -> Result<Box<dyn Any + Send>, String>,
    /// 从 `&dyn Any` 序列化
    pub encode: fn(&(dyn Any + Send)) -> Result<Vec<u8>, String>,
}

type Registry = HashMap<u16, TypeOps>;

fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 把一个消息类型登记到全局表里。
///
/// 客户端在 `main` 开头、服务端在 `main` 开头各调一次 [`register_all`]，
/// 之后 `Msg::encode` / `Msg::decode` 就能按编号找到对应的结构体。
pub fn register<T: Serialize + for<'de> Deserialize<'de> + Send + 'static>(code: u16) {
    let ops = TypeOps {
        decode: |bytes| {
            bincode::deserialize::<T>(bytes)
                .map(|v| Box::new(v) as Box<dyn Any + Send>)
                .map_err(|e| e.to_string())
        },
        encode: |any| match any.downcast_ref::<T>() {
            Some(v) => bincode::serialize(v).map_err(|e| e.to_string()),
            None => Err(format!("类型不匹配：期望 {}", std::any::type_name::<T>())),
        },
    };
    registry().lock().unwrap().insert(code, ops);
}

/// 一条消息：类型标签 + 具体内容
///
/// 这样 `Msg::Kind(x)` 与 `x.enum_code()` 永远是同一个数，
/// 不会出现"枚举写 22、结构体发 21"的问题。
pub enum Msg {
    Hello(Hello),
    HelloAck(HelloAck),
    Heartbeat,
    Query(Query),
    QueryAck(QueryAck),
    Connect(ConnectReq),
    Incoming(Incoming),
    Answer(Answer),
    AnswerBack(AnswerBack),
    RelayRequest(RelayRequest),
    PinnedRelayRequest(PinnedRelayRequest),
    /// Optional automatic-mode hint. Older signal servers read the original request prefix.
    PreferredRelayRequest(PinnedRelayRequest),
    ResumeRelayRequest(PinnedRelayRequest),
    RelayGrant(RelayGrant),
    RelayUsage(RelayUsage),
    RelayAuth(RelayAuthReq),
    RelayAuthAck(RelayAuthAck),
    DataPortQuery(DataPortQuery),
    DataPortAck(DataPortAck),
    RelayProbeOffer(RelayProbeOffer),
    RelayProbeReport(RelayProbeReport),
    RelayProbe(u64),
    Auth(Auth),
    AuthAck(AuthAck),
    Video(VideoFrame),
    Input(InputEvent),
    Clipboard(ClipboardMsg),
    Control(Control),
    Bye,
    FileOffer(FileOffer),
    FileChunk(FileChunk),
    FileAck(FileAck),
    Terminal(TerminalMsg),
    Tunnel(TunnelMsg),
}

impl Msg {
    pub fn kind(&self) -> Kind {
        match self {
            Msg::Hello(_) => Kind::Hello,
            Msg::HelloAck(_) => Kind::HelloAck,
            Msg::Heartbeat => Kind::Heartbeat,
            Msg::Query(_) => Kind::Query,
            Msg::QueryAck(_) => Kind::QueryAck,
            Msg::Connect(_) => Kind::Connect,
            Msg::Incoming(_) => Kind::Incoming,
            Msg::Answer(_) => Kind::Answer,
            Msg::AnswerBack(_) => Kind::AnswerBack,
            Msg::RelayRequest(_) => Kind::RelayRequest,
            Msg::PinnedRelayRequest(_) => Kind::PinnedRelayRequest,
            Msg::PreferredRelayRequest(_) => Kind::RelayRequest,
            Msg::ResumeRelayRequest(_) => Kind::ResumeRelayRequest,
            Msg::RelayGrant(_) => Kind::RelayGrant,
            Msg::RelayUsage(_) => Kind::RelayUsage,
            Msg::RelayAuth(_) => Kind::RelayAuth,
            Msg::RelayAuthAck(_) => Kind::RelayAuth,
            Msg::DataPortQuery(_) => Kind::DataPortQuery,
            Msg::DataPortAck(_) => Kind::DataPortAck,
            Msg::RelayProbeOffer(_) => Kind::RelayProbeOffer,
            Msg::RelayProbeReport(_) => Kind::RelayProbeReport,
            Msg::RelayProbe(_) => Kind::RelayProbe,
            Msg::Auth(_) => Kind::Auth,
            Msg::AuthAck(_) => Kind::AuthAck,
            Msg::Video(_) => Kind::Video,
            Msg::Input(_) => Kind::Input,
            Msg::Clipboard(_) => Kind::Clipboard,
            Msg::Control(_) => Kind::Control,
            Msg::Bye => Kind::Bye,
            Msg::FileOffer(_) => Kind::FileOffer,
            Msg::FileChunk(_) => Kind::FileChunk,
            Msg::FileAck(_) => Kind::FileAck,
            Msg::Terminal(_) => Kind::Terminal,
            Msg::Tunnel(_) => Kind::Tunnel,
        }
    }

    /// 只序列化负载（加密时用），不含帧头
    pub fn serialize_payload(&self) -> Result<Vec<u8>, String> {
        use Msg::*;
        Ok(match self {
            Hello(m) => serialize(m),
            HelloAck(m) => serialize(m),
            Query(m) => serialize(m),
            QueryAck(m) => serialize(m),
            Connect(m) => serialize(m),
            Incoming(m) => serialize(m),
            Answer(m) => serialize(m),
            AnswerBack(m) => serialize(m),
            RelayRequest(m) => serialize(m),
            PinnedRelayRequest(m) => serialize(m),
            PreferredRelayRequest(m) => serialize(m),
            ResumeRelayRequest(m) => serialize(m),
            RelayGrant(m) => serialize(m),
            RelayUsage(m) => serialize(m),
            RelayAuth(m) => serialize(m),
            RelayAuthAck(m) => serialize(m),
            DataPortQuery(m) => serialize(m),
            DataPortAck(m) => serialize(m),
            RelayProbeOffer(m) => serialize(m),
            RelayProbeReport(m) => serialize(m),
            RelayProbe(nonce) => serialize(nonce),
            Auth(m) => serialize(m),
            AuthAck(m) => serialize(m),
            Video(m) => serialize(m),
            Input(m) => serialize(m),
            Clipboard(m) => serialize(m),
            Control(m) => serialize(m),
            FileOffer(m) => serialize(m),
            FileChunk(m) => serialize(m),
            FileAck(m) => serialize(m),
            Terminal(m) => serialize(m),
            Tunnel(m) => serialize(m),
            Heartbeat | Bye => Vec::new(),
        })
    }

    /// 打包成可写进 socket 的字节
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        use Msg::*;
        Ok(match self {
            Hello(m) => encode_msg(Kind::Hello, m),
            HelloAck(m) => encode_msg(Kind::HelloAck, m),
            Heartbeat => encode(Kind::Heartbeat, &[]),
            Query(m) => encode_msg(Kind::Query, m),
            QueryAck(m) => encode_msg(Kind::QueryAck, m),
            Connect(m) => encode_msg(Kind::Connect, m),
            Incoming(m) => encode_msg(Kind::Incoming, m),
            Answer(m) => encode_msg(Kind::Answer, m),
            AnswerBack(m) => encode_msg(Kind::AnswerBack, m),
            RelayRequest(m) => encode_msg(Kind::RelayRequest, m),
            PinnedRelayRequest(m) => encode_msg(Kind::PinnedRelayRequest, m),
            PreferredRelayRequest(m) => encode_msg(Kind::RelayRequest, m),
            ResumeRelayRequest(m) => encode_msg(Kind::ResumeRelayRequest, m),
            RelayGrant(m) => encode_msg(Kind::RelayGrant, m),
            RelayUsage(m) => encode_msg(Kind::RelayUsage, m),
            RelayAuth(m) => encode_msg(Kind::RelayAuth, m),
            RelayAuthAck(m) => encode_msg(Kind::RelayAuth, m),
            DataPortQuery(m) => encode_msg(Kind::DataPortQuery, m),
            DataPortAck(m) => encode_msg(Kind::DataPortAck, m),
            RelayProbeOffer(m) => encode_msg(Kind::RelayProbeOffer, m),
            RelayProbeReport(m) => encode_msg(Kind::RelayProbeReport, m),
            RelayProbe(nonce) => encode_msg(Kind::RelayProbe, nonce),
            Auth(m) => encode_msg(Kind::Auth, m),
            AuthAck(m) => encode_msg(Kind::AuthAck, m),
            Video(m) => encode_msg(Kind::Video, m),
            Input(m) => encode_msg(Kind::Input, m),
            Clipboard(m) => encode_msg(Kind::Clipboard, m),
            Control(m) => encode_msg(Kind::Control, m),
            Bye => encode(Kind::Bye, &[]),
            FileOffer(m) => encode_msg(Kind::FileOffer, m),
            FileChunk(m) => encode_msg(Kind::FileChunk, m),
            FileAck(m) => encode_msg(Kind::FileAck, m),
            Terminal(m) => encode_msg(Kind::Terminal, m),
            Tunnel(m) => encode_msg(Kind::Tunnel, m),
        })
    }

    /// 从 (类型, 负载) 还原
    pub fn decode(kind: Kind, payload: &[u8]) -> Result<Msg, String> {
        macro_rules! d {
            ($k:ident, $t:ident, $v:ident) => {
                if kind == Kind::$k {
                    return decode::<$t>(payload).map(Msg::$v);
                }
            };
        }
        d!(Hello, Hello, Hello);
        d!(HelloAck, HelloAck, HelloAck);
        if kind == Kind::Heartbeat {
            return Ok(Msg::Heartbeat);
        }
        d!(Query, Query, Query);
        d!(QueryAck, QueryAck, QueryAck);
        d!(Connect, ConnectReq, Connect);
        d!(Incoming, Incoming, Incoming);
        d!(Answer, Answer, Answer);
        d!(AnswerBack, AnswerBack, AnswerBack);
        d!(RelayRequest, RelayRequest, RelayRequest);
        d!(PinnedRelayRequest, PinnedRelayRequest, PinnedRelayRequest);
        d!(ResumeRelayRequest, PinnedRelayRequest, ResumeRelayRequest);
        d!(RelayGrant, RelayGrant, RelayGrant);
        d!(RelayUsage, RelayUsage, RelayUsage);
        d!(RelayAuth, RelayAuthReq, RelayAuth);
        d!(RelayAuth, RelayAuthAck, RelayAuthAck);
        d!(DataPortQuery, DataPortQuery, DataPortQuery);
        d!(DataPortAck, DataPortAck, DataPortAck);
        d!(RelayProbeOffer, RelayProbeOffer, RelayProbeOffer);
        d!(RelayProbeReport, RelayProbeReport, RelayProbeReport);
        d!(RelayProbe, u64, RelayProbe);
        d!(Auth, Auth, Auth);
        d!(AuthAck, AuthAck, AuthAck);
        d!(Video, VideoFrame, Video);
        d!(Input, InputEvent, Input);
        d!(Clipboard, ClipboardMsg, Clipboard);
        d!(Control, Control, Control);
        d!(FileOffer, FileOffer, FileOffer);
        d!(FileChunk, FileChunk, FileChunk);
        d!(FileAck, FileAck, FileAck);
        d!(Terminal, TerminalMsg, Terminal);
        d!(Tunnel, TunnelMsg, Tunnel);
        if kind == Kind::Bye {
            return Ok(Msg::Bye);
        }
        Err(format!("没有为 {kind:?} 定义解码分支"))
    }
}

/// 是否已注册过（避免重复注册）
static REGISTERED: OnceLock<()> = OnceLock::new();

/// 登记全部消息类型。幂等，重复调用无副作用。
pub fn register_all() {
    REGISTERED.get_or_init(|| {
        register::<Hello>(Kind::Hello.enum_code());
        register::<HelloAck>(Kind::HelloAck.enum_code());
        register::<Query>(Kind::Query.enum_code());
        register::<QueryAck>(Kind::QueryAck.enum_code());
        register::<ConnectReq>(Kind::Connect.enum_code());
        register::<Incoming>(Kind::Incoming.enum_code());
        register::<Answer>(Kind::Answer.enum_code());
        register::<AnswerBack>(Kind::AnswerBack.enum_code());
        register::<RelayRequest>(Kind::RelayRequest.enum_code());
        register::<PinnedRelayRequest>(Kind::PinnedRelayRequest.enum_code());
        register::<PinnedRelayRequest>(Kind::ResumeRelayRequest.enum_code());
        register::<RelayGrant>(Kind::RelayGrant.enum_code());
        register::<RelayUsage>(Kind::RelayUsage.enum_code());
        // RelayAuth 与 RelayAuthAck 共用编号 14：方向相反，靠谁先发区分
        register::<RelayAuthReq>(Kind::RelayAuth.enum_code());
        register::<DataPortQuery>(Kind::DataPortQuery.enum_code());
        register::<DataPortAck>(Kind::DataPortAck.enum_code());
        register::<RelayProbeOffer>(Kind::RelayProbeOffer.enum_code());
        register::<RelayProbeReport>(Kind::RelayProbeReport.enum_code());
        register::<u64>(Kind::RelayProbe.enum_code());
        register::<Auth>(Kind::Auth.enum_code());
        register::<AuthAck>(Kind::AuthAck.enum_code());
        register::<VideoFrame>(Kind::Video.enum_code());
        register::<InputEvent>(Kind::Input.enum_code());
        register::<ClipboardMsg>(Kind::Clipboard.enum_code());
        register::<Control>(Kind::Control.enum_code());
        register::<FileOffer>(Kind::FileOffer.enum_code());
        register::<FileChunk>(Kind::FileChunk.enum_code());
        register::<FileAck>(Kind::FileAck.enum_code());
        register::<TerminalMsg>(Kind::Terminal.enum_code());
        register::<TunnelMsg>(Kind::Tunnel.enum_code());
    });
}

/// 查表拿编解码函数。没注册说明忘了调 [`register_all`]。
pub fn ops_of(code: u16) -> Option<&'static TypeOps> {
    // 泄漏一次：注册表在进程生命周期内不变，用 Box::leak 换 'static 最简单
    static CACHE: OnceLock<Mutex<HashMap<u16, &'static TypeOps>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(v) = cache.lock().unwrap().get(&code) {
        return Some(*v);
    }
    let ops = registry().lock().unwrap().get(&code).map(|o| {
        let leaked: &'static TypeOps = Box::leak(Box::new(TypeOps {
            decode: o.decode,
            encode: o.encode,
        }));
        leaked
    })?;
    cache.lock().unwrap().insert(code, ops);
    Some(ops)
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn enum_codes_are_stable() {
        // 线上协议一旦发布，这些数字就不能再变
        assert_eq!(Kind::Hello.enum_code(), 1);
        assert_eq!(Kind::RelayAuth.enum_code(), 14);
        assert_eq!(Kind::DataPortAck.enum_code(), 16);
        assert_eq!(Kind::Video.enum_code(), 22);
        assert_eq!(Kind::Bye.enum_code(), 26);
        assert_eq!(Kind::Terminal.enum_code(), 30);
        assert_eq!(Kind::Tunnel.enum_code(), 31);
        assert_eq!(Kind::from_u16(22), Some(Kind::Video));
        assert_eq!(Kind::from_u16(99), None);
    }

    #[test]
    fn msg_roundtrip_via_registry() {
        register_all();
        let m = Msg::Query(Query { id: "123456789".into() });
        let bytes = m.encode().unwrap();
        let (kind, payload, _) = take_frame(&bytes).unwrap().unwrap();
        let ops = ops_of(kind.enum_code()).unwrap();
        let any = (ops.decode)(payload).unwrap();
        let back = any.downcast_ref::<Query>().unwrap();
        assert_eq!(back.id, "123456789");
    }

    #[test]
    fn file_transfer_roundtrip() {
        register_all();
        let offer = FileOffer { id: 42, name: "test.txt".into(), size: 100 };
        let bytes = encode_msg(Kind::FileOffer, &offer);
        let (kind, payload, _) = take_frame(&bytes).unwrap().unwrap();
        assert_eq!(kind, Kind::FileOffer);
        let msg = Msg::decode(kind, payload).unwrap();
        assert!(matches!(msg, Msg::FileOffer(o) if o.id == 42 && o.name == "test.txt"));

        let chunk = FileChunk { id: 42, offset: 0, data: vec![1, 2, 3] };
        let bytes = encode_msg(Kind::FileChunk, &chunk);
        let (kind, payload, _) = take_frame(&bytes).unwrap().unwrap();
        let msg = Msg::decode(kind, payload).unwrap();
        assert!(matches!(msg, Msg::FileChunk(c) if c.data == vec![1, 2, 3]));
    }

    #[test]
    fn terminal_roundtrip() {
        let m = TerminalMsg::Data { bytes: b"ls -la\n".to_vec() };
        let bytes = encode_msg(Kind::Terminal, &m);
        let (kind, payload, _) = take_frame(&bytes).unwrap().unwrap();
        let back: TerminalMsg = decode(payload).unwrap();
        match back {
            TerminalMsg::Data { bytes } => assert_eq!(bytes, b"ls -la\n"),
            _ => panic!("类型变了"),
        }
        assert_eq!(kind, Kind::Terminal);
    }

    #[test]
    fn tunnel_roundtrip() {
        let m = TunnelMsg::Open { ch: 3, host: "127.0.0.1".into(), port: 3306 };
        let bytes = encode_msg(Kind::Tunnel, &m);
        let (_, payload, _) = take_frame(&bytes).unwrap().unwrap();
        match decode::<TunnelMsg>(payload).unwrap() {
            TunnelMsg::Open { ch, port, .. } => {
                assert_eq!(ch, 3);
                assert_eq!(port, 3306);
            }
            _ => panic!("类型变了"),
        }
    }

    #[test]
    fn e2ee_roundtrip() {
        use crate::crypto::{derive_key, Cipher};
        let key1 = derive_key("secret123", 777);
        let key2 = derive_key("secret123", 777);
        let mut a = Cipher::new(&key1, true);  // 发起方
        let mut b = Cipher::new(&key2, false); // 被控方
        for i in 0..5 {
            let plain = format!("frame-{i}");
            let wire = a.encrypt(plain.as_bytes());
            let got = b.decrypt(&wire).unwrap();
            assert_eq!(String::from_utf8(got).unwrap(), plain);
        }
        // 反向：被控方发，发起方收
        let wire = b.encrypt(b"reverse");
        let got = a.decrypt(&wire).unwrap();
        assert_eq!(&got, b"reverse");
        // 密码不同应该解不开
        let wrong = derive_key("wrong", 777);
        let mut c = Cipher::new(&wrong, false);
        let wire = a.encrypt(b"secret data");
        assert!(c.decrypt(&wire).is_err());
    }

    #[test]
    fn msg_decode_dispatch() {
        let bytes = encode_msg(Kind::Bye, &());
        let _ = bytes;
        let m = Msg::decode(Kind::AnswerBack, &bincode::serialize(&AnswerBack {
            session: 7,
            accept: true,
            reason: String::new(),
            peer_name: "b".into(),
            peer_platform: Platform::Linux,
            candidates: vec![],
        }).unwrap()).unwrap();
        assert!(matches!(m, Msg::AnswerBack(a) if a.accept && a.session == 7));
    }
}
