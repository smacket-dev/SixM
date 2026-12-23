//! B97: the server splits one tick's snapshot into batches of up to 7 players. A batch that
//! arrives late (reordered) must still be passed on for the players it carries, as long as it is
//! the newest for them; per player, times passed on only go forward.

use std::collections::HashMap;

use revived_net::proto::{Header, Message, Packet, PlayerState, SnapshotEntry};
use revived_net::{ClientConfig, ClientLink, Connection, LinkEvent};

const SESSION: u32 = 0x5EED;

fn joined() -> (ClientLink, Connection) {
    let mut c = ClientLink::new(ClientConfig { name: "me".into(), password: String::new(), version: [0, 0, 0], game_host: Default::default(), exe_sha256: [0; 32], identity: revived_net::Identity::for_bot("me") });
    let welcome = Packet {
        header: Header { session: SESSION, ..Default::default() },
        events: Vec::new(),
        msg: Message::Welcome { player_id: 0, tick_rate: 20, server_time_us: 0, players: Vec::new(), max_players: 16, more: 0 },
    };
    let (_, evs) = c.receive(welcome, 0);
    assert!(matches!(evs[..], [LinkEvent::Joined { player_id: 0, .. }]), "{evs:?}");
    (c, Connection::new(SESSION))
}

fn entry(id: u8) -> SnapshotEntry {
    SnapshotEntry { id, age_ms: 0, state: PlayerState::default() }
}

/// One tick's snapshot for `ids`, in batches of 7 like server/src/lib.rs.
fn batches(server: &mut Connection, t: u64, ids: &[u8]) -> Vec<Packet> {
    let players: Vec<_> = ids.iter().map(|&i| entry(i)).collect();
    players.chunks(7).map(|b| server.build(Message::Snapshot { server_time_us: t, players: b.iter().map(|e| (*e).into()).collect() })).collect()
}

/// Wire round trip, then into the link; returns (player id, server time) passed on.
fn feed(c: &mut ClientLink, p: Packet, now: u64) -> Vec<(u8, u64)> {
    let p = Packet::decode(&p.encode().unwrap()).unwrap();
    let (_, evs) = c.receive(p, now);
    evs.into_iter()
        .flat_map(|e| match e {
            LinkEvent::Snapshot { server_time_us, players } => players.into_iter().map(|e| (e.id, server_time_us)).collect(),
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn late_batch_of_the_same_tick_is_passed_on() {
    let (mut c, mut s) = joined();
    let ids: Vec<u8> = (1..=14).collect();
    let b = batches(&mut s, 1_000_000, &ids);
    // Second batch first, then the first one (it was delayed): both are new for their players.
    let late_second = feed(&mut c, b[1].clone(), 10);
    assert_eq!(late_second.iter().map(|e| e.0).collect::<Vec<_>>(), (8..=14).collect::<Vec<_>>());
    let first = feed(&mut c, b[0].clone(), 11);
    assert_eq!(first.iter().map(|e| e.0).collect::<Vec<_>>(), (1..=7).collect::<Vec<_>>(), "B97: the late batch was dropped");
}

#[test]
fn older_tick_only_passes_players_it_is_newest_for() {
    let (mut c, mut s) = joined();
    let old = batches(&mut s, 1_000_000, &(1..=14).collect::<Vec<_>>());
    let new = batches(&mut s, 1_050_000, &(1..=14).collect::<Vec<_>>());
    assert_eq!(feed(&mut c, new[0].clone(), 1).len(), 7); // players 1..=7 at the new tick
    // The old tick's batches arrive late: players 1..=7 already have newer states, 8..=14 don't.
    assert!(feed(&mut c, old[0].clone(), 2).is_empty());
    assert_eq!(feed(&mut c, old[1].clone(), 3), (8..=14).map(|i| (i, 1_000_000)).collect::<Vec<_>>());
    // Then the new tick's second batch: newer again for 8..=14.
    assert_eq!(feed(&mut c, new[1].clone(), 4), (8..=14).map(|i| (i, 1_050_000)).collect::<Vec<_>>());
}

#[test]
fn empty_snapshot_still_passed_from_the_newest_packet() {
    let (mut c, mut s) = joined();
    let p = s.build(Message::Snapshot { server_time_us: 5, players: Vec::new() });
    let (_, evs) = c.receive(p, 1);
    assert!(matches!(&evs[..], [LinkEvent::Snapshot { players, .. }] if players.is_empty()), "{evs:?}");
}

/// xorshift, so a failure reproduces.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// 16 players at 20 Hz for 30 s over 15% loss and 200 ms ± 60 ms (the A75 repro): every player gets
/// about the same share of updates, and per player the times only go forward.
#[test]
fn jittery_lossy_link_updates_every_player_evenly() {
    let (mut c, mut s) = joined();
    let ids: Vec<u8> = (1..=16).collect();
    let mut rng = Rng(0xB97_B97);
    let mut transit: Vec<(u64, Packet)> = Vec::new();
    let mut last: HashMap<u8, u64> = HashMap::new();
    let mut count: HashMap<u8, u32> = HashMap::new();
    let ticks = 600u64;
    for k in 0..ticks + 20 {
        let now = k * 50_000;
        if k < ticks {
            for p in batches(&mut s, now, &ids) {
                if rng.next() % 100 >= 15 {
                    transit.push((now + 200_000 + rng.next() % 60_001, p));
                }
            }
        }
        let mut due: Vec<_> = transit.iter().filter(|(at, _)| *at <= now).cloned().collect();
        transit.retain(|(at, _)| *at > now);
        due.sort_by_key(|(at, _)| *at);
        for (_, p) in due {
            for (id, t) in feed(&mut c, p, now) {
                assert!(last.insert(id, t).is_none_or(|old| t > old), "player {id} went back in time");
                *count.entry(id).or_default() += 1;
            }
        }
    }
    let lo = *count.values().min().unwrap();
    let hi = *count.values().max().unwrap();
    assert_eq!(count.len(), 16);
    // 85% of 600 ticks reach the client; reorder now costs only a little on top.
    assert!(lo as f64 > 0.75 * ticks as f64, "fewest updates {lo} of {ticks}: {count:?}");
    assert!((hi - lo) as f64 / (hi as f64) < 0.15, "uneven: {count:?}");
}

#[test]
fn delayed_batches_cannot_restore_a_departed_player_or_seed_a_reused_slot() {
    use revived_net::proto::Event;
    let (mut c, mut s) = joined();
    let mut old = batches(&mut s, 100, &[2, 3]);
    let mut older = batches(&mut s, 200, &[2, 4]);
    s.send_event(Event::Leave { id: 2 });
    feed(&mut c, s.build(Message::Events), 1);
    assert_eq!(feed(&mut c, old.remove(0), 2), [(3, 100)]);
    s.send_event(Event::Join { id: 2, name: "new".into() });
    feed(&mut c, s.build(Message::Events), 3);
    assert_eq!(feed(&mut c, older.remove(0), 4), [(4, 200)]);
    // A legitimate first batch for the replacement may itself arrive late.
    let mut fresh = batches(&mut s, 300, &[2]);
    feed(&mut c, s.build(Message::Events), 5);
    assert_eq!(feed(&mut c, fresh.remove(0), 6), [(2, 300)]);
}

#[test]
fn new_session_discards_old_clock_and_ambient_history_and_ignores_retired_welcome() {
    let (mut c, mut s) = joined();
    let welcome = |session| Packet {
        header: Header { session, ..Default::default() },
        events: vec![],
        msg: Message::Welcome { player_id: 1, tick_rate: 20, server_time_us: 0, players: vec![], max_players: 16, more: 0 },
    };
    c.receive(s.build(Message::Pong { t0: 1, t1: 1000 }), 3);
    c.receive(s.build(Message::Ambient { time_us: 1000, entities: vec![] }), 4);
    assert!(c.clock().best().is_some());
    c.receive(welcome(SESSION + 1), 5);
    assert!(c.clock().best().is_none());
    let mut next = Connection::new(SESSION + 1);
    let (_, events) = c.receive(next.build(Message::Ambient { time_us: 10, entities: vec![] }), 6);
    assert!(matches!(events[..], [LinkEvent::Ambient { .. }]));
    assert!(c.receive(welcome(SESSION), 7).1.is_empty());
    assert_eq!(c.conn().session, SESSION + 1);
}

#[test]
fn leave_and_join_in_one_packet_guard_the_slot_across_sequence_wrap() {
    use revived_net::proto::Event;
    let (mut c, mut s) = joined();
    let mut old = batches(&mut s, 1, &[2]).remove(0);
    old.header.seq = u16::MAX;
    s.send_event(Event::Leave { id: 2 });
    s.send_event(Event::Join { id: 2, name: "replacement".into() });
    let mut change = s.build(Message::Events);
    change.header.seq = 0;
    feed(&mut c, change, 1);
    assert!(feed(&mut c, old, 2).is_empty());
    // No state arrives for this ID until the next complete sequence cycle.
    for seq in [20_000, 40_000, 60_000] {
        let mut next = s.build(Message::Events);
        next.header.seq = seq;
        feed(&mut c, next, 3);
    }
    let mut next = batches(&mut s, 2, &[2]).remove(0);
    next.header.seq = u16::MAX;
    assert_eq!(feed(&mut c, next, 4), [(2, 2)]);
}
