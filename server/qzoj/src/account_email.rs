//! Mailbox verification for device grants and direct account sign-in.
use super::{
    body_limit, credentials, digest, error, field, internal, issue_session, random, scope, Reply,
    READ_SCOPE, SYNC_SCOPE,
};
use crate::db::{now, Db};
use ring::hmac;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

pub(super) const REQUEST_PATH: &str = "/account/device/email/request";
pub(super) const APPROVE_PATH: &str = "/account/device/email/approve";
const LOGIN_REQUEST_PATH: &str = "/account/login/email/request";
const LOGIN_VERIFY_PATH: &str = "/account/login/email/verify";
const CODE_LIFETIME: i64 = 300;
const CODE_ATTEMPTS: i64 = 5;
const CODE_SPACE: u32 = 1_000_000;
const SUBJECT: &str = "轻舟登录验证码";

pub(super) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS qz_verified_emails (
             email TEXT PRIMARY KEY,
             owner TEXT NOT NULL UNIQUE REFERENCES qz_accounts(name) ON DELETE CASCADE
         );
         CREATE TABLE IF NOT EXISTS qz_email_challenges (
             grant_secret TEXT PRIMARY KEY REFERENCES qz_device_grants(secret) ON DELETE CASCADE,
             email TEXT NOT NULL,
             nonce TEXT NOT NULL,
             code_hash BLOB NOT NULL,
             expires INTEGER NOT NULL,
             attempts INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS qz_email_challenge_expiry ON qz_email_challenges(expires);
         CREATE TABLE IF NOT EXISTS qz_email_login_challenges (
             challenge_hash TEXT PRIMARY KEY,
             email TEXT NOT NULL,
             code_hash BLOB NOT NULL,
             expires INTEGER NOT NULL,
             attempts INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS qz_email_login_expiry ON qz_email_login_challenges(expires);",
    )
}

pub(crate) fn verified_email(db: &Db, account_or_email: &str) -> Result<Option<String>, String> {
    let email = normalize_email(account_or_email).ok();
    let conn = db.lock().map_err(|_| "数据库不可用".to_owned())?;
    conn.query_row(
        "SELECT email FROM qz_verified_emails WHERE owner=?1 OR email=?2",
        params![account_or_email, email],
        |row| row.get(0),
    )
    .optional()
    .map_err(|err| err.to_string())
}

pub(super) fn normalize_email(value: &str) -> Result<String, Reply> {
    let invalid = || error(400, "invalid_email");
    if value.chars().any(char::is_control) {
        return Err(invalid());
    }
    let value = value.trim();
    let (local, domain) = value
        .split_once('@')
        .filter(|_| crate::mail::valid_address(value))
        .ok_or_else(invalid)?;
    // SMTP local parts can be case-sensitive. Domain names are case-insensitive.
    Ok(format!("{local}@{}", domain.to_ascii_lowercase()))
}

struct DeviceRequest {
    user_code: String,
    grant_hash: String,
    email: String,
    scope: &'static str,
}

impl DeviceRequest {
    fn parse(data: &Value) -> Result<Self, Reply> {
        let user_code = credentials::user_code(data)?;
        let expected_scope = data
            .get("scope")
            .ok_or_else(|| error(400, "invalid_scope"))?;
        Ok(Self {
            grant_hash: digest(&user_code),
            user_code,
            email: normalize_email(field(data, "email")?)?,
            scope: scope(Some(expected_scope), READ_SCOPE)?,
        })
    }

    fn pending(&self, conn: &Connection, ts: i64) -> Result<(String, i64), Reply> {
        conn.query_row(
            "SELECT secret,expires FROM qz_device_grants
             WHERE code=?1 AND scope=?2 AND expires>?3 AND owner IS NULL AND denied=0",
            params![self.grant_hash, self.scope, ts],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(internal)?
        .ok_or_else(|| error(400, "invalid_grant"))
    }

    // The device's plaintext user code is required to verify an OTP and is absent from SQLite.
    fn key(&self) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, self.user_code.as_bytes())
    }

    fn payload(&self, nonce: &str, code: &str) -> String {
        format!("{nonce}:{code}:{}:{}", self.scope, self.email)
    }
}

fn random_code() -> Result<String, Reply> {
    loop {
        let mut bytes = [0; 4];
        getrandom::getrandom(&mut bytes).map_err(internal)?;
        let value = u32::from_le_bytes(bytes);
        if value < u32::MAX - u32::MAX % CODE_SPACE {
            return Ok(format!("{:06}", value % CODE_SPACE));
        }
    }
}

struct Delivery {
    email: String,
    grant_secret: String,
    nonce: String,
    code: String,
}

impl Delivery {
    fn cancel(&self, db: &Db) -> Result<(), Reply> {
        db.lock()
            .map_err(internal)?
            .execute(
                "DELETE FROM qz_email_challenges WHERE grant_secret=?1 AND nonce=?2",
                params![self.grant_secret, self.nonce],
            )
            .map_err(internal)?;
        Ok(())
    }
}

fn request_code(db: &Db, data: &Value) -> Result<Delivery, Reply> {
    let request = DeviceRequest::parse(data)?;
    let mut conn = db.lock().map_err(internal)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(internal)?;
    let ts = now();
    let (grant_secret, grant_expires) = request.pending(&tx, ts)?;
    tx.execute("DELETE FROM qz_email_challenges WHERE expires<=?1", [ts])
        .map_err(internal)?;
    admit_mailbox(&tx, &request.email, ts)?;
    credentials::admit(&tx, &format!("email:grant:{grant_secret}"), 600, 3)?;
    let nonce = random::<16>().map_err(internal)?;
    let code = random_code()?;
    let hash = hmac::sign(&request.key(), request.payload(&nonce, &code).as_bytes());
    tx.execute(
        "INSERT INTO qz_email_challenges(grant_secret,email,nonce,code_hash,expires)
         VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(grant_secret) DO UPDATE SET email=excluded.email,nonce=excluded.nonce,
         code_hash=excluded.code_hash,expires=excluded.expires,attempts=0",
        params![
            grant_secret,
            request.email,
            nonce,
            hash.as_ref(),
            grant_expires.min(ts + CODE_LIFETIME)
        ],
    )
    .map_err(internal)?;
    tx.commit().map_err(internal)?;
    Ok(Delivery {
        email: request.email,
        grant_secret,
        nonce,
        code,
    })
}

fn verify_code(db: &Db, data: &Value) -> Result<Reply, Reply> {
    let request = DeviceRequest::parse(data)?;
    let code = email_code(data)?;
    let invalid_code = || error(400, "invalid_email_code");
    let mut conn = db.lock().map_err(internal)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(internal)?;
    let ts = now();
    let (grant_secret, _) = request.pending(&tx, ts)?;
    let (nonce, hash): (String, Vec<u8>) = tx
        .query_row(
            "UPDATE qz_email_challenges SET attempts=attempts+1
             WHERE grant_secret=?1 AND email=?2 AND expires>?3 AND attempts<?4
             RETURNING nonce,code_hash",
            params![grant_secret, request.email, ts, CODE_ATTEMPTS],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(internal)?
        .ok_or_else(invalid_code)?;
    if hmac::verify(
        &request.key(),
        request.payload(&nonce, code).as_bytes(),
        &hash,
    )
    .is_err()
    {
        tx.commit().map_err(internal)?;
        return Err(invalid_code());
    }
    let owner = verified_owner(&tx, &request.email)?;
    tx.execute(
        "DELETE FROM qz_email_challenges WHERE grant_secret=?1",
        [&grant_secret],
    )
    .map_err(internal)?;
    tx.execute(
        "UPDATE qz_device_grants SET owner=?1 WHERE secret=?2",
        params![owner, grant_secret],
    )
    .map_err(internal)?;
    tx.commit().map_err(internal)?;
    Ok((200, json!({"ok":true})))
}

fn message(code: &str) -> String {
    format!(
        "轻舟登录验证码：{code}

验证码最多 5 分钟有效，只能用于本次客户端登录授权。请勿向他人透露验证码。"
    )
}

fn admit_mailbox(conn: &Connection, email: &str, ts: i64) -> Result<(), Reply> {
    conn.execute(
        "DELETE FROM qz_account_rate_windows WHERE expires<=?1",
        [ts],
    )
    .map_err(internal)?;
    let mailbox = digest(&email.to_ascii_lowercase());
    credentials::admit(conn, &format!("email:cooldown:{mailbox}"), 60, 1)?;
    credentials::admit(conn, &format!("email:mailbox:{mailbox}"), 600, 5)?;
    credentials::admit(conn, "email:global", 60, 20)
}

fn email_code(data: &Value) -> Result<&str, Reply> {
    let code = field(data, "code")?.trim();
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err(error(400, "invalid_email_code"));
    }
    Ok(code)
}

fn verified_owner(conn: &Connection, email: &str) -> Result<String, Reply> {
    let owner: Option<String> = conn
        .query_row(
            "SELECT owner FROM qz_verified_emails WHERE email=?1",
            [email],
            |row| row.get(0),
        )
        .optional()
        .map_err(internal)?;
    Ok(match owner {
        Some(owner) => owner,
        None => {
            let owner = format!("email-{}", random::<16>().map_err(internal)?);
            conn.execute(
                "INSERT INTO qz_accounts(name,login_hash) VALUES(?1,'email-only')",
                [&owner],
            )
            .map_err(internal)?;
            conn.execute(
                "INSERT INTO qz_verified_emails(email,owner) VALUES(?1,?2)",
                params![email, owner],
            )
            .map_err(internal)?;
            owner
        }
    })
}

struct LoginDelivery {
    challenge: String,
    email: String,
    code: String,
    expires: i64,
}

fn request_login(db: &Db, data: &Value) -> Result<LoginDelivery, Reply> {
    let email = normalize_email(field(data, "email")?)?;
    let mut conn = db.lock().map_err(internal)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(internal)?;
    let ts = now();
    admit_mailbox(&tx, &email, ts)?;
    tx.execute(
        "DELETE FROM qz_email_login_challenges WHERE expires<=?1",
        [ts],
    )
    .map_err(internal)?;
    let challenge = random::<32>().map_err(internal)?;
    let code = random_code()?;
    let expires = ts + CODE_LIFETIME;
    // SQLite holds only a digest of the challenge. The client supplies the HMAC key.
    let hash = hmac::sign(&login_key(&challenge), code.as_bytes());
    tx.execute(
        "INSERT INTO qz_email_login_challenges(challenge_hash,email,code_hash,expires)
         VALUES(?1,?2,?3,?4)",
        params![digest(&challenge), email, hash.as_ref(), expires],
    )
    .map_err(internal)?;
    tx.commit().map_err(internal)?;
    Ok(LoginDelivery {
        challenge,
        email,
        code,
        expires,
    })
}

fn login_key(challenge: &str) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, challenge.as_bytes())
}

fn cancel_login(db: &Db, challenge: &str) -> Result<(), Reply> {
    db.lock()
        .map_err(internal)?
        .execute(
            "DELETE FROM qz_email_login_challenges WHERE challenge_hash=?1",
            [digest(challenge)],
        )
        .map_err(internal)?;
    Ok(())
}

fn verify_login(db: &Db, data: &Value) -> Result<Reply, Reply> {
    let challenge = field(data, "challenge")?;
    let code = email_code(data)?;
    let invalid_code = || error(400, "invalid_email_code");
    if challenge.len() != 64 || !challenge.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid_code());
    }
    let challenge_hash = digest(challenge);
    let mut conn = db.lock().map_err(internal)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(internal)?;
    let ts = now();
    let (email, hash): (String, Vec<u8>) = tx
        .query_row(
            "UPDATE qz_email_login_challenges SET attempts=attempts+1
             WHERE challenge_hash=?1 AND expires>?2 AND attempts<?3
             RETURNING email,code_hash",
            params![challenge_hash, ts, CODE_ATTEMPTS],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(internal)?
        .ok_or_else(invalid_code)?;
    if hmac::verify(&login_key(challenge), code.as_bytes(), &hash).is_err() {
        tx.commit().map_err(internal)?;
        return Err(invalid_code());
    }
    let owner = verified_owner(&tx, &email)?;
    let session = issue_session(&tx, &owner, SYNC_SCOPE, ts)?;
    tx.execute(
        "DELETE FROM qz_email_login_challenges WHERE challenge_hash=?1",
        [challenge_hash],
    )
    .map_err(internal)?;
    tx.commit().map_err(internal)?;
    Ok(session)
}

pub(crate) fn is_email_path(path: &str) -> bool {
    matches!(
        path,
        REQUEST_PATH | APPROVE_PATH | LOGIN_REQUEST_PATH | LOGIN_VERIFY_PATH
    )
}

pub(crate) async fn email_route(db: &Db, path: &str, body: &[u8]) -> Reply {
    async fn dispatch(db: &Db, path: &str, body: &[u8]) -> Result<Reply, Reply> {
        let data = parse(body, path)?;
        if !crate::mail::configured() {
            return Err(error(503, "mail_unavailable"));
        }
        match path {
            REQUEST_PATH => {
                let delivery = request_code(db, &data)?;
                if crate::mail::send(&delivery.email, SUBJECT, &message(&delivery.code))
                    .await
                    .is_err()
                {
                    delivery.cancel(db)?;
                    return Err(error(503, "mail_unavailable"));
                }
                Ok((200, json!({"ok":true})))
            }
            APPROVE_PATH => verify_code(db, &data),
            LOGIN_REQUEST_PATH => {
                let delivery = request_login(db, &data)?;
                if crate::mail::send(&delivery.email, SUBJECT, &message(&delivery.code))
                    .await
                    .is_err()
                {
                    cancel_login(db, &delivery.challenge)?;
                    return Err(error(503, "mail_unavailable"));
                }
                let remaining = (delivery.expires - now()).clamp(0, CODE_LIFETIME);
                Ok((
                    200,
                    json!({"challenge":delivery.challenge,"expires_in":remaining}),
                ))
            }
            LOGIN_VERIFY_PATH => verify_login(db, &data),
            _ => Err(error(404, "not_found")),
        }
    }
    dispatch(db, path, body)
        .await
        .unwrap_or_else(|response| response)
}

fn parse(body: &[u8], path: &str) -> Result<Value, Reply> {
    if body.len() > body_limit(path) {
        return Err(error(400, "invalid_request"));
    }
    serde_json::from_slice(body).map_err(|_| error(400, "invalid_request"))
}

#[cfg(test)]
#[path = "account_email_tests.rs"]
mod tests;
