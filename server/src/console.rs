//! SixM v0.4: the one command dispatcher for the server console, `server.cfg` (and the files it
//! runs with `exec`) and player chat commands. Written from FiveM's public
//! [server commands](https://docs.fivem.net/docs/server-manual/server-commands/) and
//! [convars](https://docs.fivem.net/docs/scripting-reference/convars/) pages only.
//!
//! It routes resource commands (`start`, `stop`, `restart`, `ensure`, `refresh`) to the resource
//! manager, ACE commands to [`Perms::console`], `set`/`setr`/`sets` and bare convar names to
//! [`Convars`], and `exec` to a file of further lines. The console is always allowed. A player
//! needs the ACE object `command.<name>`, and never gets the console-only commands (ACE changes,
//! `exec`, `quit`). SixM v0.5: player management (`status`, `clientkick`, `ban`, `unban`, `banlist`, SixM v0.6 `screenshot`,
//! `allowlist`) is ACE-gated like any other command. See docs/sixm/console.md and docs/sixm/admin.md.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sixm_resources::{Event, Manager, Runtime};
use revived_net::proto::host::HostInfo;

use crate::admin::{self, Shared};
use crate::config::perms::{ace::resource_principal, Perms};
use crate::convar::{withheld, Convars, Kind};
use revived_net::proto::info;

/// `exec` may nest this deep (a file run by a file run by ...).
pub const MAX_EXEC_DEPTH: usize = 16;

/// Who typed a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source<'a> {
    /// The server console, `server.cfg` or a file it runs: always allowed.
    Console,
    /// A player's chat command: their server ID and name. Checked against `command.<name>`
    /// (script commands only when they were registered as restricted).
    Player(u8, &'a str),
    /// SixM v0.6: a dashboard operator's name. The dashboard checked the operator's role and ACE before
    /// passing the line on ([`crate::dashboard::run_job`]); the line then runs with the console's reach.
    Dashboard(&'a str),
    /// SixM: a resource's `ExecuteCommand`, with its name: the console's reach, except what only the operator may set
    /// ([`operator_only`]), and only for commands the operator let that resource run: it needs `command.<name>` on
    /// its principal `resource.<name>`, also in files it runs with `exec`.
    Script(&'a str),
}

/// SixM: why a script may not run this command: it could lift its own limits.
fn operator_only(word: &str, args: &[String]) -> Option<&'static str> {
    if word == "resource_limit" {
        return Some("Error: only the operator can change resource limits (server.cfg or the console)");
    }
    let name = args.first().filter(|_| CONVAR.contains(&word))?.to_ascii_lowercase();
    if name.starts_with("sixm_http") {
        return Some("Error: sixm_http* convars can only be set by the operator (server.cfg or the console)");
    }
    // Scripts share one database: none may turn the others' queries elsewhere.
    (name.starts_with("mysql_") || name.starts_with("sixm_mysql"))
        .then_some("Error: mysql_* and sixm_mysql* convars can only be set by the operator (server.cfg or the console)")
}

const RESOURCE: &[&str] = &["start", "stop", "restart", "ensure", "refresh"];
const CONVAR: &[&str] = &["set", "setr", "sets"];
const RESOURCES_OFF: &str = "Error: resources are off; set resources = \"FOLDER\" in sixm-server.toml";
/// Never run for a player.
const CONSOLE_ONLY: &[&str] =
    &["exec", "quit", "resource_limit", "add_ace", "remove_ace", "add_principal", "remove_principal", "test_ace", "list_aces", "list_principals"];
/// What a player's role is and may do ([`Perms::command`]). Players only: the console has the ACE commands.
const ROLES: &[&str] = &["role", "perms"];
const OTHER: &[&str] = &["cmdlist", "resmon"];
/// SixM v0.5: player management (docs/sixm/admin.md). Players need `command.<name>` like any command.
/// SixM v0.6: `screenshot` (docs/sixm/screenshots.md).
const ADMIN: &[&str] = &["status", "clientkick", "kick", "ban", "unban", "banlist", "allowlist", "screenshot"];
/// SixM v0.6: server lifecycle (docs/sixm/monitoring.md). Players need `command.<name>` like any command.
const SERVER: &[&str] = &["restart_server", "update_server"];
/// `banlist` and `allowlist list` show at most this many lines.
const MAX_LIST: usize = 50;

fn all_commands() -> impl Iterator<Item = &'static str> {
    RESOURCE.iter().chain(CONVAR).chain(CONSOLE_ONLY).chain(OTHER).chain(ADMIN).chain(SERVER).copied()
}

/// SixM v0.5: a player the console knows is online (from the server's join and leave lines).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Online {
    pub name: String,
    /// `ip:port`, shown to the console only.
    pub endpoint: String,
    pub identifiers: Vec<String>,
    /// SixM (protocol 29): what its game says it runs on.
    pub game_host: HostInfo,
}

/// SixM v0.5: a player to remove, for the caller to pass to [`crate::Server::drop_player`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drop {
    pub id: u8,
    /// What the player is told.
    pub reason: String,
    /// The log line and scripts' `playerDropped` reason.
    pub why: String,
}

/// SixM v0.6: a `restart_server` request, for the caller's restart schedule ([`crate::restart::Restarts`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestartCmd {
    /// Restart in this many seconds, for this reason (may be empty).
    In { secs: u64, reason: String },
    Cancel,
    /// Say when the next restart is.
    Show,
}

/// SixM v0.6: parses `restart_server` arguments: none, `cancel`, or a delay (`10` or `10m` minutes, `90s`
/// seconds) and an optional reason.
pub fn parse_restart(args: &[String]) -> Result<RestartCmd, String> {
    const USAGE: &str = "usage: restart_server [<minutes> [reason] | <seconds>s [reason] | cancel]";
    let Some(first) = args.first() else { return Ok(RestartCmd::Show) };
    if first.eq_ignore_ascii_case("cancel") && args.len() == 1 {
        return Ok(RestartCmd::Cancel);
    }
    let lower = first.to_ascii_lowercase();
    let (num, unit) = match lower.strip_suffix('s') {
        Some(n) => (n, 1),
        None => (lower.strip_suffix('m').unwrap_or(&lower), 60),
    };
    let secs = num.parse::<u64>().ok().map(|n| n * unit).filter(|&s| s <= u64::from(crate::restart::MAX_MINUTES) * 60);
    let Some(secs) = secs else {
        return Err(format!("{USAGE} (a delay of up to {} minutes)", crate::restart::MAX_MINUTES));
    };
    Ok(RestartCmd::In { secs, reason: args[1..].join(" ") })
}

/// SixM v0.6: an `update_server` request, for the caller's [`crate::update::agent::Agent`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCmd {
    /// Say which build runs and what waits.
    Show,
    /// Look for a newer build now.
    Check,
    /// Install the newest build and restart after `secs` (`None`: a minute, or at once with nobody on).
    Now { secs: Option<u64> },
    /// Don't install the waiting build.
    Cancel,
    /// Go back to the build before this one.
    Rollback { secs: Option<u64> },
}

/// SixM v0.6: parses `update_server` arguments. Delays are written as in [`parse_restart`].
pub fn parse_update(args: &[String]) -> Result<UpdateCmd, String> {
    let usage = || "usage: update_server [check | now [<minutes>|<seconds>s] | cancel | rollback [<minutes>|<seconds>s]]".to_string();
    let Some(first) = args.first() else { return Ok(UpdateCmd::Show) };
    let secs = || match &args[1..] {
        [] => Ok(None),
        [_] => match parse_restart(&args[1..]) {
            Ok(RestartCmd::In { secs, .. }) => Ok(Some(secs)),
            _ => Err(usage()),
        },
        _ => Err(usage()),
    };
    match (first.to_ascii_lowercase().as_str(), args.len()) {
        ("check", 1) => Ok(UpdateCmd::Check),
        ("cancel", 1) => Ok(UpdateCmd::Cancel),
        ("now", _) => Ok(UpdateCmd::Now { secs: secs()? }),
        ("rollback", _) => Ok(UpdateCmd::Rollback { secs: secs()? }),
        _ => Err(usage()),
    }
}

/// `word` is a built-in command, ignoring case (convar names are not).
pub fn is_command(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    all_commands().any(|c| c == w)
}

/// A chat line that the server takes as a command instead of relaying: `/` and a built-in command word.
/// Other `/` lines are still relayed (clients have their own chat commands).
pub fn routes_chat(text: &str) -> bool {
    text.strip_prefix('/').and_then(|t| t.split(char::is_whitespace).next()).is_some_and(|w| is_command(w) || ROLES.iter().any(|r| w.eq_ignore_ascii_case(r)))
}

/// Splits a line into words. Double quotes group words (`set sv_hostname "My server"`) and are
/// removed. An unclosed quote is an error.
pub fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut in_word) = (false, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            c if c.is_whitespace() && !quoted => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if quoted {
        return Err("a double quote is not closed".into());
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

/// The console and everything it changes.
pub struct Console<R: Runtime> {
    pub perms: Perms,
    pub convars: Convars,
    /// `None`: resources are off (`resources = ""`).
    pub resources: Option<Manager<R>>,
    /// The server data folder: relative `exec` paths start here.
    pub base: PathBuf,
    /// For [`Perms::command`]'s limits.
    started: std::time::Instant,
    /// Files being run, outermost first, for loop checks.
    stack: Vec<PathBuf>,
    /// SixM v0.5: bans and the allowlist, shared with the server (`Server::set_access`).
    pub access: Shared,
    /// SixM v0.5: players online, by server ID. Kept by [`Console::joined`] and [`Console::left`].
    online: BTreeMap<u8, Online>,
    /// SixM v0.5: players kicked or banned (and scripts' `DropPlayer`), drained by the caller.
    pub drops: Vec<Drop>,
    /// SixM v0.6: `restart_server` requests, drained by the caller (which holds the schedule and answers).
    pub restarts: Vec<RestartCmd>,
    /// SixM v0.6: `update_server` requests, drained by the caller the same way.
    pub updates: Vec<UpdateCmd>,
    /// SixM v0.6: `screenshot` requests, drained by the script pump (`crate::captures`).
    pub screenshots: Vec<crate::captures::ShotRequest>,
}

impl<R: Runtime> Console<R> {
    pub fn new(perms: Perms, resources: Option<Manager<R>>, base: impl Into<PathBuf>) -> Self {
        Self {
            perms,
            convars: Convars::default(),
            resources,
            base: base.into(),
            started: std::time::Instant::now(),
            stack: Vec::new(),
            access: admin::Access::default().shared(),
            online: BTreeMap::new(),
            drops: Vec::new(),
            restarts: Vec::new(),
            updates: Vec::new(),
            screenshots: Vec::new(),
        }
    }

    /// `set`, `setr` or `sets`. Prints nothing when it works and does what its kind says.
    fn set_convar(&mut self, kind: Kind, name: &str, value: &str) -> Vec<String> {
        let before = self.convars.get(name).map(|c| (c.kind, info::var_fits(name, &c.value)));
        if let Err(e) = self.convars.set(kind, name, value) {
            return vec![format!("Error: {e}")];
        }
        // SixM v0.5: sv_allowlist turns the allowlist on or off.
        if name.eq_ignore_ascii_case("sv_allowlist") {
            if let Ok(mut a) = self.access.lock() {
                a.allowlist_on = matches!(value.to_ascii_lowercase().as_str(), "true" | "1" | "on" | "yes");
            }
        }
        // SixM (protocol 29): which game hosts may join, from the next join on.
        if name.eq_ignore_ascii_case(crate::hosts::CONVAR) {
            if let (Ok(mut a), Ok(hosts)) = (self.access.lock(), crate::hosts::Allowed::parse(value)) {
                a.hosts = hosts;
            }
        }
        // SixM v0.4: scripts read convars with GetConvar.
        if let Some(m) = &mut self.resources {
            m.runtime_mut().convar(name, value);
        }
        // Said once, not on every new value.
        if before == Some((kind, info::var_fits(name, value))) {
            return Vec::new();
        }
        match kind {
            Kind::Replicated if withheld(kind, name) => vec![format!("Warning: {name} is not sent to players: sv_ settings and secrets stay on the server")],
            Kind::ServerInfo if withheld(kind, name) => vec![format!("Warning: {name} is not shown in the server's details: it looks like a secret")],
            Kind::ServerInfo if !info::var_fits(name, value) => {
                vec![format!("Warning: {name} is too long for the server's details (at most {} bytes)", info::MAX_VAR_VALUE)]
            }
            _ => Vec::new(),
        }
    }

    /// SixM v0.4: a script's `SetConvar` and its kin: the same command, within what scripts may set.
    pub fn script_convar(&mut self, kind: Kind, name: &str, value: &str) -> Vec<String> {
        match operator_only(kind.command(), std::slice::from_ref(&name.to_string())) {
            Some(why) => vec![why.into()],
            None => self.set_convar(kind, name, value),
        }
    }

    /// A script's `StartResource` or `StopResource` (`verb`): as FiveM's, they need no ACE.
    pub fn script_resource(&mut self, verb: &str, name: &str) -> Vec<String> {
        self.resource(&format!("{verb} \"{name}\""), true)
    }

    /// SixM v0.5: a player joined. Binds its identifiers' roles and ACEs ([`Perms::bind`]) and lists it for
    /// `status`, `clientkick` and `ban`.
    pub fn joined(&mut self, id: u8, name: &str, endpoint: &str, identifiers: &[String], game_host: &HostInfo) {
        self.perms.bind(name, identifiers);
        self.perms.seat(name, id);
        self.online.insert(id, Online { name: name.to_string(), endpoint: endpoint.to_string(), identifiers: identifiers.to_vec(), game_host: game_host.clone() });
    }

    /// SixM v0.6: players online, by server ID (for the dashboard).
    pub fn online(&self) -> impl Iterator<Item = (u8, &Online)> {
        self.online.iter().map(|(id, p)| (*id, p))
    }

    /// SixM v0.5: a player left.
    pub fn left(&mut self, id: u8, name: &str) {
        self.perms.leave(name);
        self.online.remove(&id);
    }

    /// Runs one line and returns what to print, errors included (they start with `Error:`).
    /// Blank lines and comments (`#` or `//`) print nothing. Successful `set` lines print nothing,
    /// so a secret in `server.cfg` never reaches the log.
    pub fn run(&mut self, src: Source, line: &str) -> Vec<String> {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            return Vec::new();
        }
        let words = match tokenize(line) {
            Ok(w) => w,
            Err(e) => return vec![format!("Error: {e}")],
        };
        let Some(first) = words.first() else { return Vec::new() };
        let word = first.to_ascii_lowercase();
        let args = &words[1..];
        if let Source::Script(_) = src {
            if let Some(why) = operator_only(&word, args) {
                return vec![why.into()];
            }
        }
        // SixM v0.4: a command a resource registered (RegisterCommand). Built-in commands win.
        let script = if is_command(&word) { None } else { self.script_command(&word) };
        if let Source::Player(_, name) = src {
            // Everyone may ask what they may do; who may change it is `players.role`'s to say.
            if script.is_none() && ROLES.contains(&word.as_str()) {
                let now = self.started.elapsed().as_micros() as u64;
                return self.perms.command(name, &format!("/{line}"), now).map(|r| r.to_sender).into_iter().collect();
            }
            if CONSOLE_ONLY.contains(&word.as_str()) {
                return vec![format!("Error: `{word}` runs only from the server console.")];
            }
            let known = is_command(&word) || script.is_some() || (args.is_empty() && self.convars.get(&word).is_some());
            if !known {
                return vec![unknown(first)];
            }
            // FiveM: a script command is open to everyone unless it was registered as restricted.
            let needs_ace = script != Some(false);
            if needs_ace && !self.perms.ace_allowed(name, &format!("command.{word}")) {
                return vec![format!("Error: access denied for command `{word}` (needs command.{word}).")];
            }
        }
        if let Source::Script(resource) = src {
            let known = is_command(&word) || script.is_some() || (args.is_empty() && self.convars.get(&word).is_some());
            if known && script != Some(false) && !self.perms.resource_allowed(resource, &format!("command.{word}")) {
                let who = resource_principal(resource);
                return vec![format!("Error: {resource} may not run `{word}`. To allow it, put this in server.cfg: add_ace {who} command.{word} allow")];
            }
        }
        if script.is_some() {
            let source = match src {
                Source::Console | Source::Dashboard(_) | Source::Script(_) => 0,
                Source::Player(id, _) => u32::from(id),
            };
            let m = self.resources.as_mut().expect("script commands come from resources");
            return match m.runtime_mut().run_command(source, &word, args, line) {
                Ok(()) => Vec::new(),
                Err(e) => vec![format!("Error: {word}: {e}")],
            };
        }
        match word.as_str() {
            w if RESOURCE.contains(&w) => self.resource(line, matches!(src, Source::Script(_))),
            w if CONVAR.contains(&w) => {
                let kind = Kind::from_command(w).expect("convar command");
                match args {
                    [name, value] => self.set_convar(kind, name, value),
                    _ => vec![format!("Error: usage: {w} <name> <value> (quote a value with spaces: {w} sv_hostname \"My server\")")],
                }
            }
            "exec" => match args {
                [file] => self.exec_as(if let Source::Script(_) = src { src } else { Source::Console }, file),
                _ => vec!["Error: usage: exec <file>".into()],
            },
            "quit" => vec!["Error: quit works only when typed into the server console, not from a file.".into()],
            "cmdlist" => {
                let mut v: Vec<String> = all_commands().map(str::to_string).collect();
                if let Some(m) = &self.resources {
                    v.extend(m.runtime().commands());
                }
                v.sort_unstable();
                v.dedup();
                vec![format!("commands: {}; type a convar's name to read it", v.join(", "))]
            }
            // SixM: per-resource time and memory (docs/sixm/resource-limits.md).
            "resmon" | "resource_limit" => {
                let Some(m) = &mut self.resources else { return vec![RESOURCES_OFF.into()] };
                let result = match (word.as_str(), args) {
                    ("resource_limit", _) => m.runtime_mut().resource_limit(args),
                    (_, []) => m.runtime().usage_report(None),
                    (_, [name]) => m.runtime().usage_report(Some(name)),
                    _ => Err("usage: resmon [resource]".into()),
                };
                result.unwrap_or_else(|e| vec![format!("Error: {e}")])
            }
            w if CONSOLE_ONLY.contains(&w) => self.perms.console(line).into_iter().collect(),
            w if ADMIN.contains(&w) => self.admin(src, w, args),
            "restart_server" => match parse_restart(args) {
                Ok(cmd) => {
                    self.restarts.push(cmd);
                    Vec::new()
                }
                Err(e) => vec![format!("Error: {e}")],
            },
            "update_server" => match parse_update(args) {
                Ok(cmd) => {
                    self.updates.push(cmd);
                    Vec::new()
                }
                Err(e) => vec![format!("Error: {e}")],
            },
            _ => match (self.convars.get(&word), args) {
                (Some(c), []) => vec![c.to_string()],
                (Some(c), _) => vec![format!("Error: to change {}, use {} {} <value>", c.name, c.kind.command(), c.name)],
                (None, _) => vec![unknown(first)],
            },
        }
    }

    /// Runs every line of a file as the console, as `exec` does. Each printed line starts with
    /// `file:line:`. A failed line does not stop the lines after it. A file that is already
    /// running (a loop) or nesting past [`MAX_EXEC_DEPTH`] is refused and runs nothing.
    pub fn exec(&mut self, file: &str) -> Vec<String> {
        self.exec_as(Source::Console, file)
    }

    fn exec_as(&mut self, src: Source, file: &str) -> Vec<String> {
        if file.starts_with('@') {
            return vec![format!("Error: exec {file}: files inside resources (@resource/...) are not supported yet")];
        }
        let path = self.base.join(file);
        let real = match path.canonicalize() {
            Ok(p) => p,
            Err(e) => return vec![format!("Error: exec {file}: can't open {}: {e}", path.display())],
        };
        if let Some(i) = self.stack.iter().position(|p| *p == real) {
            let chain: Vec<String> = self.stack[i..].iter().chain([&real]).map(|p| short(p)).collect();
            return vec![format!("Error: exec {file}: skipped, it would run itself ({})", chain.join(" -> "))];
        }
        if self.stack.len() >= MAX_EXEC_DEPTH {
            return vec![format!("Error: exec {file}: skipped, files run each other more than {MAX_EXEC_DEPTH} deep")];
        }
        let text = match std::fs::read_to_string(&real) {
            Ok(t) => t,
            Err(e) => return vec![format!("Error: exec {file}: can't read {}: {e}", path.display())],
        };
        self.stack.push(real);
        let mut out = Vec::new();
        for (i, line) in text.lines().enumerate() {
            for l in self.run(src, line) {
                out.push(format!("{file}:{}: {l}", i + 1));
            }
        }
        self.stack.pop();
        out
    }

    /// SixM v0.5: `status`, `clientkick`/`kick`, `ban`, `unban`, `banlist` and `allowlist`.
    fn admin(&mut self, src: Source, word: &str, args: &[String]) -> Vec<String> {
        let by = match src {
            Source::Console => "console".to_string(),
            Source::Script(resource) => format!("resource {resource}"),
            Source::Player(_, name) => name.to_string(),
            Source::Dashboard(op) => format!("{op} (dashboard)"),
        };
        let Ok(mut access) = self.access.lock() else { return vec!["Error: the ban list is unavailable".into()] };
        let saved = |out: &mut Vec<String>, warning: Option<String>| out.extend(warning.map(|w| format!("Error: {w}")));
        match (word, args) {
            ("status", []) => {
                let mut out = vec![format!("{} players", self.online.len())];
                for (id, p) in &self.online {
                    let sixm = p.identifiers.iter().find(|i| i.starts_with("sixm:")).map_or("?", String::as_str);
                    // Addresses are for the console only.
                    let endpoint = if src == Source::Console { format!(" {}", p.endpoint) } else { String::new() };
                    out.push(format!("#{id} {:?} {sixm}{endpoint} on {}", p.name, p.game_host.label()));
                }
                out
            }
            ("status", _) => vec!["Error: usage: status".into()],
            ("clientkick" | "kick", [target, reason @ ..]) => {
                let Some((id, name)) = self.player(target) else {
                    return vec![format!("Error: no player with server ID {target} (type status for the list)")];
                };
                let reason = admin::clean_reason(&reason.join(" "));
                self.drops.push(Drop { id, reason: reason.clone(), why: if reason.is_empty() { format!("kicked by {by}") } else { format!("kicked by {by}: {reason}") } });
                vec![format!("Kicked #{id} {name:?}.")]
            }
            ("clientkick" | "kick", []) => vec![format!("Error: usage: {word} <server ID> [reason]")],
            ("ban", [target, length, reason @ ..]) => {
                let secs = match admin::parse_duration(length) {
                    Ok(s) => s,
                    Err(e) => return vec![format!("Error: {e}")],
                };
                let identifier = match self.identifier(target) {
                    Ok(i) => i,
                    Err(e) => return vec![format!("Error: {e}")],
                };
                let reason = admin::clean_reason(&reason.join(" "));
                let mut out = Vec::new();
                match access.ban(&identifier, secs, &by, &reason) {
                    Ok(w) => saved(&mut out, w),
                    Err(e) => return vec![format!("Error: {e}")],
                }
                let term = access.bans().find(|b| b.identifier == identifier).map(|b| b.term(access.now())).unwrap_or_default();
                let tell = if reason.is_empty() { format!("banned ({term})") } else { format!("banned: {reason} ({term})") };
                let mut kicked = Vec::new();
                for (id, p) in &self.online {
                    if p.identifiers.iter().any(|i| i.eq_ignore_ascii_case(&identifier)) {
                        self.drops.push(Drop { id: *id, reason: tell.clone(), why: format!("banned by {by}") });
                        kicked.push(format!("#{id} {:?}", p.name));
                    }
                }
                let who = if kicked.is_empty() { String::new() } else { format!(", removed {}", kicked.join(", ")) };
                out.insert(0, format!("Banned {identifier} ({term}){who}."));
                out
            }
            ("ban", _) => vec!["Error: usage: ban <server ID or identifier> <perm or length like 30m, 12h, 7d, 2w> [reason]".into()],
            ("unban", [target]) => match access.unban(target) {
                Ok((true, w)) => {
                    let mut out = vec![format!("Unbanned {}.", admin::parse_identifier(target).unwrap_or_default())];
                    saved(&mut out, w);
                    out
                }
                Ok((false, _)) => vec![format!("Error: {target} is not banned")],
                Err(e) => vec![format!("Error: {e}")],
            },
            ("unban", _) => vec!["Error: usage: unban <identifier> (banlist shows them)".into()],
            ("banlist", []) => {
                let now = access.now();
                let bans: Vec<_> = access.bans().collect();
                let mut out = vec![format!("{} bans", bans.len())];
                for b in bans.iter().rev().take(MAX_LIST) {
                    let reason = if b.reason.is_empty() { String::new() } else { format!(": {}", b.reason) };
                    out.push(format!("{} {}, by {} {} ago{reason}", b.identifier, b.term(now), b.by, admin::span(now.saturating_sub(b.at))));
                }
                if bans.len() > MAX_LIST {
                    out.push(format!("and {} older (see {})", bans.len() - MAX_LIST, admin::BANS_FILE));
                }
                out
            }
            ("banlist", _) => vec!["Error: usage: banlist".into()],
            // SixM v0.6: the player's game is asked; the picture arrives in screenshots/ a moment later.
            ("screenshot", [target, reason @ ..]) => {
                let Some((id, name)) = self.player(target) else {
                    return vec![format!("Error: no player with server ID {target} (type status for the list)")];
                };
                let reason = admin::clean_reason(&reason.join(" "));
                self.screenshots.push(crate::captures::ShotRequest { id, by: by.clone(), reason });
                vec![format!("Asking #{id} {name:?} for a screenshot; it will be in {}/ and on the dashboard.", crate::captures::SCREENSHOT_DIR)]
            }
            ("screenshot", []) => vec!["Error: usage: screenshot <server ID> [reason]".into()],
            ("allowlist", [sub, target]) if sub.eq_ignore_ascii_case("add") || sub.eq_ignore_ascii_case("remove") => {
                let identifier = match self.identifier(target) {
                    Ok(i) => i,
                    Err(e) => return vec![format!("Error: {e}")],
                };
                let add = sub.eq_ignore_ascii_case("add");
                let r = if add { access.allow(&identifier) } else { access.disallow(&identifier) };
                match r {
                    Ok((changed, w)) => {
                        let mut out = vec![match (add, changed) {
                            (true, true) => format!("Added {identifier} to the allowlist."),
                            (true, false) => format!("{identifier} is already on the allowlist."),
                            (false, true) => format!("Removed {identifier} from the allowlist."),
                            (false, false) => format!("Error: {identifier} is not on the allowlist"),
                        }];
                        saved(&mut out, w);
                        out
                    }
                    Err(e) => vec![format!("Error: {e}")],
                }
            }
            ("allowlist", [sub]) if sub.eq_ignore_ascii_case("list") => {
                let all: Vec<&str> = access.allowed().collect();
                let state = if access.allowlist_on { "on" } else { "off (set sv_allowlist true to use it)" };
                let mut out = vec![format!("allowlist {state}, {} entries", all.len())];
                out.extend(all.iter().take(MAX_LIST).map(|s| s.to_string()));
                if all.len() > MAX_LIST {
                    out.push(format!("and {} more (see {})", all.len() - MAX_LIST, admin::ALLOWLIST_FILE));
                }
                out
            }
            _ => vec!["Error: usage: allowlist add|remove <server ID or identifier>, or allowlist list".into()],
        }
    }

    /// An online player by server ID.
    fn player(&self, target: &str) -> Option<(u8, String)> {
        let id: u8 = target.trim_start_matches('#').parse().ok()?;
        self.online.get(&id).map(|p| (id, p.name.clone()))
    }

    /// A server ID (that player's `sixm:` identifier) or an identifier.
    fn identifier(&self, target: &str) -> Result<String, String> {
        if target.trim_start_matches('#').bytes().all(|b| b.is_ascii_digit()) {
            let (id, _) = self.player(target).ok_or_else(|| format!("no player with server ID {target} (type status for the list)"))?;
            return self.online[&id].identifiers.iter().find(|i| i.starts_with("sixm:")).cloned().ok_or_else(|| format!("player #{id} has no sixm: identifier"));
        }
        admin::parse_identifier(target)
    }

    /// A script command's restriction, if a running resource registered `word`.
    fn script_command(&self, word: &str) -> Option<bool> {
        self.resources.as_ref()?.runtime().command(word)
    }

    /// Commands registered by running resources, lowercase. A chat line starting with `/` and
    /// one of these goes to the console too.
    pub fn script_commands(&self) -> Vec<String> {
        self.resources.as_ref().map(|m| m.runtime().commands()).unwrap_or_default()
    }

    fn resource(&mut self, line: &str, by_script: bool) -> Vec<String> {
        let Some(m) = &mut self.resources else {
            return vec![RESOURCES_OFF.into()];
        };
        let done = if by_script { m.run_script_line(line) } else { m.run_line(line) };
        match done {
            Ok(None) => Vec::new(),
            Ok(Some(outcome)) => {
                let refreshed = outcome.events.iter().any(|e| matches!(e, Event::Refreshed { .. }));
                let mut out: Vec<String> =
                    outcome.events.iter().map(|e| if e.is_failure() { format!("Error: {e}") } else { e.to_string() }).collect();
                if refreshed {
                    out.extend(m.discovery().errors().map(ToString::to_string));
                }
                out
            }
            Err(e) => vec![format!("Error: {e}")],
        }
    }
}

fn unknown(word: &str) -> String {
    format!("Error: no such command `{word}`. Type cmdlist for the commands.")
}

/// A path's file name, for loop reports.
fn short(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::perms::RolesConfig;
    use sixm_resources::Resource;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Records starts and stops.
    #[derive(Default)]
    struct Log(Vec<String>);

    impl Runtime for Log {
        fn start(&mut self, r: &Resource) -> Result<(), String> {
            self.0.push(format!("+{}", r.name));
            Ok(())
        }
        fn stop(&mut self, r: &Resource) {
            self.0.push(format!("-{}", r.name));
        }
    }

    /// A fresh folder with `files` (relative path, text) in it.
    fn folder(files: &[(&str, &str)]) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("sixm-console-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        for (f, text) in files {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        dir
    }

    fn console(files: &[(&str, &str)], aces: &[&str]) -> Console<Log> {
        let dir = folder(files);
        let mut roles = RolesConfig::default();
        for a in aces {
            roles.set("ace", a).unwrap();
        }
        let m = Manager::new(&dir.join("resources"), Log::default());
        Console::new(Perms::new(roles), Some(m), dir)
    }

    const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta6'\n";

    #[test]
    fn update_server_parses_and_is_ace_gated() {
        let w = |s: &str| s.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        assert_eq!(parse_update(&[]), Ok(UpdateCmd::Show));
        assert_eq!(parse_update(&w("CHECK")), Ok(UpdateCmd::Check));
        assert_eq!(parse_update(&w("now")), Ok(UpdateCmd::Now { secs: None }));
        assert_eq!(parse_update(&w("now 5")), Ok(UpdateCmd::Now { secs: Some(300) }));
        assert_eq!(parse_update(&w("rollback 30s")), Ok(UpdateCmd::Rollback { secs: Some(30) }));
        for bad in ["soon", "check 1", "cancel x", "now cancel", "now later", "now 5 6"] {
            assert!(parse_update(&w(bad)).is_err(), "{bad}");
        }
        let mut c = console(&[], &[]);
        assert!(c.run(Source::Player(2, "Bob"), "update_server now")[0].contains("needs command.update_server"));
        assert!(c.updates.is_empty());
        assert!(c.run(Source::Console, "update_server now 0").is_empty());
        assert_eq!(c.updates, [UpdateCmd::Now { secs: Some(0) }]);
    }

    #[test]
    fn restart_server_parses_delays_and_is_ace_gated() {
        let w = |s: &str| s.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        assert_eq!(parse_restart(&[]), Ok(RestartCmd::Show));
        assert_eq!(parse_restart(&w("cancel")), Ok(RestartCmd::Cancel));
        assert_eq!(parse_restart(&w("10 new map")), Ok(RestartCmd::In { secs: 600, reason: "new map".into() }));
        assert_eq!(parse_restart(&w("5m")), Ok(RestartCmd::In { secs: 300, reason: String::new() }));
        assert_eq!(parse_restart(&w("90S x")), Ok(RestartCmd::In { secs: 90, reason: "x".into() }));
        assert_eq!(parse_restart(&w("0")), Ok(RestartCmd::In { secs: 0, reason: String::new() }));
        for bad in ["soon", "1441", "-1", "cancel now", "5h"] {
            assert!(parse_restart(&w(bad)).is_err(), "{bad}");
        }
        let mut c = console(&[], &["add_ace group.admin command.restart_server allow", "add_principal identifier.sixm:aa group.admin"]);
        assert!(c.run(Source::Console, "restart_server 10 \"new map\"").is_empty());
        assert_eq!(c.restarts, [RestartCmd::In { secs: 600, reason: "new map".into() }]);
        assert!(c.run(Source::Console, "restart_server soon")[0].starts_with("Error: usage"));
        c.restarts.clear();
        c.joined(1, "Ann", "25.1.2.3:1", &["sixm:aa".into()], &HostInfo::default());
        c.joined(2, "Bob", "25.1.2.4:1", &["sixm:bb".into()], &HostInfo::default());
        assert!(c.run(Source::Player(1, "Ann"), "restart_server cancel").is_empty());
        assert_eq!(c.run(Source::Player(2, "Bob"), "restart_server 1"), ["Error: access denied for command `restart_server` (needs command.restart_server)."]);
        assert_eq!(c.restarts, [RestartCmd::Cancel]);
        assert!(routes_chat("/restart_server 5"));
    }

    #[test]
    fn tokenize_groups_quotes() {
        assert_eq!(tokenize("set sv_hostname \"My  server\"").unwrap(), ["set", "sv_hostname", "My  server"]);
        assert_eq!(tokenize("  sets tags \"\"  ").unwrap(), ["sets", "tags", ""]);
        assert_eq!(tokenize("a\"b c\"d").unwrap(), ["ab cd"]);
        assert!(tokenize("set x \"open").is_err());
    }

    #[test]
    fn routes_each_kind_of_line() {
        let mut c = console(&[("resources/race/fxmanifest.lua", MANIFEST)], &[]);
        assert!(c.run(Source::Console, "   ").is_empty());
        assert!(c.run(Source::Console, "# comment").is_empty());
        assert!(c.run(Source::Console, "// comment").is_empty());
        // Resources.
        assert_eq!(c.run(Source::Console, "ensure race"), ["started race"]);
        assert_eq!(c.resources.as_ref().unwrap().runtime().0, ["+race"]);
        assert!(c.run(Source::Console, "start").join("").contains("usage"));
        // ACE.
        assert_eq!(c.run(Source::Console, "add_ace group.vip command.ensure allow"), ["Added group.vip command.ensure allow."]);
        assert_eq!(c.run(Source::Console, "test_ace group.vip command.ensure"), ["group.vip is allowed command.ensure."]);
        assert!(c.run(Source::Console, "add_ace group.vip").join("").starts_with("Error: usage"));
        // Convars: set prints nothing, a bare name reads it back.
        assert!(c.run(Source::Console, "set sv_hostname \"Drift night\"").is_empty());
        assert_eq!(c.run(Source::Console, "SV_HOSTNAME"), ["sv_hostname = \"Drift night\""]);
        assert!(c.run(Source::Console, "sv_hostname other").join("").contains("use set sv_hostname"));
        assert!(c.run(Source::Console, "set onlyname").join("").contains("usage: set"));
        assert!(c.run(Source::Console, "set a b c").join("").contains("usage: set"));
        // Unknown and cmdlist.
        assert_eq!(c.run(Source::Console, "potato 1"), ["Error: no such command `potato`. Type cmdlist for the commands."]);
        assert!(c.run(Source::Console, "cmdlist")[0].contains("ensure, exec"));
        assert!(c.run(Source::Console, "quit")[0].starts_with("Error"));
    }

    #[test]
    fn replication_flags_follow_the_command() {
        let mut c = console(&[], &[]);
        c.run(Source::Console, "set sv_secret hunter2");
        c.run(Source::Console, "setr game_mode race");
        c.run(Source::Console, "sets tags \"drift, race\"");
        assert_eq!(c.convars.get("sv_secret").unwrap().kind, Kind::Server);
        assert_eq!(c.run(Source::Console, "game_mode"), ["game_mode = \"race\" (replicated)"]);
        assert_eq!(c.run(Source::Console, "tags"), ["tags = \"drift, race\" (server info)"]);
        // An sv_ setting takes the kind but isn't sent, and the warning doesn't repeat the value.
        let out = c.run(Source::Console, "setr sv_secret hunter2");
        assert!(out[0].starts_with("Warning: sv_secret is not sent to players") && !out[0].contains("hunter2"), "{out:?}");
        assert_eq!(c.convars.replicated().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["game_mode"]);
        assert!(c.run(Source::Console, "setr plain 1").is_empty());
        assert_eq!(c.convars.replicated().count(), 2);
        assert_eq!(c.convars.server_info().map(|v| v.value.as_str()).collect::<Vec<_>>(), ["drift, race"]);
    }

    #[test]
    fn resources_off_is_a_clear_error() {
        let mut c: Console<Log> = Console::new(Perms::new(RolesConfig::default()), None, folder(&[]));
        assert!(c.run(Source::Console, "ensure race")[0].contains("resources are off"));
        assert!(c.run(Source::Console, "set a 1").is_empty(), "convars work without resources");
    }

    #[test]
    fn players_need_command_aces_and_never_get_console_only_commands() {
        let mut c = console(
            &[("resources/race/fxmanifest.lua", MANIFEST)],
            &["add_ace group.mod command.ensure allow", "add_principal name.kim group.mod", "add_ace name.kim command.add_ace allow", "add_ace builtin.everyone command.set allow", "add_ace name.sam command deny"],
        );
        c.run(Source::Console, "set sv_hostname x");
        let kim = Source::Player(1, "Kim");
        let joe = Source::Player(2, "Joe");
        assert!(c.run(joe, "ensure race")[0].contains("access denied for command `ensure`"));
        assert_eq!(c.run(kim, "ensure race"), ["started race"]);
        // A command.<name> grant cannot open the console-only commands.
        assert!(c.run(kim, "add_ace name.kim command allow")[0].contains("only from the server console"));
        assert!(c.run(kim, "exec server.cfg")[0].contains("only from the server console"));
        assert!(c.run(kim, "quit")[0].contains("only from the server console"));
        // builtin.everyone holds command.set; deny wins for sam.
        assert!(c.run(joe, "set mood happy").is_empty());
        assert!(c.run(Source::Player(3, "Sam"), "set mood sad")[0].contains("access denied"));
        assert_eq!(c.convars.value("mood"), Some("happy"));
        // Reading a convar is the command named after it.
        assert!(c.run(joe, "sv_hostname")[0].contains("access denied for command `sv_hostname`"));
        assert!(c.run(joe, "potato")[0].contains("no such command"));
        // ACE lines typed at the console still apply at once.
        c.run(Source::Console, "add_ace name.joe command.sv_hostname allow");
        assert_eq!(c.run(joe, "sv_hostname"), ["sv_hostname = \"x\""]);
    }

    #[test]
    fn chat_routing_takes_only_built_in_words() {
        for t in ["/ensure race", "/SET a b", "/exec x", "/add_ace a b allow", "/cmdlist"] {
            assert!(routes_chat(t), "{t}");
        }
        for t in ["/tp 1 2 3", "ensure race", "/", "/ ensure", "/passive", "hello /set"] {
            assert!(!routes_chat(t), "{t}");
        }
    }

    #[test]
    fn exec_runs_files_with_line_numbers() {
        let mut c = console(
            &[
                ("resources/race/fxmanifest.lua", MANIFEST),
                ("server.cfg", "# boot\nset sv_maxClients 8\nexec cfg/perms.cfg\nensure race\nensure missing\nbogus\n"),
                ("cfg/perms.cfg", "add_ace group.admin command allow\nsetr game_mode race\n"),
            ],
            &[],
        );
        let out = c.exec("server.cfg");
        assert_eq!(
            out,
            [
                "server.cfg:3: cfg/perms.cfg:1: Added group.admin command allow.",
                "server.cfg:4: started race",
                "server.cfg:5: Error: couldn't find resource missing (run refresh after adding resources)",
                "server.cfg:6: Error: no such command `bogus`. Type cmdlist for the commands.",
            ],
            "{out:#?}"
        );
        assert_eq!(c.convars.value("sv_maxclients"), Some("8"));
        assert_eq!(c.convars.value("game_mode"), Some("race"));
        assert!(c.exec("nope.cfg")[0].starts_with("Error: exec nope.cfg: can't open"));
        assert!(c.exec("@race/x.cfg")[0].contains("not supported"));
    }

    #[test]
    fn exec_loops_and_deep_nesting_are_refused() {
        let mut c = console(&[("a.cfg", "set a 1\nexec b.cfg\nset a2 1\n"), ("b.cfg", "exec a.cfg\nset b 1\n"), ("self.cfg", "exec self.cfg\n")], &[]);
        let out = c.exec("a.cfg");
        assert_eq!(out, ["a.cfg:2: b.cfg:1: Error: exec a.cfg: skipped, it would run itself (a.cfg -> b.cfg -> a.cfg)"], "{out:#?}");
        // The rest of both files still ran, and running it again works (the stack is empty).
        for v in ["a", "a2", "b"] {
            assert_eq!(c.convars.value(v), Some("1"), "{v}");
        }
        assert_eq!(c.exec("a.cfg").len(), 1);
        assert_eq!(c.exec("self.cfg"), ["self.cfg:1: Error: exec self.cfg: skipped, it would run itself (self.cfg -> self.cfg)"]);
        // A chain of distinct files, each running the next.
        let files: Vec<(String, String)> = (0..=MAX_EXEC_DEPTH).map(|i| (format!("d{i}.cfg"), format!("exec d{}.cfg\n", i + 1))).collect();
        let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let mut c = console(&refs, &[]);
        std::fs::write(c.base.join(format!("d{}.cfg", MAX_EXEC_DEPTH + 1)), "set deep 1\n").unwrap();
        let out = c.exec("d0.cfg");
        assert_eq!(out.len(), 1);
        assert!(out[0].ends_with(&format!("exec d{MAX_EXEC_DEPTH}.cfg: skipped, files run each other more than {MAX_EXEC_DEPTH} deep")), "{out:?}");
        assert_eq!(c.convars.value("deep"), None);
    }

    #[test]
    fn startup_only_convars_seal_after_boot() {
        let mut c = console(&[("server.cfg", "set sv_maxClients 129\nset sv_maxClients 12\n")], &[]);
        let out = c.exec("server.cfg");
        assert_eq!(out.len(), 1);
        assert!(out[0].starts_with("server.cfg:1: Error: sv_maxClients must be"), "{out:?}");
        c.convars.seal();
        assert!(c.run(Source::Console, "set sv_maxclients 4")[0].contains("only be set at startup"));
        assert_eq!(c.convars.value("sv_maxclients"), Some("12"));
    }

    #[test]
    fn admin_commands_check_their_arguments() {
        let mut c = console(&[], &[]);
        let id = "sixm:0123456789abcdef0123456789abcdef01234567";
        c.joined(4, "Ari", "25.1.2.3:5000", &[id.to_string(), "ip:25.1.2.3".to_string()], &HostInfo::new("larp", "1.3.1", "1.0.2.1", 0));
        assert!(c.run(Source::Console, "ban")[0].starts_with("Error: usage: ban"));
        assert!(c.run(Source::Console, "ban 4")[0].starts_with("Error: usage: ban"));
        assert!(c.run(Source::Console, "ban 4 forever")[0].contains("bad ban length"));
        assert!(c.run(Source::Console, "ban 9 1h")[0].contains("no player with server ID 9"));
        assert!(c.run(Source::Console, "ban steam:1 1h")[0].contains("is not an identifier"));
        assert!(c.run(Source::Console, "kick")[0].starts_with("Error: usage: kick"));
        assert!(c.run(Source::Console, "unban 4")[0].contains("not an identifier"));
        assert!(c.run(Source::Console, &format!("unban {id}"))[0].contains("is not banned"));
        assert!(c.run(Source::Console, "allowlist")[0].starts_with("Error: usage: allowlist"));
        assert!(c.run(Source::Console, "allowlist remove 4")[0].contains("is not on the allowlist"));
        assert!(c.drops.is_empty());
        // An IP ban reaches the player at that address; quotes group a reason.
        assert_eq!(c.run(Source::Console, "ban ip:25.1.2.3 perm \"shared  router\""), ["Banned ip:25.1.2.3 (permanent), removed #4 \"Ari\"."]);
        assert_eq!(c.drops, [Drop { id: 4, reason: "banned: shared  router (permanent)".into(), why: "banned by console".into() }]);
        c.left(4, "Ari");
        assert_eq!(c.run(Source::Console, "status"), ["0 players"]);
        assert!(c.run(Source::Console, "cmdlist")[0].contains("allowlist, ban, banlist"));
        // sv_allowlist follows the convar.
        c.run(Source::Console, "set sv_allowlist on");
        assert!(c.access.lock().unwrap().allowlist_on);
        c.run(Source::Console, "set sv_allowlist false");
        assert!(!c.access.lock().unwrap().allowlist_on);
    }
}
