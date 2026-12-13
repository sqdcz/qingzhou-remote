//! Self-hosted account authorization and account device directory.
#[path = "account_credentials.rs"]
mod credentials;
#[path = "account_email.rs"]
mod email;
pub(crate) use email::{email_route, is_email_path, verified_email};
#[path = "account_profile.rs"]
mod profile;

use crate::db::{now, Db};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::net::IpAddr;

const READ_SCOPE: &str = "devices:read";
const SITE_SCOPE: &str = "devices:read account:name";
const SYNC_SCOPE: &str = "devices:read profiles:sync";
const SESSION_LIFETIME: i64 = 86_400;
const CLIENT_IDLE: i64 = 30 * SESSION_LIFETIME;
const CLIENT_MAX: i64 = 90 * SESSION_LIFETIME;

fn lifetime(scope: &str) -> i64 {
    if scope == SYNC_SCOPE { CLIENT_IDLE } else { SESSION_LIFETIME }
}
const MAX_ACTIVE_SESSIONS: i64 = 32;

pub(crate) fn body_limit(path: &str) -> usize {
    if path == profile::PATH {
        profile::MAX_REQUEST_BYTES
    } else {
        4096
    }
}

pub(crate) const HEADERS: &str = concat!(
    "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n",
    "Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n",
);

pub(crate) fn asset(
    method: &str,
    path: &str,
    registration: bool,
    email_login: bool,
) -> Option<(&'static str, Cow<'static, [u8]>)> {
    let (mime, bytes): (&'static str, &'static [u8]) = match (method, path) {
        ("GET", "/account/activate") => {
            let template = include_str!("../web/account.html");
            if !registration && !email_login {
                return Some(("text/html; charset=utf-8", Cow::Borrowed(template.as_bytes())));
            }
            let mut html = template.to_owned();
            if registration {
                html = html.replace(
                    "<!-- registration -->",
                    r#"<p><a href="/account/register">注册轻舟账号</a></p>"#,
                );
            }
            if email_login {
                html = html.replace("<!-- email login -->", include_str!("../web/account_email.html"));
            }
            return Some(("text/html; charset=utf-8", Cow::Owned(html.into_bytes())));
        }
        ("GET", "/account/register") if registration => (
            "text/html; charset=utf-8",
            include_bytes!("../web/account_register.html"),
        ),
        ("GET", "/account/activate.css") => (
            "text/css; charset=utf-8",
            include_bytes!("../web/account.css"),
        ),
        ("GET", "/account/activate.js") => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/account.js"),
        ),
        _ => return None,
    };
    Some((mime, Cow::Borrowed(bytes)))
}

pub(crate) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS qz_accounts (
        name TEXT PRIMARY KEY, login_hash TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS qz_owned_devices (
        device TEXT PRIMARY KEY REFERENCES devices(id) ON DELETE CASCADE,
        owner TEXT NOT NULL REFERENCES qz_accounts(name));
        CREATE INDEX IF NOT EXISTS qz_owner_idx ON qz_owned_devices(owner);
        CREATE TABLE IF NOT EXISTS qz_device_grants (
        secret TEXT PRIMARY KEY, code TEXT UNIQUE NOT NULL, expires INTEGER NOT NULL,
        peer TEXT NOT NULL, next_poll INTEGER NOT NULL DEFAULT 0,
        owner TEXT REFERENCES qz_accounts(name), denied INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS qz_read_sessions (
        secret TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES qz_accounts(name), expires INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS qz_session_expiry ON qz_read_sessions(expires);")?;
    let has_scope: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('qz_read_sessions') WHERE name='scope')",
        [],
        |row| row.get(0),
    )?;
    if !has_scope {
        conn.execute_batch(
            "ALTER TABLE qz_read_sessions ADD COLUMN id TEXT;
             ALTER TABLE qz_read_sessions ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE qz_read_sessions ADD COLUMN scope TEXT NOT NULL DEFAULT 'devices:read';
             UPDATE qz_read_sessions SET id=lower(hex(randomblob(16))),created_at=expires-86400;
             ALTER TABLE qz_device_grants ADD COLUMN scope TEXT NOT NULL DEFAULT 'devices:read';
             ALTER TABLE qz_device_grants ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    conn.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS qz_session_id ON qz_read_sessions(id);
         CREATE INDEX IF NOT EXISTS qz_session_owner ON qz_read_sessions(owner,expires);
         CREATE TABLE IF NOT EXISTS qz_session_devices (
             session_id TEXT PRIMARY KEY REFERENCES qz_read_sessions(id) ON DELETE CASCADE,
             device_id TEXT NOT NULL, device_key TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS qz_session_device_id ON qz_session_devices(device_id);
         CREATE INDEX IF NOT EXISTS qz_session_device_key ON qz_session_devices(device_key);
         CREATE TABLE IF NOT EXISTS qz_display_names (
             owner TEXT PRIMARY KEY REFERENCES qz_accounts(name) ON DELETE CASCADE,
             display_name TEXT NOT NULL);",
    )?;
    credentials::migrate(conn)?;
    email::migrate(conn)?;
    profile::migrate(conn)
}

fn random<const N: usize>() -> Result<String, ()> {
    let mut bytes = [0; N];
    getrandom::getrandom(&mut bytes).map_err(|_| ())?;
    Ok(hex::encode(bytes))
}

fn digest(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

pub(crate) fn provision(db: &Db, args: &[String]) -> Result<String, String> {
    let usage = "用法：qzoj-server account create <账号> | lookup-email <已验证邮箱> | bind <账号> <设备ID> | unbind <账号> <设备ID>";
    if let [command, address] = args {
        if command == "lookup-email" {
            let address = email::normalize_email(address).map_err(|_| "邮箱格式无效")?;
            let conn = db.lock().map_err(|_| "数据库不可用")?;
            let owner: String = conn
                .query_row(
                    "SELECT owner FROM qz_verified_emails WHERE email=?1",
                    [&address],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|err| err.to_string())?
                .ok_or("没有找到该已验证邮箱的账号")?;
            let devices = directory_devices(&conn, &owner, now()).map_err(|err| err.to_string())?;
            return Ok(json!({"account":owner,"email":address,"devices":devices}).to_string());
        }
    }
    let name = args.get(1).ok_or(usage)?;
    if !valid_name(name) {
        return Err("账号须为 1–64 位 ASCII 字母、数字、点、下划线或连字符".into());
    }
    let conn = db.lock().map_err(|_| "数据库不可用")?;
    match (args[0].as_str(), args.len()) {
        ("create", 2) => {
            let key = format!("qzk_{}", random::<32>().map_err(|_| "随机源不可用")?);
            conn.execute(
                "INSERT INTO qz_accounts(name,login_hash) VALUES(?1,?2)",
                params![name, digest(&key)],
            )
            .map_err(|e| e.to_string())?;
            Ok(key)
        }
        ("bind", 3) => {
            let n = conn.execute("INSERT INTO qz_owned_devices(device,owner) VALUES(?1,?2) ON CONFLICT(device) DO UPDATE SET owner=excluded.owner WHERE qz_owned_devices.owner=excluded.owner",params![args[2],name]).map_err(|e| e.to_string())?;
            if n == 1 {
                Ok("已绑定".into())
            } else {
                Err("设备已有其他归属".into())
            }
        }
        ("unbind", 3) => {
            let n = conn
                .execute(
                    "DELETE FROM qz_owned_devices WHERE device=?1 AND owner=?2",
                    params![args[2], name],
                )
                .map_err(|e| e.to_string())?;
            if n == 1 {
                Ok("已解绑".into())
            } else {
                Err("未找到该账号的绑定".into())
            }
        }
        _ => Err(usage.into()),
    }
}

fn directory_devices(conn: &Connection, owner: &str, ts: i64) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "WITH directory(id) AS (
             SELECT device FROM qz_owned_devices WHERE owner=?1
             UNION
             SELECT r.device_id FROM qz_read_sessions s
             JOIN qz_session_devices r ON r.session_id=s.id
             WHERE s.owner=?1 AND s.expires>?2 AND s.scope=?3
               AND NOT EXISTS (
                   SELECT 1 FROM qz_owned_devices o WHERE o.device=r.device_id AND o.owner<>s.owner
               )
         )
         SELECT directory.id,coalesce(d.name,directory.id),coalesce(d.platform,''),
                coalesce(d.online,0),coalesce(d.last_seen,0)
         FROM directory LEFT JOIN devices d ON d.id=directory.id ORDER BY directory.id",
    )?;
    let rows = stmt.query_map(params![owner, ts, SYNC_SCOPE], |row| {
        Ok(json!({
            "id": row.get::<_, String>(0)?, "name": row.get::<_, String>(1)?,
            "platform": row.get::<_, String>(2)?, "online": row.get::<_, bool>(3)?,
            "last_seen": row.get::<_, i64>(4)?,
        }))
    })?;
    rows.collect()
}

type Reply = (u16, Value);
fn error(status: u16, name: &str) -> Reply {
    (status, json!({"error":name}))
}
fn internal<T>(_: T) -> Reply {
    error(500, "server_error")
}
fn field<'a>(body: &'a Value, key: &str) -> Result<&'a str, Reply> {
    body.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error(400, "invalid_request"))
}
fn bearer(auth: &str) -> Result<&str, Reply> {
    auth.split_once(' ')
        .filter(|(scheme, token)| {
            scheme.eq_ignore_ascii_case("bearer") && token.starts_with("qza_") && token.len() == 68
        })
        .map(|(_, token)| token)
        .ok_or_else(|| error(401, "invalid_token"))
}
struct Session {
    owner: String,
    id: String,
    scope: String,
}

impl Session {
    fn require_sync(&self) -> Result<(), Reply> {
        if self.scope != SYNC_SCOPE {
            return Err(error(403, "insufficient_scope"));
        }
        Ok(())
    }
}

fn authenticated(conn: &Connection, auth: &str) -> Result<Session, Reply> {
    conn.query_row(
        "SELECT owner,id,scope FROM qz_read_sessions WHERE secret=?1 AND expires>?2",
        params![digest(bearer(auth)?), now()],
        |r| {
            Ok(Session {
                owner: r.get(0)?,
                id: r.get(1)?,
                scope: r.get(2)?,
            })
        },
    )
    .optional()
    .map_err(internal)?
    .ok_or_else(|| error(401, "invalid_token"))
}

fn scope(value: Option<&Value>, default: &'static str) -> Result<&'static str, Reply> {
    match value {
        None => Ok(default),
        Some(value) if value.as_str() == Some(READ_SCOPE) => Ok(READ_SCOPE),
        Some(value) if value.as_str() == Some(SITE_SCOPE) => Ok(SITE_SCOPE),
        Some(value) if value.as_str() == Some(SYNC_SCOPE) => Ok(SYNC_SCOPE),
        _ => Err(error(400, "invalid_scope")),
    }
}

pub(crate) fn identity(db: &Db, auth: &str) -> Result<String, Reply> {
    let conn = db.lock().map_err(internal)?;
    Ok(authenticated(&conn, auth)?.owner)
}

// The caller commits session issuance together with consuming its authorization.
fn issue_session(
    tx: &rusqlite::Transaction<'_>,
    owner: &str,
    scope: &str,
    ts: i64,
) -> Result<Reply, Reply> {
    tx.execute("DELETE FROM qz_read_sessions WHERE expires<=?1", [ts])
        .map_err(internal)?;
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM qz_read_sessions WHERE owner=?1 AND expires>?2",
            params![owner, ts],
            |r| r.get(0),
        )
        .map_err(internal)?;
    if count >= MAX_ACTIVE_SESSIONS {
        return Err(error(429, "session_limit"));
    }
    let token = format!("qza_{}", random::<32>().map_err(internal)?);
    let id = random::<16>().map_err(internal)?;
    tx.execute(
        "INSERT INTO qz_read_sessions(secret,owner,expires,id,created_at,scope) VALUES(?1,?2,?3,?4,?5,?6)",
        params![digest(&token), owner, ts + lifetime(scope), id, ts, scope],
    )
    .map_err(internal)?;
    Ok((
        200,
        json!({"account":owner,"access_token":token,"expires_in":lifetime(scope),"scope":scope,"token_type":"Bearer"}),
    ))
}

pub(crate) fn route(
    db: &Db,
    method: &str,
    path: &str,
    auth: &str,
    body: &[u8],
    peer: IpAddr,
    registration: bool,
) -> Reply {
    let run = || -> Result<Reply, Reply> {
        if body.len() > body_limit(path) {
            return Err(error(400, "invalid_request"));
        }
        if path == profile::PATH && matches!(method, "GET" | "POST") {
            let mut conn = db.lock().map_err(internal)?;
            return profile::route(&mut conn, method, auth, body);
        }
        if method == "POST" && path == "/account/register" {
            return credentials::register(db, body, registration);
        }
        let data = if method == "POST" {
            serde_json::from_slice(body).map_err(|_| error(400, "invalid_request"))?
        } else {
            Value::Null
        };
        if method == "POST" && path == "/account/device/approve" {
            return credentials::approve(db, &data);
        }
        let mut conn = db.lock().map_err(internal)?;
        let ts = now();
        match (method, path) {
            ("POST", "/account/device/start") => {
                if !data.is_object() {
                    return Err(error(400, "invalid_request"));
                }
                let scope = scope(data.get("scope"), READ_SCOPE)?;
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                tx.execute("DELETE FROM qz_device_grants WHERE expires<=?1", [ts])
                    .map_err(internal)?;
                tx.execute("DELETE FROM qz_read_sessions WHERE expires<=?1", [ts])
                    .map_err(internal)?;
                let (total, same): (i64, i64) = tx
                    .query_row(
                        "SELECT count(*),count(CASE WHEN peer=?1 THEN 1 END) FROM qz_device_grants",
                        [peer.to_string()],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(internal)?;
                if total >= 4096 || same >= 128 {
                    return Err(error(429, "slow_down"));
                }
                let secret = random::<32>().map_err(internal)?;
                let code = random::<6>().map_err(internal)?.to_ascii_uppercase();
                tx.execute(
                    "INSERT INTO qz_device_grants(secret,code,expires,peer,scope) VALUES(?1,?2,?3,?4,?5)",
                    params![digest(&secret), digest(&code), ts + 600, peer.to_string(), scope],
                )
                .map_err(internal)?;
                tx.commit().map_err(internal)?;
                Ok((
                    200,
                    json!({"device_code":secret,"user_code":code,"verification_uri":"/account/activate","expires_in":600,"interval":5}),
                ))
            }
            ("POST", "/account/device/scope") => {
                let code = credentials::code_hash(&data)?;
                let scope: String = conn.query_row(
                    "SELECT scope FROM qz_device_grants WHERE code=?1 AND expires>?2 AND owner IS NULL",
                    params![code, ts], |r| r.get(0),
                ).optional().map_err(internal)?.ok_or_else(|| error(400, "invalid_grant"))?;
                Ok((200, json!({"scope":scope})))
            }
            ("POST", "/account/device/token") => {
                let hash = digest(field(&data, "device_code")?);
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                let row: Option<(Option<String>, bool, i64, String)> = tx.query_row(
                    "SELECT owner,denied,next_poll,scope FROM qz_device_grants WHERE secret=?1 AND expires>?2",
                    params![hash, ts], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                ).optional().map_err(internal)?;
                let (owner, denied, next, scope) =
                    row.ok_or_else(|| error(400, "invalid_grant"))?;
                if next > ts {
                    return Err(error(400, "slow_down"));
                }
                let Some(owner) = owner else {
                    tx.execute(
                        "UPDATE qz_device_grants SET next_poll=?2 WHERE secret=?1",
                        params![hash, ts + 5],
                    )
                    .map_err(internal)?;
                    tx.commit().map_err(internal)?;
                    return Err(error(400, "authorization_pending"));
                };
                tx.execute("DELETE FROM qz_device_grants WHERE secret=?1", [hash])
                    .map_err(internal)?;
                if denied {
                    tx.commit().map_err(internal)?;
                    return Err(error(400, "access_denied"));
                }
                let reply = issue_session(&tx, &owner, &scope, ts)?;
                tx.commit().map_err(internal)?;
                Ok(reply)
            }
            ("GET" | "POST", "/account/name") => {
                let session = authenticated(&conn, auth)?;
                if session.scope != SITE_SCOPE {
                    return Err(error(403, "insufficient_scope"));
                }
                let name = if method == "POST" {
                    let name = field(&data, "display_name")?.trim();
                    if name.chars().count() > 24 || name.chars().any(char::is_control) {
                        return Err(error(400, "invalid_name"));
                    }
                    conn.execute(
                        "INSERT INTO qz_display_names(owner,display_name) VALUES(?1,?2)
                         ON CONFLICT(owner) DO UPDATE SET display_name=excluded.display_name",
                        params![session.owner, name],
                    ).map_err(internal)?;
                    name.to_owned()
                } else {
                    conn.query_row("SELECT display_name FROM qz_display_names WHERE owner=?1", [&session.owner], |row| row.get(0))
                        .optional().map_err(internal)?.unwrap_or_default()
                };
                Ok((200, json!({"display_name":name})))
            }
            ("POST", "/account/devices") => {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                let session = authenticated(&tx, auth)?;
                session.require_sync()?;
                #[derive(serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Registration {
                    device_id: String,
                    device_key: String,
                }
                let Registration { device_id, device_key } = serde_json::from_slice(body)
                    .map_err(|_| error(400, "invalid_request"))?;
                if device_id.len() != 9
                    || !device_id.bytes().all(|b| b.is_ascii_digit())
                    || device_key.len() != 64
                    || !device_key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return Err(error(400, "invalid_request"));
                }
                // Only identical registrations for this account can coexist across live sessions.
                let conflict: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM qz_owned_devices WHERE device=?1 AND owner<>?3)
                         OR EXISTS(SELECT 1 FROM qz_session_devices d
                            JOIN qz_read_sessions s ON s.id=d.session_id
                            WHERE s.expires>?5 AND (d.device_id=?1 OR d.device_key=?2 OR s.id=?4)
                              AND (s.owner<>?3 OR d.device_id<>?1 OR d.device_key<>?2))",
                    params![device_id, device_key, session.owner, session.id, now()],
                    |r| r.get(0),
                ).map_err(internal)?;
                if conflict {
                    return Err(error(409, "device_conflict"));
                }
                tx.execute(
                    "INSERT INTO qz_session_devices(session_id,device_id,device_key)
                     VALUES(?1,?2,?3) ON CONFLICT(session_id) DO NOTHING",
                    params![session.id, device_id, device_key],
                ).map_err(internal)?;
                tx.commit().map_err(internal)?;
                Ok((200, json!({"ok":true,"account":session.owner})))
            }
            ("GET", "/account/devices") => {
                let session = authenticated(&conn, auth)?;
                let owner = session.owner;
                let devices = directory_devices(&conn, &owner, ts).map_err(internal)?;
                // A client reads its directory on login, resume and refresh. Renew at most daily.
                // Never extend a revoked or already expired grant, or a browser session.
                if session.scope == SYNC_SCOPE {
                    conn.execute(
                        "UPDATE qz_read_sessions SET expires=min(?1,created_at+?2)
                         WHERE id=?3 AND owner=?4 AND expires>?5 AND scope=?6
                         AND expires<=?1-86400 AND expires<created_at+?2",
                        params![ts + CLIENT_IDLE, CLIENT_MAX, session.id, owner, ts, SYNC_SCOPE],
                    ).map_err(internal)?;
                }
                Ok((200, json!({"account":owner,"devices":devices})))
            }
            ("GET", "/account/sessions") => {
                let tx = conn.transaction().map_err(internal)?;
                let session = authenticated(&tx, auth)?;
                session.require_sync()?;
                let mut stmt = tx
                    .prepare(
                        "SELECT s.id,s.created_at,s.expires,s.scope,d.device_id,d.device_key
                         FROM qz_read_sessions s LEFT JOIN qz_session_devices d
                           ON d.session_id=s.id AND s.scope=?3 AND NOT EXISTS (
                               SELECT 1 FROM qz_owned_devices WHERE device=d.device_id AND owner<>s.owner)
                         WHERE s.owner=?1 AND s.expires>?2 ORDER BY s.created_at DESC,s.id",
                    )
                    .map_err(internal)?;
                let sessions = stmt.query_map(params![session.owner,now(),SYNC_SCOPE], |r| {
                    let id: String = r.get(0)?;
                    let mut entry = json!({"id":id,"created_at":r.get::<_,i64>(1)?,"expires_at":r.get::<_,i64>(2)?,
                                           "scope":r.get::<_,String>(3)?,"current":id==session.id});
                    if let Some(device) = r.get::<_, Option<String>>(4)? {
                        entry["device_id"] = json!(device);
                        entry["device_key"] = json!(r.get::<_, String>(5)?);
                    }
                    Ok(entry)
                }).map_err(internal)?.collect::<rusqlite::Result<Vec<_>>>().map_err(internal)?;
                Ok((200, json!({"account":session.owner,"sessions":sessions})))
            }
            ("POST", "/account/logout" | "/account/sessions/revoke") => {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                let session = authenticated(&tx, auth)?;
                let target = if path == "/account/logout" {
                    session.id.as_str()
                } else {
                    session.require_sync()?;
                    field(&data, "session_id")?
                };
                let n = tx
                    .execute(
                        "DELETE FROM qz_read_sessions WHERE id=?1 AND owner=?2 AND expires>?3",
                        params![target, session.owner, ts],
                    )
                    .map_err(internal)?;
                if n != 1 {
                    return Err(error(404, "session_not_found"));
                }
                tx.commit().map_err(internal)?;
                Ok((200, json!({"ok":true})))
            }
            _ => Err(error(404, "not_found")),
        }
    };
    run().unwrap_or_else(|response| response)
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
