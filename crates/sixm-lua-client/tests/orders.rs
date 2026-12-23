//! SixM v0.4 (protocol 31): the server's orders against the mock game: one after the other, done only once the game
//! shows them, and refused with a reason when it can't.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::order::refuse;
use revived_net::proto::{flags, Event, NetId, PlayerOrder, PlayerState};
use revived_net::{CloseReason, LinkEvent};
use sixm_lua_client::{ClientScripts, EntityKind, Feature, Limits, MockHost, LOCAL_PED};

const COP: u32 = 0xC09;
const FAR: [f64; 3] = [900.0, 0.0, 20.0];

struct Game {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    now: u64,
    rev: u16,
    refused: Vec<(u16, u8, String)>,
}

impl Game {
    fn new(set: impl FnOnce(&mut MockHost)) -> Self {
        let mut m = MockHost { player: Some(PlayerState { health: 200, ..Default::default() }), ..Default::default() };
        m.models.insert(u64::from(COP), EntityKind::Ped);
        set(&mut m);
        let host = Rc::new(RefCell::new(m));
        let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        c.on_link_event(&LinkEvent::Joined { player_id: 1, players: vec![] });
        Game { c, host, now: 0, rev: 0, refused: vec![] }
    }

    fn order(&mut self, order: PlayerOrder) -> u16 {
        self.rev += 1;
        self.c.on_link_event(&LinkEvent::Event(Event::PlayerOrder { rev: self.rev, order }));
        self.rev
    }

    fn frame(&mut self) {
        self.now += 50;
        for ev in self.c.tick(self.now) {
            if let Event::PlayerOrderRefused { rev, why, text } = ev {
                self.refused.push((rev, why, text));
            }
        }
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 50 {
            self.frame();
        }
    }

    fn done(&self) -> u16 {
        self.c.orders_done()
    }

    fn pos(&self) -> [f64; 3] {
        self.host.borrow().player.unwrap().pos
    }
}

#[test]
fn a_teleport_is_done_only_once_the_player_is_there() {
    let mut g = Game::new(|m| m.travel_frames = 30);
    let there = g.order(PlayerOrder::Coords { pos: FAR });
    let turn = g.order(PlayerOrder::Heading { degrees: 90.0 });
    while g.pos() != FAR {
        assert_eq!(g.done(), 0);
        assert_eq!(g.host.borrow().player.unwrap().heading, 0.0, "in order");
        g.frame();
    }
    g.run(200);
    assert_eq!((g.done(), there), (turn, turn - 1));
    assert_eq!(g.host.borrow().teleports.len(), 1);
}

#[test]
fn a_place_that_never_loads_is_refused() {
    let mut g = Game::new(|m| (m.travel_frames, m.nowhere) = (100, true));
    let a = g.order(PlayerOrder::Coords { pos: FAR });
    let b = g.order(PlayerOrder::Freeze { on: true });
    g.run(8_000);
    assert_eq!((g.done(), g.pos()), (b, [0.0; 3]));
    assert_eq!((g.refused.len(), g.refused[0].0, g.refused[0].1), (1, a, refuse::FAILED));
    assert!(g.host.borrow().frozen.contains(&LOCAL_PED), "the next one still happens");
}

#[test]
fn a_newer_teleport_takes_over() {
    let mut g = Game::new(|m| m.travel_frames = 40);
    g.order(PlayerOrder::Coords { pos: FAR });
    g.run(500);
    let last = g.order(PlayerOrder::Coords { pos: [5.0, 5.0, 5.0] });
    g.run(4_000);
    assert_eq!((g.done(), g.pos(), g.refused.len()), (last, [5.0; 3], 0));
}

#[test]
fn a_game_without_a_function_says_so() {
    for (feature, order) in [
        (Feature::Entities, PlayerOrder::Coords { pos: FAR }),
        (Feature::Freeze, PlayerOrder::Freeze { on: true }),
        (Feature::Velocity, PlayerOrder::Velocity { vel: [1.0; 3] }),
        (Feature::PlayerModel, PlayerOrder::Model { model: COP }),
        (Feature::NetVehicles, PlayerOrder::Warp { net: NetId { index: 1, gen: 1 }, seat: 0 }),
        (Feature::EnterVehicle, PlayerOrder::Warp { net: NetId { index: 1, gen: 1 }, seat: 0 }),
        (Feature::PlayerControl, PlayerOrder::Control { on: false, flags: 0 }),
        (Feature::LeaveVehicle, PlayerOrder::Leave { flags: 0 }),
    ] {
        // A long reason with a wide character where it is cut.
        let why = format!("{}é tail", "x".repeat(119));
        let mut g = Game::new(|m| {
            m.off.insert(feature, why.clone());
            m.net_entities.insert(NetId { index: 1, gen: 1 }, 7);
            m.player.as_mut().unwrap().set_vehicle(Some(Default::default()));
        });
        if feature == Feature::PlayerModel {
            g.host.borrow_mut().player.as_mut().unwrap().set_vehicle(None);
        }
        let rev = g.order(order);
        g.run(100);
        assert_eq!(g.refused, [(rev, refuse::OFF, "x".repeat(119))], "{feature:?}");
        assert_eq!(g.done(), rev);
    }
}

#[test]
fn a_warp_waits_for_its_vehicle_but_not_for_ever() {
    let mut g = Game::new(|_| {});
    let warp = PlayerOrder::Warp { net: NetId { index: 1, gen: 1 }, seat: 0 };
    let a = g.order(warp);
    g.run(9_000);
    assert_eq!(g.done(), 0);
    g.run(2_000);
    assert_eq!((g.done(), g.refused[0].1), (a, refuse::NOT_NOW));
    // The player leaves the routing bucket meanwhile.
    g.order(warp);
    g.run(1_000);
    let b = g.order(PlayerOrder::ForgetWarps);
    g.run(50);
    assert_eq!((g.done(), g.refused.len()), (b, 1));
}

#[test]
fn a_loading_or_dead_player_is_waited_for() {
    let mut g = Game::new(|m| m.player = None);
    let a = g.order(PlayerOrder::Freeze { on: true });
    g.run(30_000);
    assert_eq!((g.done(), g.refused.len()), (0, 0));
    g.host.borrow_mut().player = Some(PlayerState { health: 200, ..Default::default() });
    g.run(100);
    assert_eq!(g.done(), a);
    g.host.borrow_mut().player.as_mut().unwrap().set(flags::DEAD, true);
    g.order(PlayerOrder::Leave { flags: 0 });
    let c = g.order(PlayerOrder::Model { model: COP });
    g.run(5_000);
    assert_eq!((g.done(), g.refused.len(), g.refused[0].1), (c - 1, 1, refuse::NOT_NOW));
    g.host.borrow_mut().player.as_mut().unwrap().set(flags::DEAD, false);
    g.run(200);
    assert_eq!((g.done(), g.host.borrow().player.unwrap().model), (c, COP));
}

#[test]
fn a_model_change_needs_the_player_on_foot() {
    let mut g = Game::new(|m| m.player.as_mut().unwrap().set_vehicle(Some(Default::default())));
    g.order(PlayerOrder::Model { model: COP });
    g.run(100);
    assert_eq!(g.refused[0].1, refuse::NOT_NOW);
}

#[test]
fn nothing_outlives_the_session_and_no_order_comes_before_one() {
    let mut g = Game::new(|m| m.player.as_mut().unwrap().model = 5);
    g.order(PlayerOrder::Freeze { on: true });
    g.order(PlayerOrder::Control { on: false, flags: 0 });
    g.order(PlayerOrder::Model { model: COP });
    g.run(200);
    g.c.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
    g.order(PlayerOrder::Coords { pos: FAR });
    g.run(200);
    let h = g.host.borrow();
    assert!(h.frozen.is_empty() && !h.no_control && h.teleports.is_empty());
    assert_eq!((h.player.unwrap().model, g.done()), (5, 0));
}

#[test]
fn what_the_session_did_comes_off_even_if_the_game_cannot_at_once() {
    let mut g = Game::new(|_| {});
    g.order(PlayerOrder::Freeze { on: true });
    g.run(100);
    assert_eq!(g.done(), 1);
    let me = g.host.borrow_mut().player.take();
    g.c.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
    g.run(500);
    g.c.on_link_event(&LinkEvent::Joined { player_id: 1, players: vec![] });
    g.rev = 0;
    g.host.borrow_mut().player = me;
    g.run(100);
    assert!(g.host.borrow().frozen.is_empty());
}
