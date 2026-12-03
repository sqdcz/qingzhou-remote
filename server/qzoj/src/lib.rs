//! 轻舟远程 · 服务端内核
//!
//! 四种角色（通过 [`run`] 的 role 参数选择）：
//!
//! ```text
//!   all       信令 + 中继 + 管理后台（单机部署用这个）
//!   signal    只起信令
//!   relay     只起中继
//!   api       只起管理后台
//! ```
//!
//! 客户端 exe 里带 `--server [role]` 参数时会直接调到这里的 [`run`]，
//! 实现「一个文件两种模式」。配置全部走环境变量，见 [`Config::from_env`]。

pub mod api;
pub mod db;
pub mod log;
pub mod model;
pub mod net;
pub mod relay;
pub mod signal;

use std::path::PathBuf;

use qzoj_proto::SessionId;
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct Config {
    pub listen_host: String,
    /// 对外公布的地址，写进 RelayGrant 的 relay 字段
    pub public_host: String,
    pub signal_port: u16,
    pub relay_port: u16,
    /// 客户端之间直连用的端口（被控端监听）
    pub data_port: u16,
    pub api_port: u16,
    pub secret: String,
    pub db_path: PathBuf,
    pub admin_token: String,
    pub log_path: Option<String>,
}

impl Config {
    fn from_env() -> Self {
        let get = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
        let port = |k: &str, d: u16| -> u16 {
            std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
        };
        Self {
            listen_host: get("QZOJ_LISTEN", "0.0.0.0"),
            public_host: get("QZOJ_PUBLIC", "127.0.0.1"),
            signal_port: port("QZOJ_SIGNAL_PORT", 21116),
            relay_port: port("QZOJ_RELAY_PORT", 21117),
            data_port: port("QZOJ_DATA_PORT", 21118),
            api_port: port("QZOJ_API_PORT", 8080),
            secret: get("QZOJ_SECRET", "qingzhou-dev-secret-change-me"),
            db_path: PathBuf::from(get("QZOJ_DB", "data/qzoj.db")),
            admin_token: get("QZOJ_ADMIN_TOKEN", "admin"),
            log_path: std::env::var("QZOJ_LOG").ok(),
        }
    }
}

/// 中继令牌：由 secret 和 session 派生，信令与中继各自算，不用共享状态
pub fn make_relay_token(secret: &str, session: SessionId) -> String {
    let mut h = Sha256::new();
    h.update(secret.as_bytes());
    h.update(session.to_be_bytes());
    h.update(b"relay");
    hex::encode(&h.finalize()[..16])
}

/// 启动服务端。role 取 all/signal/relay/api。
/// 独立 main 默认 all；客户端 exe 带 `--server [role]` 时调到这儿。
pub fn run(role_arg: &str) -> Result<(), String> {
    let role = if role_arg.is_empty() { "all" } else { role_arg }.to_string();

    if role == "-h" || role == "--help" || role == "help" {
        println!(
            "轻舟远程 服务端 v1.0.0\n\n\
             用法：qingzhou --server [all|signal|relay|api]\n\n\
             环境变量：\n\
              QZOJ_LISTEN       监听地址，默认 0.0.0.0\n\
              QZOJ_PUBLIC       对外地址，默认 127.0.0.1\n\
              QZOJ_SIGNAL_PORT  信令端口，默认 21116\n\
              QZOJ_RELAY_PORT   中继端口，默认 21117\n\
              QZOJ_DATA_PORT    直连端口，默认 21118\n\
              QZOJ_API_PORT     管理后台端口，默认 8080\n\
              QZOJ_SECRET       中继令牌密钥，生产环境必须改\n\
              QZOJ_DB           SQLite 路径，默认 data/qzoj.db\n\
              QZOJ_ADMIN_TOKEN  后台登录令牌，默认 admin\n\
              QZOJ_LOG          日志文件路径（可选）"
        );
        return Ok(());
    }

    let cfg = Config::from_env();
    log::init(cfg.log_path.as_deref());

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("运行时创建失败");

    let result = rt.block_on(async move {
        let db = db::open(&cfg.db_path)?;
        db::migrate_settings(&db);
        // QZOJ_UNLIMITED 只作为**首次启动的默认值**；之后以数据库为准，
        // 因为后台可以随时改，环境变量每次启动都覆盖会让人以为开关失效。
        if db::get_setting(&db, "unlimited").is_none() {
            let on = std::env::var("QZOJ_UNLIMITED")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            db::set_setting(&db, "unlimited", if on { "1" } else { "0" });
        }
        log::info(&format!("数据库：{}", cfg.db_path.display()));
        // 打一条 debug 出来：既是"级别确实生效"的自我证明，
        // 也让运维一眼确认当前是详细模式（排查连接问题时要看的就是这些行）
        log::debug("详细日志已开启：信令连接、撮合、中继分配都会逐条输出");
        log::info(&format!(
            "流量策略：{}（后台可改）",
            if db::unlimited(&db) { "无限，不计费" } else { "按配额计费" }
        ));

        match role.as_str() {
            "signal" => {
                let s = signal::Signal::new(db, cfg);
                s.run().await
            }
            "relay" => {
                let r = relay::Relay::new(cfg, db);
                r.run().await
            }
            "api" => api::run(cfg, db).await,
            other => {
                if other != "all" {
                    log::warn(&format!("未知角色 {other}，按 all 处理"));
                }
                // 单机部署：三个服务并发跑，任意一个退出就整体退出
                let c2 = cfg.clone();
                let c3 = cfg.clone();
                let s = signal::Signal::new(db.clone(), cfg);
                let r = relay::Relay::new(c2, db.clone());
                let db3 = db;
                let a = tokio::spawn(async move {
                    if let Err(e) = api::run(c3, db3).await {
                        log::error(&format!("管理接口退出：{e}"));
                    }
                });
                tokio::select! {
                    v = s.run() => { a.abort(); v }
                    v = r.run() => { a.abort(); v }
                }
            }
        }
    });

    if let Err(e) = &result {
        log::error(e);
    }
    result
}

/// 内嵌模式：客户端启动时在后台线程拉起服务端。
/// 与独立 run 的区别：出错只记日志，绝不退出进程（否则会把客户端 GUI 一起干掉）。
/// 用检查端口的方式避免重复启动（比如已有服务端在跑）。
pub fn spawn_embedded() {
    use std::net::TcpListener;

    // 信令端口被占用说明已有服务端在跑，不再重复起
    let port: u16 = std::env::var("QZOJ_SIGNAL_PORT")
        .ok().and_then(|v| v.parse().ok()).unwrap_or(21116);
    if TcpListener::bind(("127.0.0.1", port)).is_err() {
        log::info("内置服务端：检测到已有服务端在运行，跳过");
        return;
    }

    std::thread::Builder::new()
        .name("qz-embedded-server".into())
        .spawn(|| {
            if let Err(e) = run("all") {
                log::warn(&format!("内置服务端退出：{e}"));
            }
        })
        .ok();
}
