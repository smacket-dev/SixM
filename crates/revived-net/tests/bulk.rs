//! SixM v0.4 (protocol 23): the bulk lane between two `Connection`s over a simulated link.

use revived_net::proto::bulk::{BULK_CHUNK, MAX_WINDOW, SACK_BYTES};
use revived_net::proto::netevent::LatentPart;
use revived_net::proto::{Event, Message, Packet, MAX_PACKET};
use revived_net::Connection;

const TICK: u64 = 50_000;

fn part(i: u32, n: usize) -> Event {
    let mut data = vec![i as u8; n];
    data[..4].copy_from_slice(&i.to_le_bytes());
    Event::Latent { id: i, part: LatentPart::More, data }
}

/// One direction: a delay, random loss and copies, jitter, and a bottleneck with a queue.
struct Link {
    delay_us: u64,
    jitter_us: u64,
    loss: f64,
    bytes_per_s: u64,
    queue_us: u64,
    free_us: u64,
    rng: u64,
    wire: Vec<(u64, Packet)>,
    offered: u64,
    dropped: u64,
    worst_queue_us: u64,
    /// Nothing passes from the first time to the second.
    gone_us: (u64, u64),
}

impl Link {
    fn new(delay_us: u64, jitter_us: u64, loss: f64) -> Self {
        Self { delay_us, jitter_us, loss, bytes_per_s: 0, queue_us: 0, free_us: 0, rng: 7, wire: vec![], offered: 0, dropped: 0, worst_queue_us: 0, gone_us: (0, 0) }
    }

    fn roll(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng % 1_000_000) as f64 / 1e6
    }

    fn send(&mut self, p: Packet, now: u64) {
        let bytes = p.encode().unwrap();
        self.offered += 1;
        let mut at = now;
        if self.bytes_per_s > 0 {
            let wait = self.free_us.saturating_sub(now);
            if wait > self.queue_us {
                self.dropped += 1;
                return;
            }
            self.worst_queue_us = self.worst_queue_us.max(wait);
            self.free_us = now + wait + bytes.len() as u64 * 1_000_000 / self.bytes_per_s;
            at = self.free_us;
        }
        if self.roll() < self.loss || (self.gone_us.0..self.gone_us.1).contains(&now) {
            self.dropped += 1;
            return;
        }
        let copies = if self.loss > 0.0 && self.roll() < 0.02 { 2 } else { 1 };
        for _ in 0..copies {
            let jitter = (self.roll() * self.jitter_us as f64) as u64;
            self.wire.push((at + self.delay_us + jitter, Packet::decode(&bytes).unwrap()));
        }
    }

    fn arrived(&mut self, now: u64) -> Vec<Packet> {
        let (mut due, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.wire).into_iter().partition(|(t, _)| *t <= now);
        self.wire = wait;
        due.sort_by_key(|(t, _)| *t);
        due.into_iter().map(|(_, p)| p).collect()
    }
}

/// Sends `chunks` full parts from `a`, which ticks at 20 Hz, to `b`, which polls every 5 ms. Returns the simulated
/// seconds that took, having checked that every part arrived once and in order.
fn transfer(a: &mut Connection, chunks: u32, there: &mut Link, back: &mut Link) -> f64 {
    let mut b = Connection::new(1);
    let (mut now, mut queued, mut got) = (0u64, 0u32, 0u32);
    while got < chunks {
        now += 5_000;
        assert!(now < 600_000_000, "stuck at {got} of {chunks}");
        if now % TICK == 0 {
            for _ in 0..a.bulk_room(now).min((chunks - queued) as usize) {
                a.send_event(part(queued, BULK_CHUNK));
                queued += 1;
            }
            a.bulk_poll(now).into_iter().for_each(|p| there.send(p, now));
        }
        for p in there.arrived(now) {
            let (events, acks) = b.receive_bulk(p, now).unwrap();
            for ev in events {
                assert_eq!(ev, part(got, BULK_CHUNK));
                got += 1;
            }
            acks.into_iter().for_each(|p| back.send(p, now));
        }
        b.bulk_poll(now).into_iter().for_each(|p| back.send(p, now));
        for p in back.arrived(now) {
            a.receive_bulk(p, now).unwrap();
        }
    }
    now as f64 / 1e6
}

const MIB: u32 = (1 << 20) / BULK_CHUNK as u32;

#[test]
fn every_part_arrives_once_in_order_and_fast_on_bad_links() {
    // One-way delay, jitter, loss, and the seconds 1 MiB may take. At the default 256 KiB/s it takes 4.3 at best;
    // eight 480-byte events a round trip took 75 at the second link.
    for (delay, jitter, loss, most) in [(0, 0, 0.0, 5.0), (80_000, 20_000, 0.0, 6.0), (30_000, 10_000, 0.05, 7.0), (80_000, 60_000, 0.05, 9.0), (100_000, 50_000, 0.3, 90.0)] {
        let (mut there, mut back) = (Link::new(delay, jitter, loss), Link::new(delay, jitter, loss));
        let mut a = Connection::new(1);
        let s = transfer(&mut a, MIB, &mut there, &mut back);
        assert!(s < most, "{delay} us, {loss}: {s} s");
        assert_eq!(a.bulk_stats().broken, 0);
        if loss == 0.0 {
            assert_eq!(a.bulk_stats().resent, 0, "jitter alone resends nothing");
        }
    }
}

#[test]
fn the_window_fits_itself_to_a_narrow_link() {
    // 1 Mbit/s with a queue of 400 ms: filling it would delay the game's packets by as much.
    let mut there = Link { bytes_per_s: 125_000, queue_us: 400_000, ..Link::new(30_000, 5_000, 0.0) };
    let mut a = Connection::new(1);
    a.set_bulk_rate(1 << 20);
    let s = transfer(&mut a, 3 * MIB, &mut there, &mut Link::new(30_000, 5_000, 0.0));
    assert!(s < 3.0 * 1_048_576.0 / 125_000.0 * 1.3, "most of the link is used: {s} s");
    assert!(there.worst_queue_us < 250_000, "the queue stays short: {} us", there.worst_queue_us);
    // A queue barely longer than a tick shows itself only by dropping: that stays bounded.
    let mut there = Link { bytes_per_s: 125_000, queue_us: 60_000, ..Link::new(30_000, 5_000, 0.0) };
    let mut a = Connection::new(1);
    a.set_bulk_rate(1 << 20);
    let s = transfer(&mut a, 3 * MIB, &mut there, &mut Link::new(30_000, 5_000, 0.0));
    assert!(s < 3.0 * 1_048_576.0 / 125_000.0 * 1.6, "{s} s");
    assert!(there.dropped * 6 < there.offered, "{} of {} dropped", there.dropped, there.offered);
}

#[test]
fn a_line_that_was_gone_for_a_moment_is_soon_in_full_use_again() {
    for delay in [0, 30_000, 100_000] {
        let time = |gone_us| {
            let (mut there, mut back) = (Link { gone_us, ..Link::new(delay, 5_000, 0.0) }, Link { gone_us, ..Link::new(delay, 5_000, 0.0) });
            transfer(&mut Connection::new(1), 3 * MIB, &mut there, &mut back)
        };
        let (steady, gone) = (time((0, 0)), time((4_000_000, 5_000_000)));
        assert!(gone - steady < 1.5, "{delay} us: a second without a line cost {} s", gone - steady);
    }
}

#[test]
fn the_rate_is_kept() {
    for kib in [16u32, 64, 1024] {
        let mut a = Connection::new(1);
        a.set_bulk_rate(kib * 1024);
        let s = transfer(&mut a, MIB, &mut Link::new(20_000, 0, 0.0), &mut Link::new(20_000, 0, 0.0));
        let rate = 1024.0 / s;
        assert!(rate <= f64::from(kib) * 1.05 && rate > f64::from(kib) * 0.8, "{kib} KiB/s asked: {rate}");
    }
}

#[test]
fn bulk_data_neither_delays_other_events_nor_uses_up_their_acks() {
    let (mut a, mut b) = (Connection::new(1), Connection::new(1));
    a.set_bulk_rate(2 << 20);
    for i in 0..200 {
        a.send_event(part(i, BULK_CHUNK));
    }
    a.send_event(Event::Chat { id: 1, text: "hi".into() });
    // The first bulk packet is lost, so nothing of the lane can be delivered yet; the chat is all the same.
    let bulk = a.bulk_poll(TICK);
    assert!(bulk.len() > 5);
    let chat = a.build(Message::Events);
    assert_eq!((chat.header.seq, chat.events.len()), (0, 1), "bulk packets take no sequence numbers");
    for p in bulk.into_iter().skip(1) {
        assert!(b.receive_bulk(p, TICK).unwrap().0.is_empty());
    }
    assert_eq!(b.receive(chat).unwrap().events, [Event::Chat { id: 1, text: "hi".into() }]);
    a.receive(b.build(Message::Events)).unwrap();
    assert_eq!(a.unacked_events(), 0);
}

#[test]
fn a_silent_link_is_probed_ever_less_and_recovers() {
    let mut a = Connection::new(1);
    for i in 0..60 {
        a.send_event(part(i, BULK_CHUNK));
    }
    let sent: Vec<usize> = (0..1200).map(|t| a.bulk_poll(t * TICK).len()).collect();
    let (first, last): (usize, usize) = (sent[..100].iter().sum(), sent[1100..].iter().sum());
    assert!(last <= 4 && first > last, "a minute of silence: {first} packets in the first 5 s, {last} in the last");
    let now = 1200 * TICK;
    let mut b = Connection::new(1);
    let mut got = 0;
    for t in 0..2400 {
        let now = now + t * TICK;
        for p in a.bulk_poll(now) {
            let (evs, acks) = b.receive_bulk(p, now).unwrap();
            got += evs.len();
            acks.into_iter().for_each(|p| drop(a.receive_bulk(p, now)));
        }
        b.bulk_poll(now).into_iter().for_each(|p| drop(a.receive_bulk(p, now)));
    }
    assert_eq!(got, 60);
}

#[test]
fn hostile_segments_and_acks_do_no_harm() {
    let raw = |msg| Packet { header: Default::default(), events: vec![], msg };
    let mut c = Connection::new(1);
    // Far ahead, at the edge of the number space, garbage, and an event that doesn't belong here.
    for seq in [MAX_WINDOW + 1, u32::MAX] {
        assert!(c.receive_bulk(raw(Message::Bulk { seq, data: vec![0; 9] }), 0).unwrap().0.is_empty());
    }
    assert!(c.receive_bulk(raw(Message::Bulk { seq: MAX_WINDOW, data: vec![] }), 0).unwrap().0.is_empty());
    let (events, acks) = c.receive_bulk(raw(Message::Bulk { seq: 0, data: vec![0xff; 40] }), 0).unwrap();
    assert!(events.is_empty() && matches!(acks[..], [Packet { msg: Message::BulkAck { next: 1, .. }, .. }]), "{acks:?}");
    assert_eq!(c.bulk_stats().broken, 1);
    // Acks of what was never sent.
    for i in 0..5 {
        c.send_event(part(i, 100));
    }
    let sent = c.bulk_poll(TICK);
    assert_eq!(sent.len(), 1, "small parts share a packet");
    for next in [2, u32::MAX] {
        c.receive_bulk(raw(Message::BulkAck { next, sack: [0xff; SACK_BYTES] }), TICK).unwrap();
    }
    c.receive_bulk(raw(Message::BulkAck { next: 0, sack: [0xff; SACK_BYTES] }), TICK).unwrap();
    assert!((2..100).any(|t| c.bulk_poll(t * TICK) == sent), "still not acknowledged, so sent again");
    c.receive_bulk(raw(Message::BulkAck { next: 1, sack: [0; SACK_BYTES] }), 200 * TICK).unwrap();
    assert!((200..400).all(|t| c.bulk_poll(t * TICK).is_empty()));
}

/// A relay lets a server send a player only so many bytes for each byte the player sends: the acks earn the data.
#[test]
fn acks_earn_the_relay_credit_for_what_they_acknowledge() {
    let mut c = Connection::new(1);
    let full = |seq| Packet { header: Default::default(), events: vec![], msg: Message::Bulk { seq, data: vec![0; MAX_PACKET - 24] } };
    let mut acks = c.receive_bulk(full(0), 0).unwrap().1;
    acks.extend(c.receive_bulk(full(1), 0).unwrap().1);
    let earned = acks[0].encode().unwrap().len() as u64 * revived_net::relay::relay::CREDIT_PER_BYTE;
    assert_eq!(acks.len(), 1);
    assert!(earned >= 2 * MAX_PACKET as u64, "{earned}");
}
