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

fn login_request(db: &Db, email: &str) -> LoginDelivery {
    request_login(db, &json!({"email":email})).ok().unwrap()
}

fn login_verification(delivery: &LoginDelivery) -> Value {
    json!({"challenge":delivery.challenge,"code":delivery.code})
}

#[test]
fn direct_email_login_reuses_verified_owner_and_isolates_profiles() {
    let db = crate::db::open(Path::new(":memory:"), false).unwrap();
    let grant = start(&db, SYNC_SCOPE);
    let email = "alice@example.test";
    let mut device = json!({"scope":SYNC_SCOPE,"user_code":grant["user_code"],"email":email});
    device["code"] = json!(request_code(&db, &device).unwrap().code);
    verify_code(&db, &device).unwrap();
    let device_session = poll(&db, &grant).1;
    assert_eq!(
        request_login(&db, &json!({"email":"ALICE@EXAMPLE.TEST"}))
            .err()
            .unwrap()
            .1["error"],
        "slow_down"
    );
    clear_cooldown(&db);

    let alice = login_request(&db, " alice@EXAMPLE.TEST ");
    let bob = login_request(&db, "bob@example.test");
    assert_eq!(alice.challenge.len(), 64);
    assert_ne!(alice.challenge, bob.challenge);
    assert!(verified_email(&db, &bob.email).unwrap().is_none());
    assert_eq!(
        poll(&db, &json!({"device_code":alice.challenge})).1["error"],
        "invalid_grant"
    );
    let mut alice_verify = login_verification(&alice);
    alice_verify["email"] = json!(bob.email);
    alice_verify["scope"] = json!(crate::account::SITE_SCOPE);
    alice_verify["account"] = json!("other");
    let mut results = std::thread::scope(|s| {
        let verify = || verify_login(&db, &alice_verify).unwrap_or_else(|err| err);
        let first = s.spawn(verify);
        let second = s.spawn(verify);
        [first.join().unwrap(), second.join().unwrap()]
    });
    results.sort_by_key(|reply| reply.0);
    let (status, alice_token) = &results[0];
    assert_eq!(*status, 200);
    assert_eq!(results[1], error(400, "invalid_email_code"));
    assert_eq!(alice_token["scope"], SYNC_SCOPE);
    assert_eq!(alice_token["token_type"], "Bearer");
    assert_eq!(alice_token["expires_in"], crate::account::SESSION_LIFETIME);
    assert_eq!(alice_token["account"], device_session["account"]);
    let bob_token = verify_login(&db, &login_verification(&bob)).unwrap().1;
    assert_ne!(bob_token["account"], alice_token["account"]);
    let alice_auth = format!("Bearer {}", alice_token["access_token"].as_str().unwrap());
    let bob_auth = format!("Bearer {}", bob_token["access_token"].as_str().unwrap());
    assert_eq!(
        call(&db, "GET", "/account/devices", &alice_auth, Value::Null).1["account"],
        alice_token["account"]
    );
    assert_eq!(
        call(&db, "GET", "/account/name", &alice_auth, Value::Null).0,
        403
    );
    let update = json!({"base_revision":0,"profile":{
        "version":1,"name":"Work","signals":["primary.example:21116"],
        "relays":[],"policy":{"mode":"automatic"},"sunshine_hosts":[]
    }});
    assert_eq!(
        call(&db, "POST", "/account/profile", &alice_auth, update).0,
        200
    );
    assert_eq!(
        call(&db, "GET", "/account/profile", &bob_auth, Value::Null).1,
        json!({"revision":0,"profile":null})
    );
}

#[test]
fn operator_email_lookup_reports_only_allocations_for_the_verified_account() {
    let db = crate::db::open(Path::new(":memory:"), false).unwrap();
    let operator = |args: &[&str]| {
        provision(&db, &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    };
    let alice = login_request(&db, "alice@example.test");
    let bob = login_request(&db, "bob@example.test");
    assert!(operator(&["lookup-email", &alice.email]).is_err());
    assert!(operator(&["lookup-email", "invalid-address"]).is_err());

    let alice_token = verify_login(&db, &login_verification(&alice)).unwrap().1;
    let bob_token = verify_login(&db, &login_verification(&bob)).unwrap().1;
    let directory = |token: &Value| {
        let auth = format!("Bearer {}", token["access_token"].as_str().unwrap());
        let (status, list) = call(&db, "GET", "/account/devices", &auth, Value::Null);
        assert_eq!(status, 200);
        list
    };
    let lookup = || -> Value {
        serde_json::from_str(&operator(&["lookup-email", " alice@EXAMPLE.TEST "]).unwrap()).unwrap()
    };
    let alice_owner = alice_token["account"].as_str().unwrap();
    let bob_owner = bob_token["account"].as_str().unwrap();
    assert_eq!(lookup(), json!({"account":alice_owner,"email":alice.email,"devices":[]}));
    assert_eq!(directory(&alice_token)["devices"], json!([]));

    let id = "123456789";
    crate::db::upsert_device(
        &db,
        &crate::model::DeviceHello {
            id: id.to_owned(),
            name: "Isolated fixture".to_owned(),
            platform: "test".to_owned(),
            version: "1".to_owned(),
        },
    )
    .unwrap();
    assert_eq!(directory(&alice_token)["devices"], json!([]));
    operator(&["bind", alice_owner, id]).unwrap();
    assert!(operator(&["bind", bob_owner, id]).is_err());
    let devices = directory(&alice_token)["devices"].clone();
    assert_eq!(devices.as_array().unwrap().len(), 1);
    assert_eq!(devices[0]["id"], id);
    assert_eq!(lookup()["devices"], devices);
    assert_eq!(directory(&bob_token)["devices"], json!([]));
}

#[test]
fn direct_email_login_bounds_attempts_resends_expiry_and_failed_delivery() {
    let db = crate::db::open(Path::new(":memory:"), false).unwrap();
    let email = "alice@example.test";
    let first = login_request(&db, email);
    let (stored_challenge, stored_code): (String, Vec<u8>) = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT challenge_hash,code_hash FROM qz_email_login_challenges",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored_challenge, digest(&first.challenge));
    assert_eq!(stored_code.len(), 32);
    assert_ne!(stored_code, first.code.as_bytes());
    assert!(first.expires > now() && first.expires <= now() + CODE_LIFETIME);
    let mut data = login_verification(&first);
    data["code"] = json!(if first.code == "000000" {
        "000001"
    } else {
        "000000"
    });
    let invalid_code = error(400, "invalid_email_code");
    for _ in 0..CODE_ATTEMPTS {
        assert_eq!(verify_login(&db, &data).unwrap_err(), invalid_code);
    }
    assert_eq!(
        verify_login(&db, &login_verification(&first)).unwrap_err(),
        invalid_code
    );
    clear_cooldown(&db);

    let expired = login_request(&db, email);
    db.lock()
        .unwrap()
        .execute("UPDATE qz_email_login_challenges SET expires=0", [])
        .unwrap();
    assert_eq!(
        verify_login(&db, &login_verification(&expired)).unwrap_err(),
        invalid_code
    );
    for _ in 0..3 {
        clear_cooldown(&db);
        let failed_delivery = login_request(&db, email);
        cancel_login(&db, &failed_delivery.challenge).unwrap();
        assert_eq!(
            verify_login(&db, &login_verification(&failed_delivery)).unwrap_err(),
            invalid_code
        );
    }
    clear_cooldown(&db);
    assert_eq!(
        request_login(&db, &json!({"email":email})).err().unwrap(),
        error(429, "slow_down")
    );
    assert!(verified_email(&db, email).unwrap().is_none());
}

#[test]
fn direct_email_login_rolls_back_challenge_consumption_when_session_limit_is_reached() {
    use crate::account::MAX_ACTIVE_SESSIONS;

    let db = crate::db::open(Path::new(":memory:"), false).unwrap();
    let email = "alice@example.test";
    let first = login_request(&db, email);
    let owner = verify_login(&db, &login_verification(&first)).unwrap().1["account"]
        .as_str()
        .unwrap()
        .to_owned();
    {
        let mut conn = db.lock().unwrap();
        let tx = conn.transaction().unwrap();
        for _ in 1..MAX_ACTIVE_SESSIONS {
            issue_session(&tx, &owner, SYNC_SCOPE, now()).unwrap();
        }
        tx.commit().unwrap();
    }
    clear_cooldown(&db);
    let next = login_request(&db, email);
    let data = login_verification(&next);
    assert_eq!(
        verify_login(&db, &data).unwrap_err(),
        error(429, "session_limit")
    );
    db.lock()
        .unwrap()
        .execute("DELETE FROM qz_read_sessions WHERE owner=?1", [&owner])
        .unwrap();
    assert_eq!(verify_login(&db, &data).unwrap().1["account"], owner);
    assert_eq!(
        verify_login(&db, &data).unwrap_err(),
        error(400, "invalid_email_code")
    );
}
