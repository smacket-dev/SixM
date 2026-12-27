//! SixM's stock resources (resources/[sixm]) on the server through the real resource manager: chat routing,
//! hooks and cancellation, function references into exports, map and game type changes with spawn points,
//! the session host handshake, the player cap and interiors loaded per routing bucket.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use revived_proto::netevent::{unpack, Arg};
use sixm_lua::{ClientEventTarget, ConnectOutcome, Limits, LuaRuntime, MapChange, ScriptValue, WorldOp};
use sixm_resources::{Manager, Runtime};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        loop {
            let seq = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("sixm-stock-{}-{seq}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create fixture: {e}"),
            }
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

fn resource(root: &Path, name: &str, manifest: &str, files: &[(&str, &str)]) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta6'\n{manifest}\n")).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
}

fn setup(extra: impl FnOnce(&Path)) -> (Fixture, Manager<LuaRuntime>) {
    let dir = Fixture::new();
    let stock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/[sixm]");
    copy_dir(&stock, &dir.0.join("[sixm]"));
    extra(&dir.0);
    let m = Manager::new(&dir.0, LuaRuntime::new(&dir.0, Limits::default()));
    (dir, m)
}

fn run(m: &mut Manager<LuaRuntime>, line: &str) {
    let out = m.run_line(line).unwrap().unwrap();
    assert!(out.ok(), "{line}: {:?}", out.events);
}

/// Runs the console commands scripts queued (`ExecuteCommand`) until none are left.
fn drain_commands(m: &mut Manager<LuaRuntime>) {
    for _ in 0..8 {
        let cmds = m.runtime_mut().take_console_calls();
        if cmds.is_empty() {
            return;
        }
        for c in cmds {
            match c {
                sixm_lua::ConsoleCall::Line { line, .. } => run(m, &line),
                sixm_lua::ConsoleCall::Resource { verb, name, .. } => run(m, &format!("{verb} {name}")),
                c => panic!("{c:?}"),
            }
        }
    }
}

fn log(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    m.runtime_mut().take_log().into_iter().map(|l| {
        assert!(!l.error, "script error: [{}] {}", l.resource, l.text);
        format!("[{}] {}", l.resource, l.text)
    }).collect()
}

fn sent(m: &mut Manager<LuaRuntime>) -> Vec<(ClientEventTarget, String, Vec<Arg>)> {
    m.runtime_mut().take_client_events().into_iter().map(|e| (e.target, e.name, unpack(&e.payload).unwrap())).collect()
}

fn s(text: &str) -> Arg {
    Arg::Str(text.as_bytes().to_vec())
}

fn field<'a>(map: &'a Arg, key: &str) -> Option<&'a Arg> {
    let Arg::Map(items) = map else { return None };
    items.iter().find(|(k, _)| *k == s(key)).map(|(_, v)| v)
}

fn typed(m: &mut Manager<LuaRuntime>, id: u8, text: &str) {
    let white = ScriptValue::Table((1..=3).map(|i| (ScriptValue::Int(i), ScriptValue::Int(255))).collect());
    m.runtime_mut().trigger_net_event(id, "_chat:messageEntered", vec![ScriptValue::str("forged"), white, ScriptValue::str(text)]);
}

#[test]
fn chat_routes_typed_lines_through_hooks_and_chat_message() {
    let (_dir, mut m) = setup(|root| {
        resource(root, "moderation", "server_script 'server.lua'", &[("server.lua", r#"
            exports.chat:registerMessageHook(function(src, msg, hook)
                if msg.args[2]:find('secret') then hook.cancel() return end
                if msg.args[2]:sub(1, 1) == '!' then
                    hook.updateMessage({ template = '[shout] {0}: {1}', args = { msg.args[1], msg.args[2]:sub(2) } })
                end
                if msg.args[2] == 'just me' then hook.setRouting(src) end
            end)
            AddEventHandler('chatMessage', function(src, author, text)
                print('chatMessage', src, author, text)
                if text == 'drop' then CancelEvent() end
            end)
            AddEventHandler('fixture:announce', function()
                exports.chat:addMessage(-1, { color = { 255, 0, 0 }, args = { 'Server', 'restart soon' } })
                exports.chat:addMessage(2, 'only for 2')
            end)
        "#)]);
    });
    for r in ["chat", "moderation"] {
        run(&mut m, &format!("ensure {r}"));
    }
    assert!(m.runtime().is_net_event("_chat:messageEntered"), "the server hands typed lines to chat");
    m.runtime_mut().player_joined(2, "Ann");
    m.runtime_mut().player_joined(5, "Bo");
    log(&mut m);

    typed(&mut m, 2, "hello all");
    assert_eq!(log(&mut m), ["[moderation] chatMessage\t2\tAnn\thello all"]);
    let out = sent(&mut m);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!((out[0].0, out[0].1.as_str()), (ClientEventTarget::All, "chat:addMessage"));
    // The author is the player's name, not what the client claimed.
    assert_eq!(field(&out[0].2[0], "args"), Some(&Arg::Array(vec![s("Ann"), s("hello all")])));

    typed(&mut m, 5, "!go go");
    let out = sent(&mut m);
    assert_eq!(field(&out[0].2[0], "template"), Some(&s("[shout] {0}: {1}")));
    assert_eq!(field(&out[0].2[0], "args"), Some(&Arg::Array(vec![s("Bo"), s("go go")])));
    log(&mut m);

    typed(&mut m, 5, "the secret");
    assert!(sent(&mut m).is_empty(), "a hook canceled it");
    assert!(log(&mut m).is_empty(), "chatMessage doesn't run for a canceled line");
    typed(&mut m, 5, "drop");
    assert!(sent(&mut m).is_empty(), "chatMessage canceled it");
    log(&mut m);
    typed(&mut m, 5, "just me");
    assert_eq!(sent(&mut m)[0].0, ClientEventTarget::Player(5));
    log(&mut m);

    m.runtime_mut().trigger_event("fixture:announce", vec![]);
    let out = sent(&mut m);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].0, ClientEventTarget::All);
    assert_eq!(field(&out[0].2[0], "args"), Some(&Arg::Array(vec![s("Server"), s("restart soon")])));
    assert_eq!(out[1].0, ClientEventTarget::Player(2));
    assert_eq!(field(&out[1].2[0], "args"), Some(&Arg::Array(vec![s("only for 2")])));

    // Hooks go with the resource that registered them.
    run(&mut m, "stop moderation");
    typed(&mut m, 5, "the secret");
    assert_eq!(sent(&mut m).len(), 1);
    // Without chat, nobody registered the event: the server relays lines itself.
    run(&mut m, "stop chat");
    assert!(!m.runtime().is_net_event("_chat:messageEntered"));
}

#[test]
fn function_references_reach_their_owner_and_end_with_it() {
    let (_dir, mut m) = setup(|root| {
        resource(root, "keeper", "server_script 'server.lua'", &[("server.lua", r#"
            local saved
            exports('keep', function(fn) saved = fn return type(fn) end)
            exports('call', function(...) return saved(...) end)
        "#)]);
        resource(root, "user", "server_script 'server.lua'", &[("server.lua", r#"
            local calls = 0
            local function cb(a, b, reply)
                calls = calls + 1
                return a + b, reply(calls)
            end
            AddEventHandler('fixture:go', function()
                print(exports.keeper:keep(cb))
                print(exports.keeper:call(2, 3, function(n) return 'reply ' .. n end))
                print(exports.keeper:keep(cb), exports.keeper:call(1, 1, function(n) return n * 10 end))
            end)
        "#)]);
        resource(root, "late", "server_script 'server.lua'", &[("server.lua", r#"
            AddEventHandler('fixture:late', function()
                print(pcall(function() return exports.keeper:call(1, 2, print) end))
            end)
        "#)]);
    });
    for r in ["keeper", "user", "late"] {
        run(&mut m, &format!("ensure {r}"));
    }
    m.runtime_mut().trigger_event("fixture:go", vec![]);
    assert_eq!(log(&mut m), ["[user] function", "[user] 5\treply 1", "[user] function\t2\t20"]);
    // The owner stopped: calling its function now is an error, not a call into a fresh copy.
    run(&mut m, "restart user");
    m.runtime_mut().trigger_event("fixture:late", vec![]);
    let out: Vec<String> = m.runtime_mut().take_log().into_iter().map(|l| l.text).collect();
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].starts_with("false") && out[0].contains("function reference into user"), "{out:?}");
}

const RACE_MAP: &str = r#"
-- a map file is read, never run
spawnpoint 'a_m_y_runner' { x = 10.5, y = -20.0, z = 30.0, heading = 90.0 }
spawnpoint { x = 11, y = -21, z = 31 }
os.exit() -- ignored: not a spawnpoint line
"#;

#[test]
fn mapmanager_tracks_maps_and_game_types_and_sends_spawn_points() {
    let (_dir, mut m) = setup(|root| {
        resource(root, "race", "resource_type 'gametype' { name = 'Race' }", &[]);
        resource(root, "tour", "resource_type 'gametype' { name = 'Tour' }", &[]);
        resource(root, "city", "resource_type 'map' { gameTypes = { race = true } }\nmap 'map.lua'", &[("map.lua", RACE_MAP)]);
        resource(root, "coast", "resource_type 'map' { gameTypes = { race = true, tour = true } }\nspawnpoint 'a_f_y_beach' { x = 1.0, y = 2.0, z = 3.0 }", &[]);
        resource(root, "probe", "server_script 'server.lua'", &[("server.lua", r#"
            for _, e in ipairs({ 'onMapStart', 'onMapStop', 'onGameTypeStart', 'onGameTypeStop', 'mapmanager:roundEnded' }) do
                AddEventHandler(e, function(name) print(e, name) end)
            end
            AddEventHandler('fixture:ask', function()
                local mm = exports.mapmanager
                local maps = {}
                for name in pairs(mm:getMaps()) do maps[#maps + 1] = name end
                table.sort(maps)
                print(mm:getCurrentGameType(), mm:getCurrentMap(), table.concat(maps, ','),
                    mm:doesMapSupportGameType('race', 'city'), mm:doesMapSupportGameType('tour', 'city'))
            end)
            AddEventHandler('fixture:change', function(map) exports.mapmanager:changeMap(map) end)
            AddEventHandler('fixture:type', function(t) exports.mapmanager:changeGameType(t) end)
            AddEventHandler('fixture:round', function() exports.mapmanager:roundEnded() end)
        "#)]);
    });
    for r in ["mapmanager", "probe", "race", "city"] {
        run(&mut m, &format!("ensure {r}"));
    }
    let lines = log(&mut m);
    assert!(lines.contains(&"[probe] onGameTypeStart\trace".to_string()), "{lines:?}");
    assert!(lines.contains(&"[mapmanager] map city started with 2 spawn points".to_string()), "{lines:?}");
    assert!(lines.contains(&"[probe] onMapStart\tcity".to_string()), "{lines:?}");
    let out = sent(&mut m);
    let (target, name, args) = out.last().unwrap();
    assert_eq!((*target, name.as_str()), (ClientEventTarget::All, "mapmanager:state"));
    assert_eq!(&args[..2], &[s("race"), s("city")]);
    let Arg::Array(spawns) = &args[2] else { panic!("{args:?}") };
    assert_eq!(spawns.len(), 2);
    assert_eq!(field(&spawns[0], "model"), Some(&s("a_m_y_runner")));
    assert_eq!(field(&spawns[0], "x"), Some(&Arg::Float(10.5)));
    assert_eq!(field(&spawns[1], "heading"), Some(&Arg::Float(0.0)));

    m.runtime_mut().trigger_event("fixture:ask", vec![]);
    assert_eq!(log(&mut m), ["[probe] race\tcity\tcity\ttrue\tfalse"]);

    // A late joiner asks for the state.
    m.runtime_mut().player_joined(3, "Cy");
    m.runtime_mut().trigger_net_event(3, "mapmanager:hello", vec![]);
    assert_eq!(sent(&mut m)[0].0, ClientEventTarget::Player(3));

    m.runtime_mut().trigger_event("fixture:change", vec![ScriptValue::str("coast")]);
    drain_commands(&mut m);
    assert!(!m.is_running("city") && m.is_running("coast"));
    let lines = log(&mut m);
    assert!(lines.contains(&"[probe] onMapStop\tcity".to_string()) && lines.contains(&"[probe] onMapStart\tcoast".to_string()), "{lines:?}");
    let out = sent(&mut m);
    let Arg::Array(spawns) = &out.last().unwrap().2[2] else { panic!() };
    assert_eq!(field(&spawns[0], "model"), Some(&s("a_f_y_beach")));

    // A new game type keeps a map that supports it, and the old game type stops.
    m.runtime_mut().trigger_event("fixture:type", vec![ScriptValue::str("tour")]);
    drain_commands(&mut m);
    assert!(m.is_running("tour") && !m.is_running("race") && m.is_running("coast"));
    log(&mut m);
    m.runtime_mut().trigger_event("fixture:ask", vec![]);
    assert_eq!(log(&mut m), ["[probe] tour\tcoast\tcity,coast\ttrue\tfalse"]);

    // Back to race on city, then a round end rotates to the next race map.
    m.runtime_mut().trigger_event("fixture:type", vec![ScriptValue::str("race")]);
    drain_commands(&mut m);
    m.runtime_mut().trigger_event("fixture:round", vec![]);
    m.runtime_mut().tick(100);
    drain_commands(&mut m);
    assert!(m.is_running("race") && m.is_running("city") && !m.is_running("coast"), "{:?}", log(&mut m));
    let lines = log(&mut m);
    assert!(lines.contains(&"[probe] mapmanager:roundEnded\tnil".to_string()), "{lines:?}");
}

#[test]
fn sessionmanager_answers_host_requests() {
    let (_dir, mut m) = setup(|_| {});
    run(&mut m, "ensure sessionmanager");
    for (id, n) in [(1, "A"), (2, "B"), (3, "C")] {
        m.runtime_mut().player_joined(id, n);
    }
    let ask = |m: &mut Manager<LuaRuntime>, id: u8, event: &str| {
        m.runtime_mut().trigger_net_event(id, event, vec![]);
        sent(m).into_iter().map(|(t, n, a)| (t, n, a)).collect::<Vec<_>>()
    };
    let result = |t, r: &str| (t, "sessionHostResult".to_string(), vec![s(r)]);
    assert_eq!(ask(&mut m, 1, "hostingSession"), [result(ClientEventTarget::Player(1), "go")]);
    assert_eq!(ask(&mut m, 2, "hostingSession"), [result(ClientEventTarget::Player(2), "wait")]);
    assert!(ask(&mut m, 2, "hostedSession").is_empty(), "only the host confirms");
    assert_eq!(ask(&mut m, 1, "hostedSession"), [result(ClientEventTarget::Player(2), "free")]);
    assert_eq!(ask(&mut m, 3, "hostingSession"), [result(ClientEventTarget::Player(3), "free")]);
    // The host left: the next one to ask hosts.
    m.runtime_mut().player_dropped(1, "left");
    assert_eq!(ask(&mut m, 3, "hostingSession"), [result(ClientEventTarget::Player(3), "go")]);
    assert_eq!(ask(&mut m, 2, "hostingSession"), [result(ClientEventTarget::Player(2), "wait")]);
    // A host that never confirms is let go after 5 seconds.
    m.runtime_mut().tick(6000);
    assert_eq!(sent(&mut m), [result(ClientEventTarget::Player(2), "free")]);
}

#[test]
fn hardcap_refuses_joins_when_full() {
    let (_dir, mut m) = setup(|_| {});
    m.runtime_mut().convar("sv_maxClients", "2");
    run(&mut m, "ensure hardcap");
    m.runtime_mut().player_joined(1, "A");
    m.runtime_mut().player_connecting(1000, "B", vec![]);
    m.runtime_mut().tick(10);
    assert_eq!(m.runtime_mut().take_connect_outcomes(), [ConnectOutcome::Done { temp: 1000, verdict: Ok(()) }]);
    m.runtime_mut().player_joined(2, "B");
    m.runtime_mut().player_connecting(1001, "C", vec![]);
    m.runtime_mut().tick(20);
    let out = m.runtime_mut().take_connect_outcomes();
    assert!(matches!(&out[..], [ConnectOutcome::Done { temp: 1001, verdict: Err(why) }] if why.contains("full (2/2")), "{out:?}");
}

/// The map changes scripts queued, as `bucket name state` (entity sets with their point), sorted.
fn map_ops(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    let mut out: Vec<String> = m
        .runtime_mut()
        .take_world_ops()
        .into_iter()
        .map(|op| match op {
            WorldOp::Map { bucket, change: MapChange::Ipl { name, state } } => format!("{bucket} {name} {state}"),
            WorldOp::Map { bucket, change: MapChange::EntitySet { pos, name, state } } => format!("{bucket} {pos:?} {name} {state}"),
            other => panic!("{other:?}"),
        })
        .collect();
    out.sort();
    out
}

/// Every name here is made up: SixM ships no list of the game's IPLs.
const TEST_INTERIORS: &str = r#"[
    { "id": "club", "label": "Test club", "category": "venue", "x": 10.5, "y": -20.0, "z": 30.0,
      "ipls": ["Fixture_Club"], "removeIpls": ["fixture_club_closed"], "entitySets": { "set_bar": true, "set_dust": false } },
    { "id": "closed-club", "ipls": ["fixture_club_closed", "fixture_fence"] },
    { "id": "club", "ipls": ["fixture_again"] },
    { "id": "no-place", "entitySets": { "set_bar": true } },
    { "id": "both", "ipls": ["fixture_a"], "removeIpls": ["FIXTURE_A"] },
    { "id": "bad name", "ipls": ["fixture_a"] },
    { "id": "empty" },
    { "id": "control", "ipls": ["fixture\nname"] }
]"#;

const INTERIOR_PROBE: &str = r#"
    AddEventHandler('fixture:load', function(id, bucket) print('load', id, exports.interiors:loadInterior(id, bucket)) end)
    AddEventHandler('fixture:unload', function(id, bucket) print('unload', id, exports.interiors:unloadInterior(id, bucket)) end)
    AddEventHandler('fixture:list', function(bucket)
        local i = exports.interiors
        print(table.concat(i:getInteriors(), ','), table.concat(i:getInteriors('venue'), ','),
            table.concat(i:getLoadedInteriors(bucket), ','), i:isInteriorLoaded('club', bucket))
    end)
    AddEventHandler('fixture:info', function()
        local c = exports.interiors:getInterior('club')
        print(c.label, c.category, c.resource, c.x, c.ipls[1], c.removeIpls[1], c.entitySets.set_bar, c.entitySets.set_dust)
        print(exports.interiors:getInterior('nope'), (pcall(function() exports.interiors:loadInterior('club', 256) end)))
    end)
    AddEventHandler('fixture:big', function()
        local names = {}
        for n = 1, 512 do names[n] = 'fixture_big_' .. n end
        print('added', exports.interiors:registerInteriors({ { id = 'big', ipls = names } }))
    end)
"#;

fn interiors_setup() -> (Fixture, Manager<LuaRuntime>) {
    let (dir, mut m) = setup(|root| {
        resource(root, "venues", "interior_list 'interiors.json'\ndependency 'interiors'", &[("interiors.json", TEST_INTERIORS)]);
        resource(root, "probe", "server_script 'server.lua'", &[("server.lua", INTERIOR_PROBE)]);
    });
    for r in ["interiors", "probe", "venues"] {
        run(&mut m, &format!("ensure {r}"));
    }
    (dir, m)
}

fn fire(m: &mut Manager<LuaRuntime>, event: &str, args: Vec<ScriptValue>) -> Vec<String> {
    m.runtime_mut().trigger_event(event, args);
    log(m)
}

#[test]
fn interiors_reads_lists_and_skips_bad_entries() {
    let (_dir, mut m) = interiors_setup();
    let lines = log(&mut m);
    assert_eq!(lines.iter().filter(|l| l.contains("skipped an interior")).count(), 6, "{lines:?}");
    assert!(lines.contains(&"[interiors] venues lists 2 interiors".to_string()), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("club: resource venues already lists it")), "{lines:?}");
    assert!(map_ops(&mut m).is_empty(), "listing an interior loads nothing");
    assert_eq!(fire(&mut m, "fixture:list", vec![]), ["[probe] closed-club,club\tclub\t\tfalse"]);
    assert_eq!(
        fire(&mut m, "fixture:info", vec![]),
        ["[probe] Test club\tvenue\tvenues\t10.5\tfixture_club\tfixture_club_closed\ttrue\tfalse", "[probe] nil\tfalse"]
    );
}

#[test]
fn interiors_load_per_bucket_and_give_back_shared_ipls() {
    let (_dir, mut m) = interiors_setup();
    log(&mut m);
    let (club, closed) = (|| ScriptValue::str("club"), || ScriptValue::str("closed-club"));
    let b3 = || ScriptValue::Int(3);

    assert_eq!(fire(&mut m, "fixture:load", vec![closed(), b3()]), ["[probe] load\tclosed-club\ttrue"]);
    assert_eq!(map_ops(&mut m), ["3 fixture_club_closed 1", "3 fixture_fence 1"]);
    // The club wants the shared IPL removed, and was loaded last.
    fire(&mut m, "fixture:load", vec![club(), b3()]);
    assert_eq!(
        map_ops(&mut m),
        ["3 [10.5, -20.0, 30.0] set_bar 1", "3 [10.5, -20.0, 30.0] set_dust 2", "3 fixture_club 1", "3 fixture_club_closed 2"]
    );
    assert_eq!(fire(&mut m, "fixture:load", vec![club(), b3()]), ["[probe] load\tclub\ttrue"]);
    assert!(map_ops(&mut m).is_empty(), "already loaded");
    assert_eq!(fire(&mut m, "fixture:list", vec![b3()]), ["[probe] closed-club,club\tclub\tclosed-club,club\ttrue"]);
    assert_eq!(fire(&mut m, "fixture:list", vec![]), ["[probe] closed-club,club\tclub\t\tfalse"], "bucket 0 is untouched");

    // Unloading it puts the other interior's choice back and clears the rest.
    fire(&mut m, "fixture:unload", vec![club(), b3()]);
    assert_eq!(
        map_ops(&mut m),
        ["3 [10.5, -20.0, 30.0] set_bar 0", "3 [10.5, -20.0, 30.0] set_dust 0", "3 fixture_club 0", "3 fixture_club_closed 1"]
    );
    assert_eq!(fire(&mut m, "fixture:unload", vec![club(), b3()]), ["[probe] unload\tclub\tfalse"]);
    assert_eq!(fire(&mut m, "fixture:load", vec![ScriptValue::str("nope")]), ["[probe] load\tnope\tfalse"]);
    assert!(map_ops(&mut m).is_empty());

    // The list goes with its resource, loaded interiors included.
    run(&mut m, "stop venues");
    assert_eq!(map_ops(&mut m), ["3 fixture_club_closed 0", "3 fixture_fence 0"]);
    log(&mut m);
    assert_eq!(fire(&mut m, "fixture:list", vec![b3()]), ["[probe] \t\t\tfalse"]);

    // Stopping interiors clears what it holds: the server wouldn't.
    run(&mut m, "ensure venues");
    fire(&mut m, "fixture:load", vec![closed()]);
    map_ops(&mut m);
    run(&mut m, "stop interiors");
    assert_eq!(map_ops(&mut m), ["0 fixture_club_closed 0", "0 fixture_fence 0"]);
}

#[test]
fn interiors_that_do_not_fit_a_bucket_leave_it_as_it_was() {
    let (_dir, mut m) = interiors_setup();
    log(&mut m);
    assert_eq!(fire(&mut m, "fixture:big", vec![]), ["[probe] added\t1"]);
    fire(&mut m, "fixture:load", vec![ScriptValue::str("closed-club")]);
    map_ops(&mut m);
    let lines = fire(&mut m, "fixture:load", vec![ScriptValue::str("big")]);
    assert!(lines.contains(&"[probe] load\tbig\tfalse".to_string()), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("doesn't fit in routing bucket 0")), "{lines:?}");
    // Every IPL that went in came out again, and the other interior's stayed.
    let ops = map_ops(&mut m);
    let of = |state: &str| ops.iter().filter(|o| o.ends_with(state)).count();
    assert_eq!((of(" 1"), of(" 0"), ops.len()), (510, 510, 1020));
    assert!(ops.iter().all(|o| o.contains("fixture_big_")));
    assert_eq!(fire(&mut m, "fixture:list", vec![]), ["[probe] big,closed-club,club\tclub\tclosed-club\tfalse"]);
    // Alone in another bucket it fits.
    assert_eq!(fire(&mut m, "fixture:load", vec![ScriptValue::str("big"), ScriptValue::Int(9)]), ["[probe] load\tbig\ttrue"]);
}

#[test]
fn stopping_many_shared_interiors_clears_every_bucket() {
    let (_dir, mut m) = setup(|root| {
        resource(root, "many", "server_script 'server.lua'\ndependency 'interiors'", &[("server.lua", r#"
            local list = {}
            for i = 1, 300 do
                list[i] = { id = ('i%03d'):format(i), ipls = { 'fixture_shared_1', 'fixture_shared_2', 'fixture_own_' .. i } }
            end
            print(exports.interiors:registerInteriors(list))
            AddEventHandler('fixture:fill', function(bucket)
                for i = 1, 300 do assert(exports.interiors:loadInterior(list[i].id, bucket)) end
            end)
        "#)]);
    });
    run(&mut m, "ensure interiors");
    for stop in ["many", "interiors"] {
        run(&mut m, "ensure many");
        assert_eq!(log(&mut m), ["[many] 300"], "a restart lists them again");
        for b in 0..4 {
            assert!(fire(&mut m, "fixture:fill", vec![ScriptValue::Int(b)]).is_empty());
        }
        map_ops(&mut m);
        run(&mut m, &format!("stop {stop}"));
        let ops = map_ops(&mut m);
        assert_eq!(ops.len(), 4 * 302, "one clear per IPL and bucket");
        assert!(ops.iter().all(|o| o.ends_with(" 0")));
        log(&mut m);
    }
}

#[test]
fn interiors_load_from_their_own_resource_and_odd_lists_are_refused() {
    let (_dir, mut m) = setup(|root| {
        let long = format!("[{}0]", "0,".repeat(262_144)); // more than json.decode takes
        resource(root, "own", "server_script 'server.lua'\ndependency 'interiors'\ninterior_list 'a.json'\ninterior_list 'long.json'", &[
            ("a.json", r#"[{ "id": "a", "label": null, "category": null, "x": null, "removeIpls": null, "ipls": ["fixture_a"] },
                { "id": "case", "x": 1, "y": 2, "z": 3, "entitySets": { "Set_A": true, "set_a": false } }]"#),
            ("long.json", &long),
            ("server.lua", r#"
                AddEventHandler('onResourceStart', function(name)
                    if name ~= GetCurrentResourceName() then return end
                    local i = exports.interiors
                    print(i:loadInterior('a'), i:getInterior('a').label, i:getInterior('a').category, i:getInterior('case'))
                    print(i:registerInteriors({ { id = 'b', ipls = { 'fixture_b' } }, nil, { id = 'c', ipls = { 'fixture_c' } } }))
                end)
            "#),
        ]);
    });
    run(&mut m, "ensure interiors");
    run(&mut m, "ensure own");
    let lines = log(&mut m);
    assert!(lines.contains(&"[own] true\ta\tnil\tnil".to_string()), "{lines:?}");
    assert!(lines.contains(&"[own] 0".to_string()), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("without gaps")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("entity set set_a is both true and false")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("can't use interior list long.json: ")), "{lines:?}");
    assert_eq!(map_ops(&mut m), ["0 fixture_a 1"]);
}

/// Player 2 holds admin.chat.
struct Staff;

impl sixm_lua::AceCheck for Staff {
    fn player(&self, id: u8, object: &str) -> bool {
        id == 2 && object == "admin.chat"
    }
    fn principal(&self, _: &str, _: &str) -> bool {
        false
    }
    fn resource(&self, _: &str, _: &str) -> bool {
        false
    }
}

#[test]
fn say_speaks_as_the_console_and_a_security_object_limits_who_reads() {
    let (_dir, mut m) = setup(|root| {
        resource(root, "staff", "server_script 'server.lua'", &[("server.lua", r#"
            exports.chat:registerMessageHook(function(src, msg, hook)
                if msg.args[2] == 'staff only' then hook.setSeObject('admin.chat') end
            end)
        "#)]);
    });
    m.runtime_mut().set_ace_check(Some(std::rc::Rc::new(Staff)));
    for r in ["chat", "staff"] {
        run(&mut m, &format!("ensure {r}"));
    }
    m.runtime_mut().player_joined(2, "Ann");
    m.runtime_mut().player_joined(5, "Bo");
    sent(&mut m);

    assert_eq!(m.runtime().command("say"), Some(true), "players need command.say");
    m.runtime_mut().run_command(0, "say", &["Hi,".into(), "everybody!".into()], "say Hi, everybody!").unwrap();
    let out = sent(&mut m);
    assert_eq!((out.len(), out[0].0), (1, ClientEventTarget::All));
    assert_eq!(field(&out[0].2[0], "args"), Some(&Arg::Array(vec![s("console"), s("Hi, everybody!")])));

    typed(&mut m, 5, "staff only");
    let to: Vec<_> = sent(&mut m).into_iter().map(|o| o.0).collect();
    assert_eq!(to, [ClientEventTarget::Player(2)], "only those with admin.chat");
}

#[test]
fn a_chat_mode_can_cancel_a_line_without_any_hook() {
    let (_dir, mut m) = setup(|root| {
        resource(root, "quiet", "server_script 'server.lua'", &[("server.lua", r#"
            exports.chat:registerMode({ name = 'mute', displayName = 'Mute', color = '#fff', cb = function(_, _, cbs) cbs.cancel() end })
        "#)]);
    });
    for r in ["chat", "quiet"] {
        run(&mut m, &format!("ensure {r}"));
    }
    m.runtime_mut().player_joined(5, "Bo");
    sent(&mut m);
    m.runtime_mut().trigger_net_event(5, "chat:sendInMode", vec![ScriptValue::str("mute"), ScriptValue::str("hello")]);
    assert_eq!(sent(&mut m).len(), 0);
    typed(&mut m, 5, "hello");
    assert_eq!(sent(&mut m).len(), 1, "a line without the mode still goes out");
}
