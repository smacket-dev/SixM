//! SixM: the real server binary with a remote console, `+` commands and archived convars, over a real socket.

use std::io::{BufRead, BufReader, Write};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PASSWORD: &str = "Blue-Heron7-crate";

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sixm-rcon-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Running {
    child: Child,
    port: u16,
    log: Arc<Mutex<String>>,
}

impl Running {
    fn start(dir: &Path, args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_revived-server"))
            .args(["--bind", "127.0.0.1", "--port", "0"])
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let log: Arc<Mutex<String>> = Arc::default();
        let (out, to) = (child.stdout.take().unwrap(), log.clone());
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                *to.lock().unwrap() += &format!("{l}\n");
            }
        });
        let mut s = Self { child, port: 0, log };
        s.wait("listening on udp");
        let text = s.text();
        let line = text.lines().find(|l| l.contains("listening on udp")).unwrap();
        s.port = line.split("127.0.0.1:").nth(1).unwrap().chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap();
        s
    }

    fn text(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    fn wait(&self, what: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while !self.text().contains(what) {
            assert!(Instant::now() < end, "no {what:?} in:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn say(&mut self, line: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    fn quit(mut self) -> String {
        self.say("quit");
        assert!(self.child.wait().unwrap().success());
        std::thread::sleep(Duration::from_millis(100));
        self.text()
    }

    /// The answer, or nothing when none came.
    fn rcon(&self, password: &str, command: &str) -> Option<String> {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_read_timeout(Some(Duration::from_millis(700))).unwrap();
        s.send_to(&[b"\xff\xff\xff\xffrcon ", password.as_bytes(), b" ", command.as_bytes()].concat(), ("127.0.0.1", self.port)).unwrap();
        let mut buf = [0; 2048];
        let n = s.recv(&mut buf).ok()?;
        Some(String::from_utf8(buf[..n].strip_prefix(b"\xff\xff\xff\xffprint ").unwrap().to_vec()).unwrap())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_remote_console_is_off_until_a_password_is_set_and_guessing_locks_out() {
    let dir = folder("guess");
    let mut s = Running::start(&dir, &[]);
    assert_eq!(s.rcon(PASSWORD, "status"), None, "off by default");
    s.say("set rcon_password hunter2");
    s.wait("rcon_password is refused");
    assert_eq!(s.rcon("hunter2", "status"), None, "a weak password turns nothing on");
    s.say(&format!("set rcon_password {PASSWORD}"));
    s.say("set checked 1");
    s.say("checked");
    s.wait("checked = ");

    assert_eq!(s.rcon(PASSWORD, "status").unwrap(), "0 players\n");
    assert_eq!(s.rcon(PASSWORD, "set steam_webApiKey 0123456789abcdef").unwrap(), "\n");
    assert_eq!(s.rcon(PASSWORD, "steam_webApiKey").unwrap(), "steam_webApiKey is set (its value is hidden)\n");
    assert_eq!(s.rcon(PASSWORD, "set motd hidden-value-1").unwrap(), "\n");
    assert!(s.rcon(PASSWORD, "quit").unwrap().starts_with("Error:"));
    assert!(s.rcon(PASSWORD, "set rcon_password Another-Pass77-x").unwrap().starts_with("Error:"));
    for _ in 0..5 {
        assert_eq!(s.rcon("wrong-guess-99", "status").unwrap(), "Invalid password.\n");
    }
    assert_eq!(s.rcon(PASSWORD, "status"), None, "locked out, with the right password too");
    let log = s.quit();
    assert!(log.contains("wrong password from 127.0.0.1; not heard for 60 s"), "{log}");
    assert!(log.contains("rcon: 127.0.0.1: set motd <value hidden>"), "{log}");
    let audit = std::fs::read_to_string(dir.join("sixm-audit.log")).unwrap();
    assert!(audit.contains("remote console\trcon.command\tok\tstatus"), "{audit}");
    assert_eq!(audit.matches("rcon.password\tdenied").count(), 5, "{audit}");
    for secret in [PASSWORD, "hunter2", "wrong-guess-99", "Another-Pass77-x", "hidden-value-1", "0123456789abcdef"] {
        assert!(!log.contains(secret) && !audit.contains(secret), "{secret}:\n{log}\n{audit}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn plus_commands_and_archived_convars_survive_the_supervisors_restart() {
    let dir = folder("plus");
    std::fs::create_dir_all(dir.join("resources/base")).unwrap();
    std::fs::write(dir.join("resources/base/fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(dir.join("resources/base/server.lua"), "RegisterCommand('hello', function() print('hello back') end)\nprint('rcon is ' .. GetConvar('rcon_password', 'not for scripts'))").unwrap();
    std::fs::write(dir.join("resources/base/base.cfg"), "ensure base\n").unwrap();
    std::fs::write(dir.join("sixm-server.toml"), "resources = \"resources\"\n").unwrap();
    std::fs::write(dir.join("server.cfg"), "exec @base/base.cfg\n").unwrap();
    let mut s = Running::start(&dir, &["--supervise", "+set", "rcon_password", PASSWORD, "+set", "sv_hostname", "Drift night", "+exec", "server.cfg"]);
    s.wait("rcon is not for scripts");
    s.wait("the remote console is on, for programs on this machine only");
    assert!(s.rcon(PASSWORD, "hello").unwrap().contains("hello back"));
    assert_eq!(s.rcon(PASSWORD, "sv_hostname").unwrap(), "sv_hostname = \"Drift night\"\n");
    assert_eq!(s.rcon(PASSWORD, "seta motd \"Back again\"").unwrap(), "\n");
    s.say("restart_server 1s testing");
    s.wait("supervisor: planned restart");
    let end = Instant::now() + Duration::from_secs(20);
    // Both: it listens a moment before it answers the remote console.
    while ["listening on udp", "the remote console is on"].iter().any(|l| s.text().matches(l).count() < 2) {
        assert!(Instant::now() < end, "{}", s.text());
        std::thread::sleep(Duration::from_millis(50));
    }
    let text = s.text();
    let line = text.lines().rfind(|l| l.contains("listening on udp")).unwrap();
    s.port = line.split("127.0.0.1:").nth(1).unwrap().chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap();
    assert_eq!(s.rcon(PASSWORD, "motd").unwrap(), "motd = \"Back again\" (archived)\n");
    assert!(s.rcon(PASSWORD, "hello").unwrap().contains("hello back"));
    let log = s.quit();
    assert!(!log.contains(PASSWORD), "{log}");
    assert!(std::fs::read_to_string(dir.join("sixm-convars.cfg")).unwrap().contains("seta motd \"Back again\""));
    std::fs::remove_dir_all(&dir).unwrap();
}
