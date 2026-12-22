//! SixM's stock resources (resources/[sixm]) on the server through the real resource manager: chat routing,
//! hooks and cancellation, function references into exports, map and game type changes with spawn points,
//! the session host handshake and the player cap.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use revived_proto::netevent::{unpack, Arg};
use sixm_lua::{ClientEventTarget, ConnectOutcome, Limits, LuaRuntime, ScriptValue};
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
        let cmds = m.runtime_mut().take_commands();
        if cmds.is_empty() {
            return;
        }
        for c in cmds {
            run(m, &c);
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
