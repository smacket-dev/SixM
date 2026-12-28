//! SixM v0.2 (protocol 18): client scripts' explosions, fires and particle effects against the mock game: what
//! the game shows, what goes to the server, what others' and the server's events do here, the fire and effect
//! counts scripts read, turned-off groups, cleanup when a resource stops, and the same natives from JavaScript.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::effects::{ptfx_axis, ptfx_flags};
use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{explosion_flags, Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{hash_key, ClientScripts, Feature, FxAt, Limits, MockHost, DEFAULT_PTFX_ASSET, LOCAL_PED};

fn deliver(c: &mut ClientScripts, name: &str, file: &str, src: &str) {
    let files = vec![(file.to_string(), src.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
    for blob in [&list, &files[0].1] {
        for ev in resource::split(blob) {
            c.on_link_event(&LinkEvent::Event(ev));
        }
    }
}

fn setup() -> (ClientScripts, Rc<RefCell<MockHost>>) {
    let host = Rc::new(RefCell::new(MockHost { player: Some(PlayerState { pos: [100.0, 200.0, 30.0], health: 200, ..Default::default() }), ..Default::default() }));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![(2, "other".into())] });
    let _ = c.tick(0);
    (c, host)
}

/// Events for the server, without the resource download's wants.
fn effects(out: Vec<Event>) -> Vec<Event> {
    out.into_iter().filter(|e| !matches!(e, Event::ResourceWant { .. })).collect()
}

fn h(s: &str) -> u32 {
    hash_key(s.as_bytes()) as u32
}

#[test]
fn another_players_explosion_is_no_bigger_than_the_games_own() {
    let ev = |id, flags| LinkEvent::Event(Event::Explosion { id, kind: 9000, pos: [0.0; 3], scale: 50.0, shake: 9.0, flags, owner: 0 });
    let (mut c, game) = setup();
    c.on_link_event(&ev(3, explosion_flags::AUDIBLE));
    c.on_link_event(&ev(0, explosion_flags::SERVER));
    let g = game.borrow();
    let got: Vec<_> = g.explosions.iter().map(|e| (e.kind, e.scale, e.shake, e.no_damage)).collect();
    assert_eq!(got, [(2, 1.0, 1.0, true), (9000, 50.0, 9.0, false)], "a server script's is taken as it is");
}

#[test]
fn a_scripts_explosion_shows_here_and_goes_to_the_server() {
    let (mut c, host) = setup();
    deliver(&mut c, "boom", "c.lua", r#"
        AddExplosion(110.0, 200.0, 30.0, 2, 1.5, true, false, 0.5)
        AddOwnedExplosion(PlayerPedId(), vector3(1.0, 2.0, 3.0).x, 2.0, 3.0, 7, 1.0, false, true, 0.0)
        print(pcall(AddExplosion, 'x', 0, 0, 1, 1.0, true, false, 1.0))
    "#);
    let log = c.take_log();
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(log[1].starts_with("[boom] false\t") && log[1].contains("coordinates must be numbers"), "{log:?}");
    let out = effects(c.tick(10));
    assert_eq!(out, [
        Event::Explosion { id: 0, kind: 2, pos: [110.0, 200.0, 30.0], scale: 1.5, shake: 0.5, flags: explosion_flags::AUDIBLE, owner: 4 },
        Event::Explosion { id: 0, kind: 7, pos: [1.0, 2.0, 3.0], scale: 1.0, shake: 0.0, flags: explosion_flags::INVISIBLE, owner: 4 },
    ]);
    let h = host.borrow();
    assert_eq!(h.explosions.len(), 2);
    assert!(!h.explosions[0].no_damage && h.explosions[0].owner.is_none());
    assert_eq!(h.explosions[1].owner, Some(LOCAL_PED));
}

#[test]
fn others_explosions_show_without_damage_and_the_servers_with_it() {
    let (mut c, host) = setup();
    let ev = |id, flags| LinkEvent::Event(Event::Explosion { id, kind: 3, pos: [0.0; 3], scale: 1.0, shake: 1.0, flags, owner: 0 });
    c.on_link_event(&ev(2, explosion_flags::AUDIBLE));
    c.on_link_event(&ev(0, explosion_flags::SERVER));
    // A player's explosion with the server flag (an old or modified server relaying it) still does no damage here.
    c.on_link_event(&ev(3, explosion_flags::SERVER));
    let h = host.borrow();
    assert_eq!(h.explosions.len(), 3);
    assert!(h.explosions[0].no_damage && h.explosions[0].audible);
    assert!(!h.explosions[1].no_damage && !h.explosions[1].audible);
    assert!(h.explosions[2].no_damage);
}

#[test]
fn script_fires_are_bound_to_the_servers_and_put_out_when_refused_or_removed() {
    let (mut c, host) = setup();
    deliver(&mut c, "fire", "c.lua", r#"
        a = StartScriptFire(101.0, 200.0, 30.0, 25, true)
        b = StartScriptFire(vector3(300.0, 200.0, 30.0), 99, false)
        print(a, b, GetNumberOfFiresInRange(100.0, 200.0, 30.0, 5.0), GetNumberOfFiresInRange(100.0, 200.0, 30.0, 500.0))
        local found, at = GetClosestFirePos(290.0, 200.0, 30.0)
        print(found, at.x)
        RegisterCommand('out', function() RemoveScriptFire(a) end)
    "#);
    let log = c.take_log();
    assert_eq!(&log[1..], ["[fire] 1\t2\t1\t2", "[fire] true\t300.0"], "{log:?}");
    let out = effects(c.tick(10));
    assert_eq!(out, [
        Event::Fire { id: 0, fire: 0, handle: 1, pos: [101.0, 200.0, 30.0], children: 25, gas: true },
        Event::Fire { id: 0, fire: 0, handle: 2, pos: [300.0, 200.0, 30.0], children: 25, gas: false },
    ]);
    assert_eq!(host.borrow().fires.len(), 2);
    // The server confirms the first and refuses the second (a script canceled fireEvent).
    c.on_link_event(&LinkEvent::Event(Event::Fire { id: 4, fire: 17, handle: 1, pos: [101.0, 200.0, 30.0], children: 25, gas: true }));
    c.on_link_event(&LinkEvent::Event(Event::FireOut { id: 4, fire: 0, handle: 2 }));
    assert_eq!(host.borrow().fires.len(), 1, "the confirmed fire isn't started twice; the refused one is out");
    assert!(c.run_command("/out"));
    assert_eq!(effects(c.tick(20)), [Event::FireOut { id: 0, fire: 0, handle: 1 }]);
    assert!(host.borrow().fires.is_empty());
}

#[test]
fn others_fires_start_and_go_out_as_the_server_says() {
    let (mut c, host) = setup();
    deliver(&mut c, "count", "c.lua", "RegisterCommand('n', function() print(GetNumberOfFiresInRange(0.0, 0.0, 0.0, 100.0)) end)");
    let _ = c.take_log();
    let fire = |id, fire, x| LinkEvent::Event(Event::Fire { id, fire, handle: 9, pos: [x, 0.0, 0.0], children: 3, gas: false });
    c.on_link_event(&fire(2, 5, 1.0));
    c.on_link_event(&fire(0, 6, 50.0));
    c.on_link_event(&fire(0, 6, 50.0)); // a resend changes nothing
    assert_eq!(host.borrow().fires.len(), 2);
    c.run_command("/n");
    c.on_link_event(&LinkEvent::Event(Event::FireOut { id: 2, fire: 5, handle: 9 }));
    c.run_command("/n");
    c.on_link_event(&LinkEvent::Event(Event::FireClear { id: 2, pos: [50.0, 0.0, 0.0], radius: 1.0 }));
    c.run_command("/n");
    assert_eq!(c.take_log(), ["[count] 2", "[count] 1", "[count] 0"]);
    let h = host.borrow();
    assert!(h.fires.is_empty());
    assert_eq!(h.fire_clears, [([50.0, 0.0, 0.0], 1.0)]);
}

#[test]
fn particle_effects_play_here_and_networked_ones_go_to_the_server() {
    let (mut c, host) = setup();
    deliver(&mut c, "fx", "c.lua", r#"
        RequestNamedPtfxAsset('scr_rcbarry2')
        CreateThread(function()
            while not HasNamedPtfxAssetLoaded('scr_rcbarry2') do Wait(0) end
            UseParticleFxAsset('scr_rcbarry2')
            print(StartNetworkedParticleFxNonLoopedAtCoord('scr_clown_appears', 101.0, 200.0, 30.0, 0.0, 0.0, 90.0, 2.0, true, false, false))
            UseParticleFxAsset('scr_rcbarry2')
            print(StartParticleFxNonLoopedAtCoord('local_only', 101.0, 200.0, 30.0, 0.0, 0.0, 0.0, 1.0, false, false, false))
            UseParticleFxAsset('scr_rcbarry2')
            loop = StartNetworkedParticleFxLoopedOnEntity('scr_flame', PlayerPedId(), 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, false, false, true)
            print(loop, DoesParticleFxLoopedExist(loop))
            -- No asset chosen: GTA's core asset, which isn't loaded here.
            print(StartParticleFxNonLoopedAtCoord('ent_sht_flame', 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, false, false, false))
        end)
        RegisterCommand('stop', function() StopParticleFxLooped(loop, false); print(DoesParticleFxLoopedExist(loop)) end)
    "#);
    let out: Vec<Event> = (1..=4).flat_map(|i| effects(c.tick(10 * i))).collect();
    let log = c.take_log();
    assert_eq!(&log[1..4], ["[fx] true", "[fx] true", "[fx] 2\ttrue"], "{log:?}");
    assert!(log[4].contains("isn't loaded"), "{log:?}");
    assert_eq!(log[5], "[fx] false");
    let (asset, flame) = (h("scr_rcbarry2"), h("scr_flame"));
    assert_eq!(out, [
        Event::Ptfx { id: 0, handle: 1, asset, effect: h("scr_clown_appears"), pos: [101.0, 200.0, 30.0], rot: [0.0, 0.0, 90.0], scale: 2.0, entity: 0, axis: ptfx_axis::X, flags: 0 },
        Event::Ptfx { id: 0, handle: 2, asset, effect: flame, pos: [0.0, 0.0, 1.0], rot: [0.0; 3], scale: 1.0, entity: 4, axis: ptfx_axis::Z, flags: ptfx_flags::LOOPED | ptfx_flags::ON_ENTITY },
    ]);
    {
        let m = host.borrow();
        assert_eq!(m.ptfx_shots.len(), 2);
        assert_eq!(m.ptfx_loops.len(), 1);
        assert_eq!(m.ptfx_loops.values().next().unwrap().at, FxAt::Entity(LOCAL_PED));
    }
    assert!(c.run_command("/stop"));
    assert_eq!(effects(c.tick(100)), [Event::PtfxStop { id: 0, handle: 2 }]);
    assert_eq!(c.take_log(), ["[fx] false"]);
    assert!(host.borrow().ptfx_loops.is_empty());
}

#[test]
fn others_effects_play_on_their_ped_and_stop() {
    let (mut c, host) = setup();
    let core = h(DEFAULT_PTFX_ASSET);
    host.borrow_mut().ptfx_loaded.insert(core);
    let looped = Event::Ptfx { id: 2, handle: 7, asset: core, effect: 1, pos: [0.0, 0.0, 1.0], rot: [0.0; 3], scale: 1.0, entity: 2, axis: 0, flags: ptfx_flags::LOOPED | ptfx_flags::ON_ENTITY };
    c.on_link_event(&LinkEvent::Event(looped));
    c.on_link_event(&LinkEvent::Event(Event::Ptfx { id: 2, handle: 8, asset: core, effect: 2, pos: [5.0; 3], rot: [0.0; 3], scale: 1.0, entity: 0, axis: 0, flags: 0 }));
    {
        let m = host.borrow();
        assert_eq!(m.ptfx_loops.values().next().unwrap().at, FxAt::Player(2));
        assert_eq!(m.ptfx_shots[0].at, FxAt::World);
    }
    c.on_link_event(&LinkEvent::Event(Event::PtfxStop { id: 2, handle: 7 }));
    assert!(host.borrow().ptfx_loops.is_empty());
}

#[test]
fn an_asset_stays_until_the_last_resource_that_asked_for_it_lets_go() {
    let (mut c, host) = setup();
    for r in ["one", "two"] {
        deliver(&mut c, r, "c.lua", "RequestNamedPtfxAsset('shared')");
    }
    let _ = c.tick(10);
    let _ = c.tick(20);
    assert!(host.borrow().ptfx_loaded.contains(&h("shared")));
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "one".into() }));
    assert!(host.borrow().ptfx_loaded.contains(&h("shared")), "two still uses it");
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "two".into() }));
    assert!(!host.borrow().ptfx_loaded.contains(&h("shared")));
}

#[test]
fn others_effects_do_not_hold_their_asset_for_scripts() {
    let (mut c, host) = setup();
    c.on_link_event(&LinkEvent::Event(Event::Ptfx { id: 2, handle: 8, asset: 9, effect: 2, pos: [5.0; 3], rot: [0.0; 3], scale: 1.0, entity: 0, axis: 0, flags: 0 }));
    assert!(host.borrow().ptfx_requested.is_empty(), "the host loads (and lets go of) what a remote effect needs itself");
}

#[test]
fn a_stopped_resource_puts_out_its_fires_and_stops_its_effects() {
    let (mut c, host) = setup();
    host.borrow_mut().ptfx_loaded.insert(h(DEFAULT_PTFX_ASSET));
    deliver(&mut c, "camp", "c.lua", r#"
        StartScriptFire(100.0, 200.0, 30.0, 0, false)
        StartNetworkedParticleFxLoopedAtCoord('smoke', 100.0, 200.0, 31.0, 0.0, 0.0, 0.0, 1.0, false, false, false)
        StartParticleFxLoopedAtCoord('mist', 100.0, 200.0, 31.0, 0.0, 0.0, 0.0, 1.0, false, false, false)
    "#);
    let _ = c.tick(10);
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "camp".into() }));
    let log = c.take_log();
    assert!(log.contains(&"[camp] cleanup: 0 entities deleted, 0 model requests released, 0 blips removed, 3 fires and effects ended".to_string()), "{log:?}");
    assert_eq!(effects(c.tick(20)), [Event::FireOut { id: 0, fire: 0, handle: 1 }, Event::PtfxStop { id: 0, handle: 2 }]);
    let m = host.borrow();
    assert!(m.fires.is_empty() && m.ptfx_loops.is_empty());
}

#[test]
fn turned_off_groups_log_once_and_the_server_still_hears() {
    let (mut c, host) = setup();
    host.borrow_mut().off.insert(Feature::Fire, "START_SCRIPT_FIRE isn't mapped".into());
    host.borrow_mut().off.insert(Feature::Explosions, "no explosions".into());
    deliver(&mut c, "off", "c.lua", r#"
        print(StartScriptFire(1.0, 2.0, 3.0, 0, false))
        StartScriptFire(1.0, 2.0, 3.0, 0, false)
        AddExplosion(1.0, 2.0, 3.0, 1, 1.0, true, false, 1.0)
    "#);
    let log = c.take_log();
    assert_eq!(&log[1..], [
        "[off] StartScriptFire is turned off in this game (START_SCRIPT_FIRE isn't mapped); the game shows nothing, the server still hears it",
        "[off] 1",
        "[off] AddExplosion is turned off in this game (no explosions); the game shows nothing, the server still hears it",
    ], "{log:?}");
    let out = effects(c.tick(10));
    assert_eq!(out.len(), 3, "{out:?}");
}

#[test]
fn the_same_natives_work_from_javascript() {
    let (mut c, host) = setup();
    deliver(&mut c, "js", "c.js", r#"
        const f = StartScriptFire(1.0, 2.0, 3.0, 2, false);
        AddExplosion(1.0, 2.0, 3.0, 4, 1.0, true, false, 1.0);
        console.log(f, GetNumberOfFiresInRange(1.0, 2.0, 3.0, 1.0));
        RemoveScriptFire(f);
    "#);
    let log = c.take_log();
    assert_eq!(log.last().map(String::as_str), Some("[js] 1 1"), "{log:?}");
    let out = effects(c.tick(10));
    assert!(matches!(out.as_slice(), [Event::Fire { handle: 1, .. }, Event::Explosion { kind: 4, .. }, Event::FireOut { handle: 1, .. }]), "{out:?}");
    assert_eq!(host.borrow().explosions.len(), 1);
}

#[test]
fn a_looped_effect_sent_again_under_its_number_replaces_the_first() {
    let (mut c, host) = setup();
    host.borrow_mut().ptfx_loaded.insert(1);
    let fx = |handle| LinkEvent::Event(Event::Ptfx { id: 2, handle, asset: 1, effect: 2, pos: [100.0, 200.0, 30.0], rot: [0.0; 3], scale: 1.0, entity: 0, axis: 0, flags: ptfx_flags::LOOPED });
    for _ in 0..5 {
        c.on_link_event(&fx(9));
    }
    assert_eq!(host.borrow().ptfx_loops.len(), 1);
    for n in 10..1000 {
        c.on_link_event(&fx(n));
    }
    assert!(host.borrow().ptfx_loops.len() <= 256);
    c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Shutdown));
    assert_eq!(host.borrow().ptfx_loops.len(), 0);
}

#[test]
fn fires_past_the_limit_are_not_lit() {
    let (mut c, host) = setup();
    deliver(&mut c, "f", "c.lua", "local last for i = 1, 300 do last = StartScriptFire(100.0, 200.0, 30.0, 0, false) end print(last)");
    assert_eq!(host.borrow().fires.len(), 256);
    assert!(c.take_log().iter().any(|l| l == "[f] 0"));
}
