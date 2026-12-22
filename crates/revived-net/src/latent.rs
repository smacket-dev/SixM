//! SixM v0.4 (protocol 21): latent script events, FiveM's `TriggerLatentClientEvent` and
//! `TriggerLatentServerEvent` (docs/protocol.md "Latent events"). Behaviour follows FiveM's public documentation,
//! not its source.
//!
//! [`LatentSender`] holds what one side is sending to one peer and hands out parts at each event's byte rate, only
//! as many as the connection's bulk lane has room for, so what waits can still be cancelled and events take turns.
//! [`LatentReceiver`] puts the parts back together and bounds what a peer can make it hold.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use revived_proto::netevent::{
    valid_event_name, LatentPart, SendError, EVENT_CHUNK, LATENT_CHUNK, LATENT_FIRST_CHUNK, INTERNAL_NAME_PREFIX, MAX_CLIENT_LATENT_OPEN_BYTES, MAX_LATENT_OPEN,
    MAX_LATENT_OPEN_BYTES, MAX_LATENT_PAYLOAD, SMALL_LATENT,
};
use revived_proto::Event;

/// Payload bytes a second a client sends at most over all its latent events. The server's budget is higher.
pub const CLIENT_LATENT_RATE: f64 = 64.0 * 1024.0;
/// Latent events a client starts a second on average, and at once. The server allows twice as many.
pub const CLIENT_LATENT_STARTS: f64 = 10.0;
pub const CLIENT_LATENT_START_BURST: f64 = 10.0;
/// A receiver told the time ([`LatentReceiver::expire`]) drops an event none of whose parts came for this long.
pub const LATENT_EXPIRE_US: u64 = 60_000_000;
/// An event so slow that it earns no whole part in this time sends what it has earned, so it never expires.
const KEEP_ALIVE_US: u64 = LATENT_EXPIRE_US / 4;
/// The most a receiver holds on top of the large events' limit.
const SMALL_OPEN_BYTES: usize = LANE_OPEN * SMALL_LATENT;
/// Events of one lane (small or large, [`SMALL_LATENT`]) part-sent at once.
const LANE_OPEN: usize = MAX_LATENT_OPEN / 2;
/// Unused rate is kept for this long, so a late tick doesn't slow an event down.
const CREDIT_S: f64 = 0.25;

/// A rate: earns credit with time, up to a cap.
#[derive(Clone, Copy, Debug)]
struct Rate {
    per_s: f64,
    credit: f64,
    cap: f64,
}

impl Rate {
    /// Payload bytes: keeps [`CREDIT_S`] of the rate, at least one part, and starts with one part.
    fn bytes(per_s: f64) -> Self {
        let part = Self::part(per_s) as f64;
        Self { per_s, credit: part, cap: (per_s * CREDIT_S).max(part) }
    }

    /// The largest part at this rate: a slow event goes in smaller ones, so it doesn't pause for long between them.
    fn part(per_s: f64) -> usize {
        if per_s * CREDIT_S < LATENT_CHUNK as f64 { EVENT_CHUNK } else { LATENT_CHUNK }
    }

    fn earn(&mut self, dt_s: f64) {
        self.credit = (self.credit + self.per_s * dt_s).min(self.cap);
    }
}

#[derive(Debug)]
struct Sending {
    id: u32,
    name: String,
    payload: Arc<[u8]>,
    /// `None`: as fast as the connection allows.
    rate: Option<Rate>,
    sent: usize,
    /// When its last part went.
    sent_us: u64,
}

impl Sending {
    fn small(&self) -> bool {
        self.payload.len() <= SMALL_LATENT
    }

    /// Bytes of the next part if the event's own rate allows one now.
    fn due(&self, now_us: u64) -> Option<usize> {
        let most = self.rate.map_or(LATENT_CHUNK, |r| Rate::part(r.per_s)).min(if self.sent == 0 { LATENT_FIRST_CHUNK } else { LATENT_CHUNK });
        let part = (self.payload.len() - self.sent).min(most);
        let Some(rate) = &self.rate else { return Some(part) };
        if rate.credit >= part as f64 {
            return Some(part);
        }
        let earned = rate.credit as usize;
        (self.sent > 0 && earned > 0 && now_us.saturating_sub(self.sent_us) >= KEEP_ALIVE_US).then_some(earned)
    }
}

/// Events and their whole payload bytes.
#[derive(Clone, Copy, Debug, Default)]
struct Load {
    events: usize,
    bytes: usize,
}

impl Load {
    fn add(&mut self, bytes: usize) {
        self.events += 1;
        self.bytes += bytes;
    }
}

/// Small events or large ones ([`SMALL_LATENT`]): neither kind waits for the other.
#[derive(Debug, Default)]
struct Lane {
    limit: usize,
    /// Part-sent events.
    open: Load,
    /// The oldest event not started: its place and size.
    waiting: Option<(usize, usize)>,
    /// The open events queued after that one.
    overtook: Load,
}

impl Lane {
    /// Whether event `i` with `len` bytes, not started yet, may start.
    fn may_start(&self, i: usize, len: usize) -> bool {
        let fits = |load: Load, more: &[usize]| load.events + more.len() <= LANE_OPEN && load.bytes + more.iter().sum::<usize>() <= self.limit;
        // The oldest waiting event is overtaken only while it keeps its place: once those before it are done, it
        // fits beside all that overtook it. So a large one always gets its turn.
        fits(self.open, &[len]) && self.waiting.is_none_or(|(oldest, waiting)| oldest == i || fits(self.overtook, &[len, waiting]))
    }
}

/// Latent events on their way to one peer.
#[derive(Debug)]
pub struct LatentSender {
    events: VecDeque<Sending>,
    total: Option<Rate>,
    /// Events that may start.
    starts: Option<Rate>,
    last_us: Option<u64>,
    /// Where the next round starts, so concurrent events take turns.
    turn: usize,
    /// Payload bytes of large events part-sent at once.
    large_open: usize,
}

impl Default for LatentSender {
    fn default() -> Self {
        Self { events: VecDeque::new(), total: None, starts: None, last_us: None, turn: 0, large_open: MAX_LATENT_OPEN_BYTES }
    }
}

impl LatentSender {
    /// The server's, to one player: only each event's rate and the connection limit it.
    pub fn new() -> Self {
        Self::default()
    }

    /// A client's: kept inside what the server allows a player.
    pub fn client() -> Self {
        let starts = Rate { per_s: CLIENT_LATENT_STARTS, credit: CLIENT_LATENT_START_BURST, cap: CLIENT_LATENT_START_BURST };
        Self { total: Some(Rate::bytes(CLIENT_LATENT_RATE)), starts: Some(starts), large_open: MAX_CLIENT_LATENT_OPEN_BYTES, ..Self::default() }
    }

    /// Whether `name` and a payload of `len` bytes can be sent as a latent event.
    pub fn check(name: &str, len: usize) -> Result<(), SendError> {
        if !valid_event_name(name) || name.starts_with(INTERNAL_NAME_PREFIX) {
            return Err(SendError::BadName);
        }
        if len == 0 || len > MAX_LATENT_PAYLOAD {
            return Err(SendError::LatentSize(len));
        }
        Ok(())
    }

    /// Queues event `id` (unique among this sender's events) at `bps` payload bytes a second (0: no limit of
    /// its own).
    pub fn push(&mut self, id: u32, name: &str, payload: Arc<[u8]>, bps: u32) -> Result<(), SendError> {
        Self::check(name, payload.len())?;
        let rate = (bps > 0).then(|| Rate::bytes(f64::from(bps)));
        self.events.push_back(Sending { id, name: name.to_string(), payload, rate, sent: 0, sent_us: 0 });
        Ok(())
    }

    /// The parts due now, at most `room`. Call it every tick, also with no room, so rates keep time.
    pub fn poll(&mut self, now_us: u64, room: usize) -> Vec<Event> {
        let dt = self.last_us.map_or(0.0, |t| now_us.saturating_sub(t) as f64 / 1e6);
        self.last_us = Some(now_us);
        for r in [&mut self.total, &mut self.starts].into_iter().flatten() {
            r.earn(dt);
        }
        for r in self.events.iter_mut().filter(|e| e.sent > 0).filter_map(|e| e.rate.as_mut()) {
            r.earn(dt);
        }
        let mut out = Vec::new();
        let mut idle = 0;
        let mut lanes = self.lanes();
        // Events take turns in the order they came.
        while out.len() < room && idle < self.events.len() {
            let i = self.turn;
            let starting = self.events[i].sent == 0;
            let due = self.events[i].due(now_us).filter(|n| self.total.is_none_or(|r| r.credit >= *n as f64));
            let may_start = || {
                let e = &self.events[i];
                self.starts.is_none_or(|r| r.credit >= 1.0) && lanes[usize::from(!e.small())].may_start(i, e.payload.len())
            };
            let Some(n) = due.filter(|_| !starting || may_start()) else {
                self.turn = (i + 1) % self.events.len();
                idle += 1;
                continue;
            };
            let e = &mut self.events[i];
            for r in [&mut e.rate, &mut self.total].into_iter().flatten() {
                r.credit -= n as f64;
            }
            if let Some(r) = self.starts.as_mut().filter(|_| starting) {
                r.credit -= 1.0;
            }
            let part = if starting { LatentPart::First { name: e.name.clone(), total: e.payload.len() as u32 } } else { LatentPart::More };
            out.push(Event::Latent { id: e.id, part, data: e.payload[e.sent..e.sent + n].to_vec() });
            e.sent += n;
            e.sent_us = now_us;
            idle = 0;
            let done = e.sent == e.payload.len();
            if done {
                self.events.remove(i);
                self.turn = i;
            } else {
                self.turn = i + 1;
            }
            // Back to the front now: an event queued later would otherwise come before those there.
            if self.turn >= self.events.len() {
                self.turn = 0;
            }
            if starting || done {
                lanes = self.lanes();
            }
        }
        out
    }

    /// What is open and waiting in the lane of small, then of large events.
    fn lanes(&self) -> [Lane; 2] {
        let mut lanes = [Lane { limit: SMALL_OPEN_BYTES, ..Default::default() }, Lane { limit: self.large_open, ..Default::default() }];
        for (i, e) in self.events.iter().enumerate() {
            let (lane, len) = (&mut lanes[usize::from(!e.small())], e.payload.len());
            if e.sent > 0 {
                lane.open.add(len);
                if lane.waiting.is_some() {
                    lane.overtook.add(len);
                }
            } else {
                lane.waiting.get_or_insert((i, len));
            }
        }
        lanes
    }

    /// Stops sending event `id`. Returns whether it was still being sent, and what to tell the peer if it has
    /// part of it.
    pub fn cancel(&mut self, id: u32) -> (bool, Option<Event>) {
        let Some(i) = self.events.iter().position(|e| e.id == id) else { return (false, None) };
        let started = self.events.remove(i).is_some_and(|e| e.sent > 0);
        if self.turn > i {
            self.turn -= 1;
        }
        if self.turn >= self.events.len() {
            self.turn = 0;
        }
        (true, started.then(|| Event::Latent { id, part: LatentPart::Cancel, data: Vec::new() }))
    }

    /// The events not wholly handed to the connection yet: (id, bytes sent, bytes in all).
    pub fn progress(&self) -> impl Iterator<Item = (u32, usize, usize)> + '_ {
        self.events.iter().map(|e| (e.id, e.sent, e.payload.len()))
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// The peer is gone or its session started over: nothing half-sent survives.
    pub fn clear(&mut self) {
        self.events.clear();
        self.turn = 0;
    }
}

#[derive(Debug)]
struct Partial {
    name: String,
    total: usize,
    got: usize,
    /// `None`: refused; its parts are counted and thrown away.
    buf: Option<Vec<u8>>,
    /// The first [`LatentReceiver::expire`] after its last part.
    idle_since_us: Option<u64>,
}

/// Puts one peer's latent events back together. Feed it every [`Event::Latent`] from that peer, in the order the
/// connection delivers them.
#[derive(Debug)]
pub struct LatentReceiver {
    open: BTreeMap<u32, Partial>,
    /// Whole payload bytes of the open events together.
    limit: usize,
    /// Parts that made no sense (past the total, an id opened twice) or that opened more than a peer may. The event
    /// they belong to is dropped. Also events that expired.
    pub broken: u64,
    /// Parts of no open event, ignored: the rest of one dropped here, or late ones an honest peer's game queued
    /// just before its session started over.
    pub stray: u64,
}

impl Default for LatentReceiver {
    /// A client's, for events from the server.
    fn default() -> Self {
        Self { open: BTreeMap::new(), limit: MAX_LATENT_OPEN_BYTES + SMALL_OPEN_BYTES, broken: 0, stray: 0 }
    }
}

impl LatentReceiver {
    /// The server's, for events from one client.
    pub fn from_client() -> Self {
        Self { limit: MAX_CLIENT_LATENT_OPEN_BYTES + SMALL_OPEN_BYTES, ..Self::default() }
    }

    /// Takes in one part. Returns the whole event (name, payload) once its last part is in.
    pub fn push(&mut self, id: u32, part: LatentPart, data: &[u8]) -> Option<(String, Vec<u8>)> {
        match part {
            LatentPart::Cancel => {
                // Not broken when unknown: it may name an event dropped here.
                self.open.remove(&id);
                return None;
            }
            LatentPart::First { name, total } => {
                let total = total as usize;
                let held: usize = self.open.values().map(|p| p.total).sum();
                if self.open.remove(&id).is_some()
                    || total > MAX_LATENT_PAYLOAD
                    || self.open.len() >= MAX_LATENT_OPEN
                    || held + total > self.limit
                {
                    self.broken += 1;
                    return None;
                }
                // Memory grows with the bytes that arrive, not with what the peer claims.
                self.open.insert(id, Partial { name, total, got: 0, buf: Some(Vec::new()), idle_since_us: None });
            }
            LatentPart::More => {}
        }
        let Some(p) = self.open.get_mut(&id) else {
            self.stray += 1;
            return None;
        };
        p.got += data.len();
        p.idle_since_us = None;
        if p.got > p.total {
            self.open.remove(&id);
            self.broken += 1;
            return None;
        }
        if let Some(b) = &mut p.buf {
            b.extend_from_slice(data);
        }
        if p.got < p.total {
            return None;
        }
        let p = self.open.remove(&id)?;
        p.buf.map(|b| (p.name, b))
    }

    /// Throws event `id` away, and the rest of its parts as they come.
    pub fn refuse(&mut self, id: u32) {
        if let Some(p) = self.open.get_mut(&id) {
            p.buf = None;
        }
    }

    /// [`LatentReceiver::refuse`]s every open event. Returns how many that were.
    pub fn refuse_all(&mut self) -> u64 {
        self.open.values_mut().filter_map(|p| p.buf.take()).count() as u64
    }

    /// Drops events none of whose parts came for [`LATENT_EXPIRE_US`]. Call it every tick. Returns how many of them
    /// weren't refused already; they count as broken.
    pub fn expire(&mut self, now_us: u64) -> u64 {
        let mut n = 0;
        self.open.retain(|_, p| {
            let keep = now_us.saturating_sub(*p.idle_since_us.get_or_insert(now_us)) < LATENT_EXPIRE_US;
            n += u64::from(!keep && p.buf.is_some());
            keep
        });
        self.broken += n;
        n
    }

    /// Whether event `id` was [`LatentReceiver::refuse`]d and its parts still come.
    pub fn refused(&self, id: u32) -> bool {
        self.open.get(&id).is_some_and(|p| p.buf.is_none())
    }

    /// Forgets every half-received event (the peer's session restarted).
    pub fn reset(&mut self) {
        self.open.clear();
    }

    /// Bytes of memory held for events still arriving.
    pub fn pending(&self) -> usize {
        self.open.values().filter_map(|p| p.buf.as_ref()).map(Vec::capacity).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(n: usize) -> Arc<[u8]> {
        (0..n).map(|i| (i * 31 + n) as u8).collect()
    }

    fn feed(rx: &mut LatentReceiver, evs: Vec<Event>) -> Vec<(String, Vec<u8>)> {
        evs.into_iter()
            .filter_map(|e| match e {
                Event::Latent { id, part, data } => rx.push(id, part, &data),
                _ => unreachable!(),
            })
            .collect()
    }

    fn data_len(evs: &[Event]) -> usize {
        evs.iter().map(|e| if let Event::Latent { data, .. } = e { data.len() } else { 0 }).sum()
    }

    #[test]
    fn events_interleave_and_arrive_whole() {
        let (mut tx, mut rx) = (LatentSender::new(), LatentReceiver::default());
        for (id, n) in [(1, 5000), (2, 1), (3, LATENT_CHUNK), (4, 3000)] {
            tx.push(id, &format!("e{id}"), bytes(n), 0).unwrap();
        }
        let mut got = Vec::new();
        for t in 0..20 {
            let evs = tx.poll(t, 3);
            assert!(evs.len() <= 3);
            got.extend(feed(&mut rx, evs));
        }
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["e2", "e3", "e4", "e1"], "small ones don't wait for the first");
        for (n, b) in &got {
            assert_eq!(b[..], bytes(b.len())[..], "{n}");
        }
        assert!(tx.is_empty());
        assert_eq!((rx.broken, rx.pending()), (0, 0));
    }

    #[test]
    fn rates_hold_for_each_event_and_in_all() {
        let ten_s = |tx: &mut LatentSender| (0..200).map(|i| data_len(&tx.poll(i * 50_000, 100))).sum::<usize>();
        let mut tx = LatentSender::new();
        tx.push(1, "slow", bytes(1_000_000), 100).unwrap();
        assert!((960..=1500).contains(&ten_s(&mut tx)), "100 a second, in whole parts");
        let mut tx = LatentSender::new();
        tx.push(1, "fast", bytes(1_000_000), 50_000).unwrap();
        let n = ten_s(&mut tx);
        assert!((490_000..=501_000).contains(&n), "{n}");
        let mut tx = LatentSender { total: Some(Rate::bytes(10_000.0)), ..Default::default() };
        tx.push(1, "a", bytes(1_000_000), 0).unwrap();
        tx.push(2, "b", bytes(1_000_000), 50_000).unwrap();
        let n = ten_s(&mut tx);
        assert!((98_000..=101_000).contains(&n), "{n}");
        let sent: Vec<usize> = tx.progress().map(|(_, s, _)| s).collect();
        assert!(sent[0].abs_diff(sent[1]) <= LATENT_CHUNK, "they share: {sent:?}");
    }

    #[test]
    fn no_more_is_opened_than_the_receiver_takes() {
        for (mut tx, mut rx) in [(LatentSender::new(), LatentReceiver::default()), (LatentSender::client(), LatentReceiver::from_client())] {
            for id in 0..40 {
                tx.push(id, "small", bytes(2000), 0).unwrap();
            }
            for id in 40..45 {
                tx.push(id, "large", bytes(MAX_LATENT_PAYLOAD), 0).unwrap();
            }
            for id in 45..60 {
                tx.push(id, "middling", bytes(SMALL_LATENT + 1), 0).unwrap();
            }
            let mut got = 0;
            for t in 0..100_000 {
                got += feed(&mut rx, tx.poll(t * 50_000, 8)).len();
                assert!(rx.open.len() <= MAX_LATENT_OPEN);
                if tx.is_empty() {
                    break;
                }
            }
            assert_eq!((got, rx.broken), (60, 0));
        }
    }

    #[test]
    fn small_events_overtake_large_ones_that_fill_the_limit() {
        let (mut tx, mut rx) = (LatentSender::new(), LatentReceiver::default());
        for id in 0..3 {
            tx.push(id, "slow", bytes(MAX_LATENT_PAYLOAD), 1000).unwrap();
        }
        feed(&mut rx, tx.poll(0, 8));
        for id in 3..23 {
            tx.push(id, "small", bytes(2000), 0).unwrap();
        }
        let got: usize = (1..=20).map(|t| feed(&mut rx, tx.poll(t * 50_000, 8)).len()).sum();
        assert_eq!((got, rx.broken), (20, 0));
    }

    #[test]
    fn a_large_event_overtakes_only_while_the_waiting_one_keeps_its_place() {
        let mut tx = LatentSender::new();
        let mib = 1 << 20;
        for (id, size) in [(1, 4 * mib), (2, 3 * mib), (3, 2 * mib), (4, mib)] {
            tx.push(id, "x", bytes(size), 1000).unwrap();
        }
        tx.poll(0, 8);
        let started: Vec<u32> = tx.progress().filter(|(_, sent, _)| *sent > 0).map(|(id, ..)| id).collect();
        assert_eq!(started, [1, 2, 4], "3 waits for room; 4 fits beside it");

        // Others keep coming: the largest one still gets through.
        let (mut tx, mut rx) = (LatentSender::client(), LatentReceiver::from_client());
        tx.push(0, "before", bytes(3 * mib), 0).unwrap();
        tx.poll(0, 1);
        tx.push(1, "largest", bytes(4 * mib), 0).unwrap();
        let mut next = 2;
        for t in 1..20_000 {
            while tx.events.len() < 6 {
                tx.push(next, "more", bytes(200_000), 0).unwrap();
                next += 1;
            }
            if feed(&mut rx, tx.poll(t * 50_000, 100)).iter().any(|(n, _)| n == "largest") {
                assert_eq!(rx.broken, 0);
                return;
            }
        }
        panic!("starved: {:?}", tx.progress().collect::<Vec<_>>());
    }

    #[test]
    fn a_steady_stream_of_new_events_starves_none() {
        let mut tx = LatentSender::client();
        for id in 0..20 {
            tx.push(id, "old", bytes(10), 0).unwrap();
        }
        for t in 0..200 {
            tx.push(20 + t, "new", bytes(10), 0).unwrap();
            tx.poll(u64::from(t) * 100_000, 8);
        }
        let oldest = tx.progress().map(|(id, ..)| id).min().unwrap();
        assert!(oldest >= 150, "events start about in order: {oldest} still waits");
    }

    #[test]
    fn stalled_events_expire_and_slow_ones_do_not() {
        let mut rx = LatentReceiver::from_client();
        let s = |t: u64| t * 1_000_000;
        assert_eq!(rx.expire(s(1000)), 0);
        rx.push(1, LatentPart::First { name: "x".into(), total: 100 }, b"ab");
        assert_eq!(rx.expire(s(1001)), 0);
        assert_eq!(rx.expire(s(1055)), 0);
        rx.push(1, LatentPart::More, b"cd");
        assert_eq!(rx.expire(s(1056)), 0);
        assert_eq!(rx.expire(s(1110)), 0, "it moved on 55 s ago");
        assert_eq!(rx.expire(s(1117)), 1);
        assert_eq!((rx.pending(), rx.open.len(), rx.broken), (0, 0, 1));
        rx.push(1, LatentPart::More, b"ef");
        assert_eq!((rx.broken, rx.stray), (1, 1), "what still comes is ignored");

        // The slowest rate there is.
        let mut tx = LatentSender::client();
        tx.push(1, "slow", bytes(EVENT_CHUNK + 100), 1).unwrap();
        let mut whole = None;
        for t in 0..200 {
            if let Some(e) = feed(&mut rx, tx.poll(s(2000 + t), 8)).pop() {
                whole = Some((t, e.1.len()));
            }
            assert_eq!(rx.expire(s(2000 + t)), 0);
        }
        let (t, n) = whole.expect("never came");
        assert_eq!(n, EVENT_CHUNK + 100);
        assert!((95..=110).contains(&t), "100 bytes at 1 a second: {t}");
    }

    #[test]
    fn cancel_tells_the_peer_only_what_it_saw() {
        let (mut tx, mut rx) = (LatentSender::new(), LatentReceiver::default());
        tx.push(1, "a", bytes(5000), 0).unwrap();
        tx.push(2, "b", bytes(5000), 0).unwrap();
        feed(&mut rx, tx.poll(0, 1));
        assert_eq!(tx.cancel(2), (true, None));
        let (was, ev) = tx.cancel(1);
        assert!(was && rx.pending() > 0);
        feed(&mut rx, ev.into_iter().collect());
        assert_eq!((rx.pending(), rx.broken), (0, 0));
        assert_eq!(tx.cancel(1), (false, None));
        assert!(tx.poll(1, 8).is_empty());
    }

    #[test]
    fn bad_events_are_refused_on_both_ends() {
        let mut tx = LatentSender::new();
        assert_eq!(tx.push(1, "", bytes(1), 0), Err(SendError::BadName));
        assert_eq!(tx.push(1, "__sixm_internal:x", bytes(1), 0), Err(SendError::BadName));
        assert_eq!(tx.push(1, "x", bytes(0), 0), Err(SendError::LatentSize(0)));
        assert_eq!(tx.push(1, "x", bytes(MAX_LATENT_PAYLOAD + 1), 0), Err(SendError::LatentSize(MAX_LATENT_PAYLOAD + 1)));

        let first = |total| LatentPart::First { name: "x".into(), total };
        let mut rx = LatentReceiver::default();
        assert_eq!(rx.push(9, LatentPart::More, b"x"), None);
        assert_eq!(rx.push(1, first(3), b"ab"), None);
        assert_eq!(rx.push(1, LatentPart::More, b"cd"), None, "past its total");
        assert_eq!(rx.push(2, first(4), b"ab"), None);
        assert_eq!(rx.push(2, first(4), b"ab"), None, "opened twice");
        assert_eq!((rx.broken, rx.stray, rx.pending()), (2, 1, 0));
        // A refused event is counted to its end, then its id is free again.
        rx.push(3, first(4), b"ab");
        rx.refuse(3);
        assert!(rx.refused(3));
        assert_eq!(rx.push(3, LatentPart::More, b"cd"), None);
        assert!(!rx.refused(3));
        assert_eq!(rx.push(3, first(2), b"ab"), Some(("x".into(), b"ab".to_vec())));
        assert_eq!(rx.broken, 2);
    }
}
