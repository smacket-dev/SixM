//! The client runtime against a mock game, fed the server's events directly (no server): script API,
//! sandbox and budgets on the client, state bag rules, server events, and cleanup on stop and new sessions.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use revived_net::proto::netevent::{pack, split, unpack, Arg, ChunkHead};
use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{BagId, Event, PlayerState, Value};
use revived_net::LinkEvent;
use sixm_lua_client::{ClientScripts, Limits, MockHost};

fn joined(id: u8) -> LinkEvent {
    LinkEvent::Joined { player_id: id, players: vec![(2, "Bea".into())] }
}

/// Announces and delivers a resource as the server would.
fn deliver(c: &mut ClientScripts, name: &str, files: &[(&str, &str)]) {
    let files: Vec<(String, Vec<u8>)> = files.iter().map(|(p, t)| (p.to_string(), t.as_bytes().to_vec())).collect();
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
    for blob in std::iter::once(&list).chain(files.iter().map(|(_, b)| b)) {
        for ev in resource::split(blob) {
            c.on_link_event(&LinkEvent::Event(ev));
        }
    }
}

fn setup(limits: Limits) -> (ClientScripts, Rc<RefCell<MockHost>>) {
    let host = Rc::new(RefCell::new(MockHost {
        player: Some(PlayerState { pos: [1.0, 2.0, 3.0], heading: std::f32::consts::FRAC_PI_2, health: 150, ..Default::default() }),
        ..Default::default()
    }));
    let mut c = ClientScripts::new(limits, Box::new(host.clone()), None);
    c.on_link_event(&joined(7));
    let _ = c.tick(0);
    (c, host)
}

fn server_event(c: &mut ClientScripts, name: &str, args: &[Arg]) {
    for ev in split(name, &pack(args)).unwrap() {
        c.on_link_event(&LinkEvent::Event(ev));
    }
}

/// The script events in `out`, unpacked.
fn sent(out: &[Event]) -> Vec<(String, Vec<Arg>)> {
    let mut r = revived_net::proto::netevent::Reassembly::default();
    out.iter()
        .filter_map(|e| match e {
            Event::ScriptEvent { head, data } => r.push(head.clone(), data.clone()),
            _ => None,
        })
        .map(|(n, p)| (n, unpack(&p).unwrap()))
        .collect()
}

#[test]
fn game_natives_players_vectors_and_commands() {
    let (mut c, host) = setup(Limits::default());
    deliver(&mut c, "demo", &[("client.lua", r#"
        local ped = PlayerPedId()
        local p = GetEntityCoords(ped)
        print(ped, p, p + vector3(1, 1, 1), math.floor(GetEntityHeading(ped) + 0.5), GetEntityHealth(ped), DoesEntityExist(ped), DoesEntityExist(99))
        print(PlayerId(), GetPlayerServerId(PlayerId()), GetPlayerFromServerId(2), GetPlayerFromServerId(3), GetPlayerName(2))
        local ids = GetActivePlayers(); print(#ids, ids[1], ids[2])
        local x, y, z = table.unpack(p); print(x + y + z, vector_length(vector2(3, 4)), #p)
        SixM.ChatLine('hi there')
        SetEntityCoords(ped, vector3(5, 6, 7))
        RegisterCommand('hello', function(src, args, raw) print('cmd', src, args[1], raw) end, false)
        print(pcall(SetEntityCoords, 42, 1.0, 1.0, 1.0))
    "#)]);
    let log = c.take_log();
    assert_eq!(log[0], "started demo");
    assert_eq!(log[1], "[demo] 1\tvector3(1.0, 2.0, 3.0)\tvector3(2.0, 3.0, 4.0)\t90\t150\ttrue\tfalse");
    assert_eq!(log[2], "[demo] 7\t7\t2\t-1\tBea");
    assert_eq!(log[3], "[demo] 2\t2\t7");
    assert_eq!(log[4], "[demo] 6.0\t5.0\t3.7416573867739");
    // FiveM fails quietly on a missing entity; SixM logs it once per native.
    assert_eq!(log[5], "[demo] SetEntityCoords: no entity 42 (logged once)");
    assert_eq!(log[6], "[demo] true");
    assert_eq!(host.borrow().chat, ["hi there"]);
    deliver(&mut c, "wipe", &[("client.lua", "SixM.ClearChat()")]);
    assert!(host.borrow().chat.is_empty());
    assert_eq!(c.take_log(), ["started wipe"]);
    assert_eq!(host.borrow().teleports, [[5.0, 6.0, 7.0]]);
    assert!(c.run_command("hello world"));
    assert_eq!(c.take_log(), ["[demo] cmd\t7\tworld\thello world"]);
    // Out of the world: no ped.
    host.borrow_mut().player = None;
    deliver(&mut c, "late", &[("c.lua", "print(PlayerPedId(), GetEntityCoords(PlayerPedId()))")]);
    assert_eq!(c.take_log(), ["started late", "[late] 0\tvector3(0.0, 0.0, 0.0)"]);
}

#[test]
fn net_events_both_ways_and_unregistered_ones_dropped() {
    let (mut c, _) = setup(Limits::default());
    deliver(&mut c, "net", &[("c.lua", r#"
        RegisterNetEvent('ping', function(n, t) print('ping', n, t.a, source); TriggerServerEvent('pong', n + 1, { b = 'x' }) end)
        AddEventHandler('localonly', function() print('local ran') end)
        print(pcall(TriggerServerEvent, 'big', string.rep('x', 20000)))
        print(pcall(TriggerLatentServerEvent, 'x'))
        TriggerLatentServerEvent('later', 0, 'slow')
    "#)]);
    let log = c.take_log();
    assert!(log[1].contains("false") && log[1].contains("16384"), "{log:?}");
    assert!(log[2].contains("the bytes per second must be a number"), "{log:?}");
    server_event(&mut c, "ping", &[Arg::Int(1), Arg::Map(vec![(Arg::Str(b"a".to_vec()), Arg::Bool(true))])]);
    server_event(&mut c, "localonly", &[]);
    server_event(&mut c, "nobody", &[]);
    // A payload that isn't MessagePack.
    c.on_link_event(&LinkEvent::Event(Event::ScriptEvent { head: ChunkHead::First { name: "ping".into(), total: 2 }, data: vec![0xc1, 0] }));
    // A latent event waits while the connection is busy.
    c.set_latent_room(0);
    let out = c.tick(10);
    assert!(!out.iter().any(|e| matches!(e, Event::Latent { .. })), "{out:?}");
    assert_eq!(c.take_log()[0], "[net] ping\t1\ttrue\t65535");
    assert_eq!(sent(&out), [("pong".to_string(), vec![Arg::Int(2), Arg::Map(vec![(Arg::Str(b"b".to_vec()), Arg::Str(b"x".to_vec()))])])]);
    assert_eq!((c.stats.unregistered_events, c.stats.malformed_events, c.stats.sent_events), (2, 1, 1));
    c.set_latent_room(1);
    assert!(matches!(&c.tick(20)[..], [Event::Latent { id: 1, .. }]));
}

#[test]
fn state_bags_on_the_client() {
    let (mut c, _) = setup(Limits::default());
    c.on_link_event(&LinkEvent::Event(Event::StateSet { bag: BagId::Global, key: "motd".into(), rev: 1, value: Some(Value::Str("hi".into())) }));
    deliver(&mut c, "st", &[("c.lua", r#"
        AddStateBagChangeHandler('score', nil, function(bag, key, value) print('changed', bag, key, value) end)
        print(GlobalState.motd, LocalPlayer.state.score)
        LocalPlayer.state.score = 5
        LocalPlayer.state:set('secret', 'mine', false)
        print(pcall(function() GlobalState.motd = 'no' end))
        print(pcall(function() Player(2).state.score = 1 end))
    "#)]);
    let out = c.tick(10);
    let log = c.take_log();
    assert_eq!(log[1], "[st] hi\tnil");
    assert!(log[2].contains("GlobalState is read-only on clients"), "{log:?}");
    assert!(log[3].contains("only write its own player's state bag"), "{log:?}");
    assert_eq!(log[4], "[st] changed\tplayer:7\tscore\t5");
    let writes: Vec<&Event> = out.iter().filter(|e| matches!(e, Event::StateWrite { .. })).collect();
    assert_eq!(writes, [&Event::StateWrite { bag: BagId::Player(7), key: "score".into(), value: Some(Value::Int(5)) }], "local-only writes aren't sent");
    // The server's change reaches handlers.
    c.on_link_event(&LinkEvent::Event(Event::StateSet { bag: BagId::Player(7), key: "score".into(), rev: 3, value: Some(Value::Int(9)) }));
    let _ = c.tick(20);
    assert_eq!(c.take_log(), ["[st] changed\tplayer:7\tscore\t9"]);
}

#[test]
fn scripts_wait_for_their_resources_files_but_not_forever() {
    let (mut c, _) = setup(Limits::default());
    c.files_coming(true);
    deliver(&mut c, "a", &[("c.lua", "print('a starts', debug.getinfo(1, 'S').short_src)")]);
    let _ = c.tick(100);
    assert_eq!(c.take_log(), [""; 0]);
    c.files_coming(false);
    let _ = c.tick(200);
    assert_eq!(c.take_log().last().map(String::as_str), Some("[a] a starts\t@a/c.lua"));
    // Again, and nothing comes; progress starts the wait over.
    c.files_coming(true);
    deliver(&mut c, "b", &[("c.lua", "print('b starts')")]);
    let _ = c.tick(1_000);
    c.loading_progress(0.5);
    for t in [20_000, 49_000] {
        let _ = c.tick(t);
        assert_eq!(c.take_log(), [""; 0], "{t}");
    }
    let _ = c.tick(50_000);
    let log = c.take_log();
    assert!(log[0].contains("files haven't arrived") && log.last().unwrap() == "[b] b starts", "{log:?}");
}

#[test]
fn sandbox_budgets_and_cleanup_hold_on_the_client() {
    let limits = Limits { memory: 4 * 1024 * 1024, call: Duration::from_millis(50), start: Duration::from_millis(100), threads: 100, ..Limits::default() };
    let (mut c, _) = setup(limits);
    deliver(&mut c, "bad", &[("c.lua", r#"
        print(io, debug.getupvalue, require, dofile, loadfile, string.dump, os.execute)
        print(pcall(load, string.char(27) .. 'Lua'))
        CreateThread(function() while true do end end)
        CreateThread(function() local t = {} while true do t[#t + 1] = string.rep('x', 1024 * 1024) Wait(0) end end)
        CreateThread(function() while true do Wait(10) end end)
        RegisterNetEvent('x', function() end)
    "#)]);
    for t in 0..40 {
        let _ = c.tick(t * 5);
    }
    let log = c.take_log().join("\n");
    assert!(log.contains("[bad] nil\tnil\tnil\tnil\tnil\tnil\tnil"), "{log}");
    assert!(log.contains("script ran past its time budget"), "{log}");
    assert!(log.contains("out of memory") || log.contains("not enough memory"), "{log}");
    let stats = c.engine().stats("bad").unwrap();
    assert!(stats.memory <= 4 * 1024 * 1024);
    assert!(stats.threads >= 1, "the well-behaved thread keeps running");
    // The server stops it: everything it made goes.
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "bad".into() }));
    assert!(c.engine().stats("bad").is_none());
    assert!(!c.engine().is_net_event("x"));
    // A new session stops everything until the server announces it again.
    deliver(&mut c, "again", &[("c.lua", "AddEventHandler('onClientResourceStop', function(n) print('bye', n) end)")]);
    c.on_link_event(&joined(8));
    assert!(c.resources().is_empty());
    assert!(c.take_log().iter().any(|l| l == "[again] bye\tagain"));
}

#[test]
fn other_script_languages_refuse_the_start() {
    let (mut c, _) = setup(Limits::default());
    deliver(&mut c, "py", &[("client.py", "print(1)")]);
    assert!(c.resources().is_empty());
    let log = c.take_log();
    assert!(log[0].contains("runs Lua (.lua) and JavaScript (.js) scripts only"), "{log:?}");
}

#[test]
fn javascript_client_scripts_use_the_same_natives_events_and_state() {
    let (mut c, host) = setup(Limits::default());
    deliver(&mut c, "jsdemo", &[
        ("shared.lua", "SharedValue = 'from lua'\nexports('lua_side', function(n) return n + 1 end)"),
        ("client.js", r#"
            if (typeof SetEntityRoutingBucket !== 'undefined') throw new Error('server natives leaked into client scripts');
            for (const name of ['require', 'process', 'Buffer']) if (name in globalThis) throw new Error(name + ' leaked into client scripts');
            const ped = PlayerPedId();
            try { Entity(ped); throw new Error('a player has no entity bag'); } catch (e) { if (!(e instanceof TypeError)) throw e; }
            const p = GetEntityCoords(ped);
            console.log(ped, JSON.stringify(p), Math.round(GetEntityHeading(ped)), PlayerId(), GetPlayerName(2));
            console.log(exports.jsdemo.lua_side(41), JSON.stringify(GetActivePlayers()));
            SixM.ChatLine('hi from js');
            SetEntityCoords(ped, 5.0, 6.0, 7.0);
            LocalPlayer.state.set('ready', true, true);
            console.log('ready', LocalPlayer.state.ready);
            try { Player(2).state.x = 1; } catch (e) { console.log('refused', e.message.length > 0); }
            onNet('srv:hello', (who) => console.log('server says', who, source));
            RegisterCommand('jshello', (src, args, raw) => {
                console.log('cmd', src, args[0], raw);
                emitNet('cl:pong', { n: 1, list: ['a'] });
            }, false);
        "#),
    ]);
    let log = c.take_log();
    assert_eq!(log[0], "started jsdemo");
    assert_eq!(log[1], "[jsdemo] 1 [1,2,3] 90 7 Bea");
    assert_eq!(log[2], "[jsdemo] 42 [2,7]");
    assert_eq!(log[3], "[jsdemo] ready true");
    assert_eq!(log[4], "[jsdemo] refused true");
    assert_eq!(host.borrow().chat, ["hi from js"]);
    assert_eq!(host.borrow().teleports, [[5.0, 6.0, 7.0]]);
    server_event(&mut c, "srv:hello", &[Arg::Str(b"server".to_vec())]);
    assert_eq!(c.take_log(), ["[jsdemo] server says server 65535"]);
    assert!(c.run_command("jshello world"));
    assert_eq!(c.take_log(), ["[jsdemo] cmd 7 world jshello world"]);
    let out = c.tick(10);
    let events = sent(&out);
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].0, "cl:pong");
}

#[test]
fn the_typescript_typings_declare_every_client_native() {
    let (mut c, _) = setup(Limits::default());
    deliver(&mut c, "d", &[("c.js", "")]);
    let natives = c.engine().host().natives("d");
    assert!(natives.len() > 40, "{natives:?}");
    let types = concat!(include_str!("../../sixm-js/types/shared.d.ts"), include_str!("../../sixm-js/types/client.d.ts"));
    const SKIP: [&str; 3] = ["Citizen", "CreateThread", "SetTimeout"];
    let missing: Vec<&String> = natives
        .iter()
        .filter(|p| !SKIP.contains(&p.split('.').next().unwrap()))
        .filter(|p| !types.contains(&format!("function {}(", p.rsplit('.').next().unwrap())))
        .collect();
    assert!(missing.is_empty(), "add these to crates/sixm-js/types/client.d.ts (or shared.d.ts): {missing:?}");
}

#[test]
fn the_lua_typings_match_the_client_natives() {
    let (mut c, _) = setup(Limits::default());
    deliver(&mut c, "d", &[("c.lua", "")]);
    let mut natives = c.engine().host().natives("d");
    // Lua's own: not forwarded to other languages.
    natives.extend(sixm_lua_core::LUA_ONLY.iter().filter(|n| !n.contains("Client")).map(|n| n.to_string()));
    let types = concat!(include_str!("../../sixm-lua-core/types/shared.lua"), include_str!("../../sixm-lua-core/types/client.lua"));
    assert_eq!(sixm_natives::lua::gaps(&natives, types), (vec![], vec![]), "(untyped, typed but missing): see crates/sixm-natives/src/lua.rs");
}

/// SixM v0.3 (protocol 9): voice natives change the shared controls, and the voice engine turns them into what
/// the server must know; a JS script reaches the same natives.
#[test]
fn voice_natives_drive_the_engine() {
    let (c, _) = setup(Limits::default());
    let mut engine = sixm_voice::VoiceEngine::new(c.voice());
    let mut c = c;
    engine.on_link_event(&joined(7));
    deliver(&mut c, "radio", &[("client.lua", r#"
        MumbleSetTalkerProximity(40.0)
        MumbleAddVoiceTargetPlayerByServerId(1, 2)
        MumbleAddVoiceTargetChannel(1, 77)
        MumbleSetVoiceTarget(1)
        MumbleAddVoiceChannelListen(5)
        MumbleSetVolumeOverrideByServerId(2, 0.5)
        MumbleSetAudioOutputDistance(25.0)
        print(MumbleGetTalkerProximity(), MumbleGetVoiceTarget(), MumbleIsVoiceChannelListen(5), MumbleIsConnected(), NetworkIsPlayerTalking(2))
        print(MumbleGetVoiceChannelFromServerId(GetPlayerServerId(PlayerId())), MumbleGetVoiceChannelFromServerId(2), pcall(MumbleSetVoiceTarget, 31))
    "#), ("c.js", "MumbleSetVoiceChannel(9); MumbleSetTalkerProximity(5000); console.log(MumbleGetVoiceChannelFromServerId(7), MumbleGetTalkerProximity());")]);
    let log = c.take_log().join("\n").replace('\t', " ");
    assert!(log.contains("[radio] 40.0 1 true true false"), "{log}");
    assert!(log.contains("[radio] 0 -1 false"), "{log}");
    assert!(log.contains("9 1000"), "{log}");
    let out = engine.poll(0);
    assert_eq!(
        out.events,
        vec![
            Event::VoiceSetup { range: 1000.0, channel: 9, listen: vec![5] },
            Event::VoiceTarget { target: 1, players: vec![2], channels: vec![77] },
        ]
    );
    let ctl = c.voice();
    let st = ctl.lock();
    assert_eq!((st.target, st.output_distance, st.gain_for(2)), (1, 25.0, 0.5));
}

/// SixM v0.4: the submix example of FiveM's voice documentation, and what is left when its resource stops.
#[test]
fn submix_natives_set_up_the_voice_mixer() {
    let (mut c, _) = setup(Limits::default());
    deliver(&mut c, "radio", &[("client.lua", r#"
        radio = CreateAudioSubmix('Radio')
        SetAudioSubmixEffectRadioFx(radio, 0)
        SetAudioSubmixEffectParamInt(radio, 0, `default`, 1)
        SetAudioSubmixEffectParamFloat(radio, 0, GetHashKey('freq_low'), 389.0)
        SetAudioSubmixEffectParamFloat(radio, 0, `freq_hi`, 3248.0)
        MumbleSetSubmixForServerId(2, radio)
        AddAudioSubmixOutput(radio, 0)
        SetAudioSubmixOutputVolumes(radio, 0, 1.0, 0.25, 0.0, 0.0, 1.0, 1.0)
        local phone = CreateAudioSubmix('Phone')
        AddAudioSubmixOutput(phone, radio)
        AddAudioSubmixOutput(radio, phone)
        SixM.SetSubmixForEveryone(phone)
        print(radio, CreateAudioSubmix('Radio') == radio, phone)
        SetAudioSubmixEffectParamInt(radio, 0, `nonsense`, 1)
        SetAudioSubmixEffectParamInt(radio, 0, `nonsense`, 1)
        SetAudioSubmixEffectRadioFx(99, 0)
        MumbleSetSubmixForServerId(3, 99)
        MumbleSetSubmixForServerId('nobody', radio)
    "#)]);
    assert_eq!(c.take_log()[1..], [
        "[radio] MumbleSetSubmixForServerId: the submix has no output, so nobody will hear it: AddAudioSubmixOutput(submix, 0) connects it to the speakers (logged once)",
        "[radio] AddAudioSubmixOutput: that would lead the sound back into itself (logged once)",
        "[radio] 8\ttrue\t9",
        "[radio] SetAudioSubmixEffectParamInt: the radio effect has no such parameter (logged once)",
        "[radio] SetAudioSubmixEffectRadioFx: there is no such submix (logged once)",
        "[radio] MumbleSetSubmixForServerId: there is no such submix (logged once)",
    ]);
    let ctl = c.voice();
    {
        let s = &ctl.lock().submixes;
        let radio = s.get(8).unwrap();
        let fx = radio.effects[0].unwrap();
        assert_eq!((fx.enabled, fx.low, fx.high), (true, 389.0, 3248.0));
        assert_eq!((radio.outputs[0].to, radio.outputs[0].volume), (0, [1.0, 0.25]));
        assert_eq!((s.of(2), s.of(5)), (Some(8), Some(9)));
    }
    deliver(&mut c, "js", &[("c.js", "const s = CreateAudioSubmix('Js'); AddAudioSubmixOutput(s, 0); MumbleSetSubmixForServerId(2, -1); MumbleSetSubmixForServerId(5, s); console.log(s);")]);
    assert_eq!(c.take_log(), ["started js", "[js] 10"]);
    let both = || {
        let c = ctl.lock();
        (c.submixes.of(2), c.submixes.of(5))
    };
    assert_eq!(both(), (Some(9), Some(10)));
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "radio".into() }));
    assert_eq!(c.take_log(), ["[radio] cleanup: 0 checkpoints, 0 gamer tags and 2 voice submixes removed", "stopped radio"]);
    assert_eq!(both(), (None, Some(10)), "the other resource keeps its own");
    assert!(ctl.lock().submixes.get(8).is_none());
}

/// SixM v0.2 (protocol 12): IPL, interior and door system natives act on this player's game (as in FiveM), and
/// a game without them logs once per native and returns FiveM's empty values.
#[test]
fn map_natives_change_the_local_game() {
    let (mut c, host) = setup(Limits::default());
    host.borrow_mut().interiors.push((42, [100.0, 200.0, 30.0]));
    deliver(&mut c, "map", &[("c.lua", r#"
        RequestIpl('Hei_Carrier'); RemoveIpl('gone')
        print(IsIplActive('hei_carrier'), IsIplActive('gone'))
        local i = GetInteriorAtCoords(vector3(101.0, 200.0, 30.0))
        ActivateInteriorEntitySet(i, 'set_a'); RefreshInterior(i)
        print(i, IsInteriorEntitySetActive(i, 'SET_A'), GetInteriorAtCoords(0.0, 0.0, 0.0))
        AddDoorToSystem('front', 'v_door', 1.0, 2.0, 3.0, false, false, false)
        DoorSystemSetDoorState('front', 1, false, false); DoorSystemSetOpenRatio('front', 2.0, false, false)
        print(IsDoorRegisteredWithSystem('front'), DoorSystemGetDoorState('front'), DoorSystemGetOpenRatio('front'))
        RemoveDoorFromSystem('front')
        print(IsDoorRegisteredWithSystem('front'), DoorSystemGetDoorState('front'), (pcall(DoorSystemSetDoorState, 'front', 9)))
    "#)]);
    let log = c.take_log();
    assert_eq!(&log[1..], [
        "[map] true\tfalse",
        "[map] 42\ttrue\t0",
        "[map] true\t1\t1.0",
        "[map] false\t0\tfalse",
    ], "{log:?}");
    assert_eq!(host.borrow().refreshed, [42]);
    host.borrow_mut().off.insert(sixm_lua_client::Feature::Ipls, "not mapped yet".into());
    deliver(&mut c, "off", &[("c.lua", "RequestIpl('a'); RequestIpl('b'); print(IsIplActive('hei_carrier'))")]);
    assert_eq!(c.take_log(), [
        "started off",
        "[off] RequestIpl is turned off in this game (not mapped yet); calls do nothing",
        "[off] IsIplActive is turned off in this game (not mapped yet); calls do nothing",
        "[off] false",
    ]);
}

#[test]
fn scripts_know_of_resources_that_start_later() {
    let (mut c, _) = setup(Limits::default());
    let mut all = Vec::new();
    for (name, code, more) in [("a", "print(GetResourceState('a'), GetResourceState('b'), GetResourceState('c'))", true), ("b", "", false)] {
        let files = vec![("c.lua".to_string(), code.as_bytes().to_vec())];
        let list = FileList::of(&files).encode();
        c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more }));
        all.extend([list, files[0].1.clone()]);
    }
    for ev in all.iter().flat_map(|b| resource::split(b)) {
        c.on_link_event(&LinkEvent::Event(ev));
    }
    let log = c.take_log();
    assert!(log.contains(&"[a] starting\tstopped\tmissing".to_string()), "{log:?}");
}
