//! SixM v0.2 (protocol 18): snapshot deltas between a real server and real client links. What a client is told must
//! be what the player did, whatever the link loses or reorders.
use super::*;

use revived_net::proto::{Message, MoveMode, UpdateBody, VehicleExt, VehicleState};

/// Player `i` at `t`: on foot, driving or flying, changing between them, with everything moving.
fn busy(i: usize, t: u64) -> PlayerState {
    let s = t as f64 / 1e6;
    let a = s * 0.7 + i as f64;
    let mut p = PlayerState {
        pos: [900.0 * a.cos(), -900.0 * a.sin(), 30.0 + a.sin()],
        heading: (a % 6.0) as f32,
        vel: [(-630.0 * a.sin()) as f32, (-630.0 * a.cos()) as f32, 0.1],
        move_mode: if (s as u64 + i as u64) % 3 == 0 { MoveMode::Sprint } else { MoveMode::Walk },
        model: 77 + i as u32,
        weapon: (s / 2.0) as u32,
        aim: ((s as usize + i) % 4 == 0).then_some([a.sin() as f32, a.cos() as f32]),
        ..Default::default()
    };
    if (s as usize / 3 + i) % 2 == 0 {
        p.set_vehicle(Some(VehicleState {
            model: 9, veh_type: (i % 2) as u8, pos: p.pos, rot: [0.0, 0.0, (a / 2.0).sin() as f32, (a / 2.0).cos() as f32],
            vel: p.vel, angvel: [0.0, 0.0, 0.7], steer: a.sin() as f32, throttle: (t / 50_000) as u8, brake: 0,
            colours: Some([1, 2, 3, i as u8]), ext: (i % 2 == 1).then(|| VehicleExt { rotor: s as u8, ..Default::default() }),
            ..Default::default()
        }));
    }
    p.as_received()
}

fn close(got: &PlayerState, want: &PlayerState) {
    // Health, armor and life are the server's own.
    let exact = |s: &PlayerState| {
        let v = s.vehicle.map(|v| (v.model, v.veh_type, v.seat, v.throttle, v.brake, v.colours, v.ext));
        (s.flags & !revived_net::proto::flags::DEAD, s.move_mode, s.model, s.weapon, s.aim, v)
    };
    assert_eq!(exact(got), exact(want));
    let near = |a: &[f64], b: &[f64], by: f64| assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() <= by), "{a:?} {b:?}");
    let wide = |v: &[f32]| v.iter().map(|x| f64::from(*x)).collect::<Vec<_>>();
    near(&got.pos, &want.pos, 0.001);
    near(&wide(&[got.heading]), &wide(&[want.heading]), 0.001);
    near(&wide(&got.vel), &wide(&want.vel), 0.005);
    if let (Some(g), Some(w)) = (&got.vehicle, &want.vehicle) {
        near(&g.pos, &w.pos, 0.001);
        near(&wide(&g.rot), &wide(&w.rot), 0.001);
        near(&wide(&g.vel), &wide(&w.vel), 0.005);
        near(&wide(&[g.steer]), &wide(&[w.steer]), 0.005);
    }
}

/// Checks every state every client was told since the last call; returns how many.
fn check_all(w: &mut World, skip: &[usize]) -> usize {
    let ids: Vec<_> = w.clients.iter().map(|c| c.link.player_id()).collect();
    let mut n = 0;
    for (ci, c) in w.clients.iter_mut().enumerate() {
        assert_eq!(c.link.snapshots_unresolved, 0);
        for ev in std::mem::take(&mut c.events) {
            let LinkEvent::Snapshot { server_time_us, players } = ev else { continue };
            if skip.contains(&ci) {
                continue;
            }
            for e in players {
                let Some(i) = ids.iter().enumerate().position(|(i, id)| *id == Some(e.id) && !skip.contains(&i)) else { continue };
                close(&e.state, &busy(i, server_time_us - u64::from(e.age_ms) * 1000));
                n += 1;
            }
        }
    }
    n
}

fn busy_run(w: &mut World, steps: usize) {
    for _ in 0..steps {
        w.step(|i, t| Some(busy(i, t)));
    }
}

#[test]
fn every_client_sees_what_players_did_under_loss_and_reordering() {
    for (loss, reorder) in [(0.0, false), (0.05, true), (0.4, true)] {
        let mut w = World::new(Config::default());
        for i in 0..6 {
            w.add(cfg(&format!("p{i}"), ""));
        }
        busy_run(&mut w, 20);
        w.clients.iter_mut().for_each(|c| c.events.clear());
        (w.loss, w.reorder) = (loss, reorder);
        busy_run(&mut w, 400);
        let n = check_all(&mut w, &[]);
        let most = 6 * 5 * 400;
        assert!(n as f64 >= f64::from(most) * (1.0 - loss) * 0.93, "{n} of {most} at {loss}");
    }
}

#[test]
fn a_silent_link_resumes_with_whole_states() {
    let mut w = World::new(Config::default());
    for i in 0..3 {
        w.add(cfg(&format!("p{i}"), ""));
    }
    busy_run(&mut w, 40);
    w.clients[0].cut = true;
    busy_run(&mut w, 60);
    w.clients[0].cut = false;
    w.clients[0].events.clear();
    // The first tick back can't build on anything the client still has to acknowledge.
    w.now += TICK_US;
    let to = w.clients[0].addr;
    let sent: Vec<_> = w.server.tick(w.now).into_iter().filter(|(_, a)| *a == to).collect();
    let bodies: Vec<_> = sent.iter().filter_map(|(p, _)| match &p.msg {
        Message::Snapshot { players, .. } => Some(players.iter().map(|p| matches!(p.body, UpdateBody::Full(_)))),
        _ => None,
    }).flatten().collect();
    assert_eq!(bodies, [true, true]);
    busy_run(&mut w, 40);
    assert!(check_all(&mut w, &[]) >= 2 * 39);
}

/// A restarted game (new session, same slot) and a new player in a freed slot start from nothing.
#[test]
fn restarts_and_reused_slots_never_build_on_the_old_occupant() {
    let mut w = World::new(Config::default());
    for i in 0..3 {
        w.add(cfg(&format!("p{i}"), ""));
    }
    (w.loss, w.reorder) = (0.05, true);
    busy_run(&mut w, 60);
    let old = w.clients[2].link.player_id();
    assert!(old.is_some());
    w.clients[1].link = ClientLink::new(cfg("p1", ""));
    let bye = w.clients[2].link.bye();
    w.put(None, w.clients[2].addr, bye.clone());
    w.put(None, w.clients[2].addr, bye);
    w.deliver();
    w.clients[2].cut = true;
    let new = w.add(cfg("newcomer", ""));
    busy_run(&mut w, 200);
    assert_eq!(w.clients[new].link.player_id(), old, "the slot was reused");
    w.clients.iter_mut().for_each(|c| assert_eq!(c.link.snapshots_unresolved, 0));
    w.clients.iter_mut().for_each(|c| c.events.clear());
    busy_run(&mut w, 100);
    assert!(check_all(&mut w, &[2]) > 3 * 2 * 80);
}

/// Scoped sync samples a distant player less often, or not at all, until it is back in range: its baseline ages
/// meanwhile.
#[test]
fn players_crossing_the_stream_radius_are_told_right_whatever_the_distant_rate() {
    for distant_interval_ms in [0, 200] {
        let streaming = revived_server::Streaming { radius_m: 3_000, hysteresis_m: 100, distant_interval_ms };
        let mut w = World::new(Config { scoped_sync: true, streaming, ..Config::default() });
        for i in 0..6 {
            w.add(cfg(&format!("p{i}"), ""));
        }
        (w.loss, w.reorder) = (0.05, true);
        busy_run(&mut w, 60);
        w.clients.iter_mut().for_each(|c| c.events.clear());
        // `busy` keeps everyone within 1,800 m; one player leaves for 5 s at a time.
        for k in 0..600 {
            w.step(|i, t| {
                let mut s = busy(i, t);
                if i == 0 && (k / 100) % 2 == 1 {
                    s.pos[2] += 5_000.0;
                }
                Some(s)
            });
        }
        let id = w.clients[0].link.player_id().unwrap();
        let (mut crossings, mut told) = (0, 0);
        for c in &mut w.clients[1..] {
            assert_eq!(c.link.snapshots_unresolved, 0);
            for ev in std::mem::take(&mut c.events) {
                match ev {
                    LinkEvent::Event(Event::StreamIn { id: i } | Event::StreamOut { id: i }) if i == id => crossings += 1,
                    LinkEvent::Snapshot { server_time_us, players } => for e in players.iter().filter(|e| e.id == id) {
                        let mut want = busy(0, server_time_us - u64::from(e.age_ms) * 1000);
                        if e.state.pos[2] > 2_000.0 {
                            want.pos[2] += 5_000.0;
                        }
                        close(&e.state, &want);
                        told += 1;
                    },
                    _ => {}
                }
            }
        }
        assert!(crossings >= 5 && told > 300, "{crossings} crossings, told {told} times");
    }
}

/// A client that claims to have received everything, lost or not, only confuses itself.
#[test]
fn a_client_acknowledging_what_it_never_got_harms_nobody_else() {
    let mut w = World::new(Config::default());
    for i in 0..3 {
        w.add(cfg(&format!("p{i}"), ""));
    }
    busy_run(&mut w, 40);
    let liar = w.clients[0].addr;
    let mut lie = w.clients[0].link.send_state(busy(0, w.now), w.now).unwrap();
    w.clients.iter_mut().for_each(|c| c.events.clear());
    let mut deltas = 0;
    w.clients[0].cut = true;
    for k in 0..200u64 {
        lie.header.seq = lie.header.seq.wrapping_add(1);
        // Everything in the past, and now and then packets the server hasn't sent.
        lie.header.ack = lie.header.ack.wrapping_add(if k % 50 == 49 { 40_000 } else { 1 });
        lie.header.ack_bits = u32::MAX;
        if let Message::State { client_time_us, .. } = &mut lie.msg {
            *client_time_us = w.now;
        }
        w.server.handle(lie.clone(), liar, w.now);
        w.now += TICK_US;
        for ci in 1..3 {
            let p = w.clients[ci].link.send_state(busy(ci, w.now), w.now).unwrap();
            let from = w.clients[ci].addr;
            w.put(None, from, p);
        }
        w.deliver();
        for (p, to) in w.server.tick(w.now) {
            if to == liar {
                p.encode().unwrap();
                if let Message::Snapshot { players, .. } = &p.msg {
                    deltas += players.iter().filter(|u| matches!(u.body, UpdateBody::Delta { .. })).count();
                }
            } else {
                let ci = w.clients.iter().position(|c| c.addr == to).unwrap();
                w.put(Some(ci), addr(999), p);
            }
        }
        w.deliver();
    }
    assert!(deltas > 0, "the lie was believed");
    assert!(check_all(&mut w, &[0]) >= 2 * 195);
}
