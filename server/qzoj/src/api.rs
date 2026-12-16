//! 管理接口 + 后台页面。
//!
//! 手写一个够用的 HTTP/1.1 服务，不引 axum——只为十来个 JSON 接口
//! 拉一整套框架不划算，编译时间也会翻倍。
//!
//! 认证：所有 `/api/*` 需要 `Authorization: Bearer <admin_token>`。
//! 后台页面本身是公开的静态文件，数据全靠带令牌的 fetch 拿。

#[path = "crossdesk.rs"]
mod crossdesk;
#[path = "web_traffic.rs"]
mod web_traffic;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::db::{self, Db};
use crate::log;
use crate::ws;
use crate::Config;

/// 后台页面（编译期内嵌，部署时只要一个二进制）
const ADMIN_HTML: &str = include_str!("../web/index.html");
/// 网页被控端页面。和后台是两个独立的 HTML，互不影响

/// 后台首页右上角的入口，替换 `<!--WEB_ENTRY-->` 占位
const WEB_ENTRY: &str = r#"<a class="weblink" href="/web" target="_blank" rel="noopener" title="用浏览器作为被控端">网页被控</a>"#;

pub async fn run(cfg: Config, db: Db) -> Result<(), String> {
    let addr = crate::net::endpoint(&cfg.listen_host, cfg.api_port);
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| crate::net::bind_error("管理接口端口", &addr, cfg.api_port, "QZOJ_API_PORT", &e))?;
    log::info(&format!("管理后台 http://{addr}"));

    let ctx = Arc::new(Ctx {
        db,
        token: cfg.admin_token.clone(),
        bridge_ip: match listener.local_addr().map_err(|e| e.to_string())?.ip() {
            std::net::IpAddr::V4(ip) if ip.is_unspecified() => std::net::Ipv4Addr::LOCALHOST.into(),
            std::net::IpAddr::V6(ip) if ip.is_unspecified() => std::net::Ipv6Addr::LOCALHOST.into(),
            ip => ip,
        },
        public_host: cfg.public_host,
        signal_port: cfg.signal_port,
        relay_port: cfg.relay_port,
        relay_secret: cfg.secret,
        account_registration: std::env::var("QZOJ_ACCOUNT_REGISTRATION").as_deref() == Ok("1"),
        account_workers: Arc::new(tokio::sync::Semaphore::new(2)),
        admin_mail_last: std::sync::Mutex::new(None),
        web_traffic: web_traffic::WebTraffic::from_env(),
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
    bridge_ip: std::net::IpAddr,
    public_host: String,
    signal_port: u16,
    relay_port: u16,
    relay_secret: String,
    account_registration: bool,
    account_workers: Arc<tokio::sync::Semaphore>,
    admin_mail_last: std::sync::Mutex<Option<std::time::Instant>>,
    web_traffic: web_traffic::WebTraffic,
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
    let header_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let n = tokio::time::timeout_at(header_deadline, sock.read(&mut chunk))
            .await.map_err(|_| "HTTP header timeout".to_string())?
            .map_err(|e| e.to_string())?;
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

    if head_end > 64 * 1024 {
        return Ok(());
    }
    let head = String::from_utf8_lossy(&raw[..head_end]);
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/");
    let (path, query) = split_query(target);
    let account_path = path.starts_with("/account/");
    // Credentials reach this HTTP listener through a same-host TLS proxy or local client.
    if account_path && !_peer.ip().is_loopback() {
        return respond(&mut sock, 403, "application/json", br#"{"error":"local_gateway_required"}"#).await;
    }
    if !account_path && !crate::access::allow_admin(&crate::access::whitelist_raw(&ctx.db), _peer.ip()) {
        return respond(&mut sock, 403, "application/json; charset=utf-8", br#"{"error":"forbidden"}"#).await;
    }

    if method == "GET" {
        if path == "/donation.png" {
            return respond(&mut sock, 200, "image/png", include_bytes!("../../../website/donation.png")).await;
        }
        if let Some((media_type, bytes)) = crossdesk::asset(&path) {
            return respond_with_headers(&mut sock, 200, media_type, bytes, crossdesk::HEADERS).await;
        }
        if let Some((media_type, bytes)) = viewer_asset(&path) {
            return respond_with_headers(&mut sock, 200, media_type, bytes, VIEWER_HEADERS).await;
        }
    }

    let mut content_len = 0usize;
    let mut auth = String::new();
    let mut json_content = false;
    let mut transfer_encoding = false;
    for line in lines {
        // 只把**头部字段名**小写化，值必须原样保留。
        // 之前整行 to_ascii_lowercase，导致 "Bearer admin" 变成 "bearer admin"，
        // 后面 strip_prefix("Bearer ") 匹配失败，管理后台登录后所有接口都 401。
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => content_len = value.parse().unwrap_or(0),
            "authorization" => auth = value.to_string(),
            "transfer-encoding" => transfer_encoding = true,
            "content-type" => json_content = value.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json"),
            _ => {}
        }
    }

    if matches!(path.as_str(), "/ws" | "/relay-ws") {
        let relay = path == "/relay-ws";
        let key = match ws::handshake_key(&head, relay, _peer.ip().is_loopback()) {
            Ok(key) => key,
            Err(ws::HandshakeError::Invalid) => {
                return respond(&mut sock, 400, "text/plain", b"Invalid WebSocket handshake").await;
            }
            Err(ws::HandshakeError::Origin) => {
                return respond(&mut sock, 403, "text/plain", b"WebSocket origin denied").await;
            }
        };
        ws::upgrade(&mut sock, key).await?;
        let leftover = raw.split_off(head_end);
        if relay {
            return ws::relay_bridge(sock, leftover, SocketAddr::new(ctx.bridge_ip, ctx.relay_port), &ctx.relay_secret, &ctx.db).await;
        }
        return ws::signal_bridge(sock, leftover, SocketAddr::new(ctx.bridge_ip, ctx.signal_port)).await;
    }

    if account_path {
        use crate::account;
        if let Some((mime, bytes)) = account::asset(&method, &path, ctx.account_registration, crate::mail::configured()) {
            return respond_with_headers(&mut sock, 200, mime, &bytes, account::HEADERS).await;
        }
        if content_len > account::body_limit(&path) || (method == "POST" && !json_content) {
            return respond(&mut sock, 400, "application/json", br#"{"error":"invalid_request"}"#).await;
        }
        let mut body = raw[head_end..].to_vec();
        body.truncate(content_len);
        let received = body.len();
        body.resize(content_len, 0);
        tokio::time::timeout(std::time::Duration::from_secs(5), sock.read_exact(&mut body[received..]))
            .await.map_err(|_| "Account request body timeout".to_string())?
            .map_err(|e| e.to_string())?;
        let (status, value) = if method == "GET" && path == "/account/tailscale/devices" {
            match account::identity(&ctx.db, &auth) {
                Ok(owner) => crate::account_tailscale::devices(&owner).await,
                Err(error) => error,
            }
        } else if method == "POST" && account::is_email_path(&path) {
            account::email_route(&ctx.db, &path, &body).await
        } else if method == "POST" && (path == "/account/device/approve" || (path == "/account/register" && ctx.account_registration)) {
            // Password hashing uses a bounded pool and runs outside the async executor.
            let Ok(permit) = ctx.account_workers.clone().try_acquire_owned() else {
                return respond_with_headers(&mut sock, 429, "application/json", br#"{"error":"slow_down"}"#, account::HEADERS).await;
            };
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                account::route(&ctx.db, &method, &path, &auth, &body, _peer.ip(), ctx.account_registration)
            }).await.unwrap_or_else(|_| (500, serde_json::json!({"error":"server_error"})))
        } else {
            account::route(&ctx.db, &method, &path, &auth, &body, _peer.ip(), ctx.account_registration)
        };
        return respond_with_headers(&mut sock, status, "application/json", value.to_string().as_bytes(), account::HEADERS).await;
    }

    // 认证方案名 Bearer 按 RFC 6750 大小写不敏感，这里两种都认
    let scheme_len = "Bearer ".len();
    let authed = auth
        .get(..scheme_len)
        .filter(|p| p.eq_ignore_ascii_case("Bearer "))
        .map(|_| auth[scheme_len..].trim() == ctx.token)
        .unwrap_or(false);

    if matches!(path.as_str(), "/api/web-traffic" | "/api/web-traffic/block" | "/api/web-traffic/unblock") {
        const JSON: &str = "application/json; charset=utf-8";
        const INVALID: &[u8] = br#"{"error":"invalid_request"}"#;
        if !authed {
            return respond(&mut sock, 401, JSON, ADMIN_UNAUTHORIZED.as_bytes()).await;
        }
        let block = match (method.as_str(), path.as_str()) {
            ("GET", "/api/web-traffic") => None,
            ("POST", "/api/web-traffic/block") => Some(true),
            ("POST", "/api/web-traffic/unblock") => Some(false),
            _ => return respond(&mut sock, 404, JSON, br#"{"error":"not_found"}"#).await,
        };
        if transfer_encoding || (block.is_none() && content_len != 0)
            || (block.is_some() && (!json_content || content_len == 0 || content_len > web_traffic::MAX_BODY))
        {
            return respond(&mut sock, 400, JSON, INVALID).await;
        }
        let mut body = raw.split_off(head_end);
        body.truncate(content_len);
        let received = body.len();
        body.resize(content_len, 0);
        if !matches!(tokio::time::timeout(std::time::Duration::from_secs(5), sock.read_exact(&mut body[received..])).await, Ok(Ok(_))) {
            return respond(&mut sock, 400, JSON, INVALID).await;
        }
        let (status, value) = tokio::task::spawn_blocking(move || match block {
            Some(blocked) => ctx.web_traffic.change(&body, blocked),
            None => (200, ctx.web_traffic.report()),
        })
        .await
        .unwrap_or_else(|_| (503, serde_json::json!({"error":"web_traffic_unavailable"})));
        return respond(&mut sock, status, JSON, value.to_string().as_bytes()).await;
    }

    if path == "/api/mail/send" {
        if method != "POST" || !json_content || content_len > 28 * 1024 {
            return respond(&mut sock, 400, "application/json", br#"{"error":"invalid_request"}"#).await;
        }
        let mut body = raw[head_end..].to_vec();
        body.truncate(content_len);
        let received = body.len();
        body.resize(content_len, 0);
        tokio::time::timeout(std::time::Duration::from_secs(5), sock.read_exact(&mut body[received..]))
            .await.map_err(|_| "Mail request body timeout".to_string())?
            .map_err(|e| e.to_string())?;
        raw.truncate(head_end);
        raw.extend_from_slice(&body);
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

const ADMIN_UNAUTHORIZED: &str = r#"{"error":"未登录或令牌无效"}"#;

const VIEWER_HEADERS: &str = concat!(
    "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; ",
    "connect-src 'self'; img-src 'self' blob:; media-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n",
    "Permissions-Policy: display-capture=(self), camera=(), microphone=()\r\n",
    "Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n",
);

fn viewer_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    const JS: &str = "text/javascript; charset=utf-8";
    Some(match path {
        "/providers/nodes/" | "/providers/nodes/index.html" => ("text/html; charset=utf-8", include_bytes!("../../../web/providers/nodes/index.html")),
        "/providers/nodes/nodes.mjs" => (JS, include_bytes!("../../../web/providers/nodes/nodes.mjs")),
        "/providers/nodes/nodes.css" => ("text/css; charset=utf-8", include_bytes!("../../../web/providers/nodes/nodes.css")),
        "/web" | "/web/" | "/web/index.html" => ("text/html; charset=utf-8", include_bytes!("../../../web/index.html")),
        "/host/main.mjs" => (JS, include_bytes!("../../../web/host/main.mjs")),
        "/host/session.mjs" => (JS, include_bytes!("../../../web/host/session.mjs")),
        "/host/capture.mjs" => (JS, include_bytes!("../../../web/host/capture.mjs")),
        "/host/host.css" => ("text/css; charset=utf-8", include_bytes!("../../../web/host/host.css")),
        "/viewer" | "/viewer/" | "/viewer.html" => (
            "text/html; charset=utf-8",
            include_bytes!("../../../web/viewer.html"),
        ),
        "/viewer/viewer.css" => ("text/css; charset=utf-8", include_bytes!("../../../web/viewer/viewer.css")),
        "/viewer/account.mjs" => (JS, include_bytes!("../../../web/viewer/account.mjs")),
        "/viewer/main.mjs" => (JS, include_bytes!("../../../web/viewer/main.mjs")),
        "/viewer/session.mjs" => (JS, include_bytes!("../../../web/viewer/session.mjs")),
        "/viewer/protocol.mjs" => (JS, include_bytes!("../../../web/viewer/protocol.mjs")),
        "/viewer/quality.mjs" => (JS, include_bytes!("../../../web/viewer/quality.mjs")),
        "/viewer/input.mjs" => (JS, include_bytes!("../../../web/viewer/input.mjs")),
        "/viewer/video.mjs" => (JS, include_bytes!("../../../web/viewer/video.mjs")),
        "/viewer/vendor/chacha.mjs" => (JS, include_bytes!("../../../web/viewer/vendor/chacha.mjs")),
        "/viewer/vendor/_arx.mjs" => (JS, include_bytes!("../../../web/viewer/vendor/_arx.mjs")),
        "/viewer/vendor/_poly1305.mjs" => (JS, include_bytes!("../../../web/viewer/vendor/_poly1305.mjs")),
        "/viewer/vendor/utils.mjs" => (JS, include_bytes!("../../../web/viewer/vendor/utils.mjs")),
        "/viewer/vendor/LICENSE" => (
            "text/plain; charset=utf-8",
            include_bytes!("../../../web/viewer/vendor/LICENSE"),
        ),
        _ => return None,
    })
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

async fn send_admin_mail(ctx: &Ctx, body: &str) -> (u16, serde_json::Value) {
    use serde_json::json;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct MailRequest {
        account: String,
        subject: String,
        text: String,
    }
    let Ok(request) = serde_json::from_str::<MailRequest>(body) else {
        return (400, json!({"error":"invalid_request"}));
    };
    if !crate::mail::configured() {
        return (503, json!({"error":"mail_unavailable"}));
    }
    let recipient = match crate::account::verified_email(&ctx.db, request.account.trim()) {
        Ok(Some(recipient)) => recipient,
        Ok(None) => return (404, json!({"error":"verified_recipient_not_found"})),
        Err(_) => return (500, json!({"error":"server_error"})),
    };
    if crate::mail::validate_message(&recipient, &request.subject, &request.text).is_err() {
        return (400, json!({"error":"invalid_request"}));
    }
    {
        let Ok(mut last) = ctx.admin_mail_last.lock() else {
            return (500, json!({"error":"server_error"}));
        };
        let now = std::time::Instant::now();
        if last.is_some_and(|at| now.duration_since(at) < std::time::Duration::from_secs(3)) {
            return (429, json!({"error":"slow_down"}));
        }
        *last = Some(now);
    }
    match crate::mail::send(&recipient, &request.subject, &request.text).await {
        Ok(()) => (200, json!({"ok":true})),
        Err(_) => (502, json!({"error":"mail_delivery_failed"})),
    }
}

async fn route(ctx: &Ctx, req: Req) -> Result<(u16, String, Vec<u8>), String> {
    let json = "application/json; charset=utf-8".to_string();
    let html = "text/html; charset=utf-8".to_string();

    // 网页被控端


    // 后台首页。顺手把「网页被控」的入口塞进去，不然没人知道有这个页面
    if req.path == "/" || req.path == "/index.html" {
        if ADMIN_HTML.contains("<!--WEB_ENTRY-->") {
            let page = ADMIN_HTML.replace("<!--WEB_ENTRY-->", WEB_ENTRY);
            return Ok((200, html, page.into_bytes()));
        }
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
    if let Some(_rest) = req.path.strip_prefix("/api/client/usage") {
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
            ADMIN_UNAUTHORIZED.as_bytes().to_vec(),
        ));
    }

    if matches!((req.method.as_str(), req.path.as_str()), ("POST", "/api/mail/send")) {
        let (status, value) = send_admin_mail(ctx, &req.body).await;
        return Ok((status, json, value.to_string().into_bytes()));
    }
    let out = match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/mail/status") => serde_json::json!({"configured":crate::mail::configured()}),
        ("GET", "/api/accounts") => {
            let query = req.query.get("q").map_or("", String::as_str).trim();
            let page = req.query.get("page").map_or(Ok(0u32), |p| p.parse::<u32>());
            let Ok(page) = page else {
                return Ok((400, json, br#"{"error":"invalid_request"}"#.to_vec()));
            };
            if query.len() > 254 {
                return Ok((400, json, br#"{"error":"invalid_request"}"#.to_vec()));
            }
            const PAGE_SIZE: usize = 25;
            let db = ctx.db.lock().map_err(|_| "数据库不可用".to_string())?;
            let mut stmt = db.prepare(
                "SELECT a.name, n.display_name, e.email,
                 (SELECT count(*) FROM qz_owned_devices d WHERE d.owner=a.name)
                 FROM qz_accounts a
                 LEFT JOIN qz_display_names n ON n.owner=a.name
                 LEFT JOIN qz_verified_emails e ON e.owner=a.name
                 WHERE ?1='' OR instr(lower(a.name),lower(?1))>0
                    OR instr(lower(n.display_name),lower(?1))>0
                    OR instr(lower(e.email),lower(?1))>0
                 ORDER BY a.name LIMIT ?2 OFFSET ?3",
            ).map_err(|error| error.to_string())?;
            let mut rows = stmt.query_map(
                rusqlite::params![query, PAGE_SIZE + 1, i64::from(page) * PAGE_SIZE as i64],
                |row| Ok(serde_json::json!({
                    "account": row.get::<_,String>(0)?,
                    "display_name": row.get::<_,Option<String>>(1)?,
                    "email": row.get::<_,Option<String>>(2)?,
                    "devices": row.get::<_,u64>(3)?,
                })),
            ).map_err(|error| error.to_string())?
                .collect::<rusqlite::Result<Vec<_>>>().map_err(|error| error.to_string())?;
            let next = rows.len() > PAGE_SIZE;
            rows.truncate(PAGE_SIZE);
            serde_json::json!({"accounts":rows,"next":next})
        }
        ("GET", "/api/connectivity") => {
            crate::connectivity::report(&ctx.public_host, ctx.bridge_ip, ctx.signal_port, ctx.relay_port).await
        }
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
        ("GET", "/api/config") => {
            serde_json::json!({
                "log_level": log::level_name(),
                "admin_whitelist": crate::access::whitelist_raw(&ctx.db),
            })
        }
        ("POST", "/api/config") => {
            if let Some(v) = req.query.get("log_level") {
                let ok = log::set_level_name(v);
                if ok {
                    log::info(&format!("后台调整日志级别：{v}"));
                }
            }
            if let Some(v) = req.query.get("admin_whitelist") {
                // 空串是合法输入，意思是"取消白名单"，所以不能用 unwrap_or 兜底
                crate::access::set_whitelist(&ctx.db, v);
                let now = crate::access::whitelist_raw(&ctx.db);
                log::info(&format!("后台调整访问白名单：{}", if now.is_empty() { "不限".into() } else { now.clone() }));
                db::add_event(&ctx.db, "warn", "config", &format!("访问白名单改为：{}", if now.is_empty() { "不限".into() } else { now }));
            }
            serde_json::json!({
                "ok": true,
                "log_level": log::level_name(),
                "admin_whitelist": crate::access::whitelist_raw(&ctx.db),
            })
        }
        // 单台设备详情
        ("GET", p) if p.starts_with("/api/devices/") && !p.ends_with("/ban") && !p.ends_with("/grant") && !p.ends_with("/quota") => {
            let id = p.trim_start_matches("/api/devices/");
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
    respond_with_headers(sock, status, ctype, body, "").await
}

async fn respond_with_headers(
    sock: &mut TcpStream,
    status: u16,
    ctype: &str,
    body: &[u8],
    headers: &str,
) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    );
    sock.write_all(head.as_bytes()).await.map_err(|e| e.to_string())?;
    sock.write_all(body).await.map_err(|e| e.to_string())?;
    sock.flush().await.ok();
    Ok(())
}
