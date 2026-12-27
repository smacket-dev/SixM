//! SixM v0.6: player records on a live server (docs/sixm/player-records.md): a warning reaches the player's game through
//! a lossy link and is confirmed by holding the key, also at the next join after a restart; forged confirmations and
//! roles without the permission get nothing; kicks, bans and what undoes them go on the record; scripts hear of it all
//! and can do the same; and who isn't on the allowlist gets a code that a moderator answers.

use super::client_scripts::mock;
use super::*;
use revived_net::proto::netevent::{Arg, WARNING_READ_EVENT};
use revived_net::proto::sixm_identifier;
use revived_server::admin::{Access, ALLOWLIST_FILE, BANS_FILE, REQUESTS_FILE};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::dashboard::audit::{Audit, Outcome, SharedAudit};
use revived_server::records::{Kind, Player, Records, Settings, Who};
use revived_server::scripting::Scripting;
use revived_server::LogLine;
use sixm_lua::{LuaRuntime, ScriptValue};
use sixm_lua_client::ClientScripts;
use sixm_resources::Manager;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const SCOPE: [u8; 32] = [0xae; 32];
const RECORDS: Settings = Settings { on: true, days: 365 };

/// Prints every event of txAdmin's this server has, and does what a test asks for.
const SCRIPT: &str = r#"
local function show(e, keys)
    AddEventHandler('txAdmin:events:' .. e, function(d)
        local out = {}
        for i, k in ipairs(keys) do out[i] = tostring(d[k]) end
        print(e, table.concat(out, '|'))
    end)
end
show('playerWarned', { 'author', 'reason', 'targetNetId', 'targetName' })
show('playerKicked', { 'target', 'author', 'reason' })
show('playerBanned', { 'author', 'reason', 'durationInput', 'targetNetId', 'targetName' })
show('actionRevoked', { 'actionType', 'actionReason', 'playerName', 'revokedBy' })
show('whitelistRequest', { 'action', 'playerName', 'adminName' })
show('whitelistPlayer', { 'action', 'playerName', 'adminName' })
AddEventHandler('t:do', function(what, ...) print(what, SixM[what](...)) end)
AddEventHandler('t:get', function(player)
    local r = SixM.GetPlayerRecord(player)
    if not r then return print('record', r) end
    local out = {}
    for i, a in ipairs(r.actions) do out[i] = a.type .. ':' .. a.author .. ':' .. a.reason .. ':' .. tostring(a.revoked) end
    print('record', r.name, r.visits, r.warnings, r.source ~= nil, table.concat(out, ' '))
end)
AddEventHandler('t:find', function(q)
    local found = SixM.FindPlayers(q)
    print('found', found and #found, found and found[1] and found[1].name)
end)
AddEventHandler('t:requests', function()
    local r = SixM.GetAllowlistRequests()
    print('requests', r and #r)
end)
"#;

/// What `resource.mod` needs for all of [`SCRIPT`].
const ALLOW: &[&str] = &[
    "add_ace resource.mod command.player allow",
    "add_ace resource.mod command.clientkick allow",
    "add_ace resource.mod command.ban allow",
    "add_ace resource.mod command.unban allow",
    "add_ace resource.mod command.allowlist.requests allow",
];

fn sixm(name: &str) -> String {
    sixm_identifier(&SCOPE, &Identity::for_bot(name).public_key(&SCOPE))
}

fn who(name: &str) -> Who {
    Who::parse(&sixm(name)).unwrap()
}

struct Folder(PathBuf);
impl Folder {
    fn new(tag: &str) -> Self {
        let d = std::env::temp_dir().join(format!("sixm-records-session-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let res = d.join("resources/mod");
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
        std::fs::write(res.join("server.lua"), SCRIPT).unwrap();
        Self(d)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A server as main.rs boots it, and each client's game scripts, which show the warning. One clock for everything.
struct Host {
    w: World,
    console: Console<LuaRuntime>,
    s: Scripting,
    audit: SharedAudit,
    log: Vec<String>,
    games: Vec<(ClientScripts, usize)>,
    clock: Arc<AtomicU64>,
}

impl Host {
    fn boot(dir: &Path, clock: &Arc<AtomicU64>, aces: &[&str]) -> Self {
        let root = dir.join("resources");
        let m = Manager::new(&root, LuaRuntime::new(&root, sixm_lua::Limits::default()));
        let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
        let unix = || {
            let t = clock.clone();
            move || t.load(Ordering::Relaxed)
        };
        console.access = Access::load(dir.join(BANS_FILE), dir.join(ALLOWLIST_FILE)).unwrap().with_requests(dir.join(REQUESTS_FILE)).unwrap().with_clock(unix()).shared();
        let (records, lines) = Records::open(&dir.join("kvp"), RECORDS);
        assert!(lines.iter().all(|l| !l.contains("can't")), "{lines:?}");
        console.records = records.with_clock(unix()).shared();
        for a in aces {
            assert!(!console.run(Source::Console, a).join("").starts_with("Error"), "{a}");
        }
        assert_eq!(console.run(Source::Console, "ensure mod"), ["started mod"]);
        let mut w = World::new(Config { identity_scope: Some(SCOPE), ..Config::default() });
        w.server.set_access(console.access.clone());
        let mut s = Scripting::attach(&mut w.server);
        let audit: SharedAudit = Arc::new(Mutex::new(Audit::new(None)));
        s.audit = Some(audit.clone());
        let mut h = Self { w, console, s, audit, log: Vec::new(), games: Vec::new(), clock: clock.clone() };
        h.run(100); // scripts learn their permissions
        h
    }

    fn add(&mut self, name: &str) -> usize {
        self.games.push((ClientScripts::new(sixm_lua_client::Limits::default(), Box::new(mock()), None), 0));
        self.w.add(cfg(name, ""))
    }

    /// Client `c` joins once more, with a new game.
    fn again(&mut self, c: usize, name: &str) {
        self.w.clients[c].link = ClientLink::new(cfg(name, ""));
        self.w.clients[c].events.clear();
        self.games[c] = (ClientScripts::new(sixm_lua_client::Limits::default(), Box::new(mock()), None), 0);
    }

    /// `keys`: who holds the key that confirms a warning.
    fn run_holding(&mut self, ms: u64, keys: &[usize]) {
        let end = self.w.now + ms * 1000;
        while self.w.now < end {
            let before = self.w.now;
            self.w.step(|_, _| Some(PlayerState::default()));
            let whole = |t: u64| t / 1_000_000;
            self.clock.fetch_add(whole(self.w.now) - whole(before), Ordering::Relaxed);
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
            for c in std::mem::take(&mut self.w.server.commands) {
                for l in self.console.run(Source::Player(c.id, &c.name), &c.line) {
                    self.w.server.tell(c.id, l);
                }
            }
            self.log.extend(self.s.pump(&mut self.console, &mut self.w.server, Some(self.w.now / 1000)));
            for d in std::mem::take(&mut self.console.drops) {
                self.w.server.drop_player(d.id, &d.reason, &d.why, self.w.now);
            }
            for (c, (game, seen)) in self.games.iter_mut().enumerate() {
                let events = self.w.clients[c].events[*seen..].to_vec();
                *seen += events.len();
                events.iter().for_each(|e| game.on_link_event(e));
                game.hold_warning(keys.contains(&c), self.w.now);
                for e in game.tick(self.w.now / 1000) {
                    self.w.clients[c].link.send_event(e);
                }
            }
        }
    }

    fn run(&mut self, ms: u64) {
        self.run_holding(ms, &[]);
    }

    fn id(&self, c: usize) -> u8 {
        self.w.clients[c].link.player_id().unwrap()
    }

    fn shown(&self, c: usize) -> Option<(String, String)> {
        self.games[c].0.warning().map(|(w, _)| (w.by.clone(), w.reason.clone()))
    }

    fn record(&self, name: &str) -> Player {
        self.console.records.lock().unwrap().get(who(name)).cloned().unwrap_or_default()
    }

    fn console(&mut self, line: &str) -> String {
        self.console.run(Source::Console, line).join("\n")
    }

    fn chat(&mut self, c: usize, text: &str) {
        self.w.clients[c].link.send_event(Event::Chat { id: 0, text: text.into() });
        self.run(500);
    }

    fn script(&mut self, event: &str, args: &[&str]) {
        let args = args.iter().map(|a| ScriptValue::Str(a.as_bytes().to_vec())).collect();
        self.console.resources.as_mut().unwrap().runtime_mut().trigger_event(event, args);
        self.run(300);
    }

    fn said(&self, what: &str) -> bool {
        self.log.iter().any(|l| l.contains(what))
    }

    fn audited(&self, by: &str, outcome: Outcome, detail: &str) -> bool {
        self.audit.lock().unwrap().recent().any(|r| r.operator.contains(by) && r.outcome == outcome && r.detail.contains(detail))
    }

    /// The server stops in good order.
    fn stop(self) {
        self.console.records.lock().unwrap().finish();
    }
}

fn clock() -> Arc<AtomicU64> {
    Arc::new(AtomicU64::new(1_000_000))
}

#[test]
fn a_warning_gets_through_a_lossy_link_and_only_its_player_confirms_it() {
    let dir = Folder::new("warn");
    let mut h = Host::boot(&dir.0, &clock(), ALLOW);
    let (ari, bea) = (h.add("Ari"), h.add("Bea"));
    (h.w.loss, h.w.reorder) = (0.2, true);
    h.run(4000);
    let id = h.id(ari);
    assert!(h.console(&format!("player warn {id} no ramming")).starts_with("Warned \"Ari\" (W-"));
    h.run(1500);
    assert_eq!(h.shown(ari), Some((String::new(), "no ramming".into())));
    assert_eq!(h.shown(bea), None);

    // Forged: from another player's game, with another id, and malformed.
    let action = h.record("Ari").actions[0].id.clone();
    for (c, args) in [(bea, vec![Arg::Str(action.clone().into_bytes())]), (ari, vec![Arg::Str(b"W-AAAAAA".to_vec())]), (ari, vec![Arg::Int(1)]), (bea, vec![])] {
        h.w.clients[c].link.trigger_server_event(WARNING_READ_EVENT, &args).unwrap();
    }
    h.run(3000);
    assert_eq!(h.record("Ari").actions[0].seen, None);
    assert_eq!(h.log.iter().filter(|l| l.contains("can't confirm warning")).count(), 4, "{:?}", h.log);
    assert!(h.shown(ari).is_some());

    // Letting go too early confirms nothing; holding on does, and the server hears of it.
    h.run_holding(2500, &[ari]);
    h.run(300);
    assert!(h.shown(ari).is_some());
    h.run_holding(3300, &[ari]);
    assert_eq!(h.shown(ari), None);
    h.run(3000);
    assert!(h.record("Ari").actions[0].seen.is_some());
    assert!(h.audited("server", Outcome::Ok, &format!("{action} by {}", sixm("Ari"))));
    assert!(h.said(&format!("playerWarned\tconsole|no ramming|{id}|Ari")), "{:?}", h.log);
    // It doesn't come back.
    h.run(35_000);
    assert_eq!(h.shown(ari), None);
}

/// A game that says it read a warning the moment it was sent: nobody can.
#[test]
fn a_confirmation_sooner_than_the_hold_is_refused() {
    let dir = Folder::new("early");
    let mut h = Host::boot(&dir.0, &clock(), &[]);
    let ari = h.add("Ari");
    h.run(1000);
    let id = h.id(ari);
    h.console(&format!("player warn {id} no ramming"));
    let action = h.record("Ari").actions[0].id.clone();
    h.run(100);
    h.w.clients[ari].link.trigger_server_event(WARNING_READ_EVENT, &[Arg::Str(action.into_bytes())]).unwrap();
    h.run(300);
    assert_eq!(h.record("Ari").actions[0].seen, None);
    assert!(h.said("before anyone could read it"), "{:?}", h.log);
}

#[test]
fn a_warning_for_someone_away_waits_through_a_restart_and_can_be_undone() {
    let dir = Folder::new("away");
    let clock = clock();
    let mut h = Host::boot(&dir.0, &clock, &[]);
    let ari = h.add("Ari");
    h.run(3000);
    let id = h.id(ari);
    h.w.server.drop_player(id, "bye", "left", h.w.now);
    h.run(1000);
    assert!(h.console(&format!("player warn {} \"first\"", sixm("Ari"))).contains("at their next visit"));
    h.console(&format!("player warn {} \"second\"", sixm("Ari")));
    h.stop();

    let mut h = Host::boot(&dir.0, &clock, &[]);
    let ari = h.add("Ari");
    h.run(2000);
    assert_eq!(h.shown(ari), Some((String::new(), "first".into())), "the oldest first");
    let p = h.record("Ari");
    assert_eq!(p.visits, 2);
    assert!((2..=5).contains(&p.played), "{}", p.played);
    // Undone while it is on the screen: the next one takes its place.
    assert!(h.console(&format!("player undo {}", p.actions[0].id)).starts_with("Undid"), "{:?}", h.log);
    h.run(1000);
    assert_eq!(h.shown(ari), Some((String::new(), "second".into())));
    // A game that crashes and is back before the server noticed is asked again with the next reminder.
    h.again(ari, "Ari");
    h.run(31_000);
    assert_eq!(h.shown(ari), Some((String::new(), "second".into())));
}

#[test]
fn chat_commands_and_scripts_need_the_permission_and_moderation_goes_on_the_record() {
    let dir = Folder::new("roles");
    let clock = clock();
    // The script may look, and nothing more.
    let mut h = Host::boot(&dir.0, &clock, &["add_ace resource.mod command.player.find allow"]);
    let (ari, mo) = (h.add("Ari"), h.add("Mo"));
    h.run(1000);
    let (a, m) = (h.id(ari), h.id(mo));
    for line in [format!("/player warn {m} x"), format!("/player show {m}"), "/player find".into(), format!("/player delete {m}"), "/allowlist requests".into()] {
        h.chat(ari, &line);
        assert!(h.audited("Ari", Outcome::Denied, &line[1..]), "{line}: {:?}", h.audit.lock().unwrap().recent().map(|r| r.line()).collect::<Vec<_>>());
    }
    assert!(h.record("Mo").actions.is_empty());
    for (what, args) in [("WarnPlayer", [&a.to_string(), "x"]), ("AddPlayerNote", [&a.to_string(), "x"]), ("KickPlayer", [&a.to_string(), "x"]), ("BanPlayer", [&a.to_string(), "perm"]), ("UndoPlayerAction", ["W-AAAAAA", "x"]), ("AnswerAllowlistRequest", ["AAAAAA", "x"])] {
        h.script("t:do", &[what, args[0], args[1]]);
        assert!(h.said(&format!("{what}\tfalse")), "{what}: {:?}", h.log);
    }
    h.script("t:get", &["1"]);
    assert!(h.said("record\tnil"));
    h.script("t:requests", &[]);
    assert!(h.said("requests\tnil"));
    h.script("t:find", &["ar"]);
    assert!(h.said("found\t1\tAri"), "{:?}", h.log);
    assert!(h.record("Ari").actions.is_empty());

    // A moderator by ACE: only what they were given.
    h.console(&format!("add_ace identifier.{} command.player.warn allow", sixm("Mo")));
    h.chat(mo, &format!("/player warn {a} calm down"));
    assert!(h.audited("Mo", Outcome::Ok, "player warn"));
    let p = h.record("Ari");
    assert_eq!((p.actions[0].kind, p.actions[0].reason.as_str()), (Kind::Warn, "calm down"));
    assert!(p.actions[0].by.contains("Mo"), "{:?}", p.actions[0].by);
    h.chat(mo, &format!("/player undo {}", p.actions[0].id));
    assert!(h.audited("Mo", Outcome::Denied, "player undo"));
    assert_eq!(h.record("Ari").actions[0].undone, None);
}

#[test]
fn scripts_moderate_by_name_and_hear_of_every_action() {
    let dir = Folder::new("scripts");
    let mut h = Host::boot(&dir.0, &clock(), ALLOW);
    let (ari, _) = (h.add("Ari"), h.add("Bea"));
    h.run(1000);
    let id = h.id(ari).to_string();
    h.script("t:do", &["AddPlayerNote", &id, "asks for help \"often\"", "Mo"]);
    h.script("t:do", &["KickPlayer", &id, "spam", "Mo"]);
    h.run(500);
    assert!(h.said(&format!("left #{id} Ari: kicked by Mo (mod): spam")), "{:?}", h.log);
    assert!(h.said(&format!("playerKicked\t{id}|Mo (mod)|spam")), "{:?}", h.log);
    // By identifier, while they are away.
    h.script("t:do", &["BanPlayer", &sixm("Ari"), "7d", "worse spam"]);
    assert!(h.said("playerBanned\tresource mod|worse spam|7d|nil|Ari"), "{:?}", h.log);
    h.again(ari, "Ari");
    h.run(1000);
    assert!(h.w.clients[ari].events.iter().any(|e| matches!(e, LinkEvent::Refused { text, .. } if text.contains("worse spam"))), "{:?}", h.w.clients[ari].events);
    let p = h.record("Ari");
    assert_eq!(p.actions.iter().map(|a| a.kind).collect::<Vec<_>>(), [Kind::Note, Kind::Kick, Kind::Ban]);
    assert_eq!(p.actions[0].reason, "asks for help 'often'");
    // Undoing the ban lets them in again.
    h.script("t:do", &["UndoPlayerAction", &p.actions[2].id, "Ada"]);
    assert!(h.said("actionRevoked\tban|worse spam|Ari|Ada (mod)"), "{:?}", h.log);
    h.again(ari, "Ari");
    h.run(1000);
    assert!(h.w.clients[ari].link.player_id().is_some());
    h.script("t:get", &[&sixm("Ari")]);
    assert!(h.said("record\tAri\t2\t0\ttrue\tnote:Mo (mod):asks for help 'often':false kick:Mo (mod):spam:false ban:"), "{:?}", h.log);
}

#[test]
fn who_is_not_on_the_allowlist_gets_a_code_that_a_moderator_answers() {
    let dir = Folder::new("allowlist");
    let clock = clock();
    let mut h = Host::boot(&dir.0, &clock, ALLOW);
    h.console.access.lock().unwrap().allowlist_on = true;
    let ari = h.add("Ari");
    h.run(1000);
    let told = h.w.clients[ari].events.iter().find_map(|e| match e {
        LinkEvent::Refused { text, .. } => Some(text.clone()),
        _ => None,
    });
    let code = h.console.access.lock().unwrap().requests().next().unwrap().code.clone();
    assert!(told.as_ref().is_some_and(|t| t.contains(&code)), "{told:?}");
    assert!(h.said("whitelistRequest\trequested|Ari|"), "{:?}", h.log);
    // The same code when they try again; another player's is another.
    h.again(ari, "Ari");
    let bea = h.add("Bea");
    h.run(1000);
    let codes: Vec<String> = h.console.access.lock().unwrap().requests().map(|r| r.code.clone()).collect();
    assert_eq!(codes.len(), 2);
    assert_eq!(codes[0], code);
    h.stop();

    // Requests are there after a restart.
    let mut h = Host::boot(&dir.0, &clock, ALLOW);
    h.console.access.lock().unwrap().allowlist_on = true;
    let _ = bea;
    h.script("t:do", &["AnswerAllowlistRequest", &codes[1], "", "Mo"]);
    // Any string is true in Lua.
    assert!(h.said("whitelistPlayer\tadded|Bea|Mo (mod)"), "{:?}", h.log);
    assert!(h.console(&format!("allowlist refuse {code}")).contains("Ari"));
    h.run(200);
    assert!(h.said("whitelistRequest\tdenied|Ari|console"), "{:?}", h.log);
    let (ari, bea) = (h.add("Ari"), h.add("Bea"));
    h.run(1500);
    assert!(h.w.clients[bea].link.player_id().is_some());
    assert!(h.w.clients[ari].link.player_id().is_none());
}

/// Undoing a ban that is over, or was replaced, leaves the one in force alone.
#[test]
fn undoing_an_old_ban_keeps_the_newer_one() {
    let dir = Folder::new("oldban");
    let clock = clock();
    let mut h = Host::boot(&dir.0, &clock, &[]);
    h.add("Ari");
    h.run(1000);
    h.console(&format!("ban {} 1h first", sixm("Ari")));
    clock.fetch_add(7200, Ordering::Relaxed);
    h.console(&format!("ban {} perm second", sixm("Ari")));
    let old = h.record("Ari").actions[0].id.clone();
    let said = h.console(&format!("player undo {old}"));
    assert!(said.starts_with("Undid") && !said.contains("lifted"), "{said}");
    assert_eq!(h.console.access.lock().unwrap().bans().count(), 1);
}
