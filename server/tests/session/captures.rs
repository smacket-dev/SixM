//! SixM v0.6: moderation screenshots and players' crash reports on a live server with a real asset server (TCP
//! on loopback) and the client runtime against a mock game. A console `screenshot` reaches the player's game,
//! which shows a notice and uploads a JPEG for its one-time ticket; the server keeps it with its details under
//! the retention limits and audits each step. Failures (a game that can't capture, a player who leaves, a second
//! request too soon) are audited too. Crash reports are offered on join only with the player's consent,
//! arrive redacted and are kept. One machine, mock game: not verified play.

use super::*;
use revived_server::captures::{list_client_crashes, list_screenshots, Limits as CaptureLimits, CLIENT_CRASH_DIR, SCREENSHOT_DIR};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::dashboard::audit::{Audit, Outcome, SharedAudit};
use revived_server::scripting::Scripting;
use revived_server::LogLine;
use sixm_lua::{Limits, LuaRuntime};
use sixm_lua_client::captures::CrashConsent;
use sixm_lua_client::{ClientScripts, Feature, MockHost};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Rig {
    dir: PathBuf,
    w: World,
    console: Console<LuaRuntime>,
    s: Scripting,
    audit: SharedAudit,
    log: Vec<String>,
    /// Per client: (world index, events read, runtime, its mock game).
    clients: Vec<(usize, usize, ClientScripts, Rc<RefCell<MockHost>>)>,
    /// Upload answers per client.
    answers: Vec<Vec<u16>>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    fn new(tag: &str, limits: CaptureLimits) -> Self {
        let dir = std::env::temp_dir().join(format!("sixm-captures-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let console = Console::new(Perms::new(RolesConfig::default()), None, &dir);
        let mut w = World::new(Config::default());
        let mut s = Scripting::attach(&mut w.server);
        let audit: SharedAudit = Arc::new(Mutex::new(Audit::new(None)));
        s.audit = Some(audit.clone());
        s.assets = Some(revived_server::assets::Assets::start("127.0.0.1:0".parse().unwrap(), Default::default(), Default::default()).unwrap());
        s.captures = revived_server::captures::Captures::new(&dir, limits);
        Self { dir, w, console, s, audit, log: Vec::new(), clients: Vec::new(), answers: Vec::new() }
    }

    fn join(&mut self, name: &str, crash: Option<(sixm_crash::Reports, CrashConsent)>) -> usize {
        let i = self.w.add(cfg(name, ""));
        let game = Rc::new(RefCell::new(MockHost { player: Some(PlayerState { pos: [1.0, 2.0, 3.0], health: 200, ..Default::default() }), ..Default::default() }));
        let mut rt = ClientScripts::new(Limits::default(), Box::new(game.clone()), None);
        if let Some((r, c)) = crash {
            rt = rt.with_crash_reports(r, c);
        }
        self.clients.push((i, 0, rt, game));
        self.answers.push(Vec::new());
        self.run(12);
        self.clients.len() - 1
    }

    fn id(&self, c: usize) -> u8 {
        self.w.clients[self.clients[c].0].link.player_id().unwrap()
    }

    /// As main.rs runs it, with each client's runtime fed its events and its uploads sent over TCP.
    fn run(&mut self, steps: usize) {
        let addr = self.s.assets.as_ref().unwrap().addr();
        for _ in 0..steps {
            self.w.step(|_, _| Some(PlayerState { pos: [1.0, 2.0, 3.0], health: 200, ..Default::default() }));
            for l in std::mem::take(&mut self.w.server.log) {
                self.s.player_event(&mut self.console, &l);
                match &l {
                    LogLine::Joined { id, name, addr, identifiers, game_host, .. } => self.console.joined(*id, name, &addr.to_string(), identifiers, game_host),
                    LogLine::Left { id, name, .. } => self.console.left(*id, name),
                    _ => {}
                }
            }
            self.log.extend(self.s.pump(&mut self.console, &mut self.w.server, Some(self.w.now / 1000)));
            for (c, (wi, seen, rt, _)) in self.clients.iter_mut().enumerate() {
                let evs: Vec<LinkEvent> = self.w.clients[*wi].events[*seen..].to_vec();
                *seen = self.w.clients[*wi].events.len();
                for e in &evs {
                    rt.on_link_event(e);
                }
                for e in rt.tick(self.w.now / 1000) {
                    self.w.clients[*wi].link.send_event(e);
                }
                for u in rt.take_uploads() {
                    let status = sixm_assets::post(addr, None, &u.path, u.content_type, &u.body, Duration::from_secs(5)).unwrap();
                    self.answers[c].push(status);
                }
            }
            // Uploads land on the asset server's threads; let the next pump see them.
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn audits(&self) -> Vec<(String, String, Outcome, String)> {
        self.audit.lock().unwrap().recent().map(|r| (r.operator.clone(), r.action.clone(), r.outcome, r.detail.clone())).collect()
    }
}

#[test]
fn a_screenshot_reaches_the_dashboard_folder_with_a_notice_and_an_audit_trail() {
    let mut r = Rig::new("shot", CaptureLimits::default());
    let ann = r.join("Ann", None);
    let id = r.id(ann);
    assert_eq!(
        r.console.run(Source::Dashboard("kim", revived_server::dashboard::auth::Role::Moderator), &format!("screenshot {id} \"wall hack\"")),
        [format!("Asking #{id} \"Ann\" for a screenshot; it will be in screenshots/ and on the dashboard.")]
    );
    r.run(20);
    // The player was told, in chat and as a notification.
    let game = r.clients[ann].3.borrow();
    let notice = "[SixM] A server moderator took a screenshot of your screen: wall hack";
    assert!(game.chat.iter().any(|l| l == notice), "{:?}", game.chat);
    assert!(game.notifications.iter().any(|l| l == notice));
    assert_eq!(game.captures, 1);
    drop(game);
    assert_eq!(r.answers[ann], [200]);
    let shots = list_screenshots(&r.dir.join(SCREENSHOT_DIR));
    assert_eq!(shots.len(), 1, "{:?}", r.log);
    let s = &shots[0];
    assert_eq!((s.player.as_str(), s.by.as_str(), s.reason.as_str()), ("Ann", "kim (dashboard)", "wall hack"));
    assert!(s.identifier.starts_with("sixm:"), "{s:?}");
    let jpeg = std::fs::read(r.dir.join(SCREENSHOT_DIR).join(&s.file)).unwrap();
    assert_eq!(&jpeg[..3], &[0xFF, 0xD8, 0xFF]);
    let a = r.audits();
    assert_eq!(a.iter().filter(|x| x.1 == "screenshot" && x.2 == Outcome::Ok).count(), 2, "{a:?}");
    assert!(a[0].3.starts_with(&format!("asked #{id} \"Ann\"")) && a[0].0 == "kim (dashboard)", "{a:?}");
    assert!(a[1].3.contains("kept in screenshots/"), "{a:?}");
    assert!(r.log.iter().any(|l| l.starts_with("screenshot: #") && l.contains("KiB) kept")), "{:?}", r.log);

    // Again at once: refused, one every few seconds per player.
    r.console.run(Source::Console, &format!("screenshot {id}"));
    r.run(4);
    let last = r.audits().pop().unwrap();
    assert_eq!(last.2, Outcome::Failed);
    assert!(last.3.contains("one screenshot every 5 s"), "{last:?}");
    // A wrong ID never reaches the queue.
    assert!(r.console.run(Source::Console, "screenshot 99")[0].starts_with("Error: no player with server ID 99"));
}

#[test]
fn a_game_that_cannot_capture_says_so_and_a_player_who_leaves_ends_the_request() {
    let mut r = Rig::new("fail", CaptureLimits::default());
    let ann = r.join("Ann", None);
    let bob = r.join("Bob", None);
    r.clients[ann].3.borrow_mut().off.insert(Feature::Screenshot, "no capture on this build".into());
    let (a, b) = (r.id(ann), r.id(bob));
    r.console.run(Source::Console, &format!("screenshot {a}"));
    r.run(10);
    let last = r.audits().pop().unwrap();
    assert_eq!((last.1.as_str(), last.2), ("screenshot", Outcome::Failed));
    assert!(last.3.contains("couldn't take it:") && last.3.contains("no capture on this build"), "{last:?}");
    // The notice is shown even when the capture fails: the player knows they were asked.
    assert!(r.clients[ann].3.borrow().chat.iter().any(|l| l.contains("took a screenshot")));

    // Bob's game is cut off and Bob leaves before the picture comes.
    r.console.run(Source::Console, &format!("screenshot {b}"));
    let wi = r.clients[bob].0;
    r.w.clients[wi].cut = true;
    r.run(2);
    r.w.server.drop_player(b, "bye", "test", r.w.now);
    r.run(6);
    let last = r.audits().pop().unwrap();
    assert!(last.3.contains("left before sending it"), "{:?}", r.audits());
    assert!(list_screenshots(&r.dir.join(SCREENSHOT_DIR)).is_empty());
}

#[test]
fn retention_keeps_only_the_newest_screenshots() {
    let mut r = Rig::new("keep", CaptureLimits { keep: 2, ..Default::default() });
    let mut ids = Vec::new();
    for n in ["A1", "A2", "A3"] {
        let c = r.join(n, None);
        ids.push(r.id(c));
    }
    for id in &ids {
        r.console.run(Source::Console, &format!("screenshot {id}"));
        r.run(10);
    }
    let shots = list_screenshots(&r.dir.join(SCREENSHOT_DIR));
    assert_eq!(shots.iter().map(|s| s.player.as_str()).collect::<Vec<_>>(), ["A3", "A2"], "{:?}", r.log);
    assert!(r.log.iter().any(|l| l.contains("1 older removed")), "{:?}", r.log);
}

fn reports(dir: &std::path::Path, tag: &str) -> sixm_crash::Reports {
    let r = sixm_crash::Reports::new(dir.join(format!("client-{tag}")), 10);
    r.write("client", "0.0.91", "panic", "message: index out of range\nloaded from C:\\Users\\Elena\\VODKA\\mods\\sixm.dll\npassword=hunter2 from 25.1.2.3:4000").unwrap();
    r
}

#[test]
fn crash_reports_go_only_with_consent_and_arrive_redacted() {
    let mut r = Rig::new("crash", CaptureLimits::default());
    let dir = r.dir.clone();
    // Consent "ask": told on join, nothing sent until the player says so.
    let asker = r.join("Ask", Some((reports(&dir, "ask"), CrashConsent::Ask)));
    assert!(r.clients[asker].3.borrow().chat.iter().any(|l| l.contains("saved 1 crash report") && l.contains("/sixm_crash send")));
    r.run(6);
    assert!(list_client_crashes(&dir.join(CLIENT_CRASH_DIR)).is_empty());
    assert!(r.clients[asker].2.run_command("/sixm_crash send"));
    r.run(10);
    assert_eq!(r.answers[asker], [200]);
    let kept = list_client_crashes(&dir.join(CLIENT_CRASH_DIR));
    assert_eq!(kept.len(), 1, "{:?}", r.log);
    let text = std::fs::read_to_string(dir.join(CLIENT_CRASH_DIR).join(&kept[0].0)).unwrap();
    assert!(text.contains("from player \"Ask\" (sixm:") && text.contains("message: index out of range"), "{text}");
    for secret in ["Elena", "hunter2", "25.1.2.3"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    assert!(r.audits().iter().any(|a| a.1 == "crash report" && a.2 == Outcome::Ok && a.3.contains("kept in crash-reports/clients/")));
    // Once a session: a second offer gets nothing.
    assert!(r.clients[asker].2.run_command("/sixm_crash send"));
    r.run(4);
    assert!(r.clients[asker].3.borrow().chat.iter().any(|l| l.contains("already offered")));
    assert_eq!(list_client_crashes(&dir.join(CLIENT_CRASH_DIR)).len(), 1);

    // Consent "never": nothing said, nothing sent; "always": sent on join without a word from the player.
    let never = r.join("Never", Some((reports(&dir, "never"), CrashConsent::Never)));
    r.run(6);
    assert!(!r.clients[never].3.borrow().chat.iter().any(|l| l.contains("crash report")));
    assert!(r.answers[never].is_empty());
    let always = r.join("Always", Some((reports(&dir, "always"), CrashConsent::Always)));
    r.run(10);
    assert_eq!(r.answers[always], [200]);
    assert_eq!(list_client_crashes(&dir.join(CLIENT_CRASH_DIR)).len(), 2);
    // The player can delete what's left.
    assert!(r.clients[never].2.run_command("sixm_crash delete"));
    assert!(sixm_crash::Reports::new(dir.join("client-never"), 10).pending().is_empty());
}
