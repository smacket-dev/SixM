//! SixM v0.2 (protocol 7): weapons and damage with real links, over loss and reordering: builds of other
//! protocols are refused, hits agree between shooter, target, onlookers and the server, scripts cancel damage
//! and explosions and change weapons, kills are attributed and respawns wait out the delay.

use super::*;
use revived_net::proto::{flags, hit_flags, Message, Packet, PROTO};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use revived_server::weapons::{MAX_HEALTH, KILL_CREDIT_US};
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

/// What a player's game holds, as the protocol asks a client to keep it: health and armor follow the server's
/// `Health` for itself (then it says it applied it), its own falls come off its own health.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Game {
    health: u8,
    armor: u8,
    dead: bool,
    /// Client events read so far.
    read: usize,
}

impl Default for Game {
    fn default() -> Self {
        Self { health: MAX_HEALTH, armor: 0, dead: false, read: 0 }
    }
}

struct Arena {
    w: World,
    games: Vec<Game>,
}

impl Arena {
    fn new(c: Config, names: &[&str]) -> Self {
        let mut w = World::new(c);
        for n in names {
            w.add(cfg(n, ""));
        }
        let mut a = Arena { games: vec![Game::default(); names.len()], w };
        a.run(10);
        for c in &a.w.clients {
            assert!(c.link.player_id().is_some());
        }
        a
    }

    fn id(&self, ci: usize) -> u8 {
        self.w.clients[ci].link.player_id().unwrap()
    }

    /// The games read their new events, then one step runs with their states.
    fn step(&mut self) {
        for ci in 0..self.w.clients.len() {
            let me = self.w.clients[ci].link.player_id();
            let g = &mut self.games[ci];
            let evs = &self.w.clients[ci].events[g.read..];
            let mut applied = None;
            for e in evs {
                match e {
                    LinkEvent::Event(Event::Health { id, health, armor, rev }) if Some(*id) == me => {
                        g.health = *health;
                        g.armor = *armor;
                        applied = Some(*rev);
                    }
                    LinkEvent::Event(Event::Death { id, .. }) if Some(*id) == me => g.dead = true,
                    LinkEvent::Event(Event::Respawn { id, .. }) if Some(*id) == me => g.dead = false,
                    _ => {}
                }
            }
            g.read = self.w.clients[ci].events.len();
            if let Some(rev) = applied {
                self.w.clients[ci].link.health_applied(rev);
            }
        }
        let games = self.games.clone();
        self.w.step(move |ci, t| {
            let g = games[ci];
            let mut s = PlayerState { pos: [ci as f64 * 10.0 + t as f64 / 1e7, 0.0, 10.0], health: g.health, armor: g.armor, ..Default::default() };
            if g.dead {
                s.health = 0;
                s.set(flags::DEAD, true);
            }
            Some(s)
        });
    }

    fn run(&mut self, steps: usize) {
        for _ in 0..steps {
            self.step();
        }
    }

    fn hit(&mut self, shooter: usize, target: usize, damage: u16, weapon: u32, flags: u8) {
        let target = self.id(target);
        self.w.clients[shooter].link.send_event(Event::Hit { id: 0, target, damage, weapon, component: 0, flags, time_ms: 0 });
    }

    /// The newest `Health` client `ci` heard about player `id`.
    fn seen_health(&self, ci: usize, id: u8) -> Option<(u8, u8)> {
        self.w.clients[ci].events.iter().rev().find_map(|e| match e {
            LinkEvent::Event(Event::Health { id: i, health, armor, .. }) if *i == id => Some((*health, *armor)),
            _ => None,
        })
    }

    fn deaths(&self, ci: usize) -> Vec<(u8, u8, u32)> {
        self.w.clients[ci]
            .events
            .iter()
            .filter_map(|e| match e {
                LinkEvent::Event(Event::Death { id, killer, weapon }) => Some((*id, *killer, *weapon)),
                _ => None,
            })
            .collect()
    }
}

/// A build of protocol 6 (client scripts, no weapon sync) or older is refused by name, in its own version.
#[test]
fn builds_before_weapon_sync_are_refused() {
    assert!(PROTO >= 7);
    let mut w = World::new(Config::default());
    for old in [6u16, 5] {
        let hello = Packet {
            header: Default::default(),
            events: vec![],
            msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [7; 32] },
        };
        let mut bytes = hello.encode().unwrap();
        bytes[4..6].copy_from_slice(&old.to_le_bytes());
        assert!(Packet::decode(&bytes).is_err());
        let m = Packet::decode_mismatched(&bytes).unwrap();
        let Message::Hello { version, .. } = m.msg else { unreachable!() };
        let answer = w.server.refuse_mismatched(addr(62), m.proto, version).unwrap();
        assert_eq!(Packet::peek_proto(&answer), Ok(old));
        let Message::Refuse { reason, text } = Packet::decode_mismatched(&answer).unwrap().msg else { panic!() };
        assert_eq!(reason, RefuseReason::WrongVersion);
        assert!(text.contains(&format!("protocol {PROTO}")) && text.contains(&format!("protocol {old}")), "{text}");
    }
    assert_eq!(w.server.player_count(), 0);
}

/// Under 20 % loss both ways and reordering, every hit lands exactly once and the server, the target's game and
/// an onlooker end on the same health and armor; a fall the target's own game saw is taken too.
#[test]
fn hits_agree_under_loss() {
    for seed in 1..=4u64 {
        let mut a = Arena::new(Config::default(), &["shooter", "target", "onlooker"]);
        a.w.loss = 0.2;
        a.w.reorder = true;
        a.w.rng ^= seed.wrapping_mul(0x9E37_79B9);
        let target = a.id(1);
        a.w.server.change_weapons(target, revived_server::weapons::WeaponChange::SetArmor { armor: 25 });
        let damages = [7u16, 13, 22, 9, 31, 4, 18, 11];
        for (i, d) in damages.iter().enumerate() {
            a.hit(0, 1, *d, 0xABCD, 0);
            a.run(1 + i % 3);
        }
        a.run(80); // everything resent and applied
        let total: u16 = damages.iter().sum(); // 115: 25 from armor, 90 from health
        let expect = (MAX_HEALTH - (total - 25) as u8, 0);
        let f = a.w.server.fighter(target).unwrap().clone();
        assert_eq!((f.health, f.armor), expect, "seed {seed}: server");
        assert_eq!((a.games[1].health, a.games[1].armor), expect, "seed {seed}: the target's game");
        assert_eq!(a.seen_health(2, target), Some(expect), "seed {seed}: the onlooker");
        assert_eq!(a.w.server.weapon_stats().damage_applied, damages.len() as u64, "seed {seed}: each hit once");
        // The target falls: its game takes 10, the server believes it, everyone's snapshots show it.
        a.games[1].health -= 10;
        a.run(40);
        assert_eq!(a.w.server.fighter(target).unwrap().health, expect.0 - 10, "seed {seed}: the fall");
        let seen = a.w.clients[0].events.iter().rev().find_map(|e| match e {
            LinkEvent::Snapshot { players, .. } => players.iter().find(|p| p.id == target).map(|p| p.state.health),
            _ => None,
        });
        assert_eq!(seen, Some(expect.0 - 10), "seed {seed}: snapshots carry the server's health");
    }
}

#[test]
fn same_slot_restart_restores_own_death_without_rebroadcast() {
    let mut a = Arena::new(Config { respawn_delay_ms: 3_000, ..Config::default() }, &["ann", "bob", "cat"]);
    let (ann, bob) = (a.id(0), a.id(1));
    a.hit(0, 1, 1, 0x2222, hit_flags::WILL_KILL);
    a.run(10);
    let died_at = a.w.server.fighter(bob).unwrap().dead_since.unwrap();
    let deaths = a.w.server.weapon_stats().deaths;
    let observer_start = a.w.clients[2].events.len();
    assert_eq!(a.deaths(2), vec![(bob, ann, 0x2222)]);

    a.w.clients[1].link = ClientLink::new(cfg("bob", ""));
    a.w.clients[1].events.clear();
    a.games[1] = Game::default();
    a.run(10);
    assert_eq!(a.id(1), bob);
    let events = &a.w.clients[1].events;
    let health = events.iter().position(|e| matches!(
        e, LinkEvent::Event(Event::Health { id, health: 0, .. }) if *id == bob
    )).expect("restart must restore own health");
    let death = events.iter().position(|e| matches!(
        e, LinkEvent::Event(Event::Death { id, killer, weapon }) if (*id, *killer, *weapon) == (bob, ann, 0x2222)
    )).expect("restart must restore own death and attribution");
    assert!(health < death);
    assert_eq!(a.deaths(1), vec![(bob, ann, 0x2222)]);
    assert!(a.games[1].dead);
    assert_eq!(a.w.server.fighter(bob).unwrap().dead_since, Some(died_at));
    assert_eq!(a.w.server.weapon_stats().deaths, deaths);
    assert!(!a.w.clients[2].events[observer_start..].iter().any(|e| matches!(
        e, LinkEvent::Event(Event::Death { id, .. } | Event::Join { id, .. }) if *id == bob
    )));

    let request = Event::Respawn { id: 0, pos: [5.0, 6.0, 7.0], heading: 0.5 };
    a.w.clients[1].link.send_event(request.clone());
    a.run(5);
    assert!(!a.w.server.fighter(bob).unwrap().alive());
    while a.w.now < died_at + 3_000_000 {
        a.step();
    }
    a.w.clients[1].link.send_event(request);
    a.run(5);
    assert!(a.w.server.fighter(bob).unwrap().alive());
}

/// A shooter's kill is its kill; the dead take and deal no damage and come back only after the delay.
#[test]
fn kills_are_attributed_and_respawn_waits() {
    let mut a = Arena::new(Config { respawn_delay_ms: 3_000, ..Config::default() }, &["ann", "bob", "cat"]);
    let (ann, bob) = (a.id(0), a.id(1));
    a.hit(0, 1, 150, 0x1111, 0);
    a.hit(0, 1, 1, 0x2222, hit_flags::WILL_KILL); // a headshot: dead whatever the damage
    a.run(10);
    for ci in 0..3 {
        assert_eq!(a.deaths(ci), vec![(bob, ann, 0x2222)], "client {ci}");
    }
    assert!(a.games[1].dead);
    // The dead hurt nobody and nobody hurts the dead.
    let dropped = a.w.server.combat.hits_dropped;
    a.hit(1, 0, 50, 1, 0);
    a.hit(2, 1, 50, 1, 0);
    a.run(10);
    assert_eq!(a.w.server.combat.hits_dropped, dropped + 2);
    assert_eq!(a.w.server.weapon_stats().hits_on_dead, 2);
    // Its game claiming to be alive changes nothing (the server corrects it).
    a.games[1].dead = false;
    a.games[1].health = 200;
    a.run(10);
    assert!(!a.w.server.fighter(bob).unwrap().alive());
    assert!(a.w.server.weapon_stats().corrections >= 1);
    a.games[1].dead = true;
    // Too early: refused.
    a.w.clients[1].link.send_event(Event::Respawn { id: 0, pos: [5.0, 6.0, 7.0], heading: 0.5 });
    a.run(10);
    assert_eq!(a.w.server.weapon_stats().respawns_refused, 1);
    a.run(60); // past 3 s since the death
    a.w.clients[1].link.send_event(Event::Respawn { id: 0, pos: [5.0, 6.0, 7.0], heading: 0.5 });
    a.run(10);
    let f = a.w.server.fighter(bob).unwrap().clone();
    assert!(f.alive() && f.health == MAX_HEALTH);
    for ci in 0..3 {
        assert!(a.w.clients[ci].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::Respawn { id, pos, .. }) if *id == bob && *pos == [5.0, 6.0, 7.0])));
    }
    assert!(!a.games[1].dead && a.games[1].health == MAX_HEALTH);
    // A death its own game reports (a fall) after ann hurt it goes to ann; long after, to nobody.
    a.hit(0, 1, 10, 0x3333, 0);
    a.run(10);
    a.games[1].dead = true;
    a.run(10);
    assert_eq!(a.deaths(2).last(), Some(&(bob, ann, 0x3333)));
    a.run(70);
    a.w.clients[1].link.send_event(Event::Respawn { id: 0, pos: [0.0; 3], heading: 0.0 });
    a.run(10);
    a.games[1].dead = false;
    a.hit(0, 1, 10, 0x4444, 0);
    a.run(10);
    a.run((KILL_CREDIT_US / TICK_US) as usize + 5);
    a.games[1].dead = true;
    a.run(10);
    assert_eq!(a.deaths(2).last(), Some(&(bob, 0, 0)));
    let s = a.w.server.weapon_stats();
    assert_eq!((s.deaths, s.kills, s.respawns), (3, 2, 2));
}

/// Shots need a weapon the loadout holds; a script's removal isn't undone by a report already on its way.
#[test]
fn loadouts_gate_shots_and_scripts_win() {
    let mut a = Arena::new(Config::default(), &["ann", "bob"]);
    let ann = a.id(0);
    let shoot = |a: &mut Arena, weapon: u32| {
        a.w.clients[0].link.send_event(Event::Shot { id: 0, origin: [0.0, 0.0, 11.0], dir: [0.0, 1.0, 0.0], weapon });
        a.run(3);
    };
    let shots = |a: &Arena| a.w.clients[1].events.iter().filter(|e| matches!(e, LinkEvent::Event(Event::Shot { .. }))).count();
    shoot(&mut a, 0x77);
    assert_eq!(shots(&a), 1, "no loadout reported yet: anything goes");
    a.w.clients[0].link.send_event(Event::Loadout { rev: 0, current: 0x77, weapons: vec![(0x77, 30)] });
    a.run(3);
    shoot(&mut a, 0x88);
    assert_eq!(shots(&a), 1, "not held");
    assert_eq!(a.w.server.weapon_stats().shots_unowned, 1);
    a.w.server.change_weapons(ann, revived_server::weapons::WeaponChange::Remove { weapon: 0x77 });
    a.w.clients[0].link.send_event(Event::Loadout { rev: 0, current: 0x77, weapons: vec![(0x77, 29)] }); // stale
    a.run(5);
    shoot(&mut a, 0x77);
    assert_eq!(shots(&a), 1, "removed by the script");
    let got = a.w.clients[0].events.iter().rev().find_map(|e| match e {
        LinkEvent::Event(Event::Loadout { rev, current, weapons }) => Some((*rev, *current, weapons.clone())),
        _ => None,
    });
    assert_eq!(got, Some((1, 0, vec![])), "the player hears its new loadout");
    assert!(a.w.server.weapon_stats().loadouts_ignored >= 1);
}

/// A game that never reports its weapons (its weapon group is off): what scripts give and take says nothing about the rest.
#[test]
fn gifts_and_removals_leave_an_unreported_loadouts_other_weapons_alone() {
    use revived_server::weapons::WeaponChange as C;
    let mut a = Arena::new(Config::default(), &["ann", "bob"]);
    let ann = a.id(0);
    let mut heard = 0;
    let mut shoot = |a: &mut Arena, weapon: u32| {
        a.w.clients[0].link.send_event(Event::Shot { id: 0, origin: [0.0, 0.0, 11.0], dir: [0.0, 1.0, 0.0], weapon });
        a.run(5);
        let n = a.w.clients[1].events.iter().filter(|e| matches!(e, LinkEvent::Event(Event::Shot { .. }))).count();
        std::mem::replace(&mut heard, n) < n
    };
    assert!(a.w.server.change_weapons(ann, C::Give { weapon: 0x11, ammo: 9, in_hand: false }));
    assert!(shoot(&mut a, 0x77) && shoot(&mut a, 0x11));
    assert!(a.w.server.change_weapons(ann, C::Remove { weapon: 0x11 }));
    assert!(shoot(&mut a, 0x77) && !shoot(&mut a, 0x11));
    assert!(a.w.server.change_weapons(ann, C::RemoveAll));
    assert!(!shoot(&mut a, 0x77));
}

/// SixM v0.2 (protocol 25): long guns on the back: relayed on a change, given to late joiners, limited to the loadout,
/// taken off by a script's removal, and forgotten when their player leaves.
#[test]
fn long_guns_on_the_back_follow_the_loadout_and_reach_joiners() {
    let mut a = Arena::new(Config::default(), &["ann", "bob"]);
    a.w.loss = 0.1;
    let ann = a.id(0);
    // A game that never reports its loadout: a script's gift doesn't hide what it picked up, its removal does.
    let change = |a: &mut Arena, c| assert!(a.w.server.change_weapons(a.id(1), c));
    use revived_server::weapons::WeaponChange as C;
    let bob = a.id(1);
    a.w.clients[1].link.send_event(Event::BackWeapons { id: 0, weapons: vec![0x55, 0x66] });
    a.run(20);
    change(&mut a, C::Give { weapon: 0x11, ammo: 9, in_hand: false });
    assert_eq!(a.w.server.back_weapons(bob), [0x55, 0x66]);
    change(&mut a, C::Remove { weapon: 0x55 });
    assert_eq!(a.w.server.back_weapons(bob), [0x66]);
    // Taken and given back before its game looked: it sees no change and reports nothing, so the server shows it again.
    change(&mut a, C::RemoveAll);
    assert!(a.w.server.back_weapons(bob).is_empty());
    change(&mut a, C::Give { weapon: 0x66, ammo: 9, in_hand: false });
    assert_eq!(a.w.server.back_weapons(bob), [0x66]);
    // Taken for good: a late report of the old list doesn't bring it back, finding one later does.
    change(&mut a, C::RemoveAll);
    for (list, shown) in [(vec![0x55, 0x66], vec![]), (vec![], vec![]), (vec![0x66], vec![0x66])] {
        a.w.clients[1].link.send_event(Event::BackWeapons { id: 0, weapons: list });
        a.run(20);
        assert_eq!(a.w.server.back_weapons(bob), shown);
    }
    let backs = |a: &Arena, ci: usize| -> Vec<Vec<u32>> {
        a.w.clients[ci].events.iter().filter_map(|e| match e {
            LinkEvent::Event(Event::BackWeapons { id, weapons }) if *id == ann => Some(weapons.clone()),
            _ => None,
        }).collect()
    };
    a.w.clients[0].link.send_event(Event::Loadout { rev: 0, current: 0x77, weapons: vec![(0x77, 30), (0x88, 5), (0x99, 1)] });
    a.run(10);
    a.w.clients[0].link.send_event(Event::BackWeapons { id: 0, weapons: vec![0x77, 0x88] });
    a.run(20);
    a.w.clients[0].link.send_event(Event::BackWeapons { id: 0, weapons: vec![0x77, 0x88] });
    a.run(20);
    assert_eq!(backs(&a, 1), [vec![0x77, 0x88]], "told once");
    assert!(backs(&a, 0).is_empty(), "not to its player");
    // A gun the loadout doesn't hold isn't shown.
    a.w.clients[0].link.send_event(Event::BackWeapons { id: 0, weapons: vec![0x88, 0x123] });
    a.run(20);
    assert_eq!(a.w.server.back_weapons(ann), [0x88]);
    // It comes back once the loadout holds it.
    a.w.clients[0].link.send_event(Event::BackWeapons { id: 0, weapons: vec![0x88, 0x123] });
    a.w.clients[0].link.send_event(Event::Loadout { rev: 0, current: 0x77, weapons: vec![(0x77, 1), (0x88, 5), (0x123, 1)] });
    a.run(20);
    assert_eq!(a.w.server.back_weapons(ann), [0x88, 0x123]);
    a.w.clients[0].link.send_event(Event::BackWeapons { id: 0, weapons: vec![0x88] });
    a.run(20);
    a.w.add(cfg("cat", ""));
    a.games.push(Game::default());
    a.run(60);
    assert_eq!(backs(&a, 2), [vec![0x88]], "a late joiner");
    a.w.server.change_weapons(ann, revived_server::weapons::WeaponChange::Remove { weapon: 0x88 });
    a.run(20);
    assert_eq!((backs(&a, 1).last().unwrap().len(), backs(&a, 2).last().unwrap().len()), (0, 0));
    assert!(a.w.server.back_weapons(ann).is_empty());
    // Bob in another routing bucket hears nothing until ann comes there too.
    let (bob, heard) = (a.id(1), backs(&a, 1).len());
    assert!(a.w.server.set_player_bucket(bob, 1, 60_000_000));
    a.run(20);
    a.w.clients[0].link.send_event(Event::BackWeapons { id: 0, weapons: vec![0x77] });
    a.run(20);
    assert_eq!((backs(&a, 1).len(), backs(&a, 2).last().unwrap().clone()), (heard, vec![0x77]));
    assert!(a.w.server.set_player_bucket(ann, 1, 61_000_000));
    a.run(20);
    assert_eq!(backs(&a, 1)[heard..], [vec![0x77]]);
}

const RULES: &str = r#"
AddEventHandler('weaponDamageEvent', function(sender, data)
    print('damage', sender, source, data.hitGlobalId, data.weaponDamage, data.weaponType == GetHashKey('weapon_blocked'),
        data.willKill, data.silenced, GetEntityHealth(GetPlayerPed(data.hitGlobalId)))
    if data.weaponType == GetHashKey('weapon_blocked') then CancelEvent() end
end)
AddEventHandler('explosionEvent', function(sender, ev)
    print('boom', sender, ev.explosionType, ev.posX, ev.isAudible)
    if ev.posX > 500.0 then CancelEvent() end
end)
AddEventHandler('startProjectileEvent', function(sender, ev)
    print('projectile', sender, ev.weaponHash, ev.projectileHash)
end)
AddEventHandler('sixm:playerDied', function(killer, weapon)
    print('died', source, killer, weapon)
end)
RegisterCommand('arm', function(_, args)
    local ped = GetPlayerPed(args[1])
    GiveWeaponToPed(ped, GetHashKey('weapon_pistol'), 50, false, true)
    GiveWeaponToPed(ped, 'weapon_knife', 0, false, false)
    print('armed', GetSelectedPedWeapon(ped) == GetHashKey('weapon_pistol'))
    SetPedArmour(ped, 60)
end)
RegisterCommand('disarm', function(_, args)
    local ped = GetPlayerPed(args[1])
    RemoveWeaponFromPed(ped, GetHashKey('weapon_pistol'))
    print('disarmed', GetSelectedPedWeapon(ped))
end)
RegisterCommand('look', function(_, args)
    local ped = GetPlayerPed(args[1])
    print('look', GetEntityHealth(ped), GetEntityMaxHealth(ped), GetPedArmour(ped), GetPedCauseOfDeath(ped),
        GetPedSourceOfDeath(ped) == GetPlayerPed(args[2]), NetworkGetEntityFromNetworkId(tonumber(args[1])) == ped)
end)
"#;

fn scripted(name: &str) -> (Arena, Console<LuaRuntime>, Scripting) {
    let dir = std::env::temp_dir().join(format!("sixm-weapons-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let res = dir.join("resources/rules");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), RULES).unwrap();
    let root = dir.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
    assert_eq!(console.run(Source::Console, "ensure rules"), ["started rules"]);
    let mut a = Arena::new(Config::default(), &["ann", "bob"]);
    let s = Scripting::attach(&mut a.w.server);
    for l in std::mem::take(&mut a.w.server.log) {
        s.player_event(&mut console, &l);
    }
    (a, console, s)
}

fn pump(a: &mut Arena, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..steps {
        a.step();
        for l in std::mem::take(&mut a.w.server.log) {
            s.player_event(console, &l);
        }
        out.extend(s.pump(console, &mut a.w.server, Some(a.w.now / 1000)));
    }
    out.extend(console.resources.as_mut().unwrap().runtime_mut().take_log().into_iter().map(|l| l.text));
    out
}

fn lines<'a>(log: &'a [String], word: &str) -> Vec<&'a str> {
    log.iter().filter(|l| l.contains(word)).map(|l| l.as_str()).collect()
}

/// `weaponDamageEvent` sees each hit before it lands and `CancelEvent` stops it; `explosionEvent` and
/// `startProjectileEvent` likewise; deaths reach scripts with their killer.
#[test]
fn scripts_see_and_cancel_damage_and_explosions() {
    let (mut a, mut console, mut s) = scripted("cancel");
    let (ann, bob) = (a.id(0), a.id(1));
    a.hit(0, 1, 40, sixm_lua::hash_key(b"weapon_blocked") as u32, hit_flags::SILENCED);
    let log = pump(&mut a, &mut console, &mut s, 8);
    let dmg = lines(&log, "damage");
    assert_eq!(dmg.len(), 1, "{log:?}");
    assert!(dmg[0].ends_with(&format!("damage\t{ann}\t{ann}\t{bob}\t40\ttrue\tfalse\ttrue\t200")), "{}", dmg[0]);
    assert_eq!(a.w.server.fighter(bob).unwrap().health, MAX_HEALTH, "canceled: no damage");
    assert_eq!(a.w.server.weapon_stats().canceled, 1);
    assert!(!a.w.clients[1].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::Hit { .. }))), "nor a reaction");
    // Another weapon goes through.
    a.hit(0, 1, 40, sixm_lua::hash_key(b"weapon_pistol") as u32, 0);
    let log = pump(&mut a, &mut console, &mut s, 8);
    assert_eq!(lines(&log, "damage").len(), 1);
    assert_eq!(a.w.server.fighter(bob).unwrap().health, MAX_HEALTH - 40);
    assert!(a.w.clients[1].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::Hit { damage: 40, .. }))));
    // Explosions: one inside the no-explosion zone is canceled, one outside is relayed.
    for x in [900.0, 5.0] {
        a.w.clients[0].link.send_event(Event::Explosion { id: 0, kind: 2, pos: [x, 0.0, 10.0], scale: 1.0, shake: 0.5, flags: 1, owner: 0 });
    }
    a.w.clients[0].link.send_event(Event::Projectile { id: 0, weapon: 9, model: 10, origin: [0.0, 0.0, 11.0], vel: [0.0, 20.0, 5.0] });
    let log = pump(&mut a, &mut console, &mut s, 8);
    assert_eq!(lines(&log, "boom").len(), 2, "{log:?}");
    assert_eq!(lines(&log, "projectile").len(), 1, "{log:?}");
    let booms: Vec<[f64; 3]> = a.w.clients[1].events.iter().filter_map(|e| match e {
        LinkEvent::Event(Event::Explosion { pos, .. }) => Some(*pos),
        _ => None,
    }).collect();
    assert_eq!(booms, vec![[5.0, 0.0, 10.0]]);
    assert!(a.w.clients[1].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::Projectile { weapon: 9, .. }))));
    // A kill reaches scripts, and the natives read it.
    a.hit(0, 1, 250, 0x5151, 0);
    let log = pump(&mut a, &mut console, &mut s, 8);
    assert!(lines(&log, "died").iter().any(|l| l.ends_with(&format!("died\t{bob}\t{ann}\t{}", 0x5151))), "{log:?}");
    console.run(Source::Console, &format!("look {bob} {ann}"));
    let log = pump(&mut a, &mut console, &mut s, 2);
    assert!(lines(&log, "look").iter().any(|l| l.ends_with(&format!("look\t0\t200\t0\t{}\ttrue\ttrue", 0x5151))), "{log:?}");
}

/// Two games that both had an explosion (a car of the traffic they share) both report it: scripts and the others hear
/// of it once, and of each player's own ones every time.
#[test]
fn an_explosion_two_games_report_is_told_once() {
    let mut a = Arena::new(Config::default(), &["ann", "bob", "cid"]);
    a.run(10);
    let boom = |x: f64| Event::Explosion { id: 0, kind: 7, pos: [x, 0.0, 10.0], scale: 1.0, shake: 1.0, flags: 1, owner: 0 };
    a.w.clients[0].link.send_event(boom(20.0));
    a.w.clients[1].link.send_event(boom(21.0));
    // Two grenades of one player side by side are two.
    a.w.clients[0].link.send_event(boom(60.0));
    a.w.clients[0].link.send_event(boom(61.0));
    a.run(20);
    let seen: Vec<f64> = a.w.clients[2].events.iter().filter_map(|e| match e {
        LinkEvent::Event(Event::Explosion { pos, .. }) => Some(pos[0]),
        _ => None,
    }).collect();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert_eq!(seen.iter().filter(|x| **x < 30.0).count(), 1, "{seen:?}");
    let s = a.w.server.weapon_stats();
    assert_eq!((s.explosions_relayed, s.explosions_same, s.explosions_dropped), (3, 1, 0));
}

/// `GiveWeaponToPed`, `RemoveWeaponFromPed` and `SetPedArmour` reach the player's game and the server's rules.
#[test]
fn scripts_give_and_remove_weapons() {
    let (mut a, mut console, mut s) = scripted("give");
    let ann = a.id(0);
    a.w.clients[0].link.send_event(Event::Loadout { rev: 0, current: 0, weapons: vec![] });
    pump(&mut a, &mut console, &mut s, 2);
    console.run(Source::Console, &format!("arm {ann}"));
    let log = pump(&mut a, &mut console, &mut s, 6);
    assert!(lines(&log, "armed").iter().any(|l| l.ends_with("armed\ttrue")), "{log:?}");
    let pistol = sixm_lua::hash_key(b"weapon_pistol") as u32;
    let knife = sixm_lua::hash_key(b"weapon_knife") as u32;
    let f = a.w.server.fighter(ann).unwrap().clone();
    let l = f.loadout.clone().unwrap();
    assert_eq!((l.current, l.weapons.get(&pistol), l.weapons.get(&knife), f.armor), (pistol, Some(&50), Some(&0), 60));
    let heard = a.w.clients[0].events.iter().rev().find_map(|e| match e {
        LinkEvent::Event(Event::Loadout { current, weapons, .. }) => Some((*current, weapons.len())),
        _ => None,
    });
    assert_eq!(heard, Some((pistol, 2)));
    assert_eq!(a.games[0].armor, 60, "the game took the armor");
    console.run(Source::Console, &format!("disarm {ann}"));
    let log = pump(&mut a, &mut console, &mut s, 6);
    assert!(lines(&log, "disarmed").iter().any(|l| l.ends_with("disarmed\t0")), "{log:?}");
    assert!(!a.w.server.fighter(ann).unwrap().loadout.as_ref().unwrap().weapons.contains_key(&pistol));
}

/// A pump given no clock (the console's) still dates a death by the server's clock, so the respawn delay holds.
#[test]
fn a_death_resolved_without_a_clock_still_waits_out_the_delay() {
    let (mut a, mut console, mut s) = scripted("clockless");
    let bob = a.id(1);
    a.hit(0, 1, 250, 1, 0);
    for _ in 0..8 {
        a.step();
        s.pump(&mut console, &mut a.w.server, None);
    }
    assert!(!a.w.server.fighter(bob).unwrap().alive());
    let died = a.w.server.fighter(bob).unwrap().dead_since.unwrap();
    assert!(died > 1_000_000, "dated by the server clock, not 0: {died}");
    a.w.clients[1].link.send_event(Event::Respawn { id: 0, pos: [0.0; 3], heading: 0.0 });
    pump(&mut a, &mut console, &mut s, 6);
    assert!(!a.w.server.fighter(bob).unwrap().alive(), "5 s haven't passed");
    assert_eq!(a.w.server.weapon_stats().respawns_refused, 1);
}

#[test]
fn same_slot_restart_does_not_acknowledge_health_until_applied() {
    let mut a = Arena::new(Config::default(), &["ann", "bob"]);
    let bob = a.id(1);
    a.hit(0, 1, 30, 0x2222, 0);
    a.run(10);
    a.w.server.change_weapons(bob, revived_server::weapons::WeaponChange::SetArmor { armor: 25 });
    a.run(10);
    let fighter = a.w.server.fighter(bob).unwrap();
    assert_eq!((fighter.health, fighter.armor), (170, 25));

    a.w.clients[1].link = ClientLink::new(cfg("bob", ""));
    a.w.clients[1].events.clear();
    // Do not use Arena::step: its mock automatically acknowledges received Health.
    let moved = [30.0, 4.0, 10.0];
    for _ in 0..10 {
        a.w.step(|ci, _| (ci == 1).then_some(PlayerState {
            pos: moved, health: MAX_HEALTH, armor: 0, ..Default::default()
        }));
    }
    assert_eq!(a.id(1), bob);
    let state = a.w.server.states().into_iter().find(|(id, _, _, _)| *id == bob).unwrap().3;
    assert_eq!(state.pos, moved, "an unacknowledged state still updates motion");
    let fighter = a.w.server.fighter(bob).unwrap();
    assert_eq!((fighter.health, fighter.armor), (170, 25), "pre-application state must not overwrite health");

    let (health, armor, rev) = a.w.clients[1].events.iter().rev().find_map(|e| match e {
        LinkEvent::Event(Event::Health { id, health, armor, rev }) if *id == bob => Some((*health, *armor, *rev)),
        _ => None,
    }).expect("restart restores its own authoritative Health");
    assert_eq!((health, armor, rev), (170, 25, 0));
    a.games[1].health = health;
    a.games[1].armor = armor;
    a.w.clients[1].link.health_applied(rev);
    let game = a.games[1];
    for _ in 0..3 {
        a.w.step(|ci, _| (ci == 1).then_some(PlayerState {
            pos: moved, health: game.health - 9, armor: game.armor, ..Default::default()
        }));
    }
    let fighter = a.w.server.fighter(bob).unwrap();
    assert_eq!((fighter.health, fighter.armor), (161, 25), "post-application health is accepted");
}

