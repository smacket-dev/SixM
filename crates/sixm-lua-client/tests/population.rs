//! SixM v0.2: population control for client scripts against the mock game: per-frame density multipliers (lowest
//! wins, back to 1.0 when no script sets them), clearing an area, scenario types, turned-off groups, the server's
//! removal of a canceled ambient spawn (never seen by scripts), and the same natives from JavaScript.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::netevent::{pack, split, Arg, AMBIENT_REMOVE_EVENT};
use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{ClearArea, ClientScripts, Density, Feature, Limits, MockHost};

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
    let host = Rc::new(RefCell::new(MockHost { player: Some(PlayerState { pos: [100.0, 200.0, 30.0], ..Default::default() }), ..Default::default() }));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    let _ = c.tick(0);
    (c, host)
}

fn run(c: &mut ClientScripts, t: &mut u64, n: usize) {
    for _ in 0..n {
        *t += 10;
        let _ = c.tick(*t);
    }
}

fn server_event(c: &mut ClientScripts, name: &str, args: &[Arg]) {
    for ev in split(name, &pack(args)).unwrap() {
        c.on_link_event(&LinkEvent::Event(ev));
    }
}

#[test]
fn density_lasts_a_frame_and_the_lowest_wins() {
    let (mut c, host) = setup();
    deliver(&mut c, "traffic", "c.lua", r#"
        quiet = true
        CreateThread(function()
            while true do
                if quiet then
                    SetPedDensityMultiplierThisFrame(0.5)
                    SetVehicleDensityMultiplierThisFrame(0.25)
                    SetRandomVehicleDensityMultiplierThisFrame(0.75)
                    SetScenarioPedDensityMultiplierThisFrame(0.4, 0.2)
                end
                Wait(0)
            end
        end)
        RegisterNetEvent('loud', function() quiet = false end)
    "#);
    deliver(&mut c, "more", "c.lua", r#"
        CreateThread(function() while true do SetPedDensityMultiplierThisFrame(3.0) Wait(0) end end)
    "#);
    let mut t = 0;
    run(&mut c, &mut t, 3);
    // Vehicles: min(0.25, 0.75); parked from SetVehicleDensity; scenario: the lower of its two; peds: 3 counts as 1, 0.5 wins.
    assert_eq!(host.borrow().density, Density { peds: 0.5, scenario_peds: 0.2, vehicles: 0.25, parked: 0.25 });
    let calls = host.borrow().density_calls;
    run(&mut c, &mut t, 5);
    assert_eq!(host.borrow().density_calls, calls, "the same each frame: the host hears it once");
    server_event(&mut c, "loud", &[]);
    run(&mut c, &mut t, 3);
    assert_eq!(host.borrow().density, Density::default(), "no script sets them: back to the game's own");
    assert!(c.take_log().iter().all(|l| !l.contains("turned off")));
}

#[test]
fn clear_area_and_scenario_types_reach_the_game() {
    let (mut c, host) = setup();
    deliver(&mut c, "clear", "c.lua", r#"
        ClearAreaOfPeds(1.0, 2.0, 3.0, 50.0, 0)
        ClearAreaOfVehicles(1.0, 2.0, 3.0, 25.0, false, false, false, false, false, false, 0)
        ClearArea(4.0, 5.0, 6.0, 10.0, true, false, false, false)
        print(pcall(ClearArea, 0 / 0, 0.0, 0.0, 10.0))
        SetScenarioTypeEnabled('WORLD_HUMAN_SMOKING', false)
        SetScenarioTypeEnabled('WORLD_HUMAN_SMOKING', false)
        SetScenarioTypeEnabled(GetHashKey('WORLD_HUMAN_DRINKING'), false)
        print(IsScenarioTypeEnabled('WORLD_HUMAN_SMOKING'), IsScenarioTypeEnabled('world_human_drinking'), IsScenarioTypeEnabled('WORLD_HUMAN_GUARD_STAND'))
        SetScenarioGroupEnabled('PRISON_TOWERS', false)
        print(IsScenarioGroupEnabled('PRISON_TOWERS'))
    "#);
    let log = c.take_log();
    {
        let h = host.borrow();
        assert_eq!(h.cleared, [
            ClearArea { pos: [1.0, 2.0, 3.0], radius: 50.0, peds: true, vehicles: false },
            ClearArea { pos: [1.0, 2.0, 3.0], radius: 25.0, peds: false, vehicles: true },
            ClearArea { pos: [4.0, 5.0, 6.0], radius: 10.0, peds: true, vehicles: true },
        ]);
        let smoking = sixm_lua_client::hash_key(b"WORLD_HUMAN_SMOKING") as u32;
        let drinking = sixm_lua_client::hash_key(b"WORLD_HUMAN_DRINKING") as u32;
        assert_eq!(h.scenarios_off, [smoking, drinking].into_iter().collect());
    }
    assert!(log.iter().any(|l| l.contains("false") && l.contains("finite")), "{log:#?}");
    assert!(log.iter().any(|l| l.ends_with("false\tfalse\ttrue")), "{log:#?}");
    assert!(log.iter().any(|l| l.contains("SetScenarioGroupEnabled is turned off in this game (GTA VI's scenario groups aren't mapped")), "{log:#?}");
    assert!(log.iter().any(|l| l.ends_with("] true")), "{log:#?}");
    deliver(&mut c, "reset", "c.lua", "ResetScenarioTypesEnabled() print(IsScenarioTypeEnabled('WORLD_HUMAN_SMOKING'))");
    assert!(host.borrow().scenarios_off.is_empty());
    assert!(c.take_log().iter().any(|l| l == "[reset] true"));
}

#[test]
fn a_game_without_population_control_logs_once_and_does_nothing() {
    let (mut c, host) = setup();
    host.borrow_mut().off.insert(Feature::Population, "the game's population routines differ".into());
    host.borrow_mut().off.insert(Feature::Scenarios, "IS_PED_ACTIVE_IN_SCENARIO isn't in this game".into());
    deliver(&mut c, "t", "c.lua", r#"
        CreateThread(function() while true do SetPedDensityMultiplierThisFrame(0.0) ClearAreaOfPeds(0.0, 0.0, 0.0, 5.0, 0) Wait(0) end end)
        SetScenarioTypeEnabled('WORLD_HUMAN_SMOKING', false)
    "#);
    let mut t = 0;
    run(&mut c, &mut t, 5);
    let log = c.take_log();
    let off: Vec<&String> = log.iter().filter(|l| l.contains("turned off")).collect();
    assert_eq!(off.len(), 3, "once per native: {log:#?}");
    assert!(off.iter().any(|l| l.contains("SetPedDensityMultiplierThisFrame is turned off in this game (the game's population routines differ)")));
    assert!(off.iter().any(|l| l.contains("SetScenarioTypeEnabled is turned off in this game (IS_PED_ACTIVE_IN_SCENARIO")));
    let h = host.borrow();
    assert_eq!((h.density, h.cleared.len(), h.scenarios_off.len()), (Density::default(), 0, 0));
}

#[test]
fn the_server_removes_a_canceled_spawn_without_scripts_seeing_it() {
    let (mut c, host) = setup();
    deliver(&mut c, "spy", "c.lua", &format!("RegisterNetEvent('{AMBIENT_REMOVE_EVENT}', function() print('seen') end)"));
    server_event(&mut c, AMBIENT_REMOVE_EVENT, &[Arg::Int(1), Arg::Int(0x1234)]);
    server_event(&mut c, AMBIENT_REMOVE_EVENT, &[Arg::Int(0), Arg::Int(7)]);
    server_event(&mut c, AMBIENT_REMOVE_EVENT, &[Arg::Int(9), Arg::Int(7)]);
    server_event(&mut c, AMBIENT_REMOVE_EVENT, &[Arg::Str(b"x".to_vec())]);
    assert_eq!(host.borrow().ambient_removed, [(1, 0x1234), (0, 7)]);
    assert_eq!((c.stats.ambient_removed, c.stats.malformed_events), (2, 2));
    assert!(c.take_log().iter().all(|l| !l.contains("seen")));
}

#[test]
fn the_same_natives_from_javascript() {
    let (mut c, host) = setup();
    deliver(&mut c, "js", "c.js", r#"
        setTick(() => { SetParkedVehicleDensityMultiplierThisFrame(0.0); });
        ClearAreaOfEverything(1.0, 2.0, 3.0, 7.5, false, false, false, false);
        SetScenarioTypeEnabled('WORLD_HUMAN_SMOKING', false);
        console.log(IsScenarioTypeEnabled('WORLD_HUMAN_SMOKING'));
    "#);
    let mut t = 0;
    run(&mut c, &mut t, 3);
    let h = host.borrow();
    assert_eq!(h.density.parked, 0.0);
    assert_eq!(h.cleared, [ClearArea { pos: [1.0, 2.0, 3.0], radius: 7.5, peds: true, vehicles: true }]);
    assert_eq!(h.scenarios_off.len(), 1);
    drop(h);
    assert!(c.take_log().iter().any(|l| l == "[js] false"));
}
