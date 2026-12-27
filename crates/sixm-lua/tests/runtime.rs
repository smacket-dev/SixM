//! Server-side Lua runtime tests: resources started through the real resource manager.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use sixm_lua::{Bag, Limits, LuaRuntime, ScriptValue, StateWrite};
use sixm_resources::{Manager, Runtime};

/// A fresh resources folder. Each resource is (name, [(file, text)]); `fxmanifest.lua` is
/// written from `manifest_extra`, listing every other file as a server script.
/// (name, extra manifest lines, [(file, text)]).
type Spec<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

fn folder(resources: &[Spec]) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("sixm-lua-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, extra, files) in resources {
        let rdir = dir.join(name);
        std::fs::create_dir_all(&rdir).unwrap();
        let mut manifest = String::from("fx_version 'cerulean'\ngame 'gta6'\n");
        manifest.push_str(extra);
        manifest.push('\n');
        if !files.is_empty() && !extra.contains("server_script") {
            let list: Vec<String> = files.iter().map(|(f, _)| format!("'{f}'")).collect();
            manifest.push_str(&format!("server_scripts {{ {} }}\n", list.join(", ")));
        }
        std::fs::write(rdir.join("fxmanifest.lua"), manifest).unwrap();
        for (f, text) in *files {
            let p = rdir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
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

/// Log lines as "resource: text" (errors as "resource: ERROR text").
fn log(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    m.runtime_mut()
        .take_log()
        .into_iter()
        .map(|l| format!("{}: {}{}", l.resource, if l.error { "ERROR " } else { "" }, l.text))
        .collect()
}

fn fast() -> Limits {
    Limits { call: Duration::from_millis(50), start: Duration::from_millis(100), ..Limits::default() }
}

const EXAMPLE: &str = r#"
local hits = 0
local greeting = GetConvar('greeting', 'hello')
print('starting', GetCurrentResourceName(), greeting, GetConvarInt('rounds', 1) + 1)

CreateThread(function()
    for i = 1, 3 do
        print('tick', i, GetGameTimer())
        Wait(100)
    end
end)

SetTimeout(250, function() print('timeout fired') end)

AddEventHandler('race:finish', function(name, time)
    hits = hits + 1
    print('finish', name, time, source == '' and 'server' or tostring(source))
end)

RegisterNetEvent('race:join', function(car)
    print('join from', source, car)
end)

RegisterCommand('laps', function(src, args, raw)
    print('laps by', src, #args, args[1], raw)
    TriggerEvent('race:finish', 'cmd', 1)
end, false)

exports('hits', function() return hits end)
exports('add', function(a, b) return a + b, { sum = a + b } end)

AddEventHandler('onResourceStart', function(name)
    if name == GetCurrentResourceName() then print('started myself') end
end)
"#;

const USER: &str = r#"
local sum, t = exports.race:add(2, 3)
print('sum', sum, t.sum, (exports['race'].add(4, 5)))
TriggerEvent('race:finish', 'Kim', 61.5)
print('hits', exports.race:hits())
GlobalState.mode = 'race'
GlobalState:set('secret', 42, false)
print('mode', GlobalState.mode, GlobalState.secret)
"#;

#[test]
fn example_resource_runs_threads_events_exports_commands_and_convars() {
    let dir = folder(&[("race", "", &[("server.lua", EXAMPLE)]), ("user", "dependency 'race'", &[("main.lua", USER)])]);
    let mut m = manager(&dir, Limits::default());
    m.runtime_mut().convar("greeting", "hi there");
    m.runtime_mut().convar("rounds", "4");
    m.runtime_mut().tick(1000);
    ensure(&mut m, "user");
    assert_eq!(m.running(), ["race", "user"]);
    let l = log(&mut m);
    assert_eq!(
        l,
        [
            "race: starting\trace\thi there\t5",
            "race: started myself",
            "user: sum\t5\t5\t9",
            "race: finish\tKim\t61.5\tserver",
            "user: hits\t1",
            "user: mode\trace\t42",
        ]
    );
    assert_eq!(
        m.runtime_mut().take_state_writes(),
        [
            StateWrite { resource: "user".into(), bag: Bag::Global, key: "mode".into(), value: Some(ScriptValue::str("race")), replicated: true },
            StateWrite { resource: "user".into(), bag: Bag::Global, key: "secret".into(), value: Some(ScriptValue::Int(42)), replicated: false },
        ]
    );

    // Threads wait on the host's clock.
    for t in [1000, 1050, 1100, 1200, 1249, 1250, 1300] {
        m.runtime_mut().tick(t);
    }
    assert_eq!(log(&mut m), ["race: tick\t1\t1000", "race: tick\t2\t1100", "race: tick\t3\t1200", "race: timeout fired"]);

    // Commands: the console is source 0.
    assert_eq!(m.runtime().command("LAPS"), Some(false));
    m.runtime_mut().run_command(0, "laps", &["3".into(), "fast".into()], "laps 3 fast").unwrap();
    assert_eq!(log(&mut m), ["race: laps by\t0\t2\t3\tlaps 3 fast", "race: finish\tcmd\t1\tserver"]);

    // Net events reach only handlers registered with RegisterNetEvent, with `source` set.
    m.runtime_mut().player_joined(3, "Kim");
    m.runtime_mut().trigger_net_event(3, "race:join", vec![ScriptValue::str("elegy")]);
    m.runtime_mut().trigger_net_event(3, "race:finish", vec![ScriptValue::str("cheat"), ScriptValue::Int(1)]);
    assert_eq!(log(&mut m), ["race: join from\t3\telegy"]);
}

#[test]
fn errors_stay_in_their_handler_and_resource() {
    let bad = r#"
        AddEventHandler('ping', function() error('boom') end)
        AddEventHandler('ping', function() print('second handler still runs') end)
        CreateThread(function() local x = nil; return x.field end)
    "#;
    let good = "AddEventHandler('ping', function(n) print('good got', n) end)";
    let broken_file = "this is not lua";
    let dir = folder(&[("bad", "", &[("a.lua", bad), ("b.lua", broken_file)]), ("good", "", &[("main.lua", good)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "bad");
    ensure(&mut m, "good");
    let l = log(&mut m);
    assert_eq!(l.len(), 1, "{l:?}");
    assert!(l[0].starts_with("bad: ERROR b.lua: ") && l[0].contains("bad/b.lua"), "{l:?}");
    assert!(m.is_running("bad"), "FiveM keeps a resource with a failing script started");
    m.runtime_mut().tick(1);
    let l = log(&mut m);
    assert!(l[0].starts_with("bad: ERROR thread: ") && l[0].contains("nil value"), "{l:?}");
    m.runtime_mut().trigger_event("ping", vec![ScriptValue::Int(7)]);
    let l = log(&mut m);
    assert_eq!(l.len(), 3, "{l:?}");
    assert!(l[0].starts_with("bad: ERROR event ping: ") && l[0].contains("boom"), "{l:?}");
    assert_eq!(l[1..], ["bad: second handler still runs", "good: good got\t7"]);
}

#[test]
fn restart_releases_everything_the_old_copy_made() {
    let code = r#"
        AddEventHandler('ping', function() print('ping', GlobalCounter) end)
        RegisterCommand('hello', function() print('hello') end, true)
        exports('value', function() return 1 end)
        AddStateBagChangeHandler('mode', 'global', function() end)
        GlobalCounter = (GlobalCounter or 0) + 1
        CreateThread(function() while true do Wait(1000) end end)
        SetTimeout(5000, function() print('timeout of copy', GlobalCounter) end)
        big = string.rep('x', 1024 * 1024)
        AddEventHandler('onResourceStop', function(name) print('stopping', name) end)
    "#;
    let dir = folder(&[("svc", "", &[("main.lua", code)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "svc");
    let before = m.runtime().stats("svc").unwrap();
    assert_eq!((before.handlers, before.commands, before.exports, before.state_handlers, before.threads), (2, 1, 1, 1, 2));
    assert!(before.memory > 1024 * 1024);
    for _ in 0..5 {
        ensure(&mut m, "svc"); // a restart
    }
    let after = m.runtime().stats("svc").unwrap();
    assert_eq!(after.handlers, before.handlers);
    assert_eq!(after.threads, before.threads);
    assert!(after.memory < before.memory * 2, "old states were freed: {} vs {}", after.memory, before.memory);
    let l = log(&mut m);
    assert_eq!(l, vec!["svc: stopping\tsvc"; 5]);
    // A fresh state each time: globals started over.
    m.runtime_mut().trigger_event("ping", vec![]);
    assert_eq!(log(&mut m), ["svc: ping\t1"]);
    // Only the running copy's timeout fires.
    m.runtime_mut().tick(10_000);
    assert_eq!(log(&mut m), ["svc: timeout of copy\t1"]);

    m.run_line("stop svc").unwrap();
    assert_eq!(log(&mut m), ["svc: stopping\tsvc"]);
    assert!(m.runtime().stats("svc").is_none());
    assert_eq!(m.runtime().command("hello"), None);
    assert!(m.runtime().resources().is_empty());
    m.runtime_mut().tick(20_000);
    m.runtime_mut().trigger_event("ping", vec![]);
    assert!(log(&mut m).is_empty());
}

#[test]
fn runaway_code_is_stopped_by_the_time_budget() {
    let looping = r#"
        print('loading')
        CreateThread(function() while true do end end)
        CreateThread(function() coroutine.wrap(function() while true do end end)() end)
        CreateThread(function() while true do pcall(function() while true do end end) end end)
        AddEventHandler('spin', function() while true do end end)
        exports('spin', function() while true do end end)
    "#;
    let start_loop = "while true do end";
    let other = r#"
        AddEventHandler('spin', function() print('other handler ran') end)
        RegisterCommand('callspin', function()
            local ok, err = pcall(function() return exports.looping:spin() end)
            print('export call failed', not ok)
        end, false)
    "#;
    let dir = folder(&[
        ("looping", "", &[("main.lua", looping)]),
        ("startloop", "", &[("main.lua", start_loop)]),
        ("other", "", &[("main.lua", other)]),
    ]);
    let mut m = manager(&dir, fast());
    ensure(&mut m, "looping");
    ensure(&mut m, "startloop");
    ensure(&mut m, "other");
    let l = log(&mut m);
    assert_eq!(l[0], "looping: loading");
    assert!(l[1].starts_with("startloop: ERROR main.lua: ") && l[1].contains("time budget"), "{l:?}");
    let t = std::time::Instant::now();
    m.runtime_mut().tick(1);
    assert!(t.elapsed() < Duration::from_secs(2), "three runaway threads took {:?}", t.elapsed());
    let l = log(&mut m);
    assert_eq!(l.len(), 3, "{l:?}");
    assert!(l.iter().all(|x| x.starts_with("looping: ERROR thread: ") && x.contains("time budget")), "{l:?}");
    m.runtime_mut().trigger_event("spin", vec![]);
    let l = log(&mut m);
    assert!(l[0].starts_with("looping: ERROR event spin") && l[0].contains("time budget"), "{l:?}");
    assert_eq!(l[1], "other: other handler ran");
    m.runtime_mut().run_command(0, "callspin", &[], "callspin").unwrap();
    assert_eq!(log(&mut m), ["other: export call failed\ttrue"]);
    assert!(m.runtime().stats("looping").unwrap().overruns >= 5);
    // Still usable afterwards.
    m.runtime_mut().trigger_event("spin", vec![]);
    assert_eq!(log(&mut m).len(), 2);
}

#[test]
fn memory_limit_is_per_resource() {
    let hog = r#"
        local ok, err = pcall(function()
            local t = {}
            for i = 1, 1e7 do t[i] = string.rep('y', 64) .. i end
        end)
        print('hog ok', ok, tostring(err):find('memory') ~= nil)
        print('still works', 1 + 1)
    "#;
    let fine = "local s = string.rep('z', 1024 * 1024) print('fine', #s)";
    let dir = folder(&[("hog", "", &[("main.lua", hog)]), ("fine", "", &[("main.lua", fine)])]);
    let mut m = manager(&dir, Limits { memory: 4 * 1024 * 1024, ..Limits::default() });
    ensure(&mut m, "hog");
    ensure(&mut m, "fine");
    assert_eq!(log(&mut m), ["hog: hog ok\tfalse\ttrue", "hog: still works\t2", "fine: fine\t1048576"]);
    assert!(m.runtime().stats("hog").unwrap().memory <= 4 * 1024 * 1024);
}

#[test]
fn frameworks_see_onesync_on_and_the_games_name() {
    let dir = folder(&[("t", "", &[("main.lua", "print(GetConvar('onesync', 'off'), GetConvarBool('onesync_enableInfinity', false), GetConvar('gamename', 'gta5'))")])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "t");
    assert_eq!(log(&mut m), ["t: on\ttrue\tgta6"]);
}

#[test]
fn debug_tells_where_code_is_and_nothing_more() {
    let probe = r#"
        local names = {}
        for k in pairs(debug) do names[#names + 1] = k end
        table.sort(names)
        print(table.concat(names, ' '))
        local function who() return debug.getinfo(2, 'Sl') end
        local i = who()
        print(i.source, i.short_src, i.currentline, i.what)
        local f = debug.getinfo(who, 'S')
        print(f.short_src, f.linedefined, debug.getinfo(who).func, debug.getinfo(1).func)
        print(debug.getinfo(500), debug.getinfo(-1), pcall(debug.getinfo, 'x') == false)
        CreateThread(function()
            Wait(0)
            print((debug.traceback('here', 1):gsub('\n.*', '')), debug.traceback():find('main.lua', 1, true) ~= nil, debug.traceback(names) == names)
        end)
    "#;
    let dir = folder(&[("probe", "", &[("main.lua", probe)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "probe");
    m.runtime_mut().tick(1);
    m.runtime_mut().tick(2);
    assert_eq!(log(&mut m), [
        "probe: getinfo traceback",
        "probe: @@probe/main.lua\t@probe/main.lua\t7\tmain",
        "probe: @probe/main.lua\t6\tnil\tnil",
        "probe: nil\tnil\ttrue",
        "probe: here\ttrue\ttrue",
    ]);
}

#[test]
fn the_sandbox_has_no_outside_files_processes_or_bytecode() {
    let probe = r#"
        print(debug.sethook, require, package, dofile, loadfile, os.exit, os.getenv('PATH'), string.dump)
        print(io.open('/etc/passwd'), io.open('../main.lua'), os.remove('/etc/passwd'), os.execute(), os.execute('id'), io.popen('id'))
        print(type(os.time()), type(os.clock()))
        print(load('return 1 + 1')())
        local f, err = load('\27Lua', 'bin', 'b')
        print(f, err ~= nil)
        local env = { x = 5 }
        print(load('return x', 'env', 't', env)())
    "#;
    let dir = folder(&[("probe", "", &[("main.lua", probe)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "probe");
    let l = log(&mut m);
    assert_eq!(l[0], format!("probe: {}", ["nil"; 8].join("\t")));
    assert_eq!(l[1], "probe: nil\tnil\tnil\tfalse\tnil\tnil\tPermission denied\t13");
    assert_eq!(l[2..], ["probe: number\tnumber", "probe: 2", "probe: nil\ttrue", "probe: 5"]);
}

#[test]
fn cross_resource_values_are_copied_and_functions_stay_with_their_owner() {
    let a = r#"
        AddEventHandler('cb', function(t, f) print('a got', t.inner.n, type(f)) end)
        exports('mutate', function(t) t.n = 99 return t end)
        exports('again', function(n) if n > 0 then return exports.b:again(n - 1) end return 'bottom' end)
    "#;
    let b = r#"
        AddEventHandler('cb', function(t, f) print('b got', t.inner.n, f and f()) end)
        RegisterCommand('go', function()
            local t = { n = 1 }
            local r = exports.a:mutate(t)
            print('copied', t.n, r.n)
            local ok, err = pcall(TriggerEvent, 'cb', { inner = { n = 2 } }, coroutine.create(function() end))
            print('thread arg refused', ok, tostring(err):find('thread') ~= nil)
            TriggerEvent('cb', { inner = { n = 3 } }, function() return 'fn' end)
            local ok2, err2 = pcall(function() return exports.a:again(1000) end)
            print('deep recursion refused', ok2, tostring(err2):find('nest') ~= nil)
            print('missing export', pcall(function() return exports.nope:thing() end))
        end, false)
        exports('again', function(n) return exports.a:again(n) end)
    "#;
    let dir = folder(&[("a", "", &[("main.lua", a)]), ("b", "", &[("main.lua", b)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "a");
    ensure(&mut m, "b");
    m.runtime_mut().run_command(0, "go", &[], "go").unwrap();
    let l = log(&mut m);
    assert_eq!(l[0], "b: copied\t1\t99");
    // Nothing runs when an argument can't be copied for another resource's handler.
    assert_eq!(l[1], "b: thread arg refused\tfalse\ttrue");
    assert_eq!(l[2], "a: a got\t3\tfunction");
    assert_eq!(l[3], "b: b got\t3\tfn");
    assert_eq!(l[4], "b: deep recursion refused\tfalse\ttrue");
    assert!(l[5].starts_with("b: missing export\tfalse\t") && l[5].contains("No such export thing in resource nope"), "{l:?}");
}

#[test]
fn state_bags_players_and_change_handlers() {
    let code = r#"
        AddStateBagChangeHandler('score', nil, function(bag, key, value, _, replicated)
            print('change', bag, key, value, replicated)
        end)
        AddEventHandler('playerJoining', function()
            local src = source
            print('joining', src, GetPlayerName(src), #GetPlayers())
            Player(src).state.score = 0
        end)
        AddEventHandler('playerDropped', function(reason, resource, code) print('dropped', source, reason, resource, code) end)
        RegisterCommand('kick', function() DropPlayer(4, 'spam') end)
        RegisterCommand('state', function(src)
            print('score', Player(3).state.score, pcall(function() Player(9).state.x = 1 end))
            print('function refused', pcall(function() GlobalState.t = { f = print } end))
        end, false)
    "#;
    let dir = folder(&[("bags", "", &[("main.lua", code)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "bags");
    m.runtime_mut().player_joined(3, "Kim");
    assert_eq!(log(&mut m), ["bags: joining\t3\tKim\t1"]);
    let w = m.runtime_mut().take_state_writes();
    assert_eq!(w.len(), 1);
    assert_eq!((w[0].bag, w[0].key.as_str(), &w[0].value), (Bag::Player(3), "score", &Some(ScriptValue::Int(0))));
    // The server accepted it and a client changed it later.
    m.runtime_mut().state_changed(Bag::Player(3), "score", Some(ScriptValue::Int(0)), true);
    m.runtime_mut().state_changed(Bag::Player(3), "score", Some(ScriptValue::Int(5)), true);
    m.runtime_mut().state_changed(Bag::Player(3), "other", Some(ScriptValue::Int(1)), true);
    assert_eq!(log(&mut m), ["bags: change\tplayer:3\tscore\t0\ttrue", "bags: change\tplayer:3\tscore\t5\ttrue"]);
    m.runtime_mut().run_command(3, "state", &[], "state").unwrap();
    let l = log(&mut m);
    assert!(l[0].starts_with("bags: score\t5\tfalse\t") && l[0].contains("no player 9"), "{l:?}");
    assert!(l[1].starts_with("bags: function refused\tfalse\t"), "{l:?}");
    m.runtime_mut().player_dropped(3, "Exiting");
    // The third argument is FiveM's own number for the reason, which its docs don't list: always 0.
    assert_eq!(log(&mut m), ["bags: dropped\t3\tExiting\t\t0"]);
    m.runtime_mut().player_joined(4, "Bo");
    m.runtime_mut().run_command(0, "kick", &[], "kick").unwrap();
    m.runtime_mut().player_dropped(4, "spam");
    m.runtime_mut().player_joined(4, "Al");
    m.runtime_mut().player_dropped(4, "Exiting");
    let l = log(&mut m);
    assert_eq!([&l[1], &l[3]], ["bags: dropped\t4\tspam\tbags\t0", "bags: dropped\t4\tExiting\t\t0"], "{l:?}");
}

#[test]
fn wait_outside_a_thread_and_cancel_event() {
    let code = r#"
        AddEventHandler('chat', function() CancelEvent() end)
        AddEventHandler('chat', function() print('canceled so far', WasEventCanceled()) end)
        exports('waits', function() Wait(10) end)
        RegisterCommand('w', function()
            print(pcall(function() return exports.other:waits() end))
            -- Where Lua can't suspend the caller (here in a sort's comparison), waiting is an error.
            table.sort({ 2, 1 }, function() print(pcall(function() return exports.other:waits() end)) return false end)
        end, false)
        print('top-level wait')
        Wait(50)
        print('after wait', GetGameTimer())
    "#;
    let other = "exports('waits', function() Wait(10) return 'waited' end)";
    let dir = folder(&[("c", "", &[("main.lua", code)]), ("other", "", &[("main.lua", other)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "other");
    ensure(&mut m, "c");
    assert_eq!(log(&mut m), ["c: top-level wait"]);
    m.runtime_mut().tick(60);
    assert_eq!(log(&mut m), ["c: after wait\t60"]);
    assert!(m.runtime_mut().trigger_event("chat", vec![]));
    assert_eq!(log(&mut m), ["c: canceled so far\ttrue"]);
    m.runtime_mut().run_command(0, "w", &[], "w").unwrap();
    assert_eq!(log(&mut m), Vec::<String>::new(), "it waits as well");
    m.runtime_mut().tick(100);
    m.runtime_mut().tick(101);
    let l = log(&mut m);
    assert_eq!(l[0], "c: true\twaited");
    assert!(l[1].starts_with("c: false\t") && l[1].contains("its caller can't wait"), "{l:?}");
}

#[test]
fn slow_patterns_are_stopped_by_the_time_budget() {
    let code = r#"
        local s = string.rep('a', 3000)
        local slow = string.rep('a*', 6) .. 'b'
        RegisterCommand('slow', function()
            local ok, err = pcall(string.find, s, slow)
            print('find stopped', ok, tostring(err):find('time budget') ~= nil)
        end, false)
        RegisterCommand('slowloop', function()
            while true do pcall(s.gsub, s, slow, 'x') end
        end, false)
        RegisterCommand('fine', function()
            print(('key=value; other=2'):match('(%w+)=(%w+)'), ('a,b,,c'):gsub(',', ';'))
            for k, v in string.gmatch('a=1, b=2', '(%w+)=(%w+)') do print(k, v) end
            print(s:find('aab', 1, true), #s:rep(2))
        end, false)
    "#;
    let dir = folder(&[("pat", "", &[("main.lua", code)])]);
    let mut m = manager(&dir, fast());
    ensure(&mut m, "pat");
    for cmd in ["slow", "slowloop"] {
        let t = std::time::Instant::now();
        m.runtime_mut().run_command(0, cmd, &[], cmd).unwrap();
        assert!(t.elapsed() < Duration::from_secs(2), "{cmd} took {:?}", t.elapsed());
    }
    let l = log(&mut m);
    assert_eq!(l[0], "pat: find stopped\tfalse\ttrue");
    assert!(l[1].starts_with("pat: ERROR command /slowloop: ") && l[1].contains("time budget"), "{l:?}");
    m.runtime_mut().run_command(0, "fine", &[], "fine").unwrap();
    assert_eq!(log(&mut m), ["pat: key\ta;b;;c\t3", "pat: a\t1", "pat: b\t2", "pat: nil\t6000"]);
}

#[test]
fn latent_events_have_ids_progress_owners_and_a_memory_bound() {
    use revived_proto::netevent::{unpack, Arg};
    let dir = folder(&[
        ("net", "", &[("server.lua", r#"
local function p(id) local t = SixM.GetLatentEventProgress(id) return t and t.sent, t and t.total, t and t.players end
RegisterCommand('send', function()
    first = TriggerLatentClientEvent('stock', -1, 25000, string.rep('z', 20000), 7)
    print(first, p(first))
end)
RegisterCommand('ask', function() print(p(first)) end)
RegisterCommand('fill', function()
    local n, big = 0, string.rep('z', 4000000)
    while pcall(TriggerLatentClientEvent, 'big', 1, 0, big) do n = n + 1 end
    print('fits', n, tostring(select(2, pcall(TriggerLatentClientEvent, 'big', 1, 0, big))):match('too many[^\n]*'))
end)
-- One string referred to many times would be copied 4 GiB long.
RegisterCommand('alias', function()
    local t, s = {}, string.rep('z', 1000000)
    for i = 1, 4000 do t[i] = s end
    print(pcall(TriggerLatentClientEvent, 'x', 1, 0, t))
end)
"#)]),
        ("other", "", &[("server.lua", "RegisterCommand('steal', function() print(SixM.CancelLatentEvent(1), SixM.CancelLatentEvent('x')) end)")]),
    ]);
    let mut m = manager(&dir, fast());
    ensure(&mut m, "net");
    ensure(&mut m, "other");
    log(&mut m);
    let run = |m: &mut Manager<LuaRuntime>, c: &str| {
        m.runtime_mut().run_command(0, c, &[], c).unwrap();
        log(m)
    };
    assert_eq!(run(&mut m, "send"), ["net: 1\t0\t20005\t0"]);
    assert_eq!(run(&mut m, "steal"), ["other: false\tfalse"]);
    let sent = m.runtime_mut().take_client_events();
    assert_eq!(sent[0].latent, Some(sixm_lua::Latent { id: 1, bps: 25_000 }));
    assert_eq!(unpack(&sent[0].payload).unwrap()[1], Arg::Int(7));
    m.runtime_mut().sync_latent(&[(1, sixm_lua::LatentProgress { sent: 480, receivers: 3 })].into());
    assert_eq!(run(&mut m, "ask"), ["net: 480\t20005\t3"]);
    m.runtime_mut().sync_latent(&Default::default());
    assert_eq!(run(&mut m, "ask"), ["net: nil\tnil\tnil"]);
    assert!(!m.runtime().has_latent());
    assert_eq!(run(&mut m, "fill"), ["net: fits\t16\ttoo many latent events are still being sent (at most 256 with 64 MiB in all)"]);
    let l = run(&mut m, "alias");
    assert!(l[0].contains("strings take more than 4194304 bytes in all"), "{l:?}");
}

#[test]
fn trigger_client_event_packs_arguments_and_refuses_bad_calls() {
    use revived_proto::netevent::{unpack, Arg};
    let dir = folder(&[(
        "net",
        "",
        &[(
            "server.lua",
            r#"
RegisterNetEvent('bank:deposit', function(amount, note)
    print('deposit', source, amount, note.memo)
    TriggerClientEvent('bank:receipt', source, amount, { 'a', 'b' })
end)
TriggerClientEvent('hello', -1, 1, 2.5, 'x', true)
TriggerClientEvent('hello', '3')
for _, bad in ipairs({
    function() TriggerClientEvent('x', 0) end,
    function() TriggerClientEvent('x', 256) end,
    function() TriggerClientEvent('x', 'nobody') end,
    function() TriggerClientEvent('', 1) end,
    function() TriggerClientEvent('x', 1, print) end,
    function() TriggerClientEvent('x', 1, string.rep('z', 17000)) end,
    function() TriggerLatentClientEvent('x', 0, 0) end,
    function() TriggerLatentClientEvent('x', 1, 'fast') end,
    function() TriggerLatentClientEvent('__sixm_internal:x', 1, 0) end,
    function() TriggerLatentClientEvent('x', 1, 0, string.rep('z', 4194304)) end,
}) do
    local ok, err = pcall(bad)
    err = tostring(err)
    print(ok, err:match('Trigger%a*ClientEvent [^ ]*: ([^\n]*)'))
end
"#,
        )],
    )]);
    let mut m = manager(&dir, fast());
    ensure(&mut m, "net");
    let out = log(&mut m);
    assert_eq!(
        out,
        [
            "net: false\tthe target must be a player's server ID or -1 for everyone",
            "net: false\tthe target must be a player's server ID or -1 for everyone",
            "net: false\tthe target must be a player's server ID or -1 for everyone",
            "net: false\tevent names are 1 to 128 bytes without control characters",
            "net: true\tnil",
            "net: false\tthe arguments take 17004 bytes; a network event carries at most 16384",
            "net: false\tthe target must be a player's server ID or -1 for everyone",
            "net: false\tthe bytes per second must be a number",
            "net: false\tnames starting __sixm_internal: belong to SixM",
            "net: false\tthe arguments take 4194310 bytes; a latent event carries at most 4194304",
        ]
    );
    let sent = m.runtime_mut().take_client_events();
    assert_eq!(sent.len(), 3, "the third carries a function");
    assert_eq!((sent[0].target, sent[0].name.as_str()), (sixm_lua::ClientEventTarget::All, "hello"));
    assert_eq!(unpack(&sent[0].payload).unwrap(), [Arg::Int(1), Arg::Float(2.5), Arg::Str(b"x".to_vec()), Arg::Bool(true)]);
    assert_eq!((sent[1].target, unpack(&sent[1].payload).unwrap()), (sixm_lua::ClientEventTarget::Player(3), vec![]));

    // A registered net event from player 4 runs with `source` = 4 and can answer that player.
    assert!(m.runtime_mut().is_net_event("bank:deposit"));
    assert!(!m.runtime_mut().is_net_event("hello"));
    let note = ScriptValue::Table(vec![(ScriptValue::str("memo"), ScriptValue::str("rent"))]);
    m.runtime_mut().trigger_net_event(4, "bank:deposit", vec![ScriptValue::Int(50), note]);
    assert_eq!(log(&mut m), ["net: deposit\t4\t50\trent"]);
    let sent = m.runtime_mut().take_client_events();
    assert_eq!(sent[0].target, sixm_lua::ClientEventTarget::Player(4));
    assert_eq!(
        unpack(&sent[0].payload).unwrap(),
        [Arg::Int(50), Arg::Array(vec![Arg::Str(b"a".to_vec()), Arg::Str(b"b".to_vec())])]
    );
}

#[test]
fn world_calls_queue_for_the_host_and_stop_releases_the_resources_entities() {
    use sixm_lua::{EntityInfo, PlayerInfo, WorldOp};
    let code = r#"
        local v = vector3(1, 2, 3) + vector3(1, 1, 1) * 2
        print('vec', v.x, v[2], v.z, vector_length(vector3(3, 4, 0)), tostring(v), v == vector3(3, 4, 5))
        print('hash', GetHashKey('Adder') == GetHashKey('adder'), GetHashKey('adder') < 0 or GetHashKey('adder') >= 0)
        car = CreateVehicle(0xB779A091, 1.0, 2.0, 3.0, -10.0, true, false)
        print('pending', DoesEntityExist(car), GetEntityHeading(car), GetEntityModel(car))
        RegisterCommand('check', function()
            print('car', DoesEntityExist(car), NetworkGetNetworkIdFromEntity(car), NetworkGetEntityOwner(car), GetEntityRoutingBucket(car))
            local ped = GetPlayerPed(3)
            print('ped', DoesEntityExist(ped), GetEntityCoords(ped).y, GetEntityHeading(ped), GetPlayerRoutingBucket('3'))
            SetEntityCoords(ped, 0.0, 0.0, 0.0)
            DeleteEntity(ped)
        end, false)
    "#;
    let dir = folder(&[("cars", "", &[("main.lua", code)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "cars");
    assert_eq!(log(&mut m), ["cars: vec\t3.0\t4.0\t5.0\t5.0\tvector3(3.0, 4.0, 5.0)\ttrue", "cars: hash\ttrue\ttrue", "cars: pending\tfalse\t350.0\t-1216765807"]);
    let ops = m.runtime_mut().take_world_ops();
    let handle = match ops.as_slice() {
        [WorldOp::Create { handle, resource, kind: 1, model: 0xB779A091, pos, heading, bucket: 0 }] => {
            assert_eq!((resource.as_str(), *pos, *heading), ("cars", [1.0, 2.0, 3.0], 350.0));
            *handle
        }
        other => panic!("{other:?}"),
    };
    // The host made it, in bucket 4, owned by player 3.
    let rt = m.runtime_mut();
    rt.world_entity(handle, Some(EntityInfo { kind: 1, model: 0xB779A091, pos: [1.0, 2.0, 3.0], heading: 350.0, bucket: 4, net_id: 65_537, owner: 3, vehicle: None }));
    rt.player_joined(3, "Kim");
    rt.world_player(3, PlayerInfo { bucket: 4, pos: Some([5.0, 6.0, 7.0]), heading: 90.0, ..PlayerInfo::default() });
    assert_eq!(rt.world_handles(), [handle]);
    rt.run_command(0, "check", &[], "check").unwrap();
    let l = log(&mut m);
    assert_eq!(&l[..2], ["cars: car\ttrue\t65537\t3\t4", "cars: ped\ttrue\t6.0\t90.0\t4"]);
    // A player's ped moves in its player's own game, and can't be deleted: logged, nothing queued.
    assert!(l.len() == 3 && l[2].contains("ERROR") && l[2].contains("can't be deleted"), "{l:?}");
    let order = revived_proto::PlayerOrder::Coords { pos: [0.0; 3] };
    assert_eq!(m.runtime_mut().take_world_ops(), [WorldOp::PlayerOrder { player: 3, resource: "cars".into(), order, vehicle: 0 }]);
    // Stopping the resource deletes its entity.
    assert!(m.run_line("stop cars").unwrap().unwrap().ok());
    assert_eq!(m.runtime_mut().take_world_ops(), [WorldOp::Delete { handle }]);
    assert!(m.runtime_mut().world_handles().is_empty());
}

#[test]
fn json_round_trip_is_resource_local() {
    let first = r#"
        local v = json.decode([=[{"a":[true,null,false,{},[]],"b":"é\u0000\"[,","b2":1,"b2":2}]=])
        assert(v.a[2] == json.null and #v.a == 5 and v.b2 == 2)
        assert(v.b == 'é\0"[,')
        assert(json.encode(v.a) == '[true,null,false,{},[]]')
        assert(json.decode(json.encode(v)).b == v.b)
        assert(json.encode(nil) == 'null' and json.decode('null') == json.null)
        local a = json.decode('[1]')
        a[1] = nil
        assert(json.encode(a) == '[]' and json.encode({}) == '{}')
        for _,i in ipairs({math.mininteger, math.maxinteger, 9007199254740993}) do
            local n = json.decode(json.encode(i))
            assert(math.type(n) == 'integer' and n == i)
        end
        assert(json.decode(json.encode(0.12345678901234567)) == 0.12345678901234567)
        local t = setmetatable({[2]=2,[1]=1}, {__pairs=error,__index=error,__len=error,__tostring=error})
        assert(json.encode({t,t}) == '[[1,2],[1,2]]')
        json.encode = nil
        print('ok')
    "#;
    let second = "assert(json.encode({x=json.null}) == '{\"x\":null}') print('ok')";
    let dir = folder(&[("one", "", &[("server.lua", first)]), ("two", "", &[("server.lua", second)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "one");
    ensure(&mut m, "two");
    assert_eq!(log(&mut m), ["one: ok", "two: ok"]);
}

#[test]
fn json_takes_fivem_style_tables_and_large_texts_within_the_memory_limit() {
    let script = r#"
        assert(json.encode({[2]=true}) == '[null,true]', json.encode({[2]=true}))
        local slots = json.decode(json.encode({[3]='a',[40]='b'}))
        assert(slots['3'] == 'a' and slots['40'] == 'b')
        local mixed = json.decode(json.encode({1, x=2, [0]=3, [1.5]=4}))
        assert(mixed['1'] == 1 and mixed.x == 2 and mixed['0'] == 3 and mixed['1.5'] == 4)
        assert(json.encode({a=1}, {indent=true}) == '{\n  "a": 1\n}')
        local list = {}
        for i = 1, 20000 do list[i] = 'item number ' .. i end
        assert(#json.decode(json.encode(list)) == 20000)
        local text = '[' .. ('1,'):rep(200000) .. '1]'
        local ok, why = pcall(json.decode, text)
        assert(not ok and tostring(why):find('memory'), why)
        print('ok')
    "#;
    let dir = folder(&[("test", "", &[("server.lua", script)])]);
    let mut m = manager(&dir, Limits { memory: 8 * 1024 * 1024, start: Duration::from_secs(20), ..Limits::default() });
    ensure(&mut m, "test");
    assert_eq!(log(&mut m), ["test: ok"]);
}

#[test]
fn json_rejects_lossy_and_invalid_data() {
    let script = r#"
        local t = {}
        t.self = t
        for _,v in ipairs({t, 0/0, math.huge, -math.huge, print, '\255', {['\255']=1}, {[true]=1}}) do
            assert(not pcall(json.encode, v))
        end
        for _,s in ipairs({false, 123, '', '[1,]', 'true false', '"\255"', '"\\ud800"', '1e999',
                           '9223372036854775808', '-9223372036854775809', '18446744073709551616'}) do
            assert(not pcall(json.decode, s))
        end
        print(json.encode(json.decode('[1]')))
    "#;
    let dir = folder(&[("test", "", &[("server.lua", script)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "test");
    assert_eq!(log(&mut m), ["test: [1]"]);
}

#[test]
fn json_bounds_both_directions() {
    let script = r#"
        local rep = string.rep
        local most = 4194304
        local s = '"' .. rep('x',most - 2) .. '"'
        assert(json.encode(json.decode(s)) == s)
        assert(not pcall(json.decode, s .. ' '))
        assert(not pcall(json.encode, rep('x',most - 1)))
        assert(not pcall(json.encode, rep('\0',most // 6 + 1)))
        local deep = rep('[',32) .. '0' .. rep(']',32)
        local t = json.decode(deep)
        assert(json.encode(t) == deep)
        assert(not pcall(json.decode, '[' .. deep .. ']'))
        assert(not pcall(json.encode, {t}))
        local many = '[' .. rep('0,',262143) .. '0]'
        local a = json.decode(many)
        assert(json.encode(a) == many)
        assert(not pcall(json.decode, '[' .. many .. ']'))
        assert(not pcall(json.encode, {a}))
        local tree = {}
        for i=1,20 do tree = {tree,tree} end
        assert(not pcall(json.encode, tree))
        print('ok')
    "#;
    let dir = folder(&[("test", "", &[("server.lua", script)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "test");
    assert_eq!(log(&mut m), ["test: ok"]);
}

#[test]
fn retired_player_bag_discards_only_its_pending_writes() {
    let code = r#"
        RegisterCommand('queue', function()
            Player(3).state:set('before_drop', 7, true)
            Player(4).state:set('keep_other', 8, true)
            GlobalState.keep_global = 9
        end, false)
        AddEventHandler('playerDropped', function()
            Player(source).state:set('during_drop', 10, true)
        end)
        RegisterCommand('check', function()
            assert(Player(3).state.before_drop == nil)
            assert(Player(3).state.during_drop == nil)
            Player(3).state:set('new_player', 11, true)
        end, false)
    "#;
    let dir = folder(&[("bags", "", &[("main.lua", code)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "bags");
    let rt = m.runtime_mut();
    rt.player_joined(3, "First");
    rt.player_joined(4, "Other");
    rt.run_command(0, "queue", &[], "queue").unwrap();
    rt.player_dropped(3, "Exiting");
    rt.player_joined(3, "Next");
    rt.run_command(0, "check", &[], "check").unwrap();
    let writes = rt.take_state_writes();
    let keys: Vec<_> = writes.iter().map(|w| (w.bag, w.key.as_str())).collect();
    assert_eq!(keys, [(Bag::Player(4), "keep_other"), (Bag::Global, "keep_global"), (Bag::Player(3), "new_player")]);
    assert!(writes.iter().all(|w| w.replicated));
}

#[test]
fn malformed_lua_restart_keeps_running_instance_and_unrelated_resource() {
    const A: &str = "local n = 0; AddEventHandler('poll', function() n = n + 1; print('old:' .. n) end)";
    const B: &str = "local n = 0; AddEventHandler('poll', function() n = n + 1; print('other:' .. n) end)";
    const REPLACEMENT: &str = "print('new boot'); local n = 0; AddEventHandler('poll', function() n = n + 1; print('new:' .. n) end)";
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sixm-lua-restart-{}-{n}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => break dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create restart fixture: {e}"),
        }
    };
    for (name, script) in [("a", A), ("b", B)] {
        let resource = dir.join(name);
        std::fs::create_dir(&resource).unwrap();
        std::fs::write(resource.join("fxmanifest.lua"),
            "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'main.lua'\n").unwrap();
        std::fs::write(resource.join("main.lua"), script).unwrap();
    }
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "a");
    ensure(&mut m, "b");
    let poll = |m: &mut Manager<LuaRuntime>| {
        m.runtime_mut().trigger_event("poll", vec![]);
        let mut lines = log(m);
        lines.sort_unstable();
        lines
    };
    assert_eq!(poll(&mut m), ["a: old:1", "b: other:1"]);

    std::fs::write(dir.join("a/main.lua"), "local malformed =").unwrap();
    assert!(m.run_line("refresh").unwrap().unwrap().ok());
    let refused = m.run_line("restart a").unwrap().unwrap();
    assert!(matches!(refused.events.as_slice(),
        [sixm_resources::Event::NotRestarted { name, reason }]
            if name == "a" && reason.contains("Lua restart preflight")));
    assert_eq!(poll(&mut m), ["a: old:2", "b: other:2"]);

    std::fs::write(dir.join("a/main.lua"), REPLACEMENT).unwrap();
    assert!(m.run_line("refresh").unwrap().unwrap().ok());
    assert!(m.run_line("restart a").unwrap().unwrap().ok());
    assert_eq!(log(&mut m), ["a: new boot"]);
    assert_eq!(poll(&mut m), ["a: new:1", "b: other:3"]);
    drop(m);
    std::fs::remove_dir_all(dir).unwrap();
}

struct Kick;

impl sixm_lua::AceCheck for Kick {
    fn player(&self, id: u8, object: &str) -> bool {
        id == 3 && object == "adminmenu.kick"
    }
    fn principal(&self, principal: &str, object: &str) -> bool {
        principal == "group.staff" && object == "adminmenu.kick"
    }
    fn resource(&self, resource: &str, object: &str) -> bool {
        resource == "menu" && object == "command.ban"
    }
}

/// SixM v0.6: IsPlayerAceAllowed asks the host's check (no check: always no), and SixM.AuditLog queues records
/// under the calling resource's name, refusing bad outcomes and empty actions.
#[test]
fn ace_checks_and_audit_records_go_through_the_host() {
    let dir = folder(&[("menu", "", &[("s.lua", r#"
        RegisterCommand('probe', function(src)
            print(IsPlayerAceAllowed(src, 'adminmenu.kick'), IsPlayerAceAllowed(src, 'adminmenu.ban'), IsPlayerAceAllowed(99, 'adminmenu.kick'), IsPlayerAceAllowed(src, 42))
            print(IsPrincipalAceAllowed('group.staff', 'adminmenu.kick'), IsPrincipalAceAllowed('group.none', 'adminmenu.kick'), IsAceAllowed('command.ban'), IsAceAllowed('command.kick'), IsAceAllowed(), IsPrincipalAceAllowed(1, 'adminmenu.kick'))
            print(SixM.AuditLog(src, 'kick', 'denied', 'needs adminmenu.kick'))
            print(SixM.AuditLog(0, 'boot'))
            print(pcall(SixM.AuditLog, src, 'kick', 'maybe'))
            print(pcall(SixM.AuditLog, src, '  '))
        end, false)
    "#)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "menu");
    m.runtime_mut().player_joined(3, "Kim");
    m.runtime_mut().run_command(3, "probe", &[], "probe").unwrap();
    m.runtime_mut().set_ace_check(Some(std::rc::Rc::new(Kick)));
    m.runtime_mut().run_command(3, "probe", &[], "probe").unwrap();
    let lines = log(&mut m);
    assert_eq!(lines[0], "menu: false\tfalse\tfalse\tfalse", "{lines:?}");
    assert_eq!(lines[1], "menu: false\tfalse\tfalse\tfalse\tfalse\tfalse", "{lines:?}");
    assert_eq!(lines[6], "menu: true\tfalse\tfalse\tfalse", "{lines:?}");
    assert_eq!(lines[7], "menu: true\tfalse\ttrue\tfalse\tfalse\tfalse", "{lines:?}");
    assert!(lines[4].contains("outcome \"maybe\" is not ok, denied or failed"), "{lines:?}");
    assert!(lines[5].contains("the action can't be empty"), "{lines:?}");
    let audits = m.runtime_mut().take_audits();
    assert_eq!(audits.len(), 4);
    assert_eq!(audits[0], sixm_lua::ScriptAudit { resource: "menu".into(), player: 3, action: "kick".into(), outcome: sixm_lua::AuditOutcome::Denied, detail: "needs adminmenu.kick".into() });
    assert_eq!((audits[1].player, audits[1].action.as_str(), audits[1].outcome), (0, "boot", sixm_lua::AuditOutcome::Ok));
    let _ = std::fs::remove_dir_all(&dir);
}
