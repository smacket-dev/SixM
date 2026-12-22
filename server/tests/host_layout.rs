#![cfg(unix)]
//! Explicit offline preparation checks and separate owned ordinary startup.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const BIN: &str = env!("CARGO_BIN_EXE_revived-server");
const PRIVATE: &str = "synthetic-layout-private-marker";
const WAIT: Duration = Duration::from_secs(10);

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().canonicalize().unwrap()
            .join(format!("sixm-host-layout-{}-{now}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn config(path: &Path, startup: &str, resources: &str, required: &str) {
    fs::write(path, format!(concat!(
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\ndirectory = \"\"\n",
        "assets = false\nhttp_handlers = false\nhealth_port = 0\ndashboard_port = 0\n",
        "record = \"\"\npassword = \"{}\"\nserver_cfg = \"{}\"\nresources = \"{}\"\nrequired_resource = \"{}\"\n",
    ), PRIVATE, startup, resources, required)).unwrap();
}

fn resource(root: &Path, name: &str, declarations: &str) -> PathBuf {
    let target = root.join("resources").join(name);
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta6'\n{declarations}\n")).unwrap();
    target
}

fn check(cwd: &Path, cfg: &Path, root: &Path) -> Output {
    let o = Command::new(BIN).current_dir(cwd).arg("--check-host-layout").arg(cfg).arg(root).output().unwrap();
    for bytes in [&o.stdout, &o.stderr] {
        let msg = String::from_utf8_lossy(bytes);
        assert!(!msg.contains(PRIVATE));
        assert!(!msg.contains("listening on") && !msg.contains("LAYOUT_FIXTURE_RAN"));
    }
    o
}

fn denied(o: Output, diagnostic: &str) {
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains(diagnostic));
    assert!(o.stdout.is_empty());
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

fn startup(root: &Path, cfg: &Path) {
    let mut running = Running(Command::new(BIN).current_dir(root).arg("--config").arg(cfg)
        .args(["--bind", "127.0.0.1", "--port", "0"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
    let output = running.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(3);
    let pump = std::thread::spawn(move || {
        let mut reader = BufReader::new(output);
        let mut seen = 0;
        loop {
            let mut bytes = Vec::new();
            let Ok(size) = (&mut reader).take(4097).read_until(b'\n', &mut bytes) else { break };
            if size == 0 { break; }
            if size > 4096 || bytes.last() != Some(&b'\n') {
                let _ = tx.try_send(4);
                break;
            }
            let line = String::from_utf8_lossy(&bytes);
            let bit = if line.contains("listening on udp 127.0.0.1:") { 1 }
                else if line.split_ascii_whitespace().last() == Some("LAYOUT_FIXTURE_RAN") { 2 }
                else { 0 };
            if bit != 0 && seen & bit == 0 {
                seen |= bit;
                if tx.try_send(bit).is_err() { break; }
            }
        }
    });
    let deadline = Instant::now() + WAIT;
    let mut seen = 0;
    while seen != 3 {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "owned resource or server readiness was not observed");
        let bit = rx.recv_timeout(left).expect("owned resource and server readiness");
        assert!(matches!(bit, 1 | 2), "oversized or incomplete owned log line");
        seen |= bit;
    }
    writeln!(running.0.stdin.as_mut().unwrap(), "quit").unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(status) = running.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    pump.join().unwrap();
}

#[test]
fn checks_explicit_working_root_and_manifest_graph_without_running_startup() {
    let scratch = Scratch::new();
    let from = scratch.0.join("caller");
    let host = scratch.0.join("intended-host");
    let wrong = scratch.0.join("wrong-host");
    let imported = scratch.0.join(PRIVATE);
    for d in [&from, &host, &wrong, &imported] { fs::create_dir(d).unwrap(); }
    let cfg = imported.join("host.toml");
    config(&cfg, "startup.cfg", "resources", "expected");
    assert!(Command::new(BIN).current_dir(&from).arg("--check-config").arg(&cfg).output().unwrap().status.success());
    denied(check(&from, &cfg, &wrong), "declared server_cfg was not found");
    denied(check(&from, &cfg, &host), "declared server_cfg was not found");

    let recipe = host.join("startup.cfg");
    fs::write(&recipe, b"\xff").unwrap(); // readable, deliberately not a command recipe
    denied(check(&from, &cfg, &host), "declared resources folder was not found");
    resource(&host, "decoy", "");
    denied(check(&from, &cfg, &host), "required_resource was not found");
    let selected = resource(&host, "expected", "dependency 'dep'\nserver_script 'entry.lua'");
    let script = selected.join("entry.lua");
    fs::write(&script, concat!(
        "if SaveResourceFile(GetCurrentResourceName(), 'ran.txt', 'ready', 5) then\n",
        "    print('LAYOUT_FIXTURE_RAN')\nend\n",
    )).unwrap();
    denied(check(&from, &cfg, &host), "blocked by manifest or dependency");
    resource(&host, "dep", "");
    let status = check(&from, &cfg, &host);
    assert!(status.status.success());
    assert!(String::from_utf8_lossy(&status.stdout).contains("startup not tested"));
    assert_eq!(fs::read(&recipe).unwrap(), b"\xff");
    assert!(!selected.join("ran.txt").exists());
    assert!(!host.join("sixm-kvp").exists() && !host.join("crash-reports").exists());

    let disabled = imported.join("disabled.toml");
    config(&disabled, "", "resources", "expected");
    denied(check(&from, &disabled, &host), "cannot start with server_cfg or resources disabled");
    config(&disabled, "startup.cfg", "", "expected");
    denied(check(&from, &disabled, &host), "cannot start with server_cfg or resources disabled");

    // Separately replace the unread command file with an ordinary legitimate startup recipe,
    // and show the existing real required-resource gate waits for the same exact resource.
    fs::write(&recipe, "exec authored.cfg\n").unwrap();
    fs::write(host.join("authored.cfg"), "ensure expected\n").unwrap();
    assert!(check(&from, &cfg, &host).status.success());
    assert!(!selected.join("ran.txt").exists());
    startup(&host, &cfg);
    assert_eq!(fs::read(selected.join("ran.txt")).unwrap(), b"ready");
}

#[test]
fn all_required_declarations_must_pass_the_static_layout_check() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    let cfg = root.join("host.toml");
    config(&cfg, "startup.cfg", "resources", "");
    let mut text = fs::read_to_string(&cfg).unwrap();
    text.push_str("required_resources = \"fixture-base, fixture-other\"\n");
    fs::write(&cfg, text).unwrap();
    let recipe = root.join("startup.cfg");
    fs::write(&recipe, b"\xff").unwrap(); // open only; not a valid startup command file
    resource(root, "fixture-base", "");
    resource(root, "fixture-decoy", "");
    let checked = || {
        let result = check(root, &cfg, root);
        for bytes in [&result.stdout, &result.stderr] {
            let result = String::from_utf8_lossy(bytes);
            assert!(!result.contains("fixture-base") && !result.contains("fixture-other"));
        }
        result
    };
    denied(checked(), "a required resource was not found");
    let other = resource(root, "fixture-other", "dependency 'fixture-dep'\nserver_script 'entry.lua'");
    fs::write(other.join("entry.lua"), "print('LAYOUT_FIXTURE_RAN')\n").unwrap();
    denied(checked(), "a required resource is blocked");
    resource(root, "fixture-dep", "");
    let status = checked();
    assert!(status.status.success());
    assert!(String::from_utf8_lossy(&status.stdout).contains("startup not tested"));
    assert_eq!(fs::read(recipe).unwrap(), b"\xff");
    assert!(!root.join("sixm-kvp").exists());
}

#[test]
fn rejects_unsupported_links_globs_and_path_escape_without_redefining_normal_discovery() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    let cfg = root.join("setup.toml");
    fs::write(root.join("startup.cfg"), "ensure expected\n").unwrap();
    config(&cfg, "startup.cfg", "resources", "expected");
    let selected = resource(root, "expected", "server_scripts { '*.lua' }");
    fs::write(selected.join("entry.lua"), "return\n").unwrap();
    assert_eq!(sixm_resources::discover(&root.join("resources")).activation_plan().order, ["expected"]);
    denied(check(root, &cfg, root), "does not support links or manifest globs");

    resource(root, "expected", "server_script 'alias.lua'");
    symlink("entry.lua", selected.join("alias.lua")).unwrap();
    assert_eq!(sixm_resources::discover(&root.join("resources")).activation_plan().order, ["expected"]);
    denied(check(root, &cfg, root), "does not support links or manifest globs");
    resource(root, "expected", "server_script 'entry.lua'");
    assert!(check(root, &cfg, root).status.success());

    let linked_cfg = root.join("linked.toml");
    symlink(&cfg, &linked_cfg).unwrap();
    denied(check(root, &linked_cfg, root), "does not support symbolic links");
    let linked_recipe = root.join("linked.cfg");
    symlink(root.join("startup.cfg"), &linked_recipe).unwrap();
    config(&cfg, "linked.cfg", "resources", "expected");
    denied(check(root, &cfg, root), "does not support symbolic links");
    for illegal in ["../startup.cfg", "/startup.cfg", "a//startup.cfg"] {
        config(&cfg, illegal, "resources", "expected");
        denied(check(root, &cfg, root), "plain relative config references");
    }
    let combined = Command::new(BIN).current_dir(root)
        .args(["--supervise", "--check-host-layout"]).arg(&cfg).arg(root).output().unwrap();
    assert_eq!(combined.status.code(), Some(2));
}

#[test]
fn caps_config_input_and_resource_category_enumeration_before_reporting_a_plan() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    let cfg = root.join("setup.toml");
    fs::write(&cfg, vec![b' '; 65537]).unwrap();
    denied(check(root, &cfg, root), "exceeds 64 KiB");
    fs::write(root.join("startup.cfg"), b"").unwrap();
    config(&cfg, "startup.cfg", "resources", "expected");
    resource(root, "expected", "");
    let resources = root.join("resources");
    let deep = (0..9).fold(resources.clone(), |p, i| p.join(format!("[depth-{i}]")));
    fs::create_dir_all(&deep).unwrap();
    denied(check(root, &cfg, root), "exceeded a layout scan budget");
    fs::remove_dir_all(resources.join("[depth-0]")).unwrap();
    for i in 0..4096 { fs::write(resources.join(format!("entry-{i}")), b"").unwrap(); }
    denied(check(root, &cfg, root), "exceeded a layout scan budget");
}
