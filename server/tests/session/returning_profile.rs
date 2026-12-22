//! The shipped returning-profile resource through ordinary encoded joins and server KVP.

use super::*;
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        loop {
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("sixm-returning-profile-{}-{serial}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Fixture(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create profile fixture: {e}"),
            }
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn setup(dir: &Path, kvp: Option<PathBuf>) -> (World, Console<LuaRuntime>, Scripting) {
    let root = dir.join("resources");
    let mut rt = LuaRuntime::new(&root, Limits::default());
    rt.set_kvp_dir(kvp);
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(Manager::new(&root, rt)), dir.to_path_buf());
    assert_eq!(console.run(Source::Console, "ensure observer"), ["started observer"]);
    assert_eq!(console.run(Source::Console, "ensure returning-profile"), ["started returning-profile"]);
    let mut w = World::new(Config { identity_scope: Some([53; 32]), ..Config::default() });
    let s = Scripting::attach(&mut w.server);
    (w, console, s)
}

fn install(dir: &Path) {
    let profile = dir.join("resources/returning-profile");
    let observer = dir.join("resources/observer");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&observer).unwrap();
    let manifest = include_str!("../../../resources/returning-profile/fxmanifest.lua");
    std::fs::write(profile.join("fxmanifest.lua"), manifest).unwrap();
    std::fs::write(profile.join("server.lua"), include_str!("../../../resources/returning-profile/server.lua")).unwrap();
    std::fs::write(observer.join("fxmanifest.lua"), manifest).unwrap();
    std::fs::write(observer.join("server.lua"), r#"
        AddEventHandler('sixm:profile:visit', function(id, visits, returning)
            print(id .. ':' .. visits .. ':' .. tostring(returning))
        end)
    "#).unwrap();
}

fn run(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> Vec<String> {
    let mut logs = Vec::new();
    for _ in 0..steps {
        w.step(|_, _| None);
        for l in std::mem::take(&mut w.server.log) {
            s.player_event(console, &l);
        }
        logs.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
    }
    logs
}

fn with_key(name: &str, key: &str) -> ClientConfig {
    ClientConfig { identity: Identity::for_bot(key), ..cfg(name, "") }
}

#[test]
fn returning_profile_persists_by_proven_key_without_counting_transport_restarts() {
    let dir = Fixture::new();
    install(&dir.0);
    let kvp = dir.0.join("kvp");
    {
        let (mut w, mut console, mut s) = setup(&dir.0, Some(kvp.clone()));
        let a = w.add(with_key("Sam", "first legitimate profile actor"));
        let lines = run(&mut w, &mut console, &mut s, 12);
        let id = id_of(&w.clients[a]);
        assert_eq!(lines, [format!("[observer] {id}:1:false")]);
        let before = w.clients[a].link.conn().session;
        w.clients[a].link = ClientLink::new(with_key("Sam", "first legitimate profile actor"));
        assert!(run(&mut w, &mut console, &mut s, 12).is_empty());
        assert_eq!(id_of(&w.clients[a]), id);
        assert_ne!(w.clients[a].link.conn().session, before);

        let from = w.clients[a].addr;
        let bye = w.clients[a].link.bye();
        w.put(None, from, bye);
        assert!(run(&mut w, &mut console, &mut s, 5).is_empty());
        let b = w.add(with_key("Sam", "another legitimate profile actor"));
        let lines = run(&mut w, &mut console, &mut s, 12);
        assert_eq!(lines, [format!("[observer] {}:1:false", id_of(&w.clients[b]))]);
        assert_eq!(console.run(Source::Console, "stop returning-profile"), ["stopped returning-profile"]);
    }

    let (mut w, mut console, mut s) = setup(&dir.0, Some(kvp));
    let a = w.add(with_key("NewName", "first legitimate profile actor"));
    let lines = run(&mut w, &mut console, &mut s, 12);
    assert_eq!(lines, [format!("[observer] {}:2:true", id_of(&w.clients[a]))]);
    assert!(console.resources.as_mut().unwrap().runtime_mut().engine().net_events().is_empty());
}

#[test]
fn returning_profile_unavailable_store_has_no_visit_event() {
    let dir = Fixture::new();
    install(&dir.0);
    let (mut w, mut console, mut s) = setup(&dir.0, None);
    let a = w.add(with_key("Ordinary", "legitimate profile actor without storage"));
    let lines = run(&mut w, &mut console, &mut s, 12);
    assert!(w.clients[a].link.player_id().is_some(), "profile storage must not block admission");
    assert_eq!(lines, ["[returning-profile] returning-profile: visit not recorded (storage unavailable or limit reached)"]);
}

#[test]
fn returning_profile_honors_storage_and_per_profile_caps() {
    let dir = Fixture::new();
    install(&dir.0);
    let profile = dir.0.join("resources/returning-profile");
    let capped = Identity::for_bot("legitimate capped profile actor").identifier(&[53; 32]);
    let seed = format!(r#"
        local prefix = 'profile:visits:'
        for i = 1, 1023 do
            SetResourceKvpIntNoSync(prefix .. 'sixm:' .. string.format('%040x', i), 1)
        end
        SetResourceKvpIntNoSync(prefix .. '{capped}', 1000)
        FlushResourceKvp()
    "#);
    std::fs::write(profile.join("seed.lua"), seed).unwrap();
    std::fs::write(profile.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'seed.lua', 'server.lua' }\n").unwrap();
    let (mut w, mut console, mut s) = setup(&dir.0, Some(dir.0.join("kvp")));
    let a = w.add(with_key("ManyVisits", "legitimate capped profile actor"));
    let lines = run(&mut w, &mut console, &mut s, 12);
    assert_eq!(lines, [format!("[observer] {}:1000:true", id_of(&w.clients[a]))]);
    let b = w.add(with_key("NewVisitor", "legitimate actor beyond storage cap"));
    let lines = run(&mut w, &mut console, &mut s, 12);
    assert!(w.clients[b].link.player_id().is_some());
    assert_eq!(lines, ["[returning-profile] returning-profile: visit not recorded (storage unavailable or limit reached)"]);
}

#[test]
fn returning_profile_restores_from_a_cold_copy_on_a_fresh_host() {
    let original = Fixture::new();
    install(&original.0);
    let original_store = original.0.join("kvp");
    {
        let (mut w, mut console, mut s) = setup(&original.0, Some(original_store.clone()));
        let a = w.add(with_key("Visitor", "ordinary cold restore visitor"));
        let lines = run(&mut w, &mut console, &mut s, 12);
        assert_eq!(lines, [format!("[observer] {}:1:false", id_of(&w.clients[a]))]);
        assert_eq!(console.run(Source::Console, "stop returning-profile"), ["stopped returning-profile"]);
    }
    let backup = Fixture::new();
    let file = "returning-profile.kvp";
    let original_bytes = std::fs::read(original_store.join(file)).unwrap();
    assert!(!original_bytes.is_empty());
    std::fs::copy(original_store.join(file), backup.0.join(file)).unwrap();

    let restored = Fixture::new();
    install(&restored.0);
    let restored_store = restored.0.join("kvp");
    std::fs::create_dir(&restored_store).unwrap();
    std::fs::copy(backup.0.join(file), restored_store.join(file)).unwrap();
    {
        // Both fixture hosts explicitly use the same synthetic identity scope.
        let (mut w, mut console, mut s) = setup(&restored.0, Some(restored_store.clone()));
        let a = w.add(with_key("Renamed", "ordinary cold restore visitor"));
        let lines = run(&mut w, &mut console, &mut s, 12);
        assert_eq!(lines, [format!("[observer] {}:2:true", id_of(&w.clients[a]))]);
        let from = w.clients[a].addr;
        let bye = w.clients[a].link.bye();
        w.put(None, from, bye);
        assert!(run(&mut w, &mut console, &mut s, 5).is_empty());
        assert_eq!(w.server.player_count(), 0);

        let b = w.add(with_key("Renamed", "independent cold restore visitor"));
        let lines = run(&mut w, &mut console, &mut s, 12);
        assert_eq!(lines, [format!("[observer] {}:1:false", id_of(&w.clients[b]))]);
        assert_eq!(console.run(Source::Console, "stop returning-profile"), ["stopped returning-profile"]);
    }
    assert_ne!(std::fs::read(restored_store.join(file)).unwrap(), original_bytes);
    assert_eq!(std::fs::read(backup.0.join(file)).unwrap(), original_bytes);
    assert_eq!(std::fs::read(original_store.join(file)).unwrap(), original_bytes);
}
