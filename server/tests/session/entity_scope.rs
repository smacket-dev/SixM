//! SixM: with `scoped_sync`, network entities, their state bags and everything about them reach only the players in
//! scope (docs/sixm/scoped-sync.md). Over the encoded wire, mostly at 20% loss with reordering.

use super::*;
use revived_net::netview::NetView;
use revived_net::proto::{net_kind, BagId, EntityRef, NetId, PlayerOrder, Value};
use revived_net::statebag::StateView;
use std::sync::{Arc, Mutex};

const CAR: u8 = net_kind::VEHICLE;

fn scoped() -> Config {
    Config::parse("scoped_sync = true\nstream_radius = 500\nstream_hysteresis = 50").unwrap()
}

/// A player's game as far as network entities go: what it holds, and every value its change handlers saw.
struct Game {
    seen: usize,
    net: NetView,
    state: StateView,
    changes: Arc<Mutex<Vec<(NetId, i64)>>>,
}

impl Game {
    fn new() -> Self {
        let mut state = StateView::default();
        let changes = Arc::new(Mutex::new(Vec::new()));
        let c = changes.clone();
        state.add_change_handler(Some("n"), None, move |s| {
            if let (BagId::Entity(net), Some(Value::Int(n))) = (s.bag, &s.value) {
                c.lock().unwrap().push((net, *n));
            }
        });
        Game { seen: 0, net: NetView::default(), state, changes }
    }

    fn read(&mut self, c: &Client) {
        for e in &c.events[self.seen..] {
            match e {
                LinkEvent::Joined { player_id, .. } => {
                    self.net.clear();
                    self.state.clear();
                    self.state.me = Some(*player_id);
                }
                LinkEvent::Event(ev) => {
                    self.net.apply_event(ev);
                    self.state.apply_event(ev);
                }
                LinkEvent::Entities { server_time_us, writes } => writes.iter().for_each(|w| {
                    self.net.apply_write(*server_time_us, w);
                }),
                _ => {}
            }
        }
        self.seen = c.events.len();
    }

    fn n(&self, net: NetId) -> Option<i64> {
        match self.state.get(BagId::Entity(net), "n") {
            Some(Value::Int(n)) => Some(*n),
            _ => None,
        }
    }
}

fn game(c: &Client) -> Game {
    let mut g = Game::new();
    g.read(c);
    g
}

/// Everybody stands at `at[i]` along x.
fn stand(w: &mut World, at: &[f64], steps: usize) {
    for _ in 0..steps {
        w.step(|i, _| Some(PlayerState { pos: [at[i], 0.0, 0.0], ..Default::default() }));
    }
}

fn car_at(w: &mut World, x: f64, n: i64) -> NetId {
    let net = w.server.create_entity(CAR, 7, [x, 0.0, 0.0], w.now).unwrap();
    set(w, net, n);
    net
}

fn set(w: &mut World, net: NetId, n: i64) {
    w.server.set_state(0, BagId::Entity(net), "n", Some(Value::Int(n)), true).unwrap();
}

/// Every event client `c` got that names `net`.
fn about(c: &Client, net: NetId) -> usize {
    let hit = |r: &EntityRef| *r == EntityRef::Net(net);
    c.events
        .iter()
        .filter(|e| match e {
            LinkEvent::Entities { writes, .. } => writes.iter().any(|w| w.net == net),
            LinkEvent::Event(ev) => match ev {
                Event::NetSpawn { net: n, .. } | Event::NetOwner { net: n, .. } | Event::NetDelete { net: n } | Event::NetVehicle { net: n, .. } => *n == net,
                Event::StateSet { bag, .. } => *bag == BagId::Entity(net),
                Event::Scenario { ped, .. } | Event::Anim { ped, .. } => hit(ped),
                Event::Attach { entity, to, .. } => hit(entity) || hit(to),
                Event::Detach { entity, .. } => hit(entity),
                _ => false,
            },
            _ => false,
        })
        .count()
}

#[test]
fn only_players_in_scope_hear_of_an_entity() {
    let mut w = World::new(scoped());
    let (near, far) = (w.add(cfg("near", "")), w.add(cfg("far", "")));
    let at = [0.0, 2000.0];
    stand(&mut w, &at, 10);
    let car = car_at(&mut w, 10.0, 1);
    let ped = w.server.create_entity(net_kind::PED, 8, [12.0, 0.0, 0.0], w.now).unwrap();
    stand(&mut w, &at, 10);
    let near_id = id_of(&w.clients[near]);
    assert_eq!(w.server.net.get(car).unwrap().owner, near_id);
    for k in 0..40 {
        set(&mut w, car, k);
        w.server.move_entity_in(0, car, Some([10.0 + k as f64, 0.0, 0.0]), None, w.now);
        w.server.set_vehicle_in(0, car, revived_server::netid::VehicleInfo { class: 1 + (k % 2) as u8, ext: Default::default(), engine: NetId::NONE });
        stand(&mut w, &at, 1);
    }
    w.server.set_entity_owner(car, 0);
    stand(&mut w, &at, 30);
    assert!(about(&w.clients[near], car) > 40);
    assert_eq!(game(&w.clients[near]).n(car), Some(39));
    assert_eq!(w.server.net.get(car).unwrap().owner, near_id, "an entity nobody has goes to a player in scope");
    assert!(w.server.delete_entity(car, w.now) && w.server.delete_entity(ped, w.now));
    stand(&mut w, &at, 10);
    assert_eq!((about(&w.clients[far], car), about(&w.clients[far], ped)), (0, 0));
    assert!(game(&w.clients[near]).net.is_empty());
}

#[test]
fn without_scoped_sync_everyone_hears_of_every_entity() {
    let mut w = World::new(Config::default());
    let far = w.add(cfg("far", ""));
    stand(&mut w, &[9000.0], 10);
    let car = car_at(&mut w, 0.0, 3);
    stand(&mut w, &[9000.0], 10);
    assert_eq!(game(&w.clients[far]).n(car), Some(3));
}

#[test]
fn entering_scope_brings_what_is_true_now_and_leaving_clears_it() {
    let mut w = World::new(scoped());
    let (near, far) = (w.add(cfg("near", "")), w.add(cfg("far", "")));
    stand(&mut w, &[0.0, 0.0], 10);
    let car = car_at(&mut w, 10.0, 1);
    w.server.set_state(0, BagId::Entity(car), "gone", Some(Value::Bool(true)), true).unwrap();
    w.server.set_state(0, BagId::Entity(car), "secret", Some(Value::Bool(true)), false).unwrap();
    stand(&mut w, &[0.0, 0.0], 10);
    let mut g = Game::new();
    g.read(&w.clients[far]);
    assert_eq!(g.n(car), Some(1));
    // Within the hysteresis nothing changes; past it the entity and its bag go.
    stand(&mut w, &[0.0, 540.0], 20);
    g.read(&w.clients[far]);
    assert!(g.net.get(car).is_some());
    stand(&mut w, &[0.0, 600.0], 20);
    g.read(&w.clients[far]);
    assert!(g.net.is_empty() && g.state.keys(BagId::Entity(car)).is_empty());
    // Meanwhile it changes many times, moves and turns.
    let before = w.clients[far].events.len();
    for n in 2..50 {
        set(&mut w, car, n);
        stand(&mut w, &[0.0, 600.0], 1);
    }
    w.server.set_state(0, BagId::Entity(car), "gone", None, true).unwrap();
    w.server.move_entity_in(0, car, Some([30.0, 0.0, 0.0]), Some(90.0), w.now);
    stand(&mut w, &[0.0, 600.0], 30);
    assert!(!w.clients[far].events[before..].iter().any(|e| matches!(e, LinkEvent::Entities { .. } | LinkEvent::Event(Event::StateSet { .. }))));
    stand(&mut w, &[0.0, 540.0], 20);
    g.read(&w.clients[far]);
    assert!(g.net.is_empty(), "it comes back at the radius, not at the outer edge");
    g.changes.lock().unwrap().clear();
    stand(&mut w, &[0.0, 400.0], 60);
    g.read(&w.clients[far]);
    assert_eq!(*g.changes.lock().unwrap(), [(car, 49)], "handlers hear today's value once, and none of the old ones");
    assert_eq!(g.state.keys(BagId::Entity(car)).len(), 1);
    let e = g.net.get(car).unwrap();
    assert_eq!(e.pos, [30.0, 0.0, 0.0]);
    assert!((revived_server::netid::quat_yaw(e.last.unwrap().1.rot).to_degrees() - 90.0).abs() < 0.1, "with its heading");
    let _ = near;
}

/// Cars along a road change, move, appear and go while players drive up and down it, over a bad link.
fn road(config: Config, loss: f64, late: bool) {
    let mut w = World::new(config);
    w.loss = loss;
    w.reorder = loss > 0.0;
    for name in ["a", "b", "c"] {
        w.add(cfg(name, ""));
    }
    let mut games: Vec<Game> = (0..3).map(|_| Game::new()).collect();
    let place = |i: usize, k: usize| -> f64 {
        let (span, speed) = (3000.0, [40.0, 25.0, 0.0, 10.0][i]);
        let x = (k as f64 * speed + i as f64 * 700.0) % (2.0 * span);
        if x > span { 2.0 * span - x } else { x }
    };
    let mut cars: Vec<NetId> = Vec::new();
    let mut n = 0;
    // What lies still is said again 16 at a time, once a second: at this loss a few rounds may miss one.
    let (steps, settle) = (900, 400);
    for k in 0..steps + settle {
        if k < steps {
            if k % 12 == 0 && cars.len() < 40 {
                n += 1;
                cars.push(car_at(&mut w, (k * 37 % 3000) as f64, n));
            }
            if k % 90 == 89 {
                let gone = cars.remove(k % cars.len());
                assert!(w.server.delete_entity(gone, w.now));
            }
            for j in 0..3 {
                n += 1;
                let net = cars[(k * 7 + j * 13) % cars.len()];
                set(&mut w, net, n);
                w.server.move_entity_in(0, net, Some([((k * 11 + j * 501) % 3000) as f64, 0.0, 0.0]), None, w.now);
            }
        }
        if late && k == steps / 2 {
            w.add(cfg("late", ""));
            games.push(Game::new());
        }
        let k = k.min(steps);
        w.step(|i, _| Some(PlayerState { pos: [place(i, k), 0.0, 0.0], ..Default::default() }));
        for (g, c) in games.iter_mut().zip(&w.clients) {
            g.read(c);
        }
    }
    let scoped = w.server.config().scoped_sync;
    let mut held = 0;
    for (i, g) in games.iter().enumerate() {
        let me = id_of(&w.clients[i]);
        for e in w.server.net.entities() {
            let d = (e.pos[0] - place(i, steps)).abs();
            let Some(v) = g.net.get(e.id) else {
                assert!(scoped && d > 500.0 && e.owner != me, "player {i} lacks an entity {d} m away");
                continue;
            };
            assert!(!scoped || d <= 550.0 || e.owner == me, "player {i} holds an entity {d} m away");
            held += 1;
            assert_eq!((v.owner, v.epoch, v.pos), (e.owner, e.epoch, e.pos), "player {i}, {:?}", e.id);
            let server: Vec<(&str, &Value)> = w.server.state.keys(BagId::Entity(e.id)).map(|(k, e)| (k, &e.value)).collect();
            assert_eq!(g.state.keys(BagId::Entity(e.id)), server, "player {i}");
        }
        assert!(g.net.entities().all(|e| w.server.net.get(e.id).is_some()), "nothing that is deleted stays");
        assert!(g.state.bags().all(|b| matches!(b, BagId::Entity(n) if g.net.get(n).is_some())));
        // Handlers never went back in time: each entity's values only rise.
        let mut last = std::collections::BTreeMap::new();
        for (net, n) in g.changes.lock().unwrap().iter() {
            assert!(last.insert(*net, *n).is_none_or(|old| old <= *n), "player {i} saw {n} after a newer value");
        }
    }
    assert!(held > 5, "{held}");
}

#[test]
fn views_converge_while_players_drive_through_scope_at_20_percent_loss() {
    road(scoped(), 0.2, false);
}

#[test]
fn a_late_joiner_converges_during_live_changes_scoped() {
    road(scoped(), 0.2, true);
}

#[test]
fn a_late_joiner_converges_during_live_changes_unscoped() {
    road(Config::default(), 0.2, true);
}

#[test]
fn a_late_joiner_gets_only_what_is_near_it() {
    let mut w = World::new(scoped());
    w.add(cfg("host", ""));
    stand(&mut w, &[0.0], 10);
    let (here, there) = (car_at(&mut w, 10.0, 1), car_at(&mut w, 3000.0, 2));
    assert_eq!(w.server.net.get(there).unwrap().owner, 0, "nobody is near it");
    let late = w.add(cfg("late", ""));
    stand(&mut w, &[0.0, 3000.0], 30);
    assert_eq!(about(&w.clients[late], here), 0);
    let g = game(&w.clients[late]);
    assert_eq!(g.n(there), Some(2));
    assert_eq!(g.net.get(there).unwrap().owner, id_of(&w.clients[late]));
    assert_eq!(about(&w.clients[0], there), 0);
    // It leaves: what it had stays in the world, and nobody far away gets it.
    let (bye, a) = (w.clients[late].link.bye(), w.clients[late].addr);
    w.put(None, a, bye);
    stand(&mut w, &[0.0, 3000.0], 1);
    w.clients[late].cut = true;
    stand(&mut w, &[0.0, 3000.0], 30);
    assert_eq!(w.server.net.get(there).unwrap().owner, 0);
    assert_eq!(about(&w.clients[0], there), 0);
}

#[test]
fn an_owner_who_drives_off_hands_over_or_lets_go() {
    let mut w = World::new(scoped());
    let (a, b) = (w.add(cfg("a", "")), w.add(cfg("b", "")));
    stand(&mut w, &[0.0, 420.0], 10);
    let car = car_at(&mut w, 0.0, 1);
    stand(&mut w, &[0.0, 420.0], 10);
    assert_eq!(w.server.net.get(car).unwrap().owner, id_of(&w.clients[a]));
    stand(&mut w, &[-900.0, 420.0], 60);
    assert_eq!(w.server.net.get(car).unwrap().owner, id_of(&w.clients[b]), "the one still in scope has it");
    assert!(game(&w.clients[a]).net.is_empty());
    stand(&mut w, &[-900.0, 1500.0], 60);
    assert_eq!(w.server.net.get(car).unwrap().owner, 0);
    assert!(game(&w.clients[b]).net.is_empty());
    stand(&mut w, &[0.0, 1500.0], 60);
    assert_eq!(game(&w.clients[a]).net.get(car).unwrap().owner, id_of(&w.clients[a]));
}

#[test]
fn trains_attachments_and_scenarios_come_back_with_their_entities() {
    let mut w = World::new(scoped());
    let v = w.add(cfg("viewer", ""));
    stand(&mut w, &[5000.0], 10);
    let (engine, carriage) = (car_at(&mut w, 0.0, 1), car_at(&mut w, 480.0, 2));
    let info = |engine| revived_server::netid::VehicleInfo { class: revived_net::proto::veh_class::TRAIN, ext: Default::default(), engine };
    assert!(w.server.set_vehicle_in(0, engine, info(NetId::NONE)) && w.server.set_vehicle_in(0, carriage, info(engine)));
    let ped = w.server.create_entity(net_kind::PED, 8, [480.0, 0.0, 0.0], w.now).unwrap();
    let on = |entity, to| Event::Attach { id: 0, entity: EntityRef::Net(entity), to: EntityRef::Net(to), bone: 0, offset: [0.0; 3], rot: [0.0; 3], flags: 0 };
    assert!(w.server.script_anim(0, on(ped, engine), w.now));
    assert!(w.server.script_anim(0, Event::Scenario { id: 0, ped: EntityRef::Net(ped), name: "SMOKE".into(), pos: [480.0, 0.0, 0.0], heading: 0.0, flags: 0 }, w.now));
    let attached = |c: &Client, from: usize| c.events[from..].iter().filter(|e| matches!(e, LinkEvent::Event(Event::Attach { .. }))).count();
    let scenario = |c: &Client, from: usize| c.events[from..].iter().filter(|e| matches!(e, LinkEvent::Event(Event::Scenario { .. }))).count();
    // The carriage and the ped are in scope, the engine isn't.
    stand(&mut w, &[900.0], 40);
    let g = game(&w.clients[v]);
    assert_eq!(g.net.get(carriage).unwrap().vehicle.unwrap().2, NetId::NONE);
    assert!(g.net.get(engine).is_none());
    assert_eq!((attached(&w.clients[v], 0), scenario(&w.clients[v], 0)), (0, 1));
    // Its owner reports the carriage's lights without the engine it doesn't know of: the train holds together.
    let (epoch, ext) = (g.net.get(carriage).unwrap().epoch, revived_net::proto::VehicleExt { carriage: 1, ..Default::default() });
    w.clients[v].link.send_event(Event::NetVehicle { net: carriage, epoch, class: revived_net::proto::veh_class::TRAIN, ext, engine: NetId::NONE });
    stand(&mut w, &[900.0], 10);
    let told = w.server.net.get(carriage).unwrap().vehicle.unwrap();
    assert_eq!((told.ext, told.engine), (ext, engine));
    stand(&mut w, &[400.0], 40);
    assert_eq!(game(&w.clients[v]).net.train(engine), [carriage]);
    assert_eq!(attached(&w.clients[v], 0), 1);
    // And again after the engine went and came.
    stand(&mut w, &[900.0], 40);
    let from = w.clients[v].events.len();
    stand(&mut w, &[400.0], 40);
    assert_eq!(game(&w.clients[v]).net.train(engine), [carriage]);
    assert_eq!(attached(&w.clients[v], from), 1);
}

#[test]
fn a_warp_brings_the_vehicle_first() {
    let mut w = World::new(scoped());
    let v = w.add(cfg("viewer", ""));
    stand(&mut w, &[0.0], 10);
    let car = car_at(&mut w, 4000.0, 1);
    stand(&mut w, &[0.0], 10);
    assert_eq!(about(&w.clients[v], car), 0);
    assert!(w.server.order_player(id_of(&w.clients[v]), PlayerOrder::Warp { net: car, seat: 0 }, "test", w.now));
    stand(&mut w, &[0.0], 10);
    let at = |f: &dyn Fn(&Event) -> bool| w.clients[v].events.iter().position(|e| matches!(e, LinkEvent::Event(ev) if f(ev)));
    let spawn = at(&|e| matches!(e, Event::NetSpawn { net, .. } if *net == car)).expect("spawned");
    let warp = at(&|e| matches!(e, Event::PlayerOrder { order: PlayerOrder::Warp { .. }, .. })).expect("ordered");
    assert!(spawn < warp);
}

#[test]
fn a_restarted_game_and_a_bucket_move_start_over() {
    let mut w = World::new(scoped());
    let (a, b) = (w.add(cfg("a", "")), w.add(cfg("b", "")));
    w.loss = 0.2;
    w.reorder = true;
    let at = [0.0, 100.0];
    stand(&mut w, &at, 30);
    let car = car_at(&mut w, 10.0, 1);
    let far = car_at(&mut w, 3000.0, 1);
    stand(&mut w, &at, 60);
    w.clients[a].link = ClientLink::new(cfg("a", ""));
    w.clients[a].events.clear();
    stand(&mut w, &at, 80);
    set(&mut w, car, 2);
    stand(&mut w, &at, 60);
    assert_eq!(game(&w.clients[a]).n(car), Some(2));
    let id = id_of(&w.clients[a]);
    assert!(w.server.set_player_bucket(id, 3, w.now));
    let other = w.server.create_entity_in(3, CAR, 9, [20.0, 0.0, 0.0], 0.0, w.now).unwrap();
    set(&mut w, car, 3);
    stand(&mut w, &at, 60);
    let g = game(&w.clients[a]);
    assert_eq!(g.net.entities().map(|e| (e.id, e.model)).collect::<Vec<_>>(), [(other, 9)]);
    assert!(g.state.bags().next().is_none());
    assert!(w.server.set_player_bucket(id, 0, w.now));
    stand(&mut w, &at, 80);
    let g = game(&w.clients[a]);
    assert_eq!(g.net.entities().map(|e| (e.id, e.model)).collect::<Vec<_>>(), [(car, 7)]);
    assert_eq!(g.n(car), Some(3));
    assert_eq!(about(&w.clients[a], far) + about(&w.clients[b], far), 0);
}

/// A player arrives among hundreds of cars with state: the last to come have their heading too, however long that takes.
#[test]
fn many_entities_at_once_all_come_with_their_heading() {
    let mut w = World::new(scoped());
    let p = w.add(cfg("p", ""));
    stand(&mut w, &[9000.0], 10);
    let cars: Vec<NetId> = (0..400)
        .map(|k| {
            let net = w.server.create_entity(CAR, 7, [k as f64, 0.0, 0.0], w.now).unwrap();
            w.server.move_entity_in(0, net, None, Some(90.0), w.now);
            for key in ["a", "b", "c", "d", "e", "f"] {
                w.server.set_state(0, BagId::Entity(net), key, Some(Value::Int(k)), true).unwrap();
            }
            net
        })
        .collect();
    stand(&mut w, &[9000.0], 60);
    assert_eq!(game(&w.clients[p]).net.len(), 0);
    let (mut g, mut came) = (game(&w.clients[p]), std::collections::BTreeMap::new());
    for k in 0..1500 {
        stand(&mut w, &[0.0], 1);
        g.read(&w.clients[p]);
        for e in g.net.entities() {
            let since = *came.entry(e.id).or_insert(k);
            // A game waits 3 s for a new entity's place, then says itself where it is.
            assert!(k - since < 50 || e.last.is_some(), "no heading for {:?} after {} steps", e.id, k - since);
        }
    }
    assert_eq!(came.len(), cars.len());
    for net in cars {
        let e = g.net.get(net).unwrap();
        assert!((revived_server::netid::quat_yaw(e.last.unwrap().1.rot).to_degrees() - 90.0).abs() < 0.1);
    }
}

/// An animation that starts while the ped's spawn still waits comes after the spawn.
#[test]
fn an_animation_never_overtakes_its_entity() {
    let mut w = World::new(scoped());
    let p = w.add(cfg("p", ""));
    stand(&mut w, &[9000.0], 10);
    for k in 0..200 {
        car_at(&mut w, k as f64, k);
    }
    let ped = w.server.create_entity(net_kind::PED, 8, [300.0, 0.0, 0.0], w.now).unwrap();
    stand(&mut w, &[9000.0], 10);
    let before = w.clients[p].events.len();
    let mut played = false;
    for _ in 0..300 {
        stand(&mut w, &[0.0], 1);
        if !played && w.server.net.get(ped).unwrap().owner != 0 {
            played = w.server.script_anim(0, Event::Scenario { id: 0, ped: EntityRef::Net(ped), name: "SIT".into(), pos: [0.0; 3], heading: 0.0, flags: 0 }, w.now);
            assert!(played);
        }
    }
    let at = |f: &dyn Fn(&Event) -> bool| w.clients[p].events[before..].iter().position(|e| matches!(e, LinkEvent::Event(ev) if f(ev)));
    let spawn = at(&|e| matches!(e, Event::NetSpawn { net, .. } if *net == ped)).unwrap();
    let anim = at(&|e| matches!(e, Event::Scenario { .. })).expect("it comes");
    assert!(spawn < anim, "{spawn} {anim}");
}

/// The game restarts while a script sends its player to a far car: the car comes again before the order.
#[test]
fn a_warp_that_outlives_the_game_brings_its_vehicle_again() {
    let mut w = World::new(scoped());
    let p = w.add(cfg("p", ""));
    stand(&mut w, &[9000.0], 10);
    let car = car_at(&mut w, 0.0, 1);
    let id = id_of(&w.clients[p]);
    assert!(w.server.order_player(id, PlayerOrder::Warp { net: car, seat: -1 }, "r", w.now));
    w.clients[p].link = ClientLink::new(cfg("p", ""));
    w.clients[p].events.clear();
    stand(&mut w, &[9000.0], 40);
    let events = &w.clients[p].events;
    let order = events.iter().rposition(|e| matches!(e, LinkEvent::Event(Event::PlayerOrder { order: PlayerOrder::Warp { .. }, .. }))).expect("the order");
    let spawn = events.iter().rposition(|e| matches!(e, LinkEvent::Event(Event::NetSpawn { net, .. }) if *net == car)).expect("the car");
    assert!(spawn < order);
    assert!(game(&w.clients[p]).net.get(car).is_some());
}
