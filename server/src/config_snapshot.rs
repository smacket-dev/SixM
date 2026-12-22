//! Explicit, offline snapshot/restore of one dedicated server config.
//! Never use these operations against a running host or changing directories.

use std::{ffi::OsString, path::Path, process::ExitCode};

#[derive(Clone, Copy)]
enum Action {
    Snapshot,
    Restore,
}

impl Action {
    #[cfg(unix)]
    fn filename(self) -> &'static str {
        match self {
            Self::Snapshot => "sixm-server.snapshot.toml",
            Self::Restore => "sixm-server.toml",
        }
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    const USAGE: &str = "usage: sixm-server --snapshot-config FILE NEW_DIR or --restore-config FILE NEW_DIR";
    let [flag, input, output] = args else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let mode = match flag.to_str() {
        Some("--snapshot-config") => Action::Snapshot,
        Some("--restore-config") => Action::Restore,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if [input, output].iter().any(|p| p.is_empty() || p.to_str().is_some_and(|s| s.starts_with("--"))) {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }

    match transfer(mode, Path::new(input), Path::new(output)) {
        Ok(stage_removed) => {
            println!("configuration stored in the new private directory");
            if !stage_removed {
                eprintln!("configuration committed; an owned private staging file could not be removed");
            }
            ExitCode::SUCCESS
        }
        Err(reason) => {
            // Never print user-supplied paths, parser errors or bytes.
            eprintln!("{reason}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(unix))]
fn transfer(_: Action, _: &Path, _: &Path) -> Result<bool, &'static str> {
    Err("offline configuration snapshot and restore are unavailable on this platform")
}

#[cfg(unix)]
fn transfer(mode: Action, input: &Path, output: &Path) -> Result<bool, &'static str> {
    use crate::offline_file::{transfer, Policy};
    transfer(input, output, mode.filename(), Policy {
        limit: 64 * 1024,
        strict_source: false,
        stage_name: ".sixm-config.stage",
        input: "configuration source must be an explicit readable regular file without links",
        parent: "configuration paths must have existing directories without links",
        output: "configuration destination must be a new directory",
        private: "cannot enforce private permissions for the configuration output",
        stage: "cannot stage private configuration output",
        commit: "cannot publish configuration without replacing an existing file",
        large: "configuration source exceeds 64 KiB",
    }, |bytes| {
        let config = std::str::from_utf8(bytes).map_err(|_| "configuration source is not UTF-8")?;
        revived_server::Config::parse(config).map_err(|_| "configuration source did not pass static validation")?;
        Ok(())
    })
}
