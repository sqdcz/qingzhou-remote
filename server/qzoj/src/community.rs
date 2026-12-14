//! Trusted community relays. Each relay owns its capacity, key and usage ledger.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use qzoj_proto::{
    decode, serialize, Kind, RelayAuthAck, RelayAuthReq, RelayProbeCandidate, SessionId,
};
use serde::Deserialize;
use sha2::Sha256;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::time::{self, Instant};

use crate::{db::Db, log, net::Framed, Config};

const MAX_COMMUNITY_RELAYS: usize = 256;
const TICKET_TTL: u64 = 30;
const PAIR_TIMEOUT: Duration = Duration::from_secs(20);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const HANDSHAKE_FRAME_LIMIT: usize = 1024;
const RECORD_INTERVAL: Duration = Duration::from_secs(2);
const MAX_SESSION_BYTES: u64 = 200 * 1024 * 1024 * 1024;

type RelayMac = Hmac<Sha256>;
type RelayKey = [u8; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Claim {
    session: SessionId,
    nonce: [u8; 16],
    expires: u64,
}

#[derive(Clone)]
pub(crate) struct Candidate {
    pub offer: RelayProbeCandidate,
    key: RelayKey,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateConfig {
    id: String,
    addr: String,
    key: String,
}

pub(crate) fn configured_candidates() -> Result<Vec<Candidate>, String> {
    let Some(path) = std::env::var_os("QZOJ_COMMUNITY_RELAYS") else {
        return Ok(Vec::new());
    };
    let document =
        std::fs::read(path).map_err(|e| format!("读取 QZOJ_COMMUNITY_RELAYS 失败：{e}"))?;
    parse_candidates(&document)
}

pub(crate) fn parse_candidates(document: &[u8]) -> Result<Vec<Candidate>, String> {
    let config: Vec<CandidateConfig> = serde_json::from_slice(document)
        .map_err(|e| format!("QZOJ_COMMUNITY_RELAYS 格式无效（第 {} 行）", e.line()))?;
    if config.len() > MAX_COMMUNITY_RELAYS {
        return Err(format!("社区中继最多配置 {MAX_COMMUNITY_RELAYS} 个"));
    }
    let mut ids = HashSet::new();
    let mut keys = HashSet::new();
    let mut addresses = HashSet::new();
    config
        .into_iter()
        .map(|item| {
            let (host, port) = qzoj_proto::endpoint::parse(&item.addr, None)
                .ok_or("社区中继必须配置有效的主机和端口")?;
            let addr = format!("{host}:{port}");
            let key = parse_key(&item.key)?;
            if !valid_id(&item.id)
                || !ids.insert(item.id.clone())
                || !keys.insert(key)
                || !addresses.insert(addr.to_ascii_lowercase())
            {
                return Err("社区中继的 ID、地址及密钥必须有效且互不重复".into());
            }
            Ok(Candidate {
                offer: RelayProbeCandidate { id: item.id, addr },
                key,
            })
        })
        .collect()
}

pub(crate) struct Settings {
    id: String,
    key: RelayKey,
    max_sessions: usize,
    max_kbps: u32,
}

impl Settings {
    pub(crate) fn from_env() -> Result<Option<Self>, String> {
        let id = std::env::var("QZOJ_RELAY_ID");
        let key = std::env::var("QZOJ_RELAY_KEY");
        match (id, key) {
            (Err(std::env::VarError::NotPresent), Err(std::env::VarError::NotPresent)) => Ok(None),
            (Ok(id), Ok(key)) if valid_id(&id) => Ok(Some(Self {
                id,
                key: parse_key(&key)?,
                max_sessions: positive_value("QZOJ_RELAY_MAX_SESSIONS", 64)? as usize,
                max_kbps: positive_value("QZOJ_RELAY_MAX_KBPS", 100_000)?,
            })),
            _ => Err("社区中继需同时配置有效的 QZOJ_RELAY_ID 和 QZOJ_RELAY_KEY".into()),
        }
    }
}

fn positive_value(name: &str, default: u32) -> Result<u32, String> {
    match std::env::var(name) {
        Ok(raw) => raw
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("{name} 必须是正整数")),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(e) => Err(format!("{name} 无效：{e}")),
    }
}

fn valid_id(id: &str) -> bool {
    (1..=48).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn parse_key(text: &str) -> Result<RelayKey, String> {
    let mut key = [0; 32];
    hex::decode_to_slice(text, &mut key).map_err(|_| "社区中继密钥必须是 64 位十六进制")?;
    if key == [0; 32] {
        return Err("社区中继密钥不能为全零".into());
    }
    Ok(key)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Copy)]
enum Scope {
    Reserve,
    Reserved,
    Initiator,
    Host,
}

impl Scope {
    fn tag(self) -> &'static str {
        match self {
            Self::Reserve => "reserve",
            Self::Reserved => "reserved",
            Self::Initiator => "initiator",
            Self::Host => "host",
        }
    }
}

fn mac(key: &RelayKey, id: &str, scope: Scope, claim: Claim) -> RelayMac {
    let mut mac = RelayMac::new_from_slice(key).expect("HMAC accepts 32-byte keys");
    mac.update(b"qzoj-community-relay-v1\0");
    mac.update(scope.tag().as_bytes());
    mac.update(b"\0");
    mac.update(id.as_bytes());
    mac.update(b"\0");
    mac.update(&claim.session.to_be_bytes());
    mac.update(&claim.nonce);
    mac.update(&claim.expires.to_be_bytes());
    mac
}

fn token(key: &RelayKey, id: &str, scope: Scope, claim: Claim) -> String {
    let signature = mac(key, id, scope, claim).finalize().into_bytes();
    format!(
        "{}:{}:{}:{}",
        scope.tag(),
        hex::encode(claim.nonce),
        claim.expires,
        hex::encode(signature)
    )
}

fn verify(key: &RelayKey, id: &str, scope: Scope, session: SessionId, text: &str) -> Option<Claim> {
    let mut fields = text.split(':');
    if fields.next()? != scope.tag() {
        return None;
    }
    let mut nonce = [0; 16];
    hex::decode_to_slice(fields.next()?, &mut nonce).ok()?;
    let expires: u64 = fields.next()?.parse().ok()?;
    let remaining = expires.checked_sub(now())?;
    if !(1..=TICKET_TTL).contains(&remaining) {
        return None;
    }
    let mut signature = [0; 32];
    hex::decode_to_slice(fields.next()?, &mut signature).ok()?;
    if fields.next().is_some() {
        return None;
    }
    let claim = Claim {
        session,
        nonce,
        expires,
    };
    mac(key, id, scope, claim).verify_slice(&signature).ok()?;
    Some(claim)
}

impl Candidate {
    /// Reserve one slot before issuing the pair of client tickets.
    pub(crate) async fn reserve(&self, session: SessionId) -> Option<[String; 2]> {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).ok()?;
        let claim = Claim {
            session,
            nonce,
            expires: now() + TICKET_TTL,
        };
        let mut relay = Framed::new(TcpStream::connect(&self.offer.addr).await.ok()?);
        let req = RelayAuthReq {
            session,
            token: token(&self.key, &self.offer.id, Scope::Reserve, claim),
            initiator: false,
        };
        relay.write(Kind::RelayAuth, &serialize(&req)).await.ok()?;
        let (Kind::RelayAuth, data) = relay.read_limited(HANDSHAKE_FRAME_LIMIT).await.ok()?? else {
            return None;
        };
        let ack: RelayAuthAck = decode(&data).ok()?;
        if !ack.ok
            || ack.waiting
            || verify(
                &self.key,
                &self.offer.id,
                Scope::Reserved,
                session,
                &ack.reason,
            ) != Some(claim)
        {
            return None;
        }
        Some(
            [Scope::Initiator, Scope::Host]
                .map(|scope| token(&self.key, &self.offer.id, scope, claim)),
        )
    }
}

struct Registry {
    max_sessions: usize,
    slots: Mutex<HashMap<Claim, Slot>>,
}

enum Slot {
    Reserved,
    Waiting {
        initiator: bool,
        partner: oneshot::Sender<Framed>,
    },
    Active,
    Closed,
}

enum Arrival {
    First(oneshot::Receiver<Framed>, SlotLease),
    Second(oneshot::Sender<Framed>),
}

struct SlotLease {
    registry: Arc<Registry>,
    claim: Claim,
}

impl Drop for SlotLease {
    fn drop(&mut self) {
        self.registry
            .slots
            .lock()
            .unwrap()
            .insert(self.claim, Slot::Closed);
    }
}

impl Registry {
    fn reserve(&self, claim: Claim) -> bool {
        let now = now();
        if claim.expires <= now {
            return false;
        }
        let mut slots = self.slots.lock().unwrap();
        slots.retain(|claim, slot| {
            claim.expires > now || matches!(slot, Slot::Waiting { .. } | Slot::Active)
        });
        if let Some(slot) = slots.get(&claim) {
            return matches!(slot, Slot::Reserved);
        }
        if slots
            .values()
            .filter(|slot| !matches!(slot, Slot::Closed))
            .count()
            >= self.max_sessions
        {
            return false;
        }
        slots.insert(claim, Slot::Reserved);
        true
    }

    fn join(self: &Arc<Self>, claim: Claim, initiator: bool) -> Option<Arrival> {
        if claim.expires <= now() {
            return None;
        }
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.get_mut(&claim)?;
        match slot {
            Slot::Reserved => {
                let (send, receive) = oneshot::channel();
                *slot = Slot::Waiting {
                    initiator,
                    partner: send,
                };
                Some(Arrival::First(
                    receive,
                    SlotLease {
                        registry: self.clone(),
                        claim,
                    },
                ))
            }
            Slot::Waiting {
                initiator: first, ..
            } if *first != initiator => {
                let Slot::Waiting { partner, .. } = std::mem::replace(slot, Slot::Active) else {
                    unreachable!()
                };
                Some(Arrival::Second(partner))
            }
            _ => None,
        }
    }
}

struct Worker {
    id: String,
    key: RelayKey,
    db: Db,
    registry: Arc<Registry>,
    bandwidth: Bandwidth,
}

pub(crate) async fn run(cfg: Config, db: Db, settings: Settings) -> Result<(), String> {
    let addr = crate::net::endpoint(&cfg.listen_host, cfg.relay_port);
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| crate::net::bind_error("社区中继端口", &addr, cfg.relay_port, "QZOJ_RELAY_PORT", &e))?;
    let worker = Arc::new(Worker::new(db, settings)?);
    log::info(&format!("社区中继 {} 监听 {addr}", worker.id));
    worker.serve(listener).await
}

impl Worker {
    fn new(db: Db, settings: Settings) -> Result<Self, String> {
        db.lock()
            .unwrap()
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS community_relay_usage (
                relay_id TEXT NOT NULL, sid TEXT NOT NULL, allocation TEXT NOT NULL,
                started_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, ended_at INTEGER,
                initiator_to_host INTEGER NOT NULL, host_to_initiator INTEGER NOT NULL,
                PRIMARY KEY (relay_id, sid, allocation)
            )",
            )
            .map_err(|e| format!("初始化社区中继计量失败：{e}"))?;
        Ok(Self {
            id: settings.id,
            key: settings.key,
            db,
            registry: Arc::new(Registry {
                max_sessions: settings.max_sessions,
                slots: Mutex::new(HashMap::new()),
            }),
            bandwidth: Bandwidth::new(settings.max_kbps),
        })
    }

    async fn serve(self: Arc<Self>, listener: TcpListener) -> Result<(), String> {
        let handshakes = Arc::new(Semaphore::new(128));
        loop {
            let (sock, from) = match listener.accept().await {
                Ok(connection) => connection,
                Err(error) => {
                    log::warn(&format!("社区中继接受连接失败：{error}"));
                    time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let Ok(permit) = handshakes.clone().try_acquire_owned() else {
                continue;
            };
            let this = self.clone();
            tokio::spawn(async move {
                if let Err(error) = this.handle(sock, permit).await {
                    log::debug(&format!("社区中继连接 {from} 结束：{error}"));
                }
            });
        }
    }

    async fn handle(&self, sock: TcpStream, permit: OwnedSemaphorePermit) -> Result<(), String> {
        let _ = sock.set_nodelay(true);
        let mut conn = Framed::new(sock);
        let Some((kind, payload)) =
            time::timeout(HANDSHAKE_TIMEOUT, conn.read_limited(HANDSHAKE_FRAME_LIMIT))
                .await
                .map_err(|_| "社区中继握手超时")??
        else {
            return Ok(());
        };
        if kind == Kind::RelayProbe && payload.len() == 8 {
            return time::timeout(HANDSHAKE_TIMEOUT, conn.write(kind, &payload))
                .await
                .map_err(|_| "社区中继探测超时")?;
        }
        if kind != Kind::RelayAuth {
            return Err("首条消息必须是社区中继探测或鉴权".into());
        }
        let req: RelayAuthReq = decode(&payload)?;
        if !req.initiator && req.token.starts_with("reserve:") {
            let claim = verify(&self.key, &self.id, Scope::Reserve, req.session, &req.token);
            let response = claim
                .filter(|claim| self.registry.reserve(*claim))
                .map(|claim| token(&self.key, &self.id, Scope::Reserved, claim));
            let ok = response.is_some();
            return Self::ack(
                &mut conn,
                ok,
                false,
                response.unwrap_or_else(|| "社区中继无法接纳会话".into()),
            )
            .await;
        }

        let scope = if req.initiator {
            Scope::Initiator
        } else {
            Scope::Host
        };
        let Some(claim) = verify(&self.key, &self.id, scope, req.session, &req.token) else {
            return Self::ack(&mut conn, false, false, "社区中继令牌无效".into()).await;
        };
        let Some(arrival) = self.registry.join(claim, req.initiator) else {
            return Self::ack(&mut conn, false, false, "社区中继预留已用或过期".into()).await;
        };
        drop(permit);
        match arrival {
            Arrival::Second(partner) => partner.send(conn).map_err(|_| "等待方已断开".into()),
            Arrival::First(partner, _lease) => {
                Self::ack(&mut conn, true, true, String::new()).await?;
                let remaining =
                    Duration::from_secs(claim.expires.saturating_sub(now())).min(PAIR_TIMEOUT);
                let mut peer = tokio::select! {
                    biased;
                    result = partner => result.map_err(|_| "另一端已断开")?,
                    _ = conn.read_limited(HANDSHAKE_FRAME_LIMIT) => return Err("等待方提前断开或发送数据".into()),
                    _ = time::sleep(remaining) => return Err("等待社区中继另一端超时".into()),
                };
                let started = now();
                self.record(claim, started, 0, 0, false).await?;
                let ready = async {
                    Self::ack(&mut conn, true, false, String::new()).await?;
                    Self::ack(&mut peer, true, false, String::new()).await
                }
                .await;
                if let Err(error) = ready {
                    self.record(claim, started, 0, 0, true).await?;
                    return Err(error);
                }
                let (initiator, host) = if req.initiator {
                    (conn, peer)
                } else {
                    (peer, conn)
                };
                self.forward(claim, started, initiator.into_stream(), host.into_stream())
                    .await
            }
        }
    }

    async fn ack(conn: &mut Framed, ok: bool, waiting: bool, reason: String) -> Result<(), String> {
        let packet = serialize(&RelayAuthAck {
            ok,
            reason,
            waiting,
        });
        time::timeout(HANDSHAKE_TIMEOUT, conn.write(Kind::RelayAuth, &packet))
            .await
            .map_err(|_| "社区中继应答超时")?
    }

    async fn forward(
        &self,
        claim: Claim,
        started: u64,
        initiator: TcpStream,
        host: TcpStream,
    ) -> Result<(), String> {
        let (initiator_read, initiator_write) = initiator.into_split();
        let (host_read, host_write) = host.into_split();
        let up = AtomicU64::new(0);
        let down = AtomicU64::new(0);
        let mut ticker = time::interval_at(Instant::now() + RECORD_INTERVAL, RECORD_INTERVAL);
        ticker.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
        let result = {
            let transfer = async {
                tokio::try_join!(
                    self.bandwidth.copy(initiator_read, host_write, &up),
                    self.bandwidth.copy(host_read, initiator_write, &down),
                )
            };
            tokio::pin!(transfer);
            loop {
                tokio::select! {
                    result = &mut transfer => break result.map(|_| ()),
                    _ = ticker.tick() => {
                        let (up, down) = (up.load(Ordering::Relaxed), down.load(Ordering::Relaxed));
                        if let Err(error) = self.record(claim, started, up, down, false).await {
                            log::warn(&format!("社区中继计量暂未写入：{error}"));
                        }
                        if up + down >= MAX_SESSION_BYTES { break Ok(()); }
                    }
                }
            }
        };
        self.record(
            claim,
            started,
            up.load(Ordering::Relaxed),
            down.load(Ordering::Relaxed),
            true,
        )
        .await?;
        result.map_err(|e| e.to_string())
    }

    async fn record(
        &self,
        claim: Claim,
        started: u64,
        up: u64,
        down: u64,
        finished: bool,
    ) -> Result<(), String> {
        let db = self.db.clone();
        let id = self.id.clone();
        tokio::task::spawn_blocking(move || {
            let updated = now() as i64;
            let ended = finished.then_some(updated);
            db.lock().unwrap().execute(
                "INSERT INTO community_relay_usage
                   (relay_id,sid,allocation,started_at,updated_at,ended_at,initiator_to_host,host_to_initiator)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT (relay_id,sid,allocation) DO UPDATE SET updated_at=excluded.updated_at,
                   ended_at=excluded.ended_at, initiator_to_host=excluded.initiator_to_host,
                   host_to_initiator=excluded.host_to_initiator",
                rusqlite::params![id, claim.session.to_string(), hex::encode(claim.nonce), started as i64,
                    updated, ended, up as i64, down as i64],
            ).map_err(|e| e.to_string())?;
            Ok(())
        }).await.map_err(|e| e.to_string())?
    }
}

struct Bandwidth {
    bytes_per_second: u64,
    next_write: Mutex<Instant>,
}

impl Bandwidth {
    fn new(kbps: u32) -> Self {
        Self {
            bytes_per_second: u64::from(kbps) * 1000 / 8,
            next_write: Mutex::new(Instant::now()),
        }
    }

    // Serializing reservations gives all streams and both directions one aggregate budget.
    fn schedule(&self, bytes: usize) -> Instant {
        let mut next = self.next_write.lock().unwrap();
        *next = (*next).max(Instant::now())
            + Duration::from_nanos((bytes as u64 * 1_000_000_000).div_ceil(self.bytes_per_second));
        *next
    }

    async fn copy<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
        &self,
        mut reader: R,
        mut writer: W,
        counter: &AtomicU64,
    ) -> std::io::Result<()> {
        let chunk_size = (self.bytes_per_second / 20).clamp(1, 16 * 1024) as usize;
        let mut buf = vec![0; chunk_size];
        loop {
            let bytes = reader.read(&mut buf).await?;
            if bytes == 0 {
                return writer.shutdown().await;
            }
            time::sleep_until(self.schedule(bytes)).await;
            let mut remaining = &buf[..bytes];
            while !remaining.is_empty() {
                let written = writer.write(remaining).await?;
                if written == 0 {
                    return Err(std::io::ErrorKind::WriteZero.into());
                }
                counter.fetch_add(written as u64, Ordering::Relaxed);
                remaining = &remaining[written..];
            }
        }
    }
}

#[cfg(test)]
pub(crate) async fn test_worker(
    db: Db,
    id: &str,
    key: RelayKey,
) -> (Candidate, tokio::task::JoinHandle<Result<(), String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let settings = Settings {
        id: id.to_owned(),
        key,
        max_sessions: 1,
        max_kbps: 800,
    };
    let worker = Arc::new(Worker::new(db, settings).unwrap());
    let candidate = Candidate {
        offer: RelayProbeCandidate {
            id: id.to_owned(),
            addr,
        },
        key,
    };
    (candidate, tokio::spawn(worker.serve(listener)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tickets_bind_relay_role_session_and_deadline() {
        let key = [7; 32];
        let claim = Claim {
            session: 17,
            nonce: [3; 16],
            expires: now() + 20,
        };
        let ticket = token(&key, "near", Scope::Initiator, claim);
        assert_eq!(
            verify(&key, "near", Scope::Initiator, 17, &ticket),
            Some(claim)
        );
        assert_eq!(
            verify(&[8; 32], "near", Scope::Initiator, 17, &ticket),
            None
        );
        assert_eq!(verify(&key, "other", Scope::Initiator, 17, &ticket), None);
        assert_eq!(verify(&key, "near", Scope::Host, 17, &ticket), None);
        assert_eq!(verify(&key, "near", Scope::Reserve, 17, &ticket), None);
        assert_eq!(verify(&key, "near", Scope::Initiator, 18, &ticket), None);
        let expired = Claim {
            expires: now(),
            ..claim
        };
        let expired_ticket = token(&key, "near", Scope::Initiator, expired);
        assert_eq!(
            verify(&key, "near", Scope::Initiator, 17, &expired_ticket),
            None
        );
    }

    #[test]
    fn aggregate_bandwidth_reservations_share_one_schedule() {
        let budget = Bandwidth::new(800);
        let first = budget.schedule(1000);
        let second = budget.schedule(2000);
        assert!(second >= first + Duration::from_millis(20));
    }

    async fn ack(conn: &mut Framed) -> RelayAuthAck {
        let (kind, body) = conn.read().await.unwrap().unwrap();
        assert_eq!(kind, Kind::RelayAuth);
        decode(&body).unwrap()
    }

    async fn authenticate(
        address: &str,
        sid: SessionId,
        token: String,
        initiator: bool,
    ) -> (Framed, RelayAuthAck) {
        let mut conn = Framed::new(TcpStream::connect(address).await.unwrap());
        conn.write(
            Kind::RelayAuth,
            &serialize(&RelayAuthReq {
                session: sid,
                token,
                initiator,
            }),
        )
        .await
        .unwrap();
        let response = ack(&mut conn).await;
        (conn, response)
    }

    #[tokio::test]
    async fn community_worker_enforces_capacity_and_meters_forwarded_bytes() {
        time::timeout(Duration::from_secs(6), async {
            let db = crate::db::open(std::path::Path::new(":memory:"), false).unwrap();
            let (candidate, task) = test_worker(db.clone(), "test-relay", [7; 32]).await;
            let address = candidate.offer.addr.clone();

            let mut probe = Framed::new(TcpStream::connect(&address).await.unwrap());
            probe.write(Kind::RelayProbe, &serialize(&42u64)).await.unwrap();
            assert_eq!(probe.read().await.unwrap(), Some((Kind::RelayProbe, serialize(&42u64))));
            assert!(probe.read().await.unwrap().is_none());

            let sid = u64::MAX;
            let [caller_token, host_token] = candidate.reserve(sid).await.unwrap();
            assert!(candidate.reserve(5).await.is_none(), "an unused reservation owns capacity");
            let legacy_token = crate::make_relay_token("qingzhou-dev-secret-change-me", sid);
            assert!(!authenticate(&address, sid, legacy_token, true).await.1.ok);
            assert!(!authenticate(&address, sid, caller_token.clone(), false).await.1.ok);
            let (mut host, host_waiting) = authenticate(&address, sid, host_token.clone(), false).await;
            assert!(host_waiting.ok && host_waiting.waiting);
            assert!(!authenticate(&address, sid, host_token, false).await.1.ok);
            let (caller, caller_ready) = authenticate(&address, sid, caller_token.clone(), true).await;
            assert!(caller_ready.ok && !caller_ready.waiting);
            assert!(ack(&mut host).await.ok);
            assert!(candidate.reserve(5).await.is_none(), "a forwarding session owns capacity");

            let mut caller = caller.into_stream();
            let mut host = host.into_stream();
            caller.write_all(b"caller bytes").await.unwrap();
            let mut received = [0; 12];
            host.read_exact(&mut received).await.unwrap();
            assert_eq!(&received, b"caller bytes");
            host.write_all(b"host bytes").await.unwrap();
            let mut received = [0; 10];
            caller.read_exact(&mut received).await.unwrap();
            assert_eq!(&received, b"host bytes");
            caller.shutdown().await.unwrap();
            host.shutdown().await.unwrap();
            assert!(!authenticate(&address, sid, caller_token, true).await.1.ok);

            loop {
                if candidate.reserve(5).await.is_some() { break; }
                time::sleep(Duration::from_millis(10)).await;
            }
            let usage = db.lock().unwrap().query_row(
                "SELECT sid, initiator_to_host, host_to_initiator, ended_at IS NOT NULL FROM community_relay_usage",
                [], |row| Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?, row.get::<_, u64>(2)?, row.get::<_, bool>(3)?)),
            ).unwrap();
            assert_eq!(usage, (sid.to_string(), 12, 10, true));
            task.abort();
        }).await.unwrap();
    }
}
