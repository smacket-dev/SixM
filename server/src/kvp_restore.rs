//! Standalone offline restore of one explicitly named resource-owned V1 journal.

use std::{ffi::OsString, path::Path, process::ExitCode};

pub fn run(args: &[OsString]) -> ExitCode {
    const USAGE: &str = "usage: sixm-server --restore-resource-kvp RESOURCE COLD_FILE NEW_DIR";
    let [flag, name, input, output] = args else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if flag != "--restore-resource-kvp"
        || [input, output].iter().any(|p| p.is_empty() || p.to_str().is_some_and(|s| s.starts_with("--")))
    {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let Some(name) = name.to_str().filter(|n| {
        (1..=64).contains(&n.len()) && n.as_bytes()[0].is_ascii_alphanumeric()
            && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }) else {
        eprintln!("resource name must be 1 to 64 ASCII letters, digits, hyphens or underscores and begin with a letter or digit");
        return ExitCode::from(2);
    };

    match restore(name, Path::new(input), Path::new(output)) {
        Ok(stage_removed) => {
            println!("one resource KVP journal stored in the new private directory");
            if !stage_removed {
                eprintln!("KVP journal committed; an owned private staging file could not be removed");
            }
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(unix))]
fn restore(_: &str, _: &Path, _: &Path) -> Result<bool, &'static str> {
    Err("offline resource KVP restore is unavailable on this platform")
}

#[cfg(unix)]
fn restore(name: &str, input: &Path, output: &Path) -> Result<bool, &'static str> {
    use crate::offline_file::{transfer, Policy};
    use sixm_lua::{kvp, KvpLimits};

    let filename = kvp::file_name(name);
    if input.file_name() != Some(std::ffi::OsStr::new(&filename)) {
        return Err("KVP source filename does not match the explicitly selected resource");
    }
    transfer(input, output, &filename, Policy {
        limit: kvp::RESTORE_MAX_BYTES,
        strict_source: true,
        stage_name: ".sixm-kvp.stage",
        input: "KVP source must be an unchanged readable regular file without links",
        parent: "KVP paths must have existing directories without links",
        output: "KVP destination must be a new directory",
        private: "cannot enforce private permissions for the KVP output",
        stage: "cannot stage private KVP output",
        commit: "cannot publish KVP journal without replacing an existing file",
        large: "KVP source exceeds 32 MiB",
    }, |bytes| kvp::validate_cold_restore(bytes, KvpLimits::default()))
}
