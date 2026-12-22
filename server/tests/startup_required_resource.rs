//! Exercise the actual startup check using only owned loopback fixtures.
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn write_resource(dir: &Path, name: &str) {
    let resource = dir.join("resources").join(name);
    fs::create_dir_all(&resource).unwrap();
    fs::write(resource.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    fs::write(resource.join("server.lua"), format!("print('{name}-boot')\n")).unwrap();
}

fn boot(dir: &Path, file: &str) -> (Running, mpsc::Receiver<String>) {
    let mut child = Running(Command::new(env!("CARGO_BIN_EXE_revived-server"))
        .current_dir(dir)
        .args(["--config", file])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap());
    let out = child.0.stdout.take().unwrap();
    let (send, recv) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if send.send(line).is_err() {
                break;
            }
        }
    });
    (child, recv)
}

#[test]
fn guarded_stop_keeps_required_dependencies_and_uses_normal_optional_teardown() {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("sixm-guarded-stop-{}-{stamp}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Scratch(path);
    fn line(out: &mpsc::Receiver<String>, needle: &str) {
        let until = Instant::now() + Duration::from_secs(5);
        while let Ok(line) = out.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if line.contains(needle) { return; }
            if Instant::now() >= until { break; }
        }
        panic!("expected owned host line: {needle}");
    }
    fn command(child: &mut Running, out: &mpsc::Receiver<String>, input: &str, expect: &str) {
        writeln!(child.0.stdin.as_mut().unwrap(), "{input}").unwrap();
        line(out, expect);
    }
    for (name, dep) in [
        ("base", None), ("middle", Some("base")), ("required", Some("middle")),
        ("optional", None), ("optional-leaf", Some("optional")),
    ] {
        write_resource(&dir.0, name);
        let folder = dir.0.join("resources").join(name);
        if let Some(dep) = dep {
            use std::fs::OpenOptions;
            writeln!(OpenOptions::new().append(true).open(folder.join("fxmanifest.lua")).unwrap(),
                "dependency '{dep}'").unwrap();
        }
        fs::write(folder.join("server.lua"), format!(
            "AddEventHandler('onResourceStop', function() print('{name}-normal-stop') end)"
        )).unwrap();
    }
    fs::write(dir.0.join("server.cfg"), "ensure required\nensure optional-leaf\n").unwrap();
    let basic = "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\nassets = false\nresources = \"resources\"\nserver_cfg = \"server.cfg\"\n";
    fs::write(dir.0.join("test.toml"), format!("{basic}required_resource = \"required\"\n")).unwrap();
    let (mut child, out) = boot(&dir.0, "test.toml");
    line(&out, "listening on udp 127.0.0.1:");
    for target in ["required", "middle", "base"] {
        command(&mut child, &out, &format!("stop --preserve-required {target}"),
            "console: guarded stop refused: the stop plan includes a required resource");
        command(&mut child, &out, "required-status", "console: required resource: running");
    }
    command(&mut child, &out, "stop --preserve-required [category]", "console: usage: stop --preserve-required <exact-resource>");
    command(&mut child, &out, "stop --preserve-required unknown", "console: guarded stop refused: the selected resource is not running");
    command(&mut child, &out, "stop --preserve-required optional", "console: guarded stop completed");
    line(&out, "optional-leaf-normal-stop");
    line(&out, "optional-normal-stop");
    command(&mut child, &out, "stop --preserve-required optional-leaf", "console: guarded stop refused: the selected resource is not running");
    command(&mut child, &out, "required-status", "console: required resource: running");
    command(&mut child, &out, "stop base", "stopped base");
    command(&mut child, &out, "required-status", "console: required resource: not-running");
    command(&mut child, &out, "stop --preserve-required unknown", "console: guarded stop refused: a required resource is not running");
    fs::write(dir.0.join("default.toml"), basic).unwrap();
    let (mut unconfigured, unconfigured_out) = boot(&dir.0, "default.toml");
    line(&unconfigured_out, "listening on udp 127.0.0.1:");
    command(&mut unconfigured, &unconfigured_out, "stop --preserve-required optional",
        "console: guarded stop refused: required resources are unconfigured");
    for child in [&mut child, &mut unconfigured] {
        writeln!(child.0.stdin.as_mut().unwrap(), "quit").unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < end, "owned host did not quit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn required_resource_checks_actual_running_state_before_ready() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("sixm-startup-resource-{}-{now}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Scratch(path);
    write_resource(&dir.0, "expected");
    write_resource(&dir.0, "decoy");
    let baseline = "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\ndirectory = \"\"\nassets = false\nresources = \"resources\"\nrequired_resource = \"expected\"\n";
    fs::write(dir.0.join("good.toml"), format!("{baseline}server_cfg = \"good.cfg\"\n")).unwrap();
    fs::write(dir.0.join("bad.toml"), format!("{baseline}server_cfg = \"bad.cfg\"\n")).unwrap();
    fs::write(dir.0.join("good.cfg"), "ensure expected\n").unwrap();
    fs::write(dir.0.join("bad.cfg"), "ensure decoy\n").unwrap();

    let (mut child, out) = boot(&dir.0, "bad.toml");
    let mut lines = Vec::new();
    loop {
        match out.recv_timeout(Duration::from_secs(5)) {
            Ok(line) => lines.push(line),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(e) => panic!("startup rejection did not exit: {e}"),
        }
    }
    assert!(lines.iter().any(|line| line.contains("started decoy")));
    assert!(!lines.iter().any(|line| line.contains("listening on udp")));
    let errors = BufReader::new(child.0.stderr.take().unwrap()).lines().collect::<Result<Vec<_>, _>>().unwrap();
    assert!(errors.iter().any(|line| line == "startup check failed: required_resource is not running after server.cfg"));
    assert_eq!(child.0.wait().unwrap().code(), Some(2));

    let static_check = Command::new(env!("CARGO_BIN_EXE_revived-server"))
        .current_dir(&dir.0).args(["--check-config", "bad.toml"]).output().unwrap();
    assert!(static_check.status.success());

    let (mut child, out) = boot(&dir.0, "good.toml");
    let mut saw_resource = false;
    let mut saw_ready = false;
    for _ in 0..32 {
        let line = out.recv_timeout(Duration::from_secs(5)).unwrap();
        if line.contains("listening on udp 127.0.0.1:") {
            saw_ready = true;
            break;
        }
        saw_resource |= line.contains("started expected");
    }
    assert!(saw_resource && saw_ready);
    child.0.stdin.as_mut().unwrap().write_all(b"quit\n").unwrap();
    let mut saw_stop = false;
    for _ in 0..32 {
        let line = out.recv_timeout(Duration::from_secs(5)).unwrap();
        if line.ends_with("stopped") {
            saw_stop = true;
            break;
        }
    }
    assert!(saw_stop);
    assert_eq!(child.0.wait().unwrap().code(), Some(0));
}


#[test]
fn required_resources_refuse_partial_start_even_if_all_are_declared() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("sixm-startup-required-set-{}-{now}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Scratch(path);
    for name in ["fixture-base", "fixture-other", "fixture-decoy"] {
        write_resource(&dir.0, name);
    }
    fs::write(dir.0.join("server.cfg"), "ensure fixture-base\nensure fixture-decoy\n").unwrap();
    fs::write(dir.0.join("test.toml"), concat!(
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\ndirectory = \"\"\nassets = false\n",
        "resources = \"resources\"\nserver_cfg = \"server.cfg\"\n",
        "required_resources = \"fixture-base, fixture-other\"\n",
    )).unwrap();
    let (mut child, out) = boot(&dir.0, "test.toml");
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut lines = Vec::new();
    loop {
        let remaining = deadline.checked_duration_since(Instant::now()).expect("owned startup deadline");
        match out.recv_timeout(remaining) {
            Ok(line) => lines.push(line),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(e) => panic!("owned startup did not finish: {e}"),
        }
    }
    assert!(lines.iter().any(|line| line.contains("started fixture-base")));
    assert!(lines.iter().any(|line| line.contains("started fixture-decoy")));
    assert!(!lines.iter().any(|line| line.contains("started fixture-other") || line.contains("listening on udp")));
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() { break status; }
        assert!(Instant::now() < deadline, "owned host did not exit");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(2));
    let mut error = String::new();
    child.0.stderr.take().unwrap().take(4096).read_to_string(&mut error).unwrap();
    assert_eq!(error.trim_end(), "startup check failed: not all required_resources are running after server.cfg");
}

#[test]
fn localhost_readiness_reports_configured_resources_without_changing_liveness() {
    fn wait_line(out: &mpsc::Receiver<String>, expected: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let line = out.recv_timeout(remaining).expect("owned process did not report expected state");
            if line.contains(expected) { return line; }
            assert!(Instant::now() < deadline, "owned process did not report {expected:?}");
        }
    }

    fn check_stdin(child: &mut Running, out: &mpsc::Receiver<String>, command: &[u8], expected: &str) {
        child.0.stdin.as_mut().unwrap().write_all(command).unwrap();
        let prefix = if expected.starts_with("console: usage") { "console: usage:" } else { "console: required resource" };
        assert_eq!(wait_line(out, prefix), expected);
    }

    fn wait_health(child: &mut Running, address: SocketAddr, expected: Option<bool>, started: usize) {
        let deadline = Instant::now() + Duration::from_secs(6);
        let flag = |body: &str| -> Option<bool> {
            if body.contains("\"required_resource_running\":true") { Some(true) }
            else if body.contains("\"required_resource_running\":false") { Some(false) }
            else { None }
        };
        let mut last = String::new();
        while Instant::now() < deadline {
            assert!(child.0.try_wait().unwrap().is_none(), "owned host exited before health sample");
            if let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(250)) {
                stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
                stream.set_write_timeout(Some(Duration::from_millis(500))).unwrap();
                stream.write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
                let mut bytes = Vec::new();
                stream.take(8193).read_to_end(&mut bytes).unwrap();
                assert!(bytes.len() <= 8192);
                last = String::from_utf8(bytes).unwrap();
                assert!(last.starts_with("HTTP/1.1 200 "), "{last}");
                assert!(last.contains("\"status\":\"ok\""), "{last}");
                assert!(["fixture-expected", "fixture-other", "fixture-decoy"].iter().all(|&name| !last.contains(name)), "{last}");
                let sampled = last.contains(concat!("\"version\":\"", env!("CARGO_PKG_VERSION"), "\""));
                if sampled && last.contains(&format!(",\"started\":{started},")) && flag(&last) == expected {
                    assert!(child.0.try_wait().unwrap().is_none(), "owned host exited during health check");
                    if expected.is_none() { assert!(!last.contains("\"required_resource_running\""), "{last}"); }
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("owned host did not publish status {expected:?} with {started} running resources: {last}");
    }

    fn quit(mut child: Running) {
        child.0.stdin.as_mut().unwrap().write_all(b"quit\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            if let Some(status) = child.0.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("owned host did not quit cleanly before deadline");
    }

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("sixm-startup-health-{}-{now}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Scratch(path);
    for (label, flag, required) in [
        ("singular", "required_resource = \"fixture-expected\"\n", &["fixture-expected"][..]),
        ("plural", "required_resources = \"fixture-other, fixture-expected\"\n",
            &["fixture-other", "fixture-expected"][..]),
        ("default", "", &[][..]),
    ] {
        let case = dir.0.join(label);
        fs::create_dir(&case).unwrap();
        for name in ["fixture-expected", "fixture-other", "fixture-decoy"] {
            write_resource(&case, name);
        }
        fs::write(case.join("server.cfg"), "required-status\nensure fixture-expected\nensure fixture-other\nensure fixture-decoy\n").unwrap();
        // The config intentionally uses 0 to mean disabled. Reserve an OS-assigned loopback
        // port until launch and wait for the owned child's exact listener announcement.
        let lease = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = lease.local_addr().unwrap();
        fs::write(case.join("test.toml"), format!(
            "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\ndirectory = \"\"\nassets = false\n\
             resources = \"resources\"\nserver_cfg = \"server.cfg\"\nhealth_port = {}\n{flag}", address.port()
        )).unwrap();
        drop(lease);
        let (mut child, out) = boot(&case, "test.toml");
        // The shared startup console has no route for the stdin-only command.
        wait_line(&out, "Error: no such command `required-status`.");
        wait_line(&out, &format!("health: http://{address}/health and /metrics (this machine only)"));
        wait_health(&mut child, address, (!required.is_empty()).then_some(true), 3);
        let ready = match label {
            "singular" => "console: required resource: running",
            "plural" => "console: required resources: 1=running 2=running",
            _ => "console: required resources: unconfigured",
        };
        check_stdin(&mut child, &out, b"required-status fixture-private-argument\n", "console: usage: required-status");
        check_stdin(&mut child, &out, b"required-status\n", ready);
        for (index, name) in required.iter().enumerate() {
            child.0.stdin.as_mut().unwrap().write_all(format!("stop {name}\n").as_bytes()).unwrap();
            wait_line(&out, &format!("stopped {name}"));
            let stopped = match (label, index) {
                ("singular", _) => "console: required resource: not-running",
                ("plural", 0) => "console: required resources: 1=not-running 2=running",
                _ => "console: required resources: 1=running 2=not-running",
            };
            check_stdin(&mut child, &out, b"required-status\n", stopped);
            wait_health(&mut child, address, Some(false), 2);
            child.0.stdin.as_mut().unwrap().write_all(format!("ensure {name}\n").as_bytes()).unwrap();
            wait_line(&out, &format!("started {name}"));
            check_stdin(&mut child, &out, b"required-status\n", ready);
            wait_health(&mut child, address, Some(true), 3);
        }
        quit(child);
    }
}
