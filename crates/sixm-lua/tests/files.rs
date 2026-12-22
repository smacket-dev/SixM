//! `LoadResourceFile` and `SaveResourceFile` from server Lua: reads from any started resource, writes into
//! the calling resource only, and every way out of the resource folder refused.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::{Manager, Runtime};

const EVAL: &str = r#"
local cmd = 'eval_' .. GetCurrentResourceName()
RegisterCommand(cmd, function(_, _, raw)
    assert(load(raw:sub(#cmd + 2), '=eval'))()
end, false)
"#;

fn setup(names: &[&str]) -> (PathBuf, Manager<LuaRuntime>) {
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::temp_dir().join(format!("sixm-files-lua-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&base);
    let res = base.join("resources");
    for name in names {
        let d = res.join(name);
        std::fs::create_dir_all(d.join("data")).unwrap();
        std::fs::write(d.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'main.lua'\n").unwrap();
        std::fs::write(d.join("main.lua"), EVAL).unwrap();
        std::fs::write(d.join("data/config.json"), format!("{{\"name\":\"{name}\"}}")).unwrap();
    }
    std::fs::write(base.join("secret.txt"), "outside").unwrap();
    let mut m = Manager::new(&res, LuaRuntime::new(&res, Limits::default()));
    for name in names {
        assert!(m.run_line(&format!("ensure {name}")).unwrap().unwrap().ok());
    }
    (base, m)
}

fn eval(m: &mut Manager<LuaRuntime>, res: &str, code: &str) -> Vec<String> {
    m.runtime_mut().take_log();
    let cmd = format!("eval_{res}");
    m.runtime_mut().run_command(0, &cmd, &[], &format!("{cmd} {code}")).unwrap();
    m.runtime_mut().take_log().into_iter().map(|l| format!("{}{}", if l.error { "ERROR " } else { "" }, l.text)).collect()
}

#[test]
fn load_reads_any_started_resource_and_nil_for_missing() {
    let (_base, mut m) = setup(&["a", "b"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        print(LoadResourceFile(GetCurrentResourceName(), 'data/config.json'))
        print(LoadResourceFile('b', 'data\\config.json'))
        print(LoadResourceFile('a', 'nope.txt'), LoadResourceFile('nobody', 'data/config.json'))
        "#,
    );
    assert_eq!(out, vec![r#"{"name":"a"}"#, r#"{"name":"b"}"#, "nil\tnil"]);
}

#[test]
fn save_writes_into_its_own_folder_only() {
    let (base, mut m) = setup(&["a", "b"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        print(SaveResourceFile('a', 'saves/state.json', '{"x":1}', -1))
        print(LoadResourceFile('a', 'saves/state.json'))
        print(SaveResourceFile('a', 'part.txt', 'abcdef', 3), LoadResourceFile('a', 'part.txt'))
        print(SaveResourceFile('b', 'evil.txt', 'x', -1))
        "#,
    );
    assert_eq!(out[0], "true");
    assert_eq!(out[1], r#"{"x":1}"#);
    assert_eq!(out[2], "true\tabc");
    assert!(out[3].starts_with("ERROR SaveResourceFile(b, evil.txt): a resource may only save into its own folder"), "{out:?}");
    assert_eq!(out[4], "false");
    assert!(!base.join("resources/b/evil.txt").exists());
    assert_eq!(std::fs::read_to_string(base.join("resources/a/saves/state.json")).unwrap(), r#"{"x":1}"#);
}

#[test]
fn path_escapes_are_refused_both_ways() {
    let (base, mut m) = setup(&["a"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        print(LoadResourceFile('a', '../../secret.txt'))
        print(LoadResourceFile('a', '/etc/passwd'))
        print(SaveResourceFile('a', '../../pwned.txt', 'x', -1))
        print(SaveResourceFile('a', 'C:\\Windows\\x.txt', 'x', -1))
        print(SaveResourceFile('a', 'data/config.json:stream', 'x', -1))
        "#,
    );
    let refused: Vec<_> = out.iter().filter(|l| l.starts_with("ERROR ")).collect();
    assert_eq!(refused.len(), 5, "{out:?}");
    let results: Vec<_> = out.iter().filter(|l| !l.starts_with("ERROR ")).cloned().collect();
    assert_eq!(results, vec!["nil", "nil", "false", "false", "false"]);
    assert!(!base.join("pwned.txt").exists());
    assert_eq!(std::fs::read_to_string(base.join("secret.txt")).unwrap(), "outside");
}

#[cfg(unix)]
#[test]
fn links_out_of_the_resource_are_refused() {
    let (base, mut m) = setup(&["a"]);
    std::os::unix::fs::symlink(&base, base.join("resources/a/up")).unwrap();
    let out = eval(&mut m, "a", "print(LoadResourceFile('a', 'up/secret.txt')) print(SaveResourceFile('a', 'up/x.txt', 'x', -1))");
    assert!(out[0].contains("outside the resource folder"), "{out:?}");
    assert_eq!(out[1], "nil");
    assert!(out[2].contains("outside the resource folder"), "{out:?}");
    assert_eq!(out[3], "false");
    assert!(!base.join("x.txt").exists());
}

#[test]
fn javascript_scripts_reach_resource_files_too() {
    let base = std::env::temp_dir().join(format!("sixm-files-js-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let d = base.join("resources/j");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'main.js'\n").unwrap();
    std::fs::write(d.join("data.txt"), "from js").unwrap();
    std::fs::write(
        d.join("main.js"),
        "console.log(LoadResourceFile('j', 'data.txt'));\nconsole.log(SaveResourceFile('j', 'out.txt', 'written', -1));\nconsole.log(LoadResourceFile('j', '../../x') === null || LoadResourceFile('j', '../../x') === undefined);\n",
    )
    .unwrap();
    let root = base.join("resources");
    let mut m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let o = m.run_line("ensure j").unwrap().unwrap();
    assert!(o.ok(), "{:?}", o.events);
    let log: Vec<String> = m.runtime_mut().take_log().into_iter().filter(|l| !l.error).map(|l| l.text).collect();
    assert_eq!(log, vec!["from js", "true", "true"], "{log:?}");
    assert_eq!(std::fs::read_to_string(d.join("out.txt")).unwrap(), "written");
    let _ = std::fs::remove_dir_all(&base);
}
