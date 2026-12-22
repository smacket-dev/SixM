//! SixM v0.6: local crash reports, with addresses redacted.
//!
//! A panicking server writes `crash-reports/server-<time>-panic.txt` (message, place, thread, uptime and
//! a backtrace); the supervisor writes `crash-reports/server-<time>-exit.txt` for any other unplanned
//! exit (exit code or signal and the last log lines). Reports stay on this machine: nothing is sent.
//! Before writing, [`redact`] replaces memory addresses, IP addresses, long hex values (identifiers,
//! keys) and the user name in home folder paths, so a report can be shared to get help. Only the
//! newest [`KEEP`] reports are kept.

use std::path::{Path, PathBuf};

/// The folder reports go in, in the server's working folder.
pub const DIR: &str = "crash-reports";

/// Reports kept; older ones are deleted when a new one is written.
pub const KEEP: usize = 20;

/// SixM v0.6: redaction moved to `crates/sixm-crash` so the game client's crash reports use the same rules.
pub use sixm_crash::redact;

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Writes `body` (redacted here) as a new report of `kind` in `dir`, then deletes all but the newest
/// `keep` reports. Returns the new report's path.
pub fn write_report(dir: &Path, kind: &str, body: &str, keep: usize) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stamp = unix_now();
    let mut path = dir.join(format!("server-{stamp}-{kind}.txt"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = dir.join(format!("server-{stamp}-{kind}-{n}.txt"));
    }
    let text = format!(
        "SixM server {kind} report (local only; addresses and user names are redacted)\nversion: {}\ntime: {stamp} (Unix)\n\n{}\n",
        env!("CARGO_PKG_VERSION"),
        redact(body)
    );
    std::fs::write(&path, text)?;
    prune(dir, keep);
    Ok(path)
}

/// Deletes all but the newest `keep` reports in `dir` (by modification time, then name).
pub fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut reports: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("server-") && n.ends_with(".txt")))
        .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path()))
        .collect();
    reports.sort();
    let extra = reports.len().saturating_sub(keep);
    for (_, p) in reports.into_iter().take(extra) {
        let _ = std::fs::remove_file(p);
    }
}

/// Writes a panic report into `dir` whenever any thread panics, then runs the previous hook (which
/// prints the panic). `started` gives the uptime.
pub fn install_panic_hook(dir: PathBuf, started: std::time::Instant) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let body = format!(
            "kind: panic\nthread: {thread}\nplace: {place}\nuptime: {} s\nmessage: {message}\n\nbacktrace:\n{}",
            started.elapsed().as_secs(),
            std::backtrace::Backtrace::force_capture()
        );
        match write_report(&dir, "panic", &body, KEEP) {
            Ok(p) => eprintln!("crash report written to {}", p.display()),
            Err(e) => eprintln!("can't write a crash report in {}: {e}", dir.display()),
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_redacted_reports_and_keeps_only_the_newest() {
        let d = std::env::temp_dir().join(format!("sixm-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut paths = Vec::new();
        for i in 0..5 {
            paths.push(write_report(&d, "exit", &format!("run {i} from 25.1.2.3:1 at 0xdeadbeef"), 3).unwrap());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(left.len(), 3);
        for p in &paths[2..] {
            assert!(left.contains(p), "{} kept", p.display());
        }
        let text = std::fs::read_to_string(&paths[4]).unwrap();
        assert!(text.contains("run 4 from <ip> at 0x<addr>") && !text.contains("25.1.2.3"), "{text}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
