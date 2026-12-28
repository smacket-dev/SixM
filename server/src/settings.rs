//! SixM v0.6: changing `sixm-server.toml` and `server.cfg` from the dashboard (docs/sixm/dashboard.md#settings).
//!
//! The files are edited as text, so comments, order and lines this build doesn't know stay as they are. A save
//!
//! - must start from the file as it is now ([`fingerprint`]), so it never undoes somebody else's edit;
//! - is checked the way the next start reads it ([`Settings::check`]), and refused if that start would fail;
//! - keeps the version it replaces as `<file>.undo`;
//! - replaces the file in one step.
//!
//! **Secrets.** Passwords and the like never leave the server. [`hide`] puts `"<hidden 1>"` in their place, and
//! [`Hidden::fill`] puts the real value back when the text returns, only on a line for the same setting. Diffs show
//! that a secret changed, not what it is.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use sixm_resources::{Manager, NoRuntime};

use crate::config::perms::Perms;
use crate::console::{is_command, is_setting, without_comment, tokenize, Console, Source};
use crate::convar::Kind;
use crate::Config;

/// Largest file edited.
pub const MAX_BYTES: usize = 64 * 1024;
/// Unchanged lines shown around a change.
const CONTEXT: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// `sixm-server.toml`.
    Config,
    /// The file `server_cfg` names.
    Startup,
}

impl Which {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "config" => Some(Which::Config),
            "startup" => Some(Which::Startup),
            _ => None,
        }
    }
}

/// SHA-256 of a file's bytes, so a save can tell that the file changed since it was read.
pub fn fingerprint(text: &str) -> String {
    crate::dashboard::auth::hex(&Sha256::digest(text.as_bytes()))
}

// ---------- secrets ----------

/// A setting with this name holds a secret.
fn secret_name(name: &str) -> bool {
    let n: String = name.to_ascii_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    // `update_key` is a public key, to check updates with.
    (n.ends_with("key") && n != "updatekey") || ["password", "passwd", "secret", "token", "licensekey", "apikey", "webhook", "connectionstring", "credential", "privatekey"].iter().any(|w| n.contains(w))
}

/// A value that looks like a secret whatever its name is: an address with a password in it, or a long random word.
fn secret_value(v: &str) -> bool {
    let login = v.split_once("://").is_some_and(|(_, rest)| rest.split('/').next().is_some_and(|host| host.contains('@')));
    let random = v.len() >= 24
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'=' | b'+' | b'/' | b':'))
        && v.bytes().any(|b| b.is_ascii_digit())
        && v.bytes().any(|b| b.is_ascii_uppercase())
        && v.bytes().any(|b| b.is_ascii_lowercase());
    // `server=...;password=...`, and long hexadecimal keys.
    let l = v.to_ascii_lowercase();
    let inside = ["password=", "passwd=", "pwd=", "secret=", "token="].iter().any(|w| l.contains(w));
    let hexadecimal = v.len() >= 32 && v.bytes().all(|b| b.is_ascii_hexdigit());
    login || random || inside || hexadecimal || v.to_ascii_lowercase().contains("/webhooks/")
}

/// Where a line's secret is, and the setting it belongs to (`password`, `set rcon_password`). Settings that are
/// commented out count too: an old password in a comment is still a password.
fn secret_in(which: Which, line: &str) -> Option<(String, std::ops::Range<usize>)> {
    let lead = line.len() - line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '#' | '/' | '\u{feff}')).len();
    let body = &line[lead..];
    match which {
        Which::Config => {
            let eq = body.find('=')?;
            let key = body[..eq].trim();
            if !secret_name(key) {
                // An old password may be in the comment.
                let comment = sixm_config::strip_comment(body).len();
                return secret_in(which, body.get(comment..).filter(|c| !c.is_empty())?).map(|(k, r)| (k, lead + comment + r.start..lead + comment + r.end));
            }
            let start = eq + 1 + (body[eq + 1..].len() - body[eq + 1..].trim_start().len());
            // To the end of the line: its comment may hold the password before this one.
            let end = body.trim_end().len().max(start);
            (!["", "\"\""].contains(&sixm_config::strip_comment(&body[start..end]).trim_end())).then(|| (key.to_ascii_lowercase(), lead + start..lead + end))
        }
        Which::Startup => {
            let mut words = body.split_whitespace();
            let command = words.next()?.trim_matches('"').to_ascii_lowercase();
            let first = words.next()?;
            let (name, value) = if Kind::from_command(&command).is_some() {
                (first.trim_matches('"').to_ascii_lowercase(), words.next()?)
            } else if secret_name(&command) {
                // `rcon_password hunter2`: not how SixM sets a convar, but a secret all the same.
                (String::new(), first)
            } else if !crate::console::is_command(&command) {
                // `db_url mysql://...` changes a convar that is there.
                (command.clone(), first)
            } else {
                return None;
            };
            let start = value.as_ptr() as usize - line.as_ptr() as usize;
            let rest = line[start..].trim_end();
            let bare = rest.trim_matches('"');
            let hide = !bare.is_empty() && (bare.starts_with("<hidden ") || secret_name(&name) || name.is_empty() || secret_value(bare));
            hide.then(|| (format!("{command} {name}"), start..start + rest.len()))
        }
    }
}

/// A file's secrets, in the order of their `<hidden N>` marks.
#[derive(Clone, Default)]
pub struct Hidden(Vec<(String, String)>);

fn mark(n: usize) -> String {
    format!("\"<hidden {n}>\"")
}

/// `text` with every secret replaced by a mark, and the secrets.
pub fn hide(which: Which, text: &str) -> (String, Hidden) {
    let (mut out, mut hidden) = (String::with_capacity(text.len()), Hidden::default());
    for line in text.split_inclusive('\n') {
        match secret_in(which, line) {
            Some((setting, at)) => {
                hidden.0.push((setting, line[at.clone()].to_string()));
                out.push_str(&line[..at.start]);
                out.push_str(&mark(hidden.0.len()));
                out.push_str(&line[at.end..]);
            }
            None => out.push_str(line),
        }
    }
    (out, hidden)
}

impl Hidden {
    /// `text` with the secrets back in place of their marks. `Err`: (line, why). A mark on another setting is
    /// refused: moving it to `motd` would show the password to every player.
    pub fn fill(&self, which: Which, text: &str) -> Result<String, (usize, String)> {
        let mut out = String::with_capacity(text.len());
        for (i, line) in text.split_inclusive('\n').enumerate() {
            if !line.contains("<hidden ") {
                out.push_str(line);
                continue;
            }
            let found = secret_in(which, line).and_then(|(setting, at)| {
                // A comment may be added behind the mark.
                let ours = |n: usize| line[at.clone()].strip_prefix(mark(n + 1).as_str()).is_some_and(|rest| rest.is_empty() || rest.trim_start().starts_with('#'));
                let n = self.0.iter().enumerate().position(|(n, (s, _))| *s == setting && ours(n))?;
                Some((at.start..at.start + mark(n + 1).len(), &self.0[n].1))
            });
            let Some((at, value)) = found else {
                return Err((i + 1, "a hidden value can only stay on the line of its own setting. Type the value instead.".into()));
            };
            out.push_str(&line[..at.start]);
            out.push_str(value);
            out.push_str(&line[at.end..]);
        }
        Ok(out)
    }
}

/// One line without its secret, for a diff.
fn shown(which: Which, line: &str) -> String {
    match secret_in(which, line) {
        Some((_, at)) => format!("{}\"<hidden>\"{}", &line[..at.start], &line[at.end..]),
        None => line.to_string(),
    }
}

// ---------- diff ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Same,
    Added,
    Removed,
    /// Unchanged lines left out here.
    Gap,
}

impl Op {
    pub fn mark(self) -> &'static str {
        match self {
            Op::Same => " ",
            Op::Added => "+",
            Op::Removed => "-",
            Op::Gap => "~",
        }
    }
}

/// What changed from `old` to `new`, line by line, secrets hidden. Empty: nothing did.
pub fn diff(which: Which, old: &str, new: &str) -> Vec<(Op, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut ops: Vec<(Op, &str)> = a[..head].iter().map(|l| (Op::Same, *l)).collect();
    if am.len() * bm.len() <= 4_000_000 {
        // Longest common subsequence: `len[i][j]` for the rest of `am` from i and `bm` from j.
        let w = bm.len() + 1;
        let mut len = vec![0u32; (am.len() + 1) * w];
        for i in (0..am.len()).rev() {
            for j in (0..bm.len()).rev() {
                len[i * w + j] = if am[i] == bm[j] { len[(i + 1) * w + j + 1] + 1 } else { len[(i + 1) * w + j].max(len[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < am.len() || j < bm.len() {
            if i < am.len() && j < bm.len() && am[i] == bm[j] {
                ops.push((Op::Same, am[i]));
                (i, j) = (i + 1, j + 1);
            } else if j == bm.len() || (i < am.len() && len[(i + 1) * w + j] >= len[i * w + j + 1]) {
                ops.push((Op::Removed, am[i]));
                i += 1;
            } else {
                ops.push((Op::Added, bm[j]));
                j += 1;
            }
        }
    } else {
        ops.extend(am.iter().map(|l| (Op::Removed, *l)));
        ops.extend(bm.iter().map(|l| (Op::Added, *l)));
    }
    ops.extend(a[a.len() - tail..].iter().map(|l| (Op::Same, *l)));

    let changed: Vec<usize> = ops.iter().enumerate().filter(|(_, (o, _))| *o != Op::Same).map(|(i, _)| i).collect();
    let mut near = vec![false; ops.len()];
    for i in changed {
        near[i.saturating_sub(CONTEXT)..(i + CONTEXT + 1).min(ops.len())].fill(true);
    }
    let mut out = Vec::new();
    for (i, (op, l)) in ops.iter().enumerate() {
        if near[i] {
            out.push((*op, shown(which, l)));
        } else if near.contains(&true) && !matches!(out.last(), Some((Op::Gap, _))) {
            out.push((Op::Gap, String::new()));
        }
    }
    out
}

/// The settings a change touches, by name only, for the audit log.
pub fn touched(which: Which, old: &str, new: &str) -> String {
    let mut names: Vec<String> = Vec::new();
    for (op, l) in diff(which, old, new) {
        if !matches!(op, Op::Added | Op::Removed) {
            continue;
        }
        let name = match which {
            Which::Config => sixm_config::setting(&l).map(|(k, _)| k.to_string()),
            Which::Startup => {
                let mut w = l.split_whitespace().map(|w| w.trim_matches('"'));
                w.next().filter(|c| is_command(c)).map(|c| format!("{c} {}", w.next().unwrap_or_default()).trim().to_string())
            }
        };
        let name: String = name.unwrap_or_else(|| "comments".into()).chars().take(60).collect();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(", ")
}

// ---------- checks ----------

/// What the next start would make of a file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Findings {
    /// (line or 0, what is wrong). Any of these refuses the save.
    pub errors: Vec<(usize, String)>,
    /// (line or 0, what the operator should know).
    pub warnings: Vec<(usize, String)>,
}

impl Findings {
    fn error(&mut self, line: usize, why: impl Into<String>) {
        self.errors.push((line, why.into()));
    }

    fn warn(&mut self, line: usize, why: impl Into<String>) {
        self.warnings.push((line, why.into()));
    }

    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// The two files of one server, and how they were when it started.
#[derive(Clone, Debug)]
pub struct Files {
    /// The server's working folder.
    pub dir: PathBuf,
    pub config: PathBuf,
    /// Settings given on the command line, which win over the config (`--port`).
    pub flags: Vec<String>,
    /// Something starts the server again after a planned restart.
    pub supervised: bool,
    at_start: (String, String),
}

/// One file as the editor shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub name: String,
    pub text: String,
    pub base: String,
    pub can_undo: bool,
}

/// What a save would do.
#[derive(Clone, Debug, Default)]
pub struct Review {
    pub findings: Findings,
    pub diff: Vec<(Op, String)>,
    /// The running server doesn't have this until it restarts.
    pub restart: bool,
    /// The names of the settings it touches.
    pub touched: String,
    /// The file's full new text, secrets included. Never sent anywhere.
    text: String,
}

impl Review {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

/// Why a request about a file was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The file isn't what the editor started from.
    Changed,
    Other(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Changed => f.write_str("the file changed since you opened it: reload it and make your change again"),
            Refused::Other(e) => f.write_str(e),
        }
    }
}

impl From<String> for Refused {
    fn from(e: String) -> Self {
        Refused::Other(e)
    }
}

impl Files {
    pub fn new(dir: impl Into<PathBuf>, config: impl Into<PathBuf>, flags: Vec<String>, supervised: bool) -> Self {
        let mut f = Self { dir: dir.into(), config: config.into(), flags, supervised, at_start: Default::default() };
        f.at_start = (f.read(Which::Config).unwrap_or_default(), f.read(Which::Startup).unwrap_or_default());
        f
    }

    fn name(path: &Path) -> String {
        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Where a file is. `Err`: there is none, or it isn't one the dashboard edits.
    pub fn path(&self, which: Which) -> Result<PathBuf, String> {
        match which {
            Which::Config => Ok(self.config.clone()),
            Which::Startup => {
                let text = read_file(&self.config)?;
                // With a mistake in the config, the name is still there to read.
                let name = sixm_config::get(&text, "server_cfg").unwrap_or_default();
                if name.is_empty() {
                    return Err("no server_cfg is set in the config: the Setup page makes one".into());
                }
                let clean = sixm_resources::files::clean_path(crate::backup::tidy(&name)).ok().filter(|p| p.ends_with(".cfg"));
                clean.map(|p| self.dir.join(p)).ok_or_else(|| "server_cfg isn't a .cfg file inside the server's folder: edit it there".into())
            }
        }
    }

    /// A file's text. A missing one is empty.
    pub fn read(&self, which: Which) -> Result<String, String> {
        read_file(&self.path(which)?)
    }

    pub fn show(&self, which: Which) -> Result<Shown, String> {
        let path = self.path(which)?;
        let text = read_file(&path)?;
        Ok(Shown { name: Self::name(&path), base: fingerprint(&text), text: hide(which, &text).0, can_undo: undo_path(&path).is_file() })
    }

    /// The files differ from what the running server started with, in more than comments.
    pub fn restart_needed(&self) -> bool {
        self.differs(Which::Config, &self.read(Which::Config).unwrap_or_default()) || self.differs(Which::Startup, &self.read(Which::Startup).unwrap_or_default())
    }

    fn differs(&self, which: Which, text: &str) -> bool {
        match which {
            Which::Config => match (Config::parse(&self.at_start.0), Config::parse(text)) {
                (Ok(a), Ok(b)) => a != b,
                _ => self.at_start.0 != text,
            },
            Which::Startup => {
                let lines = |t: &str| t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("//")).map(str::to_string).collect::<Vec<_>>();
                lines(&self.at_start.1) != lines(text)
            }
        }
    }

    /// What saving `edited` (with [`hide`]'s marks) over the file with fingerprint `base` would do.
    pub fn review(&self, which: Which, base: &str, edited: &str) -> Result<Review, Refused> {
        let old = self.read(which)?;
        if fingerprint(&old) != base {
            return Err(Refused::Changed);
        }
        let mut edited = edited.replace("\r\n", "\n");
        if !edited.is_empty() && !edited.ends_with('\n') && old.ends_with('\n') {
            edited.push('\n');
        }
        if old.contains("\r\n") {
            edited = edited.replace('\n', "\r\n"); // a browser sends plain line feeds
        }
        match hide(which, &old).1.fill(which, &edited) {
            Ok(text) => Ok(self.review_text(which, &old, text)),
            Err(e) => Ok(Review { findings: Findings { errors: vec![e], warnings: Vec::new() }, ..Default::default() }),
        }
    }

    /// [`Files::review`] for a whole new text, secrets included.
    pub fn review_text(&self, which: Which, old: &str, text: String) -> Review {
        let findings = match which {
            Which::Config => self.check_config(old, &text),
            Which::Startup => self.check_startup(&text, &self.read(Which::Config).unwrap_or_default(), &[]),
        };
        Review { findings, diff: diff(which, old, &text), restart: self.differs(which, &text), touched: touched(which, old, &text), text }
    }

    /// Checks a config the way the next start reads it.
    pub fn check_config(&self, old: &str, text: &str) -> Findings {
        let mut f = Findings::default();
        if text.len() > MAX_BYTES {
            f.error(0, format!("the file is larger than {} KiB", MAX_BYTES / 1024));
            return f;
        }
        let line_of = |key: &str| text.lines().enumerate().filter(|(_, l)| sixm_config::setting(l).is_some_and(|(k, _)| k == key)).map(|(i, _)| i + 1).last().unwrap_or(0);
        let c = match Config::parse(text) {
            Ok(c) => c,
            Err(e) => {
                // A message about a secret's line may quote it.
                let secret = text.lines().nth(e.line.saturating_sub(1)).is_some_and(|l| secret_in(Which::Config, l).is_some());
                f.error(e.line, if secret { "this value is not written correctly (it is hidden here)".into() } else { e.msg });
                return f;
            }
        };
        if let (_, Some(e)) = Perms::new_checked(c.roles.clone()) {
            f.error(line_of("ace"), format!("permissions: {e}"));
        }
        // As the server opens its socket. A name asks the system, an address doesn't.
        if std::net::ToSocketAddrs::to_socket_addrs(&format!("{}:{}", c.bind, c.port)).map_or(true, |mut a| a.next().is_none()) {
            f.error(line_of("bind"), format!("bind: {:?} is not an address of this computer (\"0.0.0.0\" listens on every network)", c.bind));
        }
        if !c.server_cfg.is_empty() && !self.dir.join(&c.server_cfg).is_file() {
            f.error(line_of("server_cfg"), format!("server_cfg: there is no file {:?} in the server's folder, so the server would not start", c.server_cfg));
        }
        if !c.resources.is_empty() && !self.dir.join(&c.resources).is_dir() {
            f.warn(line_of("resources"), format!("resources: there is no folder {:?} in the server's folder", c.resources));
        }
        if c.required_names().next().is_some() && (c.resources.is_empty() || c.server_cfg.is_empty()) {
            let key = if c.required_resource.is_empty() { "required_resources" } else { "required_resource" };
            f.error(line_of(key), format!("{key} needs resources and server_cfg, or the server would not start"));
        }
        if c.dashboard_port != 0 && c.dashboard_port == c.health_port {
            f.error(line_of("health_port"), "health_port and dashboard_port can't be the same");
        }
        if let Some(d) = listed_nowhere(&c) {
            f.warn(line_of("directory"), d);
        }
        let before = Config::parse(old).unwrap_or_default();
        if c.dashboard_port == 0 && before.dashboard_port != 0 {
            f.warn(line_of("dashboard_port"), "this turns the dashboard off at the next restart: this page will not come back");
        } else if c.dashboard_port != before.dashboard_port {
            f.warn(line_of("dashboard_port"), format!("the dashboard moves to http://127.0.0.1:{}/ at the next restart", c.dashboard_port));
        }
        for flag in &self.flags {
            f.warn(0, format!("the server was started with {flag}, which wins over the file"));
        }
        f
    }

    /// Checks a startup file against the config `config_text`, by running it in a console that is thrown away: no
    /// resources start and nothing is written. `planned`: resources that will be there by then.
    pub fn check_startup(&self, text: &str, config_text: &str, planned: &[String]) -> Findings {
        let mut f = Findings::default();
        if text.len() > MAX_BYTES {
            f.error(0, format!("the file is larger than {} KiB", MAX_BYTES / 1024));
            return f;
        }
        let config = Config::parse(config_text).unwrap_or_default();
        let found = (!config.resources.is_empty()).then(|| Manager::new(&self.dir.join(&config.resources), NoRuntime));
        let has = |name: &str| {
            planned.iter().any(|p| p == name)
                || found.as_ref().is_some_and(|m| m.discovery().resources.iter().any(|r| r.name == name))
        };
        let mut console: Console<NoRuntime> = Console::new(Perms::new_checked(config.roles.clone()).0, None, &self.dir);
        for (i, line) in text.lines().enumerate() {
            let n = i + 1;
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                continue;
            }
            let line = without_comment(line);
            let words = match tokenize(line) {
                Ok(w) => w,
                Err(e) => {
                    f.error(n, e);
                    continue;
                }
            };
            let Some(word) = words.first().map(|w| w.to_ascii_lowercase()) else { continue };
            let sets = words.len() > 1 && (is_setting(&word) || console.convars.get(&word).is_some());
            if !is_command(&word) && !sets {
                f.warn(n, format!("{:?} is no command of the server. It works only if a resource started above adds it.", cut(&words[0])));
                continue;
            }
            match word.as_str() {
                "ensure" | "start" | "restart" | "stop" | "refresh" => match sixm_resources::Command::parse(line) {
                    Err(e) => f.error(n, format!("{e} (a comment after it starts with a # and a space)")),
                    Ok(_) if config.resources.is_empty() => f.warn(n, "resources are off: set resources in the config"),
                    Ok(Some(sixm_resources::Command::Ensure(r) | sixm_resources::Command::Start(r))) if !r.starts_with('[') && !has(&r) => {
                        f.warn(n, format!("there is no resource {:?} in {}", cut(&r), config.resources));
                    }
                    Ok(_) => {}
                },
                "exec" => match words.get(1).filter(|_| words.len() == 2) {
                    None => f.error(n, "usage: exec <file>"),
                    Some(file) if file.starts_with('@') => {
                        let name = file[1..].split('/').next().unwrap_or_default();
                        if !has(name) && !found.as_ref().is_some_and(|m| m.discovery().provided().contains_key(name)) {
                            f.warn(n, format!("there is no resource {:?} in {}", cut(name), config.resources));
                        }
                    }
                    Some(file) if !self.dir.join(file).is_file() => f.warn(n, format!("there is no file {:?}", cut(file))),
                    Some(_) => {}
                },
                "quit" => f.error(n, "quit works only when typed into the server console"),
                // They act on players or the running server, or need a runtime: checked by the console when it runs them.
                "status" | "clientkick" | "kick" | "ban" | "unban" | "banlist" | "allowlist" | "screenshot" | "player" | "restart_server" | "update_server" | "resource_limit" | "profiler" | "saved_entities" | "resmon" | "cmdlist" => {}
                _ => {
                    for said in console.run(Source::Console, line) {
                        match said.strip_prefix("Error: ") {
                            // The server starts all the same, with the remote console off. The reason never holds the password.
                            Some(e) if e.starts_with(crate::rcon::PASSWORD) => f.warn(n, e),
                            Some(e) if secret_in(Which::Startup, line).is_some() && !e.starts_with("usage:") => f.error(n, "this value is refused (it is hidden here)"),
                            Some(e) => f.error(n, e),
                            None => {
                                if let Some(w) = said.strip_prefix("Warning: ").or_else(|| said.strip_prefix("Note: ")) {
                                    f.warn(n, w);
                                }
                            }
                        }
                    }
                }
            }
        }
        f
    }

    /// Writes a reviewed change. The caller checked that [`Review::findings`] has no errors.
    pub fn save(&self, which: Which, base: &str, review: &Review) -> Result<(), Refused> {
        if !review.findings.ok() {
            return Err(Refused::Other("fix the mistakes first".into()));
        }
        let path = self.path(which)?;
        self.replace(&path, base, &review.text)
    }

    /// Puts `text` in `path`, which must still have the fingerprint `base`, and keeps the old text for an undo.
    pub fn replace(&self, path: &Path, base: &str, text: &str) -> Result<(), Refused> {
        let old = read_file(path)?;
        if fingerprint(&old) != base {
            return Err(Refused::Changed);
        }
        if old == text {
            return Ok(());
        }
        // A link stays a link: what it points to is replaced.
        let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if real.is_file() {
            write_atomic(&undo_path(path), &old, Some(&real))?;
        }
        write_atomic(&real, text, Some(&real))?;
        Ok(())
    }

    /// What going back to the version before the last save would do. Saving it swaps the two, so undo undoes itself.
    pub fn review_undo(&self, which: Which) -> Result<(String, Review), Refused> {
        let path = self.path(which)?;
        let undo = undo_path(&path);
        if !undo.is_file() {
            return Err(Refused::Other("there is no earlier version to go back to".into()));
        }
        let old = read_file(&path)?;
        let review = self.review_text(which, &old, read_file(&undo)?);
        Ok((fingerprint(&old), review))
    }
}

/// A server that wants to be listed but names no directory.
fn listed_nowhere(c: &Config) -> Option<&'static str> {
    (c.lobby != revived_net::proto::info::lobby::LOCAL && c.directory.is_empty())
        .then_some("lobby is not \"local\", but no directory is set, so the server is listed nowhere and has no join code")
}

fn cut(s: &str) -> String {
    s.chars().take(60).collect()
}

/// `server.cfg.undo`, beside the file.
pub fn undo_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".undo");
    path.with_file_name(name)
}

fn read_file(path: &Path) -> Result<String, String> {
    let name = Files::name(path);
    match fs::metadata(path) {
        Ok(m) if !m.is_file() => return Err(format!("{name} is not a file")),
        Ok(m) if m.len() > MAX_BYTES as u64 => return Err(format!("{name} is larger than {} KiB: edit it in the server's folder", MAX_BYTES / 1024)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        _ => {}
    }
    fs::read_to_string(path).map_err(|e| format!("can't read {name}: {e}"))
}

/// Replaces `path` in one step, with the file mode of `like` (or for this account only).
pub fn write_atomic(path: &Path, text: &str, like: Option<&Path>) -> Result<(), String> {
    let name = Files::name(path);
    let tmp = path.with_file_name(format!(".{name}.new"));
    let write = || -> std::io::Result<()> {
        let _ = fs::remove_file(&tmp);
        let mut open = fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let mut f = open.open(&tmp)?;
        #[cfg(unix)]
        if let Some(m) = like.and_then(|l| fs::metadata(l).ok()) {
            f.set_permissions(m.permissions())?;
        }
        #[cfg(not(unix))]
        let _ = like;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        if let Some(d) = path.parent() {
            crate::backup::sync_dir(d);
        }
        Ok(())
    };
    write().map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("can't save {name}: {e}")
    })
}

#[cfg(test)]
mod tests;
