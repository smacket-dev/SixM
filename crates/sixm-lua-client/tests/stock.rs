//! SixM's stock resources (resources/[sixm]) on the client against the mock game: chat rendering and
//! suggestions, spawn points, auto-spawn after death, callbacks into spawnmanager's exports, and map spawn
//! points handed over by mapmanager.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::netevent::{pack, split, Arg};
use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{ClientScripts, Limits, MockHost, TextBoxEnd};

const CHAT: &str = include_str!("../../../resources/[sixm]/chat/client.lua");
const SPAWN: &str = include_str!("../../../resources/[sixm]/spawnmanager/client.lua");
const MAPS: &str = include_str!("../../../resources/[sixm]/mapmanager/client.lua");
const TABLE: &str = include_str!("../../../resources/[sixm]/clothing-table/client.lua");
const SKIN: &str = include_str!("../../../resources/[sixm]/skinchanger/client.lua");
const VEHICLES: &str = include_str!("../../../resources/[sixm]/vehiclecontrols/client.lua");

fn deliver(c: &mut ClientScripts, name: &str, src: &str) {
    let files = vec![("client.lua".to_string(), src.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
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
/// What ESX waits for at a login: the callback, `modelLoaded`, and the looks back as they were saved.
#[test]
fn skinchanger_lets_a_login_finish() {
    const LOGIN: &str = r#"
        AddEventHandler('skinchanger:modelLoaded', function() print('model') end)
        CreateThread(function()
            local p = promise.new()
            TriggerEvent('skinchanger:loadSkin', { sex = 1, hair_1 = 5, torso_1 = 3 }, function() p:resolve() end)
            Citizen.Await(p)
            local skin = exports.skinchanger:GetSkin()
            print('loaded', skin.sex, skin.hair_1)
            TriggerEvent('skinchanger:loadClothes', skin, { hair_1 = 9, torso_1 = 7, sex = 0 })
            exports.skinchanger:Change('shoes_1', 2)
            TriggerEvent('skinchanger:getSkin', function(s) print('dressed', s.sex, s.hair_1, s.torso_1, s.shoes_1) end)
            local looks, most = exports.skinchanger:GetData()
            print('data', #looks, looks[1].name, looks[1].value, most.sex)
        end)
    "#;
    let (mut c, _host) = setup();
    let mut t = 0;
    deliver(&mut c, "skinchanger", SKIN);
    deliver(&mut c, "login", LOGIN);
    run(&mut c, &mut t, 500);
    let log: Vec<String> = c.take_log().into_iter().map(|l| l.replace('\t', " ")).collect();
    for want in ["[login] model", "[login] loaded 1 5", "[login] dressed 1 5 7 2", "[login] data 1 sex 1 1"] {
        assert_eq!(log.iter().filter(|l| l.contains(want)).count(), 1, "{want}: {log:#?}");
    }
}

/// The owner's table says what ESX's numbers put on; the outfit saved with a look comes back as it was, also from JSON.
#[test]
fn skinchanger_dresses_by_the_owners_table_and_saves_the_outfit() {
    const PED: i64 = sixm_lua_client::LOCAL_PED;
    let (mut c, host) = setup();
    host.borrow_mut().outfits.insert(PED, vec![[1, 9], [2, 9]]);
    let mut t = 0;
    deliver(&mut c, "clothing-table", TABLE);
    deliver(&mut c, "mytable", r#"
        SixM.RegisterClothing({
            { component = 11, drawable = 5, texture = 1, items = { { item = 70, variant = 7 } } },
            { component = 11, drawable = 6, items = { { item = 71, variant = 7 } } },
            { prop = 0, drawable = 2, items = { { item = 80, variant = 8 } } },
        })
    "#);
    deliver(&mut c, "skinchanger", SKIN);
    deliver(&mut c, "login", r#"
        local kept
        RegisterCommand('numbers', function() TriggerEvent('skinchanger:loadSkin', { sex = 0, torso_1 = 5, torso_2 = 1, helmet_1 = 2 }) end)
        RegisterCommand('save', function() kept = json.encode(exports.skinchanger:GetSkin()) end)
        RegisterCommand('bare', function() exports.skinchanger:Change('helmet_1', -1) end)
        RegisterCommand('job', function() TriggerEvent('skinchanger:loadClothes', json.decode(kept), { torso_1 = 6, torso_2 = 0 }) end)
        RegisterCommand('load', function() TriggerEvent('skinchanger:loadSkin', json.decode(kept), function() print('back') end) end)
        RegisterCommand('broken', function() TriggerEvent('skinchanger:loadSkin', { outfit = { 'x', {} } }, function() print('fine') end) end)
    "#);
    let mut go = |c: &mut ClientScripts, cmd: &str| {
        c.run_command(cmd);
        run(c, &mut t, 1500);
        let mut worn = host.borrow().outfits[&PED].clone();
        worn.sort();
        worn
    };
    go(&mut c, "nothing");
    let dressed = vec![[1, 9], [2, 9], [70, 7], [80, 8]];
    assert_eq!(go(&mut c, "numbers"), dressed);
    go(&mut c, "save");
    assert_eq!(go(&mut c, "bare"), [[1, 9], [2, 9], [70, 7]]);
    assert_eq!(go(&mut c, "job"), [[1, 9], [2, 9], [71, 7], [80, 8]]);
    assert_eq!(go(&mut c, "load"), dressed);
    assert_eq!(go(&mut c, "broken"), dressed);
    // On duty in the server's uniform: the player's own look is what is saved.
    c.on_link_event(&LinkEvent::Event(Event::Dress { rev: 1, items: Some(vec![[90, 9]]) }));
    assert_eq!(go(&mut c, "nothing"), [[90, 9]]);
    go(&mut c, "save");
    c.on_link_event(&LinkEvent::Event(Event::Dress { rev: 2, items: None }));
    assert_eq!(go(&mut c, "load"), dressed);
    quiet(&mut c);
    go(&mut c, "outfit");
    let log = c.take_log();
    assert!(log.iter().any(|l| l.contains("{ item = 0x00000046, variant = 0x00000007 },")), "{log:#?}");
    assert!(host.borrow().chat.iter().any(|l| l == "The 4 items you wear are in the log."));
}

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

fn other(pos: [f64; 3]) -> PlayerState {
    PlayerState { pos, health: 200, model: 0xAB, ..Default::default() }
}

/// Joins #7 Bea with a state that this game shows.
fn bea(c: &mut ClientScripts, state: PlayerState) {
    c.on_link_event(&LinkEvent::Event(Event::Join { id: 7, name: "Bea".into() }));
    c.set_remote_players([(7, state)]);
}

const BASE: &str = include_str!("../../../resources/[sixm]/baseevents/client.lua");
const NAMES: &str = include_str!("../../../resources/[sixm]/playernames/client.lua");

/// FiveM's death and vehicle events, for this game's scripts and for the server.
#[test]
fn baseevents_tell_of_deaths_and_vehicles() {
    use revived_net::proto::VehicleState;
    use sixm_lua_client::{EntityInfo, EntityKind};
    const CAR: i64 = 500;
    const EARS: &str = r#"
        AddEventHandler('baseevents:onPlayerKilled', function(k, d)
            print('killed', k, d.weaponHash, d.weaponhash, d.killerInVeh, d.killerVehSeat, d.killerVehName, d.deathCoords[1], d.killerpos[1])
        end)
        AddEventHandler('baseevents:onPlayerDied', function(kind, at) print('died', kind, at[1], at[3]) end)
        AddEventHandler('baseevents:onPlayerWasted', function(at) print('wasted', at[2]) end)
        AddEventHandler('baseevents:enteredVehicle', function(...) print('entered', ...) end)
        AddEventHandler('baseevents:leftVehicle', function(...) print('left', ...) end)
    "#;
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "ears", EARS);
    deliver(&mut c, "baseevents", BASE);
    let sent = |evs: &[Event]| evs.iter().filter(|e| matches!(e, Event::ScriptEvent { .. })).count();
    assert_eq!(sent(&run(&mut c, &mut t, 300)), 0);
    c.take_log();
    server_event(&mut c, "sixm:baseevents:died", &[Arg::Int(0), Arg::Int(0)]);
    assert_eq!(sent(&run(&mut c, &mut t, 100)), 2);
    assert_eq!(c.take_log(), ["[ears] died\t-1\t1.0\t3.0", "[ears] wasted\t2.0"]);

    let mut b = other([20.0, 0.0, 0.0]);
    b.set_vehicle(Some(VehicleState { model: 0xBC79_92D1, seat: 1, pos: b.pos, ..Default::default() }));
    bea(&mut c, b);
    server_event(&mut c, "sixm:baseevents:died", &[Arg::Int(7), Arg::Int(99)]);
    run(&mut c, &mut t, 100);
    assert_eq!(c.take_log(), ["[ears] killed\t7\t99\t99\ttrue\t0\t0xBC7992D1\t1.0\t20.0", "[ears] wasted\t2.0"]);

    {
        let mut h = host.borrow_mut();
        h.entities.insert(CAR, EntityInfo { kind: EntityKind::Vehicle, model: 0x2_0000_0011, pos: [1.0, 2.0, 3.0], heading: 0.0, health: 1000, max_health: 1000, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 });
        h.local_vehicle = CAR;
    }
    assert_eq!(sent(&run(&mut c, &mut t, 300)), 1, "once, not every time it looks");
    host.borrow_mut().local_vehicle = 0;
    run(&mut c, &mut t, 300);
    assert_eq!(c.take_log(), ["[ears] entered\t500\t-1\t0x00000011\t0", "[ears] left\t500\t-1\t0x00000011\t0"]);
}

/// Names a script draws, instead of SixM's own tags until it stops.
#[test]
fn playernames_draws_who_is_near() {
    use sixm_lua_client::Draw;
    const STYLE: &str = r#"
        RegisterCommand('style', function()
            exports.playernames:setTemplate(7, '%1 [{{id}}] {{name}} {{what}}')
            exports.playernames:setColour(7, 255, 134, 88)
        end)
        RegisterCommand('hide', function() exports.playernames:setVisible(7, false) end)
    "#;
    let (mut c, host) = setup();
    let mut t = 0;
    host.borrow_mut().camera = Some([0.0, -50.0, 0.0]);
    deliver(&mut c, "playernames", NAMES);
    deliver(&mut c, "style", STYLE);
    let said = |h: &Rc<RefCell<MockHost>>| {
        let texts = h.borrow().drawn.iter().filter_map(|d| if let Draw::Text { text, .. } = d { Some(text.clone()) } else { None }).collect::<Vec<_>>();
        texts
    };
    bea(&mut c, other([11.0, 2.0, 3.0]));
    run(&mut c, &mut t, 600);
    quiet(&mut c);
    assert!(host.borrow().tags_hidden);
    assert_eq!(said(&host), ["Bea"]);
    c.run_command("style");
    run(&mut c, &mut t, 100);
    assert_eq!(said(&host), ["%1 [7] Bea {{what}}"]);
    server_event(&mut c, "sixm:playernames:left", &[Arg::Int(7)]);
    run(&mut c, &mut t, 100);
    assert_eq!(said(&host), ["Bea"]);
    let icons = |h: &Rc<RefCell<MockHost>>| h.borrow().drawn.iter().filter(|d| matches!(d, Draw::Shape { .. })).count();
    assert_eq!(icons(&host), 0);
    {
        let voice = c.voice();
        let mut v = voice.lock();
        let now = v.now_ms;
        v.last_heard.insert(7, now);
    }
    run(&mut c, &mut t, 100);
    assert_eq!(icons(&host), 3, "a loudspeaker while they talk");
    host.borrow_mut().hidden.insert(sixm_lua_client::remote_ped(7));
    run(&mut c, &mut t, 100);
    assert!(said(&host).is_empty(), "behind a wall");
    host.borrow_mut().hidden.clear();
    c.set_remote_players([(7, other([500.0, 2.0, 3.0]))]);
    run(&mut c, &mut t, 100);
    assert!(said(&host).is_empty(), "too far");
    c.set_remote_players([(7, other([11.0, 2.0, 3.0]))]);
    c.run_command("hide");
    run(&mut c, &mut t, 600);
    assert!(said(&host).is_empty());
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "playernames".into() }));
    run(&mut c, &mut t, 100);
    assert!(!host.borrow().tags_hidden, "SixM's own tags are back");
}

/// Other players' peds can be read, and only read.
#[test]
fn another_players_ped_can_be_read() {
    let (mut c, _host) = setup();
    let mut t = 0;
    const LOOK: &str = r#"
        RegisterCommand('look', function()
            local ped = GetPlayerPed(GetPlayerFromServerId(7))
            local p = GetEntityCoords(ped)
            local s = SixM.GetPedSeat(ped)
            print(DoesEntityExist(ped), p.x, GetEntityHealth(ped), IsEntityDead(ped), GetEntityModel(ped), IsPedInAnyVehicle(ped, false), s and s.seat)
        end)
        RegisterCommand('push', function()
            local ped = GetPlayerPed(GetPlayerFromServerId(7))
            SetEntityCoords(ped, 0.0, 0.0, 0.0)
            print('at', GetEntityCoords(ped).x)
        end)
    "#;
    deliver(&mut c, "look", LOOK);
    let mut b = other([20.0, 0.0, 0.0]);
    bea(&mut c, b);
    run(&mut c, &mut t, 100);
    c.take_log();
    c.run_command("look");
    assert_eq!(c.take_log(), ["[look] true\t20.0\t200\tfalse\t171\tfalse\tnil"]);
    b.set(revived_net::proto::flags::DEAD, true);
    b.set_vehicle(Some(revived_net::proto::VehicleState { model: 5, seat: 0, pos: b.pos, ..Default::default() }));
    c.set_remote_players([(7, b)]);
    c.run_command("look");
    assert_eq!(c.take_log(), ["[look] true\t20.0\t0\ttrue\t171\ttrue\t-1"]);
    c.run_command("push");
    assert_eq!(c.take_log().last().unwrap(), "[look] at\t20.0");
    c.set_remote_players([]);
    c.run_command("look");
    assert!(c.take_log()[0].starts_with("[look] false\t0.0\t0"));
}

#[test]
fn chat_opens_with_a_key_and_sends_what_was_typed() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "chat", CHAT);
    deliver(&mut c, "other", "RegisterCommand('wave', function(src, args) print('waved', src, args[1]) end)");
    run(&mut c, &mut t, 100);
    assert!(c.key_mappings().iter().any(|m| m.command == "chat"));

    let mut typed = |c: &mut ClientScripts, end: TextBoxEnd| {
        assert!(c.run_command("/chat"));
        run(c, &mut t, 100);
        assert!(host.borrow().text_box.is_some(), "the box is open");
        host.borrow_mut().text_box_end = Some(end);
        run(c, &mut t, 200)
    };
    let out = typed(&mut c, TextBoxEnd::Accepted("  hello all ".into()));
    let sent: Vec<_> = out.iter().filter(|e| matches!(e, Event::ScriptEvent { .. })).collect();
    assert_eq!(sent.len(), 1, "{out:?}");
    assert!(format!("{sent:?}").contains("_chat:messageEntered"), "{sent:?}");

    assert!(typed(&mut c, TextBoxEnd::Cancelled(String::new())).is_empty());
    assert!(typed(&mut c, TextBoxEnd::Accepted("   ".into())).is_empty());
    typed(&mut c, TextBoxEnd::Accepted("/wave 7".into()));
    typed(&mut c, TextBoxEnd::Accepted("/kick 3 bye".into()));
    let log = c.take_log();
    assert!(log.iter().any(|l| l.contains("waved\t4\t7")), "{log:?}");
    assert_eq!(host.borrow().commands, ["/kick 3 bye"]);
}
