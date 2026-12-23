//! SixM v0.2 (protocol 20): snapshot deltas over a delayed, lossy, reordering link, and a client that lacks a
//! baseline.
use revived_net::proto::{Event, Message, Packet, PlayerState, SnapshotEntry, SnapshotUpdate, StateDelta, UpdateBody, MAX_PACKET};
use revived_net::{ClientConfig, ClientLink, Connection, Identity, LinkEvent};

const SESSION: u32 = 0x5EED;

fn joined() -> (ClientLink, Connection) {
    let mut c = ClientLink::new(ClientConfig { name: "me".into(), password: String::new(), version: [0, 0, 0], game_host: Default::default(), exe_sha256: [0; 32], identity: Identity::for_bot("me") });
    let mut s = Connection::new(SESSION);
    c.receive(s.build(Message::Welcome { player_id: 0, tick_rate: 20, server_time_us: 0, players: Vec::new(), max_players: 16, more: 0 }), 0);
    (c, s)
}

fn at(id: u8, t: u64) -> SnapshotEntry {
    let x = t as f64 / 1e5 + f64::from(id) * 50.0;
    SnapshotEntry { id, age_ms: 0, state: PlayerState { pos: [x, -x, 3.0], vel: [10.0, -10.0, 0.0], ..Default::default() } }
}

fn snapshot(s: &mut Connection, t: u64, ids: &[u8]) -> Packet {
    let players = ids.iter().map(|id| s.snapshot_update(&at(*id, t), MAX_PACKET).unwrap()).collect();
    s.build(Message::Snapshot { server_time_us: t, players })
}

fn seen(evs: Vec<LinkEvent>) -> Vec<(u64, SnapshotEntry)> {
    evs.into_iter().flat_map(|e| match e {
        LinkEvent::Snapshot { server_time_us, players } => players.into_iter().map(|p| (server_time_us, p)).collect(),
        _ => Vec::new(),
    }).collect()
}

/// Every packet both ways takes 40 to 200 ms, a tenth are lost and a tenth arrive twice, across a sequence wrap.
#[test]
fn delayed_duplicated_and_lost_packets_never_give_a_wrong_state() {
    let (mut c, mut s) = joined();
    // Close to the wrap, which then falls in the middle of the run.
    for _ in 0..64_000 {
        let p = s.build(Message::Events);
        c.receive(p, 0);
    }
    let mut x = 0xD317A_u64;
    let mut rng = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut wire: Vec<(u64, bool, Vec<u8>)> = Vec::new();
    let (mut got, mut deltas, mut whole) = (0, 0, 0);
    let ticks = 3_000u64;
    for ms in 0..ticks * 50 {
        let now = ms * 1000;
        if ms % 50 == 0 {
            // Three packets a tick, as with more players or other traffic.
            for ids in [&[1u8, 2, 3][..], &[4, 5], &[6]] {
                let p = snapshot(&mut s, now, ids);
                let Message::Snapshot { players, .. } = &p.msg else { unreachable!() };
                for u in players {
                    *(if matches!(u.body, UpdateBody::Full(_)) { &mut whole } else { &mut deltas }) += 1;
                }
                for _ in 0..if rng() % 10 == 0 { 2 } else { 1 } {
                    if rng() % 10 != 0 {
                        wire.push((ms + 40 + rng() % 160, true, p.encode().unwrap()));
                    }
                }
            }
            let up = c.send_state(PlayerState::default(), now).unwrap();
            if rng() % 10 != 0 {
                wire.push((ms + 40 + rng() % 160, false, up.encode().unwrap()));
            }
        }
        let due: Vec<_> = wire.iter().filter(|(t, ..)| *t == ms).cloned().collect();
        wire.retain(|(t, ..)| *t > ms);
        for (_, down, bytes) in due {
            let p = Packet::decode(&bytes).unwrap();
            if !down {
                s.receive(p);
                continue;
            }
            for (t, e) in seen(c.receive(p, now).1) {
                let want = at(e.id, t).state;
                assert!(e.state.pos.iter().zip(want.pos).all(|(a, b)| (a - b).abs() < 0.001), "{e:?} at {t}");
                got += 1;
            }
        }
    }
    assert_eq!(c.snapshots_unresolved, 0);
    assert!(deltas > 100 * whole, "{deltas} deltas, {whole} whole");
    assert!(got as f64 > 0.6 * (6 * ticks) as f64, "{got}: fewer pass on, since older states are skipped");
}

/// Should a client ever lack a baseline, it drops the packet unacknowledged, and is told everything again.
#[test]
fn a_missing_baseline_counts_as_loss_and_heals() {
    let (mut c, mut s) = joined();
    c.receive(snapshot(&mut s, 1, &[1]), 1);
    let p = c.send_state(PlayerState::default(), 1).unwrap();
    s.receive(p);
    let (mut c, _) = joined(); // forgets everything; the server doesn't know
    s.send_event(Event::Leave { id: 9 });
    let mut healed = None;
    for k in 2..40u64 {
        let (_, evs) = c.receive(snapshot(&mut s, k, &[1]), k);
        let left = evs.iter().any(|e| matches!(e, LinkEvent::Event(Event::Leave { id: 9 })));
        let states = seen(evs);
        assert_eq!(left, !states.is_empty() && healed.is_none(), "the event waits for a packet that is taken in");
        if !states.is_empty() {
            assert!((states[0].1.state.pos[0] - at(1, k).state.pos[0]).abs() < 0.001);
            healed.get_or_insert(k);
        }
        let p = c.send_state(PlayerState::default(), k).unwrap();
        s.receive(p);
    }
    let healed = healed.expect("whole states again");
    assert!(healed <= 22, "{healed}");
    assert_eq!(c.snapshots_unresolved, healed - 2);
}

#[test]
fn a_made_up_baseline_is_dropped_without_harm() {
    let (mut c, mut s) = joined();
    let delta = StateDelta::between(&PlayerState::default(), &at(1, 5).state).unwrap();
    let p = s.build(Message::Snapshot { server_time_us: 1, players: vec![SnapshotUpdate { id: 1, age_ms: 0, body: UpdateBody::Delta { back: 200, delta } }] });
    assert_eq!(c.receive(Packet::decode(&p.encode().unwrap()).unwrap(), 1), (vec![], vec![]));
    assert_eq!(c.snapshots_unresolved, 1);
    // Its acknowledgements still count.
    c.send_event(Event::Chat { id: 0, text: "hi".into() });
    s.receive(c.send_state(PlayerState::default(), 1).unwrap());
    let p = s.build(Message::Snapshot { server_time_us: 1, players: vec![SnapshotUpdate { id: 1, age_ms: 0, body: UpdateBody::Delta { back: 200, delta: StateDelta::default() } }] });
    c.receive(p, 1);
    assert_eq!((c.snapshots_unresolved, c.unacked_events()), (2, 0));
    assert_eq!(seen(c.receive(snapshot(&mut s, 2, &[1]), 2).1).len(), 1);
}

/// A player out of range for so long that sequence numbers came round again is told whole, not from an old state.
#[test]
fn a_player_unsent_for_a_whole_sequence_cycle_comes_back_whole() {
    for away in [60_000u32, 65_536 + 10, 65_536 + 200, 2 * 65_536 + 1] {
        let (mut c, mut s) = joined();
        for k in 0..3 {
            c.receive(snapshot(&mut s, k + 1, &[1]), k + 1);
            s.receive(c.send_state(PlayerState::default(), k + 1).unwrap());
        }
        for _ in 0..away {
            let p = s.build(Message::Events);
            c.receive(p, 10);
        }
        s.receive(c.send_state(PlayerState::default(), 10).unwrap());
        let got = seen(c.receive(snapshot(&mut s, 11, &[1, 2]), 11).1);
        assert_eq!((got.len(), c.snapshots_unresolved), (2, 0), "after {away} packets");
    }
}
