//! SixM v0.2 (protocol 18): explosions, fires and particle effects with real links: protocol 11 builds are
//! refused; players' fires are numbered by the server, reach everyone (also players who come later, under loss)
//! and go out with their starter; looped effects are replayed and stopped; floods, far fires and blocked
//! explosion types are dropped and found by the `explosions` cheat check; scripts cancel `fireEvent` and
//! `ptFxEvent`, and server scripts make explosions and fires of their own.

use super::*;
use revived_net::proto::effects::ptfx_flags;
use revived_net::proto::{explosion_flags, Message, Packet, PROTO};
use revived_server::anticheat::Check;
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

fn world(names: &[&str]) -> World {
    let mut w = World::new(Config::default());
    for n in names {
        w.add(cfg(n, ""));
    }
    w.run(10);
    w
}

fn fires_seen(c: &Client) -> Vec<(u8, u32, u16)> {
    c.events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(Event::Fire { id, fire, handle, .. }) => Some((*id, *fire, *handle)),
            _ => None,
        })
        .collect()
}

fn outs_seen(c: &Client) -> Vec<(u8, u32, u16)> {
    c.events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(Event::FireOut { id, fire, handle }) => Some((*id, *fire, *handle)),
            _ => None,
        })
        .collect()
}

fn count(c: &Client, f: impl Fn(&Event) -> bool) -> usize {
    c.events.iter().filter(|e| matches!(e, LinkEvent::Event(ev) if f(ev))).count()
}

/// The walker of client `ci` (session.rs) is near x = ci * 100 at the start.
fn near(ci: usize) -> [f64; 3] {
    [ci as f64 * 100.0 + 2.0, 1.0, 10.0]
}

fn ptfx(handle: u16, pos: [f64; 3], flags: u8) -> Event {
    Event::Ptfx { id: 0, handle, asset: 0xAA, effect: 0xBB, pos, rot: [0.0; 3], scale: 1.0, entity: 0, axis: 0, flags }
}

/// A protocol 11 build (boats, aircraft and trains, before effects) is refused in its own version, naming both protocols.
#[test]
fn a_protocol_11_build_is_refused() {
    assert!(PROTO >= 18);
    let mut w = World::new(Config::default());
    let hello = Packet {
        header: Default::default(),
        events: vec![],
        msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [7; 32] },
    };
    let mut bytes = hello.encode().unwrap();
    bytes[4..6].copy_from_slice(&11u16.to_le_bytes());
    assert!(Packet::decode(&bytes).is_err());
    let m = Packet::decode_mismatched(&bytes).unwrap();
    let Message::Hello { version, .. } = m.msg else { unreachable!() };
    let answer = w.server.refuse_mismatched(addr(90), m.proto, version).unwrap();
    assert_eq!(Packet::peek_proto(&answer), Ok(11));
    let Message::Refuse { reason, text } = Packet::decode_mismatched(&answer).unwrap().msg else { panic!() };
    assert_eq!(reason, RefuseReason::WrongVersion);
    assert!(text.contains(&format!("protocol {PROTO}")) && text.contains("protocol 11"), "{text}");
}

/// Under 20 % loss with reordering, a player's fire reaches everyone once with the server's number (its starter
/// too, to bind it), a player who joins later hears it, removing it puts it out everywhere, and a fire whose
/// starter leaves goes out.
#[test]
fn fires_reach_everyone_and_late_joiners_and_go_out_with_their_starter() {
    let mut w = world(&["ann", "bob"]);
    w.loss = 0.2;
    let ann = w.clients[0].link.player_id().unwrap();
    w.clients[0].link.send_event(Event::Fire { id: 0, fire: 0, handle: 5, pos: near(0), children: 4, gas: true });
    w.clients[0].link.send_event(Event::Fire { id: 0, fire: 0, handle: 6, pos: near(0), children: 0, gas: false });
    w.run(60);
    let fires = w.server.fires(0);
    assert_eq!(fires.len(), 2);
    let (f5, _) = fires.iter().find(|(_, f)| f.handle == 5).unwrap().clone();
    for ci in 0..2 {
        let mut seen = fires_seen(&w.clients[ci]);
        seen.sort();
        assert_eq!(seen.len(), 2, "client {ci}: each fire exactly once: {seen:?}");
        assert!(seen.contains(&(ann, f5, 5)));
    }
    // A late joiner hears both.
    let cara = w.add(cfg("cara", ""));
    w.run(60);
    assert_eq!(fires_seen(&w.clients[cara]).len(), 2);
    // Ann removes one: everyone else hears it.
    w.clients[0].link.send_event(Event::FireOut { id: 0, fire: 0, handle: 5 });
    w.run(60);
    assert_eq!(w.server.fires(0).len(), 1);
    for ci in [1, cara] {
        assert_eq!(outs_seen(&w.clients[ci]), [(ann, f5, 5)], "client {ci}");
    }
    // Ann leaves: her other fire goes out for the others.
    w.loss = 0.0;
    let bye = w.clients[0].link.bye();
    let from = w.clients[0].addr;
    w.put(None, from, bye);
    w.run(1);
    w.clients[0].cut = true;
    w.run(20);
    assert!(w.server.fires(0).is_empty());
    assert_eq!(outs_seen(&w.clients[1]).len(), 2);
    let s = w.server.effect_stats();
    assert_eq!((s.fires_started, s.fires_out), (2, 2));
}

/// Fires far from their starter, past the per-player cap or too fast, explosions of a blocked type and effect
/// floods are dropped: the starter's fire is put out in its own game, and the `explosions` check names it.
#[test]
fn floods_far_fires_and_blocked_explosions_are_dropped_and_found() {
    let mut c = Config::default();
    c.anticheat.set("ac_blocked_explosions", "38").unwrap();
    let mut w = World::new(c);
    w.add(cfg("ann", ""));
    w.add(cfg("bob", ""));
    w.run(10);
    // A blocked explosion type is dropped and found (a check reports a player at most every 2 s: wait between).
    w.clients[0].link.send_event(Event::Explosion { id: 0, kind: 38, pos: near(0), scale: 1.0, shake: 0.0, flags: 0, owner: 0 });
    w.clients[0].link.send_event(Event::Explosion { id: 0, kind: 2, pos: near(0), scale: 1.0, shake: 0.0, flags: 0, owner: 0 });
    w.run(10);
    let kinds: Vec<u16> = w.clients[1].events.iter().filter_map(|e| match e {
        LinkEvent::Event(Event::Explosion { kind, .. }) => Some(*kind),
        _ => None,
    }).collect();
    assert_eq!(kinds, [2], "the blocked type isn't relayed");
    let found = w.server.take_cheats();
    assert!(found.iter().any(|f| f.check == Check::Explosions && f.detail.contains("blocked explosion type 38")), "{found:?}");
    w.run(45);
    // A fire 5 km away.
    let ann = w.clients[0].link.player_id().unwrap();
    w.clients[0].link.send_event(Event::Fire { id: 0, fire: 0, handle: 1, pos: [5000.0, 0.0, 10.0], children: 0, gas: false });
    w.run(10);
    assert!(w.server.fires(0).is_empty());
    assert_eq!(outs_seen(&w.clients[0]), [(ann, 0, 1)], "put out in its starter's game");
    let found = w.server.take_cheats();
    assert!(found.iter().any(|f| f.check == Check::Explosions && f.detail.contains("more than 300 m away")), "{found:?}");
    w.run(45);
    // Floods: only a burst gets through.
    for h in 2..30u16 {
        w.clients[0].link.send_event(Event::Fire { id: 0, fire: 0, handle: h, pos: near(0), children: 0, gas: false });
    }
    for h in 100..150u16 {
        w.clients[0].link.send_event(ptfx(h, near(0), 0));
    }
    w.run(40);
    let held = w.server.fires(0).len();
    assert!((1..=16).contains(&held), "the burst and the per-player cap: {held}");
    let relayed = count(&w.clients[1], |e| matches!(e, Event::Ptfx { .. }));
    assert!((1..50).contains(&relayed), "some dropped: {relayed}");
    assert!(w.server.take_cheats().iter().any(|f| f.check == Check::Explosions && f.detail.contains("faster than")));
    assert!(w.server.effect_stats().ptfx_dropped > 0 && w.server.effect_stats().fires_dropped > 0);
}

/// Looped effects are relayed to everyone in the world, replayed to a player who joins, and stopped by a
/// `PtfxStop` or their owner moving to another world (which also forgets this world's fires and effects).
#[test]
fn looped_effects_are_replayed_and_stopped() {
    let mut w = world(&["ann", "bob"]);
    let ann = w.clients[0].link.player_id().unwrap();
    w.clients[0].link.send_event(ptfx(1, near(0), ptfx_flags::LOOPED));
    w.clients[0].link.send_event(ptfx(2, near(0), ptfx_flags::LOOPED));
    w.clients[0].link.send_event(ptfx(3, near(0), 0));
    w.clients[1].link.send_event(Event::Fire { id: 0, fire: 0, handle: 1, pos: near(1), children: 0, gas: false });
    w.run(20);
    assert_eq!(count(&w.clients[1], |e| matches!(e, Event::Ptfx { .. })), 3);
    assert_eq!(count(&w.clients[0], |e| matches!(e, Event::Ptfx { .. })), 0, "not echoed");
    assert_eq!(w.server.effect_loops(0).len(), 2);
    let cara = w.add(cfg("cara", ""));
    w.run(20);
    assert_eq!(count(&w.clients[cara], |e| matches!(e, Event::Ptfx { flags, .. } if flags & ptfx_flags::LOOPED != 0)), 2, "the loops, not the one-shot");
    w.clients[0].link.send_event(Event::PtfxStop { id: 0, handle: 1 });
    w.run(20);
    assert_eq!(count(&w.clients[1], |e| matches!(e, Event::PtfxStop { id, handle: 1 } if *id == ann)), 1);
    // Ann moves to bucket 3: her loop stops here, and she forgets bob's fire.
    assert!(w.server.set_player_bucket(ann, 3, w.now));
    w.run(20);
    assert!(w.server.effect_loops(0).is_empty());
    assert_eq!(count(&w.clients[1], |e| matches!(e, Event::PtfxStop { handle: 2, .. })), 1);
    assert_eq!(count(&w.clients[0], |e| matches!(e, Event::FireOut { .. })), 1, "{:?}", outs_seen(&w.clients[0]));
}

const RULES: &str = r#"
AddEventHandler('fireEvent', function(sender, fires)
    local f = fires[1]
    print('fire', sender, #fires, f.maxChildren, f.isGasFire, math.floor(f.posX))
    if f.isGasFire then CancelEvent() end
end)
AddEventHandler('ptFxEvent', function(sender, ev)
    print('ptfx', sender, ev.effectHash == GetHashKey('blocked_fx'), ev.isOnEntity, ev.entityNetId, ev.offsetZ, ev.scale)
    if ev.effectHash == GetHashKey('blocked_fx') then CancelEvent() end
end)
AddEventHandler('explosionEvent', function(sender, ev)
    if not IsPlayerAceAllowed(sender, 'boom.allowed') then CancelEvent() end
end)
RegisterCommand('boom', function(_, args)
    AddExplosion(tonumber(args[1]), 0.0, 10.0, 2, 1.0, true, false, 0.5)
    AddOwnedExplosion(GetPlayerPed(args[2]), 0.0, 0.0, 10.0, 5, 1.0, false, false, 0.0)
end)
RegisterCommand('burn', function()
    camp = StartScriptFire(50.0, 0.0, 10.0, 3, false)
    other = StartScriptFire(60.0, 0.0, 10.0, 0, true)
    print('burning', camp > 0, other > 0)
end)
RegisterCommand('douse', function() RemoveScriptFire(camp) end)
RegisterCommand('clear', function() StopFireInRange(60.0, 0.0, 10.0, 5.0) end)
"#;

fn scripted(name: &str) -> (World, Console<LuaRuntime>, Scripting) {
    let dir = std::env::temp_dir().join(format!("sixm-effects-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let res = dir.join("resources/rules");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), RULES).unwrap();
    let root = dir.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
    assert_eq!(console.run(Source::Console, "ensure rules"), ["started rules"]);
    let mut w = world(&["ann", "bob"]);
    let s = Scripting::attach(&mut w.server);
    for l in std::mem::take(&mut w.server.log) {
        s.player_event(&mut console, &l);
    }
    (w, console, s)
}

fn pump(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..steps {
        w.run(1);
        for l in std::mem::take(&mut w.server.log) {
            s.player_event(console, &l);
        }
        out.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
    }
    out.extend(console.resources.as_mut().unwrap().runtime_mut().take_log().into_iter().map(|l| l.text));
    out
}

fn lines<'a>(log: &'a [String], word: &str) -> Vec<&'a str> {
    log.iter().filter(|l| l.contains(word)).map(|l| l.as_str()).collect()
}

/// `fireEvent` and `ptFxEvent` see players' fires and effects before they spread, with FiveM's field names, and
/// `CancelEvent` stops them (a canceled fire goes out in its starter's game); `explosionEvent` can gate on ACE.
#[test]
fn scripts_see_and_cancel_fires_effects_and_explosions() {
    let (mut w, mut console, mut s) = scripted("cancel");
    let ann = w.clients[0].link.player_id().unwrap();
    w.clients[0].link.send_event(Event::Fire { id: 0, fire: 0, handle: 1, pos: near(0), children: 4, gas: false });
    w.clients[0].link.send_event(Event::Fire { id: 0, fire: 0, handle: 2, pos: near(0), children: 0, gas: true });
    w.clients[0].link.send_event(Event::Ptfx { id: 0, handle: 3, asset: 1, effect: sixm_lua::hash_key(b"blocked_fx") as u32, pos: [0.0, 0.0, 1.0], rot: [0.0; 3], scale: 2.0, entity: u32::from(ann), axis: 0, flags: ptfx_flags::ON_ENTITY });
    w.clients[0].link.send_event(ptfx(4, near(0), 0));
    w.clients[0].link.send_event(Event::Explosion { id: 0, kind: 2, pos: near(0), scale: 1.0, shake: 0.0, flags: 0, owner: 0 });
    let log = pump(&mut w, &mut console, &mut s, 10);
    let fires = lines(&log, "fire\t");
    assert_eq!(fires.len(), 2, "{log:?}");
    assert!(fires[0].ends_with(&format!("fire\t{ann}\t1\t4\tfalse\t2")), "{}", fires[0]);
    let fx = lines(&log, "ptfx");
    assert!(fx[0].ends_with(&format!("ptfx\t{ann}\ttrue\ttrue\t{ann}\t1.0\t2.0")), "{fx:?}");
    assert_eq!(fx.len(), 2);
    assert_eq!(w.server.fires(0).len(), 1, "the gas fire was canceled");
    assert!(outs_seen(&w.clients[0]).contains(&(ann, 0, 2)), "and put out in ann's game");
    assert_eq!(fires_seen(&w.clients[1]).len(), 1);
    assert_eq!(count(&w.clients[1], |e| matches!(e, Event::Ptfx { .. })), 1, "the blocked effect isn't relayed");
    assert_eq!(count(&w.clients[1], |e| matches!(e, Event::Explosion { .. })), 0, "no ACE: canceled");
}

/// Server scripts' explosions reach players near them with the SERVER flag (an owned one names its owner), their
/// fires burn for everyone until removed or cleared, and stopping the resource puts the rest out.
#[test]
fn server_scripts_make_explosions_and_fires() {
    let (mut w, mut console, mut s) = scripted("server");
    let bob = w.clients[1].link.player_id().unwrap();
    console.run(Source::Console, &format!("boom 3000 {bob}"));
    console.run(Source::Console, "burn");
    let log = pump(&mut w, &mut console, &mut s, 10);
    assert!(lines(&log, "burning").iter().any(|l| l.ends_with("burning\ttrue\ttrue")), "{log:?}");
    let booms: Vec<(u8, u16, u8, u32)> = w.clients[0].events.iter().filter_map(|e| match e {
        LinkEvent::Event(Event::Explosion { id, kind, flags, owner, .. }) => Some((*id, *kind, *flags, *owner)),
        _ => None,
    }).collect();
    assert_eq!(booms, [(0, 5, explosion_flags::SERVER, u32::from(bob))], "the far one (x = 3000) isn't sent to ann");
    assert_eq!(w.server.effect_stats().server_explosions, 2);
    assert_eq!(w.server.fires(0).len(), 2);
    assert!(fires_seen(&w.clients[1]).iter().all(|(id, _, h)| *id == 0 && *h == 0));
    console.run(Source::Console, "douse");
    pump(&mut w, &mut console, &mut s, 5);
    assert_eq!(w.server.fires(0).len(), 1);
    console.run(Source::Console, "clear");
    pump(&mut w, &mut console, &mut s, 5);
    assert!(w.server.fires(0).is_empty());
    assert_eq!(count(&w.clients[1], |e| matches!(e, Event::FireClear { id: 0, .. })), 1);
    // A new fire goes out when its resource stops.
    console.run(Source::Console, "burn");
    pump(&mut w, &mut console, &mut s, 5);
    assert_eq!(w.server.fires(0).len(), 2);
    console.run(Source::Console, "stop rules");
    pump(&mut w, &mut console, &mut s, 5);
    assert!(w.server.fires(0).is_empty());
}

/// A player can't pass its explosion off as the server's: the server flag is stripped before the relay, so
/// other games show it without damage.
#[test]
fn players_cannot_mark_their_explosions_as_the_servers() {
    let mut w = world(&["ann", "bob"]);
    let flags = explosion_flags::SERVER | explosion_flags::AUDIBLE;
    w.clients[0].link.send_event(Event::Explosion { id: 0, kind: 2, pos: near(1), scale: 1.0, shake: 0.0, flags, owner: 0 });
    w.run(20);
    let seen: Vec<u8> = w.clients[1]
        .events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(Event::Explosion { flags, .. }) => Some(*flags),
            _ => None,
        })
        .collect();
    assert_eq!(seen, [explosion_flags::AUDIBLE]);
}

/// A player's effect on an entity plays only on its own ped, and its scale is capped for players.
#[test]
fn effects_on_other_players_and_huge_effects_are_refused() {
    let mut w = world(&["ann", "bob"]);
    let (ann, bob) = (w.clients[0].link.player_id().unwrap(), w.clients[1].link.player_id().unwrap());
    let on = |handle: u16, entity: u8, scale: f32| Event::Ptfx {
        id: 0, handle, asset: 0xAA, effect: 0xBB, pos: [0.0, 0.0, 1.0], rot: [0.0; 3], scale, entity: u32::from(entity), axis: 0,
        flags: ptfx_flags::ON_ENTITY | ptfx_flags::LOOPED,
    };
    w.clients[0].link.send_event(on(1, bob, 1.0));
    w.clients[0].link.send_event(on(2, ann, 50.0));
    w.clients[0].link.send_event(on(3, ann, 2.0));
    w.run(20);
    let got: Vec<u16> = w.clients[1]
        .events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(Event::Ptfx { handle, .. }) => Some(*handle),
            _ => None,
        })
        .collect();
    assert_eq!(got, [3]);
    assert_eq!(w.server.effect_loops(0), [(ann, 3)]);
}

/// A player's clear puts out only its own fires for the others; other players' fires keep burning.
#[test]
fn a_players_fire_clear_puts_out_only_its_own_fires() {
    let mut w = world(&["ann", "bob", "cara"]);
    let ann = w.clients[0].link.player_id().unwrap();
    w.clients[0].link.send_event(Event::Fire { id: 0, fire: 0, handle: 1, pos: [50.0, 0.0, 10.0], children: 0, gas: false });
    w.clients[1].link.send_event(Event::Fire { id: 0, fire: 0, handle: 1, pos: [52.0, 0.0, 10.0], children: 0, gas: false });
    w.run(20);
    assert_eq!(w.server.fires(0).len(), 2);
    w.clients[0].link.send_event(Event::FireClear { id: 0, pos: [51.0, 0.0, 10.0], radius: 10.0 });
    w.run(20);
    let left: Vec<u8> = w.server.fires(0).iter().map(|(_, f)| f.owner).collect();
    assert_ne!(left, [ann]);
    assert_eq!(left.len(), 1, "bob's fire burns on");
    assert_eq!(count(&w.clients[2], |e| matches!(e, Event::FireClear { .. })), 0);
    assert_eq!(count(&w.clients[2], |e| matches!(e, Event::FireOut { id, .. } if *id == ann)), 1);
}

/// A player moving to another bucket hears its own fires go out (the server no longer holds them), and a
/// restarted game's fires are gone for everyone while it hears the others' again.
#[test]
fn a_movers_fires_go_out_in_its_game_and_a_restart_replays_the_rest() {
    let mut w = world(&["ann", "bob"]);
    let ann = w.clients[0].link.player_id().unwrap();
    w.clients[0].link.send_event(Event::Fire { id: 0, fire: 0, handle: 4, pos: near(0), children: 0, gas: false });
    w.clients[1].link.send_event(Event::Fire { id: 0, fire: 0, handle: 9, pos: near(1), children: 0, gas: false });
    w.run(20);
    assert!(w.server.set_player_bucket(ann, 3, w.now));
    w.run(20);
    let outs = outs_seen(&w.clients[0]);
    assert!(outs.iter().any(|(id, fire, handle)| *id == ann && *fire != 0 && *handle == 4), "{outs:?}");
    assert_eq!(w.server.fires(0).len(), 1, "bob's");

    // Bob's game restarts: his fire goes out for everyone, and the new game hears nothing of its own.
    let bob = w.clients[1].link.player_id().unwrap();
    assert!(w.server.set_player_bucket(ann, 0, w.now));
    w.run(20);
    w.server.start_fire(0, [5.0, 0.0, 10.0], 0, false, w.now).unwrap();
    w.clients[1].link = ClientLink::new(cfg("bob", ""));
    w.clients[1].events.clear();
    w.run(40);
    let owners: Vec<u8> = w.server.fires(0).iter().map(|(_, f)| f.owner).collect();
    assert_eq!(owners, [0], "bob's old fire is out");
    assert!(count(&w.clients[0], |e| matches!(e, Event::FireOut { id, .. } if *id == bob)) >= 1);
    assert_eq!(fires_seen(&w.clients[1]).iter().filter(|(id, ..)| *id == 0).count(), 1, "the server's fire, replayed");
}
