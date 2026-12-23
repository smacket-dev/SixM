//! SixM v0.6: the dashboard's Setup, Settings and Backups pages with the real server program: a fresh server is set up
//! from `--setup`, backed up, changed and restored through a restart.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_revived-server");
const HOST_PW: &str = "host password 123";
const MOD_PW: &str = "moderator password 9";

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sixm-manage-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Running {
    child: Child,
    lines: mpsc::Receiver<String>,
    seen: Vec<String>,
    port: u16,
}

impl Running {
    fn start(dir: &Path, args: &[&str], port: u16) -> Self {
        let mut child = Command::new(EXE).args(args).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || BufReader::new(out).lines().map_while(Result::ok).try_for_each(|l| tx.send(l)));
        Self { child, lines, seen: Vec::new(), port }
    }

    /// Reads on until a line holds `text`, and returns it.
    fn wait(&mut self, text: &str) -> String {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            match self.lines.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(l) => {
                    self.seen.push(l.clone());
                    if l.contains(text) {
                        return l;
                    }
                }
                Err(e) => panic!("no {text:?} ({e}) in:\n{}", self.seen.join("\n")),
            }
        }
    }

    fn quit(mut self) -> String {
        writeln!(self.child.stdin.as_mut().unwrap(), "quit").unwrap();
        assert_eq!(self.child.wait().unwrap().code(), Some(0));
        self.seen.extend(self.lines.iter());
        self.seen.join("\n")
    }

    /// One request as the page sends it: (status, headers and body).
    fn http(&self, method: &str, path: &str, who: Option<&(String, String)>, body: &str) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let p = self.port;
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nOrigin: http://127.0.0.1:{p}\r\nX-SixM-Dashboard: 1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n", body.len());
        if let Some((cookie, csrf)) = who {
            head.push_str(&format!("Cookie: {cookie}\r\nX-CSRF-Token: {csrf}\r\n"));
        }
        s.write_all(format!("{head}\r\n{body}").as_bytes()).unwrap();
        let mut answer = String::new();
        s.read_to_string(&mut answer).unwrap();
        (answer.split(' ').nth(1).unwrap().parse().unwrap(), answer)
    }

    fn sign_in(&self, path: &str, body: &str) -> (String, String) {
        let (status, a) = self.http("POST", path, None, body);
        assert_eq!(status, 200, "{a}");
        let cookie = a.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().to_string();
        (cookie, field(&a, "csrf"))
    }

    /// Waits until no backup job runs, and returns the page's data.
    fn backups(&self, who: &(String, String)) -> String {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let (status, a) = self.http("GET", "/api/backups", Some(who), "");
            assert!(status == 200 && Instant::now() < until, "{a}");
            if a.contains("\"busy\":null") {
                return a;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn field(text: &str, key: &str) -> String {
    text.split(&format!("\"{key}\":\"")).nth(1).unwrap_or_else(|| panic!("no {key} in {text}")).split('"').next().unwrap().into()
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// A config that leaves the machine's usual ports alone.
fn config(dir: &Path) -> u16 {
    let port = free_port();
    std::fs::write(dir.join("sixm-server.toml"), format!("# mine\nport = 0\nbind = \"127.0.0.1\"\nassets = false\ndashboard_port = {port}\n")).unwrap();
    port
}

#[test]
fn a_fresh_server_is_set_up_edited_backed_up_and_restored() {
    let dir = folder("all");
    let port = config(&dir);
    let mut s = Running::start(&dir, &["--supervise", "--setup"], port);
    s.wait("setup: the dashboard is already on");
    let pin: String = s.wait("dashboard: setup PIN ").split("setup PIN ").nth(1).unwrap().chars().take(8).collect();
    let alex = s.sign_in("/api/setup", &format!("pin={pin}&name=alex&password={}", enc(HOST_PW)));

    // The wizard.
    let (_, w) = s.http("GET", "/api/wizard", Some(&alex), "");
    assert!(w.contains("\"fresh\":true") && w.contains("\"supervised\":true"), "{w}");
    let answers = format!("base={}&name=Vice+Nights&password_mode=new&password=hunter2&max_players=8&lobby=local&stock=chat,spawnmanager&template=freeroam", field(&w, "base"));
    let (status, a) = s.http("POST", "/api/wizard/apply", Some(&alex), &answers);
    assert!(status == 200 && a.contains("\"saved\":true"), "{a}");
    assert!(read(&dir, "sixm-server.toml").starts_with("# mine\nport = 0\n"));
    let (_, a) = s.http("GET", "/api/wizard", Some(&alex), "");
    assert!(a.contains("\"restart_needed\":true"), "{a}");
    let restart = |s: &mut Running, who: &(String, String)| {
        let (status, a) = s.http("POST", "/api/restart", Some(who), "delay=0&reason=New+settings");
        assert!(status == 200 && a.contains("\"ok\":true"), "{a}");
        s.wait("starting the server again");
        s.wait("dashboard: http://");
        s.sign_in("/api/login", &format!("name=alex&password={}", enc(HOST_PW)))
    };
    let alex = restart(&mut s, &alex);
    for started in ["started chat", "started spawnmanager", "started freeroam", "max 8 players, password on"] {
        assert!(s.seen.iter().any(|l| l.contains(started)), "{started}: {:#?}", s.seen);
    }

    // A bad edit is refused, and a moderator is refused everything.
    let (_, page) = s.http("GET", "/api/settings?file=config", Some(&alex), "");
    assert!(!page.contains("hunter2"), "{page}");
    let before = read(&dir, "sixm-server.toml");
    let bad = before.replace("\"hunter2\"", "\"<hidden 1>\"") + "port = many\n";
    let (_, a) = s.http("POST", "/api/settings/save", Some(&alex), &format!("file=config&base={}&text={}", field(&page, "base"), enc(&bad)));
    assert!(a.contains("\"saved\":false") && a.contains("not a valid number"), "{a}");
    assert_eq!(read(&dir, "sixm-server.toml"), before);
    let (status, _) = s.http("POST", "/api/operators/put", Some(&alex), &format!("name=kim&role=moderator&password={}", enc(MOD_PW)));
    assert_eq!(status, 200);
    let kim = s.sign_in("/api/login", &format!("name=kim&password={}", enc(MOD_PW)));
    for (method, path) in [("GET", "/api/wizard"), ("GET", "/api/backups"), ("POST", "/api/backups/make"), ("POST", "/api/settings/save"), ("POST", "/api/restart")] {
        assert_eq!(s.http(method, path, Some(&kim), "file=config&delay=0").0, 403, "{path}");
    }

    // Back up, change everything, restore.
    assert_eq!(s.http("POST", "/api/backups/make", Some(&alex), "").0, 200);
    let file = field(&s.backups(&alex), "file");
    let key = std::fs::read(dir.join("sixm-server.key")).unwrap();
    std::fs::write(dir.join("resources/freeroam/server.lua"), "print('changed')\n").unwrap();
    std::fs::write(dir.join("server.cfg"), "ensure chat\n").unwrap();
    assert_eq!(s.http("POST", "/api/backups/restore", Some(&alex), &format!("file={file}&parts=config,resources,bans,kvp")).0, 200);
    let a = s.backups(&alex);
    assert!(a.contains("\"pending\":{") && a.contains("is checked and ready"), "{a}");
    assert_eq!(read(&dir, "server.cfg"), "ensure chat\n", "nothing changes under a running server");
    let alex = restart(&mut s, &alex);
    assert!(s.seen.iter().any(|l| l.starts_with("backups: Restored config, resources, bans, kvp from ")), "{:#?}", s.seen);
    assert!(read(&dir, "server.cfg").contains("ensure freeroam") && !read(&dir, "resources/freeroam/server.lua").contains("changed"));
    assert_eq!(std::fs::read(dir.join("sixm-server.key")).unwrap(), key);
    let a = s.backups(&alex);
    assert!(a.contains("before-restore") && a.contains("\"pending\":null") && a.contains("Restored config"), "{a}");

    let out = s.quit();
    let audit = read(&dir, "sixm-audit.log");
    for l in ["\talex\tsetup.apply\tok\t", "\tkim\tbackup.make\tdenied\t", "\talex\tbackup.restore\tok\t", "\talex\tbackup.restored\tok\t"] {
        assert!(audit.contains(l), "{l} not in {audit}");
    }
    assert!(!out.contains("hunter2") && !audit.contains("hunter2"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_restore_that_was_cut_short_is_finished_before_the_server_reads_anything() {
    let dir = folder("cut");
    let port = config(&dir);
    // As a start leaves it that was killed between two renames: server.cfg moved aside, the restored one not in yet.
    let text = read(&dir, "sixm-server.toml");
    std::fs::write(dir.join("sixm-server.toml"), text + "server_cfg = \"server.cfg\"\n").unwrap();
    for (f, t) in [
        ("plan.txt", "sixm-restore 1\narchive a.zip\nby alex\nconfig sixm-server.toml\nparts config\nitem new server.cfg\n"),
        ("begun.txt", "drop"),
        ("old/0", "set which \"before\"\n"),
        ("new/0", "set which \"restored\"\n"),
    ] {
        let p = dir.join("sixm-restore").join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    }
    let mut s = Running::start(&dir, &[], port);
    s.wait("backups: Restored config from a.zip.");
    s.wait("listening on udp");
    assert_eq!(read(&dir, "server.cfg"), "set which \"restored\"\n");
    assert!(!dir.join("sixm-restore").exists());
    // Not supervised: the page can say so.
    s.quit();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn scheduled_backups_run_without_the_dashboard() {
    let dir = folder("schedule");
    config(&dir);
    let text = read(&dir, "sixm-server.toml").replace("dashboard_port", "#dashboard_port");
    std::fs::write(dir.join("sixm-server.toml"), text + "backup_hours = 24\n").unwrap();
    let mut s = Running::start(&dir, &[], 0);
    s.wait("backups: every 24 hours");
    let made = s.wait("-scheduled.zip made");
    assert!(made.contains("keep it private"), "{made}");
    s.quit();
    // The interval counts from that one, also after a restart.
    let mut s = Running::start(&dir, &[], 0);
    s.wait("listening on udp");
    std::thread::sleep(Duration::from_millis(300));
    s.quit();
    assert_eq!(std::fs::read_dir(dir.join("sixm-backups")).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}
