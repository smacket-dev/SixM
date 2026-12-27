//! Server-side JavaScript tests (crates/sixm-js through the server runtime): resources started through the
//! real resource manager, beside Lua resources in the same registry.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use sixm_lua::{Bag, ConsoleCall, ConvarKind, Limits, LuaRuntime, ScriptValue, StateWrite};
use sixm_resources::{Manager, Runtime};

/// (name, extra manifest lines, [(file, text)]); every file is a server script, in order.
type Spec<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

fn folder(resources: &[Spec]) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("sixm-js-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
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
            std::fs::write(rdir.join(f), text).unwrap();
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

const RACE_JS: &str = r#"
let hits = 0;
const greeting = GetConvar('greeting', 'hello');
console.log('starting', GetCurrentResourceName(), greeting, GetConvarInt('rounds', 1) + 1);

let n = 0;
const tick = setTick(() => {
    n++;
    console.log('tick', n, GetGameTimer());
    if (n === 3) clearTick(tick);
});
setTimeout((what) => console.log('timeout fired', what), 250, 'late');
(async () => {
    await Wait(100);
    console.log('after wait', GetGameTimer());
})();

on('race:finish', (name, time) => {
    hits++;
    console.log('finish', name, time, source === '' ? 'server' : String(source));
});
onNet('race:join', (car) => console.log('join from', source, car));

RegisterCommand('laps', (src, args, raw) => {
    console.log('laps by', src, args.length, args[0], raw);
    emit('race:finish', 'cmd', 1);
}, false);

exports('hits', () => hits);
exports('add', (a, b) => ({ sum: a + b, list: [a, b], nested: { ok: true } }));
on('onResourceStart', (name) => {
    if (name === GetCurrentResourceName()) console.log('started myself');
});
"#;

/// A Lua resource using the JavaScript one.
const USER_LUA: &str = r#"
local r = exports.race:add(2, 3)
print('sum', r.sum, r.list[1], r.list[2], r.nested.ok)
TriggerEvent('race:finish', 'Kim', 61.5)
print('hits', exports.race:hits())
exports('lua_mul', function(a, b) return a * b, 'two results' end)
AddEventHandler('js:hello', function(t) print('lua got', t.who, #t.list) end)
"#;

/// A JavaScript resource using the Lua one.
const USER_JS: &str = r#"
const [product, note] = exports.user_lua.lua_mul(6, 7);
console.log('product', product, note);
emit('js:hello', { who: 'js', list: [1, 2, 3] });
GlobalState.mode = 'race';
GlobalState.set('secret', 42, false);
console.log('mode', GlobalState.mode, GlobalState.secret);
"#;

#[test]
fn javascript_runs_threads_events_exports_commands_and_convars_beside_lua() {
    let dir = folder(&[
        ("race", "", &[("server.js", RACE_JS)]),
        ("user_lua", "dependency 'race'", &[("main.lua", USER_LUA)]),
        ("user_js", "dependency 'user_lua'", &[("main.js", USER_JS)]),
    ]);
    let mut m = manager(&dir, Limits::default());
    m.runtime_mut().convar("greeting", "hi there");
    m.runtime_mut().convar("rounds", "4");
    m.runtime_mut().tick(1000);
    ensure(&mut m, "user_js");
    assert_eq!(m.running(), ["race", "user_lua", "user_js"]);
    assert_eq!(
        log(&mut m),
        [
            "race: starting race hi there 5",
            "race: started myself",
            "user_lua: sum\t5\t2\t3\ttrue",
            "race: finish Kim 61.5 server",
            "user_lua: hits\t1",
            "user_js: product 42 two results",
            "user_lua: lua got\tjs\t3",
            "user_js: mode race 42",
        ]
    );
    assert_eq!(
        m.runtime_mut().take_state_writes(),
        [
            StateWrite { resource: "user_js".into(), bag: Bag::Global, key: "mode".into(), value: Some(ScriptValue::str("race")), replicated: true },
            StateWrite { resource: "user_js".into(), bag: Bag::Global, key: "secret".into(), value: Some(ScriptValue::Int(42)), replicated: false },
        ]
    );

    // Timers run on the host's clock; promises resume in the same tick.
    for t in [1001, 1002, 1003, 1004, 1100, 1249, 1250] {
        m.runtime_mut().tick(t);
    }
    assert_eq!(
        log(&mut m),
        ["race: tick 1 1001", "race: tick 2 1002", "race: tick 3 1003", "race: after wait 1100", "race: timeout fired late"]
    );

    // Commands: the console is source 0.
    assert_eq!(m.runtime().command("LAPS"), Some(false));
    m.runtime_mut().run_command(0, "laps", &["3".into(), "fast".into()], "laps 3 fast").unwrap();
    assert_eq!(log(&mut m), ["race: laps by 0 2 3 laps 3 fast", "race: finish cmd 1 server"]);

    // Net events reach only handlers registered with onNet, with `source` set.
    m.runtime_mut().player_joined(3, "Kim");
    m.runtime_mut().trigger_net_event(3, "race:join", vec![ScriptValue::str("elegy")]);
    m.runtime_mut().trigger_net_event(3, "race:finish", vec![ScriptValue::str("cheat"), ScriptValue::Int(1)]);
    assert_eq!(log(&mut m), ["race: join from 3 elegy"]);
}

#[test]
fn both_languages_read_write_and_watch_convars() {
    let lua = r#"
        print(GetConvarFloat('Grip', 1.0), GetConvarFloat('word', 1.5), GetConvarBool('on', false), GetConvarBool('off', true), GetConvarBool('word', true), GetConvarInt('GRIP', 3))
        local cookie = AddConvarChangeListener('mode', function(name, reserved) print('lua', name, GetConvar(name, '-'), reserved) end)
        AddConvarChangeListener(nil, function(name) if name == 'stop' then RemoveConvarChangeListener(cookie) end end)
        AddConvarChangeListener('mode', function() error('broken listener') end)
        print(pcall(AddConvarChangeListener, 'mode', 5))
        SetConvar('n', 5)
        print(GetConvar('N', '-'), pcall(SetConvar, 'n', ('x'):rep(5000)))
    "#;
    let js = r#"
        console.log(GetConvarFloat('grip', 1), GetConvarBool('on', false), GetConvarBool('missing', true));
        const cookie = AddConvarChangeListener('mo*', (name, reserved) => console.log('js', name, GetConvar(name, '-'), reserved));
        on('js:off', () => RemoveConvarChangeListener(cookie));
        SetConvarReplicated('js:x', 'yes');
        console.log(GetConvar('js:x', '-'));
    "#;
    let dir = folder(&[("mix", "", &[("a.lua", lua), ("b.js", js)])]);
    let mut m = manager(&dir, Limits::default());
    for (n, v) in [("grip", "0.5"), ("word", "fast"), ("on", "1"), ("off", "False")] {
        m.runtime_mut().convar(n, v);
    }
    ensure(&mut m, "mix");
    let l = log(&mut m);
    assert_eq!(l[0], "mix: 0.5\t1.5\ttrue\tfalse\ttrue\t0");
    assert!(l[1].contains("false") && l[1].contains("needs a function"), "{l:?}");
    assert!(l[2].starts_with("mix: 5\tfalse") && l[2].contains("at most 64 bytes and values 4096"), "{l:?}");
    assert_eq!(l[3..], ["mix: 0.5 true true", "mix: yes"]);
    let call = |kind, name: &str, value: &str| ConsoleCall::SetConvar { resource: "mix".into(), kind, name: name.into(), value: value.into() };
    assert_eq!(m.runtime_mut().take_console_calls(), [call(ConvarKind::Server, "n", "5"), call(ConvarKind::Replicated, "js:x", "yes")]);

    m.runtime_mut().convar("Mode", "race");
    let l = log(&mut m);
    assert_eq!((l[0].as_str(), l[2].as_str()), ("mix: lua\tMode\trace\tnil", "mix: js Mode race null"), "{l:?}");
    assert!(l[1].contains("ERROR convar change listener") && l[1].contains("broken listener"));
    m.runtime_mut().convar("mode", "race");
    assert!(log(&mut m).is_empty(), "the same value");
    m.runtime_mut().convar("stop", "1");
    m.runtime_mut().trigger_event("js:off", vec![]);
    m.runtime_mut().convar("mode", "drift");
    assert_eq!(log(&mut m).len(), 1, "only the broken one is left");
    m.run_line("stop mix").unwrap();
    log(&mut m);
    m.runtime_mut().convar("mode", "heist");
    assert!(log(&mut m).is_empty());
}

#[test]
fn a_resource_can_mix_lua_and_javascript_files() {
    let lua = r#"
        print('lua first')
        AddEventHandler('both', function(x) print('lua handler', x) end)
        exports('from_lua', function() return 'lua value' end)
    "#;
    let js = r#"
        console.log('js second', exports.mixed.from_lua());
        on('both', (x) => console.log('js handler', x));
        exports('from_js', (x) => x * 2);
        console.log('own export', exports.mixed.from_js(21));
    "#;
    let lua_after = "print('lua third', exports.mixed:from_js(5))";
    let dir = folder(&[("mixed", "", &[("a.lua", lua), ("b.js", js), ("c.lua", lua_after)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "mixed");
    m.runtime_mut().trigger_event("both", vec![ScriptValue::Int(7)]);
    assert_eq!(
        log(&mut m),
        [
            "mixed: lua first",
            "mixed: js second lua value",
            "mixed: own export 42",
            "mixed: lua third\t10",
            "mixed: lua handler\t7",
            "mixed: js handler 7",
        ]
    );
    let s = m.runtime().stats("mixed").unwrap();
    assert_eq!((s.handlers, s.exports), (2, 2));
}

#[test]
fn errors_stay_in_their_handler_and_resource() {
    let bad = r#"
        on('ping', () => { throw new Error('boom'); });
        on('ping', () => console.log('second handler still runs'));
        setTimeout(() => null.field, 0);
        Promise.reject(new Error('nobody caught me'));
        exports('fails', () => { throw new TypeError('bad input'); });
        exports('promise', async () => 1);
    "#;
    let broken_file = "this is not javascript";
    let good = r#"
        on('ping', (n) => console.log('good got', n));
        RegisterCommand('probe', async () => {
            for (const f of ['fails', 'promise', 'missing']) {
                try { console.log(f, await exports.bad[f]()); } catch (e) { console.log(f, String(e.message).split('\n')[0]); }
            }
        }, false);
    "#;
    let dir = folder(&[("bad", "", &[("a.js", bad), ("b.js", broken_file)]), ("good", "", &[("main.js", good)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "bad");
    ensure(&mut m, "good");
    let l = log(&mut m);
    assert!(l[0].starts_with("bad: ERROR unhandled promise rejection: nobody caught me"), "{l:?}");
    assert!(l[1].starts_with("bad: ERROR b.js: SyntaxError") && l[1].contains("bad/b.js"), "{l:?}");
    assert_eq!(l.len(), 2, "{l:?}");
    assert_eq!(m.running(), ["bad", "good"]);
    m.runtime_mut().tick(1);
    let l = log(&mut m);
    assert!(l[0].starts_with("bad: ERROR timer: TypeError") && l[0].contains("null"), "{l:?}");
    m.runtime_mut().trigger_event("ping", vec![ScriptValue::Int(1)]);
    let l = log(&mut m);
    assert!(l[0].starts_with("bad: ERROR event ping: Error: boom") && l[0].contains("bad/a.js"), "{l:?}");
    assert_eq!(l[1..], ["bad: second handler still runs", "good: good got 1"]);
    m.runtime_mut().run_command(0, "probe", &[], "probe").unwrap();
    let l = log(&mut m);
    assert_eq!(l.len(), 3, "{l:?}");
    assert_eq!(l[0], "good: fails export bad.fails failed: TypeError: bad input");
    assert_eq!(l[1], "good: promise 1");
    assert_eq!(l[2], "good: missing No such export missing in resource bad");
}

#[test]
fn runaway_javascript_is_stopped_by_the_time_budget() {
    let looping = r#"
        console.log('loading');
        setTick(() => { while (true) {} });
        setTimeout(() => { for (;;) { try { while (true) {} } catch (e) { console.log('caught', e); } } }, 0);
        on('spin', () => { while (true) {} });
        exports('spin', () => { while (true) {} });
        setTimeout(() => { /x*x*x*x*x*x*y/.test('x'.repeat(40)); }, 0);
    "#;
    let start_loop = "while (true) {}";
    let other = r#"
        on('spin', () => console.log('other handler ran'));
        RegisterCommand('callspin', () => {
            try { exports.looping.spin(); } catch (e) { console.log('export call failed', e.message.includes('time budget')); }
        }, false);
    "#;
    let lua_caller = r#"
        RegisterCommand('luaspin', function()
            local ok, err = pcall(function() return exports.looping:spin() end)
            print('lua export call failed', not ok, tostring(err):find('time budget') ~= nil)
        end, false)
    "#;
    let dir = folder(&[
        ("looping", "", &[("main.js", looping)]),
        ("startloop", "", &[("main.js", start_loop)]),
        ("other", "", &[("main.js", other)]),
        ("luacaller", "", &[("main.lua", lua_caller)]),
    ]);
    let mut m = manager(&dir, fast());
    for r in ["looping", "startloop", "other", "luacaller"] {
        ensure(&mut m, r);
    }
    let l = log(&mut m);
    assert_eq!(l[0], "looping: loading");
    assert!(l[1].starts_with("startloop: ERROR main.js: ") && l[1].contains("time budget"), "{l:?}");
    let t = Instant::now();
    m.runtime_mut().tick(1);
    assert!(t.elapsed() < Duration::from_secs(2), "three runaway timers took {:?}", t.elapsed());
    let l = log(&mut m);
    assert_eq!(l.len(), 3, "{l:?}");
    assert!(l.iter().all(|x| x.starts_with("looping: ERROR timer: ") && x.contains("time budget")), "{l:?}");
    // The tick runs again on later frames, and is stopped each time.
    m.runtime_mut().tick(2);
    assert_eq!(log(&mut m).len(), 1);
    m.runtime_mut().trigger_event("spin", vec![]);
    let l = log(&mut m);
    assert!(l[0].starts_with("looping: ERROR event spin") && l[0].contains("time budget"), "{l:?}");
    assert_eq!(l[1], "other: other handler ran");
    m.runtime_mut().run_command(0, "callspin", &[], "callspin").unwrap();
    assert_eq!(log(&mut m), ["other: export call failed true"]);
    m.runtime_mut().run_command(0, "luaspin", &[], "luaspin").unwrap();
    assert_eq!(log(&mut m), ["luacaller: lua export call failed\ttrue\ttrue"]);
    assert!(m.runtime().stats("looping").unwrap().overruns >= 6);
    // Still usable afterwards.
    m.runtime_mut().trigger_event("spin", vec![]);
    assert_eq!(log(&mut m).len(), 2);
}

#[test]
fn restart_releases_everything_the_old_copy_made() {
    let code = r#"
        on('ping', () => console.log('ping', globalThis.counter));
        RegisterCommand('hello', () => console.log('hello'), true);
        exports('value', () => 1);
        AddStateBagChangeHandler('mode', 'global', () => {});
        globalThis.counter = (globalThis.counter || 0) + 1;
        setInterval(() => {}, 1000);
        setTimeout(() => console.log('timeout of copy', globalThis.counter), 5000);
        globalThis.big = 'x'.repeat(1024 * 1024);
        on('onResourceStop', (name) => console.log('stopping', name));
        SetResourceKvpInt('starts', GetResourceKvpInt('starts') + 1);
    "#;
    let dir = folder(&[("svc", "", &[("main.js", code)])]);
    let mut m = manager(&dir, Limits::default());
    m.runtime_mut().set_kvp_dir(Some(dir.join("kvp")));
    ensure(&mut m, "svc");
    let before = m.runtime().stats("svc").unwrap();
    assert_eq!((before.handlers, before.commands, before.exports, before.state_handlers, before.threads), (2, 1, 1, 1, 2));
    assert!(before.memory > 1024 * 1024);
    for _ in 0..5 {
        ensure(&mut m, "svc"); // a restart
    }
    let after = m.runtime().stats("svc").unwrap();
    assert_eq!((after.handlers, after.commands, after.exports, after.state_handlers, after.threads), (2, 1, 1, 1, 2));
    assert!(after.memory < before.memory * 2, "old contexts were freed: {} vs {}", after.memory, before.memory);
    assert_eq!(log(&mut m), vec!["svc: stopping svc"; 5]);
    // A fresh context each time: globals started over; KVP kept.
    m.runtime_mut().trigger_event("ping", vec![]);
    assert_eq!(log(&mut m), ["svc: ping 1"]);
    m.runtime_mut().tick(10_000);
    assert_eq!(log(&mut m), ["svc: timeout of copy 1"]);
    m.run_line("stop svc").unwrap();
    assert_eq!(log(&mut m), ["svc: stopping svc"]);
    assert!(m.runtime().stats("svc").is_none());
    assert_eq!(m.runtime().command("hello"), None);
    m.runtime_mut().tick(20_000);
    m.runtime_mut().trigger_event("ping", vec![]);
    assert!(log(&mut m).is_empty());
    // KVP outlived six starts.
    let reader = r#"console.log('starts', GetResourceKvpInt('starts'))"#;
    std::fs::write(dir.join("svc").join("main.js"), reader).unwrap();
    ensure(&mut m, "svc");
    assert_eq!(log(&mut m), ["svc: starts 6"]);
}

#[test]
fn memory_limit_is_per_resource() {
    let hog = r#"
        on('later', () => console.log('still works', 1 + 1));
        (() => {
            const t = [];
            for (let i = 0; i < 1e7; i++) t.push('y'.repeat(64) + i);
        })();
    "#;
    let fine = "const s = 'z'.repeat(1024 * 1024); console.log('fine', s.length);";
    let dir = folder(&[("hog", "", &[("main.js", hog)]), ("fine", "", &[("main.js", fine)])]);
    let mut m = manager(&dir, Limits { memory: 8 * 1024 * 1024, ..Limits::default() });
    ensure(&mut m, "hog");
    ensure(&mut m, "fine");
    let l = log(&mut m);
    assert!(l[0].starts_with("hog: ERROR main.js: out of memory"), "{l:?}");
    assert_eq!(l[1..], ["fine: fine 1048576"]);
    // The file's values are garbage now; the resource keeps working.
    m.runtime_mut().trigger_event("later", vec![]);
    assert_eq!(log(&mut m), ["hog: still works 2"]);
    assert!(m.runtime().stats("hog").unwrap().memory < 16 * 1024 * 1024);
}

#[test]
fn the_sandbox_has_no_modules_files_or_processes() {
    let probe = r#"
        console.log(typeof require, typeof process, typeof std, typeof os, typeof Deno, typeof fetch, typeof XMLHttpRequest);
        console.log(typeof eval('1 + 1'), JSON.stringify({ a: [1, 'b'] }), typeof Promise, typeof Proxy);
        import('fs').then(() => console.log('imported!'), (e) => console.log('import refused'));
    "#;
    let dir = folder(&[("probe", "", &[("main.js", probe)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "probe");
    assert_eq!(
        log(&mut m),
        [
            "probe: undefined undefined undefined undefined undefined undefined undefined",
            "probe: number {\"a\":[1,\"b\"]} function function",
            "probe: import refused",
        ]
    );
}

#[test]
fn natives_and_client_events_come_from_the_lua_layer() {
    let code = r#"
        console.log('players', JSON.stringify(getPlayers()), GetPlayerName(3), GetPlayerName('3'));
        RegisterCommand('send', (src) => {
            emitNet('hud:show', -1, { text: 'hi', n: [1, 2] });
            TriggerClientEvent('hud:one', 3, 1.5);
            const id = TriggerLatentClientEvent('hud:big', 3, 9000, 'x'.repeat(50000));
            const p = SixM.GetLatentEventProgress(id);
            if (p.sent !== 0 || p.total !== 50004 || !SixM.CancelLatentEvent(id) || SixM.GetLatentEventProgress(id)) throw new Error('latent');
            try { emitNet('bad', 3, new Map(), Promise.resolve()); } catch (e) { console.log('refused', e.message.includes("can't be passed")); }
            const veh = CreateVehicle(GetHashKey('adder'), 1.0, 2.0, 3.0, 90.0, true, false);
            console.log('vehicle', veh > 0, JSON.stringify(GetEntityCoords(veh)));
            console.log('kvp', SetResourceKvp('k', 'v'), GetResourceKvpString('k'), GetResourceKvpString('none'));
            Player(3).state.ready = true;
            console.log('ready', Player(3).state.ready);
        }, false);
    "#;
    let dir = folder(&[("hud", "", &[("main.js", code)])]);
    let mut m = manager(&dir, Limits::default());
    m.runtime_mut().set_kvp_dir(Some(dir.join("kvp")));
    m.runtime_mut().player_joined(3, "Kim");
    ensure(&mut m, "hud");
    m.runtime_mut().run_command(0, "send", &[], "send").unwrap();
    let ev = m.runtime_mut().take_client_events();
    assert_eq!(ev.len(), 3, "{ev:?}");
    assert_eq!(ev[2].latent, Some(sixm_lua::Latent { id: 1, bps: 9000 }));
    assert_eq!(m.runtime_mut().take_latent_cancels(), [1]);
    assert_eq!((ev[0].target, ev[0].name.as_str()), (sixm_lua::ClientEventTarget::All, "hud:show"));
    assert_eq!((ev[1].target, ev[1].name.as_str()), (sixm_lua::ClientEventTarget::Player(3), "hud:one"));
    // The vehicle exists once the host applied the world change (like Lua's DoesEntityExist after the pump).
    let l = log(&mut m);
    assert_eq!(l[0], "hud: players [\"3\"] Kim Kim");
    assert_eq!(l[1], "hud: refused true");
    assert!(l[2].starts_with("hud: vehicle true [1,2,3]"), "{l:?}");
    assert_eq!(l[3..], ["hud: kvp undefined v null", "hud: ready true"]);
}

/// Natives JavaScript reaches that the TypeScript typings don't declare (callback forms JS replaces are skipped).
fn undeclared(natives: &[String], typings: &str) -> Vec<String> {
    const SKIP: [&str; 3] = ["Citizen", "CreateThread", "SetTimeout"];
    natives
        .iter()
        .filter(|p| !SKIP.contains(&p.split('.').next().unwrap()))
        .filter(|p| {
            let name = p.rsplit('.').next().unwrap();
            !typings.contains(&format!("function {name}("))
        })
        .cloned()
        .collect()
}

/// A second declaration of a native elsewhere in the file is an overload that accepts what the first one refuses. (`on`,
/// `AddEventHandler` and their like do have overloads per event.)
#[test]
fn the_typescript_typings_declare_each_function_in_one_place() {
    for (side, types) in [("server", include_str!("../../sixm-js/types/server.d.ts")), ("client", include_str!("../../sixm-js/types/client.d.ts"))] {
        let lines = include_str!("../../sixm-js/types/shared.d.ts").lines().chain(types.lines());
        let names: Vec<&str> = lines
            .filter_map(|l| l.strip_prefix("declare function ")?.split(['(', '<']).next())
            .filter(|n| n.starts_with(char::is_uppercase) && *n != "AddEventHandler")
            .collect();
        for (i, n) in names.iter().enumerate() {
            let last = names[..i].iter().rposition(|m| m == n);
            assert!(last.is_none_or(|l| l + 1 == i), "{n} is declared twice for {side} scripts");
        }
    }
}

/// `Vector3` in the typings: an array that also has `x`, `y` and `z`.
#[test]
fn coordinates_are_arrays_with_names() {
    assert!(include_str!("../../sixm-js/types/shared.d.ts").contains("type Vector3 = [number, number, number] & { x: number; y: number; z: number };"));
    let dir = folder(&[("v", "", &[("main.js", "const p = GetEntityCoords(CreateVehicle(1, 10, 20, 30, 0, true, true)); const [x, y, z] = p; console.log([x, y, z, p.x, p.y, p.z, p.length, Array.isArray(p)].join(' '));")])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "v");
    let log = m.runtime_mut().take_log();
    assert!(log.iter().any(|l| l.text.contains("10 20 30 10 20 30 3 true")), "{log:?}");
}

#[test]
fn the_typescript_typings_declare_every_server_native() {
    let dir = folder(&[("d", "", &[("main.js", "")])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "d");
    let natives = m.runtime_mut().engine().host().natives("d");
    assert!(natives.len() > 40, "{natives:?}");
    let types = concat!(include_str!("../../sixm-js/types/shared.d.ts"), include_str!("../../sixm-js/types/server.d.ts"));
    let missing = undeclared(&natives, types);
    assert!(missing.is_empty(), "add these to crates/sixm-js/types/server.d.ts (or shared.d.ts): {missing:?}");
}

#[test]
fn the_lua_typings_match_the_server_natives() {
    let dir = folder(&[("d", "", &[("main.lua", "")])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "d");
    let mut natives = m.runtime_mut().engine().host().natives("d");
    // Lua's own: not forwarded to other languages.
    natives.extend(sixm_lua_core::LUA_ONLY.iter().filter(|n| !n.contains("Server")).map(|n| n.to_string()));
    let types = concat!(include_str!("../../sixm-lua-core/types/shared.lua"), include_str!("../../sixm-lua-core/types/server.lua"));
    assert_eq!(sixm_natives::lua::gaps(&natives, types), (vec![], vec![]), "(untyped, typed but missing): see crates/sixm-natives/src/lua.rs");
}

#[test]
fn checked_in_race_scores_in_quickjs() {
    // Discover only the shipped race, even if other resources are installed.
    let manifest = include_str!("../../../resources/race/fxmanifest.lua");
    let server = include_str!("../../../resources/race/server.js");
    let root = folder(&[("race", "", &[("server.js", server)])]);
    std::fs::write(root.join("race/fxmanifest.lua"), manifest).unwrap();
    let mut m = manager(&root, Limits::default());
    let race = m.discovery().get("race").unwrap();
    assert_eq!(race.server_scripts, ["server.js"]);
    assert!(race.client_scripts.is_empty() && race.shared_scripts.is_empty());
    ensure(&mut m, "race");
    assert_eq!(log(&mut m), Vec::<String>::new());
    assert!(m.runtime_mut().engine().net_events().is_empty());
    let stats = m.runtime().stats("race").unwrap();
    assert_eq!((stats.handlers, stats.exports), (0, 0));

    // A second script in a fresh copy can call the private factory without
    // adding a command, export or event to the shipped resource.
    let probe = r#"
        const race = createRace(2);
        console.log(race.cross(7, 2), race.cross(7, 1), race.progress(7).finished);
        console.log(race.cross(7, 2), race.progress(7).score, race.progress(7).finished);
    "#;
    let dir = folder(&[("race", "", &[("server.js", server), ("probe.js", probe)])]);
    let mut copy = manager(&dir, Limits::default());
    ensure(&mut copy, "race");
    assert_eq!(log(&mut copy), ["race: false true false", "race: true 2 true"]);
}

#[test]
fn checked_in_race_round_lifecycle_in_quickjs() {
    // Synthetic samples in the resource's own context, with no network input.
    let server = include_str!("../../../resources/race/server.js");
    let probe = r#"
        const round = createRaceRound([{ center: [0, 0, 0], radius: 1 }], 1);
        const outside = [2, 0, 0], inside = [0, 0, 0];
        const old = round.admit(7);
        console.log('admission', round.admit(8) === null, old.observe(outside), old.disconnect());

        const current = round.admit(7);
        console.log('reuse', old.observe(outside), old.disconnect(), current.observe(inside));
        current.observe(outside);
        console.log('gap', current.observe(null), current.observe(inside), current.progress().score);
        current.observe(outside);
        console.log('finish', current.observe(inside), current.progress().finished);

        round.reset();
        const fresh = round.admit(7);
        console.log('reset', current.progress() === null, current.observe(outside), fresh.observe(inside), fresh.progress().score);
    "#;
    let dir = folder(&[("race", "", &[("server.js", server), ("probe.js", probe)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "race");
    assert!(m.runtime_mut().engine().net_events().is_empty());
    assert_eq!(
        log(&mut m),
        [
            "race: admission true false true",
            "race: reuse false false false",
            "race: gap false false 0",
            "race: finish true true",
            "race: reset true false false 0",
        ]
    );
}

#[test]
fn race_grid_prunes_changed_ped_or_bucket_on_standings_read_in_quickjs() {
    let server = include_str!("../../../resources/race/server.js");
    let probe = r#"
        const route = [{ center: [0, 0, 0], radius: 1 }];
        const race = startBucketRound(route, 2, 4);
        on('inspectGrid', () => console.log(JSON.stringify(race.standings().map(row => row.id))));
        on('nextGrid', () => console.log(JSON.stringify(startBucketRound(route, 2, 4).standings())));
    "#;
    let dir = folder(&[("race", "", &[("server.js", server), ("probe.js", probe)])]);
    let mut m = manager(&dir, Limits::default());
    let place = |bucket| sixm_lua::PlayerInfo { bucket, ..Default::default() };
    for id in [1, 10, 3, 2] {
        m.runtime_mut().player_joined(id, "Bot");
        m.runtime_mut().world_player(id, place(if id == 1 { 0 } else { 4 }));
    }
    ensure(&mut m, "race");
    assert!(m.runtime_mut().engine().net_events().is_empty());
    let rt = m.runtime_mut();
    rt.trigger_event("inspectGrid", vec![]);
    rt.player_dropped(2, "bye");
    rt.player_joined(2, "Replacement");
    rt.world_player(2, place(4));
    rt.trigger_event("inspectGrid", vec![]);
    rt.world_player(3, place(0));
    rt.trigger_event("inspectGrid", vec![]);
    rt.world_player(3, place(4));
    rt.trigger_event("inspectGrid", vec![]);
    rt.trigger_event("nextGrid", vec![]);
    assert_eq!(log(&mut m), [
        "race: [2,3]", "race: [3]", "race: []", "race: []",
        r#"race: [{"id":2,"score":0,"finished":false},{"id":3,"score":0,"finished":false}]"#,
    ]);
}

#[test]
fn position_observation_keeps_origin_and_opaque_epoch_in_quickjs() {
    let probe = r#"
        on('inspect', () => {
            const o = GetPlayerPositionObservation(3);
            console.log(o == null ? 'unknown' : [o.bucket, o.epoch,
                o.position == null ? 'missing' : Array.from(o.position).join(','), o.ageUs ?? 'missing', o.receiptSeq ?? 'missing', o.receivedAtUs ?? 'missing'].join('|'));
        });
    "#;
    let dir = folder(&[("probe", "", &[("probe.js", probe)])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "probe");
    let rt = m.runtime_mut();
    rt.trigger_event("inspect", vec![]);
    rt.player_joined(3, "Bot");
    let epoch = u64::MAX - 1;
    rt.world_player(3, sixm_lua::PlayerInfo { bucket: 2, observation: Some((epoch, None)), ..Default::default() });
    rt.trigger_event("inspect", vec![]);
    rt.world_player(3, sixm_lua::PlayerInfo {
        bucket: 2, observation: Some((epoch, Some(([0.0; 3], 50_000, 7, 120_000)))), ..Default::default()
    });
    rt.trigger_event("inspect", vec![]);
    assert_eq!(log(&mut m), ["probe: unknown".to_owned(),
        format!("probe: 2|{epoch}|missing|missing|missing|missing"), format!("probe: 2|{epoch}|0,0,0|50000|7|120000")]);
}

#[test]
fn observed_race_consumes_server_receipt_snapshot_in_quickjs() {
    let script = include_str!("../../../resources/race/server.js");
    let probe = r#"
        const round = startObservedBucketRound([{ center: [0, 0, 0], radius: 1 }], 1, 4);
        on('pollRace', () => {
            round.tick();
            console.log(JSON.stringify(round.standings()));
        });
    "#;
    let dir = folder(&[("race", "", &[("server.js", script), ("probe.js", probe)])]);
    let mut m = manager(&dir, Limits::default());
    m.runtime_mut().player_joined(1, "Bot");
    let info = |epoch, sample| sixm_lua::PlayerInfo {
        bucket: 4, observation: Some((epoch, sample)), ..Default::default()
    };
    m.runtime_mut().world_player(1, info(7, None));
    ensure(&mut m, "race");
    let rt = m.runtime_mut();
    rt.trigger_event("pollRace", vec![]);
    rt.world_player(1, info(7, Some(([3.0, 0.0, 0.0], 0, 1, 900_000))));
    rt.trigger_event("pollRace", vec![]);
    rt.world_player(1, info(7, Some(([0.0; 3], 0, 4, 930_000))));
    rt.trigger_event("pollRace", vec![]);
    rt.world_player(1, info(7, Some(([3.0, 0.0, 0.0], 0, 5, 950_000))));
    rt.trigger_event("pollRace", vec![]);
    rt.world_player(1, info(7, Some(([0.0; 3], 0, 6, 970_000))));
    rt.trigger_event("pollRace", vec![]);
    rt.world_player(1, info(8, None));
    rt.trigger_event("pollRace", vec![]);
    assert!(rt.engine().net_events().is_empty());
    assert_eq!(log(&mut m), [
        r#"race: [{"id":1,"score":0,"finished":false}]"#,
        r#"race: [{"id":1,"score":0,"finished":false}]"#,
        r#"race: [{"id":1,"score":0,"finished":false}]"#,
        r#"race: [{"id":1,"score":0,"finished":false}]"#,
        r#"race: [{"id":1,"score":1,"finished":true}]"#,
        "race: []",
    ]);
}

#[test]
fn active_manifest_metadata_is_ordered_and_activation_scoped_in_lua_and_js() {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sixm-active-meta-{}-{id}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => break dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create fixture: {e}"),
        }
    };
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let _guard = Cleanup(dir.clone());
    let write = |name: &str, file: &str, body: &str| {
        let path = dir.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join(file), body).unwrap();
    };
    let manifest = |scripts: &str, values: &str| format!("fx_version 'cerulean'\ngame 'gta6'\n{scripts}\n{values}\n");
    write("observer", "fxmanifest.lua", &manifest("server_scripts {'probe.lua','probe.js'}", ""));
    write("observer", "probe.lua", r#"
        AddEventHandler('probeMetadata', function()
            assert(GetNumResourceMetadata('target','tag') == 2)
            assert(GetResourceMetadata('target','tag',1) == 'second')
            assert(GetResourceMetadata('target','data_extra',0) == '{"value":42}')
            assert(GetNumResourceMetadata('pending','tag') == 0)
            assert(GetNumResourceMetadata('target','missing') == 0)
            assert(GetResourceMetadata('target','tag',-1) == nil)
            assert(GetResourceMetadata('target','tag',0.5) == nil)
            assert(GetResourceMetadata('target','tag','0') == nil)
            assert(GetResourceMetadata('target','tag',99999999) == nil)
            assert(GetResourceByFindIndex(-1) == nil and GetResourceByFindIndex(GetNumResources()) == nil)
            local seen = {}
            for i = 0, GetNumResources() - 1 do seen[GetResourceByFindIndex(i)] = GetResourceState(GetResourceByFindIndex(i)) end
            assert(seen.observer == 'started' and seen.target == 'started')
            print('lua:' .. GetResourceMetadata('target','tag',0))
        end)
        AddEventHandler('onResourceStart', function(name)
            if name == 'target' then print('started:' .. GetNumResourceMetadata(name,'tag')) end
        end)
        AddEventHandler('onResourceStop', function(name)
            if name == 'target' then print('stopping:' .. GetNumResourceMetadata(name,'tag')) end
        end)
    "#);
    write("observer", "probe.js", r#"
        on('probeMetadata', () => {
            if (GetNumResourceMetadata('target', 'tag') !== 2 ||
                GetResourceMetadata('target', 'tag', 1) !== 'second' ||
                GetResourceMetadata('target', 'data_extra', 0) !== '{"value":42}' ||
                GetResourceMetadata('target', 'tag', -1) !== null ||
                GetResourceMetadata('target', 'tag', 0.5) !== null ||
                GetResourceMetadata('target', 'tag', '0') !== null ||
                GetResourceMetadata('target', 'tag', 99) !== null ||
                GetResourceMetadata('missing', 'tag', 0) !== null) throw new Error('metadata mismatch');
            console.log('js:' + GetResourceMetadata('target', 'tag', 0));
        });
    "#);
    let target = |tag: &str| manifest("server_script 'server.lua'", &format!("tag '{tag}'\ntag 'second'\ndata 'sample' {{value=42}}"));
    write("target", "fxmanifest.lua", &target("first"));
    write("target", "server.lua", "assert(GetNumResourceMetadata('target','tag') == 0)");
    write("pending", "fxmanifest.lua", &manifest("", "tag 'not active'"));
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "observer");
    ensure(&mut m, "target");
    assert_eq!(log(&mut m), ["observer: started:2"]);
    let probe = |m: &mut Manager<LuaRuntime>, expected: &str| {
        m.runtime_mut().trigger_event("probeMetadata", vec![]);
        let mut actual = log(m);
        actual.sort();
        assert_eq!(actual, [format!("observer: js:{expected}"), format!("observer: lua:{expected}")]);
    };
    probe(&mut m, "first");
    write("target", "fxmanifest.lua", "game 'gta6'");
    let _ = m.run_line("refresh").unwrap().unwrap();
    let _ = m.run_line("restart target").unwrap().unwrap();
    assert!(log(&mut m).is_empty(), "invalid manifest must not stop the active script");
    probe(&mut m, "first");
    write("target", "fxmanifest.lua", &target("updated"));
    let _ = m.run_line("refresh").unwrap().unwrap();
    probe(&mut m, "first");
    let _ = m.run_line("restart target").unwrap().unwrap();
    assert_eq!(log(&mut m), ["observer: stopping:0", "observer: started:2"]);
    probe(&mut m, "updated");
}

#[test]
fn restart_checks_lua_and_stages_direct_javascript_before_stopping() {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("sixm-mixed-preflight-{}-{id}", std::process::id()));
        match std::fs::create_dir(&p) {
            Ok(()) => break p,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create fixture: {e}"),
        }
    };
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let _cleanup = Cleanup(dir.clone());
    let write = |resource: &str, file: &str, text: &str| {
        let p = dir.join(resource);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join(file), text).unwrap();
    };
    let lua_v1 = r#"
        print('lua-start-v1')
        AddEventHandler('onResourceStop', function(name)
            if name == 'mixed' then
                local next_source = [[
                    print('lua-start-v3')
                    local calls = 0
                    RegisterCommand('mixed_lua_probe', function() calls = calls + 1; print('lua-v3:' .. calls) end, true)
                ]]
                assert(SaveResourceFile(name, 'run.lua', next_source, #next_source))
                local next_js = [[
                    console.log('js-start-v3')
                    let calls = 0
                    RegisterCommand('mixed_js_probe', () => console.log('js-v3:' + ++calls), true)
                ]]
                assert(SaveResourceFile(name, 'run.js', next_js, #next_js))
                assert(SaveResourceFile(name, 'shared.js', "console.log('shared-js-v3')", -1))
            end
        end)
        local calls = 0
        RegisterCommand('mixed_lua_probe', function() calls = calls + 1; print('lua-v1:' .. calls) end, true)
    "#;
    write("mixed", "fxmanifest.lua",
        "fx_version 'cerulean'\ngame 'gta6'\nshared_scripts { 'run.lua', 'shared.js' }\nserver_script 'run.js'");
    write("mixed", "run.lua", lua_v1);
    let js_v1 = r#"
        console.log('js-start-v1')
        let calls = 0
        RegisterCommand('mixed_js_probe', () => console.log('js-v1:' + ++calls), true)
    "#;
    write("mixed", "shared.js", "console.log('shared-js-v1')");
    write("mixed", "run.js", js_v1);
    let plain_js = "var eval = 1; RegisterCommand('plain_js_probe', () => console.log('global:' + eval), true)";
    write("plain", "fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'run.js'");
    write("plain", "run.js", plain_js);
    let mut m = manager(&dir, Limits { memory: 2 * 1024 * 1024, ..Limits::default() });
    ensure(&mut m, "mixed");
    ensure(&mut m, "plain");
    assert_eq!(log(&mut m), ["mixed: lua-start-v1", "mixed: shared-js-v1", "mixed: js-start-v1"]);
    let probe = |m: &mut Manager<LuaRuntime>, index, version| {
        for command in ["mixed_lua_probe", "mixed_js_probe"] {
            m.runtime_mut().run_command(0, command, &[], command).unwrap();
        }
        assert_eq!(log(m), [format!("mixed: lua-v{version}:{index}"), format!("mixed: js-v{version}:{index}")]);
    };
    probe(&mut m, 1, 1);
    write("mixed", "run.lua", "print('must not run')\nlocal =");
    assert!(m.run_line("refresh").unwrap().unwrap().ok());
    for (command, index) in [("restart mixed", 2), ("ensure mixed", 3)] {
        let result = m.run_line(command).unwrap().unwrap();
        assert!(!result.ok());
        assert!(matches!(result.events.as_slice(),
            [sixm_resources::Event::NotRestarted { name, reason }]
            if name == "mixed" && reason.contains("Lua restart preflight, run.lua")));
        assert!(log(&mut m).is_empty());
        probe(&mut m, index, 1);
    }
    write("mixed", "run.lua", &lua_v1.replace("v1", "v2"));
    write("mixed", "run.js", &js_v1.replace("v1", "v2"));
    write("mixed", "shared.js", "console.log('shared-js-v2')");
    assert!(m.run_line("refresh").unwrap().unwrap().ok());
    assert_eq!(m.preview_restart("mixed").unwrap(), (true, true, vec!["mixed".to_owned()]));
    assert_eq!(m.preview_restart("plain").unwrap(), (false, true, vec!["plain".to_owned()]));
    assert!(log(&mut m).is_empty(), "preview did not execute either language");

    // An ordinary host edit after discovery removes a selected file. Reading it
    // must fail before stop, not silently accept the stale discovery result.
    let selected = dir.join("mixed/run.js");
    let moved = dir.join("mixed/run.js.saved");
    std::fs::rename(&selected, &moved).unwrap();
    let failed = m.run_line("restart mixed").unwrap().unwrap();
    assert!(matches!(failed.events.as_slice(), [sixm_resources::Event::NotRestarted { name, reason }]
        if name == "mixed" && reason.contains("JavaScript restart staging, run.js: missing script")));
    assert!(log(&mut m).is_empty());
    probe(&mut m, 4, 1);
    std::fs::rename(&moved, &selected).unwrap();

    // Each file fits on its own; together the same preparation would exceed the
    // single 1 MiB budget. Neither candidate file should be executed.
    let mut padded = String::from("// ");
    padded.push_str(&"x".repeat(600 * 1024));
    write("mixed", "shared.js", &padded);
    write("mixed", "run.js", &padded);
    let failed = m.run_line("ensure mixed").unwrap().unwrap();
    assert!(matches!(failed.events.as_slice(), [sixm_resources::Event::NotRestarted { name, reason }]
        if name == "mixed" && reason.contains("JavaScript restart staging, run.js")
            && reason.contains("at most")));
    assert!(log(&mut m).is_empty());
    probe(&mut m, 5, 1);
    write("mixed", "shared.js", "console.log('shared-js-v2')");
    write("mixed", "run.js", &js_v1.replace("v1", "v2"));

    assert!(m.run_line("restart mixed").unwrap().unwrap().ok());
    assert_eq!(log(&mut m), ["mixed: lua-start-v2", "mixed: shared-js-v2", "mixed: js-start-v2"]);
    probe(&mut m, 1, 2);
    // The normal stop callback saved v3 to this resource after preparation. Its
    // once-only v2 start used the ordered staged Lua, shared JS, and server JS.
    assert!(std::fs::read_to_string(dir.join("mixed/run.lua")).unwrap().contains("lua-start-v3"));
    assert!(std::fs::read_to_string(dir.join("mixed/shared.js")).unwrap().contains("shared-js-v3"));
    assert!(std::fs::read_to_string(&selected).unwrap().contains("js-start-v3"));
    assert!(m.run_line("restart mixed").unwrap().unwrap().ok());
    assert_eq!(log(&mut m), ["mixed: lua-start-v3", "mixed: shared-js-v3", "mixed: js-start-v3"]);
    probe(&mut m, 1, 3);

    m.runtime_mut().run_command(0, "plain_js_probe", &[], "plain_js_probe").unwrap();
    assert_eq!(log(&mut m), ["plain: global:1"]);
    write("plain", "run.js", &plain_js.replace("eval = 1", "eval = 2"));
    assert!(m.run_line("refresh").unwrap().unwrap().ok());
    assert!(m.run_line("ensure plain").unwrap().unwrap().ok());
    m.runtime_mut().run_command(0, "plain_js_probe", &[], "plain_js_probe").unwrap();
    assert_eq!(log(&mut m), ["plain: global:2"]);
}

const PROFILED_LUA: &str = r#"
CreateThread(function()
    while true do
        Wait(0)
        ProfilerEnterScope('outer') ProfilerEnterScope('inner')
        ProfilerExitScope()
        Wait(0) -- ends `outer`
    end
end)
exports('slow', function() for i = 1, 100000 do end return ProfilerIsRecording() end)
AddEventHandler('both', function() end)
RegisterCommand('go', function() end)
"#;
const PROFILED_JS: &str = r#"
setTick(() => { ProfilerEnterScope('js part'); exports.pl.slow(); ProfilerExitScope(); ProfilerExitScope(); });
on('both', () => {});
"#;

/// SixM: `profiler`, over Lua and JavaScript.
#[test]
fn the_profiler_records_lua_and_javascript() {
    let dir = folder(&[("pl", "", &[("main.lua", PROFILED_LUA)]), ("pj", "", &[("main.js", PROFILED_JS)])]);
    let mut m = manager(&dir, fast());
    ensure(&mut m, "pl");
    ensure(&mut m, "pj");
    let args = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
    let out = dir.join("profiles");
    m.runtime_mut().tick(1000);
    m.runtime_mut().profiler(&args("record 4"), &out).unwrap();
    for t in 1001..1005 {
        m.runtime_mut().tick(t);
        m.runtime_mut().trigger_event("both", vec![]);
    }
    m.runtime_mut().run_command(0, "go", &["secret".into()], "go secret").unwrap();
    m.runtime_mut().tick(1006);
    assert_eq!(log(&mut m).len(), 1);
    let view = m.runtime_mut().profiler(&args("view"), &out).unwrap();
    for (what, calls) in [
        ("[pl] thread main.lua:2", 4), ("[pl] outer", 2), ("[pl] inner", 2), ("[pl] export pl.slow", 4), ("[pl] event both", 4),
        ("[pl] command /go", 1), ("[pj] timers", 4), ("[pj] js part", 4), ("[pj] event both", 4),
    ] {
        let row = view.iter().find(|l| l.ends_with(what)).unwrap_or_else(|| panic!("{what}: {view:#?}"));
        assert_eq!(row.split_whitespace().nth(3), Some(calls.to_string().as_str()), "{row}");
    }
    m.runtime_mut().profiler(&args("save lag"), &out).unwrap();
    let text = std::fs::read_to_string(out.join("lag.json")).unwrap();
    assert!(text.contains("js part") && !text.contains("secret"));
    for bad in ["save ../lag", "save /tmp/lag", "save con"] {
        assert!(m.runtime_mut().profiler(&args(bad), &out).is_err(), "{bad}");
    }
}

/// What recording costs: run with `--release -- --ignored --nocapture profiler_cost`.
#[test]
#[ignore = "a measurement"]
fn profiler_cost() {
    let dir = folder(&[("a", "", &[("main.lua", "AddEventHandler('e', function() end)")])]);
    let mut m = manager(&dir, Limits::default());
    ensure(&mut m, "a");
    let mut time = |on: bool| {
        if on {
            m.runtime_mut().profiler(&["record".into(), "300s".into()], &dir).unwrap();
        }
        let t = Instant::now();
        for _ in 0..100_000 {
            m.runtime_mut().trigger_event("e", vec![]);
        }
        let ns = t.elapsed().as_nanos() / 100_000;
        if on {
            m.runtime_mut().profiler(&["stop".into()], &dir).unwrap();
            println!("{}", m.runtime_mut().profiler(&["view".into()], &dir).unwrap().last().unwrap());
        }
        ns
    };
    time(false);
    let (off, on) = (time(false), time(true));
    println!("one event handler: {off} ns, while recording {on} ns");
}
