//! `Connection`: one end of a peer link, with no I/O of its own. It stamps outgoing packets
//! (`seq`, `ack`, `ackbits`, reliable part) and makes sense of incoming ones (duplicates, stale
//! packets, acks, in-order reliable delivery). The caller owns the socket and the clock.

use std::collections::{BTreeMap, VecDeque};

use revived_proto::{Event, Header, Message, Packet, SnapshotEntry, SnapshotUpdate, Value, MAX_PACKET, MAX_RELIABLE_IN_FLIGHT, MAX_STATE_PACKED, STATE_CHUNK};

use crate::baseline::SentStates;
use crate::bulk::BulkLane;
use crate::seq::{seq_diff, seq_newer};

/// How many sent packets we remember for acks. Must cover `ackbits` (32) plus slack.
const SENT_WINDOW: usize = 256;
/// Answer after this many packets at the latest: an ack names the newest 33.
const ACK_AT_LEAST_EVERY: u32 = 24;
/// Bytes kept free in a packet for the header and reliable-part count.
const RELIABLE_OVERHEAD: usize = 1;
/// Largest gap ahead of the next expected `rseq` we buffer. The sender has at most 8 in flight.
const RECV_WINDOW: i32 = 1024;

#[derive(Clone, Copy, Default)]
struct Sent {
    seq: u16,
    /// Its place among all packets sent, counted without wrapping.
    index: u64,
    valid: bool,
    /// The peer said it arrived.
    arrived: bool,
    rseqs: [u16; MAX_RELIABLE_IN_FLIGHT],
    count: u8,
}

/// What an incoming packet turned into.
#[derive(Clone, Debug, PartialEq)]
pub struct Received {
    pub msg: Message,
    /// Reliable events now deliverable, in order. They may come from earlier packets that were
    /// waiting on a gap.
    pub events: Vec<Event>,
    /// False if a newer packet already arrived. Newest-wins messages (State, Snapshot) should
    /// then be ignored, or fed to an `InterpBuffer`, which sorts by time anyway.
    pub newest: bool,
}

/// Counters for logs and perf.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub sent: u64,
    pub received: u64,
    pub duplicates: u64,
    pub stale: u64,
    pub acked: u64,
    pub events_sent: u64,
    pub events_delivered: u64,
}

pub struct Connection {
    pub session: u32,
    /// SixM (protocol 27): the encrypted channel this session's packets go out on, and must come in on.
    pub channel: revived_proto::ChannelId,
    next_seq: u16,
    /// `next_seq` counted without wrapping.
    next_index: u64,
    sent: Box<[Sent; SENT_WINDOW]>,
    /// Newest seq received from the peer and which of the 32 before it arrived.
    remote_seq: Option<u16>,
    // Extended receive sequence for comparing accepted packets across u16 wrap.
    remote_index: u64,
    recv_bits: u32,
    next_rseq: u16,
    in_flight: VecDeque<InFlight>,
    /// Ticks begun with [`Connection::begin_tick`]; 0 on an end that never does.
    tick: u32,
    /// Packets taken in since the last one built, which carried their acks.
    unanswered: u32,
    queued: VecDeque<Event>,
    next_expected_rseq: u16,
    early: BTreeMap<u16, Event>,
    /// SixM v0.4 (protocol 32): the pieces so far of a large state value, and whether they were too many for one.
    state_pieces: Vec<u8>,
    state_overflow: bool,
    /// SixM v0.2 (protocol 20): player states sent, for snapshot deltas. Here because it must live exactly as long
    /// as the sequence numbers it refers to.
    states: SentStates,
    /// SixM v0.4 (protocol 23): script downloads and latent events, beside `in_flight` and `queued`.
    pub(crate) bulk: BulkLane,
    pub stats: Stats,
}

struct InFlight {
    rseq: u16,
    ev: Event,
    /// The tick it first went out in, once it has.
    first: Option<u32>,
    /// The tick it last went out in.
    last: u32,
}

/// Events that go ahead of queued bulk data (see [`Connection::send_event`]).
fn urgent(ev: &Event) -> bool {
    matches!(ev, Event::WorldObject { .. } | Event::Shot { .. } | Event::Hit { .. } | Event::Wanted { .. } | Event::Outfit { .. } | Event::Chat { .. } | Event::PvpState { .. }
        | Event::StreamIn { .. } | Event::StreamOut { .. } | Event::StreamPolicy { .. }
        // SixM v0.2 (protocol 7): combat can't wait behind bulk data.
        | Event::Projectile { .. } | Event::Explosion { .. } | Event::Health { .. } | Event::Death { .. } | Event::Respawn { .. }
        // SixM v0.2 (protocol 17): a wanted level the server set, and the bucket's rules.
        | Event::WantedSet { .. } | Event::WantedRules { .. }
        // SixM v0.2 (protocol 24): how another player looks right now.
        | Event::Sit { .. } | Event::WeaponLook { .. })
}

impl Connection {
    pub fn new(session: u32) -> Self {
        Self {
            session,
            channel: Default::default(),
            next_seq: 0,
            next_index: 0,
            sent: Box::new([Sent::default(); SENT_WINDOW]),
            remote_seq: None,
            remote_index: 32, // room for late packets preceding the first arrival
            recv_bits: 0,
            next_rseq: 0,
            in_flight: VecDeque::new(),
            tick: 0,
            unanswered: 0,
            queued: VecDeque::new(),
            next_expected_rseq: 0,
            early: BTreeMap::new(),
            state_pieces: Vec::new(),
            state_overflow: false,
            states: SentStates::default(),
            bulk: BulkLane::default(),
            stats: Stats::default(),
        }
    }

    /// Queues a reliable event. It rides in every packet from now until acked, or as [`Connection::begin_tick`] says.
    /// SixM v0.4 (protocol 23): script downloads and latent events go to the bulk lane instead
    /// ([`Connection::bulk_poll`]): in order among themselves, not with the other events.
    pub fn send_event(&mut self, ev: Event) {
        if revived_proto::bulk::is_bulk(&ev) {
            return self.bulk.tx.push(ev);
        }
        // A123 (c93-81-dry: a broken display case reached a player who had just walked into the area 5 to
        // 18 s late, behind the area's ped outfits): what a player does goes ahead of bulk world data still
        // waiting here. Only events that name their subject on their own (no ambient key, whose meaning
        // depends on the AmbientHost before it) may jump, and they keep their order among themselves.
        if let Event::Leave { id } = ev {
            self.states.forget(id); // only to free it
        }
        if urgent(&ev) {
            // SixM: a slot can change owners while the reliable window is full.
            // Jump bulk only after the latest roster change, so a new player's
            // chat or outfit cannot arrive before their Join or the old Leave.
            let at = self.queued.iter()
                .rposition(|q| urgent(q) || matches!(q, Event::Join { .. } | Event::Leave { .. }))
                .map_or(0, |i| i + 1);
            self.queued.insert(at, ev);
        } else {
            self.queue(ev);
        }
        self.fill_in_flight();
    }

    /// SixM v0.4 (protocol 32): a state value too large for one event goes in pieces: `StateChunk`s, then the event
    /// with the last one. Urgent events may land between them, other state events can't.
    fn queue(&mut self, mut ev: Event) {
        if let Event::StateSet { value: Some(Value::Packed(bytes)), .. } | Event::StateWrite { value: Some(Value::Packed(bytes)), .. } = &mut ev {
            while bytes.len() > STATE_CHUNK {
                let rest = bytes.split_off(STATE_CHUNK);
                self.queued.push_back(Event::StateChunk { data: std::mem::replace(bytes, rest) });
            }
        }
        self.queued.push_back(ev);
    }

    /// The event with a large state value's earlier pieces back in front, or `None` if it is a piece or broken.
    fn join_pieces(&mut self, mut ev: Event) -> Option<Event> {
        match &mut ev {
            Event::StateChunk { data } => {
                if self.state_pieces.len() + data.len() > MAX_STATE_PACKED {
                    self.state_overflow = true;
                    self.state_pieces = Vec::new();
                } else if !self.state_overflow {
                    self.state_pieces.append(data);
                }
                return None;
            }
            Event::StateSet { value, .. } | Event::StateWrite { value, .. } => {
                let mut whole = std::mem::take(&mut self.state_pieces);
                let overflow = std::mem::take(&mut self.state_overflow);
                if let Some(Value::Packed(tail)) = value {
                    whole.append(tail);
                    let whole = Value::Packed(whole);
                    if overflow || !whole.is_valid() {
                        return None;
                    }
                    *value = Some(whole);
                }
            }
            _ => {}
        }
        Some(ev)
    }

    /// True once any packet from the peer has been taken in.
    pub fn heard_from_peer(&self) -> bool {
        self.remote_seq.is_some()
    }

    /// Reliable events not yet acked, in flight or queued.
    pub fn unacked_events(&self) -> usize {
        self.in_flight.len() + self.queued.len()
    }

    /// SixM v0.4 (protocol 23): stands for every reliable event sent so far; see [`Connection::events_arrived`].
    pub fn events_mark(&self) -> u64 {
        self.stats.events_sent + self.queued.len() as u64
    }

    /// Whether the peer has every reliable event sent before `mark` was taken.
    pub fn events_arrived(&self, mark: u64) -> bool {
        self.in_flight.front().is_none_or(|oldest| self.stats.events_sent - u64::from(self.next_rseq.wrapping_sub(oldest.rseq)) >= mark)
    }

    /// SixM v0.4 (protocol 23): how many more [`revived_proto::bulk::BULK_CHUNK`]s of bulk data to queue now.
    pub fn bulk_room(&mut self, now_us: u64) -> usize {
        self.bulk.tx.room(now_us)
    }

    /// The most bytes a second the bulk lane sends.
    pub fn set_bulk_rate(&mut self, bytes_per_s: u32) {
        self.bulk.tx.set_rate(bytes_per_s);
    }

    /// SixM v0.4: packets the peer sent up to the newest that came, counted from the first that came.
    pub fn due(&self) -> u64 {
        self.remote_index
    }

    pub fn bulk_stats(&self) -> crate::bulk::BulkStats {
        self.bulk.stats()
    }

    /// Bulk data and acks due now. Call it every tick. They take no sequence numbers, so any number of them leaves the
    /// acks of the other packets, 33 at a time, alone.
    pub fn bulk_poll(&mut self, now_us: u64) -> Vec<Packet> {
        let ack = self.bulk.rx.ack(true);
        ack.into_iter().chain(self.bulk.tx.poll(now_us)).map(|msg| self.unsequenced(msg)).collect()
    }

    /// Takes in a `Bulk` or `BulkAck` of this session, which must not go to [`Connection::receive`]. Returns the events
    /// now deliverable and packets to send right away. `Err` gives any other packet back.
    pub fn receive_bulk(&mut self, p: Packet, now_us: u64) -> Result<(Vec<Event>, Vec<Packet>), Packet> {
        match p.msg {
            Message::Bulk { seq, data } => {
                let events = self.bulk.rx.receive(seq, data);
                Ok((events, self.bulk.rx.ack(false).map(|m| self.unsequenced(m)).into_iter().collect()))
            }
            Message::BulkAck { next, sack } => {
                self.bulk.tx.acked(next, &sack, now_us);
                Ok(Default::default())
            }
            _ => Err(p),
        }
    }

    fn unsequenced(&self, msg: Message) -> Packet {
        Packet { header: Header { session: self.session, channel: self.channel, ..Default::default() }, events: Vec::new(), msg }
    }

    fn fill_in_flight(&mut self) {
        while self.in_flight.len() < MAX_RELIABLE_IN_FLIGHT {
            let Some(ev) = self.queued.pop_front() else { break };
            self.in_flight.push_back(InFlight { rseq: self.next_rseq, ev, first: None, last: 0 });
            self.next_rseq = self.next_rseq.wrapping_add(1);
            self.stats.events_sent += 1;
        }
    }

    /// SixM v0.3: a new tick of a server that sends several packets a tick. From the first call on, a reliable event
    /// rides in at most one packet a tick: the tick it is first sent, the next one, and every second one after that
    /// until acked. Riding in all of them, as without this, multiplies its bytes by the number of packets.
    pub fn begin_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1).max(1);
    }

    fn rides_now(&self, e: &InFlight) -> bool {
        let Some(first) = e.first.filter(|_| self.tick > 0) else { return true };
        e.last != self.tick && self.tick.wrapping_sub(first) % 2 == 1
    }

    /// Whether the next packet would carry a reliable event.
    pub fn events_due(&self) -> bool {
        self.in_flight.iter().any(|e| self.rides_now(e))
    }

    /// Whether the peer waits for acks that no packet built since carries: past 32 packets the oldest can't be acked.
    pub fn acks_overdue(&self) -> bool {
        self.unanswered >= ACK_AT_LEAST_EVERY
    }

    /// A packet around `msg` numbered `ahead` past the next one, built without touching any state
    /// (B92 parting Bye). The peer takes it as its newest packet as long as fewer than `ahead`
    /// packets are sent after it is built, and `ahead` stays below half the sequence space.
    pub fn build_detached(&self, msg: Message, ahead: u16) -> Packet {
        let header = Header {
            session: self.session,
            channel: self.channel,
            seq: self.next_seq.wrapping_add(ahead),
            ack: self.remote_seq.unwrap_or(u16::MAX),
            ack_bits: if self.remote_seq.is_some() { self.recv_bits } else { 0 },
        };
        Packet { header, events: Vec::new(), msg }
    }

    /// Builds the next outgoing packet around `msg`, with acks and every in-flight event that fits.
    pub fn build(&mut self, msg: Message) -> Packet {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        let header = Header {
            session: self.session,
            channel: self.channel,
            seq,
            ack: self.remote_seq.unwrap_or(u16::MAX),
            ack_bits: if self.remote_seq.is_some() { self.recv_bits } else { 0 },
        };
        let mut p = Packet { header, events: Vec::new(), msg };
        let base = p.encode().map(|b| b.len()).unwrap_or(MAX_PACKET);
        let mut room = MAX_PACKET.saturating_sub(base + RELIABLE_OVERHEAD);
        let mut rec = Sent { seq, index: self.next_index, valid: true, ..Default::default() };
        for i in 0..self.in_flight.len() {
            if !self.rides_now(&self.in_flight[i]) {
                continue;
            }
            let e = &mut self.in_flight[i];
            let n = e.ev.wire_len();
            if n > room {
                break;
            }
            room -= n;
            e.first.get_or_insert(self.tick);
            e.last = self.tick;
            rec.rseqs[rec.count as usize] = e.rseq;
            rec.count += 1;
            p.events.push((e.rseq, e.ev.clone()));
        }
        self.unanswered = 0;
        self.sent[seq as usize % SENT_WINDOW] = rec;
        self.next_index += 1;
        self.stats.sent += 1;
        p
    }

    /// SixM v0.2 (protocol 20): how to tell the peer `e` in the *next* packet: what changed since the newest state
    /// of that player it acknowledged, or the whole state. Every update returned must go into the next
    /// [`Connection::build`]. `None` if it takes more than `room` bytes: nothing is recorded then.
    /// `e.state` must be [`revived_proto::PlayerState::as_received`].
    pub fn snapshot_update(&mut self, e: &SnapshotEntry, room: usize) -> Option<SnapshotUpdate> {
        let sent = &self.sent;
        self.states.update(self.next_index, e, room, |index| {
            let s = &sent[index as usize % SENT_WINDOW];
            s.index == index && s.arrived
        })
    }

    /// Where a packet stands among all those from the peer, counted without wrapping: the
    /// [`Connection::packet_index`] it gets if it is accepted.
    pub(crate) fn index_if_accepted(&self, seq: u16) -> u64 {
        self.remote_seq.map_or(self.remote_index, |r| self.remote_index.saturating_add_signed(i64::from(seq_diff(seq, r))))
    }

    /// Index of an accepted packet still inside the 32-packet receive window.
    pub(crate) fn packet_index(&self, seq: u16) -> u64 {
        self.remote_index - u64::from(self.remote_seq.unwrap().wrapping_sub(seq))
    }

    /// Takes in a packet from the peer. `None` for a duplicate or a packet too old to place.
    pub fn receive(&mut self, p: Packet) -> Option<Received> {
        self.stats.received += 1;
        self.process_acks(p.header.ack, p.header.ack_bits);

        let seq = p.header.seq;
        let newest = match self.remote_seq {
            None => {
                self.remote_seq = Some(seq);
                self.recv_bits = 0;
                true
            }
            Some(r) if seq_newer(seq, r) => {
                let d = seq_diff(seq, r) as u32;
                self.remote_index += u64::from(d);
                self.recv_bits = if d > 32 { 0 } else { ((self.recv_bits as u64) << d | 1u64 << (d - 1)) as u32 };
                self.remote_seq = Some(seq);
                true
            }
            Some(r) if seq == r => {
                self.stats.duplicates += 1;
                return None;
            }
            Some(r) => {
                let d = seq_diff(r, seq) as u32; // 1.. behind
                if d > 32 {
                    self.stats.stale += 1;
                    return None;
                }
                let bit = 1u32 << (d - 1);
                if self.recv_bits & bit != 0 {
                    self.stats.duplicates += 1;
                    return None;
                }
                self.recv_bits |= bit;
                false
            }
        };

        for (rseq, ev) in p.events {
            let ahead = seq_diff(rseq, self.next_expected_rseq);
            if (0..RECV_WINDOW).contains(&ahead) {
                self.early.entry(rseq).or_insert(ev);
            }
        }
        self.unanswered += 1;
        let mut events = Vec::new();
        while let Some(ev) = self.early.remove(&self.next_expected_rseq) {
            self.next_expected_rseq = self.next_expected_rseq.wrapping_add(1);
            // SixM v0.4 (protocol 23): only the bulk lane carries these.
            if revived_proto::bulk::is_bulk(&ev) {
                self.bulk.rx.broken += 1;
                continue;
            }
            events.extend(self.join_pieces(ev));
        }
        self.stats.events_delivered += events.len() as u64;
        Some(Received { msg: p.msg, events, newest })
    }

    pub(crate) fn process_acks(&mut self, ack: u16, bits: u32) {
        let ack_one = |s: u16, this: &mut Self| {
            let slot = &mut this.sent[s as usize % SENT_WINDOW];
            if slot.valid && slot.seq == s {
                slot.valid = false;
                slot.arrived = true;
                this.stats.acked += 1;
                let acked = &slot.rseqs[..slot.count as usize];
                if !acked.is_empty() {
                    this.in_flight.retain(|e| !acked.contains(&e.rseq));
                }
            }
        };
        ack_one(ack, self);
        for i in 0..32 {
            if bits & (1 << i) != 0 {
                ack_one(ack.wrapping_sub(i + 1), self);
            }
        }
        self.fill_in_flight();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_proto::netevent::Arg;
    use revived_proto::BagId;

    fn ping(c: &mut Connection) -> Packet {
        c.build(Message::Ping { t0: 0 })
    }

    fn state(key: &str, value: Value) -> Event {
        Event::StateSet { bag: BagId::Global, key: key.into(), rev: 1, value: Some(value) }
    }

    fn table(n: usize) -> Value {
        Value::packed(Arg::Array(vec![Arg::Str(vec![b'x'; n]), Arg::Int(n as i64)])).unwrap()
    }

    #[test]
    fn large_state_values_arrive_whole_and_in_order_through_loss_and_other_events() {
        let (mut a, mut b) = (Connection::new(1), Connection::new(1));
        let sent: Vec<Event> = vec![
            state("small", table(10)),
            state("big", table(5000)),
            Event::StateWrite { bag: BagId::Player(1), key: "exact".into(), value: Some(table(2 * STATE_CHUNK - 9)) },
            state("plain", Value::Int(3)),
            state("largest", table(8000)),
        ];
        let mut got = Vec::new();
        for (i, ev) in sent.iter().enumerate() {
            a.send_event(ev.clone());
            if i == 1 {
                a.send_event(Event::Chat { id: 1, text: "ahead".into() }); // jumps into the middle of the pieces
            }
        }
        for i in 0..2000 {
            let p = ping(&mut a);
            for (_, ev) in &p.events {
                assert!(ev.wire_len() <= STATE_CHUNK + 100);
            }
            if i % 5 != 0 {
                got.extend(b.receive(p).unwrap().events);
            }
            let back = ping(&mut b);
            if i % 3 != 0 {
                a.receive(back);
            }
        }
        assert_eq!(a.unacked_events(), 0);
        let states: Vec<Event> = got.iter().filter(|e| !matches!(e, Event::Chat { .. })).cloned().collect();
        assert_eq!(states, sent);
        assert_eq!(got.len(), sent.len() + 1);
    }

    #[test]
    fn broken_state_pieces_are_dropped() {
        let piece = |n: usize| Event::StateChunk { data: vec![0x90; n] };
        let deliver = |events: Vec<Event>| {
            let (mut a, mut b) = (Connection::new(1), Connection::new(1));
            let mut got = Vec::new();
            for ev in events {
                a.queued.push_back(ev);
                a.fill_in_flight();
                let p = ping(&mut a);
                got.extend(b.receive(p).unwrap().events);
                let back = ping(&mut b);
                a.receive(back);
            }
            got
        };
        // Not MessagePack; more than a value may take; pieces without a packed value after them.
        assert_eq!(deliver(vec![state("k", Value::Packed(vec![0xc1]))]), []);
        let mut much: Vec<Event> = (0..40).map(|_| piece(STATE_CHUNK)).collect();
        much.push(state("k", table(3)));
        much.push(state("next", table(3)));
        assert_eq!(deliver(much), [state("next", table(3))]);
        assert_eq!(deliver(vec![piece(4), state("k", Value::Int(1)), state("t", table(3))]), [state("k", Value::Int(1)), state("t", table(3))]);
    }

    #[test]
    fn acks_and_bits_track_what_arrived() {
        let (mut a, mut b) = (Connection::new(9), Connection::new(9));
        let p0 = ping(&mut a);
        let _lost = ping(&mut a);
        let p2 = ping(&mut a);
        assert!(b.receive(p0).unwrap().newest);
        assert!(b.receive(p2).unwrap().newest);
        let reply = ping(&mut b);
        assert_eq!(reply.header.session, 9);
        assert_eq!(reply.header.ack, 2);
        assert_eq!(reply.header.ack_bits, 0b10, "seq 0 arrived, seq 1 didn't");
        a.receive(reply);
        assert_eq!(a.stats.acked, 2);
    }

    #[test]
    fn duplicates_and_late_packets() {
        let (mut a, mut b) = (Connection::new(0), Connection::new(0));
        let p: Vec<_> = (0..40).map(|_| ping(&mut a)).collect();
        assert!(b.receive(p[5].clone()).unwrap().newest);
        assert!(b.receive(p[5].clone()).is_none());
        let late = b.receive(p[4].clone()).unwrap();
        assert!(!late.newest);
        assert!(b.receive(p[4].clone()).is_none());
        b.receive(p[39].clone()).unwrap();
        assert!(b.receive(p[6].clone()).is_none(), "33 behind: too old to place");
        assert_eq!((b.stats.duplicates, b.stats.stale), (2, 1));
    }

    #[test]
    fn with_ticks_an_event_rides_once_a_tick_and_less_often_after_two() {
        let mut a = Connection::new(0);
        a.send_event(Event::Leave { id: 3 });
        let rode: Vec<usize> = (0..7)
            .map(|_| {
                a.begin_tick();
                let due = a.events_due();
                let n = (0..3).map(|_| ping(&mut a).events.len()).sum();
                assert_eq!((due, a.events_due()), (n == 1, false));
                n
            })
            .collect();
        assert_eq!(rode, [1, 1, 0, 1, 0, 1, 0]);
        a.send_event(Event::Leave { id: 4 });
        assert_eq!(ping(&mut a).events.len(), 1, "a new one goes at once, and only it");
    }

    #[test]
    fn an_answer_is_overdue_before_the_oldest_ack_is_lost() {
        let (mut a, mut b) = (Connection::new(0), Connection::new(0));
        for _ in 0..200 {
            b.receive(ping(&mut a)).unwrap();
            if b.acks_overdue() {
                a.receive(ping(&mut b)).unwrap();
            }
        }
        assert_eq!(a.stats.acked, 192, "all but those since the last answer");
    }

    #[test]
    fn events_resend_until_acked_then_stop() {
        let (mut a, mut b) = (Connection::new(0), Connection::new(0));
        a.send_event(Event::Leave { id: 3 });
        let lost = ping(&mut a);
        assert_eq!(lost.events.len(), 1);
        let p = ping(&mut a);
        assert_eq!(p.events, lost.events, "resent while unacked");
        assert_eq!(b.receive(p).unwrap().events, vec![Event::Leave { id: 3 }]);
        assert!(b.receive(lost).unwrap().events.is_empty(), "late copy not delivered twice");
        a.receive(ping(&mut b));
        assert_eq!(a.unacked_events(), 0);
        assert!(ping(&mut a).events.is_empty());
    }

    #[test]
    fn a_mark_is_reached_once_what_was_sent_before_it_arrived() {
        let (mut a, mut b) = (Connection::new(0), Connection::new(0));
        assert!(a.events_arrived(a.events_mark()));
        (0..MAX_RELIABLE_IN_FLIGHT as u8 + 2).for_each(|id| a.send_event(Event::Leave { id }));
        let mark = a.events_mark();
        a.send_event(Event::Leave { id: 100 });
        for arrived in [false, true] {
            b.receive(ping(&mut a)).unwrap();
            a.receive(ping(&mut b));
            assert_eq!(a.events_arrived(mark), arrived, "a window at a time");
        }
        a.send_event(Event::Leave { id: 101 });
        assert!(a.events_arrived(mark) && !a.events_arrived(a.events_mark()));
    }

    #[test]
    fn events_of_the_bulk_lane_are_refused_outside_it() {
        let (mut a, mut b) = (Connection::new(0), Connection::new(0));
        let part = Event::Latent { id: 1, part: revived_proto::netevent::LatentPart::More, data: vec![1] };
        let mut p = ping(&mut a);
        p.events = vec![(0, part), (1, Event::Leave { id: 3 })];
        assert_eq!(b.receive(p).unwrap().events, [Event::Leave { id: 3 }]);
        assert_eq!(b.bulk_stats().broken, 1);
    }

    #[test]
    fn in_flight_limit_and_packet_size() {
        let mut a = Connection::new(0);
        for _ in 0..20 {
            a.send_event(Event::Chat { id: 1, text: "x".repeat(200) });
        }
        let p = ping(&mut a);
        assert!(p.events.len() <= MAX_RELIABLE_IN_FLIGHT);
        assert!(p.encode().unwrap().len() <= MAX_PACKET);
        assert_eq!(p.events.len(), 5, "five 206-byte chats fit beside a ping");
        assert_eq!(a.unacked_events(), 20);
    }

    #[test]
    fn slot_reuse_keeps_player_events_with_their_occupant() {
        let (mut sender, mut receiver) = (Connection::new(1), Connection::new(1));
        let filler = Event::AmbientOutfit { key: 1, items: vec![[1, 2]] };
        for _ in 0..MAX_RELIABLE_IN_FLIGHT {
            sender.send_event(filler.clone());
        }
        let old_look = Event::VehicleLook { id: 2, key: 0, items: vec![9] };
        let leave = Event::Leave { id: 2 };
        let join = Event::Join { id: 2, name: "new".into() };
        let outfit = Event::Outfit { id: 2, items: vec![[3, 4]] };
        let chat = Event::Chat { id: 2, text: "hello".into() };
        let state = Event::PvpState { id: 2, flags: 0, team: 0 };
        for event in [&old_look, &leave, &join, &filler, &outfit, &chat, &state] {
            sender.send_event(event.clone());
        }

        // Acknowledge the full window, then check the order delivered at the other end.
        let first = receiver.receive(ping(&mut sender)).unwrap();
        assert_eq!(first.events.len(), MAX_RELIABLE_IN_FLIGHT);
        sender.receive(ping(&mut receiver)).unwrap();
        let next = receiver.receive(ping(&mut sender)).unwrap();
        assert_eq!(next.events, [old_look, leave, join, outfit, chat, state, filler]);
    }

    #[test]
    fn urgent_events_go_ahead_of_queued_bulk() {
        let mut c = Connection::new(1);
        const WINDOW: u16 = MAX_RELIABLE_IN_FLIGHT as u16;
        for k in 0..WINDOW + 12 {
            c.send_event(Event::AmbientOutfit { key: k, items: vec![[1, 2]] });
        }
        c.send_event(Event::WorldObject { id: 0, model: 7, pos: [1.0, 2.0, 3.0], state: 1 });
        c.send_event(Event::Wanted { id: 0, level: 2 });
        // A window of outfits is in flight already; the two urgent events are next, in their own order.
        assert!(matches!(c.queued[0], Event::WorldObject { .. }));
        assert!(matches!(c.queued[1], Event::Wanted { .. }));
        assert!(matches!(c.queued[2], Event::AmbientOutfit { key: WINDOW, .. }));
    }
}
