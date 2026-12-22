use super::*;
use revived_net::proto::{AmbientEntity, AmbientKind};

#[test]
fn two_groups_keep_local_rate_and_reduce_cross_group_entries() {
    assert!(!Config::default().scoped_sync);
    assert!(Config::parse("scoped_sync = yes").is_err());
    let mut w = World::new(Config::parse("scoped_sync = true").unwrap());
    for i in 0..16 {
        w.add(cfg(&format!("peer{i}"), ""));
    }
    let state = |i: usize, _| {
        let mut s = PlayerState::default();
        s.pos[0] = if i < 8 { 0.0 } else { 2000.0 };
        s.set_vehicle(Some(Default::default()));
        Some(s)
    };
    for _ in 0..10 {
        w.step(state);
    }
    for client in &mut w.clients {
        client.events.clear();
    }
    for _ in 0..20 {
        w.step(state);
    }
    for client in &w.clients {
        let own = id_of(client);
        let mut counts = [0; 17];
        for snapshot in snapshots(client) {
            let LinkEvent::Snapshot { players, .. } = snapshot else {
                unreachable!()
            };
            assert!(players.len() <= 7);
            for entry in players {
                assert!(entry.state.vehicle.is_some());
                counts[entry.id as usize] += 1;
            }
        }
        for id in 1..=16 {
            let expected = if id == own {
                0
            } else if (id <= 8) == (own <= 8) {
                20
            } else {
                5
            };
            assert_eq!(counts[id as usize], expected, "viewer {own}, peer {id}");
        }
    }
}

#[test]
fn appearances_follow_visible_kind_and_replay_latest_on_entry() {
    let mut w = World::new(Config {
        ambient: true,
        scoped_sync: true,
        ..Config::default()
    });
    let host = w.add(cfg("host", ""));
    let viewer = w.add(cfg("viewer", ""));
    w.run(10);
    w.clients[host]
        .link
        .send_event(Event::AmbientOffer { on: true });
    w.run(4);
    let outfit = |n| Event::AmbientOutfit {
        key: 7,
        items: vec![[n, 0]],
    };
    w.clients[host].link.send_event(outfit(1));
    w.clients[host].link.send_event(Event::VehicleLook {
        id: 0,
        key: 7,
        items: vec![42],
    });
    w.run(4);
    assert!(ambient_outfits(&w.clients[viewer]).is_empty());

    let report = |w: &mut World, x| {
        let car = AmbientEntity {
            key: 7,
            model: 1,
            pos: [100.0, 0.0, 10.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        };
        let ped = AmbientEntity {
            kind: AmbientKind::Ped,
            pos: [x, 0.0, 10.0],
            ..car
        };
        let addr = w.clients[host].addr;
        for packet in w.clients[host].link.send_ambient(&[car, ped], w.now) {
            w.put(None, addr, packet);
        }
        w.run(4);
    };
    report(&mut w, 500.0);
    let late = w.add(cfg("late", ""));
    w.run(6);
    for i in [viewer, late] {
        assert!(ambient_outfits(&w.clients[i]).is_empty());
        assert_eq!(
            w.clients[i]
                .events
                .iter()
                .filter(|e| matches!(e,
            LinkEvent::Event(Event::VehicleLook { id: 0, key: 7, items }) if items == &[42]))
                .count(),
            1
        );
    }
    report(&mut w, 150.0);
    report(&mut w, 500.0);
    w.clients[host].link.send_event(outfit(2));
    w.run(4);
    assert_eq!(ambient_outfits(&w.clients[viewer]), vec![7]);
    report(&mut w, 150.0);
    w.clients[host].link.send_event(outfit(3));
    w.run(6);
    let seen: Vec<_> = w.clients[viewer]
        .events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(Event::AmbientOutfit { items, .. }) => Some(items[0][0]),
            _ => None,
        })
        .collect();
    assert_eq!(seen, [1, 2, 3]);
}

// SixM v0.2 (protocol 4): explicit stream-in and stream-out.

use revived_net::stream::{Change, StreamView};

/// The stream events `c` heard about player `id`, in order (Join and Leave included).
fn stream_events(c: &Client, id: u8) -> Vec<Event> {
    c.events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(ev @ (Event::StreamIn { id: i } | Event::StreamOut { id: i } | Event::Leave { id: i } | Event::Join { id: i, .. }))
                if *i == id =>
            {
                Some(ev.clone())
            }
            _ => None,
        })
        .collect()
}

fn view_of(c: &Client) -> StreamView {
    let mut v = StreamView::default();
    for e in &c.events {
        if let LinkEvent::Event(ev) = e {
            v.apply(ev);
        }
    }
    v
}

fn at(x: f64) -> PlayerState {
    PlayerState { pos: [x, 0.0, 10.0], ..Default::default() }
}

#[test]
fn joiners_hear_the_worlds_policy_only_when_scoped() {
    let mut w = World::new(Config::parse("scoped_sync = true\nstream_radius = 500\nstream_hysteresis = 50\ndistant_interval_ms = 100").unwrap());
    let a = w.add(cfg("a", ""));
    w.run(4);
    assert!(w.clients[a].events.contains(&LinkEvent::Event(Event::StreamPolicy { enter_m: 500, exit_m: 550, interval_ms: 100 })));
    let mut plain = World::new(Config::default());
    let b = plain.add(cfg("b", ""));
    let c = plain.add(cfg("c", ""));
    plain.step(|ci, _| Some(at(ci as f64 * 5000.0)));
    plain.run(4);
    for ci in [b, c] {
        assert!(!plain.clients[ci].events.iter().any(|e| matches!(e,
            LinkEvent::Event(Event::StreamPolicy { .. } | Event::StreamIn { .. } | Event::StreamOut { .. }))));
    }
}

/// Bob swings across the 1,000/1,100 m boundary for 60 s while 20 % of packets are lost and every batch
/// is reordered. Alice's events for bob alternate out/in, and her view ends where the server's is.
#[test]
fn repeated_boundary_crossings_under_loss_and_reordering_converge() {
    let mut w = World::new(Config::parse("scoped_sync = true").unwrap());
    let a = w.add(cfg("alice", ""));
    let b = w.add(cfg("bob", ""));
    w.run(10);
    w.loss = 0.2;
    w.reorder = true;
    // 1,050 ± 150 m: in at <= 1,000, out at > 1,100, a period of 4 s.
    let swing = |ci: usize, t: u64| Some(at(if ci == 0 { 0.0 } else { 1050.0 + 150.0 * (t as f64 / 1e6 * std::f64::consts::TAU / 4.0).sin() }));
    for _ in 0..1200 {
        w.step(swing);
    }
    w.loss = 0.0;
    w.reorder = false;
    // Settle far out, then come back in.
    for _ in 0..40 {
        w.step(|ci, _| Some(at(if ci == 0 { 0.0 } else { 3000.0 })));
    }
    let id = w.clients[b].link.player_id().unwrap();
    let evs: Vec<_> = stream_events(&w.clients[a], id).into_iter().filter(|e| !matches!(e, Event::Join { .. })).collect();
    assert!(evs.len() >= 20, "about 30 crossings each way: {}", evs.len());
    for (k, ev) in evs.iter().enumerate() {
        let want = if k % 2 == 0 { Event::StreamOut { id } } else { Event::StreamIn { id } };
        assert_eq!(ev, &want, "event {k} of {evs:?}");
    }
    assert!(!view_of(&w.clients[a]).streamed_in(id));
    // While out, bob is sampled every 200 ms: four ticks.
    let mark = w.clients[a].events.len();
    for _ in 0..40 {
        w.step(|ci, _| Some(at(if ci == 0 { 0.0 } else { 3000.0 })));
    }
    let sampled = w.clients[a].events[mark..].iter().filter(|e| matches!(e,
        LinkEvent::Snapshot { players, .. } if players.iter().any(|p| p.id == id))).count();
    assert_eq!(sampled, 10);
    for _ in 0..4 {
        w.step(|_, _| Some(at(0.0)));
    }
    assert!(view_of(&w.clients[a]).streamed_in(id));
    assert_eq!(stream_events(&w.clients[a], id).last(), Some(&Event::StreamIn { id }));
}

#[test]
fn stream_out_then_leave_then_slot_reuse() {
    let mut w = World::new(Config::parse("scoped_sync = true\ndistant_interval_ms = 0").unwrap());
    let a = w.add(cfg("alice", ""));
    let b = w.add(cfg("bob", ""));
    let far = |ci: usize, _| Some(at(if ci == 1 { 5000.0 } else { 0.0 }));
    for _ in 0..10 {
        w.step(far);
    }
    let id = w.clients[b].link.player_id().unwrap();
    assert_eq!(stream_events(&w.clients[a], id).last(), Some(&Event::StreamOut { id }));
    // Interval 0: nothing about bob after the stream-out.
    let mark = w.clients[a].events.len();
    for _ in 0..20 {
        w.step(far);
    }
    assert!(!w.clients[a].events[mark..].iter().any(|e| matches!(e,
        LinkEvent::Snapshot { players, .. } if players.iter().any(|p| p.id == id))));
    // Bob leaves the session while streamed out.
    let bye = w.clients[b].link.bye();
    let from = w.clients[b].addr;
    w.put(None, from, bye);
    w.deliver();
    w.clients[b].cut = true;
    w.run(4);
    let tail = stream_events(&w.clients[a], id);
    assert_eq!(&tail[tail.len() - 2..], &[Event::StreamOut { id }, Event::Leave { id }]);
    assert!(view_of(&w.clients[a]).streamed_in(id), "a left player is forgotten, not streamed out");
    // Carol takes the slot close by: streamed in from her Join, with no stale stream-out.
    let c = w.add(cfg("carol", ""));
    for _ in 0..10 {
        w.step(|ci, _| Some(at(if ci == 2 { 10.0 } else { 0.0 })));
    }
    assert_eq!(w.clients[c].link.player_id(), Some(id), "slot reused");
    assert!(matches!(stream_events(&w.clients[a], id).last(), Some(Event::Join { .. })));
    assert!(view_of(&w.clients[a]).streamed_in(id));
    // And a reused slot far away is streamed out again at once.
    for _ in 0..4 {
        w.step(|ci, _| Some(at(if ci == 2 { 9000.0 } else { 0.0 })));
    }
    assert_eq!(stream_events(&w.clients[a], id).last(), Some(&Event::StreamOut { id }));
}

/// Bucket 1 streams at 300/330 m, bucket 0 at the default 1,000/1,100 m. Players 500 m apart are streamed
/// out in bucket 1 only, and no stream event names a player of another world. A player who moves to the
/// other bucket (leaves and joins under that bucket's name) starts over with its new world's policy.
#[test]
fn radii_are_per_bucket_and_a_bucket_change_starts_over() {
    let c = Config::parse(
        "scoped_sync = true\nbucket.1 = \"Ari, Bea\"\nbucket.1.stream_radius = 300\nbucket.1.stream_hysteresis = 30\nbucket.1.distant_interval_ms = 100",
    )
    .unwrap();
    assert_eq!(c.streaming_for(1), revived_server::Streaming { radius_m: 300, hysteresis_m: 30, distant_interval_ms: 100 });
    assert_eq!(c.streaming_for(0), revived_server::Streaming::default());
    let mut w = World::new(c);
    let ari = w.add(cfg("Ari", ""));
    let bea = w.add(cfg("Bea", ""));
    let cam = w.add(cfg("Cam", ""));
    let dee = w.add(cfg("Dee", ""));
    let spread = |ci: usize, _| Some(at(if ci % 2 == 0 { 0.0 } else { 500.0 }));
    for _ in 0..10 {
        w.step(spread);
    }
    let id = |w: &World, ci: usize| w.clients[ci].link.player_id().unwrap();
    let policy = |w: &World, ci: usize| {
        w.clients[ci].events.iter().find_map(|e| match e {
            LinkEvent::Event(ev @ Event::StreamPolicy { .. }) => Some(ev.clone()),
            _ => None,
        })
    };
    assert_eq!(policy(&w, ari), Some(Event::StreamPolicy { enter_m: 300, exit_m: 330, interval_ms: 100 }));
    assert_eq!(policy(&w, cam), Some(Event::StreamPolicy { enter_m: 1000, exit_m: 1100, interval_ms: 200 }));
    assert!(!view_of(&w.clients[ari]).streamed_in(id(&w, bea)));
    assert!(!view_of(&w.clients[bea]).streamed_in(id(&w, ari)));
    assert!(view_of(&w.clients[cam]).streamed_in(id(&w, dee)));
    for (viewer, others) in [(ari, [cam, dee]), (cam, [ari, bea])] {
        for o in others {
            assert!(stream_events(&w.clients[viewer], id(&w, o)).is_empty(), "no stream event crosses worlds");
        }
    }
    // Bea moves to bucket 0 as "Eve": a new session there with bucket 0's policy and radii.
    let bye = w.clients[bea].link.bye();
    let from = w.clients[bea].addr;
    w.put(None, from, bye);
    w.deliver();
    w.clients[bea].cut = true;
    let eve = w.add(cfg("Eve", ""));
    for _ in 0..10 {
        w.step(|ci, _| Some(at(if ci == 4 || ci % 2 == 1 { 500.0 } else { 0.0 })));
    }
    assert_eq!(policy(&w, eve), Some(Event::StreamPolicy { enter_m: 1000, exit_m: 1100, interval_ms: 200 }));
    let eve_view = view_of(&w.clients[eve]);
    assert!(eve_view.server_driven());
    assert!(eve_view.streamed_in(id(&w, cam)) && eve_view.streamed_in(id(&w, dee)), "500 m is inside bucket 0's radius");
    assert!(view_of(&w.clients[cam]).streamed_in(id(&w, eve)));
    // Eve may reuse Bea's id: Ari's last word on it is Bea's Leave, nothing from Eve's world.
    assert!(matches!(stream_events(&w.clients[ari], id(&w, eve)).last(), None | Some(Event::Leave { .. })));
}

#[test]
fn stream_view_changes_are_reported_once() {
    let mut v = StreamView::default();
    assert_eq!(v.apply(&Event::StreamOut { id: 1 }), Some(Change::Out(1)));
    assert_eq!(v.apply(&Event::StreamIn { id: 1 }), Some(Change::In(1)));
}
