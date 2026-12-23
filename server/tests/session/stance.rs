//! SixM v0.2 (protocol 24): cover, drive-bys, sitting and weapon attachments over the encoded wire: flags in
//! every state, the rest kept by the server for late joiners, players moved between buckets and restarted games.

use super::*;

fn on_foot(ci: usize) -> PlayerState {
    PlayerState { pos: [ci as f64 * 5.0, 0.0, 10.0], health: 100, ..Default::default() }
}

fn together(w: &mut World, steps: usize) {
    for _ in 0..steps {
        w.step(|ci, _| Some(on_foot(ci)));
    }
}

/// Every seat `c` heard for player `id`, oldest first.
fn sits(c: &Client, id: u8) -> Vec<u32> {
    c.events.iter().filter_map(|e| match e { LinkEvent::Event(Event::Sit { id: i, scenario }) if *i == id => Some(*scenario), _ => None }).collect()
}

fn look(c: &Client, id: u8) -> Option<(u32, Vec<u32>)> {
    c.events.iter().rev().find_map(|e| match e { LinkEvent::Event(Event::WeaponLook { id: i, weapon, items }) if *i == id => Some((*weapon, items.clone())), _ => None })
}

const BENCH: u32 = 0x5EA7_0001;

#[test]
fn sitting_and_attachments_reach_others_and_late_joiners_under_loss() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("ann", "")), w.add(cfg("bob", "")));
    together(&mut w, 20);
    w.loss = 0.2;
    w.reorder = true;
    let ann = id_of(&w.clients[a]);
    w.clients[a].link.send_event(Event::Sit { id: 0, scenario: BENCH });
    w.clients[a].link.send_event(Event::WeaponLook { id: 9, weapon: 77, items: vec![5, 3, 5, 0] });
    together(&mut w, 40);
    assert_eq!(sits(&w.clients[b], ann), [BENCH]);
    assert_eq!(look(&w.clients[b], ann), Some((77, vec![3, 5])), "sorted, no doubles, under the sender's id");
    assert!(sits(&w.clients[a], ann).is_empty() && look(&w.clients[a], ann).is_none(), "not echoed");
    // Said again (the game repeats it): nothing new for the others.
    w.clients[a].link.send_event(Event::Sit { id: 0, scenario: BENCH });
    w.clients[a].link.send_event(Event::WeaponLook { id: 0, weapon: 77, items: vec![3, 5] });
    together(&mut w, 40);
    assert_eq!(w.server.stance_stats.relayed, 2);
    let c = w.add(cfg("cat", ""));
    together(&mut w, 60);
    assert_eq!(sits(&w.clients[c], ann), [BENCH]);
    assert_eq!(look(&w.clients[c], ann), Some((77, vec![3, 5])));
    // Up again, and the attachments off.
    w.clients[a].link.send_event(Event::Sit { id: 0, scenario: 0 });
    w.clients[a].link.send_event(Event::WeaponLook { id: 0, weapon: 77, items: vec![] });
    together(&mut w, 40);
    assert_eq!(sits(&w.clients[c], ann), [BENCH, 0]);
    assert_eq!(look(&w.clients[b], ann), Some((77, vec![])));
}

#[test]
fn nobody_sits_dead_or_in_a_vehicle_and_a_flood_is_cut() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("ann", "")), w.add(cfg("bob", "")));
    together(&mut w, 20);
    let ann = id_of(&w.clients[a]);
    w.clients[a].link.send_event(Event::Sit { id: 0, scenario: BENCH });
    together(&mut w, 10);
    let driving = |ci: usize| {
        let mut s = on_foot(ci);
        if ci == a {
            s.set_vehicle(Some(revived_net::proto::VehicleState { model: 1, pos: s.pos, rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }));
        }
        Some(s)
    };
    for _ in 0..10 {
        w.step(|ci, _| driving(ci));
    }
    assert_eq!(sits(&w.clients[b], ann), [BENCH, 0], "got in a car");
    w.clients[a].link.send_event(Event::Sit { id: 0, scenario: BENCH });
    for _ in 0..10 {
        w.step(|ci, _| driving(ci));
    }
    assert_eq!((sits(&w.clients[b], ann).len(), w.server.stance_stats.refused), (2, 1));
    // Out again and seated; then the game reports its death.
    together(&mut w, 10);
    w.clients[a].link.send_event(Event::Sit { id: 0, scenario: BENCH });
    together(&mut w, 10);
    let rev = w.clients[a].events.iter().rev().find_map(|e| match e { LinkEvent::Event(Event::Health { id, rev, .. }) if *id == ann => Some(*rev), _ => None });
    w.clients[a].link.health_applied(rev.unwrap());
    for _ in 0..10 {
        w.step(|ci, _| {
            let mut s = on_foot(ci);
            if ci == a {
                s.health = 0;
                s.set(revived_net::proto::flags::DEAD, true);
            }
            Some(s)
        });
    }
    assert_eq!(sits(&w.clients[b], ann), [BENCH, 0, BENCH, 0], "died");
    // 60 changes at once from bob: a burst goes through, the rest doesn't.
    let before = w.server.stance_stats.relayed;
    for i in 0..60u32 {
        w.clients[b].link.send_event(Event::WeaponLook { id: 0, weapon: 1 + i, items: vec![] });
    }
    together(&mut w, 40);
    let passed = w.server.stance_stats.relayed - before;
    assert!((15..30).contains(&passed), "{passed}");
}

#[test]
fn a_bucket_move_and_a_restarted_game_keep_everyone_right() {
    let mut w = World::new(Config::default());
    let (a, b, c) = (w.add(cfg("ann", "")), w.add(cfg("bob", "")), w.add(cfg("cat", "")));
    together(&mut w, 20);
    let (ann, bob) = (id_of(&w.clients[a]), id_of(&w.clients[b]));
    w.clients[a].link.send_event(Event::Sit { id: 0, scenario: BENCH });
    w.clients[b].link.send_event(Event::WeaponLook { id: 0, weapon: 77, items: vec![3] });
    together(&mut w, 10);
    assert!(w.server.set_player_bucket(bob, 4, w.now));
    together(&mut w, 20);
    let heard = w.clients[b].events.len();
    assert!(w.server.set_player_bucket(ann, 4, w.now));
    together(&mut w, 20);
    let seen: Vec<_> = w.clients[b].events[heard..].iter().filter(|e| matches!(e, LinkEvent::Event(Event::Sit { id, scenario: BENCH }) if *id == ann)).collect();
    assert_eq!(seen.len(), 1, "bob learns how the newcomer sits");
    assert_eq!(look(&w.clients[a], bob), Some((77, vec![3])), "and she what bob holds");
    assert_eq!(w.server.player_stance(ann), Some((BENCH, None)));
    // Cat stayed behind and hears nothing of what happens there.
    let n = sits(&w.clients[c], ann).len();
    w.clients[a].link.send_event(Event::Sit { id: 0, scenario: 0 });
    together(&mut w, 10);
    assert_eq!(sits(&w.clients[c], ann).len(), n);
}

/// Cover and drive-by are flags of the state itself, whole or as a delta, with the aim along.
#[test]
fn cover_and_drive_by_flags_arrive_in_snapshots() {
    use revived_net::proto::flags::{DRIVE_BY, IN_COVER};
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("ann", "")), w.add(cfg("bob", "")));
    let ann = id_of_after_join(&mut w, a);
    let newest = |c: &Client| {
        c.events.iter().rev().find_map(|e| match e {
            LinkEvent::Snapshot { players, .. } => players.iter().find(|p| p.id == ann).map(|p| p.state),
            _ => None,
        })
    };
    let _ = b;
    for _ in 0..20 {
        w.step(|ci, _| {
            let mut s = on_foot(ci);
            s.set(IN_COVER, ci == a);
            Some(s)
        });
    }
    assert!(newest(&w.clients[b]).unwrap().has(IN_COVER));
    for _ in 0..20 {
        w.step(|ci, _| {
            let mut s = on_foot(ci);
            if ci == a {
                s.set_vehicle(Some(revived_net::proto::VehicleState { model: 1, pos: s.pos, rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }));
                s.set(DRIVE_BY, true);
                s.aim = Some([1.0, 0.25]);
            }
            Some(s)
        });
    }
    let s = newest(&w.clients[b]).unwrap();
    assert!(s.has(DRIVE_BY) && !s.has(IN_COVER) && (s.aim.unwrap()[0] - 1.0).abs() < 1e-3);
}

fn id_of_after_join(w: &mut World, i: usize) -> u8 {
    together(w, 20);
    id_of(&w.clients[i])
}
