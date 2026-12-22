//! Create a small, offline server-resource starter in an existing resources folder.
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: new_server_resource <existing-resources-directory> <name> <lua|js>";

fn portable_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    !name.is_empty()
        && name.len() <= 32
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !matches!(name, "con" | "prn" | "aux" | "nul")
        && !(name.len() == 4 && name.as_bytes()[3].is_ascii_digit()
            && (name.starts_with("com") || name.starts_with("lpt")))
}

fn write_new(path: &Path, value: &str) -> io::Result<()> {
    OpenOptions::new().write(true).create_new(true).open(path)?.write_all(value.as_bytes())
}

fn scaffold(root: &Path, name: &str, language: &str) -> Result<PathBuf, String> {
    if !portable_name(name) {
        return Err("name must be portable: start with lowercase ASCII, then lowercase letters, digits or underscores (max 32; no device names)".into());
    }
    let command = format!("{name}_hello");
    let (entry, body) = match language {
        "lua" => ("server.lua", format!(
            "RegisterCommand('{command}', function(source)\n    if source == 0 then print('starter version-one') end\nend, true)\n"
        )),
        "js" => ("server.js", format!(
            "RegisterCommand('{command}', source => {{\n    if (source === 0) console.log('starter version-one');\n}}, true);\n"
        )),
        _ => return Err("language must be lua or js".into()),
    };
    let info = fs::symlink_metadata(root).map_err(|e| format!("resources directory: {e}"))?;
    if !info.is_dir() || info.file_type().is_symlink() {
        return Err("choose an existing resources directory, not a link".into());
    }
    let root = root.canonicalize().map_err(|e| format!("resources directory: {e}"))?;
    let dir = root.join(name);
    fs::create_dir(&dir).map_err(|e| format!("could not create new resource directory: {e}"))?;
    let manifest = format!("fx_version 'cerulean'\ngame 'gta6'\nserver_script '{entry}'\n");
    // Never overwrite or recursively clean up. If a write fails, the caller can
    // inspect/remove only this newly created directory; no existing files are changed.
    write_new(&dir.join(entry), &body)
        .and_then(|_| write_new(&dir.join("fxmanifest.lua"), &manifest))
        .map_err(|e| format!("creation incomplete; inspect the new directory {}: {e}", dir.display()))?;
    Ok(dir)
}

fn run(args: Vec<OsString>) -> Result<(), String> {
    let [root, name, language] = args.as_slice() else { return Err(USAGE.into()) };
    let name = name.to_str().ok_or("name must be ASCII")?;
    let language = language.to_str().ok_or("language must be lua or js")?;
    let dir = scaffold(Path::new(root), name, language)?;
    println!("Created {}", dir.display());
    println!("Validate the resources folder, then run: ensure {name}");
    println!("From the server operator console, run: {name}_hello");
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run(std::env::args_os().skip(1).collect()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
