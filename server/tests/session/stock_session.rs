//! The original stock roster through encoded server sessions and a dependent QuickJS resource.

use super::*;
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> Fixture {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sixm-stock-roster-{}-{serial}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return Fixture(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("could not create stock roster fixture: {e}"),
        }
    }
}

fn resource(root: &Path, name: &str, manifest: &str, script: &str) {
    let dir = root.join(name);
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("fxmanifest.lua"), manifest).unwrap();
    std::fs::write(dir.join("server.js"), script).unwrap();
}

#[test]
fn stock_session_roster_is_current_bucket_qualified_and_opt_in() {
    let scope = fixture();
    let root = scope.0.join("resources");
    std::fs::create_dir(&root).unwrap();
    const MANIFEST: &str = include_str!("../../../resources/session/fxmanifest.lua");
    resource(&root, "session", MANIFEST, include_str!("../../../resources/session/server.js"));
    resource(&root, "probe", MANIFEST, r#"
        on('fixtureRoster', bucket => {
            let rows;
            try { rows = exports.session.getBucketRoster(bucket); }
            catch (_) { console.log('unavailable'); return; }
            console.log(JSON.stringify(rows));
        });
        on('fixtureRosterInvalid', () => {
            for (const bucket of [-1, 256, 1.5, '4', null]) {
                try { exports.session.getBucketRoster(bucket); console.log('unexpected success'); }
                catch (e) { console.log(String(e).includes('integer routing bucket')); }
            }
        });
    "#);
    let resources = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(resources), scope.0.clone());
    assert_eq!(console.run(Source::Console, "ensure probe"), ["started probe"]);

    let query = |console: &mut Console<LuaRuntime>, bucket| {
        let runtime = console.resources.as_mut().unwrap().runtime_mut();
        runtime.trigger_event("fixtureRoster", vec![sixm_lua::ScriptValue::Int(bucket)]);
        assert!(runtime.engine().net_events().is_empty());
        runtime.take_log().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    assert_eq!(query(&mut console, 4), ["[probe] unavailable"], "the resource is not auto-started");
    assert_eq!(console.run(Source::Console, "ensure session"), ["started session"]);
    assert_eq!(query(&mut console, 4), ["[probe] []"]);

    let mut w = World::new(Config::default());
    let mut s = Scripting::attach(&mut w.server);
    for i in 1..=10 {
        w.add(cfg(&format!("Roster{i}"), ""));
    }
    let pump = |w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting| {
        for line in std::mem::take(&mut w.server.log) {
            s.player_event(console, &line);
        }
        assert!(s.pump(console, &mut w.server, Some(w.now / 1000)).is_empty());
    };
    for _ in 0..15 { w.run(1); pump(&mut w, &mut console, &mut s); }
    let (a, b) = (1, 9);
    let (ia, ib) = (w.clients[a].link.player_id().unwrap(), w.clients[b].link.player_id().unwrap());
    assert_eq!((ia, ib), (2, 10));
    assert!(w.server.set_player_bucket(ib, 4, w.now));
    assert!(w.server.set_player_bucket(ia, 4, w.now));
    pump(&mut w, &mut console, &mut s);
    assert_eq!(query(&mut console, 4), ["[probe] [2,10]"]);
    assert_eq!(query(&mut console, 7), ["[probe] []"]);
    let rt = console.resources.as_mut().unwrap().runtime_mut();
    rt.trigger_event("fixtureRosterInvalid", vec![]);
    assert_eq!(rt.take_log().iter().map(ToString::to_string).collect::<Vec<_>>(), ["[probe] true"; 5]);

    let prior_transport = w.clients[b].link.conn().session;
    w.clients[b].link = ClientLink::new(cfg("Roster10", ""));
    for _ in 0..10 { w.run(1); pump(&mut w, &mut console, &mut s); }
    assert_eq!(w.clients[b].link.player_id(), Some(ib));
    assert_ne!(w.clients[b].link.conn().session, prior_transport);
    assert_eq!(query(&mut console, 4), ["[probe] [2,10]"], "same-slot restart is one row, not identity evidence");
    assert!(w.server.set_player_bucket(ib, 7, w.now));
    pump(&mut w, &mut console, &mut s);
    assert_eq!(query(&mut console, 4), ["[probe] [2]"]);
    assert_eq!(query(&mut console, 7), ["[probe] [10]"]);
    let from = w.clients[a].addr;
    let bye = w.clients[a].link.bye();
    w.put(None, from, bye);
    w.step(|_, _| None);
    pump(&mut w, &mut console, &mut s);
    assert_eq!(query(&mut console, 4), ["[probe] []"]);

    assert_eq!(console.run(Source::Console, "stop session"), ["stopped session"]);
    assert_eq!(query(&mut console, 7), ["[probe] unavailable"]);
    assert!(w.server.set_player_bucket(ib, 4, w.now));
    pump(&mut w, &mut console, &mut s);
    assert_eq!(console.run(Source::Console, "ensure session"), ["started session"]);
    assert_eq!(query(&mut console, 4), ["[probe] [10]"]);
    assert_eq!(query(&mut console, 7), ["[probe] []"]);
}
