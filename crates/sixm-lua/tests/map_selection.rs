//! Headless integration of the shipped selection manager, actual QuickJS, and live manifests.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use sixm_lua::{Limits, LuaRuntime, ScriptValue};
use sixm_resources::Manager;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        loop {
            let seq = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("sixm-map-selection-{}-{seq}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create map fixture: {e}"),
            }
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn resource(root: &Path, name: &str, extra: &str, script: Option<(&str, &str)>) {
    let dir = root.join(name);
    std::fs::create_dir(&dir).unwrap();
    let mut manifest = format!("fx_version 'cerulean'\ngame 'gta6'\n{extra}\n");
    if let Some((file, code)) = script {
        manifest.push_str(&format!("server_script '{file}'\n"));
        std::fs::write(dir.join(file), code).unwrap();
    }
    std::fs::write(dir.join("fxmanifest.lua"), manifest).unwrap();
}

#[test]
fn installed_map_manager_selects_active_pairs_and_retires_stopped_resources() {
    let dir = Fixture::new();
    let root = &dir.0;
    let manager = root.join("map-selection");
    std::fs::create_dir(&manager).unwrap();
    for (name, data) in [
        ("fxmanifest.lua", include_str!("../../../resources/map-selection/fxmanifest.lua")),
        ("server.js", include_str!("../../../resources/map-selection/server.js")),
    ] {
        std::fs::write(manager.join(name), data).unwrap();
    }
    resource(root, "race", "sixm_game_type 'race'", None);
    resource(root, "tour", "sixm_game_type 'tour'", None);
    resource(root, "city", "sixm_map_for 'race'\nsixm_map_for 'tour'", None);
    resource(root, "coast", "sixm_map_for 'tour'", None);
    resource(root, "observer", "", Some(("server.lua", r#"
        AddEventHandler('fixture:select', function(bucket, game, map)
            print(exports['map-selection']:select(bucket, game, map))
        end)
        AddEventHandler('fixture:read', function(bucket)
            local x = exports['map-selection']:getSelection(bucket)
            print(x and (x.gameResource .. ':' .. x.mapResource .. ':' .. x.gameType) or 'none')
        end)
        AddEventHandler('fixture:clear', function(bucket)
            print(exports['map-selection']:clear(bucket))
        end)
    "#)));

    let mut m = Manager::new(root, LuaRuntime::new(root, Limits::default()));
    let command = |m: &mut Manager<LuaRuntime>, cmd: &str| {
        let out = m.run_line(cmd).unwrap().unwrap();
        assert!(out.ok(), "{cmd}: {:?}", out.events);
    };
    for name in ["map-selection", "race", "tour", "city", "observer"] {
        command(&mut m, &format!("ensure {name}"));
    }
    let probe = |m: &mut Manager<LuaRuntime>, event, args, expected| {
        let rt = m.runtime_mut();
        rt.trigger_event(event, args);
        let log = rt.take_log();
        assert_eq!(log.len(), 1, "{event}: {log:?}");
        assert!(!log[0].error, "{log:?}");
        assert_eq!(log[0].resource, "observer");
        assert_eq!(log[0].text, expected);
    };
    let select = |m: &mut Manager<LuaRuntime>, bucket, game, map, expected| {
        probe(m, "fixture:select", vec![ScriptValue::Int(bucket), ScriptValue::str(game), ScriptValue::str(map)], expected)
    };
    let read = |m: &mut Manager<LuaRuntime>, bucket, expected| {
        probe(m, "fixture:read", vec![ScriptValue::Int(bucket)], expected)
    };

    select(&mut m, 4, "race", "city", "true");
    select(&mut m, 7, "tour", "coast", "false"); // Stopped descriptors are not selectable.
    command(&mut m, "ensure coast");
    select(&mut m, 7, "tour", "coast", "true");
    select(&mut m, 4, "race", "coast", "false"); // Correct type is required.
    select(&mut m, 256, "race", "city", "false");
    read(&mut m, 4, "race:city:race");
    read(&mut m, 7, "tour:coast:tour");

    std::fs::write(root.join("city/fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nsixm_map_for 'tour'\n").unwrap();
    command(&mut m, "refresh");
    read(&mut m, 4, "race:city:race"); // Refresh does not alter deployed metadata.
    command(&mut m, "stop city");
    read(&mut m, 4, "none");
    command(&mut m, "ensure city");
    read(&mut m, 4, "none"); // Re-ensure does not resurrect a removed selection.
    select(&mut m, 4, "race", "city", "false");
    select(&mut m, 4, "tour", "city", "true");
    command(&mut m, "restart city");
    read(&mut m, 4, "none");
    read(&mut m, 7, "tour:coast:tour");

    select(&mut m, 4, "tour", "city", "true");
    command(&mut m, "restart tour");
    read(&mut m, 4, "none");
    read(&mut m, 7, "none");
    select(&mut m, 7, "tour", "coast", "true");
    probe(&mut m, "fixture:clear", vec![ScriptValue::Int(7)], "true");
    probe(&mut m, "fixture:clear", vec![ScriptValue::Int(7)], "false");
    select(&mut m, 7, "tour", "coast", "true");
    command(&mut m, "restart map-selection");
    read(&mut m, 7, "none");
}
