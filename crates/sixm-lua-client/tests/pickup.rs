//! SixM v0.2 (protocol 26): the server's pickups against the mock game: which props it shows, and that nothing is
//! asked of a game whose build check turned the needed groups off.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::{Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{ClientScripts, EntityKind, Feature, Limits, MockHost};

const BOX: u64 = 0x0000_0001_7777_0001;
const CAR: u64 = 0x0000_0002_8888_0002;

struct Game {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    now: u64,
}

impl Game {
    fn new(off: Option<Feature>) -> Self {
        let mut m = MockHost { player: Some(PlayerState::default()), ..Default::default() };
        m.models.insert(BOX, EntityKind::Object);
        m.models.insert(CAR, EntityKind::Vehicle);
        if let Some(f) = off {
            m.off.insert(f, "bytes differ".into());
        }
        let host = Rc::new(RefCell::new(m));
        let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        c.on_link_event(&LinkEvent::Joined { player_id: 1, players: vec![] });
        Game { c, host, now: 0 }
    }

    fn ev(&mut self, ev: Event) {
        self.c.on_link_event(&LinkEvent::Event(ev));
    }

    fn put(&mut self, id: u32, model: u64, x: f32) {
        self.ev(Event::Pickup { id, model: model as u32, pos: [x, 0.0, 0.0], heading: 90.0 });
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 50 {
            self.now += 50;
            let _ = self.c.tick(self.now);
        }
    }

    /// Where the props stand, by x.
    fn props(&self) -> Vec<i64> {
        let mut x: Vec<i64> = self.host.borrow().entities.values().map(|e| e.pos[0] as i64).collect();
        x.sort_unstable();
        x
    }
}

#[test]
fn a_prop_stands_where_a_pickup_lies_until_it_is_collected() {
    let mut g = Game::new(None);
    g.put(5, BOX, 3.0);
    g.put(6, 0, 4.0); // no prop asked for
    g.run(500);
    assert_eq!(g.props(), [3]);
    assert_eq!(g.c.pickups(), (2, 1));
    let e = *g.host.borrow().entities.values().next().unwrap();
    assert_eq!((e.kind, e.model, e.heading), (EntityKind::Object, BOX, 90.0));
    assert_eq!(g.host.borrow().frozen.len(), 1, "nobody kicks it away");
    assert_eq!(g.host.borrow().released, [BOX], "the model is let go once the prop is there");
    g.ev(Event::PickupOut { id: 5 });
    g.run(50);
    assert!(g.props().is_empty());
    // It comes back, elsewhere.
    g.put(5, BOX, 9.0);
    g.run(500);
    g.put(5, BOX, 12.0);
    g.run(500);
    assert_eq!(g.props(), [12]);
}

#[test]
fn a_bucket_move_and_the_end_of_the_session_take_the_props_away() {
    let mut g = Game::new(None);
    g.put(1, BOX, 1.0);
    g.run(500);
    g.ev(Event::MapReset);
    g.put(2, BOX, 2.0);
    g.run(500);
    assert_eq!(g.props(), [2]);
    g.c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
    assert!(g.props().is_empty());
    assert_eq!(g.c.pickups(), (0, 0));
}

#[test]
fn only_the_nearest_pickups_in_range_have_props() {
    let mut g = Game::new(None);
    for i in 0..80 {
        g.put(i, BOX, i as f32);
    }
    g.put(100, BOX, 110.0);
    g.run(500);
    assert_eq!(g.props(), (0..64).collect::<Vec<i64>>());
    g.host.borrow_mut().player = Some(PlayerState { pos: [175.0, 0.0, 0.0], ..Default::default() });
    g.run(500);
    let near: Vec<i64> = (75..80).chain([110]).collect();
    assert!(near.iter().all(|x| g.props().contains(x)), "{:?}", g.props());
    assert!(!g.props().contains(&54), "past the distance a prop is kept");
}

#[test]
fn a_prop_the_game_lost_is_made_again() {
    let mut g = Game::new(None);
    g.put(1, BOX, 1.0);
    g.run(500);
    g.host.borrow_mut().entities.clear();
    g.run(1000);
    assert!(g.props().is_empty(), "not at once: a new prop may take the game a moment");
    g.run(6000);
    assert_eq!(g.props(), [1]);
}

#[test]
fn a_group_turned_off_asks_nothing_of_the_game_and_is_said_once() {
    for f in [Feature::Objects, Feature::Spawning, Feature::Models] {
        let mut g = Game::new(Some(f));
        g.put(1, BOX, 1.0);
        g.run(2000);
        assert!(g.props().is_empty());
        assert!(g.host.borrow().requested.is_empty() && g.host.borrow().loaded.is_empty());
        assert_eq!(g.c.pickups(), (1, 0), "the pickup is still known");
        let log = g.c.take_log();
        assert_eq!(log.iter().filter(|l| l.contains("pickup props: off in this game (bytes differ)")).count(), 1, "{log:?}");
    }
}

#[test]
fn a_model_that_is_no_prop_is_said_once_and_the_others_still_show() {
    let mut g = Game::new(None);
    g.put(1, CAR, 1.0);
    g.put(2, 0x5555, 2.0);
    g.put(3, BOX, 3.0);
    g.run(2000);
    assert_eq!(g.props(), [3]);
    let log = g.c.take_log();
    assert_eq!(log.iter().filter(|l| l.contains("is no prop of this game")).count(), 2, "{log:?}");
}
