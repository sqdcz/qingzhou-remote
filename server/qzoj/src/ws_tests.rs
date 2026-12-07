use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex as StdMutex};

use tokio::net::TcpListener;

use super::*;

const SECRET: &str = "test-relay-secret";
const SESSION: SessionId = 0xabcd_1234;
const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

fn handshake(origin: &str, extra: &str) -> String {
    format!(
        "GET /relay-ws HTTP/1.1\r\nHost: viewer.example\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Key: {KEY}\r\nSec-WebSocket-Version: 13\r\nOrigin: {origin}\r\n{extra}\r\n"
    )
}

#[test]
fn validates_browser_handshake_and_trusted_https_scheme() {
    assert_eq!(accept_key(KEY), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    assert_eq!(
        handshake_key(&handshake("http://viewer.example", ""), true, false),
        Ok(KEY)
    );
    assert_eq!(
        handshake_key(&handshake("http://other.example", ""), true, false),
        Err(HandshakeError::Origin)
    );
    assert_eq!(
        handshake_key(&handshake("null", ""), true, false),
        Err(HandshakeError::Origin)
    );
    let https = handshake("https://viewer.example", "X-Forwarded-Proto: https\r\n");
    assert_eq!(handshake_key(&https, true, true), Ok(KEY));
    assert_eq!(
        handshake_key(&https, true, false),
        Err(HandshakeError::Origin)
    );
    let malformed = handshake("http://viewer.example", "").replace("GET ", "POST ");
    assert_eq!(
        handshake_key(&malformed, true, false),
        Err(HandshakeError::Invalid)
    );
}

fn auth(session: SessionId, initiator: bool) -> Vec<u8> {
    qzoj_proto::encode_msg(
        Kind::RelayAuth,
        &RelayAuthReq {
            session,
            token: crate::make_relay_token(SECRET, session),
            initiator,
        },
    )
}

#[test]
fn parses_existing_relay_fixture_and_checks_token_for_both_roles() {
    let packet = auth(SESSION, true);
    assert_eq!(packet.len(), 54);
    for size in 0..packet.len() {
        assert!(parse_relay_auth(&packet[..size]).unwrap().is_none());
    }
    let mut req = parse_relay_auth(&packet).unwrap().unwrap();
    assert!(valid_relay_token(SECRET, &req));
    assert!(!valid_relay_token("other-secret", &req));
    req.initiator = false;
    assert!(valid_relay_token(SECRET, &req));
    assert!(!valid_relay_token("other-secret", &req));
    assert!(parse_relay_auth(&qzoj_proto::encode(Kind::Heartbeat, &[])).is_err());
    let mut trailing = packet;
    trailing.push(0);
    assert!(parse_relay_auth(&trailing).is_err());
    assert!(parse_relay_auth(&[0, 0, 1, 0]).is_err());
}

fn client_frame(first: u8, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() <= 125);
    let mask = [1, 7, 42, 9];
    let mut bytes = vec![first, 0x80 | payload.len() as u8];
    bytes.extend(mask);
    bytes.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    bytes
}

async fn server_frame(sock: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut head = [0u8; 2];
    sock.read_exact(&mut head).await.unwrap();
    assert_ne!(head[0] & 0x80, 0);
    assert_eq!(head[1] & 0x80, 0);
    let mut payload = vec![0; head[1] as usize];
    sock.read_exact(&mut payload).await.unwrap();
    (head[0] & 0x0f, payload)
}

fn fixture_db() -> Db {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE sessions (id INTEGER PRIMARY KEY, sid INTEGER, started_at INTEGER, ended_at INTEGER);",
    ).unwrap();
    Arc::new(StdMutex::new(conn))
}

fn add_session(db: &Db, session: SessionId, started_at: i64, ended_at: Option<i64>) {
    db.lock()
        .unwrap()
        .execute(
            "INSERT INTO sessions (sid, started_at, ended_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![session as i64, started_at, ended_at],
        )
        .unwrap();
}

#[tokio::test]
async fn accepted_session_fails_closed_for_unknown_stale_and_ended_rows() {
    let db = fixture_db();
    let now = db::now();
    add_session(&db, 1, now - 121, None);
    add_session(&db, 2, now, Some(now));
    add_session(&db, 3, now, None);
    add_session(&db, 4, now + 60, None);
    assert!(!accepted_session(&db, 0).await.unwrap());
    assert!(!accepted_session(&db, 1).await.unwrap());
    assert!(!accepted_session(&db, 2).await.unwrap());
    assert!(accepted_session(&db, 3).await.unwrap());
    assert!(!accepted_session(&db, 4).await.unwrap());
}

async fn ws_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let browser = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (gateway, _) = listener.accept().await.unwrap();
    (browser, gateway)
}

#[tokio::test]
async fn relays_fragmented_auth_ping_and_native_frames() {
    timeout(Duration::from_secs(5), async {
        let db = fixture_db();
        add_session(&db, SESSION, db::now(), None);
        let relay = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await.unwrap();
        let backend = relay.local_addr().unwrap();
        let (mut browser, gateway) = ws_pair().await;
        let request = auth(SESSION, true);

        // Simulate an HTTP read that already included part of the first masked frame.
        let first = client_frame(OP_BINARY, &request[..10]);
        browser.write_all(&first[3..]).await.unwrap();
        browser
            .write_all(&client_frame(0x80 | OP_PING, b"ping"))
            .await
            .unwrap();
        let bridge = tokio::spawn(async move {
            relay_bridge(gateway, first[..3].to_vec(), backend, SECRET, &db).await
        });
        assert_eq!(
            server_frame(&mut browser).await,
            (OP_PONG, b"ping".to_vec())
        );
        browser
            .write_all(&client_frame(0x80 | OP_CONT, &request[10..20]))
            .await
            .unwrap();
        browser
            .write_all(&client_frame(0x80 | OP_BINARY, &request[20..]))
            .await
            .unwrap();

        let (mut relay, _) = relay.accept().await.unwrap();
        let mut upstream = vec![0; request.len()];
        relay.read_exact(&mut upstream).await.unwrap();
        assert_eq!(upstream, request);

        let ack = RelayAuthAck {
            ok: true,
            reason: String::new(),
            waiting: false,
        };
        let ack = qzoj_proto::encode_msg(Kind::RelayAuth, &ack);
        relay.write_all(&ack).await.unwrap();
        let mut received = Vec::new();
        while received.len() < ack.len() {
            let (opcode, bytes) = server_frame(&mut browser).await;
            assert_eq!(opcode, OP_BINARY);
            received.extend(bytes);
        }
        assert_eq!(received, ack);

        let payload = qzoj_proto::encode(Kind::Heartbeat, &[]);
        let data = client_frame(0x80 | OP_BINARY, &payload);
        browser
            .write_all(&[data.clone(), data].concat())
            .await
            .unwrap();
        let mut received = vec![0; payload.len() * 2];
        relay.read_exact(&mut received).await.unwrap();
        assert_eq!(received, [payload.clone(), payload].concat());

        browser
            .write_all(&client_frame(0x80 | OP_CLOSE, &1000u16.to_be_bytes()))
            .await
            .unwrap();
        assert_eq!(
            server_frame(&mut browser).await,
            (OP_CLOSE, 1000u16.to_be_bytes().to_vec())
        );
        bridge.await.unwrap().unwrap();
        assert_eq!(relay.read(&mut [0]).await.unwrap(), 0);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejected_auth_never_opens_the_relay() {
    timeout(Duration::from_secs(5), async {
        let db = fixture_db();
        let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let backend = relay.local_addr().unwrap();
        let (mut browser, gateway) = ws_pair().await;
        let bridge =
            tokio::spawn(async move { relay_bridge(gateway, Vec::new(), backend, SECRET, &db).await });
        browser
            .write_all(&client_frame(0x80 | OP_BINARY, &auth(SESSION, true)))
            .await
            .unwrap();
        let (op, frame) = server_frame(&mut browser).await;
        assert_eq!(op, OP_BINARY);
        let (kind, payload, _) = qzoj_proto::take_frame(&frame).unwrap().unwrap();
        assert_eq!(kind, Kind::RelayAuth);
        assert!(!qzoj_proto::decode::<RelayAuthAck>(payload).unwrap().ok);
        assert_eq!(server_frame(&mut browser).await.0, OP_CLOSE);
        bridge.await.unwrap().unwrap();
        assert!(timeout(Duration::from_millis(25), relay.accept())
            .await
            .is_err());
    })
    .await
    .unwrap();
}
