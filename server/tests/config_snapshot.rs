//! Exercise the actual dedicated-server offline operator workflow.
use std::{fs, path::{Path, PathBuf}, process::{Command, Output}, time::{SystemTime, UNIX_EPOCH}};

const SOURCE_MARKER: &str = "synthetic-private-config-marker";
const SNAPSHOT: &str = "sixm-server.snapshot.toml";
const CONFIG: &str = "sixm-server.toml";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().canonicalize().unwrap();
        let path = base.join(format!("sixm-config-snapshot-{}-{now}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli(dir: &Path, action: &str, input: &Path, dest: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_revived-server"))
        .current_dir(dir).arg(action).arg(input).arg(dest).output().unwrap()
}

fn assert_private_diagnostics(o: &Output) {
    for s in [&o.stdout, &o.stderr] {
        let text = String::from_utf8_lossy(s);
        assert!(!text.contains(SOURCE_MARKER));
        assert!(!text.contains("bind =") && !text.contains("password ="));
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{io::{BufRead, BufReader, Write}, os::unix::fs::{MetadataExt, symlink}, process::{Child, Stdio},
        sync::mpsc, time::{Duration, Instant}};

    const WAIT: Duration = Duration::from_secs(10);

    fn one(dir: &Path, filename: &str) {
        let names: Vec<_> = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names, [filename]);
        let d = fs::metadata(dir).unwrap();
        let f = fs::metadata(dir.join(filename)).unwrap();
        assert_eq!(d.mode() & 0o7777, 0o700);
        assert_eq!(f.mode() & 0o7777, 0o600);
        assert!(f.is_file() && f.uid() == d.uid() && f.nlink() == 1);
    }

    struct Running(Child);
    impl Drop for Running {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(None)) {
                let _ = self.0.kill();
                let deadline = Instant::now() + WAIT;
                while Instant::now() < deadline && matches!(self.0.try_wait(), Ok(None)) {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    #[test]
    fn offline_private_round_trip_preserves_exact_static_config_and_defaults() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let source = root.join(format!("{SOURCE_MARKER}.toml"));
        // Bounded local-only config with advanced fields, a synthetic secret and CRLF that must
        // be copied exactly. Its defaults remain intact because no serializer rewrites it.
        let bytes = format!(concat!(
            "# private operator comment\r\n",
            "bind = \"127.0.0.1\"\r\nport = 0\r\n",
            "lobby = \"local\"\r\ndirectory = \"\"\r\nassets = false\r\n",
            "health_port = 0\r\ndashboard_port = 0\r\nhttp_handlers = false\r\n",
            "max_players = 7\r\nqueue_size = 4\r\ndeferral_timeout = 12\r\n",
            "state_bag_strict = true\r\npassword = \"{}\"\r\n",
        ), SOURCE_MARKER);
        assert!(revived_server::Config::parse(&bytes).is_ok());
        fs::write(&source, bytes.as_bytes()).unwrap();
        let backup_dir = root.join("backup");
        let recovered = root.join("recovered");
        let out = cli(root, "--snapshot-config", &source, &backup_dir);
        assert!(out.status.success(), "snapshot refused a valid owned fixture");
        assert_private_diagnostics(&out);
        one(&backup_dir, SNAPSHOT);
        let snapshot = backup_dir.join(SNAPSHOT);
        assert_eq!(fs::read(&snapshot).unwrap(), bytes.as_bytes());

        let out = cli(root, "--restore-config", &snapshot, &recovered);
        assert!(out.status.success(), "restore refused a valid owned fixture");
        assert_private_diagnostics(&out);
        one(&recovered, CONFIG);
        let restored = recovered.join(CONFIG);
        assert_eq!(fs::read(&source).unwrap(), bytes.as_bytes());
        assert_eq!(fs::read(&snapshot).unwrap(), bytes.as_bytes());
        assert_eq!(fs::read(&restored).unwrap(), bytes.as_bytes());

        let check = Command::new(env!("CARGO_BIN_EXE_revived-server"))
            .args(["--check-config"]).arg(&restored).output().unwrap();
        assert!(check.status.success());
        assert_private_diagnostics(&check);
        let opts = Command::new(env!("CARGO_BIN_EXE_revived-server"))
            .current_dir(&recovered)
            // Config discovery still reads the conventional filename, but explicit test overrides
            // independently force IPv4 loopback and an ephemeral port.
            .args(["--bind", "127.0.0.1", "--port", "0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn().unwrap();
        let mut child = Running(opts);
        let stdout = child.0.stdout.take().unwrap();
        let (send, recv) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut ready = false;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if !ready && line.contains("listening on udp 127.0.0.1:") && line.contains("max 7 players") {
                    let _ = send.send(());
                    ready = true;
                }
            }
        });
        recv.recv_timeout(WAIT).unwrap();
        writeln!(child.0.stdin.as_mut().unwrap(), "quit").unwrap();
        let end = Instant::now() + WAIT;
        loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < end, "test child did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fs::read(&restored).unwrap(), bytes.as_bytes());

        let empty = root.join("empty.toml");
        fs::write(&empty, b"").unwrap();
        let defaults = root.join("defaults");
        let out = cli(root, "--snapshot-config", &empty, &defaults);
        assert!(out.status.success());
        one(&defaults, SNAPSHOT);
        let out_dir = root.join("restored-defaults");
        let out = cli(root, "--restore-config", &defaults.join(SNAPSHOT), &out_dir);
        assert!(out.status.success());
        one(&out_dir, CONFIG);
        assert!(fs::read(out_dir.join(CONFIG)).unwrap().is_empty());

        let references = root.join("unresolved-references.toml");
        let exact = b"server_cfg = \"uncreated-server.cfg\"\nresources = \"uncreated-resources\"\n";
        fs::write(&references, exact).unwrap();
        let staged_refs = root.join("staged-references");
        assert!(cli(root, "--snapshot-config", &references, &staged_refs).status.success());
        let restore_refs = root.join("restored-references");
        assert!(cli(root, "--restore-config", &staged_refs.join(SNAPSHOT), &restore_refs).status.success());
        one(&restore_refs, CONFIG);
        assert_eq!(fs::read(restore_refs.join(CONFIG)).unwrap(), exact);
        assert!(!root.join("uncreated-server.cfg").exists());
        assert!(!restore_refs.join("uncreated-resources").exists());
    }

    #[test]
    fn invalid_links_and_occupied_destinations_never_publish_or_mutate() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let valid = root.join("valid.toml");
        let invalid = root.join(format!("{SOURCE_MARKER}.toml"));
        let large = root.join("large.toml");
        fs::write(&valid, b"max_players = 3\n").unwrap();
        fs::write(&invalid, format!("lobby = \"{SOURCE_MARKER}\"\n")).unwrap();
        fs::write(&large, vec![b' '; 65537]).unwrap();
        let link = root.join("linked.toml");
        symlink(&valid, &link).unwrap();
        let aliased = root.join("second-name.toml");
        fs::hard_link(&valid, &aliased).unwrap();
        let not_created = root.join("should-not-exist");
        for file in [&invalid, &large, &link, &aliased, &valid] {
            for action in ["--snapshot-config", "--restore-config"] {
                let out = cli(root, action, file, &not_created);
                assert!(!out.status.success());
                assert_private_diagnostics(&out);
                assert!(fs::symlink_metadata(&not_created).is_err());
            }
        }
        assert_eq!(fs::read(&aliased).unwrap(), b"max_players = 3\n");
        fs::remove_file(aliased).unwrap();

        let occupied = root.join("occupied");
        fs::create_dir(&occupied).unwrap();
        fs::write(occupied.join(CONFIG), b"must stay").unwrap();
        let occupied_link = root.join("occupied-link");
        symlink(&occupied, &occupied_link).unwrap();
        let dangling = root.join("dangling-output");
        symlink(root.join("missing-target"), &dangling).unwrap();
        for dest in [&occupied, &occupied_link, &dangling, &occupied_link.join("child")] {
            let out = cli(root, "--restore-config", &valid, dest);
            assert!(!out.status.success());
            assert_private_diagnostics(&out);
        }
        assert_eq!(fs::read(occupied.join(CONFIG)).unwrap(), b"must stay");
        assert!(!occupied.join("child").exists());
        assert!(fs::symlink_metadata(dangling).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(valid).unwrap(), b"max_players = 3\n");
    }

    #[test]
    fn restrictive_umask_aborts_without_an_output_artifact() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let source = root.join("valid.toml");
        let dest = root.join("stricter");
        fs::write(&source, b"max_players = 3\n").unwrap();
        // Under this umask an exclusive directory can be created, but not at the
        // required mode. The child must not relax the umask or leave that empty dir.
        let out = Command::new("sh").current_dir(root)
            .args(["-c", "umask 0777; exec \"$@\"", "sixm-test", env!("CARGO_BIN_EXE_revived-server"), "--snapshot-config"])
            .arg(&source).arg(&dest).output().unwrap();
        assert!(!out.status.success());
        assert!(fs::symlink_metadata(dest).is_err());
        assert_eq!(fs::read(source).unwrap(), b"max_players = 3\n");
    }
}

#[cfg(not(unix))]
#[test]
fn unsupported_platform_creates_no_output() {
    let scratch = Scratch::new();
    let source = scratch.0.join(CONFIG);
    let dest = scratch.0.join("absent");
    fs::write(&source, b"max_players = 3\n").unwrap();
    let out = cli(&scratch.0, "--snapshot-config", &source, &dest);
    assert!(!out.status.success());
    assert_private_diagnostics(&out);
    assert!(!dest.exists());
    assert!(!scratch.0.join(SNAPSHOT).exists());
}
