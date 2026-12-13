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
        false,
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

fn scoped_login(db: &Db, name: &str, key: &str, scope: &str) -> String {
    let (status, grant) = call(
        db,
        "POST",
        "/account/device/start",
        "",
        json!({"scope":scope}),
    );
    assert_eq!(status, 200);
    assert_eq!(
        call(
            db,
            "POST",
            "/account/device/scope",
            "",
            json!({"user_code":grant["user_code"]})
        ),
        (200, json!({"scope":scope}))
    );
    assert_eq!(call(db, "POST", "/account/device/approve", "", json!({"user_code":grant["user_code"],"account":name,"login_key":key,"decision":"approve","scope":scope})).0, 200);
    let (status, token) = poll(db, &grant);
    assert_eq!(status, 200);
    assert_eq!(token["scope"], scope);
    format!("Bearer {}", token["access_token"].as_str().unwrap())
}

#[test]
fn passwords_are_salted_registration_is_opt_in_and_devices_stay_unbound() {
    let db = db::open(Path::new(":memory:"), false).unwrap();
    let password = "local test password only";
    let register = |account, password, enabled| {
        route(
            &db,
            "POST",
            "/account/register",
            "",
            json!({"account":account,"password":password})
                .to_string()
                .as_bytes(),
            IpAddr::from([127, 0, 0, 1]),
            enabled,
        )
    };
    assert!(asset("GET", "/account/register", false, false).is_none());
    assert!(asset("GET", "/account/register", true, false).is_some());
    assert_eq!(
        register("alice", password, false).1["error"],
        "registration_disabled"
    );
    assert_eq!(
        register("alice", "short", true).1["error"],
        "invalid_password"
    );
    assert_eq!(register("alice", password, true).0, 201);
    assert_eq!(register("bob", password, true).0, 201);
    assert_eq!(register("alice", "other password", true).0, 409);
    let hashes = db
        .lock()
        .unwrap()
        .prepare("SELECT login_hash FROM qz_accounts ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_ne!(hashes[0], hashes[1]);
    assert!(hashes
        .iter()
        .all(|hash| hash.starts_with("pbkdf2-sha256-600000$") && !hash.contains(password)));
    let auth = scoped_login(&db, "alice", password, SYNC_SCOPE);
    assert_eq!(
        call(&db, "GET", "/account/devices", &auth, Value::Null).1["devices"],
        json!([])
    );
    db.lock()
        .unwrap()
        .execute(
            "UPDATE qz_account_rate_windows SET attempts=12 WHERE kind='register'",
            [],
        )
        .unwrap();
    assert_eq!(register("eve", password, true).0, 429);
}

#[test]
fn explicit_scope_is_required_and_approval_attempts_are_bounded() {
    let db = db::open(Path::new(":memory:"), false).unwrap();
    let key = operator(&db, &["create", "alice"]).unwrap();
    assert_eq!(
        call(
            &db,
            "POST",
            "/account/device/start",
            "",
            json!({"scope":"admin"})
        )
        .1["error"],
        "invalid_scope"
    );
    let (status, sync_grant) = call(
        &db,
        "POST",
        "/account/device/start",
        "",
        json!({"scope":SYNC_SCOPE}),
    );
    assert_eq!(status, 200);
    assert_eq!(
        approve(&db, &sync_grant, "alice", &key, "approve").1["error"],
        "invalid_grant"
    );
    assert_eq!(poll(&db, &sync_grant).1["error"], "authorization_pending");
    let grant = start(&db);
    db.lock()
        .unwrap()
        .execute(
            "UPDATE qz_device_grants SET attempts=7 WHERE code=?1",
            [digest(grant["user_code"].as_str().unwrap())],
        )
        .unwrap();
    assert_eq!(
        approve(&db, &grant, "alice", "wrong key", "approve").1["error"],
        "invalid_grant"
    );
    assert_eq!(
        approve(&db, &grant, "alice", &key, "approve").1["error"],
        "invalid_grant"
    );
    assert_eq!(poll(&db, &grant).1["error"], "authorization_pending");
}

fn fixture_profile() -> Value {
    json!({"version":1,"name":"Work","signals":["primary.example:21116","backup.example:21116"],
           "relays":["relay.example:21117"],"policy":{"mode":"forced_relay","address":"relay.example:21117"},
           "sunshine_hosts":["192.168.0.7:47984"]})
}

#[test]
fn profile_scope_account_isolation_strict_fields_and_concurrent_revisions() {
    let db = db::open(Path::new(":memory:"), false).unwrap();
    let alice = operator(&db, &["create", "alice"]).unwrap();
    let bob = operator(&db, &["create", "bob"]).unwrap();
    let alice_sync = scoped_login(&db, "alice", &alice, SYNC_SCOPE);
    let alice_read = scoped_login(&db, "alice", &alice, READ_SCOPE);
    let bob_sync = scoped_login(&db, "bob", &bob, SYNC_SCOPE);
    let expected = fixture_profile();
    let update = json!({"base_revision":0,"profile":expected});
    assert_eq!(
        call(&db, "GET", profile::PATH, "Bearer admin", Value::Null).0,
        401
    );
    assert_eq!(
        call(&db, "GET", profile::PATH, &alice_read, Value::Null).0,
        403
    );
    assert_eq!(
        call(&db, "POST", profile::PATH, &alice_read, update.clone()).0,
        403
    );
    for (key, value) in [
        ("password", json!("test")),
        ("version", json!(2)),
        (
            "signals",
            json!(["https://username:password@signal.example:21116/"]),
        ),
        ("policy", json!({"mode":"automatic","token":"test"})),
        (
            "sunshine_hosts",
            json!(["username:password@host.example:47984"]),
        ),
    ] {
        let mut invalid = update.clone();
        invalid["profile"][key] = value;
        assert_eq!(
            call(&db, "POST", profile::PATH, &alice_sync, invalid).1["error"],
            "invalid_profile"
        );
    }
    let mut envelope = update.clone();
    envelope["credentials"] = json!({});
    assert_eq!(
        call(&db, "POST", profile::PATH, &alice_sync, envelope).0,
        400
    );
    let duplicate = br#"{"base_revision":0,"base_revision":1,"profile":{}}"#;
    assert_eq!(
        route(
            &db,
            "POST",
            profile::PATH,
            &alice_sync,
            duplicate,
            IpAddr::from([127, 0, 0, 1]),
            false
        )
        .0,
        400
    );
    assert_eq!(
        call(&db, "GET", profile::PATH, &alice_sync, Value::Null).1,
        json!({"revision":0,"profile":null})
    );
    let mut replies = std::thread::scope(|s| {
        let a = s.spawn(|| call(&db, "POST", profile::PATH, &alice_sync, update.clone()));
        let b = s.spawn(|| call(&db, "POST", profile::PATH, &alice_sync, update.clone()));
        [a.join().unwrap(), b.join().unwrap()]
    });
    replies.sort_by_key(|reply| reply.0);
    assert_eq!(replies[0], (200, json!({"revision":1,"profile":expected})));
    assert_eq!(
        replies[1],
        (409, json!({"error":"revision_conflict","revision":1}))
    );
    assert_eq!(
        call(&db, "GET", profile::PATH, &bob_sync, Value::Null).1,
        json!({"revision":0,"profile":null})
    );
    assert_eq!(
        call(&db, "POST", profile::PATH, &bob_sync, update).1["revision"],
        1
    );
    assert_eq!(
        call(&db, "GET", profile::PATH, &alice_sync, Value::Null).1,
        json!({"revision":1,"profile":expected})
    );
    let too_big = vec![b' '; profile::MAX_REQUEST_BYTES + 1];
    assert_eq!(
        route(
            &db,
            "POST",
            profile::PATH,
            &alice_sync,
            &too_big,
            IpAddr::from([127, 0, 0, 1]),
            false
        )
        .0,
        400
    );
}

#[test]
fn client_refresh_is_bounded_and_cannot_revive_expired_or_revoked_sessions() {
    let db = db::open(Path::new(":memory:"), false).unwrap();
    let key = operator(&db, &["create", "alice"]).unwrap();
    let auth = scoped_login(&db, "alice", &key, SYNC_SCOPE);
    let at = now();
    let age = |days: i64, remaining: i64| {
        db.lock().unwrap().execute("UPDATE qz_read_sessions SET created_at=?1,expires=?2",
            params![at - days * 86400, at + remaining]).unwrap();
    };
    let expiry = || db.lock().unwrap().query_row("SELECT expires FROM qz_read_sessions", [], |r| r.get::<_, i64>(0)).unwrap();
    let refresh = || call(&db, "GET", "/account/devices", &auth, Value::Null).0;
    age(2, 600);
    assert_eq!(refresh(), 200);
    assert!(expiry() >= at + CLIENT_IDLE);
    age(88, 600);
    assert_eq!(refresh(), 200);
    assert_eq!(expiry(), at + 2 * 86400);
    age(89, -1);
    assert_eq!(refresh(), 401);
    assert_eq!(expiry(), at - 1);
    age(5, 600);
    assert_eq!(call(&db, "POST", "/account/logout", &auth, json!({})).0, 200);
    assert_eq!(refresh(), 401);
}

#[tokio::test]
async fn session_device_http_loopback() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::time::{timeout, Duration};

    let db = db::open(Path::new(":memory:"), false).unwrap();
    let key = operator(&db, &["create", "alice"]).unwrap();
    let auth = scoped_login(&db, "alice", &key, SYNC_SCOPE);
    let addr = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let cfg = crate::Config {
        listen_host: addr.ip().to_string(), public_host: addr.ip().to_string(),
        tailnet_relay_host: None, signal_port: 0, relay_port: 0, data_port: 0,
        api_port: addr.port(), secret: String::new(), db_path: ":memory:".into(),
        admin_token: random::<32>().unwrap(), log_path: None,
    };
    let server = tokio::spawn(crate::api::run(cfg, db));
    timeout(Duration::from_secs(5), async {
        let data = json!({"device_id":"123456789","device_key":"ab".repeat(32)});
        for (request, body) in [
            ("POST /account/devices", data.to_string()),
            ("GET /account/devices", String::new()),
            ("GET /account/sessions", String::new()),
        ] {
            let mut stream = loop {
                assert!(!server.is_finished());
                match TcpStream::connect(addr).await {
                    Ok(s) => break s,
                    Err(_) => tokio::task::yield_now().await,
                }
            };
            let msg = format!("{request} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            stream.write_all(msg.as_bytes()).await.unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).await.unwrap();
            let (head, json) = reply.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("HTTP/1.1 200 "));
            let result: Value = serde_json::from_str(json).unwrap();
            assert_eq!(result["account"], "alice");
            if request == "GET /account/sessions" {
                let current = &result["sessions"][0];
                assert_eq!(current["current"], true);
                assert_eq!(current["device_id"], data["device_id"]);
                assert_eq!(current["device_key"], data["device_key"]);
            } else if request == "GET /account/devices" {
                assert_eq!(result["devices"], json!([{
                    "id": data["device_id"], "name": data["device_id"],
                    "platform": "", "online": false, "last_seen": 0
                }]));
            } else {
                assert_eq!(result["ok"], true);
            }
        }
    }).await.unwrap();
    server.abort();
    let _ = server.await;
}

#[test]
fn session_device_round_trip_is_scoped_and_revocable() {
    let db = db::open(Path::new(":memory:"), false).unwrap();
    let alice = operator(&db, &["create", "alice"]).unwrap();
    let bob = operator(&db, &["create", "bob"]).unwrap();
    let host = scoped_login(&db, "alice", &alice, SYNC_SCOPE);
    let peer = scoped_login(&db, "alice", &alice, SYNC_SCOPE);
    let duplicate = scoped_login(&db, "alice", &alice, SYNC_SCOPE);
    let other = scoped_login(&db, "bob", &bob, SYNC_SCOPE);
    let read = scoped_login(&db, "alice", &alice, READ_SCOPE);
    let register = |auth: &str, data| call(&db, "POST", "/account/devices", auth, data);
    let list = |auth: &str| call(&db, "GET", "/account/sessions", auth, Value::Null).1;
    let data = json!({"device_id":"012345678","device_key":"ab".repeat(32)});
    assert_eq!(register("", data.clone()).0, 401);
    assert_eq!(register(&read, data.clone()).0, 403);
    for invalid in [
        json!({"device_id":"01234567","device_key":"ab".repeat(32)}),
        json!({"device_id":"01234567a","device_key":"ab".repeat(32)}),
        json!({"device_id":123456789,"device_key":"ab".repeat(32)}),
        json!({"device_id":"012345678","device_key":"AB".repeat(32)}),
        json!({"device_id":"012345678","device_key":"ab".repeat(31)}),
        json!({"device_id":"012345678","device_key":"ab".repeat(32),"owner":"bob"}),
    ] {
        assert_eq!(register(&peer, invalid).0, 400);
    }
    for _ in 0..2 {
        assert_eq!(register(&peer, data.clone()), (200, json!({"ok":true,"account":"alice"})));
    }
    assert_eq!(register(&other, data.clone()).0, 409);
    let changed = json!({"device_id":"012345678","device_key":"cd".repeat(32)});
    assert_eq!(register(&host, changed.clone()).0, 409);
    assert_eq!(register(&peer, changed).0, 409);
    assert_eq!(register(&other, json!({"device_id":"112345678","device_key":"ab".repeat(32)})).0, 409);
    let listing = list(&host);
    assert_eq!(listing["account"], "alice");
    let registered: Vec<_> = listing["sessions"].as_array().unwrap().iter()
        .filter(|s| s.get("device_key").is_some()).collect();
    assert_eq!(registered.len(), 1);
    let entry = registered[0];
    assert_eq!(entry["device_id"], data["device_id"]);
    assert_eq!(entry["device_key"], data["device_key"]);
    assert_eq!(entry["scope"], SYNC_SCOPE);
    assert_eq!(entry["current"], false);
    assert!(!list(&other).to_string().contains("device_key"));
    let directory = |auth: &str| call(&db, "GET", "/account/devices", auth, Value::Null).1["devices"].clone();
    let expected = json!([{
        "id": data["device_id"], "name": data["device_id"],
        "platform": "", "online": false, "last_seen": 0
    }]);
    assert_eq!(directory(&host), expected);
    assert_eq!(directory(&read), expected);
    assert_eq!(directory(&other), json!([]));
    assert_eq!(register(&duplicate, data.clone()).0, 200);
    assert_eq!(directory(&host), expected);
    let revoke = |auth: &str| call(&db, "POST", "/account/sessions/revoke", auth, json!({"session_id":entry["id"]})).0;
    assert_eq!(revoke(&other), 404);
    assert_eq!(revoke(&host), 200);
    assert_eq!(directory(&host), expected);
    assert_eq!(call(&db, "POST", "/account/logout", &duplicate, json!({})).0, 200);
    assert_eq!(directory(&host), json!([]));
    assert!(!list(&host).to_string().contains("device_key"));
    assert_eq!(register(&peer, data).0, 401);
}

#[test]
fn session_device_respects_operator_bindings_and_expiration() {
    let db = db::open(Path::new(":memory:"), false).unwrap();
    let alice = operator(&db, &["create", "alice"]).unwrap();
    let bob = operator(&db, &["create", "bob"]).unwrap();
    let a = scoped_login(&db, "alice", &alice, SYNC_SCOPE);
    let reader = scoped_login(&db, "alice", &alice, READ_SCOPE);
    let b = scoped_login(&db, "bob", &bob, SYNC_SCOPE);
    let id = "123456789";
    db::upsert_device(&db, &DeviceHello {
        id: id.into(), name: "Office".into(), platform: "test".into(), version: "1".into(),
    }).unwrap();
    let register = |auth: &str| call(&db, "POST", "/account/devices", auth,
        json!({"device_id":id,"device_key":"cd".repeat(32)})).0;
    let directory = |auth: &str| call(&db, "GET", "/account/devices", auth, Value::Null).1["devices"].clone();
    assert_eq!(register(&a), 200);
    let online = directory(&reader);
    assert_eq!(online[0]["name"], "Office");
    assert_eq!(online[0]["platform"], "test");
    assert_eq!(online[0]["online"], true);
    db::set_offline(&db, id);
    let offline = directory(&reader);
    assert_eq!(offline[0]["online"], false);
    assert!(offline[0]["last_seen"].as_i64().unwrap() > 0);
    operator(&db, &["bind", "bob", id]).unwrap();
    let list = |auth: &str| call(&db, "GET", "/account/sessions", auth, Value::Null).1;
    assert!(!list(&a).to_string().contains("device_key"));
    assert_eq!(directory(&reader), json!([]));
    assert_eq!(directory(&b), offline);
    assert_eq!(register(&a), 409);
    operator(&db, &["unbind", "bob", id]).unwrap();
    assert_eq!(directory(&reader), offline);
    db.lock().unwrap().execute("UPDATE qz_read_sessions SET expires=0 WHERE owner='alice' AND scope=?1", [SYNC_SCOPE]).unwrap();
    assert_eq!(directory(&reader), json!([]));
    assert_eq!(register(&a), 401);
    operator(&db, &["bind", "bob", id]).unwrap();
    assert_eq!(register(&b), 200);
    assert_eq!(list(&b)["sessions"][0]["device_id"], id);
    assert_eq!(directory(&b), offline);
    let bob_reader = scoped_login(&db, "bob", &bob, READ_SCOPE);
    assert_eq!(call(&db, "POST", "/account/logout", &b, json!({})).0, 200);
    assert_eq!(directory(&bob_reader), offline);
}

#[test]
fn session_list_ids_are_public_only_to_the_owner_and_revoke_is_immediate() {
    let db = db::open(Path::new(":memory:"), false).unwrap();
    let alice = operator(&db, &["create", "alice"]).unwrap();
    let bob = operator(&db, &["create", "bob"]).unwrap();
    let one = scoped_login(&db, "alice", &alice, SYNC_SCOPE);
    let two = scoped_login(&db, "alice", &alice, SYNC_SCOPE);
    let other = scoped_login(&db, "bob", &bob, SYNC_SCOPE);
    let listing = call(&db, "GET", "/account/sessions", &one, Value::Null);
    assert_eq!(listing.0, 200);
    let sessions = listing.1["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    for session in sessions {
        assert_eq!(session.as_object().unwrap().len(), 5);
        assert_eq!(session["id"].as_str().unwrap().len(), 32);
        assert_eq!(
            session["expires_at"].as_i64().unwrap() - session["created_at"].as_i64().unwrap(),
            CLIENT_IDLE
        );
    }
    let id = sessions.iter().find(|v| v["current"] == false).unwrap()["id"].clone();
    let revoke = |auth| {
        call(
            &db,
            "POST",
            "/account/sessions/revoke",
            auth,
            json!({"session_id":id}),
        )
    };
    assert_eq!(revoke(&other).0, 404);
    assert_eq!(call(&db, "GET", profile::PATH, &two, Value::Null).0, 200);
    assert_eq!(revoke(&one).0, 200);
    assert_eq!(call(&db, "GET", profile::PATH, &two, Value::Null).0, 401);
    assert_eq!(revoke(&one).0, 404);
    let current_id = sessions.iter().find(|v| v["current"] == true).unwrap()["id"].clone();
    assert_eq!(
        call(
            &db,
            "POST",
            "/account/sessions/revoke",
            &one,
            json!({"session_id":current_id})
        )
        .0,
        200
    );
    assert_eq!(
        call(&db, "GET", "/account/sessions", &one, Value::Null).0,
        401
    );
    assert_eq!(
        call(&db, "GET", "/account/sessions", &other, Value::Null).1["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn old_grants_and_sessions_migrate_as_read_only_and_count_towards_cap() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE qz_accounts(name TEXT PRIMARY KEY,login_hash TEXT NOT NULL);
       CREATE TABLE qz_read_sessions(secret TEXT PRIMARY KEY,owner TEXT NOT NULL,expires INTEGER NOT NULL);
       CREATE TABLE qz_device_grants(secret TEXT PRIMARY KEY,code TEXT UNIQUE NOT NULL,expires INTEGER NOT NULL,
           peer TEXT NOT NULL,next_poll INTEGER NOT NULL DEFAULT 0,owner TEXT,denied INTEGER NOT NULL DEFAULT 0);").unwrap();
    let old_token = format!("qza_{}", "1".repeat(64));
    let expires = now() + SESSION_LIFETIME;
    conn.execute(
        "INSERT INTO qz_accounts VALUES('legacy',?1)",
        [digest("legacy key")],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO qz_read_sessions VALUES(?1,'legacy',?2)",
        params![digest(&old_token), expires],
    )
    .unwrap();
    conn.execute("INSERT INTO qz_device_grants(secret,code,expires,peer,owner) VALUES(?1,'test',?2,'127.0.0.1','legacy')", params![digest("legacy-grant"), expires]).unwrap();
    migrate(&conn).unwrap();
    migrate(&conn).unwrap();
    let db = Db::new(std::sync::Mutex::new(conn));
    let old_auth = format!("Bearer {old_token}");
    assert_eq!(
        call(&db, "GET", profile::PATH, &old_auth, Value::Null).0,
        403
    );
    assert_eq!(
        call(&db, "GET", "/account/sessions", &old_auth, Value::Null).0,
        403
    );
    let (id, scope, created_at): (String, String, i64) = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT id,scope,created_at FROM qz_read_sessions WHERE secret=?1",
            [digest(&old_token)],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(id.len(), 32);
    assert_eq!(scope, READ_SCOPE);
    assert_eq!(created_at, expires - SESSION_LIFETIME);
    assert_eq!(
        call(
            &db,
            "POST",
            "/account/sessions/revoke",
            &old_auth,
            json!({"session_id":id})
        )
        .0,
        403
    );
    let legacy_grant = json!({"device_code":"legacy-grant"});
    {
        let conn = db.lock().unwrap();
        for index in 1..MAX_ACTIVE_SESSIONS {
            conn.execute(
                "INSERT INTO qz_read_sessions(secret,owner,expires,id) VALUES(?1,'legacy',?2,?1)",
                params![format!("fixture-{index}"), expires],
            )
            .unwrap();
        }
    }
    assert_eq!(poll(&db, &legacy_grant).1["error"], "session_limit");
    assert_eq!(
        call(&db, "POST", "/account/logout", &old_auth, json!({})).0,
        200
    );
    let (status, issued) = poll(&db, &legacy_grant);
    assert_eq!(status, 200);
    assert_eq!(issued["scope"], READ_SCOPE);
}
