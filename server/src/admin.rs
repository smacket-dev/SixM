//! SixM v0.5: bans and the allowlist, checked when a player is admitted. See docs/sixm/admin.md.
//!
//! FiveM has no built-in ban list (its public server commands page offers `clientkick` and ACE
//! only; servers add bans with resources). SixM keeps one in the server so a ban works without
//! scripts, and persists it in a plain text file so it survives restarts.
//!
//! A ban or an allowlist entry names an identifier, as [`crate::Server::identifiers`] gives them:
//! `sixm:<40 hex digits>` (a player's proven key on this server) or `ip:<address>`.
//! [`Access::check`] runs once a joining player's identity proof is in, before any other check
//! that needs the player (room, name), and its refusal text reaches the player in the existing
//! Refuse message (reason 6, identity).
//!
//! The server reads no clock: [`Access`] does, through a replaceable clock (Unix seconds), so
//! tests can move time.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Default ban file, in the server's data folder.
pub const BANS_FILE: &str = "sixm-bans.txt";
/// Default allowlist file, in the server's data folder.
pub const ALLOWLIST_FILE: &str = "sixm-allowlist.txt";
/// Default file of the allowlist's open requests, in the server's data folder.
pub const REQUESTS_FILE: &str = "sixm-allowlist-requests.txt";
/// Most open requests, and most from one address (counted from the server's start; the address isn't stored).
pub const MAX_REQUESTS: usize = 1000;
const MAX_REQUESTS_PER_ADDRESS: usize = 5;
/// A request, or the answer that it was refused, lasts this long.
pub const REQUEST_SECS: u64 = 7 * 86_400;
/// Most bans kept (expired ones are dropped first).
pub const MAX_BANS: usize = 65_536;
/// Most allowlist entries.
pub const MAX_ALLOWED: usize = 65_536;
/// Longest reason kept, in bytes (cut on a character boundary).
pub const MAX_REASON: usize = 200;
/// Longest timed ban: ten years. Longer is `perm`.
pub const MAX_BAN_SECS: u64 = 10 * 365 * 86_400;

/// The console, `server.cfg` and the server share one [`Access`].
pub type Shared = Arc<Mutex<Access>>;

/// One ban.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ban {
    /// `sixm:<hex>` or `ip:<address>`, lowercase.
    pub identifier: String,
    /// Unix seconds it ends at; `None`: permanent.
    pub until: Option<u64>,
    /// Unix seconds it was made at.
    pub at: u64,
    /// Who made it: `console` or a player's name.
    pub by: String,
    pub reason: String,
}

impl Ban {
    fn active(&self, now: u64) -> bool {
        self.until.is_none_or(|u| now < u)
    }

    /// `permanent` or `ends in 2 d 3 h`.
    pub fn term(&self, now: u64) -> String {
        match self.until {
            None => "permanent".into(),
            Some(u) => format!("ends in {}", span(u.saturating_sub(now))),
        }
    }
}

/// SixM: a player who wants to be on the allowlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// What the player tells a moderator, such as `R7K3F9`.
    pub code: String,
    /// `sixm:<hex>`.
    pub identifier: String,
    pub name: String,
    pub at: u64,
    /// A moderator said no: the player hears that until the request is over.
    pub refused: bool,
    /// Where it came from, never stored.
    from: Option<IpAddr>,
}

/// `2 d 3 h`, `5 h 10 m`, `4 m`, `under a minute`.
pub fn span(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    match (d, h, m) {
        (0, 0, 0) => "under a minute".into(),
        (0, 0, m) => format!("{m} m"),
        (0, h, m) => format!("{h} h {m} m"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

/// A ban length: `perm` (or `permanent`), or a number and a unit: `30m`, `12h`, `7d`, `2w`.
/// `None` is permanent.
pub fn parse_duration(s: &str) -> Result<Option<u64>, String> {
    let s = s.to_ascii_lowercase();
    if s == "perm" || s == "permanent" {
        return Ok(None);
    }
    let bad = || format!("bad ban length `{s}`: use perm, or a number and m, h, d or w (30m, 12h, 7d, 2w)");
    let unit = match s.chars().last() {
        Some('m') => 60,
        Some('h') => 3600,
        Some('d') => 86_400,
        Some('w') => 7 * 86_400,
        _ => return Err(bad()),
    };
    let n: u64 = s[..s.len() - 1].parse().map_err(|_| bad())?;
    if n == 0 {
        return Err(bad());
    }
    match n.checked_mul(unit) {
        Some(secs) if secs <= MAX_BAN_SECS => Ok(Some(secs)),
        _ => Err(format!("a ban of `{s}` is longer than ten years: use perm")),
    }
}

/// Checks and normalizes an identifier a ban or the allowlist can name. A `license:` is stored as the `sixm:` it is.
pub fn parse_identifier(s: &str) -> Result<String, String> {
    let mut lower = s.trim().to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("license:") {
        lower = format!("sixm:{hex}");
    }
    if let Some(hex) = lower.strip_prefix("sixm:") {
        if hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(lower);
        }
        return Err(format!("`{s}` is not a sixm: identifier (sixm: and 40 hex digits)"));
    }
    if let Some(ip) = lower.strip_prefix("ip:") {
        return match ip.parse::<IpAddr>() {
            Ok(a) => Ok(format!("ip:{a}")),
            Err(_) => Err(format!("`{s}` is not an ip: identifier (ip: and an address)")),
        };
    }
    Err(format!("`{s}` is not an identifier: use sixm:<40 hex digits> or ip:<address>"))
}

/// A reason as stored: no control characters (tabs and line breaks become spaces), trimmed, at
/// most [`MAX_REASON`] bytes.
pub fn clean_reason(s: &str) -> String {
    clean_to(s, MAX_REASON)
}

/// The same, at most `most` bytes.
pub(crate) fn clean_to(s: &str, most: usize) -> String {
    let mut r: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string();
    if r.len() > most {
        let mut end = most;
        while !r.is_char_boundary(end) {
            end -= 1;
        }
        r.truncate(end);
    }
    r
}

pub(crate) fn system_clock() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Bans and the allowlist.
pub struct Access {
    bans: Vec<Ban>,
    allowed: BTreeSet<String>,
    /// `sv_allowlist`: only identifiers on the allowlist may join.
    pub allowlist_on: bool,
    /// SixM (protocol 29), `sixm_allowedHosts`: the game hosts players may join with.
    pub hosts: crate::hosts::Allowed,
    bans_file: Option<PathBuf>,
    allow_file: Option<PathBuf>,
    /// Who asked to be on the allowlist, oldest first.
    requests: Vec<Request>,
    requests_file: Option<PathBuf>,
    /// Those made since [`Access::take_new_requests`].
    new_requests: Vec<Request>,
    clock: Box<dyn Fn() -> u64 + Send>,
}

impl Default for Access {
    /// No files: everything lasts until the server stops.
    fn default() -> Self {
        Self { bans: Vec::new(), allowed: BTreeSet::new(), allowlist_on: false, hosts: Default::default(), bans_file: None, allow_file: None, requests: Vec::new(), requests_file: None, new_requests: Vec::new(), clock: Box::new(system_clock) }
    }
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Access").field("bans", &self.bans.len()).field("allowed", &self.allowed.len()).field("allowlist_on", &self.allowlist_on).finish()
    }
}

impl Access {
    /// Loads both files (a missing file is empty). A line that can't be read is an error with
    /// its file and line number, so a damaged ban file never silently lets banned players in.
    pub fn load(bans_file: impl Into<PathBuf>, allow_file: impl Into<PathBuf>) -> Result<Self, String> {
        let mut a = Self { bans_file: Some(bans_file.into()), allow_file: Some(allow_file.into()), ..Self::default() };
        if let Some(text) = read_optional(a.bans_file.as_deref().unwrap())? {
            for (i, line) in text.lines().enumerate() {
                let line = line.trim_start_matches('\u{feff}');
                if line.trim().is_empty() || line.starts_with('#') {
                    continue;
                }
                let ban = parse_ban(line).map_err(|e| format!("{}:{}: {e}", a.bans_file.as_ref().unwrap().display(), i + 1))?;
                if a.bans.len() >= MAX_BANS {
                    return Err(format!("{}: more than {MAX_BANS} bans", a.bans_file.as_ref().unwrap().display()));
                }
                a.bans.push(ban);
            }
        }
        if let Some(text) = read_optional(a.allow_file.as_deref().unwrap())? {
            for (i, line) in text.lines().enumerate() {
                let line = line.trim_start_matches('\u{feff}').trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let id = parse_identifier(line).map_err(|e| format!("{}:{}: {e}", a.allow_file.as_ref().unwrap().display(), i + 1))?;
                if a.allowed.len() >= MAX_ALLOWED {
                    return Err(format!("{}: more than {MAX_ALLOWED} entries", a.allow_file.as_ref().unwrap().display()));
                }
                a.allowed.insert(id);
            }
        }
        Ok(a)
    }

    /// Keeps the allowlist's requests in `file` too. A line in it that can't be read is left out: that player asks again.
    pub fn with_requests(mut self, file: impl Into<PathBuf>) -> Result<Self, String> {
        let file = file.into();
        for line in read_optional(&file)?.unwrap_or_default().lines() {
            let f: Vec<&str> = line.splitn(5, '\t').collect();
            let [code, identifier, at, state, name] = f[..] else { continue };
            let (Ok(identifier), Ok(at)) = (parse_identifier(identifier), at.parse()) else { continue };
            if self.requests.len() < MAX_REQUESTS {
                self.requests.push(Request { code: code.into(), identifier, name: clean_to(name, 64), at, refused: state == "refused", from: None });
            }
        }
        self.requests_file = Some(file);
        Ok(self)
    }

    /// Replaces the clock (Unix seconds), for tests.
    pub fn with_clock(mut self, clock: impl Fn() -> u64 + Send + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    pub fn shared(self) -> Shared {
        Arc::new(Mutex::new(self))
    }

    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    /// May a player holding `identifiers` join? `Err` is the text the player is refused with.
    /// The console is never asked; a ban beats the allowlist.
    pub fn check(&mut self, identifiers: &[String]) -> Result<(), String> {
        let now = self.now();
        self.bans.retain(|b| b.active(now));
        if let Some(b) = self.bans.iter().find(|b| identifiers.iter().any(|i| i.eq_ignore_ascii_case(&b.identifier))) {
            let reason = if b.reason.is_empty() { String::new() } else { format!(": {}", b.reason) };
            return Err(format!("you are banned from this server{reason} ({})", b.term(now)));
        }
        if self.allowlist_on && !identifiers.iter().any(|i| self.allowed.contains(&i.to_ascii_lowercase())) {
            return Err(NOT_LISTED.into());
        }
        Ok(())
    }

    /// The same for a player who joins as `name`. One who isn't on the allowlist gets a code to ask with.
    pub fn check_join(&mut self, identifiers: &[String], name: &str) -> Result<(), String> {
        let why = match self.check(identifiers) {
            Err(why) if why == NOT_LISTED => why,
            other => return other,
        };
        let now = self.now();
        self.requests.retain(|r| now < r.at + REQUEST_SECS);
        let Some(identifier) = identifiers.iter().find(|i| i.starts_with("sixm:")).map(|i| i.to_ascii_lowercase()) else { return Err(why) };
        if let Some(r) = self.requests.iter().find(|r| r.identifier == identifier) {
            return Err(if r.refused { format!("{why}. Your request was refused") } else { r.ask() });
        }
        let from = identifiers.iter().find_map(|i| i.strip_prefix("ip:")?.parse().ok()).map(site);
        if self.requests.len() >= MAX_REQUESTS || from.is_some() && self.requests.iter().filter(|r| r.from == from).count() >= MAX_REQUESTS_PER_ADDRESS {
            return Err(why);
        }
        let code = loop {
            let c = format!("R{}", crate::records::random_code(5));
            if self.requests.iter().all(|r| r.code != c) {
                break c;
            }
        };
        let r = Request { code, identifier, name: clean_to(name, 64), at: now, refused: false, from };
        let ask = r.ask();
        self.requests.push(r.clone());
        self.new_requests.push(r);
        // Without the file they last until the server stops.
        let _ = self.save_requests();
        Err(ask)
    }

    /// Open requests, oldest first.
    pub fn requests(&self) -> impl Iterator<Item = &Request> {
        let now = self.now();
        self.requests.iter().filter(move |r| !r.refused && now < r.at + REQUEST_SECS)
    }

    pub fn take_new_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.new_requests)
    }

    /// A moderator's answer to the open request `code`. Accepted, the player is on the allowlist.
    pub fn answer(&mut self, code: &str, accept: bool) -> Result<(Request, Option<String>), String> {
        let code = code.trim().to_ascii_uppercase();
        let r = self.requests().find(|r| r.code == code).cloned().ok_or_else(|| format!("there is no open request {code}"))?;
        let mut warning = None;
        if accept {
            warning = self.allow(&r.identifier)?.1;
        } else if let Some(r) = self.requests.iter_mut().find(|r| r.code == code) {
            r.refused = true;
        }
        Ok((r, warning.or(self.save_requests().err())))
    }

    /// Drops what `identifier` asked for, open or refused.
    pub fn forget_request(&mut self, identifier: &str) {
        let before = self.requests.len();
        self.requests.retain(|r| r.identifier != identifier);
        if self.requests.len() != before {
            let _ = self.save_requests();
        }
    }

    /// Bans `identifier` for `secs` (`None`: permanently). A second ban of the same identifier
    /// replaces the first. Returns a warning if the file could not be written (the ban still
    /// holds until the server stops).
    pub fn ban(&mut self, identifier: &str, secs: Option<u64>, by: &str, reason: &str) -> Result<Option<String>, String> {
        let identifier = parse_identifier(identifier)?;
        let now = self.now();
        self.bans.retain(|b| b.active(now) && b.identifier != identifier);
        if self.bans.len() >= MAX_BANS {
            return Err(format!("the ban list is full ({MAX_BANS})"));
        }
        self.bans.push(Ban { identifier, until: secs.map(|s| now + s), at: now, by: clean_reason(by), reason: clean_reason(reason) });
        Ok(self.save_bans().err())
    }

    /// Lifts the ban on `identifier`. `Ok(false)`: there was none.
    pub fn unban(&mut self, identifier: &str) -> Result<(bool, Option<String>), String> {
        let identifier = parse_identifier(identifier)?;
        let now = self.now();
        let before = self.bans.len();
        self.bans.retain(|b| b.identifier != identifier);
        let removed = self.bans.len() != before;
        self.bans.retain(|b| b.active(now));
        Ok((removed, if removed { self.save_bans().err() } else { None }))
    }

    /// Bans in force, oldest first.
    pub fn bans(&self) -> impl Iterator<Item = &Ban> {
        let now = self.now();
        self.bans.iter().filter(move |b| b.active(now))
    }

    pub fn allow(&mut self, identifier: &str) -> Result<(bool, Option<String>), String> {
        let identifier = parse_identifier(identifier)?;
        if self.allowed.contains(&identifier) {
            return Ok((false, None));
        }
        if self.allowed.len() >= MAX_ALLOWED {
            return Err(format!("the allowlist is full ({MAX_ALLOWED})"));
        }
        self.forget_request(&identifier);
        self.allowed.insert(identifier);
        Ok((true, self.save_allowed().err()))
    }

    pub fn disallow(&mut self, identifier: &str) -> Result<(bool, Option<String>), String> {
        let identifier = parse_identifier(identifier)?;
        let removed = self.allowed.remove(&identifier);
        Ok((removed, if removed { self.save_allowed().err() } else { None }))
    }

    pub fn allowed(&self) -> impl Iterator<Item = &str> {
        self.allowed.iter().map(String::as_str)
    }

    fn save_bans(&self) -> Result<(), String> {
        let Some(path) = &self.bans_file else { return Ok(()) };
        let now = self.now();
        let mut text = String::from(
            "# SixM bans: identifier, end (unix seconds or perm), made at (unix seconds), by, reason; tab-separated.\n\
             # Edit with the server stopped, or use ban and unban in the console.\n",
        );
        for b in self.bans.iter().filter(|b| b.active(now)) {
            let until = b.until.map_or_else(|| "perm".to_string(), |u| u.to_string());
            text.push_str(&format!("{}\t{until}\t{}\t{}\t{}\n", b.identifier, b.at, b.by, b.reason));
        }
        write_atomic(path, &text)
    }

    fn save_requests(&self) -> Result<(), String> {
        let Some(path) = &self.requests_file else { return Ok(()) };
        let mut text = String::from("# SixM allowlist requests: code, identifier, made at (unix seconds), open or refused, name; tab-separated.\n");
        for r in &self.requests {
            text.push_str(&format!("{}\t{}\t{}\t{}\t{}\n", r.code, r.identifier, r.at, if r.refused { "refused" } else { "open" }, r.name));
        }
        write_atomic(path, &text)
    }

    fn save_allowed(&self) -> Result<(), String> {
        let Some(path) = &self.allow_file else { return Ok(()) };
        let mut text = String::from("# SixM allowlist: one identifier per line (sixm:<40 hex> or ip:<address>). Used when sv_allowlist is true.\n");
        for a in &self.allowed {
            text.push_str(a);
            text.push('\n');
        }
        write_atomic(path, &text)
    }
}

const NOT_LISTED: &str = "this server is allowlisted and you are not on its list";

impl Request {
    /// What the player is refused with: it fits [`revived_net::proto::MAX_REFUSE_TEXT`].
    fn ask(&self) -> String {
        format!("{NOT_LISTED}. Give a moderator this code to ask for a place: {}", self.code)
    }
}

/// An address, or for IPv6 the network a home has: one player there has endless addresses.
fn site(a: IpAddr) -> IpAddr {
    match a.to_canonical() {
        IpAddr::V6(v) => IpAddr::V6((u128::from(v) >> 64 << 64).into()),
        v4 => v4,
    }
}

fn parse_ban(line: &str) -> Result<Ban, String> {
    let f: Vec<&str> = line.splitn(5, '\t').collect();
    let [identifier, until, at, by, reason] = f[..] else {
        return Err("a ban needs 5 tab-separated fields: identifier, end, made at, by, reason".into());
    };
    let until = match until {
        "perm" => None,
        u => Some(u.parse::<u64>().map_err(|_| format!("bad end `{u}` (unix seconds or perm)"))?),
    };
    Ok(Ban {
        identifier: parse_identifier(identifier)?,
        until,
        at: at.parse().map_err(|_| format!("bad time `{at}`"))?,
        by: clean_reason(by),
        reason: clean_reason(reason),
    })
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Writes a sibling temporary file and renames it over `path`, so a crash mid-write leaves the
/// old file whole.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("couldn't save {}: {e} (the change holds until the server stops)", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const A: &str = "sixm:0123456789abcdef0123456789abcdef01234567";
    const B: &str = "sixm:89abcdef0123456789abcdef0123456789abcdef";

    fn dir() -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("sixm-admin-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn clock(t: &Arc<AtomicU64>) -> impl Fn() -> u64 + Send + 'static {
        let t = t.clone();
        move || t.load(Ordering::Relaxed)
    }

    #[test]
    fn durations_and_identifiers() {
        assert_eq!(parse_duration("perm").unwrap(), None);
        assert_eq!(parse_duration("PERMANENT").unwrap(), None);
        assert_eq!(parse_duration("30m").unwrap(), Some(1800));
        assert_eq!(parse_duration("12h").unwrap(), Some(43_200));
        assert_eq!(parse_duration("7d").unwrap(), Some(604_800));
        assert_eq!(parse_duration("2W").unwrap(), Some(1_209_600));
        for bad in ["", "m", "0d", "-1d", "1y", "1.5h", "d7", "99999999999999999999w"] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
        assert!(parse_duration("600w").unwrap_err().contains("ten years"));
        assert_eq!(parse_identifier(&A.to_uppercase().replace("SIXM", "sixm")).unwrap(), A);
        assert_eq!(parse_identifier("ip:25.1.2.3").unwrap(), "ip:25.1.2.3");
        assert_eq!(parse_identifier("IP:::1").unwrap(), "ip:::1");
        assert_eq!(parse_identifier(&A.replace("sixm:", "license:")).unwrap(), A);
        for bad in ["sixm:123", "sixm:zz23456789abcdef0123456789abcdef01234567", "ip:nope", "steam:1", "license:123", "name.kim", ""] {
            assert!(parse_identifier(bad).is_err(), "{bad}");
        }
        assert_eq!(clean_reason(" cheat\ting\nagain "), "cheat ing again");
        assert_eq!(clean_reason(&"é".repeat(300)).len(), MAX_REASON);
    }

    #[test]
    fn bans_expire_and_beat_the_allowlist() {
        let t = Arc::new(AtomicU64::new(1_000_000));
        let mut a = Access::default().with_clock(clock(&t));
        let ids = |s: &str| vec![s.to_string(), "ip:25.1.2.3".to_string()];
        assert!(a.check(&ids(A)).is_ok());
        a.ban(A, Some(3600), "console", "griefing").unwrap();
        assert_eq!(a.check(&ids(A)).unwrap_err(), "you are banned from this server: griefing (ends in 1 h 0 m)");
        assert!(a.check(&ids(B)).is_ok(), "only that identifier");
        t.store(1_003_599, Ordering::Relaxed);
        assert!(a.check(&ids(A)).unwrap_err().contains("under a minute"));
        t.store(1_003_600, Ordering::Relaxed);
        assert!(a.check(&ids(A)).is_ok(), "expired");
        assert_eq!(a.bans().count(), 0);
        // IP bans reach everyone at that address.
        a.ban("ip:25.1.2.3", None, "Kim", "").unwrap();
        assert_eq!(a.check(&ids(B)).unwrap_err(), "you are banned from this server (permanent)");
        assert!(a.unban("ip:25.1.2.3").unwrap().0);
        assert!(!a.unban("ip:25.1.2.3").unwrap().0);
        // The allowlist.
        a.allowlist_on = true;
        assert!(a.check(&ids(A)).unwrap_err().contains("allowlisted"));
        assert!(a.allow(A).unwrap().0);
        assert!(!a.allow(A).unwrap().0, "already on it");
        assert!(a.check(&ids(A)).is_ok());
        a.ban(A, None, "console", "x").unwrap();
        assert!(a.check(&ids(A)).unwrap_err().contains("banned"), "a ban beats the allowlist");
        a.allowlist_on = false;
        assert!(a.check(&ids(B)).is_ok());
    }

    #[test]
    fn bans_and_allowlist_survive_a_restart() {
        let d = dir();
        let t = Arc::new(AtomicU64::new(500));
        let mut a = Access::load(d.join(BANS_FILE), d.join(ALLOWLIST_FILE)).unwrap().with_clock(clock(&t));
        assert_eq!(a.ban(A, None, "console", "cheating\tbadly").unwrap(), None);
        a.ban(B, Some(60), "Kim the mod", "spam").unwrap();
        a.ban("ip:25.1.2.3", Some(10), "console", "short").unwrap();
        a.allow(B).unwrap();
        a.allow("ip:::1").unwrap();
        a.disallow("ip:::1").unwrap();
        // A second ban of the same identifier replaces the first.
        a.ban(A, None, "console", "cheating").unwrap();
        drop(a);
        t.store(520, Ordering::Relaxed);
        let mut b = Access::load(d.join(BANS_FILE), d.join(ALLOWLIST_FILE)).unwrap().with_clock(clock(&t));
        let bans: Vec<_> = b.bans().cloned().collect();
        assert_eq!(bans.len(), 2, "{bans:?}");
        assert_eq!(bans[0], Ban { identifier: B.into(), until: Some(560), at: 500, by: "Kim the mod".into(), reason: "spam".into() });
        assert_eq!(bans[1], Ban { identifier: A.into(), until: None, at: 500, by: "console".into(), reason: "cheating".into() });
        assert_eq!(b.allowed().collect::<Vec<_>>(), [B]);
        assert!(b.check(&[A.into()]).unwrap_err().contains("cheating (permanent)"));
        // Expired bans are left out the next time the file is written.
        t.store(600, Ordering::Relaxed);
        b.unban(A).unwrap();
        let text = std::fs::read_to_string(d.join(BANS_FILE)).unwrap();
        assert_eq!(text.lines().filter(|l| !l.starts_with('#')).count(), 0, "{text}");
        assert!(!d.join(format!("{BANS_FILE}.tmp")).exists());
    }

    #[test]
    fn a_damaged_file_stops_the_server_with_its_line() {
        let d = dir();
        std::fs::write(d.join(BANS_FILE), format!("# x\n\n{A}\tperm\t1\tconsole\tok\n{B}\tsoon\t1\tconsole\tx\n")).unwrap();
        let e = Access::load(d.join(BANS_FILE), d.join(ALLOWLIST_FILE)).unwrap_err();
        assert!(e.ends_with(&format!("{BANS_FILE}:4: bad end `soon` (unix seconds or perm)")), "{e}");
        std::fs::write(d.join(BANS_FILE), format!("{A}\tperm\n")).unwrap();
        assert!(Access::load(d.join(BANS_FILE), d.join(ALLOWLIST_FILE)).unwrap_err().contains(":1: a ban needs 5"));
        std::fs::write(d.join(BANS_FILE), "").unwrap();
        std::fs::write(d.join(ALLOWLIST_FILE), "\u{feff}# list\nsteam:1\n").unwrap();
        assert!(Access::load(d.join(BANS_FILE), d.join(ALLOWLIST_FILE)).unwrap_err().contains(":2: `steam:1` is not an identifier"));
        // A reason may hold tabs only as the last field's text; it is read back cleaned.
        std::fs::write(d.join(ALLOWLIST_FILE), "").unwrap();
        std::fs::write(d.join(BANS_FILE), format!("{A}\tperm\t1\tconsole\ta\tb\n")).unwrap();
        let a = Access::load(d.join(BANS_FILE), d.join(ALLOWLIST_FILE)).unwrap();
        assert_eq!(a.bans().next().unwrap().reason, "a b");
    }

    #[test]
    fn one_who_is_not_on_the_list_gets_a_code_and_a_moderator_answers_it() {
        let d = dir();
        let t = Arc::new(AtomicU64::new(1_000_000));
        let load = || {
            let mut a = Access::load(d.join(BANS_FILE), d.join(ALLOWLIST_FILE)).unwrap().with_requests(d.join(REQUESTS_FILE)).unwrap().with_clock(clock(&t));
            a.allowlist_on = true;
            a
        };
        let id = |n: u32| format!("sixm:{n:040x}");
        let from = |n: u32, ip: &str| vec![id(n), format!("ip:{ip}"), id(n).replacen("sixm:", "license:", 1)];
        let mut a = load();
        let why = a.check_join(&from(1, "25.1.2.3"), "Ari\tX").unwrap_err();
        let code = why.rsplit(' ').next().unwrap().to_string();
        assert!(why.starts_with(NOT_LISTED) && code.len() == 6 && code.starts_with('R') && why.len() <= revived_net::proto::MAX_REFUSE_TEXT, "{why}");
        assert_eq!(a.check_join(&from(1, "25.1.2.3"), "Ari"), Err(why.clone()), "the same code each time");
        assert_eq!(a.take_new_requests().len(), 1);
        assert_eq!(a.requests().next().unwrap().name, "Ari X");
        // It outlasts a restart, without the address.
        let file = std::fs::read_to_string(d.join(REQUESTS_FILE)).unwrap();
        assert!(file.contains(&code) && !file.contains("25.1.2.3"), "{file}");
        let mut a = load();
        assert_eq!(a.check_join(&from(1, "25.1.2.3"), "Ari"), Err(why));
        assert!(a.answer("RXXXXX", true).is_err());
        assert_eq!(a.answer(&code.to_lowercase(), true).unwrap().0.identifier, id(1));
        assert!(a.check_join(&from(1, "25.1.2.3"), "Ari").is_ok());
        assert!(a.answer(&code, true).is_err(), "once");
        // Refused: they hear so for a week, and may then ask again.
        let why = a.check_join(&from(2, "25.1.2.4"), "Bea").unwrap_err();
        a.answer(why.rsplit(' ').next().unwrap(), false).unwrap();
        assert!(a.check_join(&from(2, "25.1.2.4"), "Bea").unwrap_err().ends_with("Your request was refused"));
        assert_eq!(a.requests().count(), 0);
        t.fetch_add(REQUEST_SECS, Ordering::Relaxed);
        assert!(a.check_join(&from(2, "25.1.2.4"), "Bea").unwrap_err().contains("this code"));
        // A banned player gets no code, and one address only so many, however many keys it makes.
        a.ban(&id(3), None, "console", "x").unwrap();
        assert!(a.check_join(&from(3, "25.1.2.5"), "Cam").unwrap_err().contains("banned"));
        let given = |a: &mut Access, ip: &dyn Fn(u32) -> String| (100..120).filter(|n| a.check_join(&from(*n, &ip(*n)), "Flood").is_err_and(|e| e.contains("this code"))).count();
        assert_eq!(given(&mut a, &|_| "25.9.9.9".into()), MAX_REQUESTS_PER_ADDRESS);
        a.requests.clear();
        assert_eq!(given(&mut a, &|n| format!("2001:db8:1:2::{n}")), MAX_REQUESTS_PER_ADDRESS, "a home's IPv6 network is one");
        // An answered one makes place for the next from there.
        assert!(a.check_join(&from(130, "2001:db8:1:2::9"), "Gil").is_err_and(|e| !e.contains("this code")));
        let code = a.requests().next().unwrap().code.clone();
        a.answer(&code, true).unwrap();
        assert!(a.check_join(&from(130, "2001:db8:1:2::9"), "Gil").unwrap_err().contains("this code"));
        // Whoever is put on the list by hand no longer asks.
        let n = a.requests().count();
        let first = a.requests().next().unwrap().identifier.clone();
        a.allow(&first).unwrap();
        assert_eq!(a.requests().count(), n - 1);
    }
}
