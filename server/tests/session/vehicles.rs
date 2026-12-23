//! SixM v0.2 (protocol 11): boats, aircraft and trains over the encoded wire, under loss and reordering: a
//! player's fast plane with its landing gear and rotors, network helicopters handed to a new owner, a train's
//! engine and carriages for a late joiner, and refused stale or foreign reports.

use super::*;
use revived_net::netview::NetView;
use revived_server::netid::VehicleInfo;
use revived_net::proto::{ext_bits, gear, light_bits, net_kind, veh_class, Event, NetId, VehicleExt, VehicleState};

fn view(c: &Client) -> NetView {
    let mut v = NetView::default();
    for e in &c.events {
        match e {
            LinkEvent::Joined { .. } => v.clear(),
            LinkEvent::Event(ev) => {
                v.apply_event(ev);
            }
            _ => {}
        }
    }
    v
}

fn created(w: &World, ci: usize, req: u16) -> NetId {
    *view(&w.clients[ci]).created.get(&req).expect("the server answered the create")
}

fn steps(w: &mut World, n: usize, state: impl Fn(usize, u64) -> Option<PlayerState> + Copy) {
    for _ in 0..n {
        w.step(state);
    }
}

/// A jet flying east at 220 m/s from x = -20000; its gear comes up 2 s in, its engine always runs.
fn pilot(t: u64) -> PlayerState {
    let secs = t as f64 / 1e6;
    let mut ext = VehicleExt { gear: if secs < 3.0 { gear::DEPLOYED } else { gear::RETRACTED }, ..Default::default() };
    ext.set_rotor_speed(1.0);
    ext.set(ext_bits::ENGINE_ON, true);
    let x = -20_000.0 + secs * 220.0;
    let mut s = PlayerState { pos: [x, 0.0, 400.0], ..Default::default() };
    s.set_vehicle(Some(VehicleState { model: 0x1A7E, veh_type: veh_class::PLANE, pos: [x, 0.0, 400.0], vel: [220.0, 0.0, 0.0], rot: [0.0, 0.0, 0.0, 1.0], ext: Some(ext), ..Default::default() }));
    s
}

#[test]
fn a_fast_plane_reaches_others_with_its_gear_and_trips_no_speed_check() {
    let mut w = World::new(Config::default());
    w.loss = 0.15;
    w.reorder = true;
    let (a, b) = (w.add(cfg("pilot", "")), w.add(cfg("watcher", "")));
    // Both near the plane's path (the default sync radius is world-wide; scoped sync is off).
    steps(&mut w, 200, |ci, t| Some(if ci == 0 { pilot(t) } else { PlayerState { pos: [0.0, 50.0, 10.0], ..Default::default() } }));
    let id_a = w.clients[a].link.player_id().unwrap();
    let seen: Vec<(u64, VehicleExt)> = w.clients[b]
        .events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Snapshot { server_time_us, players } => players.iter().find(|p| p.id == id_a).and_then(|p| p.state.vehicle).and_then(|v| v.ext).map(|x| (*server_time_us, x)),
            _ => None,
        })
        .collect();
    assert!(seen.len() > 100, "the watcher saw the plane in {} snapshots", seen.len());
    assert!(seen.iter().any(|(_, x)| x.gear == gear::DEPLOYED) && seen.last().unwrap().1.gear == gear::RETRACTED);
    assert!(seen.iter().all(|(_, x)| x.rotor == 255 && x.has(ext_bits::ENGINE_ON)));
    // No finding against the pilot at 220 m/s: aircraft have their own limit.
    let cheats = w.server.take_cheats();
    assert!(cheats.is_empty(), "{cheats:?}");
}

fn heli(rotor: f32, g: u8) -> VehicleExt {
    let mut ext = VehicleExt { gear: g, main_rotor: 250, tail_rotor: 250, ..Default::default() };
    ext.set_rotor_speed(rotor);
    ext.set(ext_bits::ENGINE_ON, rotor > 0.0);
    ext
}

fn vehicle_seen(w: &World, ci: usize, net: NetId) -> Option<(u8, VehicleExt, NetId)> {
    view(&w.clients[ci]).get(net).and_then(|e| e.vehicle)
}

#[test]
fn a_helicopter_keeps_its_state_through_a_handoff_and_reaches_a_late_joiner() {
    let mut w = World::new(Config::default());
    w.loss = 0.15;
    w.reorder = true;
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(20);
    w.clients[a].link.send_event(Event::NetCreate { req: 1, kind: net_kind::VEHICLE, model: 0x4E11, pos: [5.0, 0.0, 10.0] });
    w.run(20);
    let net = created(&w, a, 1);
    let spun = heli(1.0, gear::NONE);
    w.clients[a].link.send_event(Event::NetVehicle { net, epoch: 1, class: veh_class::HELI, ext: spun, engine: NetId::NONE });
    w.run(20);
    assert_eq!(vehicle_seen(&w, b, net), Some((veh_class::HELI, spun, NetId::NONE)));
    assert!(vehicle_seen(&w, a, net).is_none(), "the owner isn't told its own report");
    // Bob doesn't own it: his report is refused.
    let before = w.server.net.stats.vehicle_refused;
    w.clients[b].link.send_event(Event::NetVehicle { net, epoch: 1, class: veh_class::HELI, ext: heli(0.0, gear::NONE), engine: NetId::NONE });
    w.run(20);
    assert_eq!(w.server.net.stats.vehicle_refused, before + 1);
    // Alice leaves mid-air: the helicopter goes to bob with its rotors still turning.
    let bye = w.clients[a].link.bye();
    let addr_a = w.clients[a].addr;
    w.put(None, addr_a, bye);
    w.run(20);
    let e = w.server.net.get(net).unwrap();
    assert_eq!((e.owner, e.epoch), (2, 2));
    assert_eq!(e.vehicle.unwrap().ext, spun);
    // Bob, the new owner, lands it and stops the rotors under the new epoch.
    let landed = heli(0.0, gear::NONE);
    w.clients[b].link.send_event(Event::NetVehicle { net, epoch: 2, class: veh_class::HELI, ext: landed, engine: NetId::NONE });
    w.run(20);
    assert_eq!(w.server.net.get(net).unwrap().vehicle.unwrap().ext, landed);
    // A late joiner learns the landed helicopter.
    let c = w.add(cfg("carol", ""));
    w.run(40);
    assert_eq!(vehicle_seen(&w, c, net), Some((veh_class::HELI, landed, NetId::NONE)));
}

#[test]
fn a_late_joiner_gets_a_whole_train_in_order_and_an_engine_delete_breaks_it_up() {
    let mut w = World::new(Config::default());
    w.loss = 0.10;
    w.reorder = true;
    let a = w.add(cfg("driver", ""));
    w.run(60);
    assert!(w.clients[a].link.player_id().is_some());
    for req in 1..=4u16 {
        w.clients[a].link.send_event(Event::NetCreate { req, kind: net_kind::VEHICLE, model: 0x7A11, pos: [req as f32 * 20.0, 0.0, 10.0] });
    }
    w.run(40);
    let ids: Vec<NetId> = (1..=4).map(|r| created(&w, a, r)).collect();
    let engine = ids[0];
    for (i, net) in ids.iter().enumerate() {
        let mut ext = VehicleExt { track: 3, carriage: i as u8, cruise: 15.0, ..Default::default() };
        ext.set(ext_bits::TRAIN_FORWARD | ext_bits::TRAIN_STOPS, true);
        let link = if i == 0 { NetId::NONE } else { engine };
        w.clients[a].link.send_event(Event::NetVehicle { net: *net, epoch: 1, class: veh_class::TRAIN, ext, engine: link });
        // Reliable events in flight are capped; let them go a few at a time.
        w.run(4);
    }
    w.run(30);
    let b = w.add(cfg("rider", ""));
    w.run(60);
    let v = view(&w.clients[b]);
    assert_eq!(v.train(engine), ids[1..].to_vec(), "carriages front to back");
    assert!(v.get(ids[2]).unwrap().vehicle.unwrap().1.has(ext_bits::TRAIN_STOPS));
    // The engine is deleted: carriages stand alone on the server and for everyone.
    w.clients[a].link.send_event(Event::NetDelete { net: engine });
    w.run(30);
    assert!(w.server.net.entities().all(|e| e.vehicle.is_none_or(|v| v.engine.is_none())));
    assert!(view(&w.clients[b]).train(engine).is_empty());
}

/// Sixteen pilots with landing gear, colours and aim: the bigger vehicle part still packs into datagrams under the
/// limit (the encoded World checks every packet) and everyone sees everyone.
#[test]
fn sixteen_aircraft_with_every_part_still_pack_and_reach_everyone() {
    let mut w = World::new(Config::default());
    for i in 0..16 {
        w.add(cfg(&format!("pilot{i}"), ""));
    }
    for _ in 0..60 {
        w.step(|i, t| {
            let mut s = pilot(t);
            s.pos[1] = i as f64 * 30.0;
            s.aim = Some([0.5, 0.1]);
            if let Some(v) = s.vehicle.as_mut() {
                v.colours = Some([1, 2, 3, 4]);
            }
            Some(s)
        });
    }
    for c in &w.clients {
        let ids: std::collections::BTreeSet<u8> = c
            .events
            .iter()
            .rev()
            .take(40)
            .filter_map(|e| match e {
                LinkEvent::Snapshot { players, .. } => Some(players.iter().filter(|p| p.state.vehicle.is_some_and(|v| v.ext.is_some())).map(|p| p.id).collect::<Vec<_>>()),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(ids.len(), 15);
    }
}

/// SixM v0.2 (protocol 25): a road vehicle's engine, lights and silent siren reach others under loss, and their last
/// change arrives.
#[test]
fn a_cars_engine_lights_and_siren_reach_others() {
    let car = |t: u64| {
        let mut ext = VehicleExt::default();
        ext.set(ext_bits::ENGINE_ON, t < 4_000_000);
        ext.lights = if t < 3_000_000 { light_bits::SIREN | light_bits::ON } else { light_bits::SIREN | light_bits::SIREN_MUTED | light_bits::LEFT };
        let mut s = PlayerState { pos: [10.0, 0.0, 10.0], ..Default::default() };
        s.set_vehicle(Some(VehicleState { model: 0xCA2, veh_type: veh_class::CAR, pos: s.pos, rot: [0.0, 0.0, 0.0, 1.0], ext: Some(ext), ..Default::default() }));
        s
    };
    let mut w = World::new(Config::default());
    w.loss = 0.2;
    w.reorder = true;
    let (a, b) = (w.add(cfg("driver", "")), w.add(cfg("watcher", "")));
    steps(&mut w, 200, |ci, t| Some(if ci == 0 { car(t) } else { PlayerState { pos: [0.0, 5.0, 10.0], ..Default::default() } }));
    let id = w.clients[a].link.player_id().unwrap();
    let seen: Vec<VehicleExt> = w.clients[b]
        .events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Snapshot { players, .. } => players.iter().find(|p| p.id == id).and_then(|p| p.state.vehicle).and_then(|v| v.ext),
            _ => None,
        })
        .collect();
    assert!(seen.iter().any(|x| x.has(ext_bits::ENGINE_ON) && x.lights == light_bits::SIREN | light_bits::ON));
    let last = seen.last().unwrap();
    assert_eq!((last.has(ext_bits::ENGINE_ON), last.lights), (false, light_bits::SIREN | light_bits::SIREN_MUTED | light_bits::LEFT));
}

/// A player at `pos`, at the controls (`seat` 0) of a helicopter or on foot.
fn at(pos: [f64; 3], seat: Option<u8>) -> PlayerState {
    let mut s = PlayerState { pos, ..Default::default() };
    s.set_vehicle(seat.map(|seat| VehicleState { model: 0x4E11, veh_type: veh_class::HELI, seat, pos, rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }));
    s
}

fn known_helis(w: &mut World, nets: &[NetId]) {
    for n in nets {
        assert!(w.server.set_vehicle_info(*n, VehicleInfo { class: veh_class::HELI, ext: VehicleExt::default(), engine: NetId::NONE }));
    }
}

/// SixM v0.2 (protocol 25): who takes a network aircraft's pilot seat becomes its owner; passengers and players on
/// foot don't, and a script's choice during the flight stands.
#[test]
fn a_pilot_owns_the_aircraft_it_flies() {
    let mut w = World::new(Config::default());
    w.loss = 0.1;
    let (a, b, c) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")), w.add(cfg("cat", "")));
    let foot = |ci: usize, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], None));
    steps(&mut w, 30, foot);
    for (req, x) in [(1, 0.0), (2, 200.0)] {
        w.clients[a].link.send_event(Event::NetCreate { req, kind: net_kind::VEHICLE, model: 0x4E11, pos: [x, 0.0, 10.0] });
    }
    steps(&mut w, 30, foot);
    let (heli, far) = (created(&w, a, 1), created(&w, a, 2));
    known_helis(&mut w, &[heli, far]);
    let id = |w: &World, ci: usize| w.clients[ci].link.player_id().unwrap();
    let (ia, ib, ic) = (id(&w, a), id(&w, b), id(&w, c));
    let owner = |w: &World, n: NetId| w.server.net.get(n).unwrap().owner;
    assert_eq!((owner(&w, heli), owner(&w, far)), (ia, ia));
    // Cat rides along: nothing changes. Bob flies: the near helicopter is bob's, and everyone hears it.
    steps(&mut w, 30, |ci, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], (ci == 2).then_some(2))));
    assert_eq!(owner(&w, heli), ia);
    let flying = |ci: usize, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], match ci { 1 => Some(0), 2 => Some(2), _ => None }));
    steps(&mut w, 40, flying);
    assert_eq!((owner(&w, heli), owner(&w, far)), (ib, ia));
    assert_eq!(view(&w.clients[c]).get(heli).unwrap().owner, ib);
    // Cat claims the pilot's seat too: the one flying it keeps it.
    steps(&mut w, 30, |ci, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], (ci > 0).then_some(0))));
    assert_eq!(owner(&w, heli), ib);
    // A script gives it to cat during bob's flight: it stands until bob takes off again.
    assert!(w.server.set_entity_owner(heli, ic));
    steps(&mut w, 30, flying);
    assert_eq!(owner(&w, heli), ic);
    steps(&mut w, 20, foot);
    assert_eq!(owner(&w, heli), ic, "it stays with its owner after landing");
    steps(&mut w, 40, flying);
    assert_eq!(owner(&w, heli), ib);
}

/// Claiming a pilot's seat far from where the player stands takes nothing, and a restarted game gets no aircraft for
/// what it sent before.
#[test]
fn a_claimed_or_forgotten_flight_takes_no_aircraft() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    let foot = |ci: usize, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], None));
    steps(&mut w, 30, foot);
    for (req, x) in [(1, 0.0), (2, 5000.0)] {
        w.clients[a].link.send_event(Event::NetCreate { req, kind: net_kind::VEHICLE, model: 0x4E11, pos: [x, 0.0, 10.0] });
    }
    steps(&mut w, 30, foot);
    let (near, far) = (created(&w, a, 1), created(&w, a, 2));
    known_helis(&mut w, &[near, far]);
    let (ia, ib) = (w.clients[a].link.player_id().unwrap(), w.clients[b].link.player_id().unwrap());
    let owner = |w: &World, n: NetId| w.server.net.get(n).unwrap().owner;
    steps(&mut w, 40, |ci, _| {
        let mut s = at([ci as f64 * 3.0, 0.0, 10.0], (ci == 1).then_some(0));
        if let Some(v) = &mut s.vehicle {
            v.pos = [5000.0, 0.0, 10.0];
        }
        Some(s)
    });
    assert_eq!((owner(&w, near), owner(&w, far)), (ia, ia), "bob stands at the near one");
    let fly = |ci: usize, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], (ci == 1).then_some(0)));
    steps(&mut w, 40, fly);
    assert_eq!(owner(&w, near), ib);
    // Bob's game restarts on the same address and loads: it sends no state yet.
    assert!(w.server.set_entity_owner(near, ia));
    w.clients[b].link = ClientLink::new(cfg("bob", ""));
    steps(&mut w, 60, |ci, t| if ci == 1 { None } else { foot(ci, t) });
    assert_eq!(w.clients[b].link.player_id(), Some(ib), "back in the same slot");
    assert_eq!(owner(&w, near), ia);
    steps(&mut w, 60, fly);
    assert_eq!(owner(&w, near), ib);
}

/// A pilot's claim isn't taken at its word: not for a car, not for one with a player at the wheel, not in passing, and
/// it doesn't let the pilot delete what the server made.
#[test]
fn a_false_claim_takes_nothing_and_a_true_one_deletes_nothing() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    let foot = |ci: usize, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], None));
    let fly = |ci: usize, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], (ci == b).then_some(0)));
    steps(&mut w, 30, foot);
    let (ia, ib) = (w.clients[a].link.player_id().unwrap(), w.clients[b].link.player_id().unwrap());
    let owner = |w: &World, n: NetId| w.server.net.get(n).unwrap().owner;
    let now = w.now;
    let net = w.server.create_entity(net_kind::VEHICLE, 0x4E11, [0.0, 0.0, 10.0], now).unwrap();
    assert_eq!(owner(&w, net), ia);
    // Nobody but bob says it is a helicopter; then its owner says it is a car.
    steps(&mut w, 40, fly);
    assert_eq!(owner(&w, net), ia);
    let car = VehicleInfo { class: veh_class::CAR, ext: VehicleExt::default(), engine: NetId::NONE };
    assert!(w.server.set_vehicle_info(net, car));
    steps(&mut w, 20, foot);
    steps(&mut w, 40, fly);
    assert_eq!(owner(&w, net), ia);
    // It is one, but alice sat at its controls before bob did.
    known_helis(&mut w, &[net]);
    let both = |ci: usize, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], Some(0)));
    steps(&mut w, 20, |ci, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], (ci == a).then_some(0))));
    steps(&mut w, 40, both);
    assert_eq!(owner(&w, net), ia);
    // Alice gets out while bob has long been flying his own: passing this one takes nothing.
    steps(&mut w, 20, foot);
    let apart = |ci: usize, _| Some(if ci == b { at([500.0, 0.0, 10.0], Some(0)) } else { at([0.0, 0.0, 10.0], None) });
    steps(&mut w, (7_000_000 / TICK_US) as usize, apart);
    steps(&mut w, 40, fly);
    assert_eq!(owner(&w, net), ia);
    // Boarding does, but it stays the server's to delete.
    steps(&mut w, 20, foot);
    steps(&mut w, 40, fly);
    assert_eq!(owner(&w, net), ib);
    w.clients[b].link.send_event(Event::NetDelete { net });
    steps(&mut w, 20, fly);
    assert!(w.server.net.get(net).is_some());
}

/// SixM v0.2: a car is its driver's like an aircraft its pilot's, whether its class is known or not; a train isn't.
#[test]
fn a_driver_owns_the_network_car_it_drives() {
    let mut w = World::new(Config::default());
    w.loss = 0.1;
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    let sit = |x: f64, veh_type: u8| {
        let mut s = at([x, 0.0, 10.0], Some(0));
        s.vehicle.as_mut().unwrap().veh_type = veh_type;
        s
    };
    let foot = |ci: usize, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], None));
    steps(&mut w, 30, foot);
    let (ia, ib) = (w.clients[a].link.player_id().unwrap(), w.clients[b].link.player_id().unwrap());
    let now = w.now;
    let car = w.server.create_entity(net_kind::VEHICLE, 0x4E11, [0.0, 0.0, 10.0], now).unwrap();
    let owner = |w: &World, n: NetId| w.server.net.get(n).unwrap().owner;
    assert_eq!(owner(&w, car), ia);
    // Bob drives one of the same model further off: another car.
    steps(&mut w, 40, |ci, t| if ci == b { Some(sit(9.0, veh_class::CAR)) } else { foot(ci, t) });
    assert_eq!(owner(&w, car), ia);
    steps(&mut w, 20, foot);
    let drive = |ci: usize, t: u64| if ci == b { Some(sit(2.0, veh_class::CAR)) } else { foot(ci, t) };
    let train = VehicleInfo { class: veh_class::TRAIN, ext: VehicleExt::default(), engine: NetId::NONE };
    assert!(w.server.set_vehicle_info(car, train));
    steps(&mut w, 40, drive);
    assert_eq!(owner(&w, car), ia, "a train's owner is a script's choice");
    assert!(w.server.set_vehicle_info(car, VehicleInfo { class: veh_class::UNKNOWN, ..train }));
    steps(&mut w, 20, foot);
    steps(&mut w, 40, drive);
    assert_eq!(owner(&w, car), ib);
}

/// SixM v0.2: a script's vehicle whose owner went far away passes to a player beside it, not the other way round, and
/// one a player made stays theirs.
#[test]
fn a_far_owner_hands_a_scripts_entity_to_a_near_player() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    let near = |ci: usize, _| Some(at([ci as f64 * 3.0, 0.0, 10.0], None));
    steps(&mut w, 30, near);
    let (ia, ib) = (w.clients[a].link.player_id().unwrap(), w.clients[b].link.player_id().unwrap());
    let now = w.now;
    let net = w.server.create_entity(net_kind::VEHICLE, 0x4E11, [0.0, 0.0, 10.0], now).unwrap();
    w.clients[a].link.send_event(Event::NetCreate { req: 1, kind: net_kind::VEHICLE, model: 0x4E11, pos: [0.0, 0.0, 10.0] });
    steps(&mut w, 30, near);
    let own = created(&w, a, 1);
    let owner = |w: &World, n: NetId| w.server.net.get(n).unwrap().owner;
    assert_eq!((owner(&w, net), owner(&w, own)), (ia, ia));
    let apart = |ci: usize, _| Some(at([if ci == a { 400.0 } else { 3.0 }, 0.0, 10.0], None));
    steps(&mut w, 60, apart);
    assert_eq!((owner(&w, net), owner(&w, own)), (ib, ia));
    // Both far: it stays with who had it.
    steps(&mut w, 60, |_, _| Some(at([900.0, 0.0, 10.0], None)));
    assert_eq!(owner(&w, net), ib);
}
