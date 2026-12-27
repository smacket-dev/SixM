//! Compile-only syntax check for one resource's declared, literal server-side Lua.

use sixm_lua_core::mlua::{chunk::ChunkMode, Error, Lua, LuaOptions, StdLib};
use sixm_resources::{discover_host_layout, files::{read_file, FileError}, LayoutScanError};
use std::{collections::BTreeSet, ffi::OsStr, path::{Path, PathBuf}};

const MAX_INPUTS: usize = 32;
const MAX_PATH: usize = 240;
const MAX_INPUT_BYTES: u64 = 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 4 * MAX_INPUT_BYTES;
const MAX_LUA_MEMORY: usize = 16 * 1024 * 1024;

fn check(root: &Path, target: &str) -> Result<usize, String> {
    let found = discover_host_layout(root).map_err(|error| match error {
        LayoutScanError::Budget => "offline Lua layout exceeded a scan budget",
        LayoutScanError::Unsupported => "offline Lua layout is unsupported (use literal paths without links)",
        LayoutScanError::Unreadable => "offline Lua layout could not be inspected",
    })?;
    let resource = found.get(target).ok_or("selected target was not found")?;
    if !found.activation_plan().order.iter().any(|name| name == target) {
        return Err("selected target is blocked by its manifest or dependencies".into());
    }

    let mut seen = BTreeSet::new();
    let mut files = Vec::new();
    for path in resource.shared_scripts.iter().chain(&resource.server_scripts) {
        if !path.as_bytes().last_chunk::<4>().is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".lua"))
        {
            continue;
        }
        if path.len() > MAX_PATH || path.chars().any(char::is_control) {
            return Err("selected Lua entrypoint exceeds the safe path limits".into());
        }
        if seen.insert(path) {
            if files.len() == MAX_INPUTS {
                return Err("selected target exceeds the Lua input count limit".into());
            }
            files.push(path);
        }
    }
    if files.is_empty() {
        return Err("selected target has no shared or server Lua entrypoints".into());
    }

    // No user modules, prelude, engine, or chunk execution. Each compiled
    // function is dropped inside compile() before the next file is read.
    let lua = Lua::new_with(StdLib::NONE, LuaOptions::default())
        .map_err(|_| "Lua compiler state could not be created")?;
    lua.set_memory_limit(MAX_LUA_MEMORY).map_err(|_| "Lua compiler memory limit could not be set")?;
    let dir = root.join(&resource.path);
    let mut remaining = MAX_TOTAL_BYTES;
    for (i, path) in files.iter().enumerate() {
        let ordinal = i + 1;
        let limit = remaining.min(MAX_INPUT_BYTES);
        let data = match read_file(&dir, path, limit) {
            Ok(Some(data)) => data,
            Err(FileError::TooLarge { .. }) => return Err(format!("Lua entrypoint {ordinal} exceeds a source byte limit")),
            _ => return Err(format!("Lua entrypoint {ordinal} could not be read")),
        };
        remaining -= data.len() as u64;
        compile(&lua, &data, ordinal)?;
    }
    Ok(files.len())
}

fn compile(lua: &Lua, data: &[u8], ordinal: usize) -> Result<(), String> {
    let plain = sixm_lua_core::dialect::plain(data);
    lua.load(&plain[..]).set_name("=sixm-offline-syntax").set_mode(ChunkMode::Text)
        .into_function().map(|_| ()).map_err(|error| match error {
            Error::SyntaxError { .. } => format!("Lua syntax rejected at entrypoint {ordinal}"),
            _ => format!("Lua compiler could not check entrypoint {ordinal}"),
        })
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let (root, name) = match (args.next(), args.next(), args.next(), args.next()) {
        (Some(root), Some(flag), Some(name), None) if flag == OsStr::new("--target") => {
            (PathBuf::from(root), name.into_string().ok())
        }
        _ => (PathBuf::new(), None),
    };
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        eprintln!("usage: check_server_lua <resources-folder> --target <name>");
        std::process::exit(2);
    };
    match check(&root, &name) {
        Ok(n) => println!("checked {n} selected shared/server Lua entrypoint(s) (syntax only; nothing executed)"),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::atomic::{AtomicU64, Ordering}};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            for _ in 0..64 {
                let n = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!("sixm-lua-syntax-{}-{n}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => panic!("could not create owned fixture directory: {e}"),
                }
            }
            panic!("could not reserve an owned fixture directory");
        }

        fn files(&self, name: &str, declarations: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta6'\n{declarations}")).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn selected_lua_is_compiled_but_never_called() {
        let root = Scratch::new();
        let other = root.files("other", "server_script 'broken.lua'\n");
        fs::write(other.join("broken.lua"), "local = 5").unwrap();
        let target = root.files("selected", concat!(
            "shared_script 'entry.lua'\nserver_scripts { './entry.lua', 'other.LUA', 'helper.js' }\n",
            "client_script 'client.lua'\n"
        ));
        let inert = "error('compile-only')\nrequire('sixm_fixture_absent_module')\n";
        fs::write(target.join("entry.lua"), inert).unwrap();
        fs::write(target.join("other.LUA"), "local = 5").unwrap();
        fs::write(target.join("client.lua"), "local = 5").unwrap();
        fs::write(target.join("helper.js"), "not valid JavaScript").unwrap();
        assert_eq!(check(&root.0, "selected"), Err("Lua syntax rejected at entrypoint 2".into()));
        fs::write(target.join("other.LUA"), "local value = 5").unwrap();
        assert_eq!(check(&root.0, "selected"), Ok(2));
        assert_eq!(fs::read_to_string(target.join("entry.lua")).unwrap(), inert);
    }

    #[test]
    fn empty_blocked_and_over_budget_do_not_report_success() {
        let root = Scratch::new();
        let target = root.files("selected", "client_script 'only.lua'\n");
        fs::write(target.join("only.lua"), "local value = 5").unwrap();
        assert_eq!(check(&root.0, "selected"), Err("selected target has no shared or server Lua entrypoints".into()));
        assert_eq!(check(&root.0, "missing"), Err("selected target was not found".into()));
        root.files("selected", "server_script 'only.lua'\ndependency 'missing'\n");
        assert_eq!(check(&root.0, "selected"), Err("selected target is blocked by its manifest or dependencies".into()));
        root.files("selected", "server_script '*.lua'\n");
        assert_eq!(check(&root.0, "selected"),
            Err("offline Lua layout is unsupported (use literal paths without links)".into()));
        root.files("selected", "server_script 'only.lua'\n");
        fs::write(target.join("only.lua"), vec![b' '; MAX_INPUT_BYTES as usize + 1]).unwrap();
        assert_eq!(check(&root.0, "selected"), Err("Lua entrypoint 1 exceeds a source byte limit".into()));
    }

    #[test]
    fn source_count_and_aggregate_bytes_are_bounded() {
        let root = Scratch::new();
        let many = (0..=MAX_INPUTS).map(|i| format!("server_script 'input-{i}.lua'\n")).collect::<String>();
        let target = root.files("selected", &many);
        for i in 0..=MAX_INPUTS {
            fs::write(target.join(format!("input-{i}.lua")), "local value = 5").unwrap();
        }
        assert_eq!(check(&root.0, "selected"), Err("selected target exceeds the Lua input count limit".into()));
        let five = (0..5).map(|i| format!("server_script 'input-{i}.lua'\n")).collect::<String>();
        root.files("selected", &five);
        let padding = vec![b' '; MAX_INPUT_BYTES as usize];
        for i in 0..5 {
            fs::write(target.join(format!("input-{i}.lua")), &padding).unwrap();
        }
        assert_eq!(check(&root.0, "selected"), Err("Lua entrypoint 5 exceeds a source byte limit".into()));
    }
}
