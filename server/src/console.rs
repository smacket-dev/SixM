//! SixM v0.4: the one command dispatcher for the server console, `server.cfg` (and the files it
//! runs with `exec`) and player chat commands. Written from FiveM's public
//! [server commands](https://docs.fivem.net/docs/server-manual/server-commands/) and
//! [convars](https://docs.fivem.net/docs/scripting-reference/convars/) pages only.
//!
//! It routes resource commands (`start`, `stop`, `restart`, `ensure`, `refresh`) to the resource
//! manager, ACE commands to [`Perms::console`], `set`/`seta`/`setr`/`sets` and bare convar names to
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
use crate::dashboard::audit::Outcome;
use crate::records::{self, Kind as Act, Records, Who};
use crate::convar::{withheld, Convars, Kind, ARCHIVE_FILE};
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
    Dashboard(&'a str, crate::dashboard::auth::Role),
    /// SixM: a resource's `ExecuteCommand`, with its name: the console's reach, except what only the operator may set
    /// ([`operator_only`]), and only for commands the operator let that resource run: it needs `command.<name>` on
    /// its principal `resource.<name>`, also in files it runs with `exec`.
    Script(&'a str),
    /// SixM: the remote console ([`crate::rcon`]), which checked the password: the console's reach, except the remote
    /// console's own settings and players' addresses.
    Rcon,
}

/// SixM: who may use the remote console is the operator's to say, at the server itself: a script or player who may use
/// `set` must not let themselves in, and a guessed password must not become the only one that works.
/// `sets`: the convar the line would set, in lower case.
fn remote_access(sets: Option<&str>) -> Option<&'static str> {
    let name = sets?;
    (name == crate::rcon::PASSWORD || name.starts_with("sixm_rcon"))
        .then_some("Error: rcon_password and sixm_rcon* convars can only be set by the operator (server.cfg, the console or the dashboard)")
}

/// SixM: why a script may not run this command: it could lift its own limits.
fn operator_only(word: &str, sets: Option<&str>) -> Option<&'static str> {
    if word == "add_convar_permission" {
        return Some("Error: only the operator can give convars to resources (server.cfg or the console)");
    }
    if word == "add_filesystem_permission" {
        return Some("Error: only the operator can let resources use each other's files (server.cfg or the console)");
    }
    if word == "resource_limit" {
        return Some("Error: only the operator can change resource limits (server.cfg or the console)");
    }
    if word == "profiler" {
        return Some("Error: only the operator can use the profiler (the console or the dashboard)");
    }
    if crate::proxies::COMMANDS.contains(&word) {
        return Some("Error: only the operator can choose where players download from (server.cfg or the console)");
    }
    let name = sets?;
    if name == crate::proxies::RANGES || name == crate::proxies::PROXY_ONLY {
        return Some("Error: only the operator can say which proxies to trust (server.cfg or the console)");
    }
    if name.starts_with("sixm_http") {
        return Some("Error: sixm_http* convars can only be set by the operator (server.cfg or the console)");
    }
    // Scripts share one database: none may turn the others' queries elsewhere.
    (name.starts_with("mysql_") || name.starts_with("sixm_mysql"))
        .then_some("Error: mysql_* and sixm_mysql* convars can only be set by the operator (server.cfg or the console)")
}

const RESOURCE: &[&str] = &["start", "stop", "restart", "ensure", "refresh"];
const CONVAR: &[&str] = &["set", "seta", "setr", "sets"];
/// FiveM's own settings, which server.cfg sets without `set` (`sv_maxclients 48`), in lower case, from its public server
/// command, OneSync and voice pages. Those SixM has no such setting for come with what to know instead.
const SETTINGS: &[(&str, Option<&str>)] = &[
    ("sv_hostname", None),
    ("sv_maxclients", None),
    ("sv_projectname", None),
    ("sv_projectdesc", None),
    ("gametype", None),
    ("mapname", None),
    ("rcon_password", None),
    ("steam_webapikey", None),
    ("sv_allowlistinstructions", None),
    ("endpoint_add_tcp", Some(PORT_NOTE)),
    ("endpoint_add_udp", Some(PORT_NOTE)),
    ("sv_licensekey", Some("SixM needs no licence key")),
    ("sv_tebexsecret", Some("SixM has no Tebex store")),
    ("sv_scripthookallowed", Some(MODS_NOTE)),
    ("sv_purelevel", Some(MODS_NOTE)),
    ("sv_enforcegamebuild", Some("SixM doesn't switch game builds; sixm_allowedHosts says which games may join")),
    ("sv_replaceexetoswitchbuilds", Some("SixM doesn't switch game builds; sixm_allowedHosts says which games may join")),
    ("sv_master1", Some("SixM lists a server only where directory in sixm-server.toml says, and nowhere without it")),
    ("sv_lan", Some("SixM uses no sign-in service, so players on the local network need no setting")),
    ("sv_endpointprivacy", Some("SixM never shows players' addresses to other players")),
    ("onesync", Some(ONESYNC_NOTE)),
    ("onesync_enabled", Some(ONESYNC_NOTE)),
    ("onesync_enableinfinity", Some(ONESYNC_NOTE)),
    ("onesync_enablebeyond", Some(ONESYNC_NOTE)),
    ("sv_entitylockdown", Some("scripts choose it for each routing bucket with SetRoutingBucketEntityLockdownMode")),
    ("sv_statebagstrictmode", Some("state_bag_strict in sixm-server.toml does this")),
    ("sv_enforcesteamauth", Some("SixM uses no sign-in service; a player is who their key says (docs/sixm/admin.md)")),
    ("voice_internal", Some(VOICE_NOTE)),
    ("voice_external_host", Some(VOICE_NOTE)),
    ("voice_external_connect", Some(VOICE_NOTE)),
    ("add_unsafe_child_process_permission", Some(PROCESS_NOTE)),
    ("add_unsafe_worker_permission", Some(PROCESS_NOTE)),
    ("banner_connecting", Some(NOT_YET)),
    ("banner_detail", Some(NOT_YET)),
    ("load_server_icon", Some(NOT_YET)),
    ("sv_appearallowlisted", Some(NOT_YET)),
    ("sv_authmaxvariance", Some(NOT_YET)),
    ("sv_authmintrust", Some(NOT_YET)),
    ("sv_devmode", Some(NOT_YET)),
    ("sv_endpoints", Some("players join the address they are given; files_address in sixm-server.toml says where the files are (docs/sixm/proxies.md)")),
    ("sv_forceindirectlisting", Some(LISTING_NOTE)),
    ("sv_listingipoverride", Some(LISTING_NOTE)),
    ("sv_listinghostoverride", Some(LISTING_NOTE)),
    ("sv_filterrequestcontrol", Some(CONTROL_NOTE)),
    ("sv_filterrequestcontrolsettletimer", Some(CONTROL_NOTE)),
    ("sv_clientconnectedtimeoutmilliseconds", None),
    ("sv_clientconnectingtimeoutmilliseconds", Some("deferral_timeout in sixm-server.toml says how long a join may take")),
    ("sv_pingintervalmilliseconds", Some("SixM's games always report often enough to be missed quickly")),
    ("sv_resourcefiledownloadtimeout", Some("a download goes on for as long as data comes, and picks up where it stopped")),
    (crate::proxies::RANGES, None),
    (crate::proxies::PROXY_ONLY, None),
    ("sv_requestparanoia", None),
    ("sv_synctickrate", Some(NOT_YET)),
];
const PROCESS_NOTE: &str = "Lua and JavaScript in SixM can't start programs or workers at all";
const VOICE_NOTE: &str = "SixM's server always carries voice itself";
const CONTROL_NOTE: &str = "no player's game can ask for another's entity in SixM, which is FiveM's strictest setting (4)";
const LISTING_NOTE: &str = "a directory lists the address the server calls it from, so leave directory in sixm-server.toml empty to keep that hidden (docs/sixm/proxies.md)";
const NOT_YET: &str = "SixM has nothing like it yet";
const PORT_NOTE: &str = "SixM listens on the port in sixm-server.toml, or --port";
const MODS_NOTE: &str = "mods_default and mods_allow in sixm-server.toml say which client mods may join";
const ONESYNC_NOTE: &str = "SixM's server always decides what each player sees, so this is always on";

fn setting(word: &str) -> Option<&'static (&'static str, Option<&'static str>)> {
    SETTINGS.iter().find(|(name, _)| *name == word)
}

/// Whether the asset port runs (`assets`) and has the public pages (`info_pages`).
#[derive(Clone, Copy, Debug)]
pub struct Web {
    pub assets: bool,
    pub info_pages: bool,
}

impl Default for Web {
    fn default() -> Self {
        Self { assets: true, info_pages: true }
    }
}

/// What to say about one of FiveM's settings that has no use here.
fn note(name: &str) -> Option<String> {
    if let Some(n) = crate::limiters::note(name) {
        return Some(n);
    }
    let (_, note) = setting(&name.to_ascii_lowercase())?;
    note.map(|n| format!("Note: {name} does nothing here: {n}."))
}

/// A name no script command takes: the operator's `rcon_password ...` line must never reach a script.
fn reserved(word: &str) -> bool {
    is_setting(word) || crate::convar::is_secret(word) || word.starts_with("sixm_")
}

/// Whether server.cfg may set `word` without `set` before it is set at all.
pub fn is_setting(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    setting(&word).is_some() || crate::limiters::is_limiter(&word)
}

const RESOURCES_OFF: &str = "Error: resources are off; set resources = \"FOLDER\" in sixm-server.toml";
/// Never run for a player.
const CONSOLE_ONLY: &[&str] =
    &["exec", "quit", "resource_limit", "profiler", "add_convar_permission", "add_filesystem_permission", "saved_entities", "add_ace", "remove_ace", "add_principal", "remove_principal", "test_ace", "list_aces", "list_principals", "fileserver_add", "fileserver_remove", "fileserver_list"];
/// What a player's role is and may do ([`Perms::command`]). Players only: the console has the ACE commands.
const ROLES: &[&str] = &["role", "perms"];
const OTHER: &[&str] = &["cmdlist", "resmon", "block_net_game_event", "unblock_net_game_event"];
/// SixM v0.5: player management (docs/sixm/admin.md). Players need `command.<name>` like any command.
/// SixM v0.6: `screenshot` (docs/sixm/screenshots.md).
/// SixM v0.6: `player` (docs/sixm/player-records.md).
const ADMIN: &[&str] = &["status", "clientkick", "kick", "ban", "unban", "banlist", "allowlist", "screenshot", "player"];
/// What `player` can do. Each needs `command.player.<it>`, so `command.player` covers them all.
const PLAYER: &[&str] = &["find", "show", "note", "warn", "undo", "export", "delete"];
/// The ACE object for seeing addresses in the ban list.
pub const SEE_ADDRESSES: &str = "players.ip";
/// SixM v0.6: server lifecycle (docs/sixm/monitoring.md). Players need `command.<name>` like any command.
const SERVER: &[&str] = &["restart_server", "update_server"];
/// `banlist` and `allowlist list` show at most this many lines.
const MAX_LIST: usize = 50;

/// The ACE object a line of these words needs: `command.<word>`, or for a command of several parts, that part's.
pub fn ace_object(words: &[String]) -> String {
    let word = words.first().map(|w| w.to_ascii_lowercase()).unwrap_or_default();
    let part = words.get(1).map(|w| w.to_ascii_lowercase()).unwrap_or_default();
    match (word.as_str(), part.as_str()) {
        ("player", p) if PLAYER.contains(&p) => format!("command.player.{p}"),
        ("allowlist", "requests" | "accept" | "refuse") => "command.allowlist.requests".into(),
        _ => format!("command.{word}"),
    }
}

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

/// A file's line without a comment after its command (`add_ace group.admin command allow # everything`): from a `#` that
/// stands alone, outside quotes. In `#ff8800` it is part of the word.
pub fn without_comment(line: &str) -> &str {
    let (mut quoted, mut before) = (false, ' ');
    for (i, c) in line.char_indices() {
        let alone = c == '#' && before.is_whitespace() && line[i + 1..].chars().next().is_none_or(char::is_whitespace);
        if alone && !quoted {
            return &line[..i];
        }
        quoted ^= c == '"';
        before = c;
    }
    line
}

/// Takes FiveM's `+command`s out of the server's command line: `(everything else, the commands' words)`. `+set` and its
/// kin have a name and a value, whatever those look like. Another command goes on until the next `+command` or `--flag`.
pub fn split_command_line(args: Vec<String>) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let starts = |a: &str| a.strip_prefix('+').is_some_and(|w| w.starts_with(|c: char| c.is_ascii_alphabetic()));
    let (mut rest, mut commands) = (Vec::new(), Vec::new());
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        if !starts(&a) {
            rest.push(a);
            continue;
        }
        let mut words = vec![a[1..].to_string()];
        if Kind::from_command(&words[0]).is_some() {
            words.extend(it.by_ref().take(2));
            if words.len() != 3 {
                return Err(format!("{a} needs a name and a value"));
            }
        } else {
            while let Some(w) = it.next_if(|w| !starts(w) && !w.starts_with("--")) {
                words.push(w);
            }
        }
        // A line of the console has no way to write these. The value stays out of the message: it may be a password.
        if words.iter().any(|w| w.contains('"') || w.contains(char::is_control)) {
            return Err(format!("{a}: double quotes and line breaks can't be used here"));
        }
        commands.push(words);
    }
    Ok((rest, commands))
}

/// What a command does to the value `seta` keeps for the next start: replace it, end it, or leave it be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Set {
    Archived,
    Plain,
    ForNow,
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
    /// Which of the server's web services run, for what is said about their settings.
    pub web: Web,
    /// SixM: the download mirrors (docs/sixm/proxies.md).
    pub file_servers: crate::proxies::FileServers,
    /// SixM v0.5: bans and the allowlist, shared with the server (`Server::set_access`).
    pub access: Shared,
    /// SixM v0.6: what the server remembers of its players.
    pub records: records::Shared,
    /// SixM v0.6: moderation by players' commands, for the audit log: who, what became of it and the line.
    pub audits: Vec<(String, Outcome, String)>,
    /// Who a script acts for ([`Console::run_for`]).
    author: Option<String>,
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
    /// SixM: `saved_entities` (`None`) and `saved_entities clear <resource>`, for the script host to carry out.
    pub saved_entities: Vec<Option<String>>,
    /// SixM: `block_net_game_event`.
    pub blocked_events: crate::limiters::Blocked,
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
            web: Web::default(),
            file_servers: Default::default(),
            access: admin::Access::default().shared(),
            records: records::Records::default().shared(),
            audits: Vec::new(),
            author: None,
            online: BTreeMap::new(),
            drops: Vec::new(),
            restarts: Vec::new(),
            updates: Vec::new(),
            screenshots: Vec::new(),
            saved_entities: Vec::new(),
            blocked_events: Default::default(),
        }
    }

    /// Sets the archived convars again, from the text of [`ARCHIVE_FILE`]. It holds nothing else: other commands in it
    /// don't run. Returns what to print.
    pub fn load_archived(&mut self, text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                continue;
            }
            let said = match tokenize(line).as_deref() {
                Ok([word, name, value]) if word.eq_ignore_ascii_case("seta") => self.set_convar(Kind::Server, Set::Archived, name, value),
                _ => vec!["Error: not a line `seta <name> \"<value>\"`".into()],
            };
            if said.iter().any(|l| l.starts_with("Error:")) {
                self.convars.keep_unread(line);
            }
            out.extend(said.into_iter().map(|l| format!("{ARCHIVE_FILE}:{}: {l}", i + 1)));
        }
        self.convars.take_unsaved(); // it is what the file has
        out
    }

    /// `set`, `seta` ([`Set::Archived`]), `setr` or `sets`. Prints nothing when it works and does what its kind says.
    fn set_convar(&mut self, kind: Kind, how: Set, name: &str, value: &str) -> Vec<String> {
        let before = self.convars.get(name).map(|c| (c.kind, info::var_fits(name, &c.value)));
        let set = match how {
            Set::Archived => self.convars.set_archived(kind, name, value),
            Set::Plain => self.convars.set(kind, name, value),
            Set::ForNow => self.convars.set_for_now(kind, name, value),
        };
        if let Err(e) = set {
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
        // SixM v0.4: scripts read convars with GetConvar, but not who may use the remote console.
        if let Some(m) = self.resources.as_mut().filter(|_| !name.eq_ignore_ascii_case(crate::rcon::PASSWORD)) {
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
        let sets = name.to_ascii_lowercase();
        match operator_only(kind.command(), Some(&sets)).or_else(|| remote_access(Some(&sets))) {
            Some(why) => vec![why.into()],
            None => self.set_convar(kind, Set::ForNow, name, value),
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
        self.records().joined(id, name, identifiers);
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
        self.records().left(id);
    }

    /// A poisoned lock only means that a reader stopped half-way: the records are whole.
    fn records(&self) -> std::sync::MutexGuard<'_, Records> {
        self.records.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// SixM v0.6: a line `resource` runs for someone it names, such as a moderator who used its menu: what the player's
    /// record says of who did it.
    pub fn run_for(&mut self, resource: &str, author: Option<&str>, line: &str) -> Vec<String> {
        self.author = author.map(|a| format!("{} ({resource})", admin::clean_to(a, 64)));
        let out = self.run(Source::Script(resource), line);
        self.author = None;
        out
    }

    /// SixM v0.8: the cheat checks kicked or banned a player: it goes on their record.
    pub fn cheat_judged(&mut self, d: &crate::anticheat::Detection) {
        let reason = format!("cheating detected ({})", d.check.name());
        match d.action {
            crate::anticheat::Action::Kick => {
                self.records().kicked(d.id, "anticheat", &reason, &reason);
            }
            crate::anticheat::Action::Ban => {
                let ban = self.access.lock().ok().and_then(|a| a.bans().find(|b| b.identifier == d.identifier).cloned());
                let mut r = self.records();
                if let (Some(ban), Some(who)) = (ban, r.who(d.id)) {
                    r.banned(who, &ban, "", &reason);
                }
            }
            _ => {}
        }
    }

    /// Runs commands from the server's command line ([`split_command_line`]): those that set convars, for which `set` is
    /// true, before `server.cfg`, and the others after it. `ran`: the file that ran as `server.cfg`, which a
    /// `+exec` of the same file doesn't run again.
    pub fn command_line(&mut self, commands: &[Vec<String>], set: bool, ran: &str) -> Vec<String> {
        let mut out = Vec::new();
        for words in commands.iter().filter(|w| Kind::from_command(&w[0]).is_some() == set) {
            if let [word, file] = &words[..] {
                let same = || Some(self.exec_path(file).ok()? == self.exec_path(ran).ok()?);
                if word.eq_ignore_ascii_case("exec") && !ran.is_empty() && same() == Some(true) {
                    continue;
                }
            }
            // For this run of the server: the archive keeps its value.
            if let ([word, name, value], true) = (&words[..], set) {
                if let Some(kind) = Kind::from_command(word).filter(|_| !word.eq_ignore_ascii_case("seta")) {
                    out.extend(self.set_convar(kind, Set::ForNow, name, value).into_iter().map(|l| format!("+{word}: {l}")));
                    continue;
                }
            }
            let line: Vec<String> = words.iter().map(|w| if w.is_empty() || w.contains(char::is_whitespace) { format!("\"{w}\"") } else { w.clone() }).collect();
            out.extend(self.run(Source::Console, &line.join(" ")).into_iter().map(|l| format!("+{}: {l}", words[0])));
        }
        out
    }

    /// [`note`], and what the server's own settings leave without a use.
    fn note(&self, name: &str) -> Option<String> {
        let key = name.to_ascii_lowercase();
        let off = if !self.web.assets && (key == "sv_requestparanoia" || key.starts_with("ratelimiter_http_")) {
            "assets = false in sixm-server.toml turns the web port off"
        } else if !self.web.info_pages && key.starts_with("ratelimiter_http_") {
            "info_pages = false in sixm-server.toml turns the pages off"
        } else {
            return note(name);
        };
        note(name).or_else(|| Some(format!("Note: {name} does nothing here: {off}.")))
    }

    /// Whether a line is `name value` for a convar that is there or one of FiveM's settings.
    pub fn sets_bare(&self, words: &[String]) -> bool {
        let [first, _, ..] = words else { return false };
        let word = first.to_ascii_lowercase();
        !is_command(&word) && self.script_command(&word).is_none() && (self.convars.get(&word).is_some() || is_setting(&word))
    }

    /// A line as logs and the audit show it: without what is, or may be, a convar's value.
    pub fn shown(&self, line: &str) -> String {
        use crate::dashboard::audit::{redact_console, words_of};
        match &words_of(line)[..] {
            [first, _, ..] if !is_command(first) && self.script_command(&first.to_ascii_lowercase()).is_none() => format!("{first} <value hidden>"),
            _ => redact_console(line),
        }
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
        // SixM v0.4: a command a resource registered (RegisterCommand). Built-in commands win.
        let script = self.script_command(&word);
        // `name value` sets a convar that is there, or one of FiveM's settings: what `set` needs, it needs.
        let bare = self.sets_bare(&words);
        let sets = if bare { Some(word.clone()) } else { args.first().filter(|_| CONVAR.contains(&word.as_str())).map(|n| n.to_ascii_lowercase()) };
        let needs = if bare { "command.set".to_string() } else { ace_object(&words) };
        if let Source::Script(_) | Source::Player(..) | Source::Rcon = src {
            if let Some(why) = remote_access(sets.as_deref()) {
                return vec![why.into()];
            }
        }
        if let Source::Script(_) = src {
            if let Some(why) = operator_only(&word, sets.as_deref()) {
                return vec![why.into()];
            }
        }
        if let Source::Player(_, name) = src {
            // Everyone may ask what they may do; who may change it is `players.role`'s to say.
            if script.is_none() && ROLES.contains(&word.as_str()) {
                // A name can be anyone's once its player has left, so a role is for someone who is here, while they are.
                if let [target, _] = args {
                    if word == "role" && !self.online.values().any(|p| p.name.eq_ignore_ascii_case(target)) {
                        return vec![format!("Error: {target} is not online. Give a role that lasts in server.cfg, with add_principal and their identifier.")];
                    }
                }
                let now = self.started.elapsed().as_micros() as u64;
                return self.perms.command(name, &format!("/{line}"), now).map(|r| r.to_sender).into_iter().collect();
            }
            if CONSOLE_ONLY.contains(&word.as_str()) {
                return vec![format!("Error: `{word}` runs only from the server console.")];
            }
            let known = is_command(&word) || script.is_some() || bare || (args.is_empty() && self.convars.get(&word).is_some());
            if !known {
                return vec![unknown(first)];
            }
            // FiveM: a script command is open to everyone unless it was registered as restricted.
            let needs_ace = script != Some(false);
            if needs_ace && !self.perms.ace_allowed(name, &needs) {
                self.audit(src, &word, Outcome::Denied, line);
                return vec![format!("Error: access denied for command `{word}` (needs {needs}).")];
            }
        }
        if let Source::Script(resource) = src {
            let known = is_command(&word) || script.is_some() || bare || (args.is_empty() && self.convars.get(&word).is_some());
            if known && script != Some(false) && !self.perms.resource_allowed(resource, &needs) {
                let who = resource_principal(resource);
                return vec![format!("Error: {resource} may not run `{word}`. To allow it, put this in server.cfg: add_ace {who} {needs} allow")];
            }
        }
        if script.is_some() {
            let source = match src {
                Source::Console | Source::Dashboard(..) | Source::Script(_) | Source::Rcon => 0,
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
                    [name, value] => {
                        let how = match src {
                            _ if w == "seta" => Set::Archived,
                            Source::Script(_) => Set::ForNow,
                            _ => Set::Plain,
                        };
                        let mut out = self.set_convar(kind, how, name, value);
                        // Kept for scripts that read it, but an owner must not think that it works.
                        out.extend(self.note(name).filter(|_| !matches!(src, Source::Script(_))));
                        out
                    }
                    _ => vec![format!("Error: usage: {w} <name> <value> (quote a value with spaces: {w} sv_hostname \"My server\")")],
                }
            }
            "exec" => match args {
                [file] => self.exec_as(if let Source::Script(_) = src { src } else { Source::Console }, file),
                _ => vec!["Error: usage: exec <file> or exec @<resource>/<file>".into()],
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
            // SixM: what scripts keep across restarts (docs/sixm/saved-entities.md). The next pump answers.
            "saved_entities" => match args {
                [] => {
                    self.saved_entities.push(None);
                    Vec::new()
                }
                [verb, resource] if verb == "clear" => {
                    self.saved_entities.push(Some(resource.clone()));
                    Vec::new()
                }
                _ => vec!["Error: usage: saved_entities [clear <resource>]".into()],
            },
            // SixM: FiveM's `add_convar_permission <resource> read <convar>`.
            "add_convar_permission" => match args {
                [resource, access, name] if access.eq_ignore_ascii_case("read") && !resource.is_empty() && crate::convar::valid_name(name) => {
                    let Some(m) = &mut self.resources else { return vec![RESOURCES_OFF.into()] };
                    let known = m.discovery().resources.iter().any(|r| r.name == *resource);
                    m.runtime_mut().permit_convar(resource, name);
                    let mut out = Vec::new();
                    if !known {
                        out.push(format!("Warning: there is no resource {resource}, so this lets nobody read {name}"));
                    }
                    if self.convars.get(name).is_some_and(|c| c.kind != Kind::Server && !withheld(c.kind, name)) {
                        out.push(format!("Warning: {name} is public (setr or sets): players and their scripts still get it"));
                    }
                    out
                }
                _ => vec!["Error: usage: add_convar_permission <resource> read <convar>".into()],
            },
            // SixM: FiveM's `add_filesystem_permission <resource> write <resource>`. `read` is SixM's.
            "add_filesystem_permission" => match args {
                [resource, access, target] if !resource.is_empty() && ["read", "write"].iter().any(|a| access.eq_ignore_ascii_case(a)) => {
                    let Some(m) = &mut self.resources else { return vec![RESOURCES_OFF.into()] };
                    let known = |name: &String| m.discovery().resources.iter().any(|r| r.name == *name);
                    let out = [resource, target].into_iter().filter(|r| !known(r)).map(|r| format!("Warning: there is no resource {r}")).collect();
                    m.runtime_mut().permit_files(resource, access.eq_ignore_ascii_case("write"), target);
                    out
                }
                _ => vec!["Error: usage: add_filesystem_permission <resource> read|write <other resource>".into()],
            },
            // SixM: FiveM's commands for game events that players may not cause (limiters.rs).
            "block_net_game_event" | "unblock_net_game_event" => match args {
                [name] => match self.blocked_events.set(name, word.starts_with("block")) {
                    Ok(()) => Vec::new(),
                    Err(e) => vec![format!("Error: {e}")],
                },
                _ => vec![format!("Error: usage: {word} <event>, such as FIRE_EVENT")],
            },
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
            // SixM: records what scripts spend their time on (docs/sixm/profiler.md).
            "profiler" => {
                let dir = self.base.join("profiles");
                let Some(m) = &mut self.resources else { return vec![RESOURCES_OFF.into()] };
                m.runtime_mut().profiler(args, &dir).unwrap_or_else(|e| vec![format!("Error: {e}")])
            }
            // SixM: FiveM's download mirrors (docs/sixm/proxies.md).
            w if crate::proxies::COMMANDS.contains(&w) => {
                let mut out = self.file_servers.command(w, args);
                if !self.web.assets && w == "fileserver_add" && out.is_empty() {
                    out.push("Note: this does nothing here: assets = false in sixm-server.toml".into());
                }
                out
            }
            w if CONSOLE_ONLY.contains(&w) => self.perms.console(line).into_iter().collect(),
            w if ADMIN.contains(&w) => {
                let out = self.admin(src, w, args);
                let failed = out.iter().any(|l| l.starts_with("Error:"));
                self.audit(src, w, if failed { Outcome::Failed } else { Outcome::Ok }, line);
                out
            }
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
            _ if (bare || args.is_empty() && self.convars.get(&word).is_none()) && self.note(&word).is_some() => self.note(&word).into_iter().collect(),
            _ if bare => {
                let [value] = args else {
                    return vec![format!("Error: usage: {first} <value> (quote a value with spaces: {first} \"My server\")")];
                };
                // It stays as it was made: `setr` replicated, `seta` kept.
                let (name, kind, archived) = self.convars.get(&word).map_or((first.clone(), Kind::Server, false), |c| (c.name.clone(), c.kind, c.archived.is_some()));
                let how = match src {
                    Source::Script(_) => Set::ForNow,
                    _ if archived => Set::Archived,
                    _ => Set::Plain,
                };
                self.set_convar(kind, how, &name, value)
            }
            _ => match self.convars.get(&word).filter(|_| args.is_empty()) {
                Some(c) => vec![c.to_string()],
                None => vec![unknown(first)],
            },
        }
    }

    /// Runs every line of a file as the console, as `exec` does. Each printed line starts with
    /// `file:line:`. A failed line does not stop the lines after it. A file that is already
    /// running (a loop) or nesting past [`MAX_EXEC_DEPTH`] is refused and runs nothing.
    pub fn exec(&mut self, file: &str) -> Vec<String> {
        self.exec_as(Source::Console, file)
    }

    /// The file `exec` names: in the server's data folder, or `@resource/file` in the folder of a resource, which need
    /// not run (what it `provide`s names it too). A resource's file is never outside its folder.
    fn exec_path(&self, file: &str) -> Result<PathBuf, String> {
        let Some(inside) = file.strip_prefix('@') else {
            let path = self.base.join(file);
            return path.canonicalize().map_err(|e| format!("can't open {}: {e}", path.display()));
        };
        let (name, rel) = inside.split_once('/').filter(|(n, r)| !n.is_empty() && !r.is_empty()).ok_or("write it as @resource/file.cfg")?;
        let m = self.resources.as_ref().ok_or("resources are off; set resources = \"FOLDER\" in sixm-server.toml")?;
        let found = m.discovery();
        let r = found
            .get(name)
            .or_else(|| found.provided().get(name).and_then(|by| found.get(by)))
            .ok_or_else(|| format!("there is no resource {name}"))?;
        match sixm_resources::files::resolve_existing(&found.root.join(&r.path), rel) {
            Ok(Some(p)) if p.is_file() => Ok(p),
            Ok(_) => Err(format!("there is no file {rel} in {name}")),
            Err(e) => Err(e.to_string()),
        }
    }

    fn exec_as(&mut self, src: Source, file: &str) -> Vec<String> {
        let real = match self.exec_path(file) {
            Ok(p) => p,
            Err(e) => return vec![format!("Error: exec {file}: {e}")],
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
            Err(e) => return vec![format!("Error: exec {file}: can't read it: {e}")],
        };
        self.stack.push(real);
        let mut out = Vec::new();
        for (i, line) in text.lines().enumerate() {
            for l in self.run(src, without_comment(line)) {
                out.push(format!("{file}:{}: {l}", i + 1));
            }
        }
        self.stack.pop();
        out
    }

    /// Notes a player's moderation command for the audit log. The dashboard, the remote console and scripts keep their
    /// own notes, and the console is the operator's.
    fn audit(&mut self, src: Source, word: &str, outcome: Outcome, line: &str) {
        let Source::Player(id, name) = src else { return };
        if ADMIN.contains(&word) && word != "status" && self.audits.len() < 256 {
            self.audits.push((format!("#{id} {name}"), outcome, line.to_string()));
        }
    }

    /// SixM v0.5: `status`, `clientkick`/`kick`, `ban`, `unban`, `banlist` and `allowlist`.
    fn admin(&mut self, src: Source, word: &str, args: &[String]) -> Vec<String> {
        let by = match src {
            Source::Console => "console".to_string(),
            Source::Rcon => "remote console".to_string(),
            Source::Script(resource) => self.author.clone().unwrap_or_else(|| format!("resource {resource}")),
            Source::Player(_, name) => name.to_string(),
            Source::Dashboard(op, _) => format!("{op} (dashboard)"),
        };
        if word == "player" {
            return self.player_command(src, &by, args);
        }
        let see_addresses = self.sees_addresses(src);
        // Locked before the records, wherever both are.
        let Ok(mut access) = self.access.lock() else { return vec!["Error: the ban list is unavailable".into()] };
        let mut records = self.records.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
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
                records.kicked(id, &by, &reason, &reason);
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
                let before = access.bans().find(|b| b.identifier == identifier).cloned();
                match access.ban(&identifier, secs, &by, &reason) {
                    Ok(w) => saved(&mut out, w),
                    Err(e) => return vec![format!("Error: {e}")],
                }
                if let Some(b) = before {
                    records.lifted(&b, "a newer ban", false);
                }
                let ban = access.bans().find(|b| b.identifier == identifier).cloned();
                let term = ban.as_ref().map(|b| b.term(access.now())).unwrap_or_default();
                let tell = if reason.is_empty() { format!("banned ({term})") } else { format!("banned: {reason} ({term})") };
                let mut kicked = Vec::new();
                for (id, p) in &self.online {
                    if p.identifiers.iter().any(|i| i.eq_ignore_ascii_case(&identifier)) {
                        self.drops.push(Drop { id: *id, reason: tell.clone(), why: format!("banned by {by}") });
                        kicked.push(format!("#{id} {:?}", p.name));
                    }
                }
                if let Some(ban) = &ban {
                    // On an address, it goes on the record of whoever was there with it.
                    let mut whom: Vec<Who> = Who::parse(&identifier).into_iter().collect();
                    if whom.is_empty() {
                        whom = self.online.iter().filter(|(_, p)| p.identifiers.iter().any(|i| i.eq_ignore_ascii_case(&identifier))).filter_map(|(id, _)| records.who(*id)).collect();
                    }
                    for who in whom {
                        records.banned(who, ban, length, &tell);
                    }
                }
                let who = if kicked.is_empty() { String::new() } else { format!(", removed {}", kicked.join(", ")) };
                out.insert(0, format!("Banned {} ({term}){who}.", shown_identifier(&identifier, see_addresses)));
                out
            }
            ("ban", _) => vec!["Error: usage: ban <server ID or identifier> <perm or length like 30m, 12h, 7d, 2w> [reason]".into()],
            ("unban", [target]) => match lift(&mut access, &mut records, target, &by) {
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
                    out.push(format!("{} {}, by {} {} ago{reason}", shown_identifier(&b.identifier, see_addresses), b.term(now), b.by, admin::span(now.saturating_sub(b.at))));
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
                        if let (true, Some(who)) = (changed, Who::parse(&identifier)) {
                            records.allowlisted(who, add, &by);
                        }
                        out
                    }
                    Err(e) => vec![format!("Error: {e}")],
                }
            }
            // SixM v0.6: who asked for a place, and a moderator's answer.
            ("allowlist", [sub]) if sub.eq_ignore_ascii_case("requests") => {
                let now = access.now();
                let mut out = vec![format!("{} requests", access.requests().count())];
                out.extend(access.requests().take(MAX_LIST).map(|r| format!("{} {:?} {} {} ago", r.code, r.name, r.identifier, admin::span(now.saturating_sub(r.at)))));
                out
            }
            ("allowlist", [sub, code]) if sub.eq_ignore_ascii_case("accept") || sub.eq_ignore_ascii_case("refuse") => {
                let accept = sub.eq_ignore_ascii_case("accept");
                match access.answer(code, accept) {
                    Ok((r, w)) => {
                        let mut out = vec![if accept { format!("{:?} ({}) is on the allowlist now and can join.", r.name, r.identifier) } else { format!("Refused the request of {:?} ({}).", r.name, r.identifier) }];
                        saved(&mut out, w);
                        records.request_event(if accept { "approved" } else { "denied" }, &r, Some(&by));
                        out
                    }
                    Err(e) => vec![format!("Error: {e} (allowlist requests shows them)")],
                }
            }
            ("allowlist", [sub]) if sub.eq_ignore_ascii_case("list") => {
                let all: Vec<&str> = access.allowed().collect();
                let state = if access.allowlist_on { "on" } else { "off (set sv_allowlist true to use it)" };
                let mut out = vec![format!("allowlist {state}, {} entries", all.len())];
                out.extend(all.iter().take(MAX_LIST).map(|s| shown_identifier(s, see_addresses).to_string()));
                if all.len() > MAX_LIST {
                    out.push(format!("and {} more (see {})", all.len() - MAX_LIST, admin::ALLOWLIST_FILE));
                }
                out
            }
            _ => vec!["Error: usage: allowlist add|remove <server ID or identifier>, allowlist list, allowlist requests, or allowlist accept|refuse <code>".into()],
        }
    }

    /// Whether addresses in the ban list are for `src` to see.
    fn sees_addresses(&self, src: Source) -> bool {
        match src {
            Source::Console => true,
            // As with `status`: they'd cross the network unencrypted.
            Source::Rcon => false,
            Source::Player(_, name) => self.perms.ace_allowed(name, SEE_ADDRESSES),
            Source::Script(resource) => self.perms.resource_allowed(resource, SEE_ADDRESSES),
            Source::Dashboard(op, role) => crate::dashboard::authorize(self.perms.acl(), op, role, SEE_ADDRESSES).is_ok(),
        }
    }

    /// SixM v0.6: `player ...` (docs/sixm/player-records.md).
    fn player_command(&mut self, src: Source, by: &str, args: &[String]) -> Vec<String> {
        const USAGE: &str = "usage: player find [name or identifier] | show <player> | note <player> <text> | warn <player> <reason> | undo <action> | export <player> | delete <player>";
        let Some((verb, args)) = args.split_first() else { return vec![format!("Error: {USAGE}")] };
        let verb = verb.to_ascii_lowercase();
        let whom = |c: &Self, target: &str| -> Result<Who, String> {
            if let Some((who, _)) = c.records().of_action(target) {
                return Ok(who);
            }
            let who = Who::parse(&c.identifier(target)?).ok_or("name a player by server ID or sixm: identifier")?;
            c.records().get(who).map(|_| who).ok_or_else(|| format!("there is no record of {who}"))
        };
        let result = match (verb.as_str(), args) {
            ("find", words) => {
                let r = self.records();
                let (total, found) = r.find(&words.join(" "), 20);
                let now = r.now();
                let mut out = vec![format!("{total} players")];
                out.extend(found.iter().map(|f| {
                    let seen = f.online.map_or_else(|| format!("here {} ago", admin::span(now.saturating_sub(f.last))), |i| format!("here as #{i}"));
                    let count = |n: usize, one: &str| if n == 0 { String::new() } else { format!(", {n} {one}{}", if n == 1 { "" } else { "s" }) };
                    let [notes, warns, kicks, bans] = f.counts;
                    format!("{:?} {} {seen}{}{}{}{}", f.name, f.who, count(warns, "warning"), count(kicks, "kick"), count(bans, "ban"), count(notes, "note"))
                }));
                if total > found.len() {
                    out.push(format!("and {} more", total - found.len()));
                }
                Ok(out)
            }
            ("show", [target]) => whom(self, target).map(|who| self.show_player(who)),
            ("note" | "warn", [target, text @ ..]) if !text.join(" ").trim().is_empty() => whom(self, target).and_then(|who| {
                let text = text.join(" ");
                let mut r = self.records();
                let id = if verb == "note" { r.note(who, by, &text) } else { r.warn(who, by, &text) };
                let id = id.ok_or("there is no record of that player")?;
                let name = r.get(who).map_or(String::new(), |p| p.name().to_string());
                Ok(vec![match (verb.as_str(), r.online_id(who)) {
                    ("note", _) => format!("Noted on {name:?} ({id})."),
                    (_, Some(_)) => format!("Warned {name:?} ({id}). They have to confirm it."),
                    _ => format!("Warned {name:?} ({id}). They see it at their next visit."),
                }])
            }),
            ("undo", [action]) => self.undo(src, by, action),
            ("export", [target]) => whom(self, target).and_then(|who| {
                let r = self.records();
                let (json, now) = (r.json(who).ok_or("there is no record of that player")?, r.now());
                drop(r);
                let dir = self.base.join("exports");
                let file = dir.join(format!("player-{}-{now}.json", &who.to_string()[5..17]));
                std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, json)).map_err(|e| format!("can't write {}: {e}", file.display()))?;
                Ok(vec![format!("Wrote exports/{}.", short(&file))])
            }),
            ("delete", [target]) => whom(self, target).map(|who| {
                let id = who.to_string();
                let banned = self.access.lock().is_ok_and(|mut a| {
                    a.forget_request(&id);
                    let banned = a.bans().any(|b| b.identifier == id);
                    banned
                });
                self.records().delete(who);
                let mut out = vec![format!("Deleted the record of {who}.")];
                if banned {
                    out.push(format!("They are still banned, with the reason in the ban list: unban {who} lifts it."));
                }
                out
            }),
            _ => Err(USAGE.into()),
        };
        result.unwrap_or_else(|e| vec![format!("Error: {e}")])
    }

    fn show_player(&self, who: Who) -> Vec<String> {
        let r = self.records();
        let Some(p) = r.get(who) else { return vec![format!("Error: there is no record of {who}")] };
        let now = r.now();
        let ago = |t: u64| admin::span(now.saturating_sub(t));
        let seen = r.online_id(who).map_or_else(|| format!("here {} ago", ago(p.last)), |i| format!("here as #{i}"));
        let mut out = vec![
            format!("{:?} {who} {seen}", p.name()),
            format!("first visit {} ago, {} visits, {} played", ago(p.first), p.visits, admin::span(p.played)),
        ];
        if p.names.len() > 1 {
            out.push(format!("names: {}", p.names.join(", ")));
        }
        for a in p.actions.iter().rev().take(MAX_LIST) {
            let state = Some(a.state(now)).filter(|s| !s.is_empty()).map_or(String::new(), |s| format!(" ({s})"));
            let reason = if a.reason.is_empty() { String::new() } else { format!(": {}", a.reason) };
            out.push(format!("{} {} by {} {} ago{reason}{state}", a.id, a.kind.name(), a.by, ago(a.at)));
        }
        if p.actions.len() > MAX_LIST {
            out.push(format!("and {} older", p.actions.len() - MAX_LIST));
        }
        out
    }

    /// Takes an action back; a ban is lifted too, which needs what `unban` does.
    fn undo(&mut self, src: Source, by: &str, action: &str) -> Result<Vec<String>, String> {
        let (who, a) = self.records().of_action(action).map(|(w, a)| (w, a.clone())).ok_or_else(|| format!("there is no action {action}"))?;
        let mut out = Vec::new();
        // One that is over is no longer in the ban list, but a newer one of the same player may be.
        if a.kind == Act::Ban && a.in_force(self.records().now()) {
            const UNBAN: &str = "command.unban";
            let may = match src {
                Source::Player(_, name) => self.perms.ace_allowed(name, UNBAN),
                Source::Script(resource) => self.perms.resource_allowed(resource, UNBAN),
                Source::Dashboard(op, role) => crate::dashboard::authorize(self.perms.acl(), op, role, UNBAN).is_ok(),
                Source::Console | Source::Rcon => true,
            };
            if !may {
                return Err(format!("{} is a ban: lifting it needs {UNBAN}", a.id));
            }
            let mut access = self.access.lock().map_err(|_| "the ban list is unavailable")?;
            let its: Vec<_> = access.bans().filter(|b| if a.address { a.is_address_ban(b) } else { b.identifier == who.to_string() }).cloned().collect();
            if its.len() > 1 {
                return Err(format!("{} could be any of {} address bans made at once: lift the right one with unban", a.id, its.len()));
            }
            if let Some(b) = its.first() {
                out.extend(access.unban(&b.identifier)?.1.map(|w| format!("Error: {w}")));
                out.push("The ban is lifted.".into());
            }
        }
        let mut r = self.records();
        r.undo(&a.id, by)?;
        out.insert(0, format!("Undid {} ({} of {:?}).", a.id, a.kind.name(), r.get(who).map_or("", |p| p.name())));
        Ok(out)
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
        if is_command(word) || reserved(word) {
            return None;
        }
        let runtime = self.resources.as_ref()?.runtime();
        // `name value` must set a convar that is kept to some resources, not hand its value to whoever took the name.
        if runtime.convar_is_kept(word) {
            return None;
        }
        runtime.command(word)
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
                // What a manifest's `permission` asks for is the operator's to give.
                for e in &outcome.events {
                    let Event::Started(name) = e else { continue };
                    let asks = m.deployed(name).and_then(|r| r.manifest.as_ref()).map(|m| &m.permissions[..]).unwrap_or_default();
                    for object in asks.iter().filter(|o| !self.perms.resource_allowed(name, o)) {
                        let who = resource_principal(name);
                        out.push(format!("Warning: {name} asks for {object}, which it doesn't have. To allow it, put this in server.cfg before it starts: add_ace {who} {object} allow"));
                    }
                }
                out
            }
            Err(e) => vec![format!("Error: {e}")],
        }
    }
}

/// An identifier for those who may not see addresses.
pub fn shown_identifier(identifier: &str, see_addresses: bool) -> &str {
    if see_addresses || !identifier.starts_with("ip:") {
        identifier
    } else {
        "ip:<hidden>"
    }
}

/// Lifts the ban on `target`, on the records too.
fn lift(access: &mut admin::Access, records: &mut Records, target: &str, by: &str) -> Result<(bool, Option<String>), String> {
    let identifier = admin::parse_identifier(target)?;
    let ban = access.bans().find(|b| b.identifier == identifier).cloned();
    let done = access.unban(&identifier)?;
    if let Some(b) = ban {
        records.lifted(&b, by, true);
    }
    Ok(done)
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
    struct Log(Vec<String>, Vec<(String, bool)>);

    impl Runtime for Log {
        fn start(&mut self, r: &Resource) -> Result<(), String> {
            self.0.push(format!("+{}", r.name));
            Ok(())
        }
        fn stop(&mut self, r: &Resource) {
            self.0.push(format!("-{}", r.name));
        }
        fn command(&self, name: &str) -> Option<bool> {
            self.1.iter().find(|(n, _)| n == name).map(|(_, restricted)| *restricted)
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
    fn exec_runs_files_of_resources_and_never_leaves_their_folder() {
        let mut c = console(
            &[
                ("resources/[core]/base/fxmanifest.lua", &format!("{MANIFEST}provide 'old-base'\n")),
                ("resources/[core]/base/cfg/perms.cfg", "add_ace group.admin command allow\nset from_base 1\nexec @old-base/cfg/perms.cfg\nbogus\n"),
                ("secret.cfg", "set leaked 1\n"),
            ],
            &[],
        );
        let out = c.run(Source::Console, "exec @base/cfg/perms.cfg");
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(out[1].contains("@base/cfg/perms.cfg:3:") && out[1].contains("it would run itself"), "{out:?}");
        assert!(out[2].contains("@base/cfg/perms.cfg:4: Error: no such command `bogus`"), "{out:?}");
        assert_eq!(c.convars.value("from_base"), Some("1"));
        #[cfg(unix)]
        std::os::unix::fs::symlink(c.base.join("secret.cfg"), c.base.join("resources/[core]/base/link.cfg")).unwrap();
        for bad in ["@base/../../../secret.cfg", "@base/link.cfg", "@nobody/a.cfg", "@base/none.cfg", "@base", "@base/", "@/a.cfg", "@../secret.cfg", "@base/cfg"] {
            let out = c.run(Source::Console, &format!("exec {bad}"));
            assert!(out.len() == 1 && out[0].starts_with(&format!("Error: exec {bad}: ")), "{bad}: {out:?}");
        }
        assert_eq!(c.convars.value("leaked"), None);
        // A resource needs its own ACE for each line of the file, as for each command.
        c.run(Source::Console, "add_ace resource.base command.exec allow");
        c.run(Source::Console, "set from_base 0");
        let out = c.run(Source::Script("base"), "exec @base/cfg/perms.cfg");
        assert!(out.iter().any(|l| l.contains("base may not run `set`")), "{out:?}");
        assert_eq!(c.convars.value("from_base"), Some("0"));
    }

    #[test]
    fn what_a_manifest_asks_for_is_said_and_never_given() {
        let asks = format!("{MANIFEST}permissions {{ 'command.ensure', 'command.kick' }}\n");
        let mut c = console(&[("resources/greet/fxmanifest.lua", &asks)], &["add_ace resource.greet command.kick allow"]);
        let out = c.run(Source::Console, "ensure greet");
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[1].starts_with("Warning: greet asks for command.ensure") && out[1].ends_with("add_ace resource.greet command.ensure allow"), "{out:?}");
        assert!(c.run(Source::Script("greet"), "ensure greet")[0].contains("may not run"));
    }

    #[test]
    fn archived_convars_come_back_and_the_last_command_decides() {
        let mut c = console(&[], &[]);
        assert!(c.convars.take_unsaved().is_none());
        assert!(c.run(Source::Console, "seta motd \"Hello there\"").is_empty());
        assert!(c.run(Source::Console, "seta gone 1").is_empty());
        assert_eq!(c.run(Source::Console, "motd"), ["motd = \"Hello there\" (archived)"]);
        let text = c.convars.take_unsaved().unwrap();
        assert!(text.contains("seta gone \"1\"\nseta motd \"Hello there\"\n"), "{text}");
        // Nothing to write until one of them changes.
        c.run(Source::Console, "seta motd \"Hello there\"");
        c.run(Source::Console, "set other 1");
        assert!(c.convars.take_unsaved().is_none());
        // The same value with `set` ends it.
        c.run(Source::Console, "set gone 1");
        let text = c.convars.take_unsaved().unwrap();
        assert!(!text.contains("gone"), "{text}");
        for secret in ["rcon_password Blue-Heron7-crate", "sv_token x", "mysql_connection_string mysql://a:b@c/d"] {
            let out = c.run(Source::Console, &format!("seta {secret}"));
            assert!(out[0].contains("holds a secret") && !out[0].contains("Heron7") && !out[0].contains("a:b"), "{out:?}");
        }
        assert!(c.convars.take_unsaved().is_none());

        let mut next = console(&[], &[]);
        assert!(next.load_archived(&text).is_empty());
        assert_eq!(next.convars.value("motd"), Some("Hello there"));
        assert!(next.convars.take_unsaved().is_none(), "what was read needs no writing");
        // Only seta runs from there.
        let out = next.load_archived("add_ace group.admin command allow\nset a 1\nseta b 2 3\nseta \"c\n\nseta d 4");
        assert_eq!(out.len(), 4, "{out:?}");
        // A line with a mistake stays in the file.
        next.run(Source::Console, "seta e 5");
        let kept = next.convars.take_unsaved().unwrap();
        assert!(kept.contains("seta e \"5\"\n") && kept.contains("\nseta \"c\n") && kept.contains("\nset a 1\n"), "{kept}");
        // Scripts and the command line change it for now, and say nothing about the next start.
        next.script_convar(Kind::Server, "e", "5");
        next.script_convar(Kind::Replicated, "e", "6");
        next.command_line(&[vec!["set".into(), "motd".into(), "for now".into()]], true, "");
        assert_eq!((next.convars.value("e"), next.convars.value("motd")), (Some("6"), Some("for now")));
        assert!(next.convars.take_unsaved().is_none());
        next.run(Source::Console, "seta f 1");
        let kept = next.convars.take_unsaved().unwrap();
        assert!(kept.contains("seta e \"5\"") && kept.contains("seta motd \"Hello there\""), "{kept}");
        assert_eq!((next.convars.value("a"), next.convars.value("d")), (None, Some("4")));
    }

    #[test]
    fn plus_commands_are_taken_out_of_the_command_line() {
        let split = |s: &[&str]| split_command_line(s.iter().map(|s| s.to_string()).collect());
        let (rest, commands) = split(&["--port", "7788", "+set", "sv_hostname", "+Drift night", "+exec", "server.cfg", "--ambient", "+ensure", "chat", "+SETA", "a", "--b"]).unwrap();
        assert_eq!(rest, ["--port", "7788", "--ambient"]);
        assert_eq!(commands, [vec!["set", "sv_hostname", "+Drift night"], vec!["exec", "server.cfg"], vec!["ensure", "chat"], vec!["SETA", "a", "--b"]]);
        assert!(split(&["+set", "a"]).is_err());
        let e = split(&["+set", "rcon_password", "hun\"ter2"]).unwrap_err();
        assert!(!e.contains("ter2"), "{e}");

        let mut c = console(&[("server.cfg", "set order cfg\nset runs 1\n"), ("more.cfg", "set order more\n"), ("resources/chat/fxmanifest.lua", MANIFEST)], &[]);
        let (_, commands) = split(&["+ensure", "chat", "+exec", "./server.cfg", "+set", "order", "", "+exec", "more.cfg", "+quit"]).unwrap();
        assert!(c.command_line(&commands, true, "").is_empty());
        assert_eq!(c.convars.value("order"), Some(""));
        c.exec("server.cfg");
        c.run(Source::Console, "set runs 2");
        let out = c.command_line(&commands, false, "server.cfg");
        assert!(out.iter().any(|l| l.starts_with("+quit: Error:")), "{out:?}");
        assert_eq!((c.convars.value("order"), c.convars.value("runs")), (Some("more"), Some("2")), "server.cfg ran once");
        assert!(c.resources.as_ref().unwrap().is_running("chat"));
    }

    #[test]
    fn only_the_operator_changes_who_may_use_the_remote_console() {
        let mut c = console(&[], &["add_ace name.Kim command allow", "add_ace resource.greet command allow"]);
        for name in ["rcon_password", "sixm_rconAllowed", "RCON_Password"] {
            for src in [Source::Player(1, "Kim"), Source::Script("greet"), Source::Rcon] {
                for set in ["set", "seta", "setr", "sets"] {
                    let out = c.run(src, &format!("{set} {name} 10.0.0.1"));
                    assert!(out[0].starts_with("Error: rcon_password and sixm_rcon*"), "{out:?}");
                }
            }
            assert!(!c.script_convar(Kind::Server, name, "10.0.0.1").is_empty());
            assert_eq!(c.convars.value(name), None);
        }
        let weak = c.run(Source::Console, "set rcon_password hunter2");
        assert!(weak[0].starts_with("Error: ") && !weak[0].contains("hunter2"), "{weak:?}");
        assert!(c.run(Source::Console, "set rcon_password Blue-Heron7-crate").is_empty());
        for src in [Source::Console, Source::Rcon, Source::Player(1, "Kim"), Source::Script("greet")] {
            assert_eq!(c.run(src, "rcon_password"), ["rcon_password is set (its value is hidden)"]);
        }
        // A weak one doesn't replace it.
        c.run(Source::Console, "set rcon_password password1234");
        assert_eq!(c.convars.value("rcon_password"), Some("Blue-Heron7-crate"));
        assert!(c.run(Source::Rcon, "quit")[0].starts_with("Error:"));
        assert!(c.run(Source::Console, "set sixm_rconAllowed everyone")[0].starts_with("Error:"));
    }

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
        // A name and a value sets a convar that is there, and one of FiveM's own settings.
        assert!(c.run(Source::Console, "sv_hostname other").is_empty());
        assert_eq!(c.run(Source::Console, "sv_hostname"), ["sv_hostname = \"other\""]);
        c.run(Source::Console, "setr mode race");
        assert!(c.run(Source::Console, "mode drift").is_empty());
        assert_eq!(c.run(Source::Console, "mode"), ["mode = \"drift\" (replicated)"], "it keeps its kind");
        assert!(c.run(Source::Console, "sv_projectName \"My city\"").is_empty());
        assert!(c.run(Source::Console, "sv_hostname a b")[0].starts_with("Error: usage: sv_hostname"));
        assert!(c.run(Source::Console, "set onlyname").join("").contains("usage: set"));
        assert!(c.run(Source::Console, "set a b c").join("").contains("usage: set"));
        // Unknown and cmdlist.
        assert_eq!(c.run(Source::Console, "potato 1"), ["Error: no such command `potato`. Type cmdlist for the commands."]);
        assert!(c.run(Source::Console, "cmdlist")[0].contains("ensure, exec"));
        assert!(c.run(Source::Console, "quit")[0].starts_with("Error"));
    }

    #[test]
    fn fivems_example_server_cfg_runs() {
        // The settings of the example in FiveM's public docs (fivem-docs, static/examples/config/server.cfg).
        let cfg = r##"
# Only change the IP if you're using a server with multiple network interfaces
endpoint_add_tcp "0.0.0.0:30120"
endpoint_add_udp "0.0.0.0:30120"
ensure mapmanager
sv_scriptHookAllowed 0
#set rcon_password ""
sv_enforceGameBuild 3889
set temp_convar "hey world!"
sv_master1 ""
add_ace group.admin command allow # allow all commands
add_ace group.admin command.quit deny # but don't allow quit
add_principal identifier.fivem:1 group.admin # add the admin to the group
sv_maxclients 48
sv_licenseKey changeme
onesync on
set colour #ff8800
set tag "a # b" # kept
"##;
        let mut c = console(&[("server.cfg", cfg), ("resources/mapmanager/fxmanifest.lua", MANIFEST)], &[]);
        let out = c.exec("server.cfg");
        assert!(!out.iter().any(|l| l.contains("Error")), "{out:#?}");
        assert!(out.iter().any(|l| l.starts_with("server.cfg:3: Note: ") && l.contains("port in sixm-server.toml")), "{out:#?}");
        for (line, says) in [(6, "mods_"), (8, "sixm_allowedHosts"), (10, "directory"), (15, "licence key"), (16, "always on")] {
            assert!(out.iter().any(|l| l.starts_with(&format!("server.cfg:{line}: Note: ")) && l.contains(says)), "{line} {says}: {out:#?}");
        }
        assert!(!out.iter().any(|l| l.contains("changeme")), "a key is never printed");
        assert_eq!(c.convars.value("sv_licenseKey"), None, "nor kept");
        assert_eq!((c.convars.value("sv_maxclients"), c.convars.value("temp_convar")), (Some("48"), Some("hey world!")));
        assert_eq!((c.convars.value("colour"), c.convars.value("tag")), (Some("#ff8800"), Some("a # b")));
        assert_eq!(c.run(Source::Console, "test_ace group.admin command.quit"), ["group.admin is denied command.quit."]);
        assert_eq!(c.run(Source::Console, "test_ace group.admin command.ensure"), ["group.admin is allowed command.ensure."]);
    }

    #[test]
    fn a_bare_name_and_value_needs_what_set_needs() {
        let mut c = console(&[], &["add_ace name.kim command.set allow", "add_ace name.joe command.mood allow", "add_ace resource.greet command allow"]);
        c.run(Source::Console, "seta mood happy");
        c.run(Source::Console, "set mysql_connection_string server=db;password=x");
        c.run(Source::Console, "set rcon_password Blue-Heron7-crate");
        c.run(Source::Console, "set sixm_httpAllow none");
        // Reading `mood` is the command named after it; changing it is `set`.
        assert!(c.run(Source::Player(2, "Joe"), "mood sad")[0].contains("needs command.set"));
        assert!(c.run(Source::Player(1, "Kim"), "mood sad").is_empty());
        assert_eq!(c.convars.value("mood"), Some("sad"));
        for src in [Source::Script("greet"), Source::Player(1, "Kim"), Source::Rcon] {
            assert!(c.run(src, "rcon_password Other-Heron7-crate")[0].contains("only be set by the operator"));
        }
        for name in ["mysql_connection_string", "sixm_httpAllow"] {
            assert!(c.run(Source::Script("greet"), &format!("{name} x"))[0].contains("only be set by the operator"));
        }
        // A kept one stays kept; a script changes it for now only.
        assert!(c.run(Source::Console, "mood calm").is_empty());
        assert_eq!(c.run(Source::Console, "mood"), ["mood = \"calm\" (archived)"]);
        assert!(c.run(Source::Script("greet"), "mood wild").is_empty());
        assert_eq!(c.convars.get("mood").unwrap().archived.as_deref(), Some("calm"));
    }

    #[test]
    fn a_bare_value_keeps_the_kind_a_script_gave() {
        let mut c = console(&[], &["add_ace resource.greet command allow"]);
        c.run(Source::Console, "seta mood happy");
        c.run(Source::Script("greet"), "setr mood wild");
        assert!(c.run(Source::Console, "mood calm").is_empty());
        let mood = c.convars.get("mood").unwrap();
        assert_eq!((mood.kind, mood.value.as_str(), mood.archived.as_deref()), (Kind::Replicated, "calm", Some("calm")));
    }

    #[test]
    fn a_resource_cannot_take_the_name_of_a_setting() {
        let mut c = console(&[], &[]);
        for name in ["rcon_password", "sv_licensekey", "sixm_rconallowed", "db"] {
            c.resources.as_mut().unwrap().runtime_mut().1.push((name.into(), false));
        }
        assert!(c.run(Source::Console, "rcon_password Blue-Heron7-crate").is_empty());
        assert_eq!(c.convars.value("rcon_password"), Some("Blue-Heron7-crate"), "the script never sees it");
        assert!(c.run(Source::Console, "sv_licenseKey changeme")[0].starts_with("Note: "));
        c.run(Source::Console, "set sixm_rconAllowed 25.1.2.0/24");
        assert!(c.run(Source::Console, "sixm_rconAllowed 25.1.2.3").iter().all(|l| !l.starts_with("Error")));
        assert_eq!(c.convars.value("sixm_rconAllowed"), Some("25.1.2.3"));
    }

    #[test]
    fn logs_never_show_what_may_be_a_convars_value() {
        let mut c = console(&[], &[]);
        c.run(Source::Console, "set db_url mysql://u:hunter2@db/x");
        c.resources.as_mut().unwrap().runtime_mut().1.push(("revive".into(), false));
        assert_eq!(c.shown("db_url mysql://u:hunter3@db/x"), "db_url <value hidden>");
        assert_eq!(c.shown("db_url \"hunter3 x"), "db_url <value hidden>");
        assert_eq!(c.shown("not_yet hunter3"), "not_yet <value hidden>");
        assert_eq!(c.shown("rcon_password hunter3"), "rcon_password <value hidden>");
        assert_eq!(c.shown("set db_url hunter3"), "set db_url <value hidden>");
        for line in ["revive 3", "ensure chat", "db_url"] {
            assert_eq!(c.shown(line), line);
        }
    }

    #[test]
    fn settings_without_a_use_say_so_with_set_too() {
        let mut c = console(&[], &[]);
        for line in ["setr sv_stateBagStrictMode true", "set onesync on", "sv_filterRequestControl 4", "voice_internal", "set rateLimiter_netEventFlood_rate 5", "rateLimiter_made_up_rate 5"] {
            assert!(c.run(Source::Console, line).iter().any(|l| l.starts_with("Note: ")), "{line}");
        }
        assert_eq!(c.convars.value("onesync"), Some("on"), "scripts can still read it");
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
        assert!(c.exec("@race/x.cfg")[0].contains("no resource race") || c.exec("@race/x.cfg")[0].contains("no file x.cfg"));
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
