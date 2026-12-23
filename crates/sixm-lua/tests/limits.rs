//! Per-resource time and memory budgets (`sixm_lua_core::budget`) with real Lua and JavaScript resources: who
//! is charged, who is warned about and asked to stop, and what the operator can change while they run. The C#
//! side is in `dotnet.rs`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use sixm_lua::{LimitNotice, Limits, LuaRuntime, Overuse};
use sixm_resources::{Manager, Runtime};

/// The resources folder. One test at a time: `os.clock` counts every thread of the process.
struct Dir(PathBuf, #[allow(dead_code)] MutexGuard<'static, ()>);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// (name, script file, text).
fn start(resources: &[(&str, &str, &str)], limits: Limits) -> (Dir, Manager<LuaRuntime>) {
    static N: AtomicU32 = AtomicU32::new(0);
    static ONE: Mutex<()> = Mutex::new(());
    let path = std::env::temp_dir().join(format!("sixm-limits-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let dir = Dir(path, ONE.lock().unwrap_or_else(|e| e.into_inner()));
    let _ = std::fs::remove_dir_all(&dir.0);
    for (name, file, text) in resources {
        let r = dir.0.join(name);
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(r.join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta6'\nserver_script '{file}'\n")).unwrap();
        std::fs::write(r.join(file), text).unwrap();
    }
    let mut m = Manager::new(&dir.0, LuaRuntime::new(&dir.0, limits));
    for (name, ..) in resources {
        ensure(&mut m, name);
    }
    (dir, m)
}

fn ensure(m: &mut Manager<LuaRuntime>, name: &str) {
    let o = m.run_line(&format!("ensure {name}")).unwrap().unwrap();
    assert!(o.ok(), "{:?}", o.events);
}

fn limit(m: &mut Manager<LuaRuntime>, line: &str) -> Vec<String> {
    let words: Vec<String> = line.split(' ').map(str::to_string).collect();
    m.runtime_mut().resource_limit(&words).unwrap()
}

/// Host ticks 50 ms apart, as on the server. Returns the notices.
fn seconds(m: &mut Manager<LuaRuntime>, range: std::ops::Range<u64>) -> Vec<LimitNotice> {
    let mut out = Vec::new();
    for s in range {
        for t in 0..20 {
            m.runtime_mut().tick(s * 1000 + t * 50);
        }
        out.extend(m.runtime_mut().take_limit_notices());
    }
    out
}

fn tick_us(m: &Manager<LuaRuntime>, name: &str) -> u64 {
    m.runtime().runtime_usage(name).unwrap().tick_us
}

fn log(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    m.runtime_mut().take_log().iter().map(ToString::to_string).collect()
}

/// Runs for at least `ms`. Windows clocks move in steps of up to 16 ms, so it starts counting when one moves:
/// from the middle of a step it could end that much early.
const BURN_LUA: &str = "local function burn(ms)
    local from = os.clock() local t = from while t == from do t = os.clock() end
    while os.clock() < t + ms / 1000 do end
end\n";
const BURN_JS: &str = "function burn(ms) { const from = Date.now(); let t = from; while (t === from) t = Date.now(); while (Date.now() < t + ms) {} }\n";

#[test]
fn lua_and_javascript_that_stay_over_are_warned_about_then_stopped() {
    let lua = format!("{BURN_LUA} CreateThread(function() while true do burn(6) Wait(0) end end)");
    let js = format!("{BURN_JS} setTick(() => burn(6));");
    let (_d, mut m) = start(&[("slow_lua", "a.lua", &lua), ("slow_js", "a.js", &js), ("calm", "a.lua", "CreateThread(function() while true do Wait(0) end end)")], Limits::default());
    limit(&mut m, "* tick=3 after=10");
    let mut n = Vec::new();
    for s in 0..15 {
        n.extend(seconds(&mut m, s..s + 1));
        if n.iter().filter(|n| n.stop).count() == 2 {
            break;
        }
    }
    let got: Vec<(&str, bool)> = n.iter().map(|n| (n.resource.as_str(), n.stop)).collect();
    assert_eq!(got, [("slow_js", false), ("slow_lua", false), ("slow_js", true), ("slow_lua", true)], "{n:?}");
    assert!(n.iter().all(|n| matches!(n.what, Overuse::Time { used, .. } if used >= Duration::from_millis(5))), "{n:?}");
    let u = m.runtime().runtime_usage("slow_lua").unwrap();
    assert!(u.tick_us >= 5000 && u.tick_max_us >= u.tick_us && u.total_us >= 10 * 5000, "{u:?}");
    assert!(!m.runtime().runtime_usage("calm").unwrap().over);
    // The count ended with the stop, so starting it again is a clean slate.
    ensure(&mut m, "slow_lua");
    let u = m.runtime().runtime_usage("slow_lua").unwrap();
    assert_eq!((u.tick_us, u.over), (0, false));
}

#[test]
fn restarting_does_not_reset_the_count() {
    let lua = format!("{BURN_LUA} CreateThread(function() while true do burn(6) Wait(0) end end)");
    let (_d, mut m) = start(&[("slow", "a.lua", &lua)], Limits::default());
    limit(&mut m, "* tick=3 after=10");
    let mut n = Vec::new();
    for t in 0..800 {
        m.runtime_mut().tick(t * 50);
        n.extend(m.runtime_mut().take_limit_notices());
        if t % 18 == 17 {
            m.run_line("restart slow").unwrap(); // every 900 ms, before a second is judged
        }
    }
    assert!(n.iter().any(|n| n.stop), "{n:?}");
}

#[test]
fn a_resource_whose_exports_fill_the_tick_still_runs_its_own_threads() {
    let busy = format!("{BURN_LUA} exports('work', function() burn(30) end) CreateThread(function() while true do print('mine') Wait(0) end end)");
    let caller = "CreateThread(function() while true do exports.z:work() Wait(0) end end)";
    let (_d, mut m) = start(&[("z", "a.lua", &busy), ("a", "a.lua", caller)], Limits { tick: Duration::from_millis(20), ..Limits::default() });
    for i in 1..=4 {
        m.runtime_mut().tick(i);
    }
    assert_eq!(log(&mut m).len(), 4);
}

#[test]
fn finalizers_do_not_run() {
    let lua = "local mt = { __gc = function() print('finalizer') while true do end end, __index = { a = 1 } }
        for i = 1, 1000 do assert(setmetatable({}, mt).a == 1) end
        assert(rawget(mt, '__gc') and getmetatable(setmetatable({}, mt)) == mt and getmetatable(setmetatable({}, nil)) == nil)
        assert(not pcall(setmetatable, 1, {}))
        print('fine')";
    let (_d, mut m) = start(&[("fin", "a.lua", lua)], Limits::default());
    m.run_line("stop fin").unwrap();
    assert_eq!(log(&mut m), ["[fin] fine"]);
}

#[test]
fn cyclic_javascript_garbage_does_not_run_a_large_resource_out_of_memory() {
    let js = "const keep = []; for (let i = 0; i < 12; i++) keep.push(new Uint8Array(1 << 20));
        setTick(() => { for (let i = 0; i < 2000; i++) { const a = { b: new Uint8Array(200) }; a.self = a; } });";
    let (_d, mut m) = start(&[("big", "a.js", js)], Limits { memory: 16 << 20, ..Limits::default() });
    limit(&mut m, "* tick=1000 after=10");
    let n = seconds(&mut m, 0..15);
    assert!(n.is_empty() && log(&mut m).is_empty(), "{n:?} {:?}", m.runtime().runtime_usage("big"));
}

#[test]
fn loading_does_not_count() {
    let lua = format!("{BURN_LUA} burn(80) AddEventHandler('onResourceStart', function() burn(20) end)");
    let (_d, mut m) = start(&[("heavy", "a.lua", &lua)], Limits::default());
    limit(&mut m, "* tick=0.5 after=10");
    assert!(seconds(&mut m, 0..20).is_empty());
    assert!(m.runtime().runtime_usage("heavy").unwrap().total_us >= 90_000);
}

#[test]
fn time_is_charged_to_the_resource_whose_code_runs() {
    let worker = format!("{BURN_LUA} exports('work', function() burn(8) end) AddEventHandler('job', function() burn(8) end)");
    let caller = "CreateThread(function() while true do exports.worker:work() TriggerEvent('job') Wait(0) end end)";
    let js = "setTick(() => { emit('job'); });";
    let (_d, mut m) = start(&[("worker", "a.lua", &worker), ("caller", "a.lua", caller), ("jscaller", "a.js", js)], Limits::default());
    seconds(&mut m, 0..4);
    assert!(tick_us(&m, "worker") >= 20_000, "{}", tick_us(&m, "worker"));
    for idle in ["caller", "jscaller"] {
        assert!(tick_us(&m, idle) < 6_000, "{idle}: {}", tick_us(&m, idle));
    }
}

#[test]
fn a_full_tick_leaves_the_other_threads_for_the_next_one() {
    let lua = format!(
        "{BURN_LUA} ran = 0 for i = 1, 6 do SetTimeout(0, function() ran = ran + 1 print('lua', i) burn(120) end) end"
    );
    let js = format!("{BURN_JS} for (let i = 1; i <= 6; i++) setTimeout(() => {{ console.log('js', i); burn(120); }}, 0);");
    let (_d, mut m) = start(&[("a", "a.lua", &lua), ("b", "b.js", &js)], Limits { tick: Duration::from_millis(200), ..Limits::default() });
    let mut lines = Vec::new();
    // How many fit in a tick depends on how busy the machine is; one always runs, and six never fit.
    let mut ticks = 0;
    while lines.len() < 12 {
        ticks += 1;
        assert!(ticks <= 6, "{lines:?}");
        m.runtime_mut().tick(ticks);
        let l = log(&mut m);
        for r in ["[a]", "[b]"] {
            let ran = l.iter().filter(|l| l.starts_with(r)).count();
            assert!(ran < 6, "a full tick leaves some over: {l:?}");
        }
        assert!(!l.is_empty(), "{lines:?}");
        lines.extend(l);
    }
    // All of them ran, in order.
    for (r, lang) in [("a", "lua"), ("b", "js")] {
        let mine: Vec<&String> = lines.iter().filter(|l| l.starts_with(&format!("[{r}]"))).collect();
        assert_eq!(mine.len(), 6);
        for (i, l) in mine.iter().enumerate() {
            assert!(l.contains(lang) && l.ends_with(&(i + 1).to_string()), "{mine:?}");
        }
    }
    m.runtime_mut().tick(ticks + 1);
    assert!(log(&mut m).is_empty());
}

#[test]
fn memory_that_stays_full_is_reported_and_garbage_is_not() {
    let leak = "keep = {} local function add(n) keep[#keep + 1] = string.rep('x', n) .. #keep end for n = 16, 8, -1 do while pcall(add, 1 << n) do end end";
    let garbage = "CreateThread(function() while true do for i = 1, 10 do local s = string.rep('x', 1024 * 1024) .. i end Wait(0) end end)";
    let hungry = "const keep = []; setTick(() => { const a = []; for (;;) a.push(new Uint8Array(1 << 20)); });";
    let (_d, mut m) = start(&[("leak", "a.lua", leak), ("garbage", "a.lua", garbage), ("hungry", "a.js", hungry)], Limits { memory: 16 << 20, ..Limits::default() });
    limit(&mut m, "* tick=1000 after=10");
    let n = seconds(&mut m, 0..15);
    let mut got: Vec<(&str, bool)> = n.iter().map(|n| (n.resource.as_str(), n.stop)).collect();
    got.sort();
    assert_eq!(got, [("hungry", false), ("hungry", true), ("leak", false), ("leak", true)], "{n:?}");
    for n in &n {
        let Overuse::Memory { used, limit, refused } = n.what else { panic!("{n:?}") };
        assert_eq!((limit, refused), (16 << 20, n.resource == "hungry"), "{n:?}");
        assert!(refused || used >= 14 << 20, "{n:?}");
    }
}

#[test]
fn the_operator_changes_limits_while_resources_run() {
    let lua = "RegisterCommand('grow', function() local ok = pcall(function() keep = string.rep('x', 20 * 1024 * 1024) end) print('lua', ok) end, true)";
    let js = "let keep; RegisterCommand('growjs', () => { let ok = true; try { keep = new Uint8Array(20 << 20); } catch (e) { ok = false; } console.log('js', ok); }, true);";
    let (_d, mut m) = start(&[("a", "a.lua", lua), ("b", "b.js", js)], Limits::default());
    let grow = |m: &mut Manager<LuaRuntime>| {
        m.runtime_mut().run_command(0, "grow", &[], "grow").unwrap();
        m.runtime_mut().run_command(0, "growjs", &[], "growjs").unwrap();
        log(m).iter().map(|l| l.ends_with("true")).collect::<Vec<_>>()
    };
    assert_eq!(limit(&mut m, "* memory=16"), ["* tick=10 memory=16 action=stop after=30"]);
    assert_eq!(grow(&mut m), [false, false]);
    assert_eq!(limit(&mut m, "a memory=64 action=warn"), ["a tick=10 memory=64 action=warn after=30"]);
    assert_eq!(limit(&mut m, "b memory=64"), ["b tick=10 memory=64 action=stop after=30"]);
    assert_eq!(grow(&mut m), [true, true]);
    // A resource's own settings outlive a change of the default, and a restart.
    limit(&mut m, "* tick=4");
    ensure(&mut m, "a");
    assert_eq!(limit(&mut m, "a"), ["a tick=4 memory=64 action=warn after=30"]);
    assert_eq!(limit(&mut m, "a default"), ["a tick=4 memory=16 action=stop after=30"]);
    assert_eq!(m.runtime_mut().resource_limit(&[]).unwrap(), ["* tick=4 memory=16 action=stop after=30", "b tick=4 memory=64 action=stop after=30"]);
    for bad in [&["tick=5"][..], &["a", "tick=0"], &["*", "default"], &["[cars]", "tick=5"], &["a", "tick=5", "default"]] {
        let words: Vec<String> = bad.iter().map(|w| w.to_string()).collect();
        assert!(m.runtime_mut().resource_limit(&words).unwrap_err().contains("usage: resource_limit"), "{bad:?}");
    }
}

#[test]
fn resmon_lists_the_busiest_first() {
    let lua = format!("{BURN_LUA} CreateThread(function() while true do burn(4) Wait(0) end end)");
    let (_d, mut m) = start(&[("busy", "a.lua", &lua), ("aaa", "a.lua", "")], Limits::default());
    seconds(&mut m, 0..3);
    let r = m.runtime().usage_report(None).unwrap();
    assert_eq!(r.len(), 4, "{r:?}");
    assert!(r[0].starts_with("resource ") && r[1].starts_with("busy ") && r[2].starts_with("aaa ") && r[3].starts_with("total (2) "), "{r:#?}");
    assert_eq!(m.runtime().usage_report(Some("aaa")).unwrap().len(), 2);
    assert_eq!(m.runtime().usage_report(Some("nope")).unwrap_err(), "nope is not running");
}

/// JavaScript can't catch them.
#[test]
fn memory_errors_lua_catches_do_not_count() {
    let lua = "CreateThread(function() while true do assert(not pcall(string.rep, 'x', 20 << 20)) Wait(0) end end)";
    let (_d, mut m) = start(&[("careful", "a.lua", lua)], Limits { memory: 16 << 20, ..Limits::default() });
    limit(&mut m, "* tick=1000 after=10");
    let n = seconds(&mut m, 0..15);
    assert!(n.is_empty() && log(&mut m).is_empty(), "{n:?}");
}
