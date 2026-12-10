//! Local account credentials and bounded browser authentication attempts.
use super::{digest, error, field, internal, random, scope, valid_name, Reply, READ_SCOPE};
use crate::db::{now, Db};
use ring::pbkdf2;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::num::NonZeroU32;

const ITERATIONS: NonZeroU32 = match NonZeroU32::new(600_000) {
    Some(count) => count,
    None => unreachable!(),
};
const PASSWORD_FORMAT: &str = "pbkdf2-sha256-600000";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    account: String,
    password: String,
}

pub(super) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS qz_account_rate_windows (
            kind TEXT PRIMARY KEY, expires INTEGER NOT NULL, attempts INTEGER NOT NULL);",
    )
}

// The TLS gateway connects from loopback. These budgets intentionally do not trust forwarded IPs.
pub(super) fn admit(conn: &Connection, kind: &str, seconds: i64, limit: i64) -> Result<(), Reply> {
    let timestamp = now();
    let n = conn
        .execute(
            "INSERT INTO qz_account_rate_windows(kind,expires,attempts) VALUES(?1,?2,1)
         ON CONFLICT(kind) DO UPDATE SET
           expires=CASE WHEN expires<=?3 THEN excluded.expires ELSE expires END,
           attempts=CASE WHEN expires<=?3 THEN 1 ELSE attempts+1 END
         WHERE expires<=?3 OR attempts<?4",
            params![kind, timestamp + seconds, timestamp, limit],
        )
        .map_err(internal)?;
    if n == 0 {
        return Err(error(429, "slow_down"));
    }
    Ok(())
}

fn password_hash(password: &str) -> Result<String, Reply> {
    let salt = random::<16>().map_err(internal)?;
    let mut hash = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        ITERATIONS,
        salt.as_bytes(),
        password.as_bytes(),
        &mut hash,
    );
    Ok(format!("{PASSWORD_FORMAT}${salt}${}", hex::encode(hash)))
}

fn verify_password(password: &str, stored: Option<&str>) -> bool {
    if let Some(hash) = stored {
        if let Some((format, rest)) = hash.split_once('$') {
            if let Some((salt, encoded)) = rest.split_once('$') {
                if let Ok(expected) = hex::decode(encoded) {
                    if format == PASSWORD_FORMAT && salt.len() == 32 && expected.len() == 32 {
                        return pbkdf2::verify(
                            pbkdf2::PBKDF2_HMAC_SHA256,
                            ITERATIONS,
                            salt.as_bytes(),
                            password.as_bytes(),
                            &expected,
                        )
                        .is_ok();
                    }
                }
            }
        } else if digest(password) == hash {
            // Earlier operator accounts used a random 256-bit key and stored its SHA-256 digest.
            return true;
        }
    }
    // Match the cost of a bad password for missing accounts and invalid legacy keys.
    let _ = pbkdf2::verify(
        pbkdf2::PBKDF2_HMAC_SHA256,
        ITERATIONS,
        &[0; 32],
        password.as_bytes(),
        &[0; 32],
    );
    false
}

pub(super) fn register(db: &Db, body: &[u8], enabled: bool) -> Result<Reply, Reply> {
    if !enabled {
        return Err(error(403, "registration_disabled"));
    }
    let registration: Registration =
        serde_json::from_slice(body).map_err(|_| error(400, "invalid_request"))?;
    if !valid_name(&registration.account) {
        return Err(error(400, "invalid_account"));
    }
    let password = &registration.password;
    if password.len() > 256
        || password.chars().count() < 12
        || password.chars().any(char::is_control)
        || password.trim().is_empty()
    {
        return Err(error(400, "invalid_password"));
    }
    {
        let conn = db.lock().map_err(internal)?;
        admit(&conn, "register", 600, 12)?;
    }
    let hash = password_hash(password)?;
    let conn = db.lock().map_err(internal)?;
    let n = conn
        .execute(
            "INSERT INTO qz_accounts(name,login_hash) VALUES(?1,?2) ON CONFLICT(name) DO NOTHING",
            params![registration.account, hash],
        )
        .map_err(internal)?;
    if n == 0 {
        return Err(error(409, "account_unavailable"));
    }
    Ok((201, json!({"ok":true})))
}

pub(super) fn user_code(data: &Value) -> Result<String, Reply> {
    let code = field(data, "user_code")?.trim();
    if code.len() != 12 || !code.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(error(400, "invalid_grant"));
    }
    Ok(code.to_ascii_uppercase())
}

pub(super) fn code_hash(data: &Value) -> Result<String, Reply> {
    Ok(digest(&user_code(data)?))
}

pub(super) fn approve(db: &Db, data: &Value) -> Result<Reply, Reply> {
    let denied = match field(data, "decision")? {
        "approve" => false,
        "deny" => true,
        _ => return Err(error(400, "invalid_request")),
    };
    let password = field(data, "login_key")?;
    let name = field(data, "account")?;
    if !valid_name(name) || password.len() > 256 {
        return Err(error(400, "invalid_grant"));
    }
    let code = code_hash(data)?;
    // Older approval forms can only authorize the original read-only scope.
    let expected_scope = scope(data.get("scope"), READ_SCOPE)?;
    let stored = {
        let mut conn = db.lock().map_err(internal)?;
        let timestamp = now();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        let n = tx
            .execute(
                "UPDATE qz_device_grants SET attempts=attempts+1
             WHERE code=?1 AND expires>?2 AND owner IS NULL AND scope=?3 AND attempts<8",
                params![code, timestamp, expected_scope],
            )
            .map_err(internal)?;
        if n == 0 {
            return Err(error(400, "invalid_grant"));
        }
        admit(&tx, "approve", 60, 120)?;
        tx.execute(
            "DELETE FROM qz_account_rate_windows WHERE expires<=?1",
            [timestamp],
        )
        .map_err(internal)?;
        admit(&tx, &format!("approve:{}", digest(name)), 600, 20)?;
        let stored: Option<String> = tx
            .query_row(
                "SELECT login_hash FROM qz_accounts WHERE name=?1",
                [name],
                |r| r.get(0),
            )
            .optional()
            .map_err(internal)?;
        tx.commit().map_err(internal)?;
        stored
    };
    if !verify_password(password, stored.as_deref()) {
        return Err(error(400, "invalid_grant"));
    }
    let conn = db.lock().map_err(internal)?;
    let n = conn
        .execute(
            "UPDATE qz_device_grants SET owner=?1,denied=?2
         WHERE code=?3 AND expires>?4 AND owner IS NULL AND scope=?5
         AND EXISTS(SELECT 1 FROM qz_accounts WHERE name=?1 AND login_hash=?6)",
            params![name, denied, code, now(), expected_scope, stored],
        )
        .map_err(internal)?;
    if n != 1 {
        return Err(error(400, "invalid_grant"));
    }
    Ok((200, json!({"ok":true})))
}
