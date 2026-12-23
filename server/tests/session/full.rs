//! SixM v0.3 (protocol 30): a full 128-player server: everyone joins at once, movement within its budget, a scope
//! change and a slot changing hands.
use super::*;
use revived_net::proto::{EntityWrite, Message, MAX_PLAYERS};
use std::collections::{BTreeMap, BTreeSet};

const FULL: usize = MAX_PLAYERS as usize;

/// Who `c` was told is in, by the names it was told.
fn roster(c: &Client) -> BTreeMap<u8, String> {
    let mut r = BTreeMap::new();
    for e in &c.events {
        match e {
            LinkEvent::Joined { players, .. } => r = players.iter().cloned().collect(),
            LinkEvent::Event(Event::Join { id, name }) => {
                assert!(r.insert(*id, name.clone()).is_none(), "#{id} joined twice");
            }
            LinkEvent::Event(Event::Leave { id }) => assert!(r.remove(id).is_some(), "#{id} left without being in"),
            _ => {}
        }
    }
    r
}

/// Everyone runs within one city block, turning and never still.
fn crowd(i: usize, t: u64) -> Option<PlayerState> {
    let a = t as f64 / 1e6 * 0.7 + i as f64;
    let v = 4.0 * 0.7;
    Some(PlayerState {
        pos: [(i % 12) as f64 * 8.0 + 4.0 * a.cos(), (i / 12) as f64 * 8.0 + 4.0 * a.sin(), 10.0],
        vel: [(-v * a.sin()) as f32, (v * a.cos()) as f32, 0.0],
        heading: (a % 6.0) as f32,
        model: 1000 + i as u32,
        ..Default::default()
    })
}

/// Drops what clients heard, but not who is in.
fn forget_snapshots(w: &mut World) {
    w.clients.iter_mut().for_each(|c| c.events.retain(|e| !matches!(e, LinkEvent::Snapshot { .. })));
}

fn full_world(c: Config, state: impl Fn(usize, u64) -> Option<PlayerState>) -> World {
    let mut w = World::new(Config { max_players: MAX_PLAYERS, ..c });
    w.loss = 0.1;
    for i in 0..FULL {
        w.add(cfg(&format!("{i:03}-with-a-24-byte-name"), "pw"));
    }
    // All in the same instant, as after a server restart.
    for _ in 0..200 {
        w.step(&state);
        forget_snapshots(&mut w);
        let queues = w.server.queue_depth();
        if w.server.player_count() == FULL && queues.reliable_total + queues.replay_total == 0 {
            break;
        }
    }
    assert_eq!(w.server.player_count(), FULL);
    w
}

fn password() -> Config {
    Config { password: "pw".into(), ..Config::default() }
}

#[test]
fn a_full_server_lets_everyone_in_at_once_and_reuses_a_slot() {
    let mut w = full_world(password(), crowd);
    let ids: BTreeSet<u8> = w.clients.iter().map(id_of).collect();
    assert_eq!(ids, (1..=MAX_PLAYERS).collect());
    let names: BTreeMap<u8, String> = w.clients.iter().map(|c| (id_of(c), w.server.player_names()[usize::from(id_of(c)) - 1].1.clone())).collect();
    let others = |id: u8, names: &BTreeMap<u8, String>| -> BTreeMap<u8, String> { names.iter().filter(|(i, _)| **i != id).map(|(i, n)| (*i, n.clone())).collect() };
    for c in &w.clients {
        assert_eq!(roster(c), others(id_of(c), &names));
        assert_eq!(c.link.max_players(), MAX_PLAYERS);
    }

    let extra = w.add(cfg("one-too-many", "pw"));
    for _ in 0..40 {
        w.step(crowd);
    }
    assert!(w.clients[extra].events.iter().any(|e| matches!(e, LinkEvent::Refused { reason: RefuseReason::Full, .. })));
    w.clients.pop();

    // Someone leaves and a newcomer gets the slot: everyone knows it under its own name and state, never the old ones.
    let gone = 77;
    let slot = id_of(&w.clients[gone]);
    let a = w.clients[gone].addr;
    for _ in 0..5 {
        let bye = w.clients[gone].link.bye(); // some are lost
        w.put(None, a, bye);
        w.deliver();
    }
    w.clients[gone].cut = true;
    assert_eq!(w.server.player_count(), FULL - 1);
    let new = w.add(cfg("newcomer", "pw"));
    forget_snapshots(&mut w);
    for _ in 0..100 {
        w.step(crowd);
    }
    assert_eq!(id_of(&w.clients[new]), slot);
    let mut names = names;
    names.insert(slot, "newcomer".into());
    for (i, c) in w.clients.iter().enumerate().filter(|(i, _)| *i != gone) {
        assert_eq!(roster(c), others(id_of(c), &names), "client {i}");
        let last = c.events.iter().rev().find_map(|e| match e {
            LinkEvent::Snapshot { players, .. } => players.iter().find(|p| p.id == slot).map(|p| p.state.model),
            _ => None,
        });
        assert_eq!(last, (i != new).then_some(1000 + new as u32), "client {i}");
    }
}

#[test]
fn a_crowds_movement_stays_within_the_budget_and_leaves_nobody_out() {
    const KIB: u16 = 24;
    let mut w = full_world(Config { movement_rate: KIB, ..password() }, crowd);
    w.loss = 0.0;
    for _ in 0..40 {
        w.step(crowd);
    }
    w.clients.iter_mut().for_each(|c| c.events.clear());
    const TICKS: usize = 60;
    let mut bytes = vec![0; FULL];
    for _ in 0..TICKS {
        // As World::step, counting what the server sends each client.
        w.now += TICK_US;
        for ci in 0..FULL {
            let (out, _) = w.clients[ci].link.poll(w.now);
            let state = w.clients[ci].link.send_state(crowd(ci, w.now).unwrap(), w.now);
            let a = w.clients[ci].addr;
            out.into_iter().chain(state).for_each(|q| w.put(None, a, q));
        }
        w.deliver();
        for (q, a) in w.server.tick(w.now) {
            let ci = w.clients.iter().position(|c| c.addr == a).unwrap();
            if matches!(q.msg, Message::Snapshot { .. }) {
                bytes[ci] += q.encode().unwrap().len();
            }
            w.put(Some(ci), addr(999), q);
        }
        w.deliver();
    }
    let allowed = usize::from(KIB) * 1024 * TICKS / 20;
    for (ci, c) in w.clients.iter().enumerate() {
        assert!(bytes[ci] <= allowed * 103 / 100, "client {ci}: {} of {allowed} bytes", bytes[ci]);
        assert!(bytes[ci] > allowed * 9 / 10, "client {ci} could have had more: {} of {allowed}", bytes[ci]);
        // The tick each player was heard in.
        let mut heard: BTreeMap<u8, Vec<u64>> = BTreeMap::new();
        for e in &c.events {
            if let LinkEvent::Snapshot { server_time_us, players } = e {
                players.iter().for_each(|p| heard.entry(p.id).or_default().push(server_time_us / TICK_US));
            }
        }
        assert_eq!(heard.len(), FULL - 1, "client {ci} hears everyone");
        let worst = heard.values().flat_map(|t| t.windows(2).map(|w| w[1] - w[0])).max().unwrap();
        assert!(worst <= 8, "client {ci} waited {worst} ticks for someone");
        let every_tick = heard.values().filter(|t| t.len() == TICKS).count();
        assert!(every_tick >= 8, "client {ci} hears only {every_tick} of the nearest every tick");
    }
}

/// Two crowds 3 km apart on a full server with `scoped_sync`, and one player who goes from one to the other.
#[test]
fn a_player_crossing_between_crowds_changes_scope_for_everyone() {
    let place = |at: usize| move |i: usize, t: u64| {
        let mut s = crowd(i, t).unwrap();
        let east = if i == 0 { at } else { i % 2 };
        s.pos[0] += east as f64 * 3000.0;
        Some(s)
    };
    let mut w = full_world(Config { scoped_sync: true, ..password() }, place(0));
    w.loss = 0.02;
    let traveller = id_of(&w.clients[0]);
    let check = |w: &mut World, at: usize| {
        for _ in 0..60 {
            w.step(place(at));
        }
        for (i, c) in w.clients.iter().enumerate().skip(1) {
            let mut view = revived_net::stream::StreamView::default();
            c.events.iter().for_each(|e| if let LinkEvent::Event(ev) = e { view.apply(ev); });
            assert_eq!(view.streamed_in(traveller), i % 2 == at, "client {i} about the traveller at {at}");
        }
        let mut view = revived_net::stream::StreamView::default();
        w.clients[0].events.iter().for_each(|e| if let LinkEvent::Event(ev) = e { view.apply(ev); });
        for (i, c) in w.clients.iter().enumerate().skip(1) {
            assert_eq!(view.streamed_in(id_of(c)), i % 2 == at, "the traveller at {at} about client {i}");
        }
        forget_snapshots(w);
    };
    check(&mut w, 0);
    check(&mut w, 1);
    check(&mut w, 0);
}

/// A hundred players shooting at once: a player's queue stays short, so what matters still arrives soon.
#[test]
fn a_firefight_does_not_hold_up_other_events() {
    let mut w = full_world(password(), crowd);
    w.loss = 0.05;
    for round in 0..60u64 {
        for i in 0..100 {
            let origin = crowd(i, w.now).unwrap().pos;
            w.clients[i].link.send_event(Event::Shot { id: 0, origin, dir: [1.0, 0.0, 0.0], weapon: 1 });
        }
        if round == 50 {
            w.server.announce("the vault is open");
        }
        w.step(crowd);
        assert!(w.server.queue_depth().reliable_max_one < 100, "{:?}", w.server.queue_depth());
    }
    assert!(w.server.combat.shots_shed > 0);
    for c in &w.clients {
        assert!(chat(c).iter().any(|(_, t)| t == "the vault is open"));
        assert!(shots(c).len() > 200, "{}", shots(c).len());
    }
}

/// With `scoped_sync`, an entity far from a player is sent to it once a second instead of on every write.
#[test]
fn far_entities_are_sent_now_and_then() {
    let mut w = World::new(Config { scoped_sync: true, ..Config::default() });
    for name in ["owner", "near", "far"] {
        w.add(cfg(name, ""));
    }
    let state = |i: usize, _| Some(PlayerState { pos: [if i == 2 { 5000.0 } else { 0.0 }, 0.0, 10.0], ..Default::default() });
    for _ in 0..10 {
        w.step(state);
    }
    let owner = id_of(&w.clients[0]);
    let net = w.server.create_entity(revived_net::proto::net_kind::VEHICLE, 7, [0.0, 0.0, 10.0], w.now).unwrap();
    w.server.set_entity_owner(net, owner); // it may be already
    w.step(state);
    let epoch = w.clients[0].events.iter().rev().find_map(|e| match e {
        LinkEvent::Event(Event::NetOwner { net: n, epoch, .. }) if *n == net => Some(*epoch),
        LinkEvent::Event(Event::NetSpawn { net: n, epoch, .. }) if *n == net => Some(*epoch),
        _ => None,
    });
    let epoch = epoch.expect("the owner knows its entity");
    w.clients.iter_mut().for_each(|c| c.events.clear());
    for k in 0..60 {
        let write = EntityWrite { net, epoch, pos: [k as f64, 0.0, 10.0], rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() };
        let a = w.clients[0].addr;
        for q in w.clients[0].link.send_entities(&[write], w.now) {
            w.put(None, a, q);
        }
        w.step(state);
    }
    for _ in 0..21 {
        w.step(state);
    }
    let got = |w: &World, i: usize| -> Vec<f64> {
        w.clients[i].events.iter().filter_map(|e| match e { LinkEvent::Entities { writes, .. } => Some(writes.iter().map(|w| w.pos[0])), _ => None }).flatten().collect()
    };
    assert!((60..=61).contains(&got(&w, 1).len()), "every write, and maybe once more where it came to rest");
    assert!((3..=5).contains(&got(&w, 2).len()), "{:?}", got(&w, 2));
    assert_eq!(got(&w, 2).last(), Some(&59.0), "it ends where the entity is");
    // A script moves it far from its owner (and from everyone, so it stays theirs): the owner hears of that at once, or it would write the old place back.
    w.clients.iter_mut().for_each(|c| c.events.clear());
    assert!(w.server.move_entity_in(0, net, Some([2000.0, 0.0, 10.0]), None, w.now));
    (0..2).for_each(|_| w.step(state));
    assert_eq!(got(&w, 0), [2000.0]);
    // It drives on, and its owner changes before the far player was told: the last place comes with the new owner.
    w.clients.iter_mut().for_each(|c| c.events.clear());
    (0..41).for_each(|_| w.step(state));
    let write = EntityWrite { net, epoch, pos: [70.0, 0.0, 10.0], rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() };
    let a = w.clients[0].addr;
    for q in w.clients[0].link.send_entities(&[write], w.now) {
        w.put(None, a, q);
    }
    (0..2).for_each(|_| w.step(state));
    w.clients.iter_mut().for_each(|c| c.events.clear());
    let far = id_of(&w.clients[2]);
    assert!(w.server.set_entity_owner(net, far));
    (0..3).for_each(|_| w.step(state));
    let new = w.clients[2].events.iter().find_map(|e| match e {
        LinkEvent::Event(Event::NetOwner { net: n, owner, epoch }) if *n == net && *owner == far => Some(*epoch),
        _ => None,
    });
    let told = w.clients[2].events.iter().find_map(|e| match e { LinkEvent::Entities { writes, .. } => Some(writes[0]), _ => None });
    assert_eq!(told.map(|w| (Some(w.epoch), w.pos[0])), Some((new, 70.0)));
}

/// The smallest `movement_rate` with a crowd of cars: the nearest alone overdraw it, and everyone still gets a turn.
#[test]
fn nobody_is_left_out_at_the_lowest_rate() {
    let mut w = World::new(Config { movement_rate: 8, max_players: 40, ..Config::default() });
    for i in 0..40 {
        w.add(cfg(&format!("p{i}"), ""));
    }
    let state = |i: usize, now: u64| {
        let t = now as f64 / 1e6;
        let mut s = PlayerState { pos: [i as f64 * 5.0 + t.sin(), t.cos() * 9.0, 10.0], vel: [t.cos() as f32, t.sin() as f32, 0.0], ..Default::default() };
        s.vehicle = Some(revived_net::proto::VehicleState { pos: [i as f64 * 5.0 + t.sin() * 3.0, t.cos() * 9.0, 9.0], ..Default::default() });
        Some(s)
    };
    (0..100).for_each(|_| w.step(state));
    w.clients.iter_mut().for_each(|c| c.events.clear());
    (0..60).for_each(|_| w.step(state));
    let mut heard = std::collections::BTreeSet::new();
    for e in &w.clients[0].events {
        if let LinkEvent::Snapshot { players, .. } = e {
            heard.extend(players.iter().map(|p| p.id));
        }
    }
    assert_eq!(heard.len(), 39);
}
