use super::*;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{self, Instant};

const CALLER: &str = "100000001";
const HOST: &str = "100000002";

fn memory_db() -> Db {
    db::open(std::path::Path::new(":memory:"), false).unwrap()
}

async fn open_signal(signal: &Arc<Signal>, listener: &TcpListener, id: &str) -> Framed {
    let mut client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (conn, addr) = listener.accept().await.unwrap();
    tokio::spawn(signal.clone().serve(conn, addr));
    let hello = Hello {
        id: id.into(),
        name: id.into(),
        platform: Platform::Windows,
        version: "test".into(),
    };
    client.write_all(&encode_probe_hello(&hello)).await.unwrap();
    let mut client = Framed::new(client);
    assert!(receive::<HelloAck>(&mut client, Kind::HelloAck).await.ok);
    client
}

async fn receive<T: DeserializeOwned>(client: &mut Framed, expected_kind: Kind) -> T {
    let (kind, body) = client.read().await.unwrap().unwrap();
    assert_eq!(kind, expected_kind);
    decode(&body).unwrap()
}

async fn send<T: serde::Serialize>(client: &mut Framed, kind: Kind, msg: &T) {
    client.write(kind, &serialize(msg)).await.unwrap();
}

async fn approve(
    caller: &mut Framed,
    host: &mut Framed,
    session: SessionId,
) -> Vec<RelayProbeCandidate> {
    send(
        caller,
        Kind::Connect,
        &ConnectReq {
            session,
            target: HOST.into(),
            from_name: String::new(),
            from_platform: Platform::Windows,
            ask_confirm: true,
            pwd: String::new(),
        },
    )
    .await;
    let incoming: Incoming = receive(host, Kind::Incoming).await;
    assert_eq!(incoming.session, session);
    assert_eq!(incoming.from, CALLER);
    send(
        host,
        Kind::Answer,
        &Answer {
            session,
            accept: true,
            reason: String::new(),
            pwd_ok: true,
        },
    )
    .await;
    assert!(receive::<AnswerBack>(caller, Kind::AnswerBack).await.accept);
    let caller_offer: RelayProbeOffer = receive(caller, Kind::RelayProbeOffer).await;
    let host_offer: RelayProbeOffer = receive(host, Kind::RelayProbeOffer).await;
    assert_eq!(caller_offer.session, session);
    assert_eq!(host_offer.session, session);
    assert_eq!(
        serialize(&caller_offer.candidates),
        serialize(&host_offer.candidates)
    );
    caller_offer.candidates
}

async fn report(
    client: &mut Framed,
    session: SessionId,
    candidates: &[RelayProbeCandidate],
    bias: u32,
) {
    let results = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| RelayProbeResult {
            id: candidate.id.clone(),
            rtt_ms: bias + (index as u32 + 1) * 10,
        })
        .collect();
    send(
        client,
        Kind::RelayProbeReport,
        &RelayProbeReport { session, results },
    )
    .await;
}

async fn grant(caller: &mut Framed, host: &mut Framed, session: SessionId) -> [RelayGrant; 2] {
    let caller_grant: RelayGrant = receive(caller, Kind::RelayGrant).await;
    let host_grant: RelayGrant = receive(host, Kind::RelayGrant).await;
    assert!(caller_grant.ok && host_grant.ok);
    assert!(!caller_grant.as_host && host_grant.as_host);
    assert_eq!(caller_grant.session, session);
    assert_eq!(host_grant.session, session);
    assert_eq!(caller_grant.relay, host_grant.relay);
    [caller_grant, host_grant]
}

async fn auth(grant: &RelayGrant) -> (Framed, RelayAuthAck) {
    let mut client = Framed::new(TcpStream::connect(&grant.relay).await.unwrap());
    send(
        &mut client,
        Kind::RelayAuth,
        &RelayAuthReq {
            session: grant.session,
            token: grant.token.clone(),
            initiator: !grant.as_host,
        },
    )
    .await;
    let ack = receive(&mut client, Kind::RelayAuth).await;
    (client, ack)
}

async fn pair_and_transfer(grants: [RelayGrant; 2]) -> (TcpStream, TcpStream) {
    let (mut host, waiting) = auth(&grants[1]).await;
    assert!(waiting.ok && waiting.waiting);
    let (caller, ready) = auth(&grants[0]).await;
    assert!(ready.ok && !ready.waiting);
    let ready: RelayAuthAck = receive(&mut host, Kind::RelayAuth).await;
    assert!(ready.ok && !ready.waiting);
    let mut caller = caller.into_stream();
    let mut host = host.into_stream();
    caller.write_all(b"mesh").await.unwrap();
    let mut delivered = [0u8; 4];
    host.read_exact(&mut delivered).await.unwrap();
    assert_eq!(&delivered, b"mesh");
    (caller, host)
}

#[tokio::test]
async fn pinned_and_resumed_routes_require_original_approval_and_never_substitute_relays() {
    time::timeout(Duration::from_secs(8), async {
        let (relay, worker) = community::test_worker(memory_db(), "pinned", [3; 32]).await;
        let legacy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = Config { public_host: "127.0.0.1".into(), relay_port: legacy.local_addr().unwrap().port(), secret:"resume-fixture".into(), ..Config::from_env() };
        let builtin = tokio::spawn(crate::relay::Relay::new(cfg.clone(), memory_db()).serve(legacy));
        let signal = Signal::with_community_relays(memory_db(), cfg, false, vec![relay.clone()]);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut caller = open_signal(&signal, &listener, CALLER).await;
        let mut host = open_signal(&signal, &listener, HOST).await;
        let mut req = PinnedRelayRequest {session: 41, target: HOST.into(), relay: relay.offer.addr.clone()};
        send(&mut caller, Kind::ResumeRelayRequest, &req).await;
        assert!(!receive::<RelayGrant>(&mut caller, Kind::RelayGrant).await.ok);
        approve(&mut caller, &mut host, 41).await;
        req.relay = "127.0.0.1:1".into();
        send(&mut caller, Kind::PinnedRelayRequest, &req).await;
        assert!(!receive::<RelayGrant>(&mut caller, Kind::RelayGrant).await.ok);
        req.relay = relay.offer.addr.clone();
        send(&mut caller, Kind::PinnedRelayRequest, &req).await;
        let grants = grant(&mut caller, &mut host, 41).await;
        assert_eq!(grants[0].relay, relay.offer.addr);
        let _pair = pair_and_transfer(grants).await;
        // A full pinned relay must fail even though the built-in relay is configured.
        send(&mut caller, Kind::PinnedRelayRequest, &req).await;
        assert!(!receive::<RelayGrant>(&mut caller, Kind::RelayGrant).await.ok);
        req.relay.clear();
        send(&mut caller, Kind::ResumeRelayRequest, &req).await;
        let resumed = grant(&mut caller, &mut host, 41).await;
        assert_eq!(resumed[0].reason, resumed[1].reason);
        let nonce = resumed[0].reason.strip_prefix("resume-v1:").unwrap();
        let pair_id = u64::from_str_radix(&nonce[..16], 16).unwrap();
        assert_eq!(resumed[0].token, crate::make_relay_token(&signal.cfg.secret, pair_id));
        let restored = resumed.map(|mut g| { g.session = pair_id; g });
        let _restored_pair = pair_and_transfer(restored).await;
        send(&mut caller, Kind::ResumeRelayRequest, &req).await;
        assert!(!receive::<RelayGrant>(&mut caller, Kind::RelayGrant).await.ok);
        approve(&mut caller, &mut host, 42).await;
        let mut replacement = open_signal(&signal, &listener, CALLER).await;
        req.session = 42;
        send(&mut replacement, Kind::ResumeRelayRequest, &req).await;
        assert!(!receive::<RelayGrant>(&mut replacement, Kind::RelayGrant).await.ok);
        builtin.abort();
        worker.abort();
    }).await.unwrap();
}

#[tokio::test]
async fn paired_probe_routes_use_capacity_and_fall_back_within_deadline() {
    time::timeout(Duration::from_secs(10), async {
        let db = memory_db();
        let (fast, fast_worker) = community::test_worker(memory_db(), "fast", [1; 32]).await;
        let (slow, slow_worker) = community::test_worker(memory_db(), "slow", [2; 32]).await;
        assert!(
            fast.reserve(99).await.is_some(),
            "reserve the fastest node's only slot"
        );

        let legacy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let legacy_endpoint = legacy_listener.local_addr().unwrap();
        let cfg = Config {
            public_host: "127.0.0.1".into(),
            relay_port: legacy_endpoint.port(),
            secret: "legacy-fixture".into(),
            ..Config::from_env()
        };
        let legacy_worker =
            tokio::spawn(crate::relay::Relay::new(cfg.clone(), db.clone()).serve(legacy_listener));
        let signal = Signal::with_community_relays(db, cfg, false, vec![fast, slow.clone()]);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut caller = open_signal(&signal, &listener, CALLER).await;
        let mut host = open_signal(&signal, &listener, HOST).await;

        let candidates = approve(&mut caller, &mut host, 1).await;
        assert_eq!(
            candidates.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["fast", "slow"]
        );
        send(
            &mut caller,
            Kind::RelayRequest,
            &RelayRequest {
                session: 1,
                target: HOST.into(),
            },
        )
        .await;
        report(&mut caller, 1, &candidates, 1).await;
        report(&mut host, 1, &candidates, 5).await;
        let grants = grant(&mut caller, &mut host, 1).await;
        assert_eq!(grants[0].relay, slow.offer.addr);
        assert_ne!(grants[0].token, grants[1].token);
        let _active_community = pair_and_transfer(grants).await;

        let candidates = approve(&mut caller, &mut host, 2).await;
        report(&mut caller, 2, &candidates, 1).await;
        report(&mut host, 2, &candidates, 5).await;
        send(
            &mut caller,
            Kind::RelayRequest,
            &RelayRequest {
                session: 2,
                target: HOST.into(),
            },
        )
        .await;
        let grants = grant(&mut caller, &mut host, 2).await;
        assert_eq!(grants[0].relay, legacy_endpoint.to_string());
        assert_eq!(grants[0].token, grants[1].token);
        let _active_legacy = pair_and_transfer(grants).await;

        let began = Instant::now();
        let candidates = approve(&mut caller, &mut host, 3).await;
        report(&mut host, 3, &candidates, 5).await;
        send(
            &mut caller,
            Kind::RelayRequest,
            &RelayRequest {
                session: 3,
                target: HOST.into(),
            },
        )
        .await;
        let grants = time::timeout(
            RELAY_PROBE_WINDOW + Duration::from_secs(1),
            grant(&mut caller, &mut host, 3),
        )
        .await
        .unwrap();
        assert!(began.elapsed() >= RELAY_PROBE_WINDOW);
        assert_eq!(grants[0].relay, legacy_endpoint.to_string());
        pair_and_transfer(grants).await;

        // An automatic history hint uses the legacy message kind but gives the named relay first admission.
        approve(&mut caller, &mut host, 4).await;
        send(&mut caller, Kind::RelayRequest, &PinnedRelayRequest { session:4, target:HOST.into(), relay:legacy_endpoint.to_string() }).await;
        let hinted = grant(&mut caller, &mut host, 4).await;
        assert_eq!(hinted[0].relay, legacy_endpoint.to_string());
        pair_and_transfer(hinted).await;

        for task in [fast_worker, slow_worker, legacy_worker] {
            task.abort();
        }
    })
    .await
    .unwrap();
}
