//! 管理接口 + 后台页面。
//!
//! 手写一个够用的 HTTP/1.1 服务，不引 axum——只为十来个 JSON 接口
//! 拉一整套框架不划算，编译时间也会翻倍。
//!
//! 认证：所有 `/api/*` 需要 `Authorization: Bearer <admin_token>`。
//! 后台页面本身是公开的静态文件，数据全靠带令牌的 fetch 拿。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::log;
use crate::db::{self, Db};
use crate::Config;

/// 后台页面（编译期内嵌，部署时只要一个二进制）
const ADMIN_HTML: &str = include_str!("../web/index.html");

pub async fn run(cfg: Config, db: Db) -> Result<(), String> {
    let addr = format!("{}:{}", cfg.listen_host, cfg.api_port);
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("管理接口端口 {addr} 绑定失败：{e}"))?;
    log::info(&format!("管理后台 http://{addr}"));

    let ctx = Arc::new(Ctx {
        db,
        token: cfg.admin_token.clone(),
    });

    loop {
        let (sock, peer) = match listener.accept().await {
            Ok(v) => v,
            Err(_) => continue,
        };
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let _ = handle(sock, peer, ctx).await;
        });
    }
}

struct Ctx {
    db: Db,
    token: String,
}

struct Req {
    method: String,
    path: String,
    query: HashMap<String, String>,
    authed: bool,
    body: String,
}

async fn handle(mut sock: TcpStream, _peer: SocketAddr, ctx: Arc<Ctx>) -> Result<(), String> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];

    // 读到头部结束
    let head_end;
    loop {
        let n = sock.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(p) = find_sub(&raw, b"\r\n\r\n") {
            head_end = p + 4;
            break;
        }
        if raw.len() > 64 * 1024 {
            return Ok(());
        }
    }

    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();

    let mut content_len = 0usize;
    let mut auth = String::new();
    for line in lines {
        // 只把**头部字段名**小写化，值必须原样保留。
        // 之前整行 to_ascii_lowercase，导致 "Bearer admin" 变成 "bearer admin"，
        // 后面 strip_prefix("Bearer ") 匹配失败，管理后台登录后所有接口都 401。
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => content_len = value.parse().unwrap_or(0),
            "authorization" => auth = value.to_string(),
            _ => {}
        }
    }

    // 读 body
    let mut body = raw[head_end..].to_vec();
    while body.len() < content_len {
        let n = sock.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&body[..body.len().min(content_len.max(body.len()))]).to_string();

    let (path, query) = split_query(&target);
    // 认证方案名 Bearer 按 RFC 6750 大小写不敏感，这里两种都认
    let scheme_len = "Bearer ".len();
    let authed = auth
        .get(..scheme_len)
        .filter(|p| p.eq_ignore_ascii_case("Bearer "))
        .map(|_| auth[scheme_len..].trim() == ctx.token)
        .unwrap_or(false);

    let req = Req {
        method: method.clone(),
        path: path.clone(),
        query,
        authed,
        body,
    };

    let (status, ctype, payload) = route(&ctx, req).await?;
    respond(&mut sock, status, &ctype, &payload).await
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn split_query(target: &str) -> (String, HashMap<String, String>) {
    let mut it = target.splitn(2, '?');
    let path = it.next().unwrap_or("/").to_string();
    let mut q = HashMap::new();
    if let Some(rest) = it.next() {
        for pair in rest.split('&') {
            let mut kv = pair.splitn(2, '=');
            let k = kv.next().unwrap_or("");
            let v = kv.next().unwrap_or("");
            q.insert(url_decode(k), url_decode(v));
        }
    }
    (path, q)
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let h = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(h, 16).unwrap_or(b'?'));
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

async fn route(ctx: &Ctx, req: Req) -> Result<(u16, String, Vec<u8>), String> {
    let json = "application/json; charset=utf-8".to_string();
    let html = "text/html; charset=utf-8".to_string();

    // 静态页不需要令牌
    if req.path == "/" || req.path == "/index.html" {
        return Ok((200, html, ADMIN_HTML.as_bytes().to_vec()));
    }
    if req.path == "/favicon.ico" {
        return Ok((204, "image/x-icon".into(), vec![]));
    }

    if !req.path.starts_with("/api/") {
        return Ok((404, json, br#"{"error":"not found"}"#.to_vec()));
    }

    // 登录接口自己校验
    if req.path == "/api/login" {
        let ok = req
            .body
            .contains(&ctx.token)
            && req.body.contains("token");
        let body = serde_json::json!({"ok": ok});
        return Ok((if ok { 200 } else { 401 }, json, serde_json::to_vec(&body).unwrap()));
    }

    // 客户端查自己用量：不需要后台令牌，只按 ID 查（用量信息本身不敏感）
    if let Some(rest) = req.path.strip_prefix("/api/client/usage") {
        if req.method == "GET" {
            let id = req.query.get("id").cloned().unwrap_or_default();
            if id.is_empty() {
                return Ok((400, json.clone(), r#"{"error":"missing id"}"#.as_bytes().to_vec()));
            }
            let q = db::client_quota(&ctx.db, &id)?;
            return Ok((200, json, serde_json::to_vec(&q).unwrap()));
        }
    }

    if !req.authed {
        return Ok((
            401,
            json.clone(),
            serde_json::to_vec(&serde_json::json!({"error":"未登录或令牌无效"})).unwrap(),
        ));
    }

    let out = match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/overview") => {
            let stats = db::stats(&ctx.db);
            let hourly = db::hourly_relay(&ctx.db);
            let plans = db::list_plans(&ctx.db);
            serde_json::json!({
                "stats": stats,
                "hourly": hourly.iter().map(|(t, b)| serde_json::json!({"t": t, "bytes": b})).collect::<Vec<_>>(),
                "plans": plans,
            })
        }
        ("GET", "/api/devices") => {
            let kw = req.query.get("keyword").cloned().unwrap_or_default();
            let page: i64 = req.query.get("page").and_then(|v| v.parse().ok()).unwrap_or(0);
            let size = 20i64;
            let rows = db::list_devices(&ctx.db, size, page * size, &kw);
            let total = db::count_devices(&ctx.db, &kw);
            serde_json::json!({"rows": rows, "total": total, "page": page, "size": size})
        }
        ("GET", "/api/sessions") => {
            let page: i64 = req.query.get("page").and_then(|v| v.parse().ok()).unwrap_or(0);
            let rows = db::list_sessions(&ctx.db, 30, page * 30);
            serde_json::json!({"rows": rows, "page": page})
        }
        ("GET", "/api/orders") => {
            let rows = db::list_orders(&ctx.db, 100);
            serde_json::json!({"rows": rows})
        }
        ("GET", "/api/events") => {
            let rows = db::list_events(&ctx.db, 80);
            serde_json::json!({"rows": rows})
        }
        ("GET", "/api/plans") => {
            let rows = db::list_plans(&ctx.db);
            serde_json::json!({"rows": rows})
        }
        // 全局配置：目前只有流量策略，后面加别的直接往里塞
        ("GET", "/api/config") => {
            serde_json::json!({
                "unlimited": db::unlimited(&ctx.db),
                "trial_gb": qzoj_proto::TRIAL_QUOTA_BYTES as f64 / 1e9,
                "log_level": std::env::var("QZOJ_LOG_LEVEL").unwrap_or_else(|_| "info".into()),
            })
        }
        ("POST", "/api/config") => {
            if let Some(v) = req.query.get("unlimited") {
                let on = v == "1" || v.eq_ignore_ascii_case("true");
                db::set_unlimited(&ctx.db, on);
                log::info(&format!("后台切换流量策略：{}", if on { "无限" } else { "计费" }));
            }
            serde_json::json!({"ok": true, "unlimited": db::unlimited(&ctx.db)})
        }
        // 单台设备详情
        ("GET", p) if p.starts_with("/api/devices/") && !p.ends_with("/ban") && !p.ends_with("/grant") && !p.ends_with("/quota") => {
            let id = p.trim_start_matches("/api/devices/");
            db::device_detail(&ctx.db, id)?
        }
        // 改权益：体验流量 / 付费余额 / 免计费，三个都可选
        ("POST", p) if p.starts_with("/api/devices/") && p.ends_with("/quota") => {
            let id = p.trim_start_matches("/api/devices/").trim_end_matches("/quota");
            let gb = |k: &str| req.query.get(k).and_then(|v| v.parse::<f64>().ok());
            let unl = req.query.get("unlimited").map(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            db::set_device_quota(&ctx.db, id, gb("trial_gb"), gb("paid_gb"), unl)?;
            log::info(&format!("后台修改设备权益：{id}"));
            db::device_detail(&ctx.db, id)?
        }
        ("POST", p) if p.starts_with("/api/devices/") && p.ends_with("/ban") => {
            let id = p.trim_start_matches("/api/devices/").trim_end_matches("/ban");
            let banned = req.body.contains("true");
            db::set_banned(&ctx.db, id, banned)?;
            db::add_event(
                &ctx.db,
                "warn",
                "device",
                &format!("{} {}", if banned { "停用" } else { "恢复" }, id),
            );
            serde_json::json!({"ok": true})
        }
        ("POST", p) if p.starts_with("/api/devices/") && p.ends_with("/grant") => {
            let id = p.trim_start_matches("/api/devices/").trim_end_matches("/grant");
            let gb = req
                .query
                .get("gb")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(10.0);
            db::grant_bytes(&ctx.db, id, (gb * 1e9) as i64, "后台手工发放")?;
            serde_json::json!({"ok": true, "gb": gb})
        }
        ("POST", p) if p.starts_with("/api/orders/") && p.ends_with("/refund") => {
            let id: i64 = p
                .trim_start_matches("/api/orders/")
                .trim_end_matches("/refund")
                .parse()
                .unwrap_or(0);
            let conn = ctx.db.lock().unwrap();
            conn.execute(
                "UPDATE orders SET status='refunded' WHERE id=?1",
                rusqlite::params![id],
            )
            .map_err(|e| e.to_string())?;
            drop(conn);
            db::add_event(&ctx.db, "warn", "order", &format!("订单 {id} 已退款"));
            serde_json::json!({"ok": true})
        }
        _ => {
            return Ok((
                404,
                json,
                serde_json::to_vec(&serde_json::json!({"error":"未知接口"})).unwrap(),
            ))
        }
    };

    Ok((200, json, serde_json::to_vec(&out).unwrap()))
}

async fn respond(
    sock: &mut TcpStream,
    status: u16,
    ctype: &str,
    body: &[u8],
) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    sock.write_all(head.as_bytes()).await.map_err(|e| e.to_string())?;
    sock.write_all(body).await.map_err(|e| e.to_string())?;
    sock.flush().await.ok();
    Ok(())
}
