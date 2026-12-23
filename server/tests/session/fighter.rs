//! SixM v0.2: the server's health, armour, deaths and weapons all the way into each player's (mock) game and back,
//! over the encoded wire at 20% loss with reordering: rewards arrive, hits count once, and server and game end up
//! holding the same. One machine, no GTA VI: not verified play.

use super::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use revived_net::proto::flags;
use revived_server::weapons::WeaponChange;
use sixm_lua::{PickupChange, PickupReward, PickupSpec};
use sixm_lua_client::{ClientScripts, Limits, MockHost, LOCAL_PED};

const PISTOL: u32 = 0x11;
const RIFLE: u32 = 0x22;
const KNIFE: u32 = 0x33;

struct Game {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    read: usize,
    /// Loadouts reported, and hits the game was left to apply itself.
    reports: usize,
    hits: usize,
}

impl Game {
    fn new() -> Self {
        let mut m = MockHost { player: Some(PlayerState { health: 200, ..Default::default() }), ..Default::default() };
        m.weapon_types.extend([PISTOL, RIFLE, KNIFE]);
        m.lag = 2;
        let host = Rc::new(RefCell::new(m));
        let c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        Game { c, host, read: 0, reports: 0, hits: 0 }
    }

    fn own(&self, weapon: u32, ammo: i32) {
        self.host.borrow_mut().arms.entry(LOCAL_PED).or_default().owned.insert(weapon, ammo);
    }

    fn owned(&self) -> BTreeMap<u32, u16> {
        self.host.borrow().arms.get(&LOCAL_PED).map(|a| a.owned.iter().map(|(w, n)| (*w, *n as u16)).collect()).unwrap_or_default()
    }

    fn vitals(&self) -> (u8, u8, bool) {
        let h = self.host.borrow();
        let p = h.player.unwrap();
        (p.health, h.local_armour as u8, p.has(flags::DEAD))
    }

    fn player(&self, f: impl FnOnce(&mut PlayerState)) {
        f(self.host.borrow_mut().player.as_mut().unwrap());
    }

    /// The game brings its player back by itself, as after the death screen.
    fn comes_back(&self) {
        self.player(|p| {
            p.set(flags::DEAD, false);
            p.health = 200;
        });
    }
}

struct Field {
    w: World,
    games: Vec<Game>,
}

impl Field {
    fn new(n: usize) -> Self {
        let mut w = World::new(Config { respawn_delay_ms: 500, ..Config::default() });
        w.loss = 0.2;
        w.reorder = true;
        for i in 0..n {
            w.add(cfg(&format!("P{i}"), ""));
        }
        Field { w, games: (0..n).map(|_| Game::new()).collect() }
    }

    fn joined(n: usize) -> Self {
        let mut f = Self::new(n);
        f.run(100);
        f
    }

    fn id(&self, ci: usize) -> u8 {
        id_of(&self.w.clients[ci])
    }

    /// The games read what arrived, run a frame, and one network step carries what they say.
    fn step(&mut self) {
        let now = self.w.now / 1000;
        for (g, c) in self.games.iter_mut().zip(&mut self.w.clients) {
            for e in &c.events[g.read..] {
                g.hits += usize::from(matches!(e, LinkEvent::Event(Event::Hit { .. })) && !g.c.holds_health());
                g.c.on_link_event(e);
            }
            g.read = c.events.len();
            for ev in g.c.tick(now) {
                g.reports += usize::from(matches!(ev, Event::Loadout { .. }));
                c.link.send_event(ev);
            }
            if let Some(v) = g.c.vitals() {
                c.link.health_applied(v.rev);
            }
        }
        let states: Vec<PlayerState> = self
            .games
            .iter()
            .map(|g| {
                let mut s = g.host.borrow().player.unwrap();
                if let Some(v) = g.c.vitals() {
                    v.fill(&mut s);
                }
                s
            })
            .collect();
        self.w.step(|ci, _| Some(states[ci]));
    }

    fn run(&mut self, steps: usize) {
        for _ in 0..steps {
            self.step();
        }
    }

    fn change(&mut self, ci: usize, c: WeaponChange) {
        let id = self.id(ci);
        assert!(self.w.server.change_weapons(id, c));
    }

    fn give(&mut self, ci: usize, weapon: u32, ammo: u16) {
        self.change(ci, WeaponChange::Give { weapon, ammo, in_hand: false });
    }

    /// The server and the game hold the same: (health, armour, dead) and the weapons.
    fn agreed(&self, ci: usize) -> ((u8, u8, bool), BTreeMap<u32, u16>) {
        let f = self.w.server.fighter(self.id(ci)).unwrap();
        let g = &self.games[ci];
        assert_eq!((f.health, f.armor, !f.alive()), g.vitals(), "health, armour, dead: server and game");
        let l = f.loadout.clone().unwrap().weapons.into_iter().collect::<BTreeMap<_, _>>();
        assert_eq!(l, g.owned(), "weapons: server and game");
        (g.vitals(), l)
    }

    fn pickup(&mut self, id: u32, reward: PickupReward) {
        let spec = PickupSpec { hash: 1, model: 0, pos: [0.0; 3], heading: 0.0, reward, radius: 2.0, regen_ms: 0, once: true };
        assert_eq!(self.w.server.change_pickup(0, id, PickupChange::Create(spec)), Ok(()));
    }

    fn hit(&mut self, from: usize, to: usize, damage: u16) {
        let target = self.id(to);
        self.w.clients[from].link.send_event(Event::Hit { id: 0, target, damage, weapon: PISTOL, component: 0, flags: 0, time_ms: 0 });
    }
}

#[test]
fn every_pickup_reward_reaches_the_game() {
    let mut f = Field::joined(1);
    f.games[0].own(KNIFE, 0);
    f.games[0].player(|p| p.health = 100);
    f.run(60);
    f.pickup(1, PickupReward::Weapon { weapon: PISTOL, ammo: 12 });
    f.pickup(2, PickupReward::Health { amount: 50 });
    f.pickup(3, PickupReward::Armour { amount: 60 });
    f.run(100);
    f.pickup(4, PickupReward::Ammo { weapon: PISTOL, ammo: 30 });
    f.run(100);
    assert_eq!(f.w.server.pickup_stats.collected, 4);
    assert_eq!(f.agreed(0), ((150, 60, false), BTreeMap::from([(PISTOL, 42), (KNIFE, 0)])));
}

#[test]
fn hits_count_once_and_falls_count_too() {
    let mut f = Field::joined(2);
    f.change(1, WeaponChange::SetArmor { armor: 20 });
    f.run(40);
    for _ in 0..5 {
        f.hit(0, 1, 10);
        f.run(3);
    }
    f.run(60);
    assert_eq!(f.agreed(1).0, (170, 0, false));
    f.games[1].player(|p| p.health -= 25);
    f.run(60);
    assert_eq!(f.agreed(1).0, (145, 0, false));
    assert_eq!(f.games[1].hits, 0, "never left to the game to take off again");
}

#[test]
fn a_kill_a_respawn_and_a_revive() {
    let mut f = Field::joined(2);
    f.give(1, RIFLE, 30);
    f.run(40);
    f.hit(0, 1, 500);
    f.run(40);
    assert_eq!(f.agreed(1).0, (0, 0, true));
    f.games[1].comes_back();
    f.run(100);
    assert_eq!(f.agreed(1), ((200, 0, false), BTreeMap::from([(RIFLE, 30)])));
    assert_eq!(f.w.server.weapon_stats().respawns, 1);
    // Its own death, and a script brings it back.
    f.games[1].player(|p| {
        p.set(flags::DEAD, true);
        p.health = 0;
    });
    f.run(40);
    assert!(!f.w.server.fighter(f.id(1)).unwrap().alive());
    f.change(1, WeaponChange::Revive);
    f.change(1, WeaponChange::SetHealth { health: 120 });
    f.run(60);
    assert_eq!(f.agreed(1).0, (120, 0, false));
    let s = f.w.server.weapon_stats();
    assert_eq!((s.deaths, s.respawns, s.corrections), (2, 2, 0));
}

#[test]
fn a_gift_during_a_death_arrives_with_the_next_life() {
    let mut f = Field::joined(2);
    f.hit(0, 1, 500);
    f.give(1, PISTOL, 9);
    f.run(3);
    f.give(1, RIFLE, 8);
    f.run(60);
    assert!(f.games[1].owned().is_empty());
    f.games[1].comes_back();
    f.run(100);
    assert_eq!(f.agreed(1).1, BTreeMap::from([(PISTOL, 9), (RIFLE, 8)]));
}

#[test]
fn scripts_on_both_sides_at_once_settle_without_a_loop() {
    let mut f = Field::joined(1);
    for i in 0..12u16 {
        f.give(0, PISTOL, 10);
        f.change(0, WeaponChange::SetHealth { health: 100 + i as u8 });
        let g = &f.games[0];
        g.own(KNIFE, 0);
        g.own(RIFLE, i32::from(i));
        g.player(|p| p.health = 90);
        f.run(5);
        if i % 4 == 3 {
            f.change(0, WeaponChange::Remove { weapon: PISTOL });
        }
    }
    f.give(0, PISTOL, 7);
    f.run(150);
    assert_eq!(f.agreed(0).1.get(&PISTOL), Some(&7));
    let (reports, revs) = (f.games[0].reports, f.w.server.fighter(f.id(0)).unwrap().loadout_rev);
    f.run(200);
    assert_eq!(f.games[0].reports, reports, "quiet when nothing changes");
    assert_eq!(f.w.server.fighter(f.id(0)).unwrap().loadout_rev, revs);
}

#[test]
fn weapons_changed_before_the_games_first_word_join_what_it_holds() {
    for all in [false, true] {
        let mut f = Field::new(1);
        f.games[0].own(KNIFE, 0);
        f.games[0].own(PISTOL, 5);
        while f.w.clients[0].link.player_id().is_none() {
            f.w.step(|_, _| None);
        }
        if all {
            f.change(0, WeaponChange::RemoveAll);
        }
        f.give(0, PISTOL, 10);
        f.give(0, RIFLE, 3);
        for _ in 0..100 {
            f.step();
            assert!(all || f.games[0].owned().contains_key(&KNIFE), "never taken, not even for a moment");
        }
        let want = if all { vec![(PISTOL, 10), (RIFLE, 3)] } else { vec![(PISTOL, 15), (RIFLE, 3), (KNIFE, 0)] };
        assert_eq!(f.agreed(0).1, want.into_iter().collect(), "taken first: {all}");
    }
}

#[test]
fn a_move_to_another_bucket_neither_heals_nor_gives_twice() {
    let mut f = Field::joined(1);
    f.give(0, PISTOL, 20);
    f.change(0, WeaponChange::SetHealth { health: 150 });
    f.run(60);
    let id = f.id(0);
    f.games[0].player(|p| p.health = 130);
    f.games[0].own(PISTOL, 15);
    assert!(f.w.server.set_player_bucket(id, 3, f.w.now));
    f.run(100);
    assert_eq!(f.agreed(0), ((130, 0, false), BTreeMap::from([(PISTOL, 15)])));
}

#[test]
fn a_game_back_after_a_restart_or_a_reconnect_gets_its_life_and_weapons() {
    for restarted in [false, true] {
        let mut f = Field::joined(1);
        f.give(0, PISTOL, 20);
        f.change(0, WeaponChange::SetHealth { health: 90 });
        f.change(0, WeaponChange::SetArmor { armor: 35 });
        f.run(60);
        let id = f.id(0);
        f.w.clients[0].link = ClientLink::new(cfg("P0", ""));
        f.w.clients[0].events.clear();
        f.games[0].read = 0;
        if restarted {
            f.games[0] = Game::new();
        } else {
            f.games[0].c.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
        }
        f.run(150);
        assert_eq!(f.id(0), id);
        assert_eq!(f.agreed(0), ((90, 35, false), BTreeMap::from([(PISTOL, 20)])), "restarted: {restarted}");
    }
}

#[test]
fn shots_with_a_weapon_taken_away_are_dropped() {
    let mut f = Field::joined(2);
    f.games[0].own(PISTOL, 10);
    f.run(60);
    let shoot = |f: &mut Field, weapon| {
        f.w.clients[0].link.send_event(Event::Shot { id: 0, origin: [0.0, 0.0, 1.0], dir: [0.0, 1.0, 0.0], weapon });
        f.run(40);
    };
    shoot(&mut f, PISTOL);
    assert_eq!(f.w.server.weapon_stats().shots_unowned, 0);
    shoot(&mut f, RIFLE);
    assert_eq!(f.w.server.weapon_stats().shots_unowned, 1);
    f.change(0, WeaponChange::Remove { weapon: PISTOL });
    shoot(&mut f, PISTOL);
    assert_eq!(f.w.server.weapon_stats().shots_unowned, 2);
    assert!(f.agreed(0).1.is_empty());
}

#[test]
fn ammo_found_while_shooting_is_kept() {
    let mut f = Field::joined(1);
    f.games[0].own(PISTOL, 200);
    f.games[0].host.borrow_mut().arms.get_mut(&LOCAL_PED).unwrap().selected = PISTOL;
    f.run(60);
    // A round every 50 ms for five seconds, and three pickups of 10 on the way.
    let mut fired = 0;
    for i in 0..100 {
        if [30, 47, 75].contains(&i) {
            f.pickup(i + 1, PickupReward::Ammo { weapon: PISTOL, ammo: 10 });
        }
        *f.games[0].host.borrow_mut().arms.get_mut(&LOCAL_PED).unwrap().owned.get_mut(&PISTOL).unwrap() -= 1;
        f.w.clients[0].link.send_event(Event::Shot { id: 0, origin: [0.0, 0.0, 1.0], dir: [0.0, 1.0, 0.0], weapon: PISTOL });
        fired += 1;
        f.step();
    }
    f.run(100);
    let left = i32::from(f.agreed(0).1[&PISTOL]);
    let exact = 200 - fired + 30;
    // Shots still on their way when a pickup is counted can come back with it, a few each time.
    assert!((exact..=exact + 18).contains(&left), "{left} left, {exact} without any lag");
}
