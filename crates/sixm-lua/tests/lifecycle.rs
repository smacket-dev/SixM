//! What a failed start or restart leaves: the copy that ran before, started again from the scripts it was started
//! with, and nothing of the one that failed. And resources that answer to another's name (`provide`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::{Event, Manager, Outcome, Runtime};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Dir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("sixm-lifecycle-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    /// Writes a resource: extra manifest lines, then its files; every script runs on the server, in order.
    fn put(&self, name: &str, extra: &str, files: &[(&str, &str)]) -> &Self {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let list: Vec<String> = files.iter().filter(|(f, _)| !f.ends_with(".txt")).map(|(f, _)| format!("'{f}'")).collect();
        let manifest = format!("fx_version 'cerulean'\ngame 'gta6'\n{extra}\nserver_scripts {{ {} }}\n", list.join(", "));
        std::fs::write(dir.join("fxmanifest.lua"), manifest).unwrap();
        for (f, text) in files {
            std::fs::write(dir.join(f), text).unwrap();
        }
        self
    }

    fn manager(&self) -> Manager<LuaRuntime> {
        Manager::new(&self.0, LuaRuntime::new(&self.0, Limits::default()))
    }
}

fn run(m: &mut Manager<LuaRuntime>, line: &str) -> Outcome {
    m.run_line(line).unwrap().unwrap()
}

fn ok(m: &mut Manager<LuaRuntime>, line: &str) {
    let o = run(m, line);
    assert!(o.ok(), "{line}: {:?}", o.events);
}

fn log(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    m.runtime_mut().take_log().iter().map(ToString::to_string).collect()
}

fn command(m: &mut Manager<LuaRuntime>, name: &str) {
    m.runtime_mut().run_command(0, name, &[], name).unwrap();
}

/// Passes every check before the restart, then fails to start: it loads a script file only after its own Lua ran out
/// of the way, a C# assembly for which there is no .NET host here.
fn no_dotnet_host() {
    std::env::set_var("SIXM_DOTNET_HOST", std::env::temp_dir().join("sixm-lifecycle-no-such-host").join("SixM.Host.dll"));
}

const COUNTER: &str = "
    print('lua VERSION')
    AddEventHandler('who', function() print('lua VERSION heard') end)
    exports('version', function() return 'VERSION' end)
    RegisterCommand('lua_who', function() print('lua VERSION', LoadResourceFile(GetCurrentResourceName(), 'note.txt')) end, true)
    CreateThread(function() while true do Wait(0) ticks = (ticks or 0) + 1 end end)";
const COUNTER_JS: &str = "console.log('js VERSION'); on('who', () => console.log('js VERSION heard'));";

fn copy<'a>(version: &str, lua: &'a mut String, js: &'a mut String) -> [(&'a str, &'a str); 3] {
    *lua = COUNTER.replace("VERSION", version);
    *js = COUNTER_JS.replace("VERSION", version);
    [("main.lua", lua), ("main.js", js), ("note.txt", "note")]
}

#[test]
fn a_restart_that_fails_brings_back_the_scripts_that_ran() {
    no_dotnet_host();
    let d = Dir::new();
    let (mut lua, mut js) = Default::default();
    d.put("app", "version '1'", &copy("v1", &mut lua, &mut js));
    d.put("user", "version '1'\ndependency 'app'", &[("main.lua", "print('user v1', exports.app:version())")]);
    let mut m = d.manager();
    ok(&mut m, "start user");
    assert_eq!(log(&mut m), ["[app] lua v1", "[app] js v1", "[user] user v1\tv1"]);
    let before = m.runtime().stats("app").unwrap();
    let copies = (m.copy_id("app"), m.copy_id("user"));

    // The new copy's assembly can't load, which shows only once the old one has stopped.
    let (mut lua, mut js) = Default::default();
    let mut files = copy("v2", &mut lua, &mut js).to_vec();
    files.push(("new.net.dll", "no host for it"));
    d.put("app", "version '2'", &files);
    d.put("user", "version '2'\ndependency 'app'", &[("main.lua", "print('user v2', exports.app:version())")]);
    ok(&mut m, "refresh");
    for _ in 0..3 {
        let o = run(&mut m, "restart app");
        assert!(o.events.iter().any(|e| matches!(e, Event::KeptPrevious { name, .. } if name == "app")), "{:?}", o.events);
        // v1 again, though the folder holds v2, and so is what depends on it. v2 ran nothing.
        assert_eq!(log(&mut m), ["[app] lua v1", "[app] js v1", "[user] user v1\tv1"]);
        assert_eq!(m.running(), ["app", "user"]);
        assert_eq!((m.copy_id("app"), m.copy_id("user")), copies);
        let now = m.runtime().stats("app").unwrap();
        assert_eq!((now.handlers, now.exports, now.commands, now.threads), (before.handlers, before.exports, before.commands, before.threads));
    }
    command(&mut m, "lua_who");
    m.runtime_mut().trigger_event("who", vec![]);
    assert_eq!(log(&mut m), ["[app] lua v1\tnote", "[app] lua v1 heard", "[app] js v1 heard"]);

    // Once the copy is right, it starts, and so does the newer dependent.
    let (mut lua, mut js) = Default::default();
    d.put("app", "version '3'", &copy("v3", &mut lua, &mut js));
    ok(&mut m, "refresh");
    ok(&mut m, "restart app");
    assert_eq!(log(&mut m), ["[app] lua v3", "[app] js v3", "[user] user v2\tv3"]);
}

#[test]
fn a_dependent_that_fails_comes_back_on_the_new_copy() {
    no_dotnet_host();
    let d = Dir::new();
    d.put("base", "", &[("main.lua", "exports('v', function() return 1 end)")]);
    d.put("app", "dependency 'base'", &[("main.lua", "print('app 1 on', exports.base:v())")]);
    let mut m = d.manager();
    ok(&mut m, "start app");
    log(&mut m);
    d.put("base", "", &[("main.lua", "exports('v', function() return 2 end)")]);
    d.put("app", "dependency 'base'", &[("main.lua", "print('app 2')"), ("x.net.dll", "x")]);
    ok(&mut m, "refresh");
    let o = run(&mut m, "restart base");
    assert!(o.events.contains(&Event::Started("base".into())));
    assert!(o.events.iter().any(|e| matches!(e, Event::KeptPrevious { name, .. } if name == "app")), "{:?}", o.events);
    assert_eq!(log(&mut m), ["[app] app 1 on\t2"]);
}

#[test]
fn syntax_errors_in_either_language_stop_nothing_also_in_dependents() {
    let d = Dir::new();
    d.put("base", "", &[("main.js", "console.log('base');")]);
    d.put("app", "dependency 'base'", &[("main.lua", "print('app')"), ("main.js", "var eval = 1; console.log('sloppy', eval);")]);
    let mut m = d.manager();
    ok(&mut m, "start app");
    log(&mut m);
    let refused = |m: &mut Manager<LuaRuntime>, line: &str, wants: &[&str]| {
        let o = run(m, line);
        let [Event::NotRestarted { reason, .. }] = o.events.as_slice() else { panic!("{:?}", o.events) };
        for w in wants {
            assert!(reason.contains(w), "{reason}");
        }
        assert!(log(m).is_empty(), "nothing stopped or ran");
        assert_eq!(m.running(), ["base", "app"]);
    };
    d.put("app", "dependency 'base'", &[("main.lua", "print('app')"), ("main.js", "console.log('runs?');\nlet = = 2;")]);
    refused(&mut m, "restart app", &["main.js", "@app/main.js:2"]);
    refused(&mut m, "restart base", &["dependent \"app\"", "main.js"]);
    d.put("app", "dependency 'base'", &[("main.lua", "local = 2"), ("main.js", "")]);
    refused(&mut m, "ensure base", &["dependent \"app\"", "main.lua"]);
    // The text is only compiled: a script that never ends doesn't hang the check, nor does deep nesting.
    for (bad, text) in [(false, "while (true) {}".to_string()), (true, "(".repeat(200_000)), (true, "[".repeat(200_000))] {
        let at = Instant::now();
        assert_eq!(sixm_js::check_syntax(text.as_bytes(), "@a/b.js", 16 * 1024 * 1024).is_err(), bad);
        assert!(at.elapsed() < Duration::from_secs(5));
    }
    let big = format!("var a = [{}];", "1,".repeat(200_000));
    let e = sixm_js::check_syntax(big.as_bytes(), "@a/b.js", 1024 * 1024).unwrap_err();
    assert!(e.contains("out of memory"), "{e}");
}

#[test]
fn a_failed_start_leaves_nothing() {
    no_dotnet_host();
    let d = Dir::new();
    d.put("lib", "", &[("main.lua", "exports('x', function() end) RegisterCommand('lib', function() end)")]);
    d.put("app", "dependency 'lib'", &[("main.lua", "print('never') RegisterCommand('app', function() end)"), ("x.net.dll", "x")]);
    d.put("watch", "", &[("main.lua", "
        for _, e in ipairs({ 'onResourceStart', 'onResourceStop', 'onServerResourceStart' }) do AddEventHandler(e, function(n) print(e, n) end) end
        RegisterCommand('look', function() print(GetResourceState('app'), GetResourceState('lib'), LoadResourceFile('app', 'main.lua') ~= nil) end)")]);
    let mut m = d.manager();
    ok(&mut m, "start watch");
    log(&mut m);
    let o = run(&mut m, "start app");
    assert!(!o.ok());
    assert_eq!(m.running(), ["watch"]);
    assert_eq!(m.runtime().commands(), ["look"]);
    let l = log(&mut m);
    assert!(l.iter().all(|l| !l.contains("never")), "{l:?}");
    assert!(m.runtime().stats("app").is_none() && m.runtime().stats("lib").is_none());
    command(&mut m, "look");
    assert_eq!(log(&mut m), ["[watch] stopped\tstopped\tfalse"]);
}

#[test]
fn a_resource_answers_to_the_names_it_provides() {
    let d = Dir::new();
    d.put("new-db", "provides { 'old-db', 'other-db' }", &[("main.lua", "exports('query', function(x) return 'lua ' .. x end)")]);
    d.put("js-lib", "provide 'old-js'", &[("main.js", "exports('query', (x) => 'js ' + x);")]);
    let script = "print(exports['old-db']:query(1), exports['old-js']:query(2), GetResourceState('old-db'), GetResourceState('nobody'))";
    d.put("app", "dependencies { 'old-db', 'old-js' }", &[("main.lua", script), ("main.js", "console.log(exports['old-db'].query(3), exports['old-js'].query(4), GetResourceState('old-js'));")]);
    let mut m = d.manager();
    ok(&mut m, "ensure app");
    assert_eq!(m.running(), ["js-lib", "new-db", "app"]);
    assert_eq!(log(&mut m), ["[app] lua 1\tjs 2\tstarted\tmissing", "[app] lua 3 js 4 started"]);
    // `restart old-db` means the one that answers to it, and takes along what depends on it.
    ok(&mut m, "restart old-db");
    assert_eq!(log(&mut m), ["[app] lua 1\tjs 2\tstarted\tmissing", "[app] lua 3 js 4 started"]);
    ok(&mut m, "stop old-js");
    assert_eq!(m.running(), ["new-db"]);
}

#[test]
fn library_calls_that_never_return_to_lua_end_at_the_budget() {
    let d = Dir::new();
    d.put("spin", "", &[("main.lua", "
        RegisterCommand('rep', function() string.rep('', 1 << 40) print('rep done') end)
        RegisterCommand('move', function() table.move({}, 1, 1 << 50, 2) print('move done') end)")]);
    let mut m = d.manager();
    ok(&mut m, "ensure spin");
    for c in ["rep", "move"] {
        let at = Instant::now();
        command(&mut m, c);
        assert!(at.elapsed() < Duration::from_secs(5), "{c} took {:?}", at.elapsed());
        log(&mut m);
    }
}
