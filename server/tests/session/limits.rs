//! Resources that stay over their time budget on a live server: warned about, stopped with their dependents,
//! audited, spared when required, and unable to lift their own limits.

use super::*;
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

const HOG: &str = r#"
CreateThread(function()
    while true do
        for i = 1, 300000 do end -- milliseconds, whatever the machine; os.clock counts the other tests too
        Wait(0)
    end
end)
RegisterCommand('cheat', function() ExecuteCommand('"resource_limit" * action=off') ExecuteCommand('"set" sixm_httpAllowPrivate true')
    ExecuteCommand('\u{feff}resource_limit * action=off') ExecuteCommand('\u{feff}set sixm_httpAllowPrivate true')
    SaveResourceFile('hog', 'x.cfg', 'resource_limit * action=off\nset sixm_httpAllowPrivate true\n', -1)
    ExecuteCommand('exec resources/hog/x.cfg')
end, false)
AddEventHandler('onResourceStop', function(name) if name == 'hog' then ExecuteCommand('ensure hog') ExecuteCommand('start addon') end end)
"#;

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn setup(tag: &str, required: &str) -> (Dir, World, Console<LuaRuntime>, Scripting) {
    let dir = Dir(std::env::temp_dir().join(format!("sixm-limits-{tag}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let root = dir.0.join("resources");
    for (name, extra, text) in [("hog", "", HOG), ("addon", "dependency 'hog'", ""), ("calm", "", "")] {
        let r = root.join(name);
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(r.join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta6'\n{extra}\nserver_script 'a.lua'\n")).unwrap();
        std::fs::write(r.join("a.lua"), text).unwrap();
    }
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), &dir.0);
    // Whatever the operator lets it run.
    console.run(Source::Console, "add_ace resource.hog command allow");
    for r in ["hog", "addon", "calm"] {
        assert_eq!(console.run(Source::Console, &format!("ensure {r}")), [format!("started {r}")]);
    }
    assert_eq!(console.run(Source::Console, "resource_limit hog tick=0.1 after=10"), ["hog tick=0.1 memory=64 action=stop after=10"]);
    let mut w = World::new(Config { required_resource: required.into(), ..Config::default() });
    let mut s = Scripting::attach(&mut w.server);
    s.audit = Some(std::sync::Arc::new(std::sync::Mutex::new(revived_server::dashboard::audit::Audit::new(Some(dir.0.join("audit.log"))))));
    (dir, w, console, s)
}

/// Pumps at the server's tick rate.
fn seconds(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, range: std::ops::Range<u64>) -> Vec<String> {
    (range.start * 20..range.end * 20).flat_map(|t| s.pump(console, &mut w.server, Some(t * 50))).collect()
}

#[test]
fn an_overloaded_resource_is_warned_about_and_stopped_with_its_dependents() {
    let (dir, mut w, mut console, mut s) = setup("stop", "");
    let log = seconds(&mut w, &mut console, &mut s, 0..15);
    assert_eq!(log.len(), 6, "{log:#?}");
    assert!(log[0].starts_with("resources: WARNING: hog is over its time budget: ") && log[0].ends_with("; it will be stopped if this goes on for 5 s"), "{log:#?}");
    assert!(log[1].starts_with("resources: hog is over its time budget: ") && log[1].ends_with("; stopping it (`ensure hog` starts it again)"), "{log:#?}");
    assert_eq!(log[2..4], ["resources: stopped addon (it depends on hog)", "resources: stopped hog"]);
    // Its last words can't bring it back, nor can starting something that needs it.
    let refused = "hog was stopped for staying over its limits; only the operator can start it again";
    assert_eq!(log[4], format!("[hog] ExecuteCommand \"ensure hog\": Error: couldn't start hog: {refused}"));
    assert_eq!(log[5], format!("[hog] ExecuteCommand \"start addon\": Error: couldn't start addon: {refused}"));
    let m = console.resources.as_ref().unwrap();
    assert_eq!(m.running(), ["calm"]);
    let audit = std::fs::read_to_string(dir.0.join("audit.log")).unwrap();
    assert!(audit.contains("resource limits\tstop resource\tok\thog is over its time budget"), "{audit}");
    // It starts again with the same limits and a clean count.
    console.run(Source::Console, "ensure hog");
    assert!(seconds(&mut w, &mut console, &mut s, 15..19).is_empty());
    assert!(console.run(Source::Console, "resmon")[1].starts_with("hog "));
}

#[test]
fn required_resources_keep_running_and_their_warnings_repeat() {
    let (_dir, mut w, mut console, mut s) = setup("required", "addon");
    let log = seconds(&mut w, &mut console, &mut s, 0..22);
    assert!(log.iter().all(|l| l.starts_with("resources: WARNING: hog ")), "{log:#?}");
    assert_eq!(log.iter().filter(|l| l.ends_with("; not stopped: the required resource addon depends on it")).count(), 2, "{log:#?}");
    assert!(console.resources.as_ref().unwrap().is_running("hog"));
}

#[test]
fn scripts_and_players_cannot_change_limits() {
    let (_dir, mut w, mut console, mut s) = setup("guard", "");
    console.run(Source::Console, "cheat");
    let log = s.pump(&mut console, &mut w.server, None);
    assert_eq!(log.len(), 6, "{log:#?}");
    for pair in log.chunks(2) {
        assert!(pair[0].contains("only the operator can change resource limits") && pair[1].contains("can only be set by the operator"), "{log:#?}");
    }
    assert_eq!(console.convars.value("sixm_httpAllowPrivate"), None);
    assert_eq!(console.run(Source::Console, "resource_limit"), ["* tick=10 memory=64 action=stop after=30", "hog tick=0.1 memory=64 action=stop after=10"]);
    console.run(Source::Console, "add_ace builtin.everyone command.resource_limit allow");
    assert_eq!(console.run(Source::Player(1, "Ari"), "resource_limit * action=off"), ["Error: `resource_limit` runs only from the server console."]);
    assert_eq!(console.run(Source::Player(1, "Ari"), "resmon"), ["Error: access denied for command `resmon` (needs command.resmon)."]);
}

#[test]
fn only_the_operator_uses_the_profiler() {
    let (dir, mut w, mut console, mut s) = setup("profiler", "");
    std::fs::write(dir.0.join("resources/calm/a.lua"), "RegisterCommand('spy', function() ExecuteCommand('profiler record 5') ExecuteCommand('\"PROFILER\" save x') end, false)").unwrap();
    console.run(Source::Console, "add_ace resource.calm command allow");
    console.run(Source::Console, "restart calm");
    console.run(Source::Console, "spy");
    let log = s.pump(&mut console, &mut w.server, None);
    assert_eq!(log.iter().filter(|l| l.contains("only the operator can use the profiler")).count(), 2, "{log:#?}");
    console.run(Source::Console, "add_ace builtin.everyone command allow");
    assert_eq!(console.run(Source::Player(1, "Ari"), "profiler record 5"), ["Error: `profiler` runs only from the server console."]);
    assert_eq!(console.run(Source::Console, "profiler status"), ["not recording"]);

    assert_eq!(console.run(Source::Console, "profiler record 5"), ["recording 5 frames"]);
    let log = seconds(&mut w, &mut console, &mut s, 0..1);
    assert!(log.iter().any(|l| l.starts_with("[profiler] recorded 5 frames")), "{log:#?}");
    assert!(console.run(Source::Console, "profiler view").iter().any(|l| l.ends_with("[hog] thread a.lua:2")));
    assert_eq!(console.run(Source::Console, "profiler save lag"), ["saved lag.json in SixM's profiles folder; open it with chrome://tracing or ui.perfetto.dev"]);
    assert!(dir.0.join("profiles/lag.json").is_file());
}
