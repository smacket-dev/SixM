//! SixM v0.4 (protocol 23): the bulk lane of a connection (docs/protocol.md "Bulk lane"): client script downloads and
//! latent events, in order among themselves, beside the ordinary reliable events rather than among them.
//!
//! [`BulkSender`] packs events into packet-sized segments and keeps a window of them on their way. The window follows
//! the path: it grows while segments arrive and shrinks when too many are lost or when they start to queue somewhere
//! (their round trip grows), so a download leaves room for the game's own packets. A rate per connection caps it.
//! [`BulkReceiver`] puts segments back in order and says what arrived. Neither does I/O nor reads a clock.

use std::collections::{BTreeMap, VecDeque};

use revived_proto::bulk::{pack, unpack, MAX_SEGMENT_EVENTS, MAX_WINDOW, SEGMENT_BYTES};
use revived_proto::{Event, Message, MAX_PACKET};

/// Bytes a second one connection's bulk lane sends at most, unless told otherwise ([`BulkSender::set_rate`]).
pub const DEFAULT_RATE: u32 = 256 * 1024;
/// The window a connection starts with and never goes below, in segments.
const START_WINDOW: f64 = 10.0;
const MIN_WINDOW: f64 = 4.0;
/// Unused rate is kept for this long: two server ticks.
const CREDIT_S: f64 = 0.1;
/// Losses up to this share are taken for the link's own, not for a full queue.
const LOSS_OK: f64 = 0.03;
/// Segments whose fate must be known before their losses are judged...
const LOSS_SAMPLE: u32 = 40;
/// ...unless a round loses this share, and more than a few.
const LOSS_BURST: f64 = 0.2;
/// The shortest round trip is remembered for one to two of these, so a new path is noticed.
const BASE_RTT_US: u64 = 10_000_000;
/// The round trip assumed before one is measured.
const FIRST_RTT_US: f64 = 200_000.0;
/// The receiver acknowledges at least every this many segments, and the rest on its next poll.
const ACK_EVERY: u32 = 2;

struct Segment {
    data: Vec<u8>,
    /// When it last went out, and its place among all transmissions.
    sent_us: u64,
    order: u64,
    resent: bool,
    state: State,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Flying,
    Lost,
    Arrived,
}

/// What a window's worth of segments showed about the path.
#[derive(Default)]
struct Round {
    /// Over once a transmission from here on arrives.
    ends: u64,
    arrived: u32,
    lost: u32,
    min_rtt_us: Option<u64>,
    /// The sum and number of round trips measured.
    rtts: (u64, u32),
    /// The window, not the rate or a lack of data, held the sender back.
    limited: bool,
}

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BulkStats {
    pub sent: u64,
    pub resent: u64,
    /// Segments that arrived but made no sense, and events of this lane that came outside it.
    pub broken: u64,
}

pub struct BulkSender {
    queue: VecDeque<Event>,
    /// Segments not known to have arrived, and those after them; the first has number `first`.
    segments: VecDeque<Segment>,
    first: u32,
    flying: usize,
    order: u64,
    /// The newest transmission known to have arrived.
    newest_arrived: Option<u64>,
    window: f64,
    /// The window doubles each round, up to `slow_start_to`.
    slow_start: bool,
    slow_start_to: f64,
    srtt_us: Option<f64>,
    rttvar_us: f64,
    /// The shortest round trip of this stretch of [`BASE_RTT_US`] and of the one before.
    base_rtt: [Option<u64>; 2],
    base_since_us: u64,
    round: Round,
    /// Segments arrived and lost since losses were last judged.
    sample: (u32, u32),
    /// The round in progress still shows the window before the last cut.
    settling: bool,
    /// Timeouts since the last ack.
    timeouts: u32,
    rate: f64,
    credit: f64,
    now_us: Option<u64>,
    stats: BulkStats,
}

impl Default for BulkSender {
    fn default() -> Self {
        let mut s = Self {
            queue: VecDeque::new(),
            segments: VecDeque::new(),
            first: 0,
            flying: 0,
            order: 0,
            newest_arrived: None,
            window: START_WINDOW,
            slow_start: true,
            slow_start_to: f64::INFINITY,
            srtt_us: None,
            rttvar_us: 0.0,
            base_rtt: [None; 2],
            base_since_us: 0,
            round: Round::default(),
            sample: (0, 0),
            settling: false,
            timeouts: 0,
            rate: 0.0,
            credit: 0.0,
            now_us: None,
            stats: BulkStats::default(),
        };
        s.set_rate(DEFAULT_RATE);
        s.credit = s.credit_cap();
        s
    }
}

impl BulkSender {
    /// Bytes a second this connection may send in packets of the bulk lane, resent ones included.
    pub fn set_rate(&mut self, bytes_per_s: u32) {
        self.rate = f64::from(bytes_per_s);
        self.credit = self.credit.min(self.credit_cap());
    }

    fn credit_cap(&self) -> f64 {
        (self.rate * CREDIT_S).max(2.0 * MAX_PACKET as f64)
    }

    pub fn push(&mut self, ev: Event) {
        self.queue.push_back(ev);
    }

    /// Nothing queued and nothing on its way.
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty() && self.segments.is_empty()
    }

    /// Segments of new data that could go out now, beyond what is already queued. Queue no more than that: what
    /// waits here can't be cancelled or overtaken.
    pub fn room(&mut self, now_us: u64) -> usize {
        self.advance(now_us);
        self.free().saturating_sub(self.queue.len())
    }

    /// Segments, new or resent, the window and the rate allow now.
    fn allowed(&self) -> usize {
        (self.window as usize).saturating_sub(self.flying).min((self.credit / MAX_PACKET as f64) as usize)
    }

    /// New segments that may go out now: lost ones go first.
    fn free(&self) -> usize {
        let lost = self.segments.iter().filter(|s| s.state == State::Lost).count();
        self.allowed().saturating_sub(lost).min(MAX_WINDOW as usize - self.segments.len().min(MAX_WINDOW as usize))
    }

    /// How long a segment may go unacknowledged once later ones have arrived: links reorder.
    fn patience_us(&self) -> f64 {
        self.srtt_us.unwrap_or(FIRST_RTT_US) + (4.0 * self.rttvar_us).max(40_000.0)
    }

    /// Earns credit and finds lost segments.
    fn advance(&mut self, now_us: u64) {
        let dt = now_us.saturating_sub(self.now_us.unwrap_or(now_us));
        self.now_us = Some(now_us.max(self.now_us.unwrap_or(0)));
        self.credit = (self.credit + self.rate * dt as f64 / 1e6).min(self.credit_cap());
        let patience = self.patience_us();
        // With nothing later acknowledged, only a much longer silence means a loss.
        let silence = (2.0 * patience + 50_000.0) * f64::from(1u32 << self.timeouts.min(5));
        let (mut lost, mut timed_out) = (0, 0);
        for s in self.segments.iter_mut().filter(|s| s.state == State::Flying) {
            let age = now_us.saturating_sub(s.sent_us) as f64;
            let overtaken = self.newest_arrived.is_some_and(|n| n > s.order);
            if age >= silence || (overtaken && age >= patience) {
                s.state = State::Lost;
                lost += 1;
                timed_out += usize::from(!overtaken);
            }
        }
        if lost == 0 {
            return;
        }
        let all = timed_out == self.flying;
        self.flying -= lost;
        self.timeouts += u32::from(all);
        if all && (lost > 2 || self.timeouts > 1) {
            self.restart();
        } else {
            self.round.lost += lost as u32;
            self.sample.1 += lost as u32;
        }
    }

    fn cut(&mut self, factor: f64) {
        self.window = (self.window * factor).max(MIN_WINDOW);
        self.slow_start = false;
        self.slow_start_to = self.window;
        self.sample = (0, 0);
        self.settling = true;
    }

    /// Nothing gets through: probe with the smallest window, and once something does, double it up to half of what
    /// it was. A line that was only gone for a moment is soon in full use again.
    fn restart(&mut self) {
        if self.window > MIN_WINDOW {
            self.slow_start_to = (self.window / 2.0).max(MIN_WINDOW);
        }
        self.window = MIN_WINDOW;
        self.slow_start = true;
        self.sample = (0, 0);
        self.settling = false;
        self.round = Round { ends: self.order, ..Default::default() };
    }

    /// Takes in the receiver's `BulkAck`.
    pub fn acked(&mut self, next: u32, sack: &[u8], now_us: u64) {
        // An ack of something never sent, or an old one that says nothing new.
        if next < self.first || next - self.first > self.segments.len() as u32 {
            return;
        }
        let before = next - self.first;
        let mut newest: Option<(u64, u64, bool)> = None;
        let mut arrived = 0;
        for (i, s) in self.segments.iter_mut().enumerate() {
            let i = i as u32;
            // `next` itself is missing; bit 0 is the one after it.
            let named = i < before || i.checked_sub(before + 1).is_some_and(|b| sack.get(b as usize / 8).is_some_and(|m| m >> (b % 8) & 1 == 1));
            if !named || s.state == State::Arrived {
                continue;
            }
            self.flying -= usize::from(s.state == State::Flying);
            s.state = State::Arrived;
            s.data = Vec::new();
            arrived += 1;
            if newest.is_none_or(|(o, ..)| s.order > o) {
                newest = Some((s.order, s.sent_us, s.resent));
            }
        }
        while self.segments.front().is_some_and(|s| s.state == State::Arrived) {
            self.segments.pop_front();
            self.first += 1;
        }
        let Some((order, sent_us, resent)) = newest else { return };
        self.timeouts = 0;
        self.newest_arrived = self.newest_arrived.max(Some(order));
        self.round.arrived += arrived;
        self.sample.0 += arrived;
        // The ack of a resent segment may be about its first copy.
        if !resent {
            self.measured(now_us.saturating_sub(sent_us), now_us);
        }
        if order >= self.round.ends {
            self.end_round();
        }
    }

    fn measured(&mut self, rtt_us: u64, now_us: u64) {
        let rtt = rtt_us as f64;
        match self.srtt_us {
            None => {
                self.srtt_us = Some(rtt);
                self.rttvar_us = rtt / 2.0;
                self.base_since_us = now_us;
            }
            Some(s) => {
                self.rttvar_us += ((s - rtt).abs() - self.rttvar_us) / 4.0;
                self.srtt_us = Some(s + (rtt - s) / 8.0);
            }
        }
        if now_us.saturating_sub(self.base_since_us) >= BASE_RTT_US {
            self.base_rtt = [None, self.base_rtt[0]];
            self.base_since_us = now_us;
        }
        for m in [&mut self.base_rtt[0], &mut self.round.min_rtt_us] {
            *m = Some(m.map_or(rtt_us, |m| m.min(rtt_us)));
        }
        self.round.rtts.0 += rtt_us;
        self.round.rtts.1 += 1;
    }

    /// Judges the path after about a window's worth of segments.
    fn end_round(&mut self) {
        let r = std::mem::replace(&mut self.round, Round { ends: self.order, ..Default::default() });
        if std::mem::take(&mut self.settling) {
            self.sample = (0, 0);
            return;
        }
        let share = |(arrived, lost): (u32, u32)| f64::from(lost) / f64::from((arrived + lost).max(1));
        let base = self.base_rtt.iter().flatten().min().copied().unwrap_or(0);
        // The round's quickest trip, so jitter alone doesn't look like a queue.
        let queued = r.min_rtt_us.map_or(0, |m| m.saturating_sub(base));
        let burst = share((r.arrived, r.lost));
        if r.lost > 3 && burst > LOSS_BURST {
            return self.cut(1.0 - burst.min(0.5));
        }
        if self.sample.0 + self.sample.1 >= LOSS_SAMPLE {
            let lost = share(std::mem::take(&mut self.sample));
            if lost > LOSS_OK {
                // Few links lose a tenth on their own: a full queue does.
                return self.cut(1.0 - if lost > 0.1 { (2.0 * lost).min(0.5) } else { lost });
            }
        }
        if queued > (base / 4).max(25_000) {
            return self.cut((base as f64 * 1.25 / (base + queued) as f64).clamp(0.5, 0.85));
        }
        // Doubling fills a queue within a round, so there the average trip counts.
        let average = r.rtts.0 / u64::from(r.rtts.1.max(1));
        if average > base + (base / 2).max(40_000) {
            self.slow_start = false;
        }
        if r.limited {
            if self.slow_start {
                self.window = (2.0 * self.window).min(self.slow_start_to);
                self.slow_start = self.window < self.slow_start_to;
            } else {
                self.window += (self.window / 16.0).max(1.0);
            }
            self.window = self.window.min(f64::from(MAX_WINDOW));
        }
    }

    /// The segments to send now: lost ones again, then new ones.
    pub fn poll(&mut self, now_us: u64) -> Vec<Message> {
        self.advance(now_us);
        if self.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut left = self.allowed();
        for (i, s) in self.segments.iter_mut().enumerate() {
            if left == 0 {
                break;
            }
            if s.state != State::Lost {
                continue;
            }
            (s.state, s.sent_us, s.order, s.resent) = (State::Flying, now_us, self.order, true);
            self.order += 1;
            self.flying += 1;
            self.stats.resent += 1;
            left -= 1;
            out.push(Message::Bulk { seq: self.first + i as u32, data: s.data.clone() });
        }
        while left > 0 && self.segments.len() < MAX_WINDOW as usize && !self.queue.is_empty() {
            let mut data = Vec::with_capacity(SEGMENT_BYTES);
            for _ in 0..MAX_SEGMENT_EVENTS {
                if !self.queue.front().is_some_and(|ev| pack(&mut data, ev)) {
                    break;
                }
                self.queue.pop_front();
            }
            if data.is_empty() {
                // It fits no segment; no sender makes such an event.
                debug_assert!(false, "an event larger than a segment");
                self.queue.pop_front();
                continue;
            }
            out.push(Message::Bulk { seq: self.first + self.segments.len() as u32, data: data.clone() });
            self.segments.push_back(Segment { data, sent_us: now_us, order: self.order, resent: false, state: State::Flying });
            self.order += 1;
            self.flying += 1;
            self.stats.sent += 1;
            left -= 1;
        }
        self.credit -= (out.len() * MAX_PACKET) as f64;
        self.round.limited |= self.flying >= self.window as usize;
        out
    }
}

/// Puts a peer's segments back in order.
#[derive(Default)]
pub struct BulkReceiver {
    next: u32,
    early: BTreeMap<u32, Vec<u8>>,
    /// New segments that came since the last ack.
    unacked: u32,
    /// One came again: its ack may have been lost.
    again: bool,
    pub(crate) broken: u64,
}

impl BulkReceiver {
    /// Takes in one segment. Returns the events now deliverable.
    pub fn receive(&mut self, seq: u32, data: Vec<u8>) -> Vec<Event> {
        if seq < self.next || self.early.contains_key(&seq) {
            // Acknowledged once a poll at most: copies earn no more than that.
            self.again = true;
            return Vec::new();
        }
        if seq - self.next > MAX_WINDOW {
            return Vec::new();
        }
        self.unacked += 1;
        self.early.insert(seq, data);
        let mut out = Vec::new();
        while let Some(data) = self.early.remove(&self.next) {
            self.next += 1;
            match unpack(&data) {
                Ok(evs) => out.extend(evs),
                Err(_) => self.broken += 1,
            }
        }
        out
    }

    /// The ack to send, if enough segments came, or if any did and this is the regular poll.
    pub fn ack(&mut self, poll: bool) -> Option<Message> {
        let due = self.unacked >= ACK_EVERY || poll && (self.unacked > 0 || self.again);
        if !due {
            return None;
        }
        (self.unacked, self.again) = (0, false);
        let mut sack = [0; revived_proto::bulk::SACK_BYTES];
        for seq in self.early.keys() {
            let bit = seq - self.next - 1;
            sack[bit as usize / 8] |= 1 << (bit % 8);
        }
        Some(Message::BulkAck { next: self.next, sack })
    }
}

/// Both directions, as a [`crate::Connection`] holds them.
#[derive(Default)]
pub struct BulkLane {
    pub tx: BulkSender,
    pub rx: BulkReceiver,
}

impl BulkLane {
    pub fn stats(&self) -> BulkStats {
        BulkStats { broken: self.rx.broken, ..self.tx.stats }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_proto::netevent::LatentPart;

    fn segment(i: u32) -> Vec<u8> {
        let mut data = Vec::new();
        assert!(pack(&mut data, &Event::Latent { id: i, part: LatentPart::More, data: vec![1] }));
        data
    }

    fn ids(evs: Vec<Event>) -> Vec<u32> {
        evs.into_iter().map(|e| if let Event::Latent { id, .. } = e { id } else { unreachable!() }).collect()
    }

    #[test]
    fn segments_out_of_order_and_twice_are_delivered_once_in_order() {
        let mut rx = BulkReceiver::default();
        let mut got = Vec::new();
        for seq in [2, 1, 2, 4, 0, 0, 1, 5, 3, 5, 4] {
            got.extend(ids(rx.receive(seq, segment(seq))));
        }
        assert_eq!(got, [0, 1, 2, 3, 4, 5]);
        assert_eq!((rx.early.len(), rx.broken), (0, 0));
    }

    #[test]
    fn acks_name_what_waits_and_copies_earn_one_a_poll() {
        let mut rx = BulkReceiver::default();
        rx.receive(0, segment(0));
        assert!(rx.ack(false).is_none(), "one new segment waits for the next, or the poll");
        rx.receive(3, segment(3));
        let Some(Message::BulkAck { next: 1, sack }) = rx.ack(false) else { panic!() };
        assert_eq!((sack[0], sack[1..].iter().any(|b| *b != 0)), (0b10, false), "3 came, 1 and 2 are missing");
        assert!(rx.ack(true).is_none());
        for _ in 0..50 {
            rx.receive(0, segment(0));
            rx.receive(3, segment(3));
            assert!(rx.ack(false).is_none(), "copies get no ack at once");
        }
        assert!(rx.ack(true).is_some(), "but one: the last may have been lost");
        assert!(rx.ack(true).is_none());
        rx.receive(2 + MAX_WINDOW, segment(0));
        assert!(rx.ack(true).is_none(), "past the window: ignored");
    }

    #[test]
    fn after_a_whole_window_went_missing_half_of_it_is_soon_back() {
        let mut tx = BulkSender { window: 64.0, ..Default::default() };
        tx.set_rate(16 << 20);
        tx.credit = tx.credit_cap();
        for i in 0..2000 {
            tx.push(Event::Latent { id: i, part: LatentPart::More, data: vec![0; revived_proto::bulk::BULK_CHUNK] });
        }
        assert_eq!(tx.poll(0).len(), 64);
        // Nothing of it arrives; then the line is back and acknowledges everything after 50 ms.
        let mut now = 0;
        let mut flight = Vec::new();
        while flight.is_empty() {
            now += 50_000;
            flight = tx.poll(now);
        }
        assert_eq!(flight.len(), MIN_WINDOW as usize, "a probe first");
        let mut rx = BulkReceiver::default();
        let mut sizes = Vec::new();
        for _ in 0..5 {
            now += 50_000;
            for m in flight.drain(..) {
                let Message::Bulk { seq, data } = m else { unreachable!() };
                rx.receive(seq, data);
            }
            let Some(Message::BulkAck { next, sack }) = rx.ack(true) else { unreachable!() };
            tx.acked(next, &sack, now);
            flight = tx.poll(now);
            sizes.push(flight.len());
        }
        assert_eq!(sizes, [8, 16, 32, 34, 36], "doubles to half the window, then grows slowly");
    }
}
