//! SixM v0.4 (protocol 31): what server scripts have players' own games do, from the script to the (mock) game and
//! back, over the encoded wire at 20% loss with reordering: every order happens once and in order, no report from
//! before a teleport pulls the player back, and the cheat checks let exactly that jump through. One machine, no GTA VI:
//! not verified play.

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::{flags, net_kind, NetId, PlayerOrder, VehicleState};
use revived_server::orders::STUCK_US;
use revived_server::weapons::WeaponChange;
use sixm_lua_client::{ClientScripts, EntityInfo, EntityKind, Feature, Limits, MockHost, LOCAL_PED};

const JAIL: [f64; 3] = [3000.0, -2000.0, 30.0];
const GARAGE: [f64; 3] = [-900.0, 4000.0, 12.0];
const CAR: u32 = 0xCA5;
const COP: u32 = 0xC09;

struct Game {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    read: usize,
}

impl Game {
    fn new() -> Self {
        let mut m = MockHost { player: Some(PlayerState { health: 200, ..Default::default() }), travel_frames: 12, lag: 2, ..Default::default() };
        m.models.insert(u64::from(COP), EntityKind::Ped);
        m.models.insert(u64::from(CAR), EntityKind::Vehicle);
        let host = Rc::new(RefCell::new(m));
        Game { c: ClientScripts::new(Limits::default(), Box::new(host.clone()), None), host, read: 0 }
    }

    fn player(&self) -> PlayerState {
        self.host.borrow().player.unwrap()
    }

    fn set(&self, f: impl FnOnce(&mut PlayerState)) {
        f(self.host.borrow_mut().player.as_mut().unwrap());
    }

    fn off(&self, f: Feature) {
        self.host.borrow_mut().off.insert(f, "it isn't in this game".into());
    }

    /// The game now shows the server's vehicle, as another of the player's games would.
    fn shows(&self, net: NetId, pos: [f64; 3]) {
        let mut h = self.host.borrow_mut();
        let e = 0x900 + i64::from(net.index);
        h.entities.insert(e, EntityInfo { kind: EntityKind::Vehicle, model: u64::from(CAR), pos, heading: 0.0, health: 1000, max_health: 1000, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 });
        h.net_entities.insert(net, e);
    }
}

struct Field {
    w: World,
    games: Vec<Game>,
    /// Every place the server had for player 0, one after the other.
    places: Vec<[f64; 3]>,
    log: Vec<String>,
}

impl Field {
    fn new(n: usize) -> Self {
        let mut w = World::new(Config { respawn_delay_ms: 500, ..Config::default() });
        w.loss = 0.2;
        w.reorder = true;
        for i in 0..n {
            w.add(cfg(&format!("P{i}"), ""));
        }
        let mut f = Field { w, games: (0..n).map(|_| Game::new()).collect(), places: vec![], log: vec![] };
        f.run(100);
        f
    }

    fn id(&self, ci: usize) -> u8 {
        id_of(&self.w.clients[ci])
    }

    fn step(&mut self) {
        let now = self.w.now / 1000;
        for (g, c) in self.games.iter_mut().zip(&mut self.w.clients) {
            for e in &c.events[g.read..] {
                g.c.on_link_event(e);
            }
            g.read = c.events.len();
            for ev in g.c.tick(now) {
                c.link.send_event(ev);
            }
            if let Some(v) = g.c.vitals() {
                c.link.health_applied(v.rev);
            }
            c.link.orders_done(g.c.orders_done());
        }
        let states: Vec<PlayerState> = self
            .games
            .iter()
            .map(|g| {
                let mut s = g.player();
                if let Some(v) = g.c.vitals() {
                    v.fill(&mut s);
                }
                s
            })
            .collect();
        self.w.step(|ci, _| Some(states[ci]));
        if let Some(id) = self.w.clients.first().and_then(|c| c.link.player_id()) {
            if let Some(at) = self.w.server.player_place(id).and_then(|p| p.1) {
                if self.places.last() != Some(&at) {
                    self.places.push(at);
                }
            }
        }
        self.log.extend(std::mem::take(&mut self.w.server.log).into_iter().filter_map(|l| match l {
            revived_server::LogLine::Order { text } => Some(text),
            _ => None,
        }));
    }

    fn run(&mut self, steps: usize) {
        for _ in 0..steps {
            self.step();
        }
    }

    fn order(&mut self, ci: usize, order: PlayerOrder) {
        let id = self.id(ci);
        assert!(self.w.server.order_player(id, order, "jail", self.w.now), "{order:?}");
    }

    fn at(&self, ci: usize) -> [f64; 3] {
        self.w.server.player_place(self.id(ci)).unwrap().1.unwrap()
    }

    fn waiting(&self, ci: usize) -> usize {
        self.w.server.orders_waiting(self.id(ci))
    }

    fn cheats(&mut self) -> Vec<String> {
        self.w.server.take_cheats().into_iter().map(|c| c.detail).collect()
    }

    fn car(&mut self, bucket: u8, pos: [f64; 3]) -> NetId {
        self.w.server.create_entity_in(bucket, net_kind::VEHICLE, CAR, pos, 0.0, self.w.now).unwrap()
    }
}

#[test]
fn a_teleport_holds_against_late_reports_and_is_no_cheat() {
    let mut f = Field::new(2);
    f.places.clear();
    f.order(0, PlayerOrder::Coords { pos: JAIL });
    f.order(0, PlayerOrder::Heading { degrees: 90.0 });
    f.order(0, PlayerOrder::Freeze { on: true });
    assert_eq!(f.at(0), JAIL, "for scripts at once");
    f.run(120);
    assert_eq!(f.places, [JAIL], "never back at the old place");
    let g = f.games[0].player();
    assert_eq!((g.pos, g.heading.to_degrees().round()), (JAIL, 90.0));
    assert!(f.games[0].host.borrow().frozen.contains(&LOCAL_PED));
    assert_eq!(f.games[0].host.borrow().teleports, [JAIL], "once");
    assert!(f.games[1].host.borrow().teleports.is_empty(), "only that player's game");
    assert_eq!((f.waiting(0), f.cheats()), (0, vec![]));
    assert!(f.log.is_empty(), "{:?}", f.log);
    // The same jump by itself is still one.
    f.games[0].set(|p| p.pos = GARAGE);
    f.run(40);
    assert_eq!(f.at(0), GARAGE);
    assert_eq!(f.cheats().len(), 1);
}

#[test]
fn a_game_that_goes_somewhere_else_instead_is_caught() {
    let mut f = Field::new(1);
    f.games[0].off(Feature::Entities);
    f.order(0, PlayerOrder::Coords { pos: JAIL });
    f.games[0].set(|p| p.pos = GARAGE);
    f.run(60);
    assert_eq!(f.cheats().len(), 1);
    assert_eq!(f.at(0), GARAGE);
    assert_eq!(f.log, ["[jail] SetEntityCoords for player #1 (P0) did nothing: it isn't in this game"]);
}

#[test]
fn many_orders_at_once_end_with_the_last() {
    let mut f = Field::new(1);
    for i in 0..40 {
        f.order(0, PlayerOrder::Coords { pos: [f64::from(i) * 500.0, 0.0, 10.0] });
        f.order(0, PlayerOrder::Heading { degrees: i as f32 });
        f.order(0, PlayerOrder::Freeze { on: i % 2 == 0 });
        f.order(0, PlayerOrder::Control { on: i % 2 == 0, flags: 0 });
        if i % 4 == 0 {
            f.step();
        }
    }
    f.run(200);
    let h = f.games[0].host.borrow();
    assert_eq!((h.player.unwrap().pos, h.frozen.is_empty(), h.no_control), ([19500.0, 0.0, 10.0], true, true));
    drop(h);
    assert_eq!((f.waiting(0), f.cheats()), (0, vec![]));
}

#[test]
fn a_velocity_may_be_fast_for_a_while_only() {
    let mut f = Field::new(1);
    f.order(0, PlayerOrder::Velocity { vel: [200.0, 0.0, 50.0] });
    f.run(40);
    assert_eq!(f.games[0].host.borrow().velocity, Some([200.0, 0.0, 50.0]));
    let fly = |f: &mut Field, steps| {
        for _ in 0..steps {
            let dt = {
                let before = f.w.now;
                f.step();
                (f.w.now - before) as f64 / 1e6
            };
            f.games[0].set(|p| p.pos[0] += 190.0 * dt);
        }
    };
    let steps_per_s = {
        let t = f.w.now;
        f.step();
        (1_000_000 / (f.w.now - t)) as usize
    };
    fly(&mut f, 4 * steps_per_s);
    assert_eq!(f.cheats(), Vec::<String>::new());
    fly(&mut f, 12 * steps_per_s);
    assert!(!f.cheats().is_empty(), "not for ever");
}

#[test]
fn a_model_and_control() {
    let mut f = Field::new(1);
    f.order(0, PlayerOrder::Model { model: COP });
    f.order(0, PlayerOrder::Control { on: false, flags: 0 });
    f.run(60);
    assert_eq!(f.games[0].player().model, COP);
    assert!(f.games[0].host.borrow().no_control);
    assert_eq!(f.w.server.controlled(f.id(0)).unwrap().1.model, COP);
    // A model the game hasn't got: the old one stands, for scripts too.
    f.order(0, PlayerOrder::Model { model: 0xBAD });
    assert_eq!(f.w.server.controlled(f.id(0)).unwrap().1.model, 0xBAD);
    f.run(150);
    assert_eq!(f.w.server.controlled(f.id(0)).unwrap().1.model, COP);
    assert_eq!(f.log.len(), 1, "{:?}", f.log);
    assert!(f.log[0].contains("SetPlayerModel") && f.log[0].contains("not a ped model"), "{:?}", f.log);
}

#[test]
fn into_a_vehicle_and_out_again() {
    let mut f = Field::new(1);
    let net = f.car(0, GARAGE);
    f.places.clear();
    f.order(0, PlayerOrder::Warp { net, seat: -1 });
    f.run(20);
    f.games[0].shows(net, GARAGE); // it streams in while the order waits
    f.run(100);
    assert_eq!(f.places, [GARAGE]);
    let seat = |f: &Field| f.w.server.controlled(f.id(0)).unwrap().1;
    assert_eq!((seat(&f).seat, seat(&f).last_seat), (Some(net), Some(net)));
    assert_eq!(f.cheats(), Vec::<String>::new());
    f.order(0, PlayerOrder::Leave { flags: 0 });
    f.run(60);
    assert!(f.games[0].player().vehicle.is_none());
    assert_eq!((seat(&f).seat, seat(&f).last_seat), (None, Some(net)));
    // One that isn't there, or no vehicle.
    let (id, now) = (f.id(0), f.w.now);
    assert!(!f.w.server.order_player(id, PlayerOrder::Warp { net: NetId { index: 99, gen: 1 }, seat: 0 }, "jail", now));
    assert!(!f.w.server.order_player(200, PlayerOrder::Freeze { on: true }, "jail", now));
}

#[test]
fn a_player_who_drives_a_network_vehicle_is_found_in_it() {
    let mut f = Field::new(1);
    let far = f.car(0, [500.0, 0.0, 0.0]);
    let net = f.car(0, [6.0, 0.0, 0.0]);
    f.games[0].set(|p| p.set_vehicle(Some(VehicleState { model: CAR, pos: [1.0, 0.0, 0.0], ..Default::default() })));
    f.run(40);
    assert_eq!(f.w.server.controlled(f.id(0)).unwrap().1.seat, Some(net));
    assert_ne!(far, net);
    // A teleport takes the vehicle along, and the others see both there.
    f.order(0, PlayerOrder::Coords { pos: [100.0, 0.0, 0.0] });
    f.run(3);
    assert_eq!(f.at(0), [100.0, 0.0, 0.0]);
}

#[test]
fn an_order_during_a_death_waits_for_the_next_life() {
    let mut f = Field::new(1);
    f.w.server.change_weapons(f.id(0), WeaponChange::SetHealth { health: 100 });
    f.run(40);
    f.games[0].set(|p| {
        p.set(flags::DEAD, true);
        p.health = 0;
    });
    f.run(40);
    let lies = f.games[0].player().pos;
    f.order(0, PlayerOrder::Coords { pos: JAIL });
    f.order(0, PlayerOrder::Velocity { vel: [0.0, 0.0, 9.0] });
    f.run(80);
    assert_eq!(f.at(0), lies, "the dead stay where they are");
    assert!(f.games[0].host.borrow().teleports.is_empty());
    // The game's own death screen puts it at a hospital first.
    f.games[0].set(|p| {
        p.set(flags::DEAD, false);
        p.health = 200;
        p.pos = GARAGE;
    });
    f.run(150);
    assert_eq!((f.at(0), f.games[0].player().pos, f.waiting(0)), (JAIL, JAIL, 0));
    assert_eq!(f.cheats(), Vec::<String>::new());
}

#[test]
fn what_makes_no_sense_for_the_dead_is_refused() {
    let mut f = Field::new(1);
    f.games[0].set(|p| {
        p.set(flags::DEAD, true);
        p.health = 0;
    });
    f.run(40);
    f.order(0, PlayerOrder::Velocity { vel: [0.0, 0.0, 9.0] });
    f.order(0, PlayerOrder::Leave { flags: 0 });
    f.run(60);
    assert_eq!(f.log.len(), 2, "{:?}", f.log);
    assert!(f.log.iter().all(|l| l.ends_with("did nothing: the player is dead")), "{:?}", f.log);
    assert_eq!(f.waiting(0), 0);
}

#[test]
fn a_bucket_move_keeps_the_teleport_and_drops_the_warp() {
    let mut f = Field::new(2);
    let id = f.id(0);
    let old = f.car(0, GARAGE);
    f.order(0, PlayerOrder::Warp { net: old, seat: -1 });
    f.run(6); // on its way, or there and waiting for the vehicle
    f.order(0, PlayerOrder::Coords { pos: JAIL });
    f.order(0, PlayerOrder::Freeze { on: true });
    assert!(f.w.server.set_player_bucket(id, 5, f.w.now));
    // The new world's vehicle has the old one's network ID.
    let new = f.car(5, [JAIL[0] + 5.0, JAIL[1], JAIL[2]]);
    assert_eq!(new, old);
    f.places.clear();
    let left = |c: &Client| c.events.iter().any(|e| matches!(e, LinkEvent::Event(Event::NetDelete { net }) if *net == old));
    while !left(&f.w.clients[0]) {
        f.step();
    }
    f.run(200);
    assert!(f.games[0].c.network_entity(new).is_some(), "the game shows it");
    assert_eq!(f.places.iter().filter(|p| **p != JAIL).count(), 0, "{:?}", f.places);
    let g = &f.games[0];
    assert_eq!((g.player().pos, g.player().vehicle), (JAIL, None));
    assert!(g.host.borrow().frozen.contains(&LOCAL_PED));
    assert_eq!((f.waiting(0), f.cheats()), (0, vec![]));
    assert_eq!(f.w.server.controlled(id).unwrap().1.seat, None);
    // And a warp in the new world works.
    f.order(0, PlayerOrder::Freeze { on: false });
    f.order(0, PlayerOrder::Warp { net: new, seat: 0 });
    f.run(150);
    assert_eq!(f.w.server.controlled(id).unwrap().1.seat, Some(new));
}

#[test]
fn a_restarted_or_reconnected_game_is_told_again() {
    for restarted in [false, true] {
        let mut f = Field::new(1);
        let id = f.id(0);
        f.order(0, PlayerOrder::Model { model: COP });
        f.order(0, PlayerOrder::Control { on: false, flags: 0 });
        f.order(0, PlayerOrder::Freeze { on: true });
        f.run(80);
        // This one is still under way when the connection goes.
        f.games[0].host.borrow_mut().nowhere = true;
        f.order(0, PlayerOrder::Coords { pos: JAIL });
        f.w.clients[0].link = ClientLink::new(cfg("P0", ""));
        f.w.clients[0].events.clear();
        f.games[0].read = 0;
        if restarted {
            f.games[0] = Game::new();
        } else {
            f.games[0].c.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
            f.games[0].c.tick(f.w.now / 1000);
            let h = f.games[0].host.borrow();
            assert!(h.frozen.is_empty() && !h.no_control && h.player.unwrap().model == 0, "nothing outlives the session");
        }
        f.games[0].host.borrow_mut().nowhere = false;
        f.run(250);
        assert_eq!(f.id(0), id);
        let h = f.games[0].host.borrow();
        assert_eq!((h.player.unwrap().model, h.no_control, h.frozen.contains(&LOCAL_PED)), (COP, true, true), "restarted: {restarted}");
        assert_eq!(h.player.unwrap().pos, JAIL);
        drop(h);
        assert_eq!((f.at(0), f.waiting(0), f.cheats()), (JAIL, 0, vec![]));
    }
}

#[test]
fn functions_a_game_lacks_are_refused_once_and_remembered() {
    let mut f = Field::new(1);
    f.games[0].off(Feature::Freeze);
    f.games[0].off(Feature::NetVehicles);
    let net = f.car(0, GARAGE);
    let from = f.at(0);
    f.order(0, PlayerOrder::Freeze { on: true });
    f.order(0, PlayerOrder::Warp { net, seat: 0 });
    f.run(60);
    assert_eq!(f.log.len(), 2, "{:?}", f.log);
    assert!(!f.w.server.controlled(f.id(0)).unwrap().1.frozen);
    assert_eq!(f.at(0), from, "back where it is");
    for _ in 0..20 {
        f.order(0, PlayerOrder::Freeze { on: true });
        f.order(0, PlayerOrder::Warp { net, seat: 0 });
        assert_eq!((f.at(0), f.waiting(0)), (from, 0), "not even sent");
    }
    assert!(!f.w.server.controlled(f.id(0)).unwrap().1.frozen);
}

#[test]
fn a_silent_game_is_not_waited_for_for_ever() {
    let mut f = Field::new(1);
    // It never says that anything is done.
    f.order(0, PlayerOrder::Coords { pos: JAIL });
    let until = f.w.now + STUCK_US + 3_000_000;
    let mut walked = 0.0;
    while f.w.now < until {
        walked += 0.01;
        f.w.step(|_, _| {
            Some(PlayerState { pos: [walked, 0.0, 0.0], health: 200, ..Default::default() })
        });
    }
    assert!(f.at(0)[0] < 100.0, "its own word counts again: {:?}", f.at(0));
    let stuck = f.w.server.log.iter().filter(|l| matches!(l, revived_server::LogLine::Order { text } if text.contains("hasn't done it"))).count();
    assert_eq!(stuck, 1);
}

/// A changed game that says it is dead now and then can't stay at a teleport's target for the others and roam.
#[test]
fn claiming_to_be_dead_does_not_keep_the_hold() {
    // It never says that it took the server's health either, so the server doesn't take its word for its death.
    let mut f = Field::new(0);
    f.w.add(cfg("P0", ""));
    for _ in 0..60 {
        f.w.step(|_, _| Some(PlayerState { pos: [1.0, 0.0, 0.0], health: 200, ..Default::default() }));
    }
    f.order(0, PlayerOrder::Coords { pos: JAIL });
    let until = f.w.now + STUCK_US + 3_000_000;
    let mut n = 0u32;
    while f.w.now < until {
        n += 1;
        f.w.step(|_, _| {
            let mut s = PlayerState { pos: [1.0, 0.0, 0.0], health: 200, ..Default::default() };
            s.set(flags::DEAD, n % 100 == 50);
            Some(s)
        });
    }
    assert!(f.at(0)[0] < 100.0, "{:?}", f.at(0));
    // The jump it never made isn't kept for later.
    for _ in 0..60 {
        f.w.step(|_, _| Some(PlayerState { pos: JAIL, health: 200, ..Default::default() }));
    }
    assert_eq!(f.cheats().len(), 1, "{:?}", f.cheats());
}

#[test]
fn teleports_that_never_arrive_do_not_hold_for_ever() {
    let mut f = Field::new(1);
    f.games[0].host.borrow_mut().nowhere = true;
    f.games[0].host.borrow_mut().travel_frames = 1_000;
    let from = f.at(0);
    let until = f.w.now + 40_000_000;
    let mut n = 0u32;
    while f.w.now < until {
        if n % 50 == 0 {
            f.order(0, PlayerOrder::Coords { pos: JAIL });
        }
        n += 1;
        f.step();
    }
    assert_eq!(f.at(0), from);
    f.games[0].host.borrow_mut().nowhere = false;
    f.games[0].host.borrow_mut().travel_frames = 12;
    f.order(0, PlayerOrder::Coords { pos: JAIL });
    f.run(250);
    assert_eq!((f.at(0), f.cheats()), (JAIL, vec![]));
}

#[test]
fn a_refused_model_or_freeze_leaves_the_one_before() {
    let mut f = Field::new(1);
    f.order(0, PlayerOrder::Model { model: COP });
    f.order(0, PlayerOrder::Freeze { on: true });
    f.run(80);
    f.order(0, PlayerOrder::Model { model: 0xBAD });
    f.run(200);
    assert_eq!(f.log.len(), 1, "{:?}", f.log);
    // A new session still gets the first, and the freeze before the teleport that was under way.
    f.games[0].host.borrow_mut().nowhere = true;
    f.order(0, PlayerOrder::Coords { pos: JAIL });
    f.w.clients[0].link = ClientLink::new(cfg("P0", ""));
    f.w.clients[0].events.clear();
    f.games[0] = Game::new();
    f.games[0].host.borrow_mut().travel_frames = 60;
    while f.games[0].player().pos != JAIL {
        f.step();
        if f.games[0].player().pos == JAIL {
            assert!(f.games[0].host.borrow().frozen.contains(&LOCAL_PED), "held before it is moved");
        }
    }
    assert_eq!(f.games[0].player().model, COP);
}
