//! SixM v0.5: kicks, bans and the allowlist on a live server (docs/sixm/admin.md): the console, players' chat
//! commands (ACE-gated) and scripts' `DropPlayer` remove players, a banned identity is refused at admission with the
//! reason, bans survive a restart through their file and end on time, and the allowlist lets only listed players in.

use super::*;
use revived_net::proto::netevent::{self, Arg, COMMAND_EVENT, QUIT_EVENT};
use revived_net::proto::sixm_identifier;
use revived_server::admin::{Access, ALLOWLIST_FILE, BANS_FILE};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use revived_server::LogLine;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const SCOPE: [u8; 32] = [0xad; 32];

const SCRIPT: &str = r#"
RegisterCommand('leaveme', function(src)
    DropPlayer(src, 'asked to leave as ' .. GetPlayerIdentifierByType(src, 'sixm')
        .. ' (' .. GetNumPlayerIdentifiers(src) .. ' ids, first ' .. GetPlayerIdentifier(src, 0) .. ')')
end, false)
AddEventHandler('playerDropped', function(reason) print('dropped', source, reason) end)
"#;

fn sixm(name: &str) -> String {
    sixm_identifier(&SCOPE, &Identity::for_bot(name).public_key(&SCOPE))
}

/// The server's data folder for one test, with a resource that calls DropPlayer.
fn data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sixm-admin-session-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let res = dir.join("resources/leave");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), SCRIPT).unwrap();
    dir
}

/// A server booted as main.rs boots it: bans and the allowlist loaded from `dir`, ACE lines and the resource run
/// through the console. `clock` is the bans' Unix time.
struct Host {
    w: World,
    console: Console<LuaRuntime>,
    s: Scripting,
    log: Vec<String>,
}

impl Host {
    fn boot(dir: &std::path::Path, clock: &Arc<AtomicU64>, aces: &[&str]) -> Self {
        let root = dir.join("resources");
        let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
        let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
        let t = clock.clone();
        console.access = Access::load(dir.join(BANS_FILE), dir.join(ALLOWLIST_FILE)).unwrap().with_clock(move || t.load(Ordering::Relaxed)).shared();
        assert_eq!(console.run(Source::Console, "ensure leave"), ["started leave"]);
        for a in aces {
            assert!(!console.run(Source::Console, a).join("").starts_with("Error"), "{a}");
        }
        let mut w = World::new(Config { identity_scope: Some(SCOPE), ..Config::default() });
        w.server.set_access(console.access.clone());
        let s = Scripting::attach(&mut w.server);
        Self { w, console, s, log: Vec::new() }
    }

    /// Steps the world and passes everything through the console as main.rs's loop does.
    fn run(&mut self, steps: usize) {
        for _ in 0..steps {
            self.w.step(|_, _| Some(PlayerState::default()));
            for l in std::mem::take(&mut self.w.server.log) {
                self.s.player_event(&mut self.console, &l);
                match &l {
                    LogLine::Joined { id, name, addr, identifiers, game_host, .. } => self.console.joined(*id, name, &addr.to_string(), identifiers, game_host),
                    LogLine::Left { id, name, why } => {
                        self.console.left(*id, name);
                        self.log.push(format!("left #{id} {name}: {why}"));
                    }
                    LogLine::Refused { text, .. } => self.log.push(format!("refused: {text}")),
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
        }
    }

    fn console(&mut self, line: &str) -> Vec<String> {
        self.console.run(Source::Console, line)
    }

    fn id(&self, c: usize) -> u8 {
        self.w.clients[c].link.player_id().unwrap()
    }

    /// A fresh game for client `c` (the kicked one closed its link), joining again from the same address.
    fn rejoin(&mut self, c: usize, name: &str) {
        self.rejoin_as(c, cfg(name, ""));
    }

    fn rejoin_as(&mut self, c: usize, config: ClientConfig) {
        self.w.clients[c].link = ClientLink::new(config);
        self.w.clients[c].events.clear();
        self.run(10);
    }

    fn refusal(&self, c: usize) -> Option<(RefuseReason, String)> {
        self.w.clients[c].events.iter().find_map(|e| match e {
            LinkEvent::Refused { reason, text } => Some((*reason, text.clone())),
            _ => None,
        })
    }

    fn chat(&mut self, c: usize, text: &str) {
        self.w.clients[c].link.send_event(Event::Chat { id: 0, text: text.into() });
        self.run(8);
    }
}

/// Player `name` with the identity file of `identity`.
fn renamed(name: &str, identity: &str) -> ClientConfig {
    ClientConfig { identity: Identity::for_bot(identity), ..cfg(name, "") }
}

fn closed_removed(c: &Client) -> bool {
    c.events.last() == Some(&LinkEvent::Closed(CloseReason::Removed))
}

#[test]
fn a_kicked_player_hears_why_and_may_come_back() {
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let mut h = Host::boot(&data_dir("kick"), &clock, &[]);
    let (a, b) = (h.w.add(cfg("Ari", "")), h.w.add(cfg("Bea", "")));
    h.run(10);
    let (ia, ib) = (h.id(a), h.id(b));
    let status = h.console("status");
    assert_eq!(status[0], "2 players");
    assert_eq!(status[1], format!("#{ia} \"Ari\" {} {} on unknown, game unknown", sixm("Ari"), h.w.clients[a].addr));

    assert_eq!(h.console(&format!("clientkick {ia} spamming chat")), [format!("Kicked #{ia} \"Ari\".")]);
    h.run(4);
    assert_eq!(chat(&h.w.clients[a]).last(), Some(&(0, "You were removed from the server: spamming chat".to_string())));
    assert!(closed_removed(&h.w.clients[a]), "{:?}", h.w.clients[a].events.last());
    assert!(h.w.clients[b].events.contains(&LinkEvent::Event(Event::Leave { id: ia })));
    assert_eq!(h.log, [format!("left #{ia} Ari: kicked by console: spamming chat"), format!("[leave] dropped\t{ia}\tkicked by console: spamming chat")]);
    assert_eq!(h.w.server.player_count(), 1);
    assert!(h.console(&format!("kick {ia}"))[0].starts_with("Error: no player with server ID"));

    // A kick is not a ban.
    h.rejoin(a, "Ari");
    assert!(h.w.clients[a].link.player_id().is_some());
    assert_eq!(h.w.server.player_count(), 2);
    let _ = ib;
}

#[test]
fn a_ban_refuses_rejoins_survives_a_restart_and_ends_on_time() {
    let dir = data_dir("ban");
    let clock = Arc::new(AtomicU64::new(2_000_000));
    let mut h = Host::boot(&dir, &clock, &[]);
    let a = h.w.add(cfg("Ari", ""));
    h.run(10);
    let ia = h.id(a);
    let out = h.console(&format!("ban {ia} 2h aimbot in races"));
    assert_eq!(out, [format!("Banned {} (ends in 2 h 0 m), removed #{ia} \"Ari\".", sixm("Ari"))]);
    h.run(4);
    assert_eq!(chat(&h.w.clients[a]).last().unwrap().1, "You were removed from the server: banned: aimbot in races (ends in 2 h 0 m)");
    assert!(closed_removed(&h.w.clients[a]));
    assert_eq!(h.log, [format!("left #{ia} Ari: banned by console"), format!("[leave] dropped\t{ia}\tbanned by console")]);

    // Coming back, even under another name, is refused with the reason.
    h.log.clear();
    h.rejoin_as(a, renamed("NotAri", "Ari"));
    let want = "you are banned from this server: aimbot in races (ends in 2 h 0 m)".to_string();
    assert_eq!(h.refusal(a), Some((RefuseReason::Identity, want.clone())), "{:?} {:?}", h.w.clients[a].events, h.log);
    assert_eq!(h.w.server.player_count(), 0);
    assert!(h.console("banlist")[1].starts_with(&format!("{} ends in 2 h 0 m, by console under a minute ago: aimbot", sixm("Ari"))));

    // A restart reads the ban back from its file.
    clock.fetch_add(3600, Ordering::Relaxed);
    let mut h = Host::boot(&dir, &clock, &[]);
    let a = h.w.add(renamed("NotAri", "Ari"));
    h.run(10);
    assert_eq!(h.refusal(a), Some((RefuseReason::Identity, "you are banned from this server: aimbot in races (ends in 1 h 0 m)".into())));
    // Someone else still gets in.
    let b = h.w.add(cfg("Bea", ""));
    h.run(10);
    assert!(h.w.clients[b].link.player_id().is_some());

    // When it ends, the player is let in again.
    clock.fetch_add(3600, Ordering::Relaxed);
    h.rejoin(a, "Ari");
    assert!(h.w.clients[a].link.player_id().is_some(), "{:?}", h.refusal(a));
    assert_eq!(h.console("banlist"), ["0 bans"]);

    // unban lifts a permanent ban at once.
    h.console(&format!("ban {} perm", sixm("Bea")));
    h.run(4);
    assert!(closed_removed(&h.w.clients[b]));
    h.rejoin(b, "Bea");
    assert_eq!(h.refusal(b), Some((RefuseReason::Identity, "you are banned from this server (permanent)".into())));
    assert_eq!(h.console(&format!("unban {}", sixm("Bea").to_uppercase().replace("SIXM", "sixm"))), [format!("Unbanned {}.", sixm("Bea"))]);
    h.rejoin(b, "Bea");
    assert!(h.w.clients[b].link.player_id().is_some());
}

#[test]
fn players_need_command_aces_to_kick_and_ban() {
    let clock = Arc::new(AtomicU64::new(3_000_000));
    let mod_line = format!("add_principal identifier.{} group.mod", sixm("Kim"));
    let mut h = Host::boot(&data_dir("ace"), &clock, &["add_ace group.mod command.ban allow", "add_ace group.mod command.status allow", &mod_line]);
    let (kim, joe, sam) = (h.w.add(cfg("Kim", "")), h.w.add(cfg("Joe", "")), h.w.add(cfg("Sam", "")));
    h.run(10);
    let (ik, ij, is) = (h.id(kim), h.id(joe), h.id(sam));

    // Joe holds nothing: refused, and nobody is removed.
    h.chat(joe, &format!("/ban {is} perm because"));
    h.chat(joe, &format!("/kick {is}"));
    let said: Vec<String> = chat(&h.w.clients[joe]).into_iter().map(|(_, t)| t).collect();
    assert!(said.contains(&"Error: access denied for command `ban` (needs command.ban).".to_string()), "{said:?}");
    assert!(said.contains(&"Error: access denied for command `kick` (needs command.kick).".to_string()), "{said:?}");
    assert_eq!(h.w.server.player_count(), 3);
    assert_eq!(h.console("banlist"), ["0 bans"]);

    // Kim's identifier holds group.mod: ban works, kick (not granted) doesn't. status hides addresses from players.
    h.chat(kim, "/status");
    let said: Vec<String> = chat(&h.w.clients[kim]).into_iter().map(|(_, t)| t).collect();
    assert!(said.contains(&format!("#{is} \"Sam\" {} on unknown, game unknown", sixm("Sam"))), "{said:?}");
    h.chat(kim, &format!("/kick {ij}"));
    h.chat(kim, &format!("/ban {is} 1d griefing"));
    let said: Vec<String> = chat(&h.w.clients[kim]).into_iter().map(|(_, t)| t).collect();
    assert!(said.contains(&"Error: access denied for command `kick` (needs command.kick).".to_string()), "{said:?}");
    assert!(said.contains(&format!("Banned {} (ends in 1 d 0 h), removed #{is} \"Sam\".", sixm("Sam"))), "{said:?}");
    assert!(closed_removed(&h.w.clients[sam]));
    assert!(h.log.contains(&format!("left #{is} Sam: banned by Kim")), "{:?}", h.log);
    assert!(h.console("banlist")[1].contains(", by Kim "));
    assert_eq!(h.w.server.player_count(), 2);

    // Joe still holds nothing.
    h.chat(joe, &format!("/ban {ik} perm"));
    assert!(h.w.clients[kim].link.player_id().is_some());
    // A deny wins over the group's allow.
    h.console(&format!("add_ace identifier.{} command.ban deny", sixm("Kim")));
    h.chat(kim, &format!("/ban {ij} perm"));
    assert!(h.w.clients[joe].link.player_id().is_some());
    assert_eq!(h.w.server.player_count(), 2);
}

#[test]
fn the_allowlist_lets_only_listed_players_in() {
    let dir = data_dir("allow");
    let clock = Arc::new(AtomicU64::new(4_000_000));
    let mut h = Host::boot(&dir, &clock, &["set sv_allowlist true"]);
    let a = h.w.add(cfg("Ari", ""));
    h.run(10);
    let (why, text) = h.refusal(a).unwrap();
    assert!(why == RefuseReason::Identity && text.starts_with("this server is allowlisted and you are not on its list. Give a moderator this code"), "{text}");
    assert_eq!(h.console(&format!("allowlist add {}", sixm("Ari"))), [format!("Added {} to the allowlist.", sixm("Ari"))]);
    h.rejoin(a, "Ari");
    assert!(h.w.clients[a].link.player_id().is_some());
    assert_eq!(h.console("allowlist list"), ["allowlist on, 1 entries".to_string(), sixm("Ari")]);

    // Kept across a restart; turning it off lets everyone in.
    let mut h = Host::boot(&dir, &clock, &["set sv_allowlist true"]);
    let (a, b) = (h.w.add(cfg("Ari", "")), h.w.add(cfg("Bea", "")));
    h.run(10);
    assert!(h.w.clients[a].link.player_id().is_some());
    assert!(h.refusal(b).is_some());
    h.console("set sv_allowlist false");
    h.rejoin(b, "Bea");
    assert!(h.w.clients[b].link.player_id().is_some());
    // Removing someone does not remove them from the game, only from later joins.
    h.console("set sv_allowlist 1");
    assert!(h.console(&format!("allowlist remove {}", h.id(a)))[0].starts_with("Removed"));
    assert_eq!(h.w.server.player_count(), 2);
}

#[test]
fn scripts_drop_players_with_drop_player() {
    let clock = Arc::new(AtomicU64::new(5_000_000));
    let mut h = Host::boot(&data_dir("script"), &clock, &[]);
    let a = h.w.add(cfg("Ari", ""));
    h.run(10);
    let ia = h.id(a);
    h.chat(a, "/leaveme");
    let reason = format!("asked to leave as {} (3 ids, first {})", sixm("Ari"), sixm("Ari"));
    assert_eq!(chat(&h.w.clients[a]).last().unwrap().1, format!("You were removed from the server: {reason}"));
    assert!(closed_removed(&h.w.clients[a]));
    assert!(h.log.contains(&format!("left #{ia} Ari: dropped by a script: {reason}")), "{:?}", h.log);
    // playerDropped gets the same reason.
    assert!(h.log.contains(&format!("[leave] dropped\t{ia}\tdropped by a script: {reason}")), "{:?}", h.log);
}

#[test]
fn players_in_other_routing_buckets_are_kicked_and_banned_too() {
    let clock = Arc::new(AtomicU64::new(6_000_000));
    let mut h = Host::boot(&data_dir("bucket"), &clock, &[]);
    let mut c = Config::parse(r#"bucket.1 = "Bea""#).unwrap();
    c.identity_scope = Some(SCOPE);
    h.w = World::new(c);
    h.w.server.set_access(h.console.access.clone());
    let (a, b) = (h.w.add(cfg("Ari", "")), h.w.add(cfg("Bea", "")));
    h.run(10);
    let ib = h.id(b);
    assert_eq!(h.console(&format!("ban {ib} 30m")), [format!("Banned {} (ends in 30 m), removed #{ib} \"Bea\".", sixm("Bea"))]);
    h.run(4);
    assert!(closed_removed(&h.w.clients[b]));
    assert!(h.w.clients[a].link.player_id().is_some());
    assert_eq!(h.w.server.player_count(), 1);
    h.rejoin(b, "Bea");
    assert_eq!(h.refusal(b).map(|r| r.0), Some(RefuseReason::Identity), "the bucket world checks the shared list");
    assert!(!h.w.server.drop_player(ib, "", "gone", h.w.now));
}

/// Sends one of the client's own script events (the console's commands and quit reasons, protocol 36).
fn internal(h: &mut Host, c: usize, name: &str, args: &[Arg]) {
    for e in netevent::split(name, &netevent::pack(args)).unwrap() {
        h.w.clients[c].link.send_event(e);
    }
    h.run(8);
}

#[test]
fn console_commands_are_private_and_need_the_players_own_permissions() {
    let clock = Arc::new(AtomicU64::new(7_000_000));
    let mut h = Host::boot(&data_dir("console"), &clock, &[]);
    let (a, b) = (h.w.add(cfg("Ari", "")), h.w.add(cfg("Bea", "")));
    h.run(10);
    let ib = h.id(b);
    // A mistyped line may hold a password: the others never see it, unlike an unknown /command in the chat.
    let heard = chat(&h.w.clients[b]).len();
    internal(&mut h, a, COMMAND_EVENT, &[Arg::Str(b"conect play.example.com hunter2".to_vec())]);
    assert_eq!(chat(&h.w.clients[b]).len(), heard);
    let answer = chat(&h.w.clients[a]).last().unwrap().clone();
    assert_eq!(answer.0, 0);
    assert!(!answer.1.contains("hunter2"), "{answer:?}");
    // Typing it in the console gives nobody a permission.
    internal(&mut h, a, COMMAND_EVENT, &[Arg::Str(format!("clientkick {ib} bye").into_bytes())]);
    assert!(h.w.clients[b].link.player_id().is_some());
    h.console(&format!("add_ace identifier.{} command.clientkick allow", sixm("Ari")));
    internal(&mut h, a, COMMAND_EVENT, &[Arg::Str(format!("clientkick {ib} bye").into_bytes())]);
    assert!(closed_removed(&h.w.clients[b]));
    // Nonsense is dropped, and a flood is held to the chat's command rate.
    let before = chat(&h.w.clients[a]).len();
    for bad in [vec![], vec![Arg::Int(3)], vec![Arg::Str(vec![0xff, 0xfe])], vec![Arg::Str(b"a\nb".to_vec())], vec![Arg::Str(vec![b'x'; netevent::MAX_COMMAND_LINE + 1])]] {
        internal(&mut h, a, COMMAND_EVENT, &bad);
    }
    assert_eq!(chat(&h.w.clients[a]).len(), before);
    for e in (0..60).flat_map(|_| netevent::split(COMMAND_EVENT, &netevent::pack(&[Arg::Str(b"nope".to_vec())])).unwrap()) {
        h.w.clients[a].link.send_event(e);
    }
    h.run(12);
    let answers = chat(&h.w.clients[a]).len() - before;
    assert!((1..40).contains(&answers), "{answers} answers");
    // A script can use the event no more than any other of SixM's own.
    internal(&mut h, a, "__sixm_internal:other", &[]);
    assert!(h.w.clients[a].link.player_id().is_some());
}

#[test]
fn a_player_who_quits_can_say_why() {
    let clock = Arc::new(AtomicU64::new(8_000_000));
    let mut h = Host::boot(&data_dir("quit"), &clock, &[]);
    let (a, b) = (h.w.add(cfg("Ari", "")), h.w.add(cfg("Bea", "")));
    h.run(10);
    let (ia, ib) = (h.id(a), h.id(b));
    internal(&mut h, a, QUIT_EVENT, &[Arg::Str(b"dinner is ready".to_vec())]);
    assert_eq!(h.w.server.player_count(), 2, "the reason alone doesn't end the session");
    let bye = h.w.clients[a].link.bye();
    let from = h.w.clients[a].addr;
    h.w.put(None, from, bye);
    let bye = h.w.clients[b].link.bye();
    let from = h.w.clients[b].addr;
    h.w.put(None, from, bye);
    h.run(4);
    assert!(h.log.contains(&format!("left #{ia} Ari: quit: dinner is ready")), "{:?}", h.log);
    assert!(h.log.contains(&format!("[leave] dropped\t{ia}\tquit: dinner is ready")), "{:?}", h.log);
    assert!(h.log.contains(&format!("left #{ib} Bea: bye")), "{:?}", h.log);
}
