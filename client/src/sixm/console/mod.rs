//! The player's own console (docs/sixm/player-console.md): what scripts, the server and SixM say, and a line to type
//! commands into. Written from FiveM's public console command list; no FiveM code was used.
//!
//! - **What it holds** ([`Screen`]): the newest lines, kept in memory only, and the lines typed. The window
//!   (`overlay::console`) shows it and puts typed lines in; the session's tick runs them ([`Console::step`]).
//! - **Who may run what.** `connect`, `disconnect`, `quit`, `bind` and the other commands of [`COMMANDS`] run only for a
//!   line the player typed here or bound to a key ([`Screen::submit`], `ClientScripts::take_bound`). A script's
//!   `ExecuteCommand`, a key mapping, a chat line or anything from the server never gets here, and no script function
//!   reads the console.
//! - **Privacy.** Lines from scripts and the server lose IP addresses, logins and values that look secret; typed lines
//!   lose their password when shown or kept for the Up key.
//! - **Limits.** Scripts and the server together may print [`LINES_PER_S`] lines a second, each up to [`MAX_LINE`]
//!   characters; the rest is counted, not kept.

pub mod parse;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use revived_net::proto::netevent::{self, Arg, COMMAND_EVENT, MAX_COMMAND_LINE, MAX_QUIT_REASON};
use sixm_lua_client::keys::{self, Bind};

use super::perf::{self, Panel};
use super::scripts::Scripts;
use crate::core::session::{Join, Leave, ToNet};
use parse::{switch, words};

/// Lines kept, and characters of one.
pub const MAX_LINES: usize = 2000;
pub const MAX_LINE: usize = 1000;
/// Typed lines the Up key goes through.
pub const MAX_HISTORY: usize = 100;
/// Lines scripts and the server may print a second, and at once after a pause.
pub const LINES_PER_S: u32 = 200;
pub const LINES_BURST: u32 = 400;
/// Command lines being worked on at once (each may `wait`), commands run a tick, and the longest `wait`.
const MAX_RUNNING: usize = 32;
const MAX_PER_TICK: usize = 16;
const MAX_WAIT_MS: u64 = 60_000;
/// Lines sent to the server at once, the time one more takes to earn (the server drops commands that come faster, and
/// takes floods for cheating), and typed lines waiting to run.
const MAX_SENT: u64 = 4;
const SEND_EVERY_US: u64 = 250_000;
const MAX_TYPED: usize = 32;

/// SixM's own commands and what `help` says about them.
pub const COMMANDS: [(&str, &str); 17] = [
    ("help", "this list"),
    ("cmdlist", "every command that runs in this game"),
    ("clear", "empty the console"),
    ("connect", "<address[:port]> [password]: leave this server and join another"),
    ("disconnect", "leave the server and stay in the game"),
    ("quit", "[reason]: leave the server and close the game"),
    ("say", "<text>: write in the chat"),
    ("wait", "<ms>: pause before the next command of the line (say hi; wait 250; say bye)"),
    ("bind", "<mapper> <key> <command>: run a command with a key; alone, list your binds"),
    ("rbind", "<resource> <mapper> <key> <command>: a bind that works while that resource runs"),
    ("unbind", "<mapper> <key>: remove your binds of a key"),
    ("resmon", "[true|false]: time and memory of this server's client scripts"),
    ("cl_drawfps", "[true|false]: frames a second"),
    ("cl_drawperf", "[true|false]: frame time, ping and packet loss"),
    ("netgraph", "[true|false]: ping, packet loss, and what goes in and out"),
    ("profiler", "record, view and save what client scripts spend their time on"),
    ("con_copyall", "copy everything the console shows"),
];

/// How a line looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Typed by the player.
    Input,
    /// SixM's answers and scripts' prints.
    Text,
    Error,
    /// From the server.
    Server,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
}

#[derive(Default)]
struct State {
    lines: VecDeque<Line>,
    /// The number of the first of them.
    first: u64,
    /// Changes with every new line and `clear`.
    version: u64,
    history: Vec<String>,
    typed: VecDeque<String>,
    /// Lines others may still print now, in millionths, and when that was counted.
    allowance: u64,
    counted_us: Option<u64>,
    left_out: u64,
    copy_all: bool,
}

/// What the console shows, shared by the session's tick and the window's thread.
#[derive(Clone, Default)]
pub struct Screen(Arc<Mutex<State>>);

/// The console of this game.
pub fn screen() -> Screen {
    static ONE: OnceLock<Screen> = OnceLock::new();
    ONE.get_or_init(Screen::default).clone()
}

/// `text` without control characters, invisible direction marks and FiveM's `^1` colour codes.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '^' if chars.peek().is_some_and(char::is_ascii_digit) => {
                chars.next();
            }
            '\t' => out.push(' '),
            '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// One line as it is kept: [`plain`], and cut to [`MAX_LINE`].
fn clean(text: &str) -> String {
    let mut out = plain(text);
    if let Some((at, _)) = out.char_indices().nth(MAX_LINE) {
        out.truncate(at);
        out.push('…');
    }
    out
}

impl Screen {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push(s: &mut State, kind: Kind, text: String) {
        s.version += 1;
        s.lines.push_back(Line { kind, text });
        if s.lines.len() > MAX_LINES {
            s.lines.pop_front();
            s.first += 1;
        }
    }

    /// SixM's own words.
    pub fn print(&self, kind: Kind, text: &str) {
        let mut s = self.state();
        for l in text.lines() {
            Self::push(&mut s, kind, clean(l));
        }
    }

    /// Lines scripts or the server wrote, at `now_us`: limited, and without what the console must not show.
    pub fn print_from<'a>(&self, lines: impl IntoIterator<Item = (Kind, &'a str)>, now_us: u64) {
        let mut s = self.state();
        const ONE: u64 = 1_000_000;
        let full = u64::from(LINES_BURST) * ONE;
        let passed = s.counted_us.replace(now_us).map_or(full, |t| now_us.saturating_sub(t).min(ONE * 60) * u64::from(LINES_PER_S));
        s.allowance = (s.allowance + passed).min(full);
        for (kind, text) in lines {
            for l in text.lines() {
                if s.allowance < ONE {
                    s.left_out += 1;
                    continue;
                }
                if s.left_out > 0 {
                    let n = std::mem::take(&mut s.left_out);
                    Self::push(&mut s, Kind::Error, format!("{n} lines left out: scripts and the server may print {LINES_PER_S} a second"));
                }
                s.allowance -= ONE;
                // Cut first: what comes in may be megabytes long, and with a margin, so a value at the end stays whole. Colour
                // codes go before secrets are looked for: `pass^1word=` would hide one.
                let head = l.char_indices().nth(MAX_LINE * 2).map_or(l, |(at, _)| &l[..at]);
                Self::push(&mut s, kind, clean(&sixm_crash::redact_shown(&plain(head))));
            }
        }
    }

    /// The player typed `line`: shown and kept for the Up key without its password, and run on the next tick.
    pub fn submit(&self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let shown = parse::hide_secrets(line);
        let mut s = self.state();
        Self::push(&mut s, Kind::Input, clean(&shown));
        if line.len() > MAX_COMMAND_LINE {
            Self::push(&mut s, Kind::Error, format!("that line is longer than {MAX_COMMAND_LINE} bytes"));
            return;
        }
        // Not kept at all if it held a secret: running it again without would be wrong.
        if shown == line && s.history.last().is_none_or(|h| h != line) {
            s.history.push(line.to_string());
            if s.history.len() > MAX_HISTORY {
                s.history.remove(0);
            }
        }
        if s.typed.len() < MAX_TYPED {
            s.typed.push_back(line.to_string());
        }
    }

    pub fn clear(&self) {
        let mut s = self.state();
        s.first += s.lines.len() as u64;
        s.lines.clear();
        s.version += 1;
    }

    pub fn version(&self) -> u64 {
        self.state().version
    }

    /// The lines, and the number of the first one.
    pub fn lines(&self) -> (u64, Vec<Line>) {
        let s = self.state();
        (s.first, s.lines.iter().cloned().collect())
    }

    pub fn history(&self) -> Vec<String> {
        self.state().history.clone()
    }

    /// `con_copyall` was typed since the last call: the window puts everything on the clipboard.
    pub fn take_copy_all(&self) -> bool {
        std::mem::take(&mut self.state().copy_all)
    }
}

fn left_server(out: &[ToNet]) -> bool {
    out.iter().any(|m| matches!(m, ToNet::Leave(_)))
}

/// One command line being worked on.
struct Run {
    left: VecDeque<String>,
    until_us: u64,
}

/// Finds out how to join the server a player typed: its address, and the key it must prove. Runs on a thread of its own
/// (name lookups and files).
pub type Resolve = Arc<dyn Fn(&str, String) -> Result<Join, String> + Send + Sync>;

/// Finds the server called `name` (`host:port`), whose key is remembered in `known`.
pub fn resolve(known: &std::path::Path, name: &str, password: String) -> Result<Join, String> {
    use std::net::ToSocketAddrs;
    let server = name.to_socket_addrs().ok().and_then(|mut a| a.next()).ok_or_else(|| format!("no server found at {name}"))?;
    let trust = revived_net::known::Trust::new(known, name, server, None).map_err(|e| format!("the list of known servers can't be read: {e}"))?;
    Ok(Join { name: name.to_string(), server, trust, password })
}

/// What the console's commands work on.
pub struct Env<'a> {
    pub scripts: Option<&'a mut Scripts>,
    pub joined: bool,
    /// There is a server to leave, or one being joined.
    pub busy: bool,
    pub now_us: u64,
}

/// The console's side in the session: runs what the player typed.
pub struct Console {
    pub screen: Screen,
    running: Vec<Run>,
    /// Until when the lines sent so far count.
    sent_until_us: u64,
    joining: Option<(String, Receiver<Result<Join, String>>)>,
    /// Set by the DLL's entry; without it, `connect` isn't there.
    pub resolve: Option<Resolve>,
    /// Where the profiler's files go.
    pub profiles: Option<PathBuf>,
}

impl Default for Console {
    fn default() -> Self {
        Self::new(Screen::default())
    }
}

impl Console {
    pub fn new(screen: Screen) -> Self {
        Self { screen, running: Vec::new(), sent_until_us: 0, joining: None, resolve: None, profiles: None }
    }

    /// Runs what was typed, what bound keys ask for and what waited. Returns what the net thread must do.
    pub fn step(&mut self, mut env: Env) -> Vec<ToNet> {
        let mut out = Vec::new();
        let mut lines: Vec<String> = std::mem::take(&mut self.screen.state().typed).into();
        if let Some(s) = env.scripts.as_deref_mut() {
            lines.extend(s.take_bound());
        }
        for l in lines {
            if self.running.len() >= MAX_RUNNING {
                self.error("too many commands are waiting; that one was left out");
                continue;
            }
            self.running.push(Run { left: parse::split(&l).into(), until_us: 0 });
        }
        self.joining(&mut out);
        let mut left = MAX_PER_TICK;
        self.sent_until_us = self.sent_until_us.max(env.now_us);
        let mut running = std::mem::take(&mut self.running);
        for run in &mut running {
            while left > 0 && !left_server(&out) && env.now_us >= run.until_us && self.sent_until_us - env.now_us <= (MAX_SENT - 1) * SEND_EVERY_US {
                let Some(cmd) = run.left.pop_front() else { break };
                left -= 1;
                if !run.left.is_empty() && words(parse::bare(&cmd)).first().is_some_and(|w| parse::bare(&w.text).eq_ignore_ascii_case("connect")) {
                    // The rest would go to the server being left, and may be the end of a password.
                    self.error("connect must be the last command of a line; a password with ; needs \"quotes\"");
                    run.left.clear();
                    break;
                }
                let before = out.len();
                if let Some(ms) = self.command(&cmd, &mut env, &mut out) {
                    run.until_us = env.now_us + ms.min(MAX_WAIT_MS) * 1000;
                }
                if out.len() > before {
                    self.sent_until_us += SEND_EVERY_US;
                }
            }
        }
        running.retain(|r| !r.left.is_empty());
        self.running = running;
        // What still waits was meant for the server the player leaves.
        if left_server(&out) {
            self.running.clear();
        }
        out
    }

    fn say(&self, text: impl AsRef<str>) {
        self.screen.print(Kind::Text, text.as_ref());
    }

    fn error(&self, text: impl AsRef<str>) {
        self.screen.print(Kind::Error, text.as_ref());
    }

    fn joining(&mut self, out: &mut Vec<ToNet>) {
        let Some((name, rx)) = &self.joining else { return };
        match rx.try_recv() {
            Ok(Ok(join)) => {
                self.say(format!("Connecting to {name}"));
                out.push(ToNet::Leave(Leave::Connect(Box::new(join))));
            }
            Ok(Err(why)) => self.error(format!("connect: {why}")),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.error("connect: something went wrong looking the server up"),
        }
        self.joining = None;
    }

    /// Runs one command. `Some`: wait that many milliseconds before the next one of its line.
    fn command(&mut self, line: &str, env: &mut Env, out: &mut Vec<ToNet>) -> Option<u64> {
        let line = parse::bare(line.trim_end());
        let w = words(line);
        let name = parse::bare(&w.first()?.text).to_ascii_lowercase();
        let arg = |n: usize| w.get(n).map(|w| w.text.as_str());
        // What follows the first `n` words, as typed, or the inside of the quotes around all of it.
        let rest = |n: usize| match &w[n.min(w.len())..] {
            [] => String::new(),
            [one] => one.text.clone(),
            [first, ..] => line[first.at..].trim().to_string(),
        };
        match name.as_str() {
            "help" => {
                for (c, what) in COMMANDS {
                    self.say(format!("{c:<12} {what}"));
                }
                self.say("Other commands go to this server's scripts, with your own permissions.");
            }
            "cmdlist" => {
                let mut all: Vec<String> = COMMANDS.iter().map(|(c, _)| c.to_string()).collect();
                all.extend(env.scripts.as_deref_mut().map(|s| s.commands()).unwrap_or_default());
                all.sort();
                all.dedup();
                for c in all.chunks(6) {
                    self.say(c.join("  "));
                }
            }
            "clear" => self.screen.clear(),
            "con_copyall" => self.screen.state().copy_all = true,
            "wait" => match arg(1).and_then(|a| a.parse::<u64>().ok()) {
                Some(ms) => return Some(ms),
                None => self.error("wait <ms>: how many milliseconds?"),
            },
            "say" => {
                let text = rest(1);
                if text.is_empty() {
                    self.error("say <text>");
                } else if !env.joined {
                    self.error("say: you aren't on a server");
                } else {
                    out.push(ToNet::Chat(text.chars().take(200).collect()));
                }
            }
            "connect" => self.connect(arg(1), arg(2), w.len() > 3),
            "disconnect" => {
                if self.joining.take().is_some() | env.busy {
                    out.push(ToNet::Leave(Leave::Disconnect));
                } else {
                    self.error("disconnect: you aren't on a server");
                }
            }
            "quit" => {
                let mut reason = clean(&rest(1));
                sixm_crash::cut(&mut reason, MAX_QUIT_REASON);
                self.joining = None;
                self.say("Closing the game");
                out.push(ToNet::Leave(Leave::Quit(reason)));
            }
            "bind" | "rbind" => self.bind(&name, &w, rest(if name == "bind" { 3 } else { 4 }), env),
            "unbind" => match (key(arg(1), arg(2)), env.scripts.as_deref_mut()) {
                (_, None) => self.error(NO_SCRIPTS),
                (Err(why), _) => self.error(format!("unbind <mapper> <key>: {why}")),
                (Ok(k), Some(s)) => match s.unbind(&k) {
                    0 => self.error(format!("{} has no bind", keys::label(&k))),
                    _ => self.say(format!("{} does nothing of yours any more", keys::label(&k))),
                },
            },
            "resmon" | "cl_drawfps" | "cl_drawperf" | "netgraph" => {
                let panel = match name.as_str() {
                    "resmon" => Panel::Resources,
                    "cl_drawfps" => Panel::Fps,
                    "cl_drawperf" => Panel::Perf,
                    _ => Panel::Net,
                };
                match switch(arg(1)) {
                    Ok(on) => {
                        let on = perf::set(panel, on);
                        self.say(format!("{name} {on}"));
                    }
                    Err(()) => self.error(format!("{name} [true|false]")),
                }
            }
            "profiler" => {
                let args: Vec<String> = w[1..].iter().map(|w| w.text.clone()).collect();
                match (env.scripts.as_deref_mut(), &self.profiles) {
                    (Some(s), Some(dir)) => match s.profiler(&args, dir) {
                        Ok(lines) => lines.iter().for_each(|l| self.say(l)),
                        Err(why) => self.error(format!("profiler: {why}")),
                    },
                    _ => self.error(NO_SCRIPTS),
                }
            }
            _ => {
                if env.scripts.as_deref_mut().is_some_and(|s| s.run_command(&format!("/{line}"))) {
                    return None;
                }
                // A bound `+command`'s other half, which a script needn't have.
                if name.starts_with('-') {
                    return None;
                }
                if !env.joined {
                    self.error(format!("no command \"{name}\" here, and you aren't on a server"));
                    return None;
                }
                let line = plain(line);
                match netevent::split(COMMAND_EVENT, &netevent::pack(&[Arg::Str(line.into_bytes())])) {
                    Ok(events) => out.extend(events.into_iter().map(ToNet::Raw)),
                    Err(e) => self.error(format!("not sent: {e}")),
                }
            }
        }
        None
    }

    fn connect(&mut self, server: Option<&str>, password: Option<&str>, more: bool) {
        let (Some(server), false) = (server, more) else {
            return self.error("connect <address[:port]> [password]: put a password with spaces in \"quotes\"");
        };
        let Some(resolve) = self.resolve.clone() else {
            return self.error("connect isn't available here");
        };
        let name = match parse::address(server) {
            Ok(n) => n,
            Err(why) => return self.error(format!("connect: {why}")),
        };
        let password = password.unwrap_or_default().to_string();
        let (tx, rx) = channel();
        let looked_up = name.clone();
        let started = std::thread::Builder::new().name("sixm-connect".into()).spawn(move || {
            let _ = tx.send(resolve(&looked_up, password));
        });
        match started {
            Ok(_) => self.joining = Some((name, rx)),
            Err(e) => self.error(format!("connect: {e}")),
        }
    }

    fn bind(&mut self, name: &str, w: &[parse::Word], command: String, env: &mut Env) {
        let Some(s) = env.scripts.as_deref_mut() else { return self.error(NO_SCRIPTS) };
        if w.len() == 1 {
            let binds = s.binds();
            if binds.is_empty() {
                return self.say("You have no binds. For example: bind keyboard F9 \"say hi\"");
            }
            for b in binds {
                let only = b.resource.map_or(String::new(), |r| format!(" (while {r} runs)"));
                self.say(format!("{} {}: {}{only}", b.key.mapper.name(), b.key.name, b.command));
            }
            return;
        }
        let first = usize::from(name == "rbind");
        let at = |n: usize| w.get(n + first).map(|w| w.text.as_str());
        let k = match key(at(1), at(2)) {
            Ok(k) => k,
            Err(why) => return self.error(format!("{name}{} <mapper> <key> <command>: {why}", if first == 1 { " <resource>" } else { "" })),
        };
        // It would be kept in a file, and shown by `bind`.
        if parse::hide_secrets(&command) != command {
            return self.error(format!("{name}: a bind can't hold a password"));
        }
        let label = keys::label(&k);
        let bind = Bind { resource: (first == 1).then(|| w[1].text.clone()), key: k, command };
        match s.bind(bind.clone()) {
            Ok(()) => {
                let also: Vec<String> = s.mappings_of(&bind.key);
                self.say(format!("{label} runs: {}", bind.command));
                if !also.is_empty() {
                    self.say(format!("{label} also runs {} of this server", also.join(", ")));
                }
            }
            Err(why) => self.error(format!("{name}: {why}")),
        }
    }
}

const NO_SCRIPTS: &str = "client scripts are off (SIXM_SCRIPTS=0)";

/// The key a player named, if this game can read it.
fn key(mapper: Option<&str>, name: Option<&str>) -> Result<sixm_lua_client::Key, String> {
    let (Some(mapper), Some(name)) = (mapper, name) else { return Err("for example keyboard F9".into()) };
    let m = keys::mapper(mapper).ok_or_else(|| format!("\"{mapper}\" is none of keyboard, mouse_button, pad_digitalbutton"))?;
    let k = keys::key(m, name).ok_or_else(|| format!("\"{name}\" is no {} key", m.name()))?;
    super::input::unreadable(&k).map_or(Ok(k), |why| Err(why.to_string()))
}


#[cfg(test)]
mod tests;
