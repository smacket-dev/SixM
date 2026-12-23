//! SixM's stock resources (resources/[sixm]) on the client against the mock game: chat rendering and
//! suggestions, spawn points, auto-spawn after death, callbacks into spawnmanager's exports, and map spawn
//! points handed over by mapmanager.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::netevent::{pack, split, Arg};
use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{ClientScripts, Limits, MockHost};

const CHAT: &str = include_str!("../../../resources/[sixm]/chat/client.lua");
const SPAWN: &str = include_str!("../../../resources/[sixm]/spawnmanager/client.lua");
const MAPS: &str = include_str!("../../../resources/[sixm]/mapmanager/client.lua");
const VEHICLES: &str = include_str!("../../../resources/[sixm]/vehiclecontrols/client.lua");

fn deliver(c: &mut ClientScripts, name: &str, src: &str) {
    let files = vec![("client.lua".to_string(), src.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32 }));
    for blob in [&list, &files[0].1] {
        for ev in resource::split(blob) {
            c.on_link_event(&LinkEvent::Event(ev));
        }
    }
}

fn server_event(c: &mut ClientScripts, name: &str, args: &[Arg]) {
    for ev in split(name, &pack(args)).unwrap() {
        c.on_link_event(&LinkEvent::Event(ev));
    }
}

fn setup() -> (ClientScripts, Rc<RefCell<MockHost>>) {
    let host = Rc::new(RefCell::new(MockHost {
        player: Some(PlayerState { pos: [1.0, 2.0, 3.0], health: 150, ..Default::default() }),
        ..Default::default()
    }));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    let _ = c.tick(0);
    (c, host)
}

fn run(c: &mut ClientScripts, t: &mut u64, ms: u64) -> Vec<Event> {
    let mut out = Vec::new();
    let end = *t + ms;
    while *t < end {
        *t += 50;
        out.extend(c.tick(*t));
    }
    out
}

fn s(text: &str) -> Arg {
    Arg::Str(text.as_bytes().to_vec())
}

fn map(items: &[(&str, Arg)]) -> Arg {
    Arg::Map(items.iter().map(|(k, v)| (s(k), v.clone())).collect())
}

fn quiet(c: &mut ClientScripts) {
    for line in c.take_log() {
        assert!(!line.contains("error") && !line.contains("failed"), "{line}");
    }
}

#[test]
fn chat_renders_messages_templates_and_suggestions() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "chat", CHAT);
    run(&mut c, &mut t, 100);
    quiet(&mut c);
    server_event(&mut c, "chat:addMessage", &[map(&[("args", Arg::Array(vec![s("Ann"), s("hello <b>all</b> ^1now")]))])]);
    server_event(&mut c, "chat:addMessage", &[map(&[("args", Arg::Array(vec![s("just text")]))])]);
    server_event(&mut c, "chat:addTemplate", &[s("shout"), s("<div class='x'>[!] {0} &amp; {1}</div>")]);
    server_event(&mut c, "chat:addMessage", &[map(&[("template", s("shout")), ("args", Arg::Array(vec![s("Bo"), s("hi")]))])]);
    server_event(&mut c, "chat:addMessage", &[map(&[("multiline", Arg::Bool(true)), ("args", Arg::Array(vec![s(""), s("one\ntwo")]))])]);
    server_event(&mut c, "chatMessage", &[s("SYSTEM"), Arg::Array(vec![Arg::Int(255), Arg::Int(0), Arg::Int(0)]), s("restart")]);
    server_event(&mut c, "chat:addSuggestion", &[s("/car"), s("Spawn a car"), Arg::Array(vec![map(&[("name", s("model")), ("help", s("model name"))])])]);
    server_event(&mut c, "chat:addSuggestions", &[Arg::Array(vec![map(&[("name", s("fix")), ("help", s("Repair"))])])]);
    server_event(&mut c, "chat:removeSuggestion", &[s("fix")]);
    run(&mut c, &mut t, 100);
    assert!(c.run_command("/help"));
    run(&mut c, &mut t, 100);
    quiet(&mut c);
    assert_eq!(host.borrow().chat, [
        "Ann: hello all now",
        "just text",
        "[!] Bo & hi",
        "one",
        "two",
        "SYSTEM: restart",
        "/car [model] - Spawn a car",
    ]);
}

#[test]
fn spawnmanager_spawns_respawns_and_calls_back() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "spawnmanager", SPAWN);
    deliver(&mut c, "mode", r#"
        AddEventHandler('playerSpawned', function(s) print('spawned', s.idx, s.x, s.y, s.z, s.heading) end)
        local sm = exports.spawnmanager
        local a = sm:addSpawnPoint({ x = 10.0, y = 20.0, z = 30.0, heading = 90.0, model = 'a_m_y_runner' })
        print('loaded', sm:loadSpawns('{"spawns": [{"x": -5, "y": 6.5, "z": 7, "heading": 180}]}'))
        print(pcall(sm.loadSpawns, sm, 'not json'))
        sm:removeSpawnPoint(a + 1)
        local first = true
        sm:setAutoSpawnCallback(function()
            if first then
                first = false
                sm:spawnPlayer(a, function(s) print('callback', s.idx) end)
            else
                sm:spawnPlayer({ x = 1.0, y = 1.0, z = 1.0, heading = 0 })
            end
        end)
        sm:setAutoSpawn(true)
    "#);
    run(&mut c, &mut t, 500);
    let log = c.take_log();
    assert!(log.iter().any(|l| l.contains("loaded\t1")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("false") && l.contains("not JSON")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("spawned\t1\t10.0\t20.0\t30.0\t90.0")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("callback\t1")), "{log:?}");
    assert_eq!(host.borrow().teleports, [[10.0, 20.0, 30.0]]);

    // Death: the game respawns the player, then the auto-spawn callback places them.
    host.borrow_mut().player.as_mut().unwrap().health = 0;
    run(&mut c, &mut t, 1000);
    assert_eq!(host.borrow().teleports.len(), 1, "no spawn while dead");
    host.borrow_mut().player.as_mut().unwrap().health = 100;
    run(&mut c, &mut t, 2500);
    assert_eq!(host.borrow().teleports.len(), 2);
    assert_eq!(host.borrow().teleports[1], [1.0, 1.0, 1.0]);
    let log = c.take_log();
    assert!(log.iter().any(|l| l.contains("spawned\tnil\t1.0")), "{log:?}");

    // The callback's owner stopped: the next auto-spawn logs why instead of calling into nothing.
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "mode".into() }));
    run(&mut c, &mut t, 100);
    c.take_log();
    host.borrow_mut().player.as_mut().unwrap().health = 0;
    run(&mut c, &mut t, 500);
    host.borrow_mut().player.as_mut().unwrap().health = 100;
    run(&mut c, &mut t, 2500);
    let log = c.take_log();
    assert!(log.iter().any(|l| l.contains("auto-spawn callback failed") && l.contains("function reference into mode")), "{log:?}");
    assert_eq!(host.borrow().teleports.len(), 2);
}

#[test]
fn mapmanager_hands_map_spawn_points_to_spawnmanager() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "spawnmanager", SPAWN);
    deliver(&mut c, "mapmanager", MAPS);
    deliver(&mut c, "probe", r#"
        for _, e in ipairs({ 'onClientMapStart', 'onClientMapStop', 'onClientGameTypeStart', 'onClientGameTypeStop' }) do
            AddEventHandler(e, function(name) print(e, name) end)
        end
        exports.spawnmanager:setAutoSpawn(true)
    "#);
    let out = run(&mut c, &mut t, 300);
    let hello: Vec<String> = out.iter().filter_map(|e| match e {
        Event::ScriptEvent { head: revived_net::proto::netevent::ChunkHead::First { name, .. }, .. } => Some(name.clone()),
        _ => None,
    }).collect();
    assert!(hello.contains(&"mapmanager:hello".to_string()), "{hello:?}");
    assert!(host.borrow().teleports.is_empty(), "no spawn points yet");

    let spawn = map(&[("x", Arg::Float(100.0)), ("y", Arg::Float(200.0)), ("z", Arg::Float(5.0)), ("heading", Arg::Float(45.0))]);
    server_event(&mut c, "mapmanager:state", &[s("race"), s("city"), Arg::Array(vec![spawn])]);
    run(&mut c, &mut t, 500);
    let log = c.take_log();
    assert!(log.iter().any(|l| l.contains("onClientGameTypeStart\trace")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("onClientMapStart\tcity")), "{log:?}");
    assert_eq!(host.borrow().teleports, [[100.0, 200.0, 5.0]]);

    // The map stops: its spawn points go with it.
    server_event(&mut c, "mapmanager:state", &[s("race"), Arg::Nil, Arg::Array(vec![])]);
    run(&mut c, &mut t, 100);
    let log = c.take_log();
    assert!(log.iter().any(|l| l.contains("onClientMapStop\tcity")), "{log:?}");
    deliver(&mut c, "probe2", r#"print('points', pcall(exports.spawnmanager.spawnPlayer, exports.spawnmanager))"#);
    run(&mut c, &mut t, 100);
    let log = c.take_log();
    assert!(log.iter().any(|l| l.contains("no spawn points to choose from")), "{log:?}");
}

/// The stock vehicle controls: engine, lights and siren of the vehicle the player is in, and /flip only for a
/// tipped-over vehicle that is close and still.
#[test]
fn vehicle_controls_and_flip() {
    use revived_net::proto::{ext_bits, light_bits, veh_class, VehicleExt};
    use sixm_lua_client::{EntityInfo, EntityKind};
    const CAR: i64 = 500;
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "vehiclecontrols", VEHICLES);
    run(&mut c, &mut t, 300);
    quiet(&mut c);
    c.run_command("engine");
    c.run_command("flip");
    run(&mut c, &mut t, 50);
    let said = |h: &Rc<RefCell<MockHost>>| std::mem::take(&mut h.borrow_mut().chat);
    assert_eq!(said(&host), ["You are not in a vehicle.", "Stand next to the vehicle you were in last."]);
    {
        let mut h = host.borrow_mut();
        h.entities.insert(CAR, EntityInfo { kind: EntityKind::Vehicle, model: 1, pos: [1.0, 2.0, 3.0], heading: 0.0, health: 1000, max_health: 1000, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 });
        h.vehicle_states.insert(CAR, (veh_class::CAR, VehicleExt::default()));
        h.local_vehicle = CAR;
    }
    let ext = |h: &Rc<RefCell<MockHost>>| h.borrow().vehicle_states[&CAR].1;
    run(&mut c, &mut t, 600);
    for cmd in ["engine", "siren", "silentsiren", "headlights", "headlights", "indicateleft"] {
        c.run_command(cmd);
    }
    run(&mut c, &mut t, 50);
    assert!(ext(&host).has(ext_bits::ENGINE_ON));
    assert_eq!(ext(&host).lights, light_bits::SIREN | light_bits::SIREN_MUTED | light_bits::ON | light_bits::FULLBEAM | light_bits::LEFT);
    c.run_command("hazards");
    assert!(ext(&host).lit(light_bits::LEFT) && ext(&host).lit(light_bits::RIGHT));
    // Someone else unmuted it meanwhile: the next press mutes it.
    host.borrow_mut().vehicle_states.get_mut(&CAR).unwrap().1.lights &= !light_bits::SIREN_MUTED;
    c.run_command("silentsiren");
    assert!(ext(&host).lit(light_bits::SIREN_MUTED));
    for cmd in ["hazards", "siren", "silentsiren", "headlights", "headlights", "engine"] {
        c.run_command(cmd);
    }
    assert_eq!((ext(&host).lights, ext(&host).has(ext_bits::ENGINE_ON)), (0, false));
    said(&host);

    c.run_command("flip");
    assert_eq!(said(&host), ["That vehicle is not tipped over."]);
    let set = |f: fn(&mut EntityInfo)| f(host.borrow_mut().entities.get_mut(&CAR).unwrap());
    let upright = || host.borrow().entities[&CAR].upright;
    // Out of it, still rolling, then still.
    host.borrow_mut().local_vehicle = 0;
    set(|i| (i.upright, i.pos) = (-1.0, [3.0, 2.0, 3.0]));
    run(&mut c, &mut t, 250);
    c.run_command("flip");
    assert_eq!(said(&host), ["Wait until the vehicle stops."]);
    run(&mut c, &mut t, 600);
    c.run_command("flip");
    assert_eq!(upright(), 1.0);
    set(|i| i.upright = 0.0);
    c.run_command("flip");
    assert_eq!(said(&host), ["Wait a few seconds before you do that again."]);
    run(&mut c, &mut t, 5_000);
    c.run_command("flip");
    assert_eq!(upright(), 1.0);
    // Too far away.
    set(|i| (i.upright, i.pos) = (-1.0, [30.0, 2.0, 3.0]));
    run(&mut c, &mut t, 6_000);
    c.run_command("flip");
    assert_eq!((upright(), said(&host)), (-1.0, vec!["Stand next to the vehicle you were in last.".to_string()]));
    quiet(&mut c);
}
