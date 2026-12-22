//! Check a cold KVP backup without opening it for recovery.
use sixm_lua_core::kvp::{check_cold_backup, BackupCheckError};
use std::{path::Path, process::ExitCode};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let Some(path) = args.next().filter(|p| !p.is_empty()) else { return usage() };
    if args.next().is_some() {
        return usage();
    }
    match check_cold_backup(Path::new(&path)) {
        Ok(()) => {
            println!("Cold KVP backup passed structural checks");
            ExitCode::SUCCESS
        }
        Err(err) => {
            let msg = match err {
                BackupCheckError::Unreadable => "could not read the backup file",
                BackupCheckError::NotRegular => "select a regular backup file, not a link or directory",
                BackupCheckError::TooLarge => "backup exceeds the 64 MiB check limit",
                BackupCheckError::InvalidHeader => "backup does not have a complete supported KVP header",
                BackupCheckError::IncompleteRecord => "backup has an incomplete or invalid record",
            };
            eprintln!("{msg}");
            ExitCode::from(1)
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("Usage: check_kvp_backup <cold-backup-file>");
    ExitCode::from(2)
}
