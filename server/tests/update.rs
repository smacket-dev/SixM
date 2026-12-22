//! SixM v0.6: signed updates with the real server binary: it packs itself as a newer build, installs it with
//! `update_server now`, and leaves a build that crash-loops. A SIGTERM to the supervisor stops the server cleanly.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_revived-server");

fn folder(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("sixm-update-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn tool(args: &[&str]) -> String {
    let out = Command::new(EXE).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn publish(feed: &Path, key: &str, version: &str, server: &[u8]) {
    let file = format!("SixM-{version}.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(feed.join(&file)).unwrap());
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file(format!("SixM-{version}/server/sixm-server"), stored).unwrap();
    z.write_all(server).unwrap();
    z.finish().unwrap();
    let archive = format!("{}-{}={file}", std::env::consts::OS, std::env::consts::ARCH);
    tool(&["--sign-update", key, feed.to_str().unwrap(), version, &archive]);
}

struct Running {
    child: Child,
    lines: mpsc::Receiver<String>,
    seen: Vec<String>,
}

impl Running {
    fn start(dir: &Path, args: &[&str]) -> Self {
        let mut child = Command::new(EXE).args(args).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || BufReader::new(out).lines().map_while(Result::ok).try_for_each(|l| tx.send(l)));
        Self { child, lines, seen: Vec::new() }
    }

    /// Reads on until a line holds `text`.
    fn wait(&mut self, text: &str) {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            match self.lines.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(l) => {
                    let found = l.contains(text);
                    self.seen.push(l);
                    if found {
                        return;
                    }
                }
                Err(e) => panic!("no {text:?} ({e}) in:\n{}", self.seen.join("\n")),
            }
        }
    }

    fn type_line(&mut self, l: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{l}").unwrap();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[test]
fn updates_itself_and_rolls_back_from_a_crash_loop() {
    let dir = folder("roll");
    let feed = dir.join("feed");
    std::fs::create_dir_all(&feed).unwrap();
    let key = dir.join("update.key");
    let key = key.to_str().unwrap();
    let said = tool(&["--make-update-key", key]);
    let public = said.split('"').nth(1).unwrap().to_string();
    let core = env!("CARGO_PKG_VERSION");
    let (good, bad) = (format!("{core}-sixm.1"), format!("{core}-sixm.2"));
    publish(&feed, key, &good, &std::fs::read(EXE).unwrap());
    std::fs::write(
        dir.join("sixm-server.toml"),
        format!("port = 0\nbind = \"127.0.0.1\"\nassets = false\nupdate_source = \"{}\"\nupdate_key = \"{public}\"\n", feed.display()),
    )
    .unwrap();

    let mut s = Running::start(&dir, &["--supervise"]);
    s.wait("listening on udp");
    s.type_line("update_server now 0");
    s.wait(&format!("switched from {core} to {good}"));
    s.wait("listening on udp");
    s.wait(&format!("{good} is new here"));
    s.type_line("update_server");
    s.wait(&format!("Running {good} (new, on trial)"));

    // Answers --version like a good build, then crashes.
    let version = tool(&["--version"]);
    publish(&feed, key, &bad, format!("#!/bin/sh\n[ \"$1\" = --version ] && echo '{}' && exit 0\nexit 101\n", version.trim()).as_bytes());
    s.type_line("update_server now 0");
    s.wait(&format!("switched from {good} to {bad}"));
    // Not to the other build: that one was still on trial itself.
    s.wait(&format!("rolled back from {bad} to {core} (the installed server): it failed 3 times in a row (exit code 101)"));
    s.wait("listening on udp");
    s.type_line("update_server");
    s.wait(&format!("Before: rolled back from {bad}"));

    let fixed = format!("{core}-sixm.3");
    publish(&feed, key, &fixed, &std::fs::read(EXE).unwrap());
    s.type_line("update_server now 0");
    s.wait(&format!("switched from {core} to {fixed}"));
    s.wait("listening on udp");
    s.type_line("update_server rollback 0");
    s.wait(&format!("switched from {fixed} to {core}"));
    s.wait("listening on udp");
    s.type_line("quit");
    assert_eq!(s.child.wait().unwrap().code(), Some(0));
    let state = std::fs::read_to_string(dir.join("sixm-updates/state.txt")).unwrap();
    assert!(state.contains("current installed") && state.contains(&format!("bad {bad}")) && state.contains(&format!("bad {fixed}")), "{state}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_sigterm_to_the_supervisor_stops_the_server_cleanly() {
    let dir = folder("term");
    let mut s = Running::start(&dir, &["--supervise", "--port", "0", "--bind", "127.0.0.1"]);
    s.wait("listening on udp");
    // SAFETY: kill has no memory preconditions, and the child was not reaped, so the ID is still its own.
    unsafe { libc::kill(s.child.id() as libc::pid_t, libc::SIGTERM) };
    s.wait("Server stopping: termination requested");
    s.wait("the server stopped (quit)");
    assert_eq!(s.child.wait().unwrap().code(), Some(0));
    assert!(!dir.join("crash-reports").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_server_terminated_by_something_else_is_started_again() {
    let dir = folder("child-term");
    let mut s = Running::start(&dir, &["--supervise", "--port", "0", "--bind", "127.0.0.1"]);
    s.wait("listening on udp");
    let tasks = format!("/proc/{0}/task/{0}/children", s.child.id());
    let server: libc::pid_t = std::fs::read_to_string(tasks).unwrap().trim().parse().unwrap();
    // SAFETY: kill has no memory preconditions; the server is our supervisor's only child and still runs.
    unsafe { libc::kill(server, libc::SIGTERM) };
    s.wait("Server stopping: termination requested");
    s.wait("the server failed (exit code 143)");
    s.wait("listening on udp");
    s.type_line("quit");
    assert_eq!(s.child.wait().unwrap().code(), Some(0));
    std::fs::remove_dir_all(&dir).unwrap();
}
