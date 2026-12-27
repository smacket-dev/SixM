//! SixM v0.6: the stock in-game admin menu (resources/[sixm]/adminmenu) on a live server. The server checks every
//! request against the access list (the roles' `adminmenu.*` objects): a player can't open it or act, a moderator
//! warns, freezes, kicks and bans but can't heal, bring, noclip or change the world, an admin can. Every request,
//! allowed or refused, is one audit record. A teleport or noclip through the menu doesn't trip the cheat checks,
//! the same jump without the menu does.

use super::*;
use revived_net::netevent::ClientEvents;
use revived_net::proto::netevent::Arg;
use revived_net::proto::{flags, BagId};
use revived_server::config::perms::{Perms, Role, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::dashboard::audit::{Audit, Outcome, SharedAudit};
use revived_server::scripting::Scripting;
use revived_server::LogLine;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// Clients 0 Pat (player), 1 Mo (moderator), 2 Ada (admin), each on its own spot, following the server's health.
struct Host {
    _dir: Fixture,
    w: World,
    console: Console<LuaRuntime>,
    s: Scripting,
    audit: SharedAudit,
    log: Vec<String>,
    /// Per client: where it is, its health and life as its game shows them, and the last event it read.
    pos: Vec<[f64; 3]>,
    health: Vec<(u8, bool, usize)>,
}

const PAT: usize = 0;
const MO: usize = 1;
const ADA: usize = 2;

impl Host {
    fn boot(tag: &str) -> Self {
        let dir = Fixture(std::env::temp_dir().join(format!("sixm-adminmenu-{tag}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        let root = dir.0.join("resources");
        copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources/[sixm]/adminmenu"), &root.join("[sixm]/adminmenu"));
        // Warnings wait for the disk, which other tests keep busy.
        let mut rt = LuaRuntime::new(&root, Limits { call: std::time::Duration::from_secs(2), ..Limits::default() });
        rt.set_kvp_dir(Some(dir.0.join("sixm-kvp")));
        let m = Manager::new(&root, rt);
        let mut roles = RolesConfig::default();
        roles.named.insert("mo".into(), Role::Moderator);
        roles.named.insert("ada".into(), Role::Admin);
        let mut console = Console::new(Perms::new(roles), Some(m), &dir.0);
        for line in revived_server::config::perms::STOCK_ACES {
            console.run(Source::Console, line);
        }
        assert_eq!(console.run(Source::Console, "ensure adminmenu"), ["started adminmenu"]);
        let mut w = World::new(Config::default());
        w.server.set_access(console.access.clone());
        let mut s = Scripting::attach(&mut w.server);
        let audit: SharedAudit = Arc::new(Mutex::new(Audit::new(None)));
        s.audit = Some(audit.clone());
        for n in ["Pat", "Mo", "Ada"] {
            w.add(cfg(n, ""));
        }
        let mut h = Self { _dir: dir, w, console, s, audit, log: Vec::new(), pos: vec![[0.0, 0.0, 10.0], [50.0, 0.0, 10.0], [100.0, 0.0, 10.0]], health: vec![(200, false, 0); 3] };
        h.run(12);
        h
    }

    fn id(&self, c: usize) -> u8 {
        self.w.clients[c].link.player_id().unwrap()
    }

    /// One pass as main.rs runs it: the world, joins and leaves through the console, scripts, kicks.
    fn run(&mut self, steps: usize) {
        for _ in 0..steps {
            for ci in 0..self.w.clients.len() {
                let me = self.w.clients[ci].link.player_id();
                let (mut hp, mut dead, read) = self.health[ci];
                let mut applied = None;
                for e in &self.w.clients[ci].events[read..] {
                    match e {
                        LinkEvent::Event(Event::Health { id, health, rev, .. }) if Some(*id) == me => {
                            hp = *health;
                            applied = Some(*rev);
                        }
                        LinkEvent::Event(Event::Respawn { id, .. }) if Some(*id) == me => dead = false,
                        _ => {}
                    }
                }
                self.health[ci] = (hp, dead, self.w.clients[ci].events.len());
                if let Some(rev) = applied {
                    self.w.clients[ci].link.health_applied(rev);
                }
            }
            let pos = self.pos.clone();
            let health = self.health.clone();
            self.w.step(move |ci, _| {
                let (hp, dead, _) = health[ci];
                let mut s = PlayerState { pos: pos[ci], health: if dead { 0 } else { hp }, ..Default::default() };
                s.set(flags::DEAD, dead);
                Some(s)
            });
            for l in std::mem::take(&mut self.w.server.log) {
                self.s.player_event(&mut self.console, &l);
                match &l {
                    LogLine::Joined { id, name, addr, identifiers, game_host, .. } => self.console.joined(*id, name, &addr.to_string(), identifiers, game_host),
                    LogLine::Left { id, name, why } => {
                        self.console.left(*id, name);
                        self.log.push(format!("left #{id} {name}: {why}"));
                    }
                    _ => {}
                }
            }
            let lines = self.s.pump(&mut self.console, &mut self.w.server, Some(self.w.now / 1000));
            // Shown when a test fails: a script error here is why a result is missing.
            lines.iter().for_each(|l| println!("{l}"));
            self.log.extend(lines);
            for d in std::mem::take(&mut self.console.drops) {
                self.w.server.drop_player(d.id, &d.reason, &d.why, self.w.now);
            }
        }
    }

    fn ask(&mut self, c: usize, action: &str, target: Option<usize>, args: &[(&str, Arg)]) {
        let target = target.map_or(0, |t| self.id(t));
        self.ask_id(c, action, target, args);
    }

    /// As [`Host::ask`], naming the target by server ID (0: none).
    fn ask_id(&mut self, c: usize, action: &str, target: u8, args: &[(&str, Arg)]) {
        let target = Arg::Int(i64::from(target));
        let args = Arg::Map(args.iter().map(|(k, v)| (Arg::Str(k.as_bytes().to_vec()), v.clone())).collect());
        self.w.clients[c].link.trigger_server_event("adminmenu:action", &[Arg::Str(action.as_bytes().to_vec()), target, args]).unwrap();
        self.run(6);
    }

    /// The `(ok, message)` of every `adminmenu:result` client `c` got.
    fn results(&self, c: usize) -> Vec<(bool, String)> {
        events(&self.w.clients[c], "adminmenu:result")
            .into_iter()
            .map(|args| {
                let Some(Arg::Map(m)) = args.first() else { panic!("{args:?}") };
                let get = |k: &str| m.iter().find(|(key, _)| *key == Arg::Str(k.as_bytes().to_vec())).map(|(_, v)| v.clone());
                let ok = get("ok") == Some(Arg::Bool(true));
                let Some(Arg::Str(msg)) = get("message") else { panic!("{m:?}") };
                (ok, String::from_utf8(msg).unwrap())
            })
            .collect()
    }

    fn last_result(&self, c: usize) -> (bool, String) {
        self.results(c).pop().expect("a result")
    }

    /// The audit records as (operator name, action, outcome).
    fn audits(&self) -> Vec<(String, String, Outcome, String)> {
        let a = self.audit.lock().unwrap();
        a.recent()
            .map(|r| {
                let name = r.operator.strip_prefix("player:").and_then(|o| o.split(' ').next()).unwrap_or(&r.operator).to_string();
                (name, r.action.clone(), r.outcome, r.detail.clone())
            })
            .collect()
    }
}

/// The argument lists of script event `name` client `c` got.
fn events(c: &Client, name: &str) -> Vec<Vec<Arg>> {
    let mut d = ClientEvents::default();
    d.register(name);
    c.events.iter().filter_map(|e| d.on_link_event(e)).map(|got| got.args).collect()
}

fn s(v: &str) -> Arg {
    Arg::Str(v.as_bytes().to_vec())
}

#[test]
fn a_player_and_a_moderator_are_refused_what_their_roles_lack_and_every_request_is_audited() {
    let mut h = Host::boot("roles");
    let (pat, mo) = (h.id(PAT), h.id(MO));

    // A player can't open the menu, nor ask for an action directly.
    h.w.clients[PAT].link.trigger_server_event("adminmenu:open", &[]).unwrap();
    h.run(6);
    assert_eq!(h.last_result(PAT), (false, "You may not use the admin menu.".into()));
    assert!(events(&h.w.clients[PAT], "adminmenu:opened").is_empty());
    h.ask(PAT, "kick", Some(MO), &[("reason", s("bye"))]);
    assert_eq!(h.last_result(PAT), (false, "You may not kick.".into()));
    assert!(h.w.server.player_names().iter().any(|(id, _)| *id == mo), "Mo is still here");

    // A moderator opens it and sees only their rights.
    h.w.clients[MO].link.trigger_server_event("adminmenu:open", &[]).unwrap();
    h.run(6);
    let opened = events(&h.w.clients[MO], "adminmenu:opened");
    let Some(Arg::Map(data)) = opened.first().and_then(|a| a.first()) else { panic!("{opened:?}") };
    let Some((_, Arg::Map(rights))) = data.iter().find(|(k, _)| *k == s("rights")) else { panic!("{data:?}") };
    let right = |a: &str| rights.iter().find(|(k, _)| *k == s(a)).map(|(_, v)| v.clone()) == Some(Arg::Bool(true));
    for a in ["spectate", "goto", "freeze", "warn", "kick", "ban"] {
        assert!(right(a), "moderators may {a}");
    }
    for a in ["bring", "heal", "revive", "noclip", "announce", "weather", "time"] {
        assert!(!right(a), "moderators may not {a}");
    }
    let Some((_, Arg::Array(list))) = data.iter().find(|(k, _)| *k == s("players")) else { panic!("{data:?}") };
    assert_eq!(list.len(), 3);

    // The server refuses what the role lacks, whatever the page sends.
    for (action, target, args) in [
        ("noclip", None, vec![("on", Arg::Bool(true))]),
        ("heal", Some(PAT), vec![]),
        ("bring", Some(PAT), vec![]),
        ("weather", None, vec![("weather", s("RAIN"))]),
        ("time", None, vec![("hour", Arg::Int(3)), ("minute", Arg::Int(0))]),
        ("announce", None, vec![("text", s("hi"))]),
    ] {
        h.ask(MO, action, target, &args);
        assert!(!h.last_result(MO).0, "{action} refused for a moderator");
    }
    assert!(events(&h.w.clients[MO], "adminmenu:noclip").is_empty());
    assert_eq!(h.w.server.state(0, BagId::Global, "adminWeather"), None);

    // What the role has works, checked again for its target and arguments.
    h.ask(MO, "freeze", Some(PAT), &[("on", Arg::Bool(true))]);
    assert_eq!(h.last_result(MO), (true, "Froze Pat.".into()));
    assert_eq!(h.w.server.state(0, BagId::Player(pat), "adminFrozen").map(|e| e.value.clone()), Some(revived_net::proto::Value::Bool(true)));
    h.ask(MO, "warn", Some(PAT), &[("reason", s("no ramming"))]);
    assert_eq!(h.last_result(MO), (true, "Warned Pat (1 warnings).".into()));
    assert_eq!(events(&h.w.clients[PAT], "adminmenu:warned"), [vec![s("Mo"), s("no ramming")]]);
    h.ask(MO, "warn", Some(PAT), &[("reason", s("   "))]);
    assert_eq!(h.last_result(MO), (false, "Give a reason for the warning.".into()));
    h.ask(MO, "ban", Some(PAT), &[("length", s("forever")), ("reason", s("x"))]);
    assert!(!h.last_result(MO).0, "a bad length is refused");
    h.ask(MO, "kick", Some(PAT), &[("reason", s("spam \"quoted\"\nline"))]);
    assert_eq!(h.last_result(MO), (true, "Kicked Pat.".into()));
    h.run(4);
    assert!(h.log.iter().any(|l| l == &format!("left #{pat} Pat: dropped by a script: Kicked by Mo: spam quoted line")), "{:?}", h.log);
    h.ask_id(MO, "goto", pat, &[]);
    assert_eq!(h.last_result(MO), (false, "That player has left.".into()));

    // Every request is one record, under the player who made it.
    let audits = h.audits();
    let row = |who: &str, action: &str, outcome: Outcome| audits.iter().any(|(n, a, o, _)| n == who && a == &format!("adminmenu {action}") && *o == outcome);
    assert!(row("Pat", "open", Outcome::Denied), "{audits:?}");
    assert!(row("Pat", "kick", Outcome::Denied));
    assert!(row("Mo", "open", Outcome::Ok));
    for a in ["noclip", "heal", "bring", "weather", "time", "announce"] {
        assert!(row("Mo", a, Outcome::Denied), "{a}: {audits:?}");
    }
    assert!(row("Mo", "freeze", Outcome::Ok));
    assert!(row("Mo", "warn", Outcome::Ok));
    assert!(row("Mo", "warn", Outcome::Failed));
    assert!(row("Mo", "ban", Outcome::Failed));
    assert!(row("Mo", "kick", Outcome::Ok));
    assert!(row("Mo", "goto", Outcome::Failed));
    let denied = audits.iter().find(|(n, a, o, _)| n == "Mo" && a == "adminmenu heal" && *o == Outcome::Denied).unwrap();
    assert_eq!(denied.3, format!("needs adminmenu.heal #{pat} \"Pat\""));
    let rec = h.audit.lock().unwrap().recent().find(|r| r.action == "adminmenu kick" && r.outcome == Outcome::Ok).unwrap().clone();
    assert!(rec.operator.starts_with(&format!("player:Mo #{mo} sixm:")), "{}", rec.operator);
    assert_eq!(audits.len(), 15, "{audits:#?}");
}

#[test]
fn an_admin_heals_revives_bans_and_changes_the_world() {
    let mut h = Host::boot("admin");
    let (pat, ada) = (h.id(PAT), h.id(ADA));

    // Heal needs the living, revive the dead.
    h.ask(ADA, "revive", Some(PAT), &[]);
    assert_eq!(h.last_result(ADA), (false, "Pat is alive.".into()));
    h.ask(ADA, "heal", Some(PAT), &[]);
    assert_eq!(h.last_result(ADA), (true, "Healed Pat.".into()));
    assert_eq!(events(&h.w.clients[PAT], "adminmenu:healed"), [vec![s("Ada")]]);
    h.health[PAT].1 = true; // Pat's game reports a death
    h.run(6);
    assert!(!h.w.server.fighter(pat).unwrap().alive());
    h.ask(ADA, "heal", Some(PAT), &[]);
    assert_eq!(h.last_result(ADA), (false, "Pat is dead: revive them instead.".into()));
    h.ask(ADA, "revive", Some(PAT), &[]);
    assert_eq!(h.last_result(ADA), (true, "Revived Pat.".into()));
    assert!(h.w.server.fighter(pat).unwrap().alive());
    assert_eq!(h.w.server.fighter(pat).unwrap().health, 200);
    assert!(h.w.clients[PAT].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::Respawn { id, .. }) if *id == pat)));

    // Weather and time go to every game through GlobalState; bad values are refused.
    h.ask(ADA, "weather", None, &[("weather", s("rain"))]);
    assert_eq!(h.last_result(ADA), (true, "Weather set to RAIN for everyone.".into()));
    assert_eq!(h.w.server.state(0, BagId::Global, "adminWeather").map(|e| e.value.clone()), Some(revived_net::proto::Value::Str("RAIN".into())));
    h.ask(ADA, "weather", None, &[("weather", s("LAVA"))]);
    assert!(!h.last_result(ADA).0);
    h.ask(ADA, "time", None, &[("hour", Arg::Int(22)), ("minute", Arg::Int(5))]);
    assert_eq!(h.w.server.state(0, BagId::Global, "adminTime").map(|e| e.value.clone()), Some(revived_net::proto::Value::Str("22:05".into())));
    h.ask(ADA, "time", None, &[("hour", Arg::Int(25))]);
    assert!(!h.last_result(ADA).0);
    h.ask(ADA, "announce", None, &[("text", s("restart soon"))]);
    assert_eq!(events(&h.w.clients[PAT], "adminmenu:announce"), [vec![s("Ada"), s("restart soon")]]);

    // A ban goes on the server's own ban list, by identity, and removes the player.
    h.ask(ADA, "ban", Some(PAT), &[("length", s("7d")), ("reason", s("griefing"))]);
    assert_eq!(h.last_result(ADA), (true, "Banned Pat (7d).".into()));
    h.run(4);
    let bans: Vec<_> = h.console.access.lock().unwrap().bans().map(|b| b.reason.clone()).collect();
    assert_eq!(bans, ["griefing (by Ada)"]);
    assert!(!h.w.server.player_names().iter().any(|(id, _)| *id == pat));

    let audits = h.audits();
    for a in ["heal", "revive", "weather", "time", "announce", "ban"] {
        assert!(audits.iter().any(|(n, act, o, _)| n == "Ada" && act == &format!("adminmenu {a}") && *o == Outcome::Ok), "{a}: {audits:?}");
    }
    let _ = ada;
}

#[test]
fn moves_through_the_menu_are_exempt_from_the_cheat_checks_and_others_are_not() {
    let mut h = Host::boot("cheats");
    let ada = h.id(ADA);
    let pat = h.id(PAT);
    h.run(10);
    let _ = h.w.server.take_cheats();

    // Pat jumps 2 km without the menu: a teleport finding.
    h.pos[PAT] = [2000.0, 0.0, 10.0];
    h.run(4);
    let found = h.w.server.take_cheats();
    assert!(found.iter().any(|f| f.id == pat && f.check == revived_server::anticheat::Check::Teleport), "{found:?}");

    // Ada goes to Pat through the menu: her game is told where, and the jump finds nothing.
    h.ask(ADA, "goto", Some(PAT), &[]);
    assert_eq!(h.last_result(ADA), (true, "Went to Pat.".into()));
    let tp = events(&h.w.clients[ADA], "adminmenu:teleport");
    assert_eq!(tp.len(), 1, "{tp:?}");
    h.pos[ADA] = [2000.0, 0.0, 10.0];
    h.run(4);
    assert!(h.w.server.take_cheats().iter().all(|f| f.id != ada));

    // Noclip: flying fast stays free while it is on (renewed past one grace period), and is found once it's off.
    h.ask(ADA, "noclip", None, &[("on", Arg::Bool(true))]);
    assert_eq!(events(&h.w.clients[ADA], "adminmenu:noclip"), [vec![Arg::Bool(true)]]);
    for _ in 0..400 {
        // 6 m a step (120 m/s), for 20 s: twice the 10 s grace, so only the server's renewals keep it free.
        h.pos[ADA][0] += 6.0;
        h.run(1);
    }
    assert!(h.w.server.take_cheats().iter().all(|f| f.id != ada), "noclip through the menu finds nothing");
    h.ask(ADA, "noclip", None, &[("on", Arg::Bool(false))]);
    for _ in 0..40 {
        h.pos[ADA][0] += 6.0;
        h.run(1);
    }
    assert!(h.w.server.take_cheats().iter().any(|f| f.id == ada), "flying without noclip is found");
}
