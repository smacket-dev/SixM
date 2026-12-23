//! SixM: encoded simulation of N clients against one server, with no sockets.
//!
//! ```text
//! cargo run --release -p revived-server --example scale -- [--clients 2,4,8,16] [--seconds 30] [--scoped]
//!     [--radius 1000] [--hysteresis 100] [--distant-ms 200] [--old-client]
//!     [--layout clustered|dispersed|groups] [--loss FRACTION] [--seed N]
//!     [--snapshot-budget] [--motion circle|busy]
//!     [--latency-ms 0] [--jitter-ms 0] [--chat 0] [--long-minutes 0 --window-minutes 10]
//! ```
//! Every packet is encoded and decoded, and its encoded size is counted. Time is simulated at the
//! server's tick rate; only `Server::handle` and `Server::tick` are timed on the wall clock. Each
//! client walks a 10 m circle. `clustered` (default) puts every circle at the origin; `dispersed`
//! puts them 2 km apart, beyond the 1 km focus radius of `scoped_sync`; `groups` clusters
//! clients in fours, 2 km apart. `--loss` drops that fraction of packets in both directions,
//! repeatably for a `--seed`. The worst snapshot gap is the longest time any client went without
//! a snapshot of any other client during the measured window. Two recoveries are measured
//! in simulated time: one client's link drops every packet for 3 s, and later one client restarts
//! from a new port under the same name (takeover). Recovery ends when that client has a snapshot
//! of everyone and everyone has a snapshot of it, all taken after the outage ended.
//!
//! Streaming (SixM v0.2, protocol 4): with `--scoped`, `--radius`, `--hysteresis` and `--distant-ms` set the
//! server's `stream_radius`, `stream_hysteresis` and `distant_interval_ms`. Every client draws every other
//! player 20 times a second through an `InterpBuffer` tuned by the server's stream events, as the game
//! client does; "Frozen" is the share of draws of streamed-out players that held one still because its samples ran
//! out. `--old-client` keeps every buffer at the streamed-in settings (100 ms delay, 250 ms extrapolation),
//! as clients before protocol 4 drew everyone.
//!
//! Network: with `--latency-ms` or `--jitter-ms`, every datagram that is not lost arrives after the
//! latency plus a uniform 0..jitter delay, so jitter also reorders; recovery then includes round
//! trips. Without either, packets are handled the moment they are sent, as before.
//!
//! Reliable traffic: `--chat S` makes every client send one reliable chat line every S seconds.
//! A reliable event rides in every packet on its link until a packet carrying it is acked.
//! "Reliable first" counts each event's bytes the first time its link sends it; "reliable resent"
//! counts every later copy, whether or not the earlier one was lost.
//!
//! Server busy time is `Server::handle`, `Server::tick`, and encoding what the server sends, as a
//! share of one core. `--long-minutes M` runs each client count for M simulated minutes and prints
//! one row per `--window-minutes` window: tick time, busy time, traffic, and the process's live
//! heap (counted by this example's allocator, server and clients together) and resident memory
//! (Linux only).

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use revived_net::proto::{welcome_fit, Event, Message, MoveMode, Packet, PlayerState, VehicleState, MAX_NAME, MAX_PACKET, MAX_PLAYERS, PROTO};
use revived_net::stream::StreamView;
use revived_net::{seq_newer, ClientConfig, ClientLink, InterpBuffer, LinkEvent, SampleKind};
use revived_server::perf::{QueueDepth, QueueWindow};
use revived_server::{Config, Server, Streaming, TICK_US};

const V: [u16; 3] = [0, 0, 91];

/// Counts live heap bytes so long runs can show whether memory settles.
struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards every call to `System` unchanged and only adds relaxed counter updates, which
// never allocate. The layouts passed through are the caller's, as `GlobalAlloc` requires.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: AllocLayout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let now = LIVE.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(now, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: AllocLayout) {
        unsafe { System.dealloc(p, l) };
        LIVE.fetch_sub(l.size(), Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: AllocLayout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            LIVE.fetch_sub(l.size(), Relaxed);
            let now = LIVE.fetch_add(new, Relaxed) + new;
            PEAK.fetch_max(now, Relaxed);
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// Resident set size in bytes, where the OS reports it without extra dependencies.
fn rss() -> Option<usize> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: usize = s.lines().find(|l| l.starts_with("VmRSS:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

#[derive(Clone, Copy)]
struct Opts {
    scoped: bool,
    layout: Layout,
    /// Fraction of packets dropped at random in each direction.
    loss: f64,
    seed: u64,
    latency_us: u64,
    jitter_us: u64,
    chat_every_us: u64,
    streaming: Streaming,
    old_client: bool,
    snapshot_budget: bool,
    motion: Motion,
}

struct Client {
    link: ClientLink,
    addr: SocketAddr,
    id: Option<u8>,
    /// Newest snapshot `server_time_us` received from each player id.
    heard: [u64; 256],
    /// Simulated time a snapshot of each player id last arrived (0 = never).
    arrived: [u64; 256],
    /// Newest reliable seq this client's link has put on the wire, to tell resends from first sends.
    sent_rseq: Option<u16>,
    /// What the server streamed in and out for this client, and how it draws each other player.
    stream: StreamView,
    bufs: BTreeMap<u8, InterpBuffer>,
    /// SixM v0.3 (protocol 22): the other players by id, from the Welcome and the reliable Join and Leave events.
    roster: BTreeMap<u8, String>,
}

impl Client {
    fn new(name: &str, addr: SocketAddr) -> Self {
        let cfg = ClientConfig { name: name.into(), password: String::new(), version: V, game_host: Default::default(), exe_sha256: [0; 32], identity: revived_net::Identity::for_bot(name) };
        Self { link: ClientLink::new(cfg), addr, id: None, heard: [0; 256], arrived: [0; 256], sent_rseq: None, stream: StreamView::default(), bufs: BTreeMap::new(), roster: BTreeMap::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    Clustered,
    Dispersed,
    Groups,
}

impl Layout {
    fn centre(self, ci: usize) -> [f64; 2] {
        match self {
            Self::Clustered => [0.0, 0.0],
            Self::Dispersed => [ci as f64 * 2000.0, 0.0],
            Self::Groups => [(ci / 4) as f64 * 2000.0, 0.0],
        }
    }
}

#[derive(Default)]
struct Totals {
    tick_ns: Vec<u64>,
    handle_ns: u64,
    bytes_out: u64,
    snapshot_out: (u64, u64),
    packets_out: u64,
    bytes_in: u64,
    packets_in: u64,
    /// Longest wait for a snapshot of one player by another, in simulated µs.
    worst_gap_us: u64,
    /// Handle, tick and encoding what the server sends.
    busy_ns: u64,
    /// Reliable event bytes on their first send, and carried again, both directions.
    reliable_first: u64,
    reliable_resent: u64,
    lost: u64,
    chats_sent: u64,
    chats_heard: u64,
    /// Draws of streamed-out players, and those that held a player still (its samples ran out).
    draws: u64,
    frozen: u64,
    /// Stream transitions the clients heard.
    stream_events: u64,
}

impl Totals {
    fn record_output(&mut self, msg: &Message, bytes: u64, budget: bool) {
        self.bytes_out += bytes;
        self.packets_out += 1;
        if budget && matches!(msg, Message::Snapshot { .. }) {
            self.snapshot_out.0 += 1;
            self.snapshot_out.1 += bytes;
        }
    }

    fn report_budget(&self, clients: usize, window: u64) {
        let (packets, bytes) = self.snapshot_out;
        println!("snapshot budget: clients={clients} window={window} snapshot_packets={packets} snapshot_bytes={bytes} other_packets={} other_bytes={} total_packets={} total_bytes={}",
            self.packets_out - packets, self.bytes_out - bytes, self.packets_out, self.bytes_out);
    }
}

enum Dest {
    Server { from: SocketAddr },
    Client { ci: usize, to: SocketAddr },
}

/// A datagram on its way, with `--latency-ms` or `--jitter-ms`.
struct InFlight {
    at: u64,
    order: u64,
    dest: Dest,
    packet: Packet,
}

impl PartialEq for InFlight {
    fn eq(&self, o: &Self) -> bool {
        (self.at, self.order) == (o.at, o.order)
    }
}
impl Eq for InFlight {}
impl PartialOrd for InFlight {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for InFlight {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (self.at, self.order).cmp(&(o.at, o.order))
    }
}

/// Bytes of reliable events in `p`, split into first sends and resends after `newest`.
fn reliable(p: &Packet, newest: &mut Option<u16>) -> (u64, u64) {
    let (mut first, mut again) = (0, 0);
    for (rseq, ev) in &p.events {
        let n = ev.wire_len() as u64;
        if newest.is_none_or(|m| seq_newer(*rseq, m)) {
            *newest = Some(*rseq);
            first += n;
        } else {
            again += n;
        }
    }
    (first, again)
}

struct FullWelcome {
    own_id: u8,
    session: u32,
    peers: Vec<(u8, String)>,
    /// SixM v0.3 (protocol 22): players already in that follow as reliable Joins.
    more: u8,
    bytes: usize,
}

struct CapacityProbe {
    cap: usize,
    last: Option<FullWelcome>,
    max_datagram: usize,
    max_players: usize,
}

fn capacity_name(i: usize) -> String {
    let name = format!("b{i:023}");
    assert_eq!(name.len(), MAX_NAME);
    name
}

// These addresses are labels in the in-process queue, never bound or sent to.
fn capacity_addr(i: usize, port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port + u16::try_from(i).expect("bounded simulated client index")))
}

const IMPAIRMENT_SEED: u64 = 1;
const IMPAIRMENT_LOSS: f64 = 0.05;
const IMPAIRMENT_LATENCY_US: u64 = 30_000;
const IMPAIRMENT_JITTER_US: u64 = 120_000;
const CHAT_TICKS: u32 = 100; // one ordinary chat per sender per five simulated seconds
const DRAIN_SECONDS: u64 = 5;

struct TaggedChat {
    sender: u8,
    received: BTreeSet<u8>,
}

struct ImpairedProbe {
    tags: BTreeMap<String, TaggedChat>,
    last_order: Vec<[u64; 2]>,
    random_drops: [u64; 2], // client -> server, server -> client
    order_inversions: [u64; 2],
    peak_in_flight: usize,
}

impl ImpairedProbe {
    fn new(n: usize) -> Self {
        Self { tags: BTreeMap::new(), last_order: vec![[0; 2]; n],
            random_drops: [0; 2], order_inversions: [0; 2], peak_in_flight: 0 }
    }

    fn delivered(&mut self, ci: usize, direction: usize, order: u64) {
        let high = &mut self.last_order[ci][direction];
        if order < *high { self.order_inversions[direction] += 1; }
        *high = (*high).max(order);
    }

    fn receive_chat(&mut self, sender: u8, recipient: u8, text: &str) {
        let tag = self.tags.get_mut(text).expect("unexpected reliable chat in the fixed workload");
        assert_eq!(sender, tag.sender, "chat sender changed");
        assert_ne!(recipient, sender, "server unexpectedly echoed to the sender");
        assert!(tag.received.insert(recipient), "duplicate reliable chat at a recipient");
    }

    fn verify(&self, expected: &BTreeMap<u8, String>, seconds: u64) -> usize {
        assert_eq!(self.tags.len(), expected.len() * (seconds as usize / 5));
        let mut total = 0;
        for tag in self.tags.values() {
            let intended: BTreeSet<_> = expected.keys().copied().filter(|&id| id != tag.sender).collect();
            assert_eq!(tag.received, intended, "reliable chat did not reach its exact recipient set");
            total += tag.received.len();
        }
        total
    }
}

struct Sim {
    server: Server,
    clients: Vec<Client>,
    now: u64,
    /// Index of a client whose packets are all dropped (both directions).
    cut: Option<usize>,
    measuring: bool,
    totals: Totals,
    opts: Opts,
    /// Xorshift state for loss.
    rng: u64,
    /// Separate state for jitter, so adding jitter leaves the loss pattern of a seed unchanged.
    jitter_rng: u64,
    wire: BinaryHeap<Reverse<InFlight>>,
    order: u64,
    /// Newest reliable seq the server sent to each address.
    server_rseq: Vec<(SocketAddr, Option<u16>)>,
    capacity: Option<CapacityProbe>,
    impaired: Option<ImpairedProbe>,
}

fn addr(ip: u8, port: u16) -> SocketAddr {
    SocketAddr::from(([10, 0, 0, ip], port))
}

fn walker(motion: Motion, layout: Layout, ci: usize, t: u64) -> PlayerState {
    if motion == Motion::Busy {
        return busy(layout, ci, t);
    }
    let a = t as f64 / 1e6 * 0.3 + ci as f64;
    let [x, y] = layout.centre(ci);
    PlayerState { pos: [x + 10.0 * a.cos(), y + 10.0 * a.sin(), 10.0], heading: a as f32, ..Default::default() }
}

/// How players move. `Circle` is the original workload, kept so rows stay comparable with older ones. `Busy` is
/// meant to be hard on snapshot deltas: the odd clients drive at 30 to 45 m/s, speed, turn rate, steering and
/// height change all the time with noise in every float, a third aim, and everyone changes weapon now and then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    Circle,
    Busy,
}

fn busy(layout: Layout, ci: usize, t: u64) -> PlayerState {
    let s = t as f64 / 1e6;
    let mut n = (t ^ (ci as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)).wrapping_mul(0xD134_2543_DE82_EF95) | 1;
    let mut noise = |by: f64| {
        n ^= n << 13;
        n ^= n >> 7;
        n ^= n << 17;
        ((n % 1_000_003) as f64 / 1_000_003.0 - 0.5) * by
    };
    let driving = ci % 2 == 1;
    let (radius, speed) = if driving { (150.0, 37.0 + 8.0 * (s * 0.3 + ci as f64).sin()) } else { (10.0, 3.0 + 2.0 * (s * 0.9 + ci as f64).sin()) };
    let a = s * if driving { 0.25 } else { 0.35 } + ci as f64;
    let [x, y] = layout.centre(ci);
    let pos = [x + radius * a.cos(), y + radius * a.sin(), 10.0 + (s * 1.3).sin() + noise(0.02)];
    let vel = [(-speed * a.sin() + noise(0.1)) as f32, (speed * a.cos() + noise(0.1)) as f32, noise(0.2) as f32];
    let mut p = PlayerState {
        pos, vel, heading: (a % 6.0 + noise(0.02)) as f32, move_mode: MoveMode::Run, model: 77, health: 200,
        weapon: (s / 7.0) as u32, aim: (ci % 3 == 0).then(|| [noise(0.2) as f32, noise(0.1) as f32]), ..Default::default()
    };
    if driving {
        p.set_vehicle(Some(VehicleState {
            model: 9, pos, vel, colours: Some([1, 2, 3, 4]),
            rot: [noise(0.02) as f32, noise(0.02) as f32, (a / 2.0).sin() as f32, (a / 2.0).cos() as f32],
            angvel: [noise(0.2) as f32, noise(0.2) as f32, (0.25 + noise(0.1)) as f32],
            steer: (s * 0.8).sin() as f32, throttle: (128.0 + noise(200.0)) as u8, ..Default::default()
        }));
    }
    p
}

fn decode(bytes: &[u8]) -> Packet {
    Packet::decode(bytes).expect("decodable packet")
}

impl Sim {
    fn new(n: usize, opts: Opts) -> Self {
        Self::new_profile(n, opts, false)
    }

    fn new_profile(n: usize, opts: Opts, capacity: bool) -> Self {
        let max_players = if capacity {
            assert!(matches!(n, 16 | 32 | 48 | 128));
            u8::try_from(n).expect("bounded simulation-only cap")
        } else {
            u8::try_from(n.max(16)).expect("client count checked in main")
        };
        let cfg = Config { max_players, scoped_sync: opts.scoped, streaming: opts.streaming, ..Config::default() };
        let clients = (0..n).map(|i| {
            if capacity {
                Client::new(&capacity_name(i), capacity_addr(i, 40_000))
            } else {
                Client::new(&format!("bot{i}"), addr(i as u8 + 1, 40_000))
            }
        }).collect();
        Self {
            server: Server::new(cfg, V),
            clients,
            now: 1_000_000,
            cut: None,
            measuring: false,
            totals: Totals::default(),
            opts,
            rng: opts.seed.max(1),
            jitter_rng: opts.seed.max(1) ^ 0x9E37_79B9_7F4A_7C15,
            wire: BinaryHeap::new(),
            order: 0,
            server_rseq: Vec::new(),
            capacity: capacity.then_some(CapacityProbe { cap: n, last: None, max_datagram: 0, max_players: 0 }),
            impaired: None,
        }
    }

    /// Whether to drop the next packet: the client is cut off, or random loss.
    fn lost(&mut self, ci: usize, direction: usize) -> bool {
        if self.cut == Some(ci) {
            return true;
        }
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        let dropped = ((self.rng % 1_000_000) as f64) < self.opts.loss * 1e6;
        if dropped && self.measuring {
            self.totals.lost += 1;
            if let Some(probe) = &mut self.impaired { probe.random_drops[direction] += 1; }
        }
        dropped
    }

    fn delayed(&self) -> bool {
        self.opts.latency_us > 0 || self.opts.jitter_us > 0
    }

    /// Queues a datagram for latency plus jitter.
    fn queue(&mut self, dest: Dest, packet: Packet) {
        let j = self.opts.jitter_us;
        let jitter = if j > 0 {
            self.jitter_rng ^= self.jitter_rng << 13;
            self.jitter_rng ^= self.jitter_rng >> 7;
            self.jitter_rng ^= self.jitter_rng << 17;
            self.jitter_rng % (j + 1)
        } else {
            0
        };
        self.order += 1;
        self.wire.push(Reverse(InFlight { at: self.now + self.opts.latency_us + jitter, order: self.order, dest, packet }));
        if let Some(probe) = &mut self.impaired {
            assert!(self.wire.len() <= 2048, "fixed workload exceeded its transport queue bound");
            if self.measuring { probe.peak_in_flight = probe.peak_in_flight.max(self.wire.len()); }
        }
    }

    fn to_server(&mut self, ci: usize, p: Packet) {
        if self.lost(ci, 0) {
            return;
        }
        let bytes = p.encode().expect("encodable packet");
        if let Some(probe) = &mut self.capacity {
            probe.max_datagram = probe.max_datagram.max(bytes.len());
        }
        let (first, again) = reliable(&p, &mut self.clients[ci].sent_rseq);
        if self.measuring {
            self.totals.bytes_in += bytes.len() as u64;
            self.totals.packets_in += 1;
            self.totals.reliable_first += first;
            self.totals.reliable_resent += again;
        }
        let from = self.clients[ci].addr;
        if self.delayed() {
            self.queue(Dest::Server { from }, decode(&bytes));
        } else {
            self.server_receives(decode(&bytes), from);
        }
    }

    fn server_receives(&mut self, p: Packet, from: SocketAddr) {
        let started = Instant::now();
        let out = self.server.handle(p, from, self.now);
        if self.measuring {
            let ns = started.elapsed().as_nanos() as u64;
            self.totals.handle_ns += ns;
            self.totals.busy_ns += ns;
        }
        // The real server prints and drops its log lines; so does the simulation, so they don't pile up.
        self.server.log.clear();
        self.from_server(out);
    }

    fn from_server(&mut self, out: Vec<(Packet, SocketAddr)>) {
        for (p, to) in out {
            let started = Instant::now();
            let bytes = p.encode().expect("encodable packet");
            if let Some(probe) = &mut self.capacity {
                probe.max_datagram = probe.max_datagram.max(bytes.len());
            }
            let encode_ns = started.elapsed().as_nanos() as u64;
            let slot = match self.server_rseq.iter().position(|(a, _)| *a == to) {
                Some(i) => i,
                None => {
                    self.server_rseq.push((to, None));
                    self.server_rseq.len() - 1
                }
            };
            let (first, again) = reliable(&p, &mut self.server_rseq[slot].1);
            if self.measuring {
                self.totals.busy_ns += encode_ns;
                self.totals.record_output(&p.msg, bytes.len() as u64, self.opts.snapshot_budget);
                self.totals.reliable_first += first;
                self.totals.reliable_resent += again;
            }
            // A packet for an address nobody holds any more (a replaced client) is lost.
            let Some(ci) = self.clients.iter().position(|c| c.addr == to) else { continue };
            if self.lost(ci, 1) {
                continue;
            }
            let decoded = decode(&bytes);
            if let Some(probe) = &mut self.capacity {
                if ci == probe.cap - 1 {
                    if let Message::Welcome { player_id, players, more, .. } = &decoded.msg {
                        probe.last = Some(FullWelcome {
                            own_id: *player_id, session: decoded.header.session,
                            peers: players.clone(), more: *more, bytes: bytes.len(),
                        });
                    }
                }
            }
            if self.delayed() {
                self.queue(Dest::Client { ci, to }, decoded);
            } else {
                self.client_receives(ci, decoded);
            }
        }
    }

    fn client_receives(&mut self, ci: usize, p: Packet) {
        let (replies, events) = self.clients[ci].link.receive(p, self.now);
        self.note(ci, events);
        for q in replies {
            self.to_server(ci, q);
        }
    }

    /// Delivers every queued datagram due by now, including replies that come due at once.
    fn deliver(&mut self) {
        while self.wire.peek().is_some_and(|Reverse(f)| f.at <= self.now) {
            let Reverse(f) = self.wire.pop().unwrap();
            match f.dest {
                // Packets in flight when a link is cut, or sent from a replaced client, still arrive.
                Dest::Server { from } => {
                    if self.measuring {
                        if let Some(probe) = &mut self.impaired {
                            let ci = self.clients.iter().position(|c| c.addr == from).expect("steady endpoint");
                            probe.delivered(ci, 0, f.order);
                        }
                    }
                    self.server_receives(f.packet, from);
                }
                Dest::Client { ci, to } => {
                    // For the impaired replacement proof, a datagram for the old address
                    // cannot be delivered to the new client simply because it reused the index.
                    if self.cut != Some(ci) && (self.impaired.is_none() || self.clients[ci].addr == to) {
                        if self.measuring {
                            if let Some(probe) = &mut self.impaired { probe.delivered(ci, 1, f.order); }
                        }
                        self.client_receives(ci, f.packet);
                    }
                }
            }
        }
    }

    fn note(&mut self, ci: usize, events: Vec<LinkEvent>) {
        let (now, measuring) = (self.now, self.measuring);
        let c = &mut self.clients[ci];
        for e in events {
            if let (Some(probe), LinkEvent::Event(Event::Chat { id, text })) = (&mut self.impaired, &e) {
                if *id != 0 {
                    probe.receive_chat(*id, c.id.expect("ordinary chat received after join"), text);
                }
            }
            match e {
                LinkEvent::Joined { player_id, players } => {
                    c.id = Some(player_id);
                    c.roster = players.into_iter().collect();
                }
                LinkEvent::Snapshot { server_time_us, players } => {
                    for p in players {
                        let t = server_time_us.saturating_sub(u64::from(p.age_ms) * 1000);
                        c.bufs.entry(p.id).or_default().push(t, p.state);
                        let id = p.id as usize;
                        c.heard[id] = c.heard[id].max(server_time_us);
                        if measuring && c.arrived[id] > 0 {
                            self.totals.worst_gap_us = self.totals.worst_gap_us.max(now - c.arrived[id]);
                        }
                        c.arrived[id] = now;
                    }
                }
                LinkEvent::Event(Event::Chat { id, .. }) if id != 0 && measuring => self.totals.chats_heard += 1,
                LinkEvent::Event(ev) => {
                    if c.stream.apply(&ev).is_some() && measuring {
                        self.totals.stream_events += 1;
                    }
                    if let Event::Leave { id } = ev {
                        c.bufs.remove(&id);
                        c.roster.remove(&id);
                    }
                    if let Event::Join { id, name } = &ev {
                        c.roster.insert(*id, name.clone());
                    }
                }
                LinkEvent::Closed(why) => panic!("client {ci} closed: {why}"),
                LinkEvent::Refused { reason, text } => panic!("client {ci} refused: {reason:?} {text}"),
                _ => {}
            }
        }
    }

    fn step(&mut self) {
        let before = self.now;
        self.now += TICK_US;
        self.deliver();
        let chat = self.opts.chat_every_us;
        for ci in 0..self.clients.len() {
            let (out, ev) = self.clients[ci].link.poll(self.now);
            self.note(ci, ev.into_iter().collect());
            for p in out {
                self.to_server(ci, p);
            }
            // Stagger chat lines so clients don't all speak in the same tick.
            let offset = ci as u64 * TICK_US;
            if chat > 0 && self.clients[ci].id.is_some() && (self.now + offset) / chat != (before + offset) / chat {
                self.clients[ci].link.send_event(Event::Chat { id: 0, text: format!("bot{ci} says hello at {}", self.now) });
                if self.measuring {
                    self.totals.chats_sent += 1;
                }
            }
            if let Some(p) = self.clients[ci].link.send_state(walker(self.opts.motion, self.opts.layout, ci, self.now), self.now) {
                self.to_server(ci, p);
            }
        }
        self.deliver();
        let started = Instant::now();
        let out = self.server.tick(self.now);
        if self.measuring {
            let ns = started.elapsed().as_nanos() as u64;
            self.totals.tick_ns.push(ns);
            self.totals.busy_ns += ns;
        }
        self.server.log.clear();
        self.from_server(out);
        self.deliver();
        if let Some(probe) = &mut self.capacity {
            probe.max_players = probe.max_players.max(self.server.player_count());
            assert!(probe.max_players <= probe.cap, "simulation granted an extra slot");
        }
        if self.measuring {
            self.draw();
        }
    }

    /// With `--distant-ms 0` a streamed-out player gets no samples at all: nothing to wait for.
    fn unsampled(&self, c: &Client, id: u8) -> bool {
        self.opts.scoped && self.opts.streaming.distant_interval_ms == 0 && !c.stream.streamed_in(id)
    }

    /// Every client draws every other player once, on the server clock (simulated clocks agree).
    fn draw(&mut self) {
        let (now, old) = (self.now, self.opts.old_client);
        for c in &mut self.clients {
            for (&id, buf) in c.bufs.iter_mut() {
                if Some(id) == c.id {
                    continue;
                }
                if !old {
                    c.stream.tune(id, buf);
                }
                if c.stream.streamed_in(id) {
                    buf.sample(now); // drawn, but at full rate: not counted
                }
                // Only streamed-out players: the ones sampled sparsely.
                if c.stream.streamed_in(id) {
                    continue;
                }
                if let Some((_, kind)) = buf.sample(now) {
                    self.totals.draws += 1;
                    self.totals.frozen += u64::from(kind == SampleKind::Frozen);
                }
            }
        }
    }

    /// Joins and settles, unmeasured: at least 2 s, and until everyone has seen everyone (lossy
    /// handshakes can take longer).
    fn settle(&mut self, n: usize) {
        let settled = |sim: &Sim| {
            let ids: Vec<u8> = sim.clients.iter().filter_map(|c| c.id).collect();
            ids.len() == n && sim.clients.iter().all(|c| ids.iter().all(|&o| Some(o) == c.id || c.arrived[o as usize] > 0 || sim.unsampled(c, o)))
        };
        for t in 0..ticks(20) {
            self.step();
            if t >= ticks(2) && settled(self) {
                break;
            }
        }
        assert!(settled(self), "clients did not join and see each other within 20 s");
        assert_eq!(self.server.player_count(), n);
    }

    /// Ticks until client `ci` and everyone else hold snapshots of each other taken after `since`.
    fn recover(&mut self, ci: usize, since: u64, limit_ticks: u32) -> Option<f64> {
        for _ in 0..limit_ticks {
            self.step();
            let Some(me) = self.clients[ci].id else { continue };
            let others: Vec<u8> = self.clients.iter().enumerate().filter(|(i, _)| *i != ci).filter_map(|(_, c)| c.id).collect();
            let i_see = others.iter().all(|&o| self.clients[ci].heard[o as usize] > since || self.unsampled(&self.clients[ci], o));
            let they_see = self.clients.iter().enumerate().filter(|(i, _)| *i != ci).all(|(_, c)| c.heard[me as usize] > since || self.unsampled(c, me));
            if i_see && they_see {
                return Some((self.now - since) as f64 / 1000.0);
            }
        }
        None
    }
}

fn ticks(s: u64) -> u32 {
    (s * 1_000_000 / TICK_US) as u32
}

struct Tick {
    mean: f64,
    p99: f64,
    max: f64,
}

fn tick_stats(tick_ns: &mut [u64]) -> Tick {
    tick_ns.sort_unstable();
    let k = tick_ns.len();
    let us = |ns: u64| ns as f64 / 1000.0;
    Tick {
        mean: us(tick_ns.iter().sum::<u64>()) / k as f64,
        p99: us(tick_ns[(k * 99).div_ceil(100) - 1]),
        max: us(tick_ns[k - 1]),
    }
}

fn run(n: usize, seconds: u64, opts: Opts) {
    let mut sim = Sim::new(n, opts);
    sim.settle(n);
    sim.measuring = true;
    let started = sim.now;
    for c in &mut sim.clients {
        // Gaps are measured within the window only.
        for a in c.arrived.iter_mut().filter(|a| **a > 0) {
            *a = started;
        }
    }
    for _ in 0..ticks(seconds) {
        sim.step();
    }
    let measured_s = (sim.now - started) as f64 / 1e6;
    // A peer that stopped arriving before the window ended counts up to the end.
    let tail = sim.clients.iter().flat_map(|c| c.arrived.iter().filter(|&&a| a > 0).map(|&a| sim.now - a)).max().unwrap_or(0);
    sim.totals.worst_gap_us = sim.totals.worst_gap_us.max(tail);
    sim.measuring = false;

    // Recovery 1: the last client's link drops everything for 3 s (under the 10 s timeout).
    let last = n - 1;
    sim.cut = Some(last);
    for _ in 0..ticks(3) {
        sim.step();
    }
    sim.cut = None;
    let outage = sim.recover(last, sim.now, ticks(10));

    // Recovery 2: the last client restarts from a new port under the same name.
    let ip = last as u8 + 1;
    sim.cut = Some(last);
    for _ in 0..ticks(2) {
        sim.step();
    }
    sim.clients[last] = Client::new(&format!("bot{last}"), addr(ip, 40_001));
    sim.cut = None;
    let restart = sim.recover(last, sim.now, ticks(10));
    assert_eq!(sim.server.player_count(), n, "takeover left a stale player");

    let t = &mut sim.totals;
    let k = t.tick_ns.len();
    let tk = tick_stats(&mut t.tick_ns);
    let ms = |r: Option<f64>| r.map_or("none in 10 s".to_string(), |v| format!("{v:.0} ms"));
    let per_s = |v: u64| v as f64 / measured_s;
    print!(
        "| {n} | {:.1} | {:.1} | {:.1} | {:.1} | {:.0} | {:.0} | {:.0} | {:.0} | {} ms | {} | {} |",
        tk.mean,
        tk.p99,
        tk.max,
        t.handle_ns as f64 / 1000.0 / k as f64,
        per_s(t.bytes_out),
        per_s(t.packets_out),
        per_s(t.bytes_in),
        per_s(t.bytes_out) / n as f64,
        t.worst_gap_us / 1000,
        ms(outage),
        ms(restart),
    );
    // Columns added after the earlier tables, so those stay comparable.
    let share = if t.reliable_first + t.reliable_resent > 0 {
        format!("{:.0}%", 100.0 * t.reliable_resent as f64 / (t.reliable_first + t.reliable_resent) as f64)
    } else {
        "-".into()
    };
    let chats = if t.chats_sent > 0 { format!("{}/{}", t.chats_heard, t.chats_sent * (n as u64 - 1)) } else { "-".into() };
    let frozen = if t.draws > 0 { format!("{:.2}%", 100.0 * t.frozen as f64 / t.draws as f64) } else { "-".into() };
    println!(
        " {:.3} | {:.1} | {:.0} | {:.0} | {share} | {chats} | {frozen} | {} |",
        100.0 * t.busy_ns as f64 / 1e9 / measured_s,
        per_s(t.lost),
        per_s(t.reliable_first),
        per_s(t.reliable_resent),
        t.stream_events,
    );
    if opts.snapshot_budget {
        t.report_budget(n, 1);
    }
}

const CAPACITY_SECONDS: u64 = 30;

fn capacity_opts(layout: Layout, scoped: bool) -> Opts {
    Opts {
        scoped, layout, loss: 0.0, seed: 1, latency_us: 0, jitter_us: 0, chat_every_us: 0,
        streaming: Streaming::default(), old_client: false, snapshot_budget: true, motion: Motion::Circle,
    }
}

fn capacity_population(sim: &Sim) -> BTreeMap<u8, String> {
    let n = sim.clients.len();
    let mut expected = BTreeMap::new();
    for (i, client) in sim.clients.iter().enumerate() {
        let id = client.link.player_id().expect("client is currently joined");
        assert_eq!(client.id, Some(id));
        assert_ne!(id, 0);
        assert!(expected.insert(id, capacity_name(i)).is_none(), "duplicate simulated slot");
    }
    assert_eq!(sim.server.player_count(), n);
    assert_eq!(sim.server.player_names().into_iter().collect::<BTreeMap<_, _>>(), expected);
    expected
}

fn capacity_welcome(sim: &Sim, expected: &BTreeMap<u8, String>) -> (usize, u32) {
    let last = sim.clients.last().expect("nonempty row");
    let w = sim.capacity.as_ref().unwrap().last.as_ref().expect("expected decoded Welcome");
    let own = last.link.player_id().unwrap();
    assert_eq!(w.own_id, own);
    assert_eq!(w.session, last.link.conn().session);
    // SixM v0.3 (protocol 22): the Welcome lists those that fit; the rest came as the session's first Joins.
    assert_eq!(w.peers.len() + usize::from(w.more), expected.len() - 1);
    assert_eq!(w.peers.len(), welcome_fit(&w.peers), "Welcome listed more than its roster budget");
    assert!(!w.peers.iter().any(|(id, _)| *id == own));
    let peers: BTreeMap<_, _> = w.peers.iter().cloned().collect();
    assert_eq!(peers.len(), w.peers.len(), "duplicate Welcome IDs");
    let expected_peers: BTreeMap<_, _> = expected.iter()
        .filter(|(id, _)| **id != own).map(|(&id, name)| (id, name.clone())).collect();
    assert!(peers.iter().all(|(id, name)| expected_peers.get(id) == Some(name)), "Welcome named someone not in");
    assert_eq!(last.link.roster_pending(), 0, "the rest of the roster did not arrive");
    assert_eq!(last.roster, expected_peers, "Welcome and Joins did not carry the exact current peers and names");
    assert!(peers.values().all(|name| name.len() == MAX_NAME));
    assert!(w.bytes <= MAX_PACKET);
    (w.bytes, w.session)
}

fn capacity_all_heard(sim: &Sim, expected: &BTreeMap<u8, String>, since: u64) {
    for client in &sim.clients {
        for &peer in expected.keys() {
            if client.id != Some(peer) {
                assert!(client.heard[usize::from(peer)] > since,
                    "every expected peer must have a fresh snapshot; none may be filtered out");
            }
        }
    }
}

fn capacity_recovered(sim: &Sim, expected: &BTreeMap<u8, String>, last: usize, since: u64) {
    assert_eq!(capacity_population(sim), *expected);
    let recovered = &sim.clients[last];
    let own = recovered.id.unwrap();
    for &peer in expected.keys().filter(|&&peer| peer != own) {
        assert!(recovered.heard[usize::from(peer)] > since, "replacement missed expected peer {peer}");
        let observer = sim.clients.iter().find(|c| c.id == Some(peer)).expect("expected observer");
        assert!(observer.heard[usize::from(own)] > since, "expected peer {peer} missed the replacement");
    }
}

fn capacity_row(n: usize, seconds: u64, opts: Opts, impaired: bool) {
    let mut sim = Sim::new_profile(n, opts, true);
    sim.settle(n);
    let expected = capacity_population(&sim);
    capacity_all_heard(&sim, &expected, 0);
    let (welcome_bytes, session) = capacity_welcome(&sim, &expected);
    if impaired {
        assert_eq!(seconds, CAPACITY_SECONDS);
        sim.opts.loss = IMPAIRMENT_LOSS;
        sim.opts.latency_us = IMPAIRMENT_LATENCY_US;
        sim.opts.jitter_us = IMPAIRMENT_JITTER_US;
        sim.rng = IMPAIRMENT_SEED;
        sim.jitter_rng = IMPAIRMENT_SEED ^ 0x9E37_79B9_7F4A_7C15;
        sim.impaired = Some(ImpairedProbe::new(n));
    }
    let last = n - 1;
    let started = sim.now;
    let row_ticks = ticks(seconds);
    assert!(row_ticks > 0);
    let mut queue = QueueWindow::default();

    // Inclusive observation window: time from start to the first receive, then inter-arrival
    // gaps and time from the final receive to end; no warm-up gaps charged to this row.
    for client in &mut sim.clients {
        for &id in expected.keys() {
            if client.id != Some(id) {
                client.arrived[usize::from(id)] = started;
            }
        }
    }
    sim.measuring = true;
    for tick in 0..row_ticks {
        if let Some(probe) = &mut sim.impaired {
            let ci = (tick % CHAT_TICKS) as usize;
            if ci < n {
                let client = &mut sim.clients[ci];
                let sender = client.id.expect("ordinary steady-state chat sender");
                let text = format!("capacity probe {ci:02} round {}", tick / CHAT_TICKS);
                assert!(probe.tags.insert(text.clone(), TaggedChat { sender, received: BTreeSet::new() }).is_none());
                client.link.send_event(Event::Chat { id: 0, text });
            }
        }
        sim.step();
        queue.observe(sim.server.queue_depth());
    }
    sim.measuring = false;
    assert_eq!(sim.now - started, seconds * 1_000_000);
    assert_eq!(sim.totals.tick_ns.len(), row_ticks as usize);
    for client in &sim.clients {
        for &id in expected.keys() {
            if client.id != Some(id) {
                sim.totals.worst_gap_us = sim.totals.worst_gap_us.max(sim.now - client.arrived[usize::from(id)]);
            }
        }
    }
    assert_eq!(capacity_population(&sim), expected);
    capacity_all_heard(&sim, &expected, started);
    let queue_steady = queue.report().expect("observed steady ticks");
    let max_steady_datagram = sim.capacity.as_ref().unwrap().max_datagram;

    if impaired {
        // Keep impairment and movement; send no new tagged messages after the steady window.
        for _ in 0..ticks(DRAIN_SECONDS) { sim.step(); }
        let probe = sim.impaired.as_ref().unwrap();
        assert!(probe.random_drops.iter().all(|&n| n > 0), "no actual random drops in a direction");
        assert!(probe.order_inversions.iter().all(|&n| n > 0), "no actual same-endpoint inversions in a direction");
        probe.verify(&expected, seconds);
        assert_eq!(sim.server.queue_depth(), QueueDepth::default(), "server did not drain after steady chat");
        assert!(sim.clients.iter().all(|c| c.link.unacked_events() == 0), "sender did not drain after steady chat");
        assert_eq!(capacity_population(&sim), expected);
    }

    // Ordinary receive interruption under the production timeout, then authenticated replacement
    // of the same synthetic identity from a new in-process address, at the full simulated count.
    sim.cut = Some(last);
    for _ in 0..ticks(3) { sim.step(); }
    sim.cut = None;
    let resumed = sim.now;
    let outage = sim.recover(last, resumed, ticks(10)).expect("outage did not recover in 10 simulated seconds");
    capacity_recovered(&sim, &expected, last, resumed);
    assert_eq!(sim.clients[last].link.conn().session, session);

    sim.cut = Some(last);
    for _ in 0..ticks(2) { sim.step(); }
    assert_eq!(capacity_population(&sim), expected);
    if impaired {
        let old = sim.clients[last].addr;
        assert!(!sim.wire.iter().any(|Reverse(frame)| match frame.dest {
            Dest::Server { from } => from == old,
            Dest::Client { to, .. } => to == old,
        }), "old endpoint still has simulated datagrams at the replacement boundary");
    }
    sim.capacity.as_mut().unwrap().last = None;
    sim.clients[last] = Client::new(&capacity_name(last), capacity_addr(last, 41_000));
    sim.cut = None;
    let replaced = sim.now;
    let restart = sim.recover(last, replaced, ticks(10)).expect("same-slot replacement did not recover in 10 simulated seconds");
    capacity_recovered(&sim, &expected, last, replaced);
    let (restart_welcome_bytes, restart_session) = capacity_welcome(&sim, &expected);
    assert_ne!(restart_session, session);
    for _ in 0..ticks(2) { sim.step(); }
    assert_eq!(sim.server.queue_depth(), QueueDepth::default(), "work did not drain after replacement");
    assert_eq!(capacity_population(&sim), expected);

    if let Some(probe) = &sim.impaired {
        let deliveries = probe.verify(&expected, seconds);
        println!(
            "sim32 impaired clients={n} tagged={} exact_nonself_deliveries={deliveries} \
             drops_in={} drops_out={} inversions_in={} inversions_out={} peak_wire={} drain_seconds={DRAIN_SECONDS}",
            probe.tags.len(), probe.random_drops[0], probe.random_drops[1],
            probe.order_inversions[0], probe.order_inversions[1], probe.peak_in_flight,
        );
    }

    let probe = sim.capacity.as_ref().unwrap();
    assert_eq!(probe.max_players, n);
    assert!(probe.max_datagram <= MAX_PACKET);
    let t = &sim.totals;
    println!(
        "sim32: proto={PROTO} clients={n} layout={:?} scoped={} ticks={row_ticks} seconds={seconds} \
         peers={} welcome_bytes={welcome_bytes} takeover_welcome_bytes={restart_welcome_bytes} \
         through_steady_max_datagram={max_steady_datagram} full_run_max_datagram={} peak_players={} \
         in_packets={} in_bytes={} out_packets={} out_bytes={} snapshot_packets={} snapshot_bytes={} \
         worst_receive_gap_ms={} outage_recovery_ms={outage:.0} takeover_recovery_ms={restart:.0} drained=true",
        opts.layout, opts.scoped, n - 1, probe.max_datagram, probe.max_players,
        t.packets_in, t.bytes_in, t.packets_out, t.bytes_out, t.snapshot_out.0, t.snapshot_out.1, t.worst_gap_us / 1000,
    );
    t.report_budget(n, 1);
    println!("sim32 steady clients={n} layout={:?}: {queue_steady}", opts.layout);
}

fn capacity_matrix() {
    println!("In-process encoded protocol-{PROTO} simulation only. Seed 1, no random loss/latency/jitter/chat; the real server's limit is {MAX_PLAYERS}.");
    for (layout, scoped) in [(Layout::Clustered, false), (Layout::Dispersed, true)] {
        for n in [16, 32, 48] {
            capacity_row(n, CAPACITY_SECONDS, capacity_opts(layout, scoped), false);
        }
    }
}

fn impaired_capacity_pair() {
    println!(
        "In-process encoded protocol-{PROTO} impaired pair only, seed {IMPAIRMENT_SEED}, \
         5% random loss each way, 30 ms + 0..120 ms jitter after clean convergence; \
         ordinary chat every 5 simulated seconds per sender; the real server's limit is {MAX_PLAYERS}."
    );
    for n in [16, 32, 48] {
        capacity_row(n, CAPACITY_SECONDS, capacity_opts(Layout::Clustered, false), true);
    }
}

fn long_run(n: usize, minutes: u64, window_minutes: u64, opts: Opts) {
    let mut sim = Sim::new(n, opts);
    sim.settle(n);
    let mb = |b: usize| b as f64 / (1024.0 * 1024.0);
    let rss_mb = || rss().map_or("n/a".to_string(), |b| format!("{:.1}", mb(b)));
    println!("Start: {n} clients, live heap {:.2} MB, resident {} MB.", mb(LIVE.load(Relaxed)), rss_mb());
    println!("| Minutes | Tick mean (µs) | Tick p99 (µs) | Tick max (µs) | Server busy (% of a core) | Server out (B/s) | Resent (B/s) | Lost (pkt/s) | Worst snapshot gap | Live heap (MB) | Peak heap (MB) | Resident (MB) |");
    println!("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |");
    sim.measuring = true;
    for w in 1..=minutes.div_ceil(window_minutes) {
        sim.totals = Totals::default();
        PEAK.store(LIVE.load(Relaxed), Relaxed);
        let started = sim.now;
        for c in &mut sim.clients {
            for a in c.arrived.iter_mut().filter(|a| **a > 0) {
                *a = started;
            }
        }
        for _ in 0..ticks(window_minutes * 60) {
            sim.step();
        }
        let s = (sim.now - started) as f64 / 1e6;
        let tail = sim.clients.iter().flat_map(|c| c.arrived.iter().filter(|&&a| a > 0).map(|&a| sim.now - a)).max().unwrap_or(0);
        let t = &mut sim.totals;
        t.worst_gap_us = t.worst_gap_us.max(tail);
        let tk = tick_stats(&mut t.tick_ns);
        println!(
            "| {} | {:.1} | {:.1} | {:.1} | {:.3} | {:.0} | {:.0} | {:.1} | {} ms | {:.2} | {:.2} | {} |",
            w * window_minutes,
            tk.mean,
            tk.p99,
            tk.max,
            100.0 * t.busy_ns as f64 / 1e9 / s,
            t.bytes_out as f64 / s,
            t.reliable_resent as f64 / s,
            t.lost as f64 / s,
            t.worst_gap_us / 1000,
            mb(LIVE.load(Relaxed)),
            mb(PEAK.load(Relaxed)),
            rss_mb(),
        );
        if opts.snapshot_budget {
            t.report_budget(n, w);
        }
    }
    assert_eq!(sim.server.player_count(), n, "a client dropped during the long run");
}

fn main() {
    let (mut snapshot_budget, mut motion) = (false, Motion::Circle);
    let mut counts = vec![2, 4, 8, 16];
    let (mut seconds, mut scoped) = (30u64, false);
    let (mut layout, mut loss, mut seed) = (Layout::Clustered, 0.0f64, 1u64);
    let (mut latency_ms, mut jitter_ms, mut chat_s) = (0.0f64, 0.0f64, 0.0f64);
    let (mut long_minutes, mut window_minutes) = (0u64, 10u64);
    let (mut streaming, mut old_client) = (Streaming::default(), false);
    let whole = |s: &str, what: &str| -> u16 { s.parse().unwrap_or_else(|_| panic!("{what}: a whole number")) };
    let float = |s: &str, what: &str| -> f64 {
        let v: f64 = s.parse().unwrap_or_else(|_| panic!("{what}: a number"));
        assert!(v >= 0.0, "{what}: not negative");
        v
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.as_slice() == ["--simulate-32"] {
        capacity_matrix();
        return;
    }
    if args.as_slice() == ["--simulate-32-impaired"] {
        impaired_capacity_pair();
        return;
    }
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--clients" => {
                i += 1;
                counts = args[i].split(',').map(|s| s.trim().parse().expect("--clients: numbers")).collect();
            }
            "--seconds" => {
                i += 1;
                seconds = args[i].parse().expect("--seconds: a whole number");
            }
            "--scoped" => scoped = true,
            "--snapshot-budget" => snapshot_budget = true,
            "--motion" => {
                i += 1;
                motion = match args[i].as_str() {
                    "circle" => Motion::Circle,
                    "busy" => Motion::Busy,
                    other => panic!("--motion: expected circle or busy, got {other:?}"),
                };
            }
            "--radius" => {
                i += 1;
                streaming.radius_m = whole(&args[i], "--radius");
            }
            "--hysteresis" => {
                i += 1;
                streaming.hysteresis_m = whole(&args[i], "--hysteresis");
            }
            "--distant-ms" => {
                i += 1;
                streaming.distant_interval_ms = whole(&args[i], "--distant-ms");
            }
            "--old-client" => old_client = true,
            "--layout" => {
                i += 1;
                layout = match args[i].as_str() {
                    "clustered" => Layout::Clustered,
                    "dispersed" => Layout::Dispersed,
                    "groups" => Layout::Groups,
                    other => panic!("--layout: expected clustered, dispersed or groups, got {other:?}"),
                };
            }
            "--loss" => {
                i += 1;
                loss = args[i].parse().expect("--loss: a fraction from 0 to 1");
                assert!((0.0..1.0).contains(&loss), "--loss: a fraction from 0 to below 1");
            }
            "--seed" => {
                i += 1;
                seed = args[i].parse().expect("--seed: a whole number");
            }
            "--latency-ms" => {
                i += 1;
                latency_ms = float(&args[i], "--latency-ms");
            }
            "--jitter-ms" => {
                i += 1;
                jitter_ms = float(&args[i], "--jitter-ms");
            }
            "--chat" => {
                i += 1;
                chat_s = float(&args[i], "--chat");
            }
            "--long-minutes" => {
                i += 1;
                long_minutes = args[i].parse().expect("--long-minutes: a whole number");
            }
            "--window-minutes" => {
                i += 1;
                window_minutes = args[i].parse::<u64>().expect("--window-minutes: a whole number").max(1);
            }
            other => panic!("unknown argument {other:?}"),
        }
        i += 1;
    }
    assert!(counts.iter().all(|&n| (2..=usize::from(MAX_PLAYERS)).contains(&n)), "--clients: 2..{MAX_PLAYERS} each");
    let opts = Opts {
        scoped,
        layout,
        loss,
        seed,
        latency_us: (latency_ms * 1000.0) as u64,
        jitter_us: (jitter_ms * 1000.0) as u64,
        chat_every_us: (chat_s * 1e6) as u64,
        streaming,
        old_client,
        snapshot_budget,
        motion,
    };
    let chat = if opts.chat_every_us > 0 { format!("every {chat_s} s") } else { "off".into() };
    println!(
        "Encoded simulation, {} Hz, layout {layout:?}, motion {motion:?}, scoped_sync = {scoped}, loss {:.1}% each way, seed {seed}, latency {latency_ms} ms + jitter 0..{jitter_ms} ms, chat {chat}, streaming {}/{} m every {} ms, {} client.",
        1_000_000 / TICK_US,
        loss * 100.0,
        streaming.radius_m,
        streaming.exit_m(),
        streaming.distant_interval_ms,
        if old_client { "pre-protocol-4" } else { "protocol 4" },
    );
    if long_minutes > 0 {
        for n in counts {
            long_run(n, long_minutes, window_minutes, opts);
        }
        return;
    }
    println!("{seconds} s per row.");
    println!("| Clients | Tick mean (us) | Tick p99 (us) | Tick max (us) | Handle per tick (us) | Server out (B/s) | Out (pkt/s) | Server in (B/s) | Down per client (B/s) | Worst snapshot gap | Link outage recovery | Restart recovery | Server busy (% of a core) | Lost (pkt/s) | Reliable first (B/s) | Reliable resent (B/s) | Resent share | Chats heard | Frozen | Stream events |");
    println!("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |");
    for n in counts {
        run(n, seconds, opts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_probe_checks_the_128_limit_and_exercises_a_split_encoded_roster() {
        use revived_server::convar::{Convars, Kind};
        assert_eq!(Config::default().max_players, 16);
        assert_eq!(Config::parse("max_players = 128").unwrap().max_players, 128);
        assert!(Config::parse("max_players = 129").is_err());
        let mut c = Convars::default();
        assert!(c.set(Kind::Server, "sv_maxclients", "129").is_err());
        assert!(c.set(Kind::Server, "sv_maxclients", "128").is_ok());
        assert_eq!(c.value("sv_maxclients"), Some("128"));
        capacity_row(48, 1, capacity_opts(Layout::Clustered, false), false);
    }

    #[test]
    fn snapshot_budget_accounts_for_whole_datagrams_once() {
        let snapshot = Message::Snapshot { server_time_us: 1, players: vec![] };
        let other = Message::Events;
        let mut totals = Totals::default();
        totals.record_output(&snapshot, 81, true);
        totals.record_output(&other, 17, true);
        assert_eq!(totals.snapshot_out, (1, 81));
        assert_eq!((totals.packets_out, totals.bytes_out), (2, 98));
        let mut disabled = Totals::default();
        disabled.record_output(&snapshot, 81, false);
        disabled.record_output(&other, 17, false);
        assert_eq!(disabled.snapshot_out, (0, 0));
        assert_eq!((disabled.packets_out, disabled.bytes_out), (2, 98));
    }
}
