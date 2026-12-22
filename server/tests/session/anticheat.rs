//! SixM v0.8: cheat detection with real links. Legitimate play over loss and reordering (walking, driving,
//! deaths and respawns, a world move, a restarted game) finds nothing; speed and teleport hacks, impossible health,
//! ungiven weapons, entity floods, blocked models and event floods are found, throttled, and logged, kicked or
//! banned as configured; ACE `anticheat.bypass.<check>` only logs.

use super::*;
use revived_net::proto::netevent::{split, ChunkHead};
use revived_net::proto::{flags, net_kind, VehicleState};
use revived_server::admin::Access;
use revived_server::anticheat::{enforce, Action, Check, Detection, Enforcer};
use revived_server::weapons::WeaponChange;

/// A world whose clients follow the server's `Health` (so their states carry the revision they applied).
struct Ring {
    w: World,
    read: Vec<usize>,
    enforcer: Enforcer,
    access: revived_server::admin::Shared,
    found: Vec<Detection>,
}

impl Ring {
    fn new(c: Config, names: &[&str]) -> Self {
        let mut w = World::new(c);
        let access = Access::default().shared();
        w.server.set_access(access.clone());
        for n in names {
            w.add(cfg(n, ""));
        }
        let mut r = Ring { read: vec![0; names.len()], w, enforcer: Enforcer::default(), access, found: Vec::new() };
        r.run(10, |_, _| None);
        r
    }

    fn id(&self, ci: usize) -> u8 {
        self.w.clients[ci].link.player_id().unwrap()
    }

    /// One step with these states, then the enforcer (nobody exempt unless `exempt` says so).
    fn step_with(&mut self, state: impl Fn(usize, u64) -> Option<PlayerState>, exempt: impl Fn(&str, &str) -> bool) {
        for ci in 0..self.w.clients.len() {
            let me = self.w.clients[ci].link.player_id();
            let mut applied = None;
            for e in &self.w.clients[ci].events[self.read[ci]..] {
                if let LinkEvent::Event(Event::Health { id, rev, .. }) = e {
                    if Some(*id) == me {
                        applied = Some(*rev);
                    }
                }
            }
            self.read[ci] = self.w.clients[ci].events.len();
            if let Some(rev) = applied {
                self.w.clients[ci].link.health_applied(rev);
            }
        }
        self.w.step(state);
        let now = self.w.now;
        let found = enforce(&mut self.w.server, &mut self.enforcer, &self.access, exempt, now);
        self.found.extend(found);
    }

    fn run(&mut self, steps: usize, state: impl Fn(usize, u64) -> Option<PlayerState> + Copy) {
        for _ in 0..steps {
            self.step_with(state, |_, _| false);
        }
    }

    fn checks(&self) -> Vec<(u8, Check)> {
        self.found.iter().map(|d| (d.id, d.check)).collect()
    }
}

/// Client `ci` walking a circle at `speed` m/s, full health.
fn circle(ci: usize, t: u64, speed: f64) -> PlayerState {
    let r = 20.0;
    let a = t as f64 / 1e6 * speed / r;
    PlayerState { pos: [ci as f64 * 200.0 + r * a.cos(), r * a.sin(), 30.0], health: 200, ..Default::default() }
}

#[test]
fn legitimate_play_finds_nothing() {
    let mut r = Ring::new(Config::default(), &["walker", "runner", "driver", "dier"]);
    r.w.loss = 0.15;
    r.w.reorder = true;
    // The dier: alive, then dead (its game says so, and stays down until the server brings it back), then
    // back 500 m away.
    #[derive(Clone, Copy, PartialEq)]
    enum Life { Alive, Dead, Back }
    let state = |life: Life| move |ci: usize, t: u64| {
        let mut s = match ci {
            0 => circle(ci, t, 1.5),
            1 => circle(ci, t, 8.0),
            2 => {
                let mut s = circle(ci, t, 45.0);
                s.set_vehicle(Some(VehicleState { model: 0xb779a091, ..Default::default() }));
                s
            }
            _ => circle(ci, t, 4.0),
        };
        if ci == 3 && life == Life::Dead {
            s.health = 0;
            s.set(flags::DEAD, true);
        }
        if ci == 3 && life == Life::Back {
            s.pos[0] += 500.0;
        }
        Some(s)
    };
    r.run(400, state(Life::Alive));
    r.run(40, state(Life::Dead));
    assert!(r.w.server.weapons.deaths >= 1, "the dier died");
    r.w.loss = 0.0;
    for _ in 0..140 {
        if r.w.server.weapons.respawns == 0 {
            r.w.clients[3].link.send_event(Event::Respawn { id: 0, pos: [1100.0, 0.0, 30.0], heading: 0.0 });
            r.step_with(state(Life::Dead), |_, _| false);
        } else {
            r.step_with(state(Life::Back), |_, _| false);
        }
    }
    assert_eq!(r.w.server.weapons.respawns, 1, "the dier came back");
    assert!(r.found.is_empty(), "{:#?}", r.found);
    // A script moves the runner to another world, far away; then its game restarts.
    let runner = r.id(1);
    assert!(r.w.server.set_player_bucket(runner, 3, r.w.now));
    let moved = |far: f64| move |ci: usize, t: u64| state(Life::Back)(ci, t).map(|mut s| { if ci == 1 { s.pos[0] += far; } s });
    r.run(20, moved(5000.0));
    assert!(r.found.is_empty(), "{:#?}", r.found);
    r.w.clients[1].link = ClientLink::new(cfg("runner", ""));
    r.run(20, moved(-5000.0));
    assert!(r.found.is_empty(), "{:#?}", r.found);
    // A server teleport the scripts asked for.
    assert!(r.w.server.allow_teleport(r.id(0)));
    r.run(40, |ci, t| moved(-5000.0)(ci, t).map(|mut s| { if ci == 0 { s.pos[1] += 3000.0; } s }));
    assert!(r.found.is_empty(), "{:#?}", r.found);
}

#[test]
fn teleports_and_speed_are_found_and_throttled() {
    let mut r = Ring::new(Config::default(), &["honest", "warp", "zoom"]);
    r.run(40, |ci, t| Some(circle(ci, t, 3.0)));
    assert!(r.found.is_empty());
    let (warp, zoom) = (r.id(1), r.id(2));
    // warp jumps 2 km every tick for 3 s; zoom runs at 70 m/s on foot.
    for _ in 0..60 {
        r.step_with(|ci, t| match ci {
            1 => Some(PlayerState { pos: [(t / TICK_US % 2) as f64 * 2000.0, 0.0, 30.0], health: 200, ..Default::default() }),
            2 => Some(PlayerState { pos: [t as f64 / 1e6 * 70.0, 500.0, 30.0], health: 200, ..Default::default() }),
            _ => Some(circle(ci, t, 3.0)),
        }, |_, _| false);
    }
    let found = r.checks();
    assert!(found.iter().all(|(id, _)| *id == warp || *id == zoom), "{found:?}");
    let warps = found.iter().filter(|f| **f == (warp, Check::Teleport)).count();
    // 60 jumps in 3 s: one report per 2 s, the rest counted in the next.
    assert!((1..=2).contains(&warps), "{found:?}");
    assert!(r.found.iter().any(|d| d.id == warp && d.detail.contains("more since the last report")) || warps == 1);
    assert!(found.contains(&(zoom, Check::Speed)), "{found:?}");
    assert!(r.found.iter().all(|d| d.action == Action::Log), "log by default");
    assert!(r.found[0].line().starts_with("anticheat: "));
}

#[test]
fn kick_and_ban_wait_for_strikes_and_exempt_players_are_only_logged() {
    let mut c = Config::default();
    c.anticheat.set("ac_teleport", "ban").unwrap();
    c.anticheat.set("ac_speed", "kick").unwrap();
    c.anticheat.set("ac_strikes", "2").unwrap();
    let mut r = Ring::new(c, &["admin", "warp", "zoom"]);
    r.run(20, |ci, t| Some(circle(ci, t, 3.0)));
    let (admin, warp, zoom) = (r.id(0), r.id(1), r.id(2));
    let jumpy = |ci: usize, t: u64| match ci {
        2 => Some(PlayerState { pos: [t as f64 / 1e6 * 90.0, 500.0, 30.0], health: 200, ..Default::default() }),
        _ => Some(PlayerState { pos: [ci as f64 * 300.0 + (t / TICK_US % 2) as f64 * 2000.0, 0.0, 30.0], health: 200, ..Default::default() }),
    };
    for _ in 0..140 {
        r.step_with(jumpy, |name, object| name == "admin" && object.starts_with("anticheat.bypass"));
    }
    let of = |id: u8| r.found.iter().filter(|d| d.id == id).cloned().collect::<Vec<_>>();
    // The admin warps too, but holds the bypass: logged only, still here.
    assert!(of(admin).len() >= 2 && of(admin).iter().all(|d| d.exempt && d.action == Action::Log), "{:?}", of(admin));
    assert!(r.w.server.player_names().iter().any(|(id, _)| *id == admin));
    // warp: logged once, banned on the second strike, and gone.
    let w = of(warp);
    assert_eq!(w.iter().map(|d| d.action).collect::<Vec<_>>(), vec![Action::Log, Action::Ban], "{w:?}");
    let ident = w[0].identifier.clone();
    assert!(ident.starts_with("sixm:"));
    assert!(r.access.lock().unwrap().bans().any(|b| b.identifier == ident && b.by == "anticheat"));
    assert!(!r.w.server.player_names().iter().any(|(id, _)| *id == warp));
    // zoom: kicked on its second speed finding.
    let z = of(zoom);
    assert_eq!(z.last().map(|d| (d.check, d.action)), Some((Check::Speed, Action::Kick)), "{z:?}");
    assert!(!r.w.server.player_names().iter().any(|(id, _)| *id == zoom));
    // The banned player's game hears it was kicked; coming back, it is refused.
    assert!(r.w.clients[1].events.iter().any(|e| matches!(e, LinkEvent::Closed(_))));
    r.w.clients[1].link = ClientLink::new(cfg("warp", ""));
    r.run(10, |ci, t| Some(circle(ci, t, 3.0)));
    assert!(r.w.clients[1].link.player_id().is_none(), "banned players can't come back");
}

#[test]
fn impossible_health_is_found() {
    let mut r = Ring::new(Config::default(), &["fine", "godly"]);
    r.run(20, |ci, t| Some(circle(ci, t, 2.0)));
    assert!(r.found.is_empty(), "{:?}", r.found);
    let godly = r.id(1);
    r.run(10, |ci, t| {
        let mut s = circle(ci, t, 2.0);
        if ci == 1 {
            s.health = 255;
            s.armor = 250;
        }
        Some(s)
    });
    assert_eq!(r.checks().first(), Some(&(godly, Check::Health)), "{:?}", r.found);
    assert!(r.found[0].detail.contains("255"));
    // health_strict: healing past regeneration is evidence too.
    let mut c = Config::default();
    c.health_strict = true;
    let mut r = Ring::new(c, &["shooter", "healer"]);
    r.run(10, |ci, t| Some(circle(ci, t, 2.0)));
    let healer = r.id(1);
    r.w.clients[0].link.send_event(Event::Hit { id: 0, target: healer, damage: 180, weapon: 0x1b06d571, component: 0, flags: 0, time_ms: 0 });
    r.run(10, |ci, t| {
        let mut s = circle(ci, t, 2.0);
        if ci == 1 {
            s.health = 20;
        }
        Some(s)
    });
    assert!(r.found.is_empty(), "{:?}", r.found);
    r.run(10, |ci, t| Some(circle(ci, t, 2.0))); // back at 200 at once
    assert_eq!(r.checks().first(), Some(&(healer, Check::Health)), "{:?}", r.found);
    assert!(r.found[0].detail.contains("regeneration"), "{:?}", r.found);
}

#[test]
fn only_a_server_kill_makes_coming_back_evidence() {
    let mut r = Ring::new(Config::default(), &["shooter", "laggy", "godly"]);
    r.run(10, |ci, t| Some(circle(ci, t, 2.0)));
    // laggy's game reports its own death, then shows it alive again before it hears the server's Death.
    let down = |ci: usize, t: u64| {
        let mut s = circle(ci, t, 2.0);
        if ci == 1 {
            s.health = 0;
            s.set(flags::DEAD, true);
        }
        Some(s)
    };
    r.run(3, down);
    assert_eq!(r.w.server.weapons.deaths, 1);
    r.run(20, |ci, t| Some(circle(ci, t, 2.0)));
    assert!(r.found.is_empty(), "{:?}", r.found);
    // godly is killed by the server and, having applied that, keeps saying it is alive.
    let godly = r.id(2);
    r.w.clients[0].link.send_event(Event::Hit { id: 0, target: godly, damage: 250, weapon: 0x1b06d571, component: 0, flags: 0, time_ms: 0 });
    r.run(20, |ci, t| Some(circle(ci, t, 2.0)));
    assert_eq!(r.checks(), vec![(godly, Check::Health)], "{:?}", r.found);
    assert!(r.found[0].detail.contains("came back to life"));
}

#[test]
fn weapons_the_server_never_gave_are_found_when_the_check_is_on() {
    let state = |ci: usize, t: u64| {
        let mut s = circle(ci, t, 2.0);
        s.weapon = if ci == 0 { 0xA271_9263 } else { 0x1b06d571 };
        Some(s)
    };
    // Off by default.
    let mut r = Ring::new(Config::default(), &["fists", "armed"]);
    r.run(20, state);
    assert!(r.found.is_empty());
    let mut c = Config::default();
    c.anticheat.set("ac_weapons", "log").unwrap();
    let mut r = Ring::new(c, &["fists", "armed", "given"]);
    let given = r.id(2);
    assert!(r.w.server.change_weapons(given, WeaponChange::Give { weapon: 0x1b06d571, ammo: 100, in_hand: true }));
    r.run(20, state);
    let armed = r.id(1);
    assert_eq!(r.checks(), vec![(armed, Check::Weapons)], "{:?}", r.found);
    assert!(r.found[0].detail.contains("1b06d571"));
    // Taken away, it is evidence again.
    assert!(r.w.server.change_weapons(given, WeaponChange::RemoveAll));
    r.run(5, state);
    assert!(r.checks().contains(&(given, Check::Weapons)));
}

#[test]
fn entity_floods_blocked_models_and_lockdowns_are_found() {
    let mut c = Config::default();
    c.anticheat.set("ac_blocked_models", "\"deadbeef\"").unwrap();
    let mut r = Ring::new(c, &["builder", "spammer", "tank"]);
    r.run(5, |ci, t| Some(circle(ci, t, 2.0)));
    // A builder networks 10 entities over 5 s: fine.
    for i in 0..100u16 {
        if i % 10 == 0 {
            r.w.clients[0].link.send_event(Event::NetCreate { req: i, kind: net_kind::VEHICLE, model: 0xC0DE, pos: [0.0, 0.0, 30.0] });
        }
        r.step_with(|ci, t| Some(circle(ci, t, 2.0)), |_, _| false);
    }
    assert!(r.found.is_empty(), "{:?}", r.found);
    // A spammer networks 60 at once; another spawns a blocked model.
    for i in 0..60u16 {
        r.w.clients[1].link.send_event(Event::NetCreate { req: i, kind: net_kind::VEHICLE, model: 0xC0DE, pos: [200.0, 0.0, 30.0] });
    }
    r.w.clients[2].link.send_event(Event::NetCreate { req: 1, kind: net_kind::VEHICLE, model: 0xDEADBEEF, pos: [400.0, 0.0, 30.0] });
    r.run(20, |ci, t| Some(circle(ci, t, 2.0)));
    let (spammer, tank) = (r.id(1), r.id(2));
    let found = r.checks();
    assert!(found.contains(&(spammer, Check::Entities)) && found.contains(&(tank, Check::Entities)), "{found:?}");
    assert!(r.found.iter().any(|d| d.detail.contains("deadbeef")));
    // Lockdown: creating at all is evidence.
    r.found.clear();
    r.w.server.set_lockdown(0, revived_server::routing::Lockdown::Strict);
    r.w.clients[0].link.send_event(Event::NetCreate { req: 200, kind: net_kind::VEHICLE, model: 0xC0DE, pos: [0.0, 0.0, 30.0] });
    r.run(10, |ci, t| Some(circle(ci, t, 2.0)));
    assert_eq!(r.checks(), vec![(r.id(0), Check::Entities)]);
    assert!(r.found[0].detail.contains("locked-down"));
}

#[test]
fn event_floods_and_broken_chunks_are_found() {
    let mut r = Ring::new(Config::default(), &["chatty", "flood", "broken"]);
    r.run(5, |ci, t| Some(circle(ci, t, 2.0)));
    // Five events a second for 5 s: within budget.
    for i in 0..100 {
        if i % 4 == 0 {
            for c in split("chat:say", &[0xc0]).unwrap() {
                r.w.clients[0].link.send_event(c);
            }
        }
        r.step_with(|ci, t| Some(circle(ci, t, 2.0)), |_, _| false);
    }
    let _ = r.w.server.take_script_events();
    assert!(r.found.is_empty(), "{:?}", r.found);
    for _ in 0..200 {
        for c in split("money:add", &[0xc0]).unwrap() {
            r.w.clients[1].link.send_event(c);
        }
    }
    r.w.clients[2].link.send_event(Event::ScriptEvent { head: ChunkHead::More, data: vec![1, 2, 3] });
    r.run(20, |ci, t| Some(circle(ci, t, 2.0)));
    let (flood, broken) = (r.id(1), r.id(2));
    let found = r.checks();
    assert!(found.contains(&(flood, Check::Events)) && found.contains(&(broken, Check::Events)), "{found:?}");
    assert!(found.iter().filter(|f| **f == (flood, Check::Events)).count() <= 2, "throttled: {found:?}");
    // From outside (the script runtime's unregistered events).
    r.found.clear();
    r.w.server.report_cheat(r.id(0), Check::Events, "sent unregistered network event \"x\"".into(), r.w.now);
    r.run(1, |ci, t| Some(circle(ci, t, 2.0)));
    assert_eq!(r.checks(), vec![(r.id(0), Check::Events)]);
}

#[test]
fn anticheat_off_finds_nothing() {
    let mut c = Config::default();
    c.anticheat.set("anticheat", "false").unwrap();
    let mut r = Ring::new(c, &["warp"]);
    r.run(40, |_, t| Some(PlayerState { pos: [(t / TICK_US % 2) as f64 * 2000.0, 0.0, 30.0], health: 255, ..Default::default() }));
    assert!(r.found.is_empty());
}
