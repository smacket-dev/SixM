//! SixM v0.2: the server's health, armour, deaths and weapons against the mock game: each is applied once, answered
//! only when the game shows it, and left alone when this game's calls are off or don't work.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::{flags, Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{ClientScripts, Feature, Limits, MockHost, Vitals, LOCAL_PED};

const PISTOL: u32 = 0x11;
const RIFLE: u32 = 0x22;
const KNIFE: u32 = 0x33;

struct Game {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    now: u64,
    out: Vec<Event>,
}

type List = (u16, u32, Vec<(u32, u16)>);

impl Game {
    fn new(set: impl FnOnce(&mut MockHost)) -> Self {
        let mut m = MockHost { player: Some(PlayerState { health: 200, ..Default::default() }), ..Default::default() };
        m.weapon_types.extend([PISTOL, RIFLE, KNIFE]);
        set(&mut m);
        let host = Rc::new(RefCell::new(m));
        let c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        let mut g = Game { c, host, now: 0, out: vec![] };
        g.join();
        g
    }

    fn join(&mut self) {
        self.c.on_link_event(&LinkEvent::Joined { player_id: 1, players: vec![] });
    }

    fn ev(&mut self, ev: Event) {
        self.c.on_link_event(&LinkEvent::Event(ev));
    }

    fn health(&mut self, health: u8, armor: u8, rev: u8) {
        self.ev(Event::Health { id: 1, health, armor, rev });
    }

    fn list(&mut self, rev: u16, current: u32, weapons: &[(u32, u16)]) {
        self.ev(Event::Loadout { rev, current, weapons: weapons.to_vec() });
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 50 {
            self.now += 50;
            let out = self.c.tick(self.now);
            self.out.extend(out);
        }
    }

    fn sent(&mut self) -> Vec<List> {
        std::mem::take(&mut self.out)
            .into_iter()
            .filter_map(|e| match e {
                Event::Loadout { rev, current, weapons } => Some((rev, current, weapons)),
                _ => None,
            })
            .collect()
    }

    fn respawns(&mut self) -> usize {
        std::mem::take(&mut self.out).iter().filter(|e| matches!(e, Event::Respawn { .. })).count()
    }

    fn hp(&self) -> u8 {
        self.host.borrow().player.unwrap().health
    }

    fn set_hp(&self, health: u8) {
        self.host.borrow_mut().player.as_mut().unwrap().health = health;
    }

    fn dead(&self) -> bool {
        self.host.borrow().player.unwrap().has(flags::DEAD)
    }

    fn set_dead(&self, dead: bool) {
        let mut h = self.host.borrow_mut();
        let p = h.player.as_mut().unwrap();
        p.set(flags::DEAD, dead);
        p.health = if dead { 0 } else { 200 };
    }

    fn owned(&self) -> Vec<(u32, i32)> {
        self.host.borrow().arms.get(&LOCAL_PED).map(|a| a.owned.iter().map(|(w, n)| (*w, *n)).collect()).unwrap_or_default()
    }

    fn own(&self, weapon: u32, ammo: i32) {
        self.host.borrow_mut().arms.entry(LOCAL_PED).or_default().owned.insert(weapon, ammo);
    }

    fn hold(&self, weapon: u32) {
        self.host.borrow_mut().arms.entry(LOCAL_PED).or_default().selected = weapon;
    }

    fn noted(&mut self, what: &str) -> usize {
        self.c.take_log().iter().filter(|l| l.contains(what)).count()
    }
}

fn alive(health: u8, armor: u8, rev: u8) -> Option<Vitals> {
    Some(Vitals { health, armor, dead: false, rev })
}

fn dead(rev: u8) -> Option<Vitals> {
    Some(Vitals { health: 0, armor: 0, dead: true, rev })
}

#[test]
fn health_and_armour_are_answered_only_once_the_game_shows_them() {
    let mut g = Game::new(|_| ());
    g.run(500);
    assert_eq!(g.c.vitals(), None, "nothing said before the server's first health");
    g.health(200, 0, 0);
    g.run(50);
    assert_eq!(g.c.vitals(), alive(200, 0, 0), "already there");
    assert_eq!(g.host.borrow().writes, 0);
    g.health(150, 40, 1);
    g.run(50);
    assert_eq!(g.hp(), 150);
    assert_eq!(g.c.vitals(), alive(200, 0, 0), "asked for, not yet seen");
    g.run(150);
    assert_eq!(g.c.vitals(), alive(150, 40, 1));
    assert_eq!(g.host.borrow().local_armour, 40);
    let writes = g.host.borrow().writes;
    g.run(5000);
    assert_eq!(g.host.borrow().writes, writes, "written once");
    // A fall, and armour lost in the game.
    g.set_hp(120);
    g.host.borrow_mut().local_armour = 10;
    g.run(100);
    assert_eq!(g.c.vitals(), alive(120, 10, 1));
}

#[test]
fn a_game_with_another_full_bar_keeps_the_servers_numbers() {
    let mut g = Game::new(|m| {
        m.local_max_health = 100;
        m.player.as_mut().unwrap().health = 100;
    });
    g.health(200, 0, 0);
    g.run(100);
    g.health(151, 0, 1);
    g.run(200);
    assert_eq!(g.hp(), 76);
    assert_eq!(g.c.vitals(), alive(151, 0, 1), "rounding heals nobody");
    g.set_hp(50);
    g.run(100);
    assert_eq!(g.c.vitals(), alive(100, 0, 1));
}

#[test]
fn stale_and_repeated_health_changes_nothing() {
    let mut g = Game::new(|_| ());
    g.health(100, 0, 5);
    g.run(200);
    g.set_hp(80);
    // A move to another routing bucket says the same again; an older one was overtaken.
    g.health(100, 0, 5);
    g.health(180, 0, 4);
    g.run(1500);
    assert_eq!((g.hp(), g.c.vitals()), (80, alive(80, 0, 5)));
    // The revision wraps; another player's health is not ours.
    g.health(90, 0, 100);
    g.health(70, 0, 200);
    g.health(60, 0, 3);
    g.ev(Event::Health { id: 2, health: 5, armor: 0, rev: 4 });
    g.run(200);
    assert_eq!((g.hp(), g.c.vitals()), (60, alive(60, 0, 3)));
}

#[test]
fn a_game_deaf_to_health_never_answers() {
    let mut g = Game::new(|m| {
        m.deaf.insert(Feature::Health);
    });
    g.health(150, 0, 1);
    g.run(10_000);
    assert_eq!(g.c.vitals(), None);
    assert_eq!(g.noted("doesn't take the server's health"), 1);
}

#[test]
fn groups_that_are_off_are_said_once_and_asked_nothing() {
    let mut g = Game::new(|m| {
        for f in [Feature::Health, Feature::Armour, Feature::Weapons] {
            m.off.insert(f, "bytes differ".into());
        }
    });
    g.health(150, 50, 1);
    g.list(1, PISTOL, &[(PISTOL, 5)]);
    g.run(5000);
    assert_eq!(g.c.vitals(), None);
    assert!(!g.c.holds_health(), "hits are applied the old way");
    assert_eq!(g.host.borrow().writes, 0);
    assert!(g.sent().is_empty());
    let log = g.c.take_log();
    assert_eq!(log.iter().filter(|l| l.contains("bytes differ")).count(), 2, "{log:?}");
}

#[test]
fn armour_that_is_off_or_deaf_never_holds_up_health() {
    for deaf in [false, true] {
        let mut g = Game::new(|m| {
            if deaf {
                m.deaf.insert(Feature::Armour);
            } else {
                m.off.insert(Feature::Armour, "bytes differ".into());
            }
        });
        g.health(150, 50, 1);
        g.run(200);
        assert_eq!(g.c.vitals(), alive(150, 50, 1), "the server's armour stands");
        g.run(10_000);
        g.health(140, 30, 2);
        g.run(200);
        assert_eq!(g.c.vitals(), alive(140, 30, 2));
        assert_eq!(g.noted("armour is off"), 1);
        assert!(g.c.holds_health());
    }
}

#[test]
fn a_death_by_the_server_and_a_respawn_it_agrees_to() {
    let mut g = Game::new(|_| ());
    g.health(200, 0, 0);
    g.run(100);
    g.health(0, 0, 1);
    g.ev(Event::Death { id: 1, killer: 2, weapon: 5 });
    g.run(50);
    assert!(g.dead());
    g.run(100);
    assert_eq!(g.c.vitals(), dead(1));
    g.run(3000);
    assert_eq!(g.respawns(), 0, "the game hasn't brought it back yet");
    g.set_dead(false);
    g.run(2500);
    assert_eq!(g.c.vitals(), dead(1), "the server hasn't agreed");
    assert!(!g.dead(), "and it isn't killed again");
    assert!((2..=3).contains(&g.respawns()));
    g.ev(Event::Respawn { id: 1, pos: [0.0; 3], heading: 0.0 });
    g.health(200, 0, 2);
    g.run(150);
    assert_eq!(g.c.vitals(), alive(200, 0, 2));
    g.run(3000);
    assert_eq!(g.respawns(), 0);
}

#[test]
fn a_death_of_the_games_own_is_reported_until_the_server_knows() {
    let mut g = Game::new(|_| ());
    g.health(200, 0, 0);
    g.run(100);
    g.set_dead(true);
    g.run(100);
    assert_eq!(g.c.vitals(), dead(0));
    // Damage was on its way, and the game is back before the server heard: still a death.
    g.health(170, 0, 1);
    g.set_dead(false);
    g.run(1000);
    assert_eq!((g.c.vitals(), g.respawns()), (dead(1), 0));
    g.ev(Event::Death { id: 1, killer: 0, weapon: 0 });
    g.run(100);
    assert_eq!(g.respawns(), 1);
    g.health(200, 0, 2);
    g.run(100);
    assert_eq!(g.c.vitals(), alive(200, 0, 2));
}

#[test]
fn a_script_revives_the_player_where_it_lies() {
    for off in [false, true] {
        let mut g = Game::new(|m| {
            if off {
                m.off.insert(Feature::Revive, "bytes differ".into());
            }
        });
        g.health(200, 0, 0);
        g.run(100);
        g.health(0, 0, 1);
        g.run(300);
        g.health(200, 0, 2);
        g.run(300);
        if off {
            assert!(g.dead());
            assert_eq!(g.c.vitals(), dead(1), "still what it said last");
            assert_eq!(g.noted("bytes differ"), 1);
            g.set_dead(false); // the game's own way
            g.run(200);
        }
        assert!(!g.dead());
        assert_eq!(g.c.vitals(), alive(200, 0, 2));
    }
}

#[test]
fn killed_and_revived_before_the_game_showed_the_death_is_one_death() {
    let mut g = Game::new(|m| m.lag = 3);
    g.health(200, 0, 0);
    g.run(300);
    g.health(0, 0, 1);
    g.run(50);
    g.health(200, 0, 2);
    g.run(1000);
    assert!(!g.dead());
    assert_eq!(g.c.vitals(), alive(200, 0, 2));
}

#[test]
fn a_reward_reaches_the_game_and_is_reported_once() {
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 10);
    g.run(100);
    assert_eq!(g.sent(), [(0, 0, vec![(PISTOL, 10)])]);
    g.list(1, 0, &[(PISTOL, 30), (RIFLE, 90)]);
    g.run(5000);
    assert_eq!(g.owned(), [(PISTOL, 30), (RIFLE, 90)]);
    assert_eq!(g.sent(), [(1, 0, vec![(PISTOL, 30), (RIFLE, 90)])], "one answer, no loop");
    g.list(1, 0, &[]);
    g.list(0, 0, &[]);
    g.run(2000);
    assert_eq!(g.owned().len(), 2, "the same or an older list changes nothing");
    assert!(g.sent().is_empty());
}

#[test]
fn shots_and_finds_on_their_way_survive_a_script_change() {
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 50);
    g.hold(PISTOL);
    g.run(100);
    g.own(PISTOL, 40); // ten shots the server hears of itself
    g.own(KNIFE, 0); // found just now
    g.run(50);
    g.list(1, RIFLE, &[(PISTOL, 42), (RIFLE, 5)]); // two shots still on their way
    g.run(1000);
    assert_eq!(g.owned(), [(PISTOL, 40), (RIFLE, 5), (KNIFE, 0)]);
    assert_eq!(g.sent().last().unwrap(), &(1, RIFLE, vec![(PISTOL, 40), (RIFLE, 5), (KNIFE, 0)]));
}

#[test]
fn ammo_lowered_and_raised_by_two_lists_in_a_row_ends_at_the_second() {
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 100);
    g.run(100);
    g.list(1, 0, &[(PISTOL, 50)]);
    g.list(2, 0, &[(PISTOL, 60)]);
    g.run(1000);
    assert_eq!(g.owned(), [(PISTOL, 60)]);
    assert_eq!(g.sent().last().unwrap().0, 2);
}

#[test]
fn weapons_are_taken_away_and_an_empty_list_takes_all() {
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 10);
    g.own(RIFLE, 10);
    g.run(100);
    g.list(1, 0, &[(RIFLE, 10)]);
    g.run(1000);
    assert_eq!(g.owned(), [(RIFLE, 10)]);
    g.own(KNIFE, 0);
    g.list(2, 0, &[]);
    g.run(1000);
    assert!(g.owned().is_empty());
    assert_eq!(g.sent().last().unwrap(), &(2, 0, vec![]));
}

#[test]
fn a_weapon_the_game_does_not_take_is_said_and_reported_honestly() {
    let mut g = Game::new(|m| {
        m.deaf.insert(Feature::Weapons);
    });
    g.run(100);
    g.list(1, 0, &[(PISTOL, 5)]);
    g.run(10_000);
    assert_eq!(g.noted("didn't take"), 1);
    assert_eq!(g.host.borrow().writes, 3);
    assert_eq!(g.sent().last().unwrap(), &(1, 0, vec![]));
}

#[test]
fn a_weapon_given_to_the_dying_waits_for_the_next_life() {
    let mut g = Game::new(|_| ());
    g.health(200, 0, 0);
    g.run(100);
    g.sent();
    g.health(0, 0, 1);
    g.list(1, 0, &[(PISTOL, 5)]);
    g.run(3000);
    assert!(g.owned().is_empty() && g.sent().is_empty());
    g.set_dead(false);
    g.health(200, 0, 2);
    g.run(1000);
    assert_eq!(g.owned(), [(PISTOL, 5)]);
    // And dying in the middle of it, with the body's weapons gone.
    g.list(2, 0, &[(PISTOL, 5), (RIFLE, 7)]);
    g.run(50);
    g.set_dead(true);
    g.host.borrow_mut().arms.clear();
    g.run(5000);
    g.health(0, 0, 3);
    g.health(200, 0, 4);
    g.run(3000);
    assert!(g.owned().contains(&(RIFLE, 7)), "{:?}", g.owned());
}

#[test]
fn ammo_alone_is_reported_once_a_second_and_a_switch_at_once() {
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 100);
    g.own(RIFLE, 100);
    g.run(1000);
    g.sent();
    for n in 0..60 {
        g.own(PISTOL, 99 - n);
        g.run(50);
    }
    assert!((2..=4).contains(&g.sent().len()));
    g.run(2000);
    g.sent();
    g.host.borrow_mut().arms.get_mut(&LOCAL_PED).unwrap().selected = RIFLE;
    g.run(50);
    assert_eq!(g.sent().first().map(|l| l.1), Some(RIFLE));
}

#[test]
fn a_new_session_starts_over() {
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 5);
    g.health(100, 0, 9);
    g.run(100);
    g.list(7, 0, &[(PISTOL, 5), (RIFLE, 1)]);
    g.run(1000);
    g.sent();
    g.c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
    g.run(100);
    assert_eq!(g.c.vitals(), None);
    assert!(g.sent().is_empty());
    g.join();
    g.health(200, 0, 0);
    g.run(200);
    assert_eq!(g.c.vitals(), alive(200, 0, 0), "revisions start over");
    assert_eq!(g.sent(), [(0, 0, vec![(PISTOL, 5), (RIFLE, 1)])]);
}

#[test]
fn shots_the_server_has_not_heard_of_are_no_gift() {
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 50);
    g.own(RIFLE, 50);
    g.hold(PISTOL);
    g.run(100);
    // Ten fired with the pistol; the rifle shares its ammo. The pistol gets 30, five shots still on their way: those
    // can't be told from the gift.
    g.own(PISTOL, 40);
    g.own(RIFLE, 40);
    g.run(50);
    g.list(1, 0, &[(PISTOL, 75), (RIFLE, 50), (KNIFE, 0)]);
    g.run(1000);
    assert_eq!(g.owned(), [(PISTOL, 75), (RIFLE, 40), (KNIFE, 0)], "the rifle isn't set, or the shared rounds would go back");
}

#[test]
fn ammo_the_game_adds_later_is_waited_for() {
    let mut g = Game::new(|m| m.ammo_lag = 5);
    g.own(PISTOL, 10);
    g.run(100);
    g.sent();
    g.list(1, 0, &[(PISTOL, 30)]);
    g.list(2, 0, &[(PISTOL, 35)]);
    g.run(3000);
    assert_eq!(g.owned(), [(PISTOL, 35)], "not added twice");
    assert_eq!(g.sent(), [(2, 0, vec![(PISTOL, 35)])]);
    // A game that adds nothing (full already) holds up the reports for a moment only.
    g.host.borrow_mut().deaf.insert(Feature::Ammo);
    g.list(3, 0, &[(PISTOL, 99)]);
    g.run(1500);
    assert_eq!(g.sent().last().unwrap(), &(3, 0, vec![(PISTOL, 35)]));
}

#[test]
fn an_unknown_weapon_does_not_hold_up_reports() {
    let mut g = Game::new(|_| ());
    g.run(100);
    g.list(1, 0, &[(0x99, 5)]);
    g.run(50);
    g.own(PISTOL, 5);
    g.run(400);
    assert_eq!(g.sent().last().unwrap(), &(1, 0, vec![(PISTOL, 5)]));
    assert_eq!(g.noted("no weapon 0x00000099"), 1);
}

#[test]
fn a_switch_that_crosses_a_script_change_stands() {
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 5);
    g.own(RIFLE, 5);
    let hold = |g: &Game, w| g.host.borrow_mut().arms.get_mut(&LOCAL_PED).unwrap().selected = w;
    hold(&g, PISTOL);
    g.run(1000);
    hold(&g, RIFLE);
    g.run(100);
    assert_eq!(g.sent().last().unwrap().1, RIFLE);
    g.list(1, PISTOL, &[(PISTOL, 5), (RIFLE, 5), (KNIFE, 0)]); // sent before the server heard of the switch
    g.run(3000);
    assert_eq!(g.sent().last().unwrap().1, RIFLE);
    g.list(2, PISTOL, &[(PISTOL, 5), (RIFLE, 5), (KNIFE, 0)]); // a script's own wish, later
    g.run(1000);
    assert_eq!(g.sent().last().unwrap().1, PISTOL);
}

#[test]
fn burning_while_the_servers_health_lands_neither_heals_nor_stalls() {
    let mut g = Game::new(|m| m.lag = 1);
    g.health(200, 0, 0);
    g.run(200);
    g.health(150, 0, 1);
    let mut low = 200;
    for _ in 0..40 {
        g.run(50);
        assert!(g.hp() <= low.max(150), "healed back to {}", g.hp());
        low = g.hp() - 2;
        g.set_hp(low);
    }
    assert!(g.hp() < 90);
    assert_eq!(g.c.vitals().map(|v| (v.rev, v.health.abs_diff(g.hp()) <= 4)), Some((1, true)));
}

#[test]
fn armour_that_stops_being_readable_keeps_its_last_value() {
    let mut g = Game::new(|_| ());
    g.health(200, 100, 1);
    g.run(200);
    g.host.borrow_mut().local_armour = 60;
    g.run(100);
    assert_eq!(g.c.vitals(), alive(200, 60, 1));
    g.host.borrow_mut().off.insert(Feature::Armour, "bytes differ".into());
    g.run(500);
    assert_eq!(g.c.vitals(), alive(200, 60, 1), "not back to the server's older 100");
}

#[test]
fn with_health_off_a_killed_player_still_asks_to_come_back() {
    let mut g = Game::new(|m| {
        m.off.insert(Feature::Health, "bytes differ".into());
    });
    g.own(PISTOL, 5);
    g.health(200, 0, 0);
    g.run(100);
    g.set_dead(true);
    g.health(0, 0, 1);
    g.run(1000);
    assert_eq!(g.respawns(), 0);
    g.set_dead(false);
    g.run(100);
    assert_eq!(g.respawns(), 1);
    g.health(200, 0, 2);
    g.own(RIFLE, 5);
    g.run(2000);
    assert_eq!(g.sent().last().unwrap().2.len(), 2, "and its weapons go on being reported");
}

#[test]
fn an_ammo_pickup_while_shooting_is_not_taken_for_shots() {
    // Reported 30, 15 fired and heard, then 10 found: the server's list says 25.
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 30);
    g.hold(PISTOL);
    g.run(50);
    g.own(PISTOL, 15);
    g.run(400);
    g.list(1, PISTOL, &[(PISTOL, 25)]);
    g.run(500);
    assert_eq!(g.owned(), [(PISTOL, 25)]);
}

#[test]
fn an_old_zero_does_not_take_ammo_found_since() {
    let mut g = Game::new(|_| ());
    g.own(PISTOL, 0);
    g.run(100);
    g.own(PISTOL, 12);
    g.list(1, 0, &[(PISTOL, 0), (KNIFE, 0)]);
    g.run(500);
    assert_eq!(g.owned(), [(PISTOL, 12), (KNIFE, 0)]);
    // A script's own zero still counts.
    g.run(1500);
    g.list(2, 0, &[(PISTOL, 0), (KNIFE, 0)]);
    g.run(500);
    assert_eq!(g.owned(), [(PISTOL, 0), (KNIFE, 0)]);
}

#[test]
fn armour_shot_at_while_it_lands_stays_on() {
    let mut g = Game::new(|m| m.lag = 1);
    g.health(200, 0, 0);
    g.run(200);
    g.health(200, 80, 1);
    for _ in 0..100 {
        g.run(50);
        let a = g.host.borrow().local_armour;
        g.host.borrow_mut().local_armour = (a - 2).max(0);
    }
    assert_eq!(g.noted("armour is off"), 0);
    assert_eq!(g.c.vitals(), alive(200, 0, 1));
}
