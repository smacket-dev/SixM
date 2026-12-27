//! SixM v0.6: the dashboard's audit log, redacted.
//!
//! Every sign-in (good or bad), sign-out, revocation, refused request and change made through the dashboard
//! is one line in [`AUDIT_FILE`] (appended, never rewritten) and in a ring of the last [`KEEP`] for the
//! dashboard's Audit page. A line is `unix time<TAB>operator<TAB>action<TAB>ok|denied|failed<TAB>detail`.
//!
//! Redaction ([`redact`]): IP addresses become `<ip>`; a console line keeps its command word and, for
//! `set`, `seta`, `setr` and `sets` (whose values may be secrets), only the convar's name; passwords, PINs, session and
//! CSRF tokens are never passed in. Details are cut at [`MAX_DETAIL`] bytes.

use std::collections::VecDeque;
use std::io::Write;
use std::net::IpAddr;
use std::path::PathBuf;

/// Default audit file, in the server's data folder.
pub const AUDIT_FILE: &str = "sixm-audit.log";
/// Records kept in memory for the dashboard.
pub const KEEP: usize = 500;
/// Longest detail kept, in bytes.
pub const MAX_DETAIL: usize = 300;

/// How a request ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// Refused by the role ceiling, ACE, CSRF or a bad password.
    Denied,
    /// Allowed, but the command said `Error:`.
    Failed,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Denied => "denied",
            Outcome::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub at: u64,
    pub operator: String,
    pub action: String,
    pub outcome: Outcome,
    pub detail: String,
}

impl Record {
    pub fn line(&self) -> String {
        format!("{}\t{}\t{}\t{}\t{}", self.at, self.operator, self.action, self.outcome.name(), self.detail)
    }
}

/// A run of characters that could be (part of) an address.
fn addr_char(c: char) -> bool {
    c.is_ascii_hexdigit() || c == '.' || c == ':' || c == '[' || c == ']'
}

/// `run` is an IP address, with or without brackets or a port.
fn is_ip(run: &str) -> bool {
    if run.parse::<IpAddr>().is_ok() {
        return true;
    }
    let r = run.trim_matches(|c| c == ':' || c == '.');
    if r.parse::<IpAddr>().is_ok() || r.parse::<std::net::SocketAddr>().is_ok() {
        return true;
    }
    // `1.2.3.4:5` is a SocketAddr; `[::1]` alone is not.
    r.strip_prefix('[').and_then(|x| x.split_once(']')).is_some_and(|(ip, _)| ip.parse::<IpAddr>().is_ok())
}

/// `text` with IP addresses replaced by `<ip>`, tabs and line breaks by spaces, cut at [`MAX_DETAIL`].
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if !run.is_empty() {
            // Keep a leading `ip:` prefix's colon outside the address.
            if is_ip(run) && run.chars().filter(char::is_ascii_digit).count() > 0 && (run.contains('.') || run.matches(':').count() >= 2) {
                let lead: String = if run.parse::<IpAddr>().is_ok() { String::new() } else { run.chars().take_while(|&c| c == ':').collect() };
                out.push_str(&lead);
                out.push_str("<ip>");
            } else {
                out.push_str(run);
            }
            run.clear();
        }
    };
    for c in text.chars() {
        if addr_char(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(if c.is_control() { ' ' } else { c });
        }
    }
    flush(&mut run, &mut out);
    if out.len() > MAX_DETAIL {
        let mut cut = MAX_DETAIL;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push('…');
    }
    out
}

/// A line's words as the console reads them. One it refuses (an open quote) is read with its quotes gone.
pub(crate) fn words_of(line: &str) -> Vec<String> {
    let line = line.trim_start_matches('\u{feff}');
    crate::console::tokenize(line).unwrap_or_else(|_| line.replace('"', "").split_whitespace().map(str::to_string).collect())
}

/// A console line as the audit keeps it: `set`, `seta`, `setr` and `sets` keep only the convar's name, and so does a
/// convar that holds a secret when its value was typed behind it. Reads the words as the
/// console does, so quotes around the command don't show the value.
///
/// Only [`crate::console::Console::shown`] knows a convar without `set` from a script's command: use that where there is one.
pub fn redact_console(line: &str) -> String {
    let words = words_of(line);
    let first = words.first().map(String::as_str).unwrap_or_default();
    match first.to_ascii_lowercase().as_str() {
        w if words.len() > 1 && crate::convar::is_secret(w) => format!("{first} <value hidden>"),
        w if crate::convar::Kind::from_command(w).is_some() => format!("{first} {} <value hidden>", words.get(1).map(String::as_str).unwrap_or_default()),
        _ => redact(line),
    }
}

/// SixM v0.8: the audit log, shared by the dashboard's thread and the main loop (the anticheat).
pub type SharedAudit = std::sync::Arc<std::sync::Mutex<Audit>>;

/// The audit log.
#[derive(Debug)]
pub struct Audit {
    /// `None`: memory only (tests).
    path: Option<PathBuf>,
    recent: VecDeque<Record>,
}

impl Audit {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path, recent: VecDeque::with_capacity(KEEP) }
    }

    /// Records one entry. `detail` is redacted here. Returns an error to log if the file can't be written.
    pub fn record(&mut self, at: u64, operator: &str, action: &str, outcome: Outcome, detail: &str) -> Option<String> {
        let r = Record { at, operator: redact(operator), action: action.to_string(), outcome, detail: redact(detail) };
        let mut err = None;
        if let Some(p) = &self.path {
            let written = std::fs::OpenOptions::new().create(true).append(true).open(p).and_then(|mut f| writeln!(f, "{}", r.line()));
            if let Err(e) = written {
                err = Some(format!("dashboard: can't write {}: {e}", p.display()));
            }
        }
        if self.recent.len() == KEEP {
            self.recent.pop_front();
        }
        self.recent.push_back(r);
        err
    }

    /// The last records, newest last.
    pub fn recent(&self) -> impl DoubleEndedIterator<Item = &Record> {
        self.recent.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_addresses_and_secrets() {
        assert_eq!(redact("join from 25.1.2.3:51000 ok"), "join from <ip> ok");
        assert_eq!(redact("ban ip:25.1.2.3 7d"), "ban ip:<ip> 7d");
        assert_eq!(redact("peer [2001:db8::1]:4000 and ::1"), "peer <ip> and <ip>");
        assert_eq!(redact("ban sixm:0123456789abcdef0123456789abcdef01234567 perm cheating"), "ban sixm:0123456789abcdef0123456789abcdef01234567 perm cheating");
        assert_eq!(redact("restart in 10:30, version 0.0.91, cafe"), "restart in 10:30, version 0.0.91, cafe");
        assert_eq!(redact("a\tb\nc"), "a b c");
        assert!(redact(&"x".repeat(1000)).len() <= MAX_DETAIL + 3);
        assert_eq!(redact_console("sets sv_licenseKey abc123secret"), "sets sv_licenseKey <value hidden>");
        assert_eq!(redact_console("SET rcon_password \"hunter2 two\""), "SET rcon_password <value hidden>");
        for line in ["\"SETR\" rcon_password hunter2", "se\"tr\" \"rcon_password\" hunter2", "setr rcon_password \"hunter2"] {
            let shown = redact_console(line);
            assert!(shown.ends_with("rcon_password <value hidden>"), "{shown}");
        }
        assert_eq!(redact_console("ensure chat"), "ensure chat");
    }

    #[test]
    fn appends_to_the_file_and_keeps_a_ring() {
        let path = std::env::temp_dir().join(format!("sixm-dash-audit-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut a = Audit::new(Some(path.clone()));
        assert_eq!(a.record(1, "kim", "ban", Outcome::Ok, "ban ip:25.1.2.3 perm"), None);
        assert_eq!(a.record(2, "kim", "resource", Outcome::Denied, "stop chat"), None);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "1\tkim\tban\tok\tban ip:<ip> perm\n2\tkim\tresource\tdenied\tstop chat\n");
        for i in 0..KEEP as u64 {
            a.record(10 + i, "x", "y", Outcome::Ok, "");
        }
        assert_eq!(a.recent().count(), KEEP);
        assert_eq!(a.recent().next().unwrap().at, 10);
        let _ = std::fs::remove_file(&path);
    }
}
