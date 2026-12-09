use super::*;
use crate::{db, model::DeviceHello};
use std::path::Path;

fn call(db: &Db, method: &str, path: &str, auth: &str, body: Value) -> Reply {
    route(
        db,
        method,
        path,
        auth,
        body.to_string().as_bytes(),
        "127.0.0.1".parse().unwrap(),
    )
}
fn operator(db: &Db, args: &[&str]) -> Result<String, String> {
    provision(db, &args.iter().map(|v| v.to_string()).collect::<Vec<_>>())
}
fn start(db: &Db) -> Value {
    let (s, b) = call(db, "POST", "/account/device/start", "", json!({}));
    assert_eq!(s, 200);
    b
}
fn poll(db: &Db, g: &Value) -> Reply {
    call(
        db,
        "POST",
        "/account/device/token",
        "",
        json!({"device_code":g["device_code"]}),
    )
}
fn approve(db: &Db, g: &Value, name: &str, key: &str, decision: &str) -> Reply {
    call(
        db,
        "POST",
        "/account/device/approve",
        "",
        json!({"user_code":g["user_code"],"account":name,"login_key":key,"decision":decision}),
    )
}
#[test]
fn ownership_is_operator_assigned_and_tokens_are_single_use() {
    let db = db::open(Path::new(":memory:"), false).unwrap();
    let alice = operator(&db, &["create", "alice"]).unwrap();
    let bob = operator(&db, &["create", "bob"]).unwrap();
    for id in ["one", "two", "unbound"] {
        db::upsert_device(
            &db,
            &DeviceHello {
                id: id.into(),
                name: id.into(),
                platform: "test".into(),
                version: "1".into(),
            },
        )
        .unwrap();
    }
    operator(&db, &["bind", "alice", "one"]).unwrap();
    operator(&db, &["bind", "bob", "two"]).unwrap();
    assert!(operator(&db, &["bind", "bob", "one"]).is_err());
    assert!(operator(&db, &["unbind", "bob", "one"]).is_err());
    assert!(operator(&db, &["bind", "alice", "unknown"]).is_err());
    let grant = start(&db);
    assert_eq!(approve(&db, &grant, "alice", &bob, "approve").0, 400);
    assert_eq!(approve(&db, &grant, "alice", &alice, "approve").0, 200);
    assert_eq!(approve(&db, &grant, "bob", &bob, "approve").0, 400);
    let (s, token) = poll(&db, &grant);
    assert_eq!(s, 200);
    assert_eq!(token["scope"], "devices:read");
    assert_eq!(poll(&db, &grant).1["error"], "invalid_grant");
    let auth = format!("Bearer {}", token["access_token"].as_str().unwrap());
    let (_, list) = call(&db, "GET", "/account/devices", &auth, Value::Null);
    assert_eq!(list["account"], "alice");
    assert_eq!(list["devices"].as_array().unwrap().len(), 1);
    assert_eq!(list["devices"][0]["id"], "one");
    assert_eq!(
        call(&db, "GET", "/account/devices", "Bearer admin", Value::Null).0,
        401
    );
    assert_eq!(
        call(&db, "POST", "/account/logout", &auth, json!({})).0,
        200
    );
    assert_eq!(
        call(&db, "GET", "/account/devices", &auth, Value::Null).0,
        401
    );
}
#[test]
fn pending_denied_expired_and_double_redemption() {
    let db = db::open(Path::new(":memory:"), false).unwrap();
    let key = operator(&db, &["create", "alice"]).unwrap();
    let grant = start(&db);
    assert_eq!(poll(&db, &grant).1["error"], "authorization_pending");
    assert_eq!(poll(&db, &grant).1["error"], "slow_down");
    db.lock()
        .unwrap()
        .execute("UPDATE qz_device_grants SET expires=0", [])
        .unwrap();
    assert_eq!(poll(&db, &grant).1["error"], "invalid_grant");
    let grant = start(&db);
    assert_eq!(approve(&db, &grant, "alice", &key, "deny").0, 200);
    assert_eq!(poll(&db, &grant).1["error"], "access_denied");
    assert_eq!(poll(&db, &grant).1["error"], "invalid_grant");
    let grant = start(&db);
    assert_eq!(approve(&db, &grant, "alice", &key, "approve").0, 200);
    let mut codes = std::thread::scope(|s| {
        let a = s.spawn(|| poll(&db, &grant).0);
        let b = s.spawn(|| poll(&db, &grant).0);
        [a.join().unwrap(), b.join().unwrap()]
    });
    codes.sort();
    assert_eq!(codes, [200, 400]);
}
