//! Observe real per-recipient server output using the existing encoded ClientLink.
use super::*;

use revived_net::proto::{Message, UpdateBody, VehicleState, HEADER_LEN, MAX_PACKET};

#[derive(Clone, Copy)]
enum Shape {
    Foot,
    Mixed,
    Vehicle,
}

fn observed_tick(w: &mut World) -> Vec<(usize, Packet)> {
    w.now += TICK_US;
    let who = w.clients[0].addr;
    w.server.tick(w.now).into_iter().filter(|(_, to)| *to == who).map(|(p, _)| {
        let wire = p.encode().expect("an in-budget datagram");
        let length = wire.len();
        assert!(length <= MAX_PACKET);
        (length, Packet::decode(&wire).expect("same protocol reader"))
    }).collect()
}

fn shape_fit(shape: Shape, wanted_counts: &[usize], body_sizes: &[usize], pressure: bool) {
    // SixM v0.3: room for sixteen whole vehicle states a tick, which is more than the default budget.
    let mut w = World::new(Config { movement_rate: 64, ..Config::default() });
    for i in 0..16 {
        w.add(cfg(&format!("packing{i}"), ""));
    }
    for step in 0..40 {
        // SixM v0.2 (protocol 18): the observer acknowledges nothing for over 20 samples, so whole states go out.
        w.clients[0].cut = step >= 15;
        w.step(|i, t| {
            let mut state = walker(i, t);
            if matches!(shape, Shape::Vehicle) || matches!(shape, Shape::Mixed) && i >= 9 {
                state.set_vehicle(Some(VehicleState { model: 8, colours: Some([1, 2, 3, 4]), ..Default::default() }));
                state.aim = Some([0.5, 0.1]);
            }
            Some(state)
        });
    }
    w.clients[0].cut = false;
    assert_eq!(w.server.player_count(), 16);
    w.clients[0].events.clear();
    let expected = w.clients[1..].iter().map(|c| c.link.player_id().unwrap()).collect::<Vec<_>>();
    let observer = w.clients[0].link.player_id().unwrap();
    let short = "s".repeat(180);
    let long = "l".repeat(200);
    if pressure {
        assert!(w.server.tell(observer, short.clone()));
        assert!(w.server.tell(observer, long.clone()));
    }

    let packets = observed_tick(&mut w);
    let mut ids = Vec::new();
    let mut counts = Vec::new();
    let mut sizes = Vec::new();
    let mut long_copies = 0;
    for (length, p) in &packets {
        long_copies += p.events.iter().filter(|(_, e)| matches!(e, Event::Chat { text, .. } if text == &long)).count();
        if let Message::Snapshot { server_time_us, players } = &p.msg {
            counts.push(players.len());
            assert_eq!(*server_time_us, w.now);
            let base = Packet { header: p.header, events: Vec::new(), msg: p.msg.clone() }.encode().unwrap().len();
            sizes.push(base);
            assert!(MAX_PACKET - base - 1 >= 190);
            for peer in players {
                let UpdateBody::Full(state) = &peer.body else { panic!("a delta without an acknowledged baseline") };
                assert_eq!(peer.age_ms, 50);
                assert!(!ids.contains(&peer.id));
                let i = expected.iter().position(|id| *id == peer.id).unwrap() + 1;
                assert!((state.pos[0] - walker(i, w.now - TICK_US).pos[0]).abs() < 0.05);
                let vehicle = matches!(shape, Shape::Vehicle) || matches!(shape, Shape::Mixed) && i >= 9;
                assert_eq!(state.encoded_len(), if vehicle { 137 } else { 53 });
                assert_eq!(state.vehicle.and_then(|v| v.colours), vehicle.then_some([1, 2, 3, 4]));
                assert_eq!(state.aim.is_some(), vehicle);
                ids.push(peer.id);
            }
            if pressure && counts.len() == 1 {
                assert_eq!(*length, 1197, "a short reliable chat fits in the maximal movement packet");
                assert!(p.events.iter().any(|(_, e)| matches!(e, Event::Chat { text, .. } if text == &short)));
                assert!(!p.events.iter().any(|(_, e)| matches!(e, Event::Chat { text, .. } if text == &long)));
            }
        }
    }
    assert_eq!(ids, expected, "capture keeps existing recipient order");
    assert_eq!(counts, wanted_counts);
    assert_eq!(sizes, body_sizes);
    // SixM v0.3: what doesn't fit the first datagram goes in the next with room, once a tick.
    assert_eq!(long_copies, usize::from(pressure));

    // Reverse the ordinary tick's encoded datagrams, including potentially redundant
    // reliable prefixes. ClientLink must emit all peer observations and each chat once.
    for (_, p) in packets.into_iter().rev() {
        w.put(Some(0), addr(999), p);
    }
    w.deliver();
    let mut emitted = snapshots(&w.clients[0]).iter().filter_map(|event| match event {
        LinkEvent::Snapshot { server_time_us, players } if *server_time_us == w.now => Some(players),
        _ => None,
    }).flatten().map(|p| p.id).collect::<Vec<_>>();
    emitted.sort_unstable();
    assert_eq!(emitted, expected);
    // SixM v0.2 (protocol 18): once those are acknowledged everyone fits one small datagram.
    if !pressure {
        let ack = w.clients[0].link.send_state(walker(0, w.now), w.now).unwrap();
        w.put(None, w.clients[0].addr, ack);
        w.deliver();
        let packets = observed_tick(&mut w);
        let [(length, Packet { msg: Message::Snapshot { players, .. }, .. })] = &packets[..] else { panic!("{packets:?}") };
        assert!(players.iter().all(|p| matches!(p.body, UpdateBody::Delta { .. })) && players.len() == 15);
        assert_eq!(*length, HEADER_LEN + 9 + 15 * 5, "nobody moved since");
    } else {
        assert_eq!(chat(&w.clients[0]), [(0, short), (0, long)]);
        let ack = w.clients[0].link.send_state(walker(0, w.now), w.now).unwrap();
        w.put(None, w.clients[0].addr, ack);
        w.deliver();
        for (_, p) in observed_tick(&mut w) {
            assert!(!p.events.iter().any(|(_, e)| matches!(e, Event::Chat { .. })));
        }
    }
}

#[test]
fn movement_batches_use_exact_foot_mixed_and_vehicle_wire_budgets() {
    shape_fit(Shape::Foot, &[15], &[869], false);
    shape_fit(Shape::Mixed, &[11, 4], &[897, 589], false);
    shape_fit(Shape::Vehicle, &[7, 7, 1], &[1009, 1009, 169], true);
}

#[test]
fn empty_movement_heartbeat_still_reaches_the_only_client() {
    let mut w = World::new(Config::default());
    w.add(cfg("alone", ""));
    w.run(20);
    w.clients[0].events.clear();
    let packets = observed_tick(&mut w);
    let snapshots = packets.into_iter().filter(|(_, p)| matches!(p.msg, Message::Snapshot { .. })).collect::<Vec<_>>();
    assert_eq!(snapshots.len(), 1);
    let (bytes, snapshot) = snapshots.into_iter().next().unwrap();
    assert_eq!(bytes, HEADER_LEN + 9);
    assert!(matches!(&snapshot.msg, Message::Snapshot { players, .. } if players.is_empty()));
    w.put(Some(0), addr(999), snapshot);
    w.deliver();
    assert!(matches!(w.clients[0].events.last(), Some(LinkEvent::Snapshot { players, .. }) if players.is_empty()));
}
