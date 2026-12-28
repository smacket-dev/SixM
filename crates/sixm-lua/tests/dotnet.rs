//! Server-side C# tests (crates/sixm-dotnet through the server runtime): a resource built from
//! `tests/dotnet/Fixture` against `dotnet/SixM.Core`, started through the real resource manager beside Lua.
//!
//! They need the .NET 10 SDK (`dotnet` on PATH, or `SIXM_DOTNET`); without it they print why and pass.
//! `SIXM_REQUIRE_DOTNET=1` makes a missing SDK a failure.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use sixm_lua::{Bag, ConnectOutcome, ConsoleCall, ConvarKind, Limits, LuaRuntime, ScriptValue, StateWrite};
use sixm_resources::{Manager, Runtime};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[path = "dotnet/build.rs"]
mod build;

/// Builds the host and the fixture once: `(host dll, Fixture.net.dll)`, or `None` without the SDK.
fn built() -> Option<&'static (PathBuf, PathBuf)> {
    static BUILT: OnceLock<Option<(PathBuf, PathBuf)>> = OnceLock::new();
    BUILT.get_or_init(|| build::build(&repo(), "crates/sixm-lua/tests/dotnet/Fixture", "sixm-dotnet-tests").map(|(host, out)| (host, out.join("Fixture.net.dll")))).as_ref()
}

/// (name, extra manifest lines, [(file, text)]); every file is a server script, in order. `@fixture`
/// as a text copies the built C# fixture.
type Spec<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

fn folder(fixture: &Path, resources: &[Spec]) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("sixm-cs-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, extra, files) in resources {
        let rdir = dir.join(name);
        std::fs::create_dir_all(&rdir).unwrap();
        let mut manifest = String::from("fx_version 'cerulean'\ngame 'gta6'\n");
        manifest.push_str(extra);
        manifest.push('\n');
        let list: Vec<String> = files.iter().map(|(f, _)| format!("'{f}'")).collect();
        manifest.push_str(&format!("server_scripts {{ {} }}\n", list.join(", ")));
        std::fs::write(rdir.join("fxmanifest.lua"), manifest).unwrap();
        for (f, text) in *files {
            if *text == "@fixture" {
                std::fs::copy(fixture, rdir.join(f)).unwrap();
            } else {
                std::fs::write(rdir.join(f), text).unwrap();
            }
        }
    }
    dir
}

fn manager(dir: &Path, limits: Limits) -> Manager<LuaRuntime> {
    let m = Manager::new(dir, LuaRuntime::new(dir, limits));
    assert!(m.discovery().errors().next().is_none(), "{:?}", m.discovery().diagnostics);
    m
}

fn ensure(m: &mut Manager<LuaRuntime>, name: &str) {
    let o = m.run_line(&format!("ensure {name}")).unwrap().unwrap();
    assert!(o.ok(), "{:?}", o.events);
}

fn log(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    m.runtime_mut()
        .take_log()
        .into_iter()
        .map(|l| format!("{}: {}{}", l.resource, if l.error { "ERROR " } else { "" }, l.text))
        .collect()
}

/// Generous budgets: the first call of each method is JIT-compiled.
fn limits() -> Limits {
    Limits { call: Duration::from_millis(2000), start: Duration::from_secs(10), ..Limits::default() }
}

const USER_LUA: &str = r#"
local r = exports.race:add(2, 3)
print('sum', r.sum, r.list[1], r.list[2], r.nested.ok)
TriggerEvent('race:finish', 'Kim', 61.5)
print('hits', exports.race:hits())
print('echo', exports.race:echo({ a = 1, b = { 'x', 'y' } }).b[2])
exports('lua_mul', function(a, b) return a * b end)
exports('lua_table', function() return { name = 'lua', list = { 1, 2, 3 } } end)
"#;

#[test]
fn csharp_runs_handlers_exports_commands_ticks_and_natives_beside_lua() {
    let Some((_, fixture)) = built() else { return };
    let dir = folder(fixture, &[("race", "", &[("Fixture.net.dll", "@fixture")]), ("user_lua", "dependency 'race'", &[("main.lua", USER_LUA)])]);
    let mut m = manager(&dir, limits());
    m.runtime_mut().convar("greeting", "hi there");
    m.runtime_mut().convar("rounds", "4");
    m.runtime_mut().tick(1000);
    ensure(&mut m, "user_lua");
    assert_eq!(m.running(), ["race", "user_lua"]);
    assert_eq!(
        log(&mut m),
        [
            "race: starting race hi there 5",
            "race: mode race 42",
            "race: started myself",
            "user_lua: sum\t5\t2\t3\ttrue",
            "race: finish Kim 61.5",
            "user_lua: hits\t1",
            "user_lua: echo\ty",
        ]
    );
    assert_eq!(
        m.runtime_mut().take_state_writes(),
        [
            StateWrite { resource: "race".into(), bag: Bag::Global, key: "mode".into(), value: Some(ScriptValue::str("race")), replicated: true },
            StateWrite { resource: "race".into(), bag: Bag::Global, key: "secret".into(), value: Some(ScriptValue::Int(42)), replicated: false },
        ]
    );

    // Ticks run every frame; Delay resumes on the server's clock.
    for t in [1001, 1002, 1003, 1100] {
        m.runtime_mut().tick(t);
    }
    assert_eq!(log(&mut m), ["race: tick 1 1001", "race: tick 2 1002", "race: after delay 1100"]);

    // C# calls Lua exports, and gets tables as dynamic objects.
    m.runtime_mut().trigger_event("cs:call_lua", vec![]);
    assert_eq!(log(&mut m), ["race: product 42", "race: table lua 3 3"]);

    // Commands; the console is source 0. Errors are logged, and the resource keeps running.
    m.runtime_mut().run_command(0, "laps", &["3".into(), "fast".into()], "laps 3 fast").unwrap();
    assert_eq!(log(&mut m), ["race: laps by 0 2 3 laps 3 fast", "race: finish cmd 1"]);
    assert!(m.runtime().commands().contains(&"gone".to_string()));
    m.runtime_mut().run_command(0, "ungone", &[], "ungone").unwrap();
    assert!(!m.runtime().commands().contains(&"gone".to_string()));
    m.runtime_mut().run_command(0, "boom", &[], "boom").unwrap();
    let l = log(&mut m);
    assert!(l.len() == 1 && l[0].starts_with("race: ERROR command /boom: System.InvalidOperationException: kaboom"), "{l:?}");
    m.runtime_mut().run_command(0, "console", &[], "console").unwrap();
    assert_eq!(log(&mut m), ["race: via console"]);
    m.runtime_mut().run_command(0, "latent", &[], "latent").unwrap();
    assert_eq!(log(&mut m), ["race: latent 1 0 2000006 True True"]);
    assert_eq!(m.runtime_mut().take_client_events()[0].latent, Some(sixm_lua::Latent { id: 1, bps: 9000 }));
    m.runtime_mut().run_command(0, "pickup", &[], "pickup").unwrap();
    assert_eq!(log(&mut m), ["race: pickup True False"]);
    m.runtime_mut().run_command(0, "convars", &[], "convars").unwrap();
    assert_eq!(log(&mut m), ["race: convars 0.5 True True drift"]);
    let calls = m.runtime_mut().take_console_calls();
    let kinds: Vec<_> = calls.iter().filter_map(|c| match c { ConsoleCall::SetConvar { kind, name, .. } => Some((*kind, name.as_str())), _ => None }).collect();
    assert_eq!(kinds, [(ConvarKind::Server, "cs:grip"), (ConvarKind::Replicated, "cs:night"), (ConvarKind::ServerInfo, "cs:tags")]);
    m.runtime_mut().convar("other", "1");
    m.runtime_mut().convar("cs:grip", "0.5");
    m.runtime_mut().convar("cs:grip", "0.7"); // the listener took itself away
    assert_eq!(log(&mut m), ["race: changed cs:grip 0.5 True"]);
    m.runtime_mut().run_command(0, "async", &[], "async").unwrap();
    m.runtime_mut().tick(1200);
    let l = log(&mut m);
    assert!(l.len() == 2 && l[0] == "race: async done" && l[1].starts_with("race: ERROR unhandled error: System.Exception: late failure"), "{l:?}");

    // Network events reach C# handlers with the sender, as on FiveM; Net = false keeps one local.
    m.runtime_mut().player_joined(3, "Kim");
    // SixM v0.4 (protocol 31): what a player's own game does for the server.
    m.runtime_mut().take_world_ops();
    m.runtime_mut().run_command(0, "jail", &[], "jail").unwrap();
    assert_eq!(log(&mut m), ["race: jail True 0 1234"]);
    let orders: Vec<_> = m.runtime_mut().take_world_ops().into_iter().filter_map(|op| if let sixm_lua::WorldOp::PlayerOrder { player: 3, order, .. } = op { Some(order) } else { None }).collect();
    use revived_proto::PlayerOrder as O;
    assert_eq!(
        orders,
        [
            O::Coords { pos: [1.0, 2.0, 3.0] },
            O::Heading { degrees: 90.0 },
            O::Freeze { on: true },
            O::Velocity { vel: [0.0, 0.0, 5.5] },
            O::Model { model: 1234 },
            O::Control { on: false, flags: 0 },
            O::Leave { flags: 0 },
        ]
    );
    m.runtime_mut().trigger_net_event(3, "race:join", vec![ScriptValue::str("elegy")]);
    m.runtime_mut().trigger_net_event(3, "cs:local", vec![]);
    m.runtime_mut().trigger_event("cs:local", vec![]);
    assert_eq!(log(&mut m), ["race: join from 3 elegy", "race: local only ''"]);

    let s = m.runtime().stats("race").unwrap();
    assert!(s.handlers >= 5 && s.exports == 7, "{s:?}");

    // Stopping ends the process with its handlers.
    m.run_line("stop user_lua").unwrap();
    m.run_line("stop race").unwrap();
    m.runtime_mut().trigger_event("race:finish", vec![ScriptValue::str("late"), ScriptValue::Int(1)]);
    assert!(log(&mut m).iter().all(|l| !l.contains("finish late")));
}

/// .NET compiles a method the first time it runs, which can take longer than a call may.
#[test]
fn the_first_call_of_a_csharp_function_has_time_to_compile_it() {
    let Some((_, fixture)) = built() else { return };
    let dir = folder(fixture, &[("race", "", &[("Fixture.net.dll", "@fixture")])]);
    let mut m = manager(&dir, Limits { call: Duration::from_millis(500), ..limits() });
    ensure(&mut m, "race");
    log(&mut m);
    m.runtime_mut().run_command(0, "slow", &[], "slow").unwrap();
    assert_eq!(log(&mut m), ["race: slow done"]);
    m.runtime_mut().run_command(0, "slow", &[], "slow").unwrap();
    let l = log(&mut m);
    assert!(l.iter().any(|l| l.contains("ERROR command /slow: C# ran past its time budget")), "{l:?}");
}

#[test]
fn a_runaway_csharp_handler_ends_its_process_not_the_server() {
    let Some((_, fixture)) = built() else { return };
    let lua = "AddEventHandler('ping', function() print('lua still runs') end)";
    let dir = folder(fixture, &[("race", "", &[("Fixture.net.dll", "@fixture"), ("after.lua", lua)])]);
    let mut m = manager(&dir, Limits { call: Duration::from_millis(1500), ..limits() });
    ensure(&mut m, "race");
    log(&mut m);
    let started = std::time::Instant::now();
    m.runtime_mut().run_command(0, "spin", &[], "spin").unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    let l = log(&mut m);
    assert!(l.iter().any(|l| l.contains("ERROR command /spin: C# ran past its time budget")), "{l:?}");
    // The resource stays started; its Lua runs, its C# reports why it doesn't.
    m.runtime_mut().trigger_event("ping", vec![]);
    m.runtime_mut().trigger_event("race:finish", vec![ScriptValue::str("x"), ScriptValue::Int(1)]);
    let l = log(&mut m);
    assert!(l.contains(&"race: lua still runs".to_string()), "{l:?}");
    assert!(l.iter().any(|l| l.contains("ERROR event race:finish: its C# isn't running")), "{l:?}");
    assert_eq!(m.runtime().stats("race").unwrap().overruns, 1);
    // A restart brings it back.
    ensure(&mut m, "race");
    m.run_line("restart race").unwrap();
    log(&mut m);
    m.runtime_mut().trigger_event("race:finish", vec![ScriptValue::str("again"), ScriptValue::Int(2)]);
    assert_eq!(log(&mut m), ["race: finish again 2"]);
}

#[test]
fn missing_dotnet_host_fails_the_start_with_a_clear_error() {
    // Runs without the SDK too: points the runtime at a host that doesn't exist.
    let dir = folder(Path::new("/nonexistent"), &[("cs", "", &[("Bad.net.dll", "not an assembly")])]);
    let mut m = manager(&dir, limits());
    if built().is_some() {
        // Another test set SIXM_DOTNET_HOST; keep this one independent of it.
        return;
    }
    std::env::set_var("SIXM_DOTNET_HOST", dir.join("missing").join(sixm_dotnet::HOST_DLL));
    let o = m.run_line("ensure cs").unwrap().unwrap();
    assert!(!o.ok());
    let text = format!("{:?}", o.events);
    assert!(text.contains("SixM's .NET host isn't at"), "{text}");
}

#[test]
fn a_bad_assembly_is_logged_and_the_resource_stays_started() {
    let Some(_) = built() else { return };
    let dir = folder(Path::new("/nonexistent"), &[("cs", "", &[("Bad.net.dll", "not an assembly"), ("ok.lua", "print('lua ran')")])]);
    let mut m = manager(&dir, limits());
    ensure(&mut m, "cs");
    let l = log(&mut m);
    assert!(l.iter().any(|l| l.starts_with("cs: ERROR Bad.net.dll: System.BadImageFormatException")), "{l:?}");
    assert!(l.contains(&"cs: lua ran".to_string()), "{l:?}");
}

#[test]
fn csharp_defers_connections() {
    let Some((_, fixture)) = built() else { return };
    let dir = folder(fixture, &[("gate", "", &[("Fixture.net.dll", "@fixture")])]);
    let mut m = manager(&dir, limits());
    m.runtime_mut().tick(1000);
    ensure(&mut m, "gate");
    log(&mut m);
    let (good, bad, banned) = (65536, 65537, 65538);
    m.runtime_mut().player_connecting(good, "Kim", vec!["sixm:1".into()]);
    m.runtime_mut().player_connecting(bad, "Bad", vec![]);
    m.runtime_mut().player_connecting(banned, "Banned", vec![]);
    assert_eq!(m.runtime_mut().take_connect_outcomes(), [ConnectOutcome::Done { temp: banned, verdict: Err("banned here".into()) }]);
    assert_eq!(m.runtime().connecting(), [good, bad]);
    m.runtime_mut().tick(1050);
    assert_eq!(
        m.runtime_mut().take_connect_outcomes(),
        [
            ConnectOutcome::Update { temp: good, text: "checking Kim".into() },
            ConnectOutcome::Done { temp: good, verdict: Ok(()) },
            ConnectOutcome::Update { temp: bad, text: "checking Bad".into() },
            ConnectOutcome::Done { temp: bad, verdict: Err("not on the list".into()) },
        ]
    );
    assert_eq!(
        log(&mut m).into_iter().filter(|l| !l.contains(": tick ")).collect::<Vec<_>>(),
        ["gate: connecting Kim as 65536", "gate: connecting Bad as 65537", "gate: connecting Banned as 65538"]
    );
}

#[test]
fn csharp_shows_cards_and_gets_their_answers() {
    let Some((_, fixture)) = built() else { return };
    let dir = folder(fixture, &[("gate", "", &[("Fixture.net.dll", "@fixture")])]);
    let mut m = manager(&dir, limits());
    m.runtime_mut().tick(1000);
    ensure(&mut m, "gate");
    let (kim, eve) = (65536, 65537);
    m.runtime_mut().player_connecting(kim, "Card Kim", vec![]);
    m.runtime_mut().player_connecting(eve, "Card Eve", vec![]);
    m.runtime_mut().tick(1050);
    let cards = |m: &mut Manager<LuaRuntime>| -> Vec<(u32, serde_json::Value, String)> {
        let card = |o| if let ConnectOutcome::Card { temp, json, text } = o { Some((temp, serde_json::from_str(&json).unwrap(), text)) } else { None };
        m.runtime_mut().take_connect_outcomes().into_iter().filter_map(card).collect()
    };
    let first = cards(&mut m);
    assert_eq!(first.iter().map(|c| c.0).collect::<Vec<_>>(), [kim, eve]);
    assert_eq!(first[0].1, serde_json::json!({"type": "AdaptiveCard", "body": [{"type": "Input.Text", "id": "code", "label": "Code"}]}));
    m.runtime_mut().card_answered(kim, 1, r#"{"code":"7"}"#);
    assert_eq!(cards(&mut m), [(kim, serde_json::json!({"type": "AdaptiveCard", "title": "Again"}), "Again".into())]);
    // The first card's answer again, once the second is shown, is nobody's.
    m.runtime_mut().card_answered(kim, 1, r#"{"code":"42"}"#);
    assert_eq!(m.runtime_mut().take_connect_outcomes(), []);
    m.runtime_mut().card_answered(kim, 2, r#"{"code":"42"}"#);
    assert_eq!(m.runtime_mut().take_connect_outcomes(), [ConnectOutcome::Done { temp: kim, verdict: Ok(()) }]);
    m.runtime_mut().card_answered(eve, 1, r#"{"code":"boom"}"#);
    let out = m.runtime_mut().take_connect_outcomes();
    assert!(matches!(&out[..], [ConnectOutcome::Done { temp, verdict: Err(_) }] if *temp == eve), "{out:?}");
    let l = log(&mut m);
    assert!(l.contains(&r#"gate: card 42 {"code":"42"}"#.to_string()) && l.iter().any(|l| l.contains("card broke")), "{l:?}");
}

#[test]
fn the_managed_heap_is_capped_at_the_memory_limit() {
    let Some((_, fixture)) = built() else { return };
    let dir = folder(fixture, &[("hog", "", &[("Fixture.net.dll", "@fixture")])]);
    let mut m = manager(&dir, Limits { memory: 48 * 1024 * 1024, ..limits() });
    ensure(&mut m, "hog");
    log(&mut m);
    m.runtime_mut().run_command(0, "hog", &[], "hog").unwrap();
    let l = log(&mut m);
    assert!(l.iter().any(|l| l.contains("ERROR command /hog: out of memory")), "{l:?}");
    // The process survives a managed out-of-memory error and can free what it held.
    m.runtime_mut().run_command(0, "free", &[], "free").unwrap();
    assert_eq!(log(&mut m), ["hog: freed"]);
    assert!(m.runtime().stats("hog").unwrap().memory < 48 * 1024 * 1024);
}

#[test]
fn csharp_counts_towards_its_resource_budget() {
    let Some((_, fixture)) = built() else { return };
    let dir = folder(fixture, &[("hog", "", &[("Fixture.net.dll", "@fixture")])]);
    let mut m = manager(&dir, limits());
    m.runtime_mut().resource_limit(&["*".into(), "memory=48".into(), "after=10".into(), "tick=1000".into()]).unwrap();
    ensure(&mut m, "hog");
    // Its process got the operator's limit: filling the heap fails, every second, and that is reported.
    let mut notices = Vec::new();
    for s in 0..15 {
        m.runtime_mut().tick(s * 1000);
        notices.extend(m.runtime_mut().take_limit_notices());
        m.runtime_mut().run_command(0, "hog", &[], "hog").unwrap();
    }
    let u = m.runtime().runtime_usage("hog").unwrap();
    assert!(u.tick_us > 0 && u.total_us > u.tick_us, "{u:?}");
    assert_eq!(notices.iter().map(|n| n.stop).collect::<Vec<_>>(), [false, true], "{notices:?} {:?}", log(&mut m));
    assert!(notices[0].to_string().contains("scripts ran out of memory"), "{}", notices[0]);
}

/// One tick a second on the host clock, with a moment of real time for .NET's background collections.
fn seconds(m: &mut Manager<LuaRuntime>, n: u64, command: Option<&str>) -> Vec<sixm_lua::LimitNotice> {
    let mut out = Vec::new();
    for s in 1..=n {
        m.runtime_mut().tick(s * 1000);
        out.extend(m.runtime_mut().take_limit_notices());
        if let Some(c) = command {
            m.runtime_mut().run_command(0, c, &[], c).unwrap();
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    out
}

#[test]
fn csharp_garbage_dead_processes_and_failing_ticks_are_judged_fairly() {
    let Some((_, fixture)) = built() else { return };
    let names = ["garbage", "dead", "greedy"];
    for name in names {
        let dir = folder(fixture, &[(name, "", &[("Fixture.net.dll", "@fixture")])]);
        let mut m = manager(&dir, Limits { call: Duration::from_millis(1500), ..limits() });
        m.runtime_mut().resource_limit(&["*".into(), "after=10".into(), "tick=1000".into()]).unwrap();
        ensure(&mut m, name);
        match name {
            // Its limit was lowered below what the process lets garbage grow to.
            "garbage" => {
                m.runtime_mut().resource_limit(&["*".into(), "memory=16".into()]).unwrap();
                let n = seconds(&mut m, 25, Some("garbage"));
                assert!(n.is_empty(), "{n:?} {:?}", log(&mut m));
            }
            "dead" => {
                m.runtime_mut().run_command(0, "hog", &[], "hog").unwrap();
                assert!(m.runtime().stats(name).unwrap().memory > 40 << 20);
                m.runtime_mut().run_command(0, "spin", &[], "spin").unwrap();
                let s = m.runtime().stats(name).unwrap();
                assert!(s.memory < 1 << 20 && s.overruns == 1, "{s:?}");
                assert!(seconds(&mut m, 15, None).iter().all(|n| matches!(n.what, sixm_lua::Overuse::Time { .. })));
            }
            _ => {
                m.runtime_mut().run_command(0, "greedytick", &[], "greedytick").unwrap();
                let n = seconds(&mut m, 15, None);
                assert_eq!(n.iter().map(|n| n.stop).collect::<Vec<_>>(), [false, true], "{n:?} {:?}", log(&mut m));
            }
        }
    }
}

#[test]
fn judging_a_large_csharp_heap_does_not_end_its_process() {
    let Some((_, fixture)) = built() else { return };
    let dir = folder(fixture, &[("big", "", &[("Fixture.net.dll", "@fixture")])]);
    let mut m = manager(&dir, limits());
    m.runtime_mut().resource_limit(&["*".into(), "memory=512".into(), "tick=1000".into(), "action=warn".into()]).unwrap();
    ensure(&mut m, "big");
    for _ in 0..50 {
        m.runtime_mut().run_command(0, "graph", &[], "graph").unwrap();
    }
    assert!(m.runtime().stats("big").unwrap().memory > 192 << 20);
    m.runtime_mut().resource_limit(&["*".into(), "memory=64".into()]).unwrap();
    let n = seconds(&mut m, 12, None);
    let s = m.runtime().stats("big").unwrap();
    assert!(s.overruns == 0 && s.memory > 192 << 20, "{s:?} {:?}", log(&mut m));
    assert!(n.len() == 1 && !n[0].stop, "{n:?}");
}

const CORE_LUA: &str = r#"
local Core = { money = 10 }
function Core.add(n) Core.money = Core.money + n return Core.money end
AddEventHandler('core:getObject', function(cb) cb(Core) end)
exports('getObject', function() return Core end)
exports('isAdd', function(f) return f == Core.add end)
exports('same', function(f) return f end)
exports('call', function(f) return f(1) end)
exports('later', function(cb) SetTimeout(100, function() cb('done', vector2(1, 2)) end) end)
exports('spot', function() return { at = vector3(1.5, 2, 3), turn = quat(1, 0, 0, 0), list = { vector2(1, 2) } } end)
exports('kind', function(v) return tostring(v) end)
local stash = {}
exports('stash', function(f) stash[#stash + 1] = f end)
exports('stashed', function() local r = stash[1]() stash = {} return r end)
RegisterCommand('lua', function()
    print('price', exports.race:price(function(item, n) return #item * n end, function(x) return x * 2 end, function(a, b) return a + #b end))
    print('maker', exports.race:maker(6)(7))
    local v = exports.race:echo(vector3(1, 2, 3))
    print('echo', type(v), #(v - vector3(1, 2, 0)), type(exports.race:echo({ q = quat(1, 0, 0, 0) }).q))
    local function mine() end
    print('same', exports.race:echo(mine) == mine)
    exports.race:keep(function() return 'still here' end)
end, false)
RegisterCommand('manylua', function()
    for i = 1, 1000 do assert(exports.race:use(function() return i end) == i) end
end, false)
"#;

#[test]
fn csharp_keeps_vectors_and_passes_functions_both_ways() {
    let Some((_, fixture)) = built() else { return };
    let dir = folder(fixture, &[("race", "", &[("Fixture.net.dll", "@fixture")]), ("user_lua", "dependency 'race'", &[("main.lua", CORE_LUA)])]);
    let mut m = manager(&dir, limits());
    m.runtime_mut().tick(1000);
    ensure(&mut m, "user_lua");
    log(&mut m);
    let run = |m: &mut Manager<LuaRuntime>, command: &str| {
        m.runtime_mut().run_command(0, command, &[], command).unwrap();
        log(m)
    };
    let l = run(&mut m, "values");
    assert_eq!(
        l[..3],
        [
            "race: vector X:1.5 Y:2 Z:3 True True 1 True",
            "race: lua sees vector3(1.5, 2.0, 3.0) vector4(1.0, 2.0, 3.0, 4.0) quat(1.0, 0.0, 0.0, 0.0)",
            "race: state Ammo 1.5 2",
        ]
    );
    assert!(l[3].contains("function") && l.len() == 4, "{l:?}");
    assert_eq!(run(&mut m, "callbacks"), ["race: core 10 15 16", "race: same True", "race: passed on True", "race: waits True"]);
    m.runtime_mut().tick(1050);
    m.runtime_mut().tick(1100);
    let l: Vec<String> = log(&mut m).into_iter().filter(|l| !l.contains("tick") && !l.contains("after delay")).collect();
    assert_eq!(l, ["race: waited 1", "race: answered 1", "race: caught True", "race: later done 2"]);
    assert_eq!(
        run(&mut m, "lua"),
        ["user_lua: price\t26.0", "user_lua: maker\t42", "user_lua: echo\tvector3\t3.0\tquat", "user_lua: same\ttrue"]
    );
    // Functions nobody holds any more are let go on both sides; a kept one still works after thousands of others.
    for t in 0..8 {
        assert_eq!(run(&mut m, "many"), Vec::<String>::new());
        assert_eq!(run(&mut m, "manylua"), Vec::<String>::new());
        m.runtime_mut().tick(1200 + t * 10);
    }
    assert_eq!(run(&mut m, "kept"), ["race: kept still here"]);
    // One method passed thousands of times is one reference, and works again once nobody held it for a while.
    for t in 0..3 {
        assert_eq!(run(&mut m, "again"), ["race: again still here"]);
        m.runtime_mut().tick(1300 + t * 10);
    }
    // Its resource gone, a kept function says so.
    m.run_line("stop user_lua").unwrap();
    log(&mut m);
    let l = run(&mut m, "kept");
    assert!(l.len() == 1 && l[0].contains("that resource has stopped or restarted since"), "{l:?}");
}

/// SixM: the profiler tells C# entries apart, and what C# calls in Lua lies within them.
#[test]
fn the_profiler_records_csharp() {
    let Some((_, fixture)) = built() else { return };
    let dir = folder(fixture, &[("race", "", &[("Fixture.net.dll", "@fixture")]), ("user_lua", "dependency 'race'", &[("main.lua", USER_LUA)])]);
    let mut m = manager(&dir, limits());
    m.runtime_mut().tick(1000);
    ensure(&mut m, "user_lua");
    let args = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
    m.runtime_mut().profiler(&args("record 3"), &dir).unwrap();
    for t in 1001..1004 {
        m.runtime_mut().tick(t);
        m.runtime_mut().trigger_event("cs:call_lua", vec![]);
    }
    m.runtime_mut().run_command(0, "laps", &["3".into()], "laps 3").unwrap();
    m.runtime_mut().tick(1004);
    let view = m.runtime_mut().profiler(&args("view"), &dir).unwrap();
    for (what, calls) in [("[race] event cs:call_lua", 3), ("[race] command /laps", 1), ("[race] timers", 3), ("[user_lua] export user_lua.lua_mul", 3)] {
        let row = view.iter().find(|l| l.ends_with(what)).unwrap_or_else(|| panic!("{what}: {view:#?}"));
        assert_eq!(row.split_whitespace().nth(3), Some(calls.to_string().as_str()), "{row}");
    }
}
