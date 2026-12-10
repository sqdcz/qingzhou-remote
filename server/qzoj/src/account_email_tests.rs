use super::*;
use crate::account::{asset, provision, route, SYNC_SCOPE};
use std::path::Path;

fn call(db: &Db, method: &str, path: &str, auth: &str, data: Value) -> Reply {
    route(
        db,
        method,
        path,
        auth,
        data.to_string().as_bytes(),
        "127.0.0.1".parse().unwrap(),
        false,
    )
}

fn start(db: &Db, scope: &str) -> Value {
    let (status, grant) = call(
        db,
        "POST",
        "/account/device/start",
        "",
        json!({"scope":scope}),
    );
    assert_eq!(status, 200);
    grant
}

fn poll(db: &Db, grant: &Value) -> Reply {
    call(
        db,
        "POST",
        "/account/device/token",
        "",
        json!({"device_code":grant["device_code"]}),
    )
}

fn clear_cooldown(db: &Db) {
    db.lock()
        .unwrap()
        .execute(
            "DELETE FROM qz_account_rate_windows WHERE kind LIKE 'email:cooldown:%'",
            [],
        )
        .unwrap();
}

#[test]
fn email_login_is_bound_to_the_device_and_scope_and_creates_its_own_owner() {
    let db = crate::db::open(Path::new(":memory:"), false).unwrap();
    let legacy_key = provision(&db, &["create".into(), "alice".into()]).unwrap();
    let grant = start(&db, SYNC_SCOPE);
    let other = start(&db, SYNC_SCOPE);
    let mut data =
        json!({"scope":SYNC_SCOPE,"user_code":grant["user_code"],"email":"alice@Example.test"});
    let delivery = request_code(&db, &data).unwrap();
    assert_eq!(delivery.email, "alice@example.test");
    assert!(verified_email(&db, "alice@example.test").unwrap().is_none());
    assert_eq!(
        request_code(&db, &data).err().unwrap().1["error"],
        "slow_down"
    );
    data["code"] = json!(delivery.code);
    data["user_code"] = other["user_code"].clone();
    assert_eq!(
        verify_code(&db, &data).unwrap_err().1["error"],
        "invalid_email_code"
    );
    data["user_code"] = grant["user_code"].clone();
    data["email"] = json!("other@example.test");
    assert_eq!(
        verify_code(&db, &data).unwrap_err().1["error"],
        "invalid_email_code"
    );
    data["email"] = json!("alice@example.test");
    data["scope"] = json!(READ_SCOPE);
    assert_eq!(
        verify_code(&db, &data).unwrap_err().1["error"],
        "invalid_grant"
    );
    data["scope"] = json!(SYNC_SCOPE);
    let mut status = std::thread::scope(|s| {
        let verify = || verify_code(&db, &data).unwrap_or_else(|err| err).0;
        let first = s.spawn(verify);
        let second = s.spawn(verify);
        [first.join().unwrap(), second.join().unwrap()]
    });
    status.sort();
    assert_eq!(status, [200, 400]);
    let (status, session) = poll(&db, &grant);
    assert_eq!(status, 200);
    assert_eq!(session["scope"], SYNC_SCOPE);
    let owner = session["account"].as_str().unwrap();
    assert_ne!(owner, "alice");
    assert_eq!(
        verified_email(&db, owner).unwrap().as_deref(),
        Some("alice@example.test")
    );
    assert_eq!(
        verified_email(&db, "alice@EXAMPLE.TEST")
            .unwrap()
            .as_deref(),
        Some("alice@example.test")
    );
    assert!(verified_email(&db, "alice").unwrap().is_none());
    assert_eq!(poll(&db, &grant).1["error"], "invalid_grant");

    clear_cooldown(&db);
    data["user_code"] = other["user_code"].clone();
    data["code"] = json!(request_code(&db, &data).unwrap().code);
    assert_eq!(verify_code(&db, &data).unwrap().0, 200);
    assert_eq!(poll(&db, &other).1["account"], owner);
    let legacy_grant = start(&db, READ_SCOPE);
    let (status, _) = call(
        &db,
        "POST",
        "/account/device/approve",
        "",
        json!({
            "account":"alice", "login_key":legacy_key, "decision":"approve", "user_code":legacy_grant["user_code"]
        }),
    );
    assert_eq!(status, 200);
    assert_eq!(poll(&db, &legacy_grant).1["account"], "alice");
}

#[test]
fn email_code_is_hashed_and_respects_attempts_expiry_and_resend_limits() {
    let db = crate::db::open(Path::new(":memory:"), false).unwrap();
    let grant = start(&db, READ_SCOPE);
    let mut data =
        json!({"scope":READ_SCOPE,"user_code":grant["user_code"],"email":"alice@example.test"});
    let first = request_code(&db, &data).unwrap();
    {
        let conn = db.lock().unwrap();
        let (hash, expires): (Vec<u8>, i64) = conn
            .query_row(
                "SELECT code_hash,expires FROM qz_email_challenges",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(hash.len(), 32);
        assert_ne!(hash, first.code.as_bytes());
        assert!(expires <= now() + CODE_LIFETIME);
    }
    data["code"] = json!(if first.code == "000000" {
        "000001"
    } else {
        "000000"
    });
    for _ in 0..CODE_ATTEMPTS {
        assert_eq!(
            verify_code(&db, &data).unwrap_err().1["error"],
            "invalid_email_code"
        );
    }
    data["code"] = json!(first.code);
    assert_eq!(
        verify_code(&db, &data).unwrap_err().1["error"],
        "invalid_email_code"
    );
    clear_cooldown(&db);
    let second = request_code(&db, &data).unwrap();
    first.cancel(&db).unwrap();
    assert_eq!(
        db.lock()
            .unwrap()
            .query_row("SELECT nonce FROM qz_email_challenges", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        second.nonce
    );
    db.lock()
        .unwrap()
        .execute("UPDATE qz_email_challenges SET expires=0", [])
        .unwrap();
    data["code"] = json!(second.code);
    assert_eq!(
        verify_code(&db, &data).unwrap_err().1["error"],
        "invalid_email_code"
    );
    clear_cooldown(&db);
    let third = request_code(&db, &data).unwrap();
    third.cancel(&db).unwrap();
    clear_cooldown(&db);
    assert_eq!(
        request_code(&db, &data).err().unwrap().1["error"],
        "slow_down"
    );
    assert!(verified_email(&db, "alice@example.test").unwrap().is_none());
}

#[test]
fn email_authorization_controls_require_configured_mail() {
    for enabled in [false, true] {
        let (_, html) = asset("GET", "/account/activate", false, enabled).unwrap();
        let html = std::str::from_utf8(&html).unwrap();
        assert_eq!(html.contains(r#"id="email-authorization""#), enabled);
        assert!(html.contains(r#"id="password-authorization""#));
    }
}
