//! Keep two independent signallers registered. A device query is safe to repeat;
//! a connection request and its authorization are pinned to one socket.
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use qzoj_proto::{nodes::NodeConfig, *};
use qzoj_proto::directory::background::{self, DirectoryRefresh};
use super::signal::{SignalEvent, SignalLink};

const QUERY_TIMEOUT: Duration = Duration::from_secs(14);
const REGISTERED_QUERY_WINDOW: Duration = Duration::from_secs(3);
const RETRY_DELAY: Duration = Duration::from_secs(8);
const ROUTE_LIFETIME: Duration = Duration::from_secs(300);

pub struct SignalClient {
    pub addr: String,
    state: RefCell<Pool>,
}

struct Link {
    generation: u64,
    signal: SignalLink,
}

struct Lookup {
    request: ConnectReq,
    deadline: Instant,
    fallback_at: Instant,
    fallback: Option<mpsc::Receiver<Result<SignalLink, String>>>,
    fallback_started: bool,
    preferred: Option<String>,
    preferred_until: Instant,
    cancel: Arc<AtomicBool>,
    sent: Vec<u64>,
    negative: Vec<u64>,
}

impl Drop for Lookup {
    fn drop(&mut self) { self.cancel.store(true, Ordering::Release); }
}

struct Pool {
    probe_relays: bool,
    preferred: Option<String>,
    config: NodeConfig,
    hello: Hello,
    context: egui::Context,
    directory: Option<DirectoryRefresh>,
    links: Vec<Link>,
    dialing: Option<mpsc::Receiver<Result<SignalLink, String>>>,
    cancel: Arc<AtomicBool>,
    next_dial: Instant,
    generation: u64,
    lookup: Option<Lookup>,
    outgoing: Option<(SessionId, u64)>,
    temporary: Option<u64>,
    routes: HashMap<SessionId, (u64, Instant)>,
    queries: VecDeque<(DeviceId, u64)>,
    events: VecDeque<SignalEvent>,
}

fn configured_nodes(base: &NodeConfig, directory: Option<&DirectoryRefresh>) -> NodeConfig {
    let mut config = base.clone();
    if base.nodes == [crate::net::DEFAULT_SIGNAL] || directory.is_some_and(DirectoryRefresh::is_local) {
        if let Some(manifest) = directory.and_then(DirectoryRefresh::cached) {
            for endpoint in manifest.signals {
                if config.nodes.len() == 16 { break; }
                if !config.nodes.contains(&endpoint) { config.nodes.push(endpoint); }
            }
            if base.nodes.len() == 1 && config.nodes.len() > 1 { config.parallel = true; }
        }
    }
    config
}

fn register(config: &NodeConfig, hello: Hello, context: egui::Context, cancel: &AtomicBool, exclude: &[SocketAddr], probe_relays: bool) -> Result<SignalLink, String> {
    config.select(cancel, |addr, stream| {
        let peer = stream.peer_addr().map_err(|err| err.to_string())?;
        if exclude.contains(&peer) { return Err("同一信令地址已上线".into()); }
        SignalLink::register(addr, stream, hello.clone(), context.clone(), cancel, None, probe_relays)
    })
}

impl SignalClient {
    pub fn connect(config: &NodeConfig, hello: Hello, context: egui::Context, cancel: &AtomicBool, allow_directory: bool, probe_relays: bool) -> Result<Self, String> {
        let config = config.validated()?;
        let directory = if allow_directory { background::configured(crate::store::data_dir().join("signal-directory.json"))
            .unwrap_or_else(|error| { crate::app::log_line(&format!("节点清单配置：{error}")); None })
            .filter(|directory| config.nodes == [crate::net::DEFAULT_SIGNAL] || directory.is_local()) } else { None };
        if let Some(official) = &directory { official.refresh(); }
        let nodes = configured_nodes(&config, directory.as_ref());
        let first = register(&nodes, hello.clone(), context.clone(), cancel, &[], probe_relays)?;
        let addr = first.addr.clone();
        let mut state = Pool {
            config, hello, context, directory, probe_relays, preferred: None,
            links: vec![Link { generation: 1, signal: first }], dialing: None,
            cancel: Arc::new(AtomicBool::new(false)), next_dial: Instant::now(), generation: 1,
            lookup: None, outgoing: None, temporary: None, routes: HashMap::new(), queries: VecDeque::new(), events: VecDeque::new(),
        };
        state.start_standby();
        Ok(Self { addr, state: RefCell::new(state) })
    }

    pub fn prefer_signal(&self, address: Option<String>) { self.state.borrow_mut().preferred = address; }
    pub fn send(&self, message: Msg) { self.state.borrow_mut().send(message); }
    pub fn poll(&self) -> Option<SignalEvent> {
        let mut state = self.state.borrow_mut();
        if state.events.is_empty() { state.poll(); }
        state.events.pop_front()
    }
    pub fn retain_session(&self, session: SessionId) {
        if let Some((_, at)) = self.state.borrow_mut().routes.get_mut(&session) { *at = Instant::now(); }
    }
    pub fn session_address(&self, session: SessionId) -> Option<String> {
        let state = self.state.borrow();
        let generation = state.routes.get(&session)?.0;
        state.links.iter().find(|link| link.generation == generation).map(|link| link.signal.addr.clone())
    }
    pub fn active_address(&self) -> Option<String> {
        self.state.borrow().links.first().map(|link| link.signal.addr.clone())
    }
    pub fn rtt_ms(&self) -> u32 {
        self.state.borrow().links.first().map_or(0, |link| link.signal.rtt_ms())
    }
    pub fn cancel_pending(&self, session: SessionId) {
        let mut state = self.state.borrow_mut();
        if state.lookup.as_ref().is_some_and(|lookup| lookup.request.session == session) { state.lookup = None; }
        for link in &state.links { link.signal.forget(session); }
        if state.outgoing.is_some_and(|(id, _)| id == session) {
            state.outgoing = None;
            if let Some(generation) = state.temporary.take() { state.links.retain(|link| link.generation != generation); }
        }
    }
    pub fn close(&self) { self.state.borrow().cancel.store(true, Ordering::Release); }
}

impl Drop for SignalClient { fn drop(&mut self) { self.close(); } }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::transport::{Conn, Path};
    use std::net::TcpListener;

    fn fixture(online: bool, mut first_query_gate: Option<mpsc::Receiver<()>>) -> (String, mpsc::Receiver<Kind>, mpsc::Sender<()>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (events, receive) = mpsc::channel();
        let (stop, halt) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut conn = loop {
                let (stream, _) = listener.accept().unwrap();
                let mut candidate = Conn::adopt(stream, Path::Unknown);
                if matches!(candidate.recv_timeout(Duration::from_secs(5)), Ok((Kind::Hello, _))) {
                    let _ = candidate.send(&Msg::HelloAck(HelloAck {ok:true, reason:String::new(), server_time:0, observed:None}));
                    break candidate;
                }
                candidate.close();
            };
            while halt.try_recv().is_err() && conn.alive() {
                let Ok((kind, bytes)) = conn.recv_timeout(Duration::from_millis(40)) else { continue };
                let _ = events.send(kind);
                match kind {
                    Kind::Query => {
                        let request = decode::<Query>(&bytes).unwrap();
                        if let Some(gate) = first_query_gate.take() { gate.recv_timeout(Duration::from_secs(15)).unwrap(); }
                        let _ = conn.send(&Msg::QueryAck(QueryAck {id:request.id, online, name:"host".into(), platform:Platform::Windows}));
                    }
                    _ => (),
                }
            }
            conn.close();
        });
        (addr, receive, stop, worker)
    }

    fn poll_until(client: &SignalClient, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            while client.poll().is_some() {}
            assert!(Instant::now() < deadline, "signal condition timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn dual_signals_send_one_approval_and_survive_primary_loss() {
        let (answer, wait_for_answer) = mpsc::channel();
        let (a, a_events, stop_a, a_worker) = fixture(false, None);
        let (b, b_events, stop_b, b_worker) = fixture(true, Some(wait_for_answer));
        let client = SignalClient::connect(&NodeConfig { nodes:vec![a,b.clone()], parallel:true },
            Hello {id:"111111111".into(), name:"controller".into(), platform:Platform::Windows, version:"fixture".into()},
            egui::Context::default(), &AtomicBool::new(false), false, true).unwrap();
        poll_until(&client, || client.state.borrow().links.len() == 2);
        let request = |session| Msg::Connect(ConnectReq {session, target:"222222222".into(), from_name:"controller".into(), from_platform:Platform::Windows, ask_confirm:true, pwd:"fixture".into()});
        let preferred = client.state.borrow().links.iter().find(|link| link.signal.addr == b).unwrap().generation;
        client.prefer_signal(Some(b));
        client.send(request(1));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let kind = b_events.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("preferred node received no query");
            if kind == Kind::Query { break; }
            assert_ne!(kind, Kind::Connect);
        }
        // send() schedules the first query synchronously. Hold its real wire reply while
        // advancing only the history preference deadline, independently of CPU scheduling.
        {
            let mut state = client.state.borrow_mut();
            let lookup = state.lookup.as_mut().unwrap();
            assert_eq!(lookup.sent, [preferred]);
            lookup.preferred_until = Instant::now();
        }
        poll_until(&client, || a_events.try_iter().any(|kind| kind == Kind::Query));
        answer.send(()).unwrap();
        poll_until(&client, || client.state.borrow().outgoing == Some((1, preferred)));
        poll_until(&client, || b_events.try_iter().any(|kind| kind == Kind::Connect));
        stop_a.send(()).unwrap();
        a_worker.join().unwrap();
        poll_until(&client, || client.state.borrow().links.len() == 1);
        client.cancel_pending(1);
        client.send(request(2));
        poll_until(&client, || client.state.borrow().outgoing.is_some_and(|(id,_)| id == 2));
        poll_until(&client, || b_events.try_iter().any(|kind| kind == Kind::Connect));
        stop_b.send(()).unwrap();
        b_worker.join().unwrap();
        assert!(!a_events.try_iter().chain(b_events.try_iter()).any(|kind| kind == Kind::Connect));
    }
}

impl Pool {
    fn start_standby(&mut self) {
        if self.links.len() != 1 || self.dialing.is_some() || Instant::now() < self.next_dial { return; }
        let mut config = configured_nodes(&self.config, self.directory.as_ref());
        config.nodes.retain(|addr| addr != &self.links[0].signal.addr);
        if config.nodes.is_empty() { return; }
        let exclude = [self.links[0].signal.peer_addr];
        let (sender, receiver) = mpsc::channel();
        let probe_relays = self.probe_relays;
        let (hello, ctx, cancel) = (self.hello.clone(), self.context.clone(), self.cancel.clone());
        self.next_dial = Instant::now() + RETRY_DELAY;
        if thread::Builder::new().name("qz-standby-signal".into()).spawn(move || {
            let result = register(&config, hello, ctx.clone(), &cancel, &exclude, probe_relays);
            let _ = sender.send(result);
            ctx.request_repaint();
        }).is_ok() { self.dialing = Some(receiver); }
    }

    fn send_on(&self, generation: u64, message: Msg) {
        if let Some(link) = self.links.iter().find(|link| link.generation == generation) { link.signal.send(message); }
    }

    fn send(&mut self, msg: Msg) {
        match msg {
            Msg::Connect(request) => {
                if self.routes.contains_key(&request.session) || self.lookup.as_ref().is_some_and(|q| q.request.session == request.session) { return; }
                let config = configured_nodes(&self.config, self.directory.as_ref());
                let sole = self.links.iter().find(|link| config.nodes.len() == 1 && config.nodes.contains(&link.signal.addr));
                if let Some(link) = sole { self.connect(link.generation, request); } else {
                    let now = Instant::now();
                    let preferred = self.preferred.take().filter(|addr| config.nodes.contains(addr));
                    self.lookup = Some(Lookup { request, deadline: now + QUERY_TIMEOUT, preferred, preferred_until: now + Duration::from_millis(650),
                        fallback_at: now + REGISTERED_QUERY_WINDOW, fallback: None, fallback_started: false,
                        cancel: Arc::new(AtomicBool::new(false)), sent: Vec::new(), negative: Vec::new() });
                    self.send_queries(now);
                }
            }
            Msg::Answer(ref answer) => if let Some(&(generation, _)) = self.routes.get(&answer.session) { self.send_on(generation, msg); },
            Msg::PreferredRelayRequest(ref request) | Msg::ResumeRelayRequest(ref request) | Msg::PinnedRelayRequest(ref request) => if let Some(&(generation, _)) = self.routes.get(&request.session) { self.send_on(generation, msg); },
            Msg::RelayRequest(ref request) => if let Some(&(generation, _)) = self.routes.get(&request.session) { self.send_on(generation, msg); },
            Msg::DataPortQuery(_) => if let Some((_, generation)) = self.outgoing { self.send_on(generation, msg); },
            Msg::DataPortAck(ref response) => {
                if let Some(index) = self.queries.iter().position(|(id, _)| *id == response.id) {
                    if let Some((_, generation)) = self.queries.remove(index) { self.send_on(generation, msg); }
                }
            }
            _ => if let Some(link) = self.links.first() { link.signal.send(msg); },
        }
    }

    fn send_queries(&mut self, now: Instant) {
        let Some(lookup) = &mut self.lookup else { return };
        let configured = configured_nodes(&self.config, self.directory.as_ref());
        if now >= lookup.preferred_until || self.links.iter().any(|l| Some(&l.signal.addr) == lookup.preferred.as_ref() && lookup.negative.contains(&l.generation)) { lookup.preferred = None; }
        let parallel = configured.parallel;
        if !parallel && lookup.sent.iter().any(|generation| !lookup.negative.contains(generation)) { return; }
        for link in &self.links {
            if lookup.preferred.as_ref().is_some_and(|addr| addr != &link.signal.addr) { continue; }
            if lookup.sent.contains(&link.generation) || !configured.nodes.contains(&link.signal.addr) { continue; }
            lookup.sent.push(link.generation);
            link.signal.send(Msg::Query(Query { id: lookup.request.target.clone() }));
            if !parallel { break; }
        }
    }

    fn connect(&mut self, generation: u64, request: ConnectReq) {
        self.routes.insert(request.session, (generation, Instant::now()));
        self.outgoing = Some((request.session, generation));
        self.send_on(generation, Msg::Connect(request));
    }

    fn poll(&mut self) {
        if let Some(directory) = &self.directory { directory.refresh(); }
        if let Some(receiver) = &self.dialing {
            match receiver.try_recv() {
                Ok(Ok(signal)) => {
                    self.dialing = None;
                    self.generation += 1;
                    self.links.push(Link { generation: self.generation, signal });
                }
                Err(mpsc::TryRecvError::Empty) => (),
                _ => self.dialing = None,
            }
        }
        let mut received = Vec::new();
        for link in &self.links {
            for _ in 0..64 {
                let Some(event) = link.signal.poll() else { break };
                received.push((link.generation, event));
            }
        }
        self.routes.retain(|session, (_, at)| self.outgoing.is_some_and(|(id, _)| id == *session) || at.elapsed() < ROUTE_LIFETIME);
        for (source, event) in received { self.route_event(source, event); }
        let configured = configured_nodes(&self.config, self.directory.as_ref());
        let had_links = !self.links.is_empty();
        self.links.retain(|link| configured.nodes.contains(&link.signal.addr)
            || self.routes.values().any(|(source, _)| *source == link.generation));
        if had_links && self.links.is_empty() { self.events.push_back(SignalEvent::Lost("信令节点清单已失效".into())); }
        self.start_standby();
        self.send_queries(Instant::now());
        self.poll_fallback();
        if self.lookup.as_ref().is_some_and(|q| Instant::now() >= q.deadline ||
            (q.fallback_started && q.fallback.is_none() && self.links.len() >= 2
                && self.links.iter().all(|link| q.negative.contains(&link.generation)))) {
            let lookup = self.lookup.take().unwrap();
            self.events.push_back(SignalEvent::AnswerBack(AnswerBack {
                session: lookup.request.session, accept: false, reason: "在可用信令节点未找到对方".into(),
                peer_name: String::new(), peer_platform: Platform::Unknown, candidates: Vec::new(),
            }));
        }
    }

    fn poll_fallback(&mut self) {
        let Some(lookup) = &mut self.lookup else { return };
        if let Some(receiver) = &lookup.fallback {
            match receiver.try_recv() {
                Ok(Ok(signal)) => {
                    let request = self.lookup.take().unwrap().request.clone();
                    self.generation += 1;
                    self.temporary = Some(self.generation);
                    self.links.push(Link { generation: self.generation, signal });
                    self.connect(self.generation, request);
                }
                Err(mpsc::TryRecvError::Empty) => (),
                _ => { lookup.fallback = None; lookup.preferred = None; }
            }
            return;
        }
        if lookup.fallback_started || self.dialing.is_some() { return; }
        let all_negative = self.links.len() >= 2 && self.links.iter().all(|link| lookup.negative.contains(&link.generation));
        let first = lookup.preferred.as_ref().filter(|addr| !self.links.iter().any(|l| &l.signal.addr == *addr));
        if first.is_none() && !all_negative && Instant::now() < lookup.fallback_at { return; }
        lookup.fallback_started = first.is_none();
        let mut config = configured_nodes(&self.config, self.directory.as_ref());
        config.nodes.retain(|addr| !self.links.iter().any(|link| link.signal.addr == *addr));
        if let Some(address) = first { config.nodes.retain(|addr| addr == address); }
        if config.nodes.is_empty() || (!config.parallel && !all_negative && first.is_none()) { return; }
        let exclude: Vec<_> = self.links.iter().map(|link| link.signal.peer_addr).collect();
        let (hello, ctx, cancel) = (self.hello.clone(), self.context.clone(), lookup.cancel.clone());
        let probe_relays = self.probe_relays;
        let target = lookup.request.target.clone();
        let (sender, receiver) = mpsc::channel();
        if thread::Builder::new().name("qz-search-signal".into()).spawn(move || {
            let result = config.select(&cancel, |addr, stream| {
                if stream.peer_addr().is_ok_and(|peer| exclude.contains(&peer)) { return Err("同一信令地址已上线".into()); }
                SignalLink::register(addr, stream, hello.clone(), ctx.clone(), &cancel, Some(&target), probe_relays)
            });
            let _ = sender.send(result);
            ctx.request_repaint();
        }).is_ok() { lookup.fallback = Some(receiver); }
    }

    fn route_event(&mut self, source: u64, event: SignalEvent) {
        let configured = configured_nodes(&self.config, self.directory.as_ref());
        let eligible = self.links.iter().any(|link| link.generation == source && configured.nodes.contains(&link.signal.addr));
        match event {
            SignalEvent::Incoming(ref incoming) => {
                if !eligible { return; }
                if self.routes.contains_key(&incoming.session) || self.routes.len() >= 512 { return; }
                self.routes.insert(incoming.session, (source, Instant::now()));
            }
            SignalEvent::Online(ack) => {
                if let Some(lookup) = &mut self.lookup {
                    if eligible && lookup.request.target == ack.id && lookup.sent.contains(&source) {
                        if ack.online {
                            let request = self.lookup.take().unwrap().request.clone();
                            self.connect(source, request);
                        } else if !lookup.negative.contains(&source) { lookup.negative.push(source); }
                    }
                }
                return;
            }
            SignalEvent::Lost(ref reason) => {
                self.links.retain(|link| link.generation != source);
                if self.links.is_empty() { self.events.push_back(event); return; }
                if let Some(lookup) = &mut self.lookup { lookup.negative.push(source); }
                if self.outgoing.is_some_and(|(_, generation)| source == generation) {
                    self.events.push_back(SignalEvent::RouteLost(reason.clone()));
                }
                self.next_dial = Instant::now();
                return;
            }
            SignalEvent::Ready { .. } if self.links.first().map(|link| link.generation) != Some(source) => return,
            SignalEvent::DataPortQuery(ref query, _) => {
                if self.queries.len() >= 128 { self.queries.pop_front(); }
                self.queries.push_back((query.id.clone(), source));
            }
            SignalEvent::DataPortAck(_) if self.outgoing.map(|(_, generation)| generation) != Some(source) => return,
            SignalEvent::AnswerBack(ref reply) if self.routes.get(&reply.session).map(|r| r.0) != Some(source) => return,
            SignalEvent::RelayGrant(ref grant) if self.routes.get(&grant.session).map(|r| r.0) != Some(source) => return,
            _ => (),
        }
        self.events.push_back(event);
    }
}
