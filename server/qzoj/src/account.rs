//! Self-hosted device authorization. Account and ownership changes are local operator actions.
use crate::db::{now, Db};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::IpAddr;

pub(crate) const HEADERS: &str = concat!(
    "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n",
    "Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n",
);

pub(crate) fn asset(method: &str, path: &str) -> Option<(&'static str, &'static [u8])> {
    match (method, path) {
        ("GET", "/account/activate") => Some((
            "text/html; charset=utf-8",
            include_bytes!("../web/account.html"),
        )),
        ("GET", "/account/activate.css") => Some((
            "text/css; charset=utf-8",
            include_bytes!("../web/account.css"),
        )),
        ("GET", "/account/activate.js") => Some((
            "text/javascript; charset=utf-8",
            include_bytes!("../web/account.js"),
        )),
        _ => None,
    }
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
        CREATE INDEX IF NOT EXISTS qz_session_expiry ON qz_read_sessions(expires);")
}

fn random<const N: usize>() -> Result<String, ()> {
    let mut bytes = [0; N];
    getrandom::getrandom(&mut bytes).map_err(|_| ())?;
    Ok(hex::encode(bytes))
}

fn digest(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

pub(crate) fn provision(db: &Db, args: &[String]) -> Result<String, String> {
    let usage =
        "用法：qzoj-server account create <账号> | bind <账号> <设备ID> | unbind <账号> <设备ID>";
    let name = args.get(1).ok_or(usage)?;
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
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
fn authenticated(conn: &Connection, auth: &str) -> Result<String, Reply> {
    conn.query_row(
        "SELECT owner FROM qz_read_sessions WHERE secret=?1 AND expires>?2",
        params![digest(bearer(auth)?), now()],
        |r| r.get(0),
    )
    .optional()
    .map_err(internal)?
    .ok_or_else(|| error(401, "invalid_token"))
}
pub(crate) fn identity(db: &Db, auth: &str) -> Result<String, Reply> {
    let conn = db.lock().map_err(internal)?;
    authenticated(&conn, auth)
}
pub(crate) fn route(
    db: &Db,
    method: &str,
    path: &str,
    auth: &str,
    body: &[u8],
    peer: IpAddr,
) -> Reply {
    let run = || -> Result<Reply, Reply> {
        let data = if method == "POST" {
            serde_json::from_slice(body).map_err(|_| error(400, "invalid_request"))?
        } else {
            Value::Null
        };
        let mut conn = db.lock().map_err(internal)?;
        let ts = now();
        match (method, path) {
            ("POST", "/account/device/start") => {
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
                    "INSERT INTO qz_device_grants(secret,code,expires,peer) VALUES(?1,?2,?3,?4)",
                    params![digest(&secret), digest(&code), ts + 600, peer.to_string()],
                )
                .map_err(internal)?;
                tx.commit().map_err(internal)?;
                Ok((
                    200,
                    json!({"device_code":secret,"user_code":code,"verification_uri":"/account/activate","expires_in":600,"interval":5}),
                ))
            }
            ("POST", "/account/device/approve") => {
                let denied = match field(&data, "decision")? {
                    "approve" => false,
                    "deny" => true,
                    _ => return Err(error(400, "invalid_request")),
                };
                let key = field(&data, "login_key")?;
                let name = field(&data, "account")?;
                let code = field(&data, "user_code")?.trim().to_ascii_uppercase();
                let n = conn
                    .execute(
                        "UPDATE qz_device_grants SET owner=?1,denied=?2
                     WHERE code=?3 AND expires>?4 AND owner IS NULL
                     AND EXISTS(SELECT 1 FROM qz_accounts WHERE name=?1 AND login_hash=?5)",
                        params![name, denied, digest(&code), ts, digest(key)],
                    )
                    .map_err(internal)?;
                if n != 1 {
                    return Err(error(400, "invalid_grant"));
                }
                Ok((200, json!({"ok":true})))
            }
            ("POST", "/account/device/token") => {
                let hash = digest(field(&data, "device_code")?);
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                let row: Option<(Option<String>, bool, i64)> = tx.query_row(
                    "SELECT owner,denied,next_poll FROM qz_device_grants WHERE secret=?1 AND expires>?2",
                    params![hash, ts], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                ).optional().map_err(internal)?;
                let (owner, denied, next) = row.ok_or_else(|| error(400, "invalid_grant"))?;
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
                let token = format!("qza_{}", random::<32>().map_err(internal)?);
                tx.execute(
                    "INSERT INTO qz_read_sessions(secret,owner,expires) VALUES(?1,?2,?3)",
                    params![digest(&token), owner, ts + 86400],
                )
                .map_err(internal)?;
                tx.commit().map_err(internal)?;
                Ok((
                    200,
                    json!({"account":owner,"access_token":token,"expires_in":86400,"scope":"devices:read","token_type":"Bearer"}),
                ))
            }
            ("GET", "/account/devices") => {
                let owner = authenticated(&conn, auth)?;
                let mut stmt = conn
                    .prepare(
                        "SELECT d.id,d.name,d.platform,d.online,d.last_seen FROM devices d
                     JOIN qz_owned_devices o ON o.device=d.id WHERE o.owner=?1 ORDER BY d.id",
                    )
                    .map_err(internal)?;
                let devices = stmt
                    .query_map([&owner], |r| {
                        Ok(json!({
                            "id": r.get::<_,String>(0)?, "name": r.get::<_,String>(1)?,
                            "platform": r.get::<_,String>(2)?, "online": r.get::<_,bool>(3)?,
                            "last_seen": r.get::<_,i64>(4)?,
                        }))
                    })
                    .map_err(internal)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(internal)?;
                Ok((200, json!({"account":owner,"devices":devices})))
            }
            ("POST", "/account/logout") => {
                authenticated(&conn, auth)?;
                conn.execute(
                    "DELETE FROM qz_read_sessions WHERE secret=?1",
                    [digest(bearer(auth)?)],
                )
                .map_err(internal)?;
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
