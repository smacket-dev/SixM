use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(10);
const LIMIT: u64 = 8192;
const PRIMARY: &str = "sixm-server.toml";
const LEGACY: &str = "revived-server.toml";
const PRIVATE_MARKER: &str = "synthetic-config-private-value";

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("sixm-config-discovery-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("could not create fixture directory: {e}"),
            }
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Running(Child);
impl Running {
    fn boot(dir: &Path, extra: &[&str]) -> Self {
        let stdout = File::options().write(true).create_new(true).open(dir.join("stdout.txt")).unwrap();
        let stderr = File::options().write(true).create_new(true).open(dir.join("stderr.txt")).unwrap();
        // Even an unintended fallback cannot bind a non-loopback interface or a fixed port.
        let child = Command::new(env!("CARGO_BIN_EXE_revived-server"))
            .current_dir(dir)
            .args(["--bind", "127.0.0.1", "--port", "0"])
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(stdout)
            .stderr(stderr)
            .spawn().unwrap();
        Self(child)
    }

    fn exit_by(&mut self, deadline: Instant) -> ExitStatus {
        while Instant::now() < deadline {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("server did not exit before the fixture deadline");
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn log(dir: &Path, name: &str) -> String {
    let mut bytes = Vec::new();
    File::open(dir.join(name)).unwrap().take(LIMIT + 1).read_to_end(&mut bytes).unwrap();
    assert!(bytes.len() as u64 <= LIMIT, "fixture log exceeded its bound");
    String::from_utf8(bytes).unwrap()
}

fn fixture_config(dir: &Path, name: &str, players: u8) {
    fs::write(dir.join(name), format!(
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\nhealth_port = 0\ndashboard_port = 0\nassets = false\nmax_players = {players}\n"
    )).unwrap();
}

fn invalid_utf8(dir: &Path, name: &str) {
    let mut bytes = format!("password = \"{PRIVATE_MARKER}\"\n").into_bytes();
    bytes.push(0xff);
    fs::write(dir.join(name), bytes).unwrap();
}

fn expect_refused(dir: &Path, name: &str) {
    let mut child = Running::boot(dir, &[]);
    let status = child.exit_by(Instant::now() + WAIT);
    let out = log(dir, "stdout.txt");
    let err = log(dir, "stderr.txt");
    assert_eq!(status.code(), Some(2));
    assert_eq!(err.trim_end(), format!("{name}: could not read configuration as UTF-8"));
    assert!(!out.contains("listening on udp"));
    assert!(!out.contains(PRIVATE_MARKER) && !err.contains(PRIVATE_MARKER));
    for artifact in ["sixm-server.identity", "sixm-kvp", "crash-reports"] {
        assert!(!dir.join(artifact).exists(), "unreadable config created {artifact}");
    }
}

fn expect_started(dir: &Path, extra: &[&str], players: u8) {
    let mut child = Running::boot(dir, extra);
    let deadline = Instant::now() + WAIT;
    let expected = format!("max {players} players,");
    while Instant::now() < deadline {
        let output = log(dir, "stdout.txt");
        if let Some(ready) = output.split_inclusive('\n').find(|line| line.ends_with('\n') && line.contains("listening on udp 127.0.0.1:")) {
            assert!(ready.contains(&expected), "{ready}");
            child.0.stdin.as_mut().unwrap().write_all(b"quit\n").unwrap();
            assert_eq!(child.exit_by(deadline).code(), Some(0));
            return;
        }
        assert!(child.0.try_wait().unwrap().is_none(), "server exited before readiness: {}", log(dir, "stderr.txt"));
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no loopback readiness line before fixture deadline");
}

#[test]
fn discovered_configs_that_cannot_be_read_never_fall_back() {
    let dir = Scratch::new();
    fixture_config(&dir.0, LEGACY, 12);
    invalid_utf8(&dir.0, PRIMARY);
    expect_refused(&dir.0, PRIMARY);
    // Simulate an explicit operator repair in this owned fixture only.
    fs::rename(dir.0.join(PRIMARY), dir.0.join("damaged.toml")).unwrap();
    fs::remove_file(dir.0.join("stdout.txt")).unwrap();
    fs::remove_file(dir.0.join("stderr.txt")).unwrap();
    expect_started(&dir.0, &[], 12);

    let dir = Scratch::new();
    fixture_config(&dir.0, LEGACY, 12);
    fs::create_dir(dir.0.join(PRIMARY)).unwrap();
    expect_refused(&dir.0, PRIMARY);

    let dir = Scratch::new();
    invalid_utf8(&dir.0, LEGACY);
    expect_refused(&dir.0, LEGACY);
}

#[test]
fn discovery_keeps_legacy_precedence_and_explicit_selection() {
    let dir = Scratch::new();
    fixture_config(&dir.0, LEGACY, 12);
    expect_started(&dir.0, &[], 12);

    let dir = Scratch::new();
    fixture_config(&dir.0, LEGACY, 12);
    fixture_config(&dir.0, PRIMARY, 13);
    expect_started(&dir.0, &[], 13);

    let dir = Scratch::new();
    invalid_utf8(&dir.0, PRIMARY);
    fixture_config(&dir.0, "selected.toml", 14);
    expect_started(&dir.0, &["--config", "selected.toml"], 14);
}

#[cfg(unix)]
#[test]
fn implicit_config_symlinks_can_be_read_but_dangling_links_are_not_absence() {
    use std::os::unix::fs::symlink;

    let dir = Scratch::new();
    fixture_config(&dir.0, LEGACY, 12);
    symlink("missing.toml", dir.0.join(PRIMARY)).unwrap();
    expect_refused(&dir.0, PRIMARY);

    let dir = Scratch::new();
    fixture_config(&dir.0, LEGACY, 12);
    fixture_config(&dir.0, "target.toml", 15);
    symlink("target.toml", dir.0.join(PRIMARY)).unwrap();
    expect_started(&dir.0, &[], 15);
}
