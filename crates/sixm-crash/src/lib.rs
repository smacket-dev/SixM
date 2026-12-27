//! SixM v0.6: redacting crash reports, shared by the server (`server/src/crash.rs`) and the game client.
//!
//! [`redact`] hides memory addresses, IP addresses, long hex values (identifiers, keys) and the user name in
//! home folder paths: what the server's local reports need. [`redact_strict`] is for reports that leave the
//! player's PC (client crash reports a player chooses to send to a server): it also removes whole file paths,
//! values after words like `token=` or `password:`, long token-like runs and e-mail addresses.
//!
//! [`breadcrumb`] keeps a small ring of the most recent things the program did (joins, resource starts, log lines);
//! every report written by [`Reports::write`] ends with them, so a crash says what led up to it.
//!
//! [`Reports`] keeps a folder of client reports: written redacted, the newest few kept, each one pending until it
//! is sent (or the player deletes it).

use std::path::{Path, PathBuf};

/// SixM v0.6: the runtime-owned network events of screenshots and crash reports (`__sixm_internal:` names, which
/// scripts can't register or trigger), shared by the server and the game client.
pub mod events {
    /// Server to client: `(token, reason, max_bytes)`.
    pub const SCREENSHOT: &str = "__sixm_internal:screenshot";
    /// Client to server: `(token, why)`.
    pub const SCREENSHOT_FAILED: &str = "__sixm_internal:screenshotFailed";
    /// Client to server: `(count)`.
    pub const CRASH_OFFER: &str = "__sixm_internal:crashOffer";
    /// Server to client: `(max_bytes, token, ...)`.
    pub const CRASH_TICKETS: &str = "__sixm_internal:crashTickets";
    /// Reports sent at most per offer.
    pub const MAX_REPORTS_PER_OFFER: usize = 3;
}

/// Hex runs at least this long (without `0x`) are hidden: identifiers, hashes, keys.
const LONG_HEX: usize = 12;

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `s` is a dotted IPv4 address.
fn ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u8>().is_ok())
}

/// `s` looks like an IPv6 address: hex groups with `::` or eight groups (times like 10:38:04 are not).
fn ipv6(s: &str) -> bool {
    let groups = s.split(':').count();
    (s.contains("::") || groups == 8)
        && groups <= 8
        && s.split(':').all(|g| g.len() <= 4 && g.bytes().all(|b| b.is_ascii_hexdigit()))
        && s.bytes().any(|b| b.is_ascii_hexdigit())
}

/// What to put in place of the token that starts `rest`, and its length.
fn token(rest: &str) -> Option<(usize, &'static str)> {
    let b = rest.as_bytes();
    let end_ok = |n: usize| n >= b.len() || !is_word(b[n]);
    // 0x7ff6a1b2c3d4
    if b.len() > 2 && b[0] == b'0' && (b[1] | 0x20) == b'x' {
        let n = 2 + b[2..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
        if n > 2 && end_ok(n) {
            return Some((n, "0x<addr>"));
        }
    }
    // [2001:db8::1]:4000
    if b[0] == b'[' {
        if let Some(close) = rest.find(']') {
            if ipv6(&rest[1..close]) {
                let port = b[close + 1..].strip_prefix(b":").map_or(0, |p| 1 + p.iter().take_while(|c| c.is_ascii_digit()).count());
                return Some((close + 1 + if port > 1 { port } else { 0 }, "<ip>"));
            }
        }
    }
    let run = b.iter().take_while(|&&c| c.is_ascii_hexdigit() || c == b'.' || c == b':').count();
    let mut s = &rest[..run];
    while s.ends_with('.') || (s.ends_with(':') && !s.ends_with("::")) {
        s = &s[..s.len() - 1];
    }
    if s.is_empty() || !end_ok(s.len()) {
        return None;
    }
    // 25.1.2.3 or 25.1.2.3:4000
    let host = match s.rsplit_once(':') {
        Some((h, p)) if ipv4(h) && !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()) => h,
        _ => s,
    };
    if ipv4(host) || ipv6(s) {
        return Some((s.len(), "<ip>"));
    }
    // Plain decimal numbers (byte counts) stay unless very long.
    let letters = s.bytes().any(|c| c.is_ascii_alphabetic());
    if s.len() >= LONG_HEX && s.bytes().all(|c| c.is_ascii_hexdigit()) && (letters || s.len() >= 32) {
        return Some((s.len(), "<hex>"));
    }
    None
}

/// Replaces the user name in `C:\Users\<name>`, `/home/<name>` and `/Users/<name>` paths.
fn redact_homes(text: &str) -> String {
    let mut out = text.to_string();
    for (prefix, sep) in [("\\Users\\", '\\'), ("/Users/", '/'), ("/home/", '/'), ("\\users\\", '\\')] {
        let mut from = 0;
        while let Some(at) = out[from..].find(prefix).map(|p| p + from) {
            let start = at + prefix.len();
            let len = out[start..].find(|c: char| c == sep || c.is_whitespace() || c == '"' || c == '\'').unwrap_or(out.len() - start);
            if len > 0 && &out[start..start + len] != "<user>" {
                out.replace_range(start..start + len, "<user>");
            }
            from = start + "<user>".len().min(out.len() - start);
        }
    }
    out
}

/// Hides logins in addresses (`mysql://user:password@host`) and the rest of a line that has
/// `mysql_connection_string` with a value.
fn redact_logins(text: &str) -> String {
    let mut out = text.to_string();
    let mut from = 0;
    while let Some(at) = out[from..].find("://").map(|p| p + from + 3) {
        // A password may hold anything but the space or quote after the address.
        let end = out[at..].find(|c: char| c.is_whitespace() || matches!(c, '"' | '`' | '<' | '>')).map_or(out.len(), |n| at + n);
        match out[at..end].rfind('@') {
            Some(login) => {
                out.replace_range(at..at + login, "<hidden>");
                from = at + "<hidden>@".len();
            }
            None => from = at,
        }
    }
    const NAME: &str = "mysql_connection_string";
    let mut from = 0;
    while let Some(at) = out[from..].to_ascii_lowercase().find(NAME).map(|p| p + from + NAME.len()) {
        let end = out[at..].find('\n').map_or(out.len(), |n| at + n);
        let rest = out[at..end].to_ascii_lowercase();
        from = at;
        if ["://", "password", "pwd", "pass=", "host="].iter().any(|w| rest.contains(w)) && !rest.contains("user:password@host") {
            out.replace_range(at..end, " <hidden>");
        }
    }
    out
}

/// `text` with memory addresses, IP addresses, long hex values, home folder user names and logins replaced.
pub fn redact(text: &str) -> String {
    let s = redact_homes(&redact_logins(text));
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if i == 0 || !is_word(b[i - 1]) {
            if let Some((n, with)) = token(&s[i..]) {
                out.push_str(with);
                i += n;
                continue;
            }
        }
        let c = s[i..].chars().next().expect("i is on a char boundary");
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Words whose value is hidden by [`redact_strict`] (`token=...`, `password: ...`).
const SECRET_WORDS: &[&str] = &["token", "secret", "password", "passwd", "pwd", "key", "auth", "authorization", "cookie", "session", "bearer", "webhook"];

/// Shortest letters-and-digits run [`redact_strict`] treats as a token.
const LONG_TOKEN: usize = 24;

fn path_char(c: char) -> bool {
    !(c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'))
}

/// Where the path that starts `rest` ends, if one does: `C:\..`, `C:/..`, `\\host\..` or `/a/b..` (two parts or more).
fn path_len(rest: &str) -> Option<usize> {
    let b = rest.as_bytes();
    let starts = (b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || (b.len() > 2 && b[0] == b'\\' && b[1] == b'\\' && b[2].is_ascii_alphanumeric())
        || (b.len() > 3 && b[0] == b'/' && b[1].is_ascii_alphanumeric() && rest[1..].split(path_char_not).next().is_some_and(|p| p.contains('/')));
    if !starts {
        return None;
    }
    let n = rest.find(|c: char| !path_char(c)).unwrap_or(rest.len());
    // A line number or a closing colon after the path stays.
    let mut end = n;
    let t = &rest[..end];
    let last_sep = t.rfind(['\\', '/']).unwrap_or(0);
    if let Some(colon) = t[last_sep..].find(':').map(|c| c + last_sep).filter(|&c| c > 2 && t[c + 1..].bytes().all(|d| d.is_ascii_digit() || d == b':')) {
        end = colon;
    }
    Some(end)
}

fn path_char_not(c: char) -> bool {
    !path_char(c)
}

/// `<path>`, keeping a last part that looks like a file name (`<path>\client.lua`).
fn hide_path(p: &str) -> String {
    let trimmed = p.trim_end_matches(['.', ':']);
    let last = trimmed.rsplit(['\\', '/']).next().unwrap_or("");
    let sep = if trimmed.contains('\\') { '\\' } else { '/' };
    let file = last.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && (1..=5).contains(&ext.len()) && ext.bytes().all(|c| c.is_ascii_alphanumeric()));
    let mut out = if file { format!("<path>{sep}{last}") } else { "<path>".to_string() };
    out.push_str(&p[trimmed.len()..]);
    out
}

fn tokenish(s: &str) -> bool {
    s.len() >= LONG_TOKEN
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'_' | b'-' | b'='))
        && s.bytes().any(|c| c.is_ascii_digit())
        && s.bytes().any(|c| c.is_ascii_alphabetic())
}

/// `text` with everything [`redact`] hides, and also file paths, values of secret-looking settings, long
/// token-like runs and e-mail addresses: for reports that leave this PC.
pub fn redact_strict(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&strict_line(line));
    }
    redact(&out)
}

/// Last parts of names whose value [`redact_shown`] and [`redact_typed`] hide (`rcon_password`, `api-token`).
const SHOWN_SECRETS: &[&str] = &["pwd", "pass", "authorization", "bearer", "cookie", "credential", "credentials"];
/// The same for longer ones, which also count written together (`authtoken`, `accessToken`, `license_key`).
const SHOWN_ENDS: &[&str] = &["password", "passwd", "passphrase", "token", "secret", "apikey", "licensekey", "privatekey", "secretkey", "webhook"];

/// Whether a value under this name is one the player shouldn't see.
fn names_a_secret(name: &str) -> bool {
    let joined: String = name.chars().filter(|c| !matches!(c, '_' | '-')).map(|c| c.to_ascii_lowercase()).collect();
    // `db_pass` and `dbPass`, but not `bypass`.
    let end = name.trim_end_matches(|c: char| c.is_ascii_lowercase());
    let last = if end.ends_with(|c: char| c.is_ascii_uppercase()) && name.len() > end.len() { &name[end.len() - 1..] } else { name.rsplit(['_', '-']).next().unwrap_or_default() };
    SHOWN_ENDS.iter().any(|s| joined.ends_with(s)) || SHOWN_SECRETS.contains(&last.to_ascii_lowercase().as_str())
}

/// Hides the values of secret-looking names in one line, and what follows `/webhooks/` in an address. With `spaced` the
/// value may follow after nothing but a space, as in a typed command.
fn hide_values(line: &str, spaced: bool) -> String {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        let n = rest.find(|c| !part(c)).unwrap_or(rest.len());
        if n == 0 {
            let c = rest.chars().next().expect("not empty");
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let (name, after) = rest.split_at(n);
        out.push_str(name);
        rest = after;
        let lower = name.to_ascii_lowercase();
        if lower == "webhooks" && after.starts_with('/') {
            out.push_str("/<hidden>");
            rest = &after[after.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>')).unwrap_or(after.len())..];
            continue;
        }
        if !names_a_secret(name) {
            continue;
        }
        let quoted = after.trim_start_matches(['"', '\'']);
        let value = quoted.trim_start_matches([' ', '\t']);
        let value = match value.strip_prefix(['=', ':']) {
            Some(v) => v,
            None if spaced && value.len() < quoted.len() => value,
            // `Bearer abc`: a scheme, not a name.
            None if lower == "bearer" && value.len() < quoted.len() => value,
            None => continue,
        };
        // Headers carry theirs after a scheme word, and cookies are lists.
        let whole = matches!(lower.as_str(), "authorization" | "cookie");
        let start = value.trim_start_matches([' ', '\t']);
        let quote = start.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'));
        let start = quote.map_or(start, |q| &start[q.len_utf8()..]);
        let end = match quote {
            Some(q) => start.find(q),
            None if whole => None,
            None => start.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | '}')),
        }
        .unwrap_or(start.len());
        out.push_str(&after[..after.len() - start.len()]);
        if end > 0 {
            out.push_str("<hidden>");
        }
        rest = &start[end..];
    }
    out
}

/// `text` that scripts or a server wrote, as this PC's player may see it: without IP addresses, logins, webhooks, values
/// of secret-looking settings and home folder names. Hex numbers and hashes stay, unlike in [`redact`].
pub fn redact_shown(text: &str) -> String {
    let s: Vec<String> = redact_homes(&redact_logins(text)).split('\n').map(|l| hide_values(l, false)).collect();
    let s = s.join("\n");
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if i == 0 || !is_word(b[i - 1]) {
            if let Some((n, with)) = token(&s[i..]).filter(|(_, with)| *with == "<ip>") {
                out.push_str(with);
                i += n;
                continue;
            }
        }
        let c = s[i..].chars().next().expect("i is on a char boundary");
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// A command line the player typed, without the logins and secrets in it.
pub fn redact_typed(line: &str) -> String {
    hide_values(&redact_logins(line), true)
}

fn strict_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let b = line.as_bytes();
    let mut i = 0;
    let mut hide_next = false;
    while i < line.len() {
        let boundary = i == 0 || !(is_word(b[i - 1]) || b[i - 1] == b'.' || b[i - 1] == b'\\' || b[i - 1] == b'/' || b[i - 1] == b'@');
        let rest = &line[i..];
        if boundary {
            if let Some(n) = path_len(rest) {
                out.push_str(&hide_path(&rest[..n]));
                i += n;
                continue;
            }
            // A word: maybe a secret's name, a token, or an e-mail address.
            let n = rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '_' | '-' | '=' | '.' | '@'))).unwrap_or(rest.len());
            if n > 0 {
                let word = &rest[..n];
                if hide_next {
                    hide_next = false;
                    out.push_str("<hidden>");
                    i += n;
                    continue;
                }
                if let Some((user, host)) = word.split_once('@') {
                    if !user.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.') {
                        out.push_str("<email>");
                        i += n;
                        continue;
                    }
                }
                // `token=abc`: the name, the sign, then the value hidden.
                let name_len = word.find(['=', ':']).unwrap_or(word.len());
                let name = word[..name_len].trim_end_matches(['_', '-']);
                let lower = name.to_ascii_lowercase();
                let secret = SECRET_WORDS.iter().any(|w| lower == *w || lower.ends_with(&format!("_{w}")) || lower.ends_with(&format!("-{w}")));
                if secret {
                    let after = &rest[name_len..];
                    let sign = after.len() - after.trim_start_matches([' ', '\t']).len();
                    let after_ws = &after[sign..];
                    if let Some(c) = after_ws.chars().next().filter(|c| *c == '=' || *c == ':') {
                        out.push_str(&rest[..name_len + sign + 1]);
                        i += name_len + sign + c.len_utf8();
                        // Headers carry their secret after a scheme word: the rest of the line goes.
                        if lower == "authorization" || lower == "cookie" {
                            out.push_str(" <hidden>");
                            return out;
                        }
                        let pad = line[i..].len() - line[i..].trim_start_matches([' ', '\t', '"', '\'']).len();
                        out.push_str(&line[i..i + pad]);
                        i += pad;
                        let v = line[i..].find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',' || c == ';').unwrap_or(line.len() - i);
                        if v > 0 {
                            out.push_str("<hidden>");
                            i += v;
                        }
                        continue;
                    }
                    if lower == "bearer" {
                        hide_next = true;
                    }
                }
                let core = word.trim_end_matches('.');
                if tokenish(core) {
                    out.push_str("<token>");
                    i += core.len();
                    continue;
                }
            }
        }
        let c = rest.chars().next().expect("i is on a char boundary");
        if !c.is_whitespace() && hide_next && !c.is_ascii_alphanumeric() {
            hide_next = false;
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Breadcrumbs kept: the newest this many.
pub const BREADCRUMBS: usize = 32;
/// Longest breadcrumb kept, in bytes.
pub const BREADCRUMB_LEN: usize = 200;

static CRUMBS: std::sync::Mutex<std::collections::VecDeque<(u64, String)>> = std::sync::Mutex::new(std::collections::VecDeque::new());
static CRUMBS_START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Notes `what` as a recent action (one line, cut to [`BREADCRUMB_LEN`]); the oldest beyond [`BREADCRUMBS`] goes.
/// Waits for the ring if another thread is using it (each holder only pushes, pops or copies 32 short lines),
/// so no breadcrumb is lost. Crash handlers only read ([`breadcrumbs`]), which never waits.
pub fn breadcrumb(what: &str) {
    let at = CRUMBS_START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64;
    let mut line: String = what.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    cut_plain(&mut line, BREADCRUMB_LEN);
    // A panic while holding the ring can't leave it half-changed (push and pop are whole), so poison is ignored.
    let mut q = CRUMBS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if q.len() == BREADCRUMBS {
        q.pop_front();
    }
    q.push_back((at, line));
}

/// The breadcrumbs, oldest first, as `[  12.345 s] what` lines (not redacted: [`Reports::write`] redacts).
/// A crash must not wait on a lock it may never get (the faulting thread could be the holder), so this tries a
/// bounded number of times, yielding between tries, and gives up with an empty list.
pub fn breadcrumbs() -> Vec<String> {
    for _ in 0..1000 {
        match CRUMBS.try_lock() {
            Ok(q) => return q.iter().map(|(ms, l)| format!("[{:8}.{:03} s] {l}", ms / 1000, ms % 1000)).collect(),
            Err(std::sync::TryLockError::Poisoned(p)) => {
                let q = p.into_inner();
                return q.iter().map(|(ms, l)| format!("[{:8}.{:03} s] {l}", ms / 1000, ms % 1000)).collect();
            }
            Err(std::sync::TryLockError::WouldBlock) => std::thread::yield_now(),
        }
    }
    Vec::new()
}

fn cut_plain(s: &mut String, max: usize) {
    if s.len() > max {
        let mut at = max;
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        s.truncate(at);
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Longest report a client keeps or sends (bigger ones are cut, with a note).
pub const MAX_REPORT: usize = 32 * 1024;

/// A client's crash reports in one folder: `client-<time>-<kind>.txt` while pending, renamed to
/// `client-<time>-<kind>.sent.txt` once a server has it. The newest `keep` files are kept.
#[derive(Clone, Debug)]
pub struct Reports {
    pub dir: PathBuf,
    pub keep: usize,
}

/// A report waiting to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    /// Its file name, which [`Reports::mark_sent`] and [`Reports::delete`] take.
    pub name: String,
    pub text: String,
}

impl Reports {
    pub fn new(dir: impl Into<PathBuf>, keep: usize) -> Self {
        Self { dir: dir.into(), keep }
    }

    /// Writes `body`, redacted with [`redact_strict`] and cut to [`MAX_REPORT`], as a new pending report.
    pub fn write(&self, app: &str, version: &str, kind: &str, body: &str) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(&self.dir)?;
        let stamp = unix_now();
        let kind: String = kind.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(24).collect();
        let mut path = self.dir.join(format!("client-{stamp}-{kind}.txt"));
        let mut n = 1;
        while path.exists() || path.with_extension("sent.txt").exists() {
            n += 1;
            path = self.dir.join(format!("client-{stamp}-{kind}-{n}.txt"));
        }
        let crumbs = breadcrumbs();
        let recent = if crumbs.is_empty() { String::new() } else { format!("\nrecent actions (oldest first):\n{}\n", crumbs.join("\n")) };
        let mut text = format!(
            "SixM {app} {kind} report (file paths, addresses, identifiers and tokens are removed)\nversion: {version}\ntime: {stamp} (Unix)\n\n{}\n{}",
            redact_strict(body),
            redact_strict(&recent)
        );
        cut(&mut text, MAX_REPORT);
        std::fs::write(&path, text)?;
        self.prune();
        Ok(path)
    }

    fn files(&self) -> Vec<(std::time::SystemTime, String)> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut v: Vec<_> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                (name.starts_with("client-") && name.ends_with(".txt")).then(|| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), name))
            })
            .collect();
        v.sort();
        v
    }

    /// Deletes all but the newest `keep` reports, sent or not.
    pub fn prune(&self) {
        let files = self.files();
        let extra = files.len().saturating_sub(self.keep);
        for (_, name) in files.into_iter().take(extra) {
            let _ = std::fs::remove_file(self.dir.join(name));
        }
    }

    /// Reports not sent yet, oldest first.
    pub fn pending(&self) -> Vec<Pending> {
        self.files()
            .into_iter()
            .filter(|(_, n)| !n.ends_with(".sent.txt"))
            .filter_map(|(_, name)| {
                let mut text = std::fs::read_to_string(self.dir.join(&name)).ok()?;
                cut(&mut text, MAX_REPORT);
                Some(Pending { name, text })
            })
            .collect()
    }

    fn named(&self, name: &str) -> Option<PathBuf> {
        let ok = name.starts_with("client-") && name.ends_with(".txt") && !name.contains(['/', '\\']) && !name.contains("..");
        ok.then(|| self.dir.join(name))
    }

    /// The report `name` reached a server: it stays, but isn't offered again.
    pub fn mark_sent(&self, name: &str) -> std::io::Result<()> {
        let Some(p) = self.named(name) else { return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a report name")) };
        if name.ends_with(".sent.txt") {
            return Ok(());
        }
        std::fs::rename(&p, p.with_extension("sent.txt"))
    }

    /// Deletes the report `name`.
    pub fn delete(&self, name: &str) -> std::io::Result<()> {
        let Some(p) = self.named(name) else { return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a report name")) };
        std::fs::remove_file(p)
    }
}

/// Cuts `text` to at most `max` bytes on a character boundary, with a note.
pub fn cut(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    const NOTE: &str = "\n[cut: the report was longer]\n";
    let mut at = max.saturating_sub(NOTE.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    text.truncate(at);
    text.push_str(NOTE);
}

/// The message of a panic payload.
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into())
}

/// The folder part of a path is never written: only its file name.
pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_players_console_shows_no_secrets_or_addresses() {
        for (text, want) in [
            ("Bea (sixm:0a1b2c3d4e5f60718293a4b5) from 25.1.2.3:4000 at 0x7ff612345678", "Bea (sixm:0a1b2c3d4e5f60718293a4b5) from <ip> at 0x7ff612345678"),
            ("peer [2001:db8::1]:7777 gone at 10:38:04", "peer <ip> gone at 10:38:04"),
            ("{\"password\":\"a b\", \"n\": 3}", "{\"password\":\"<hidden>\", \"n\": 3}"),
            ("rcon_password = hunter2; next", "rcon_password = <hidden>; next"),
            ("Authorization: Bearer abc.def ghi", "Authorization: <hidden>"),
            ("using Bearer abc.def now", "using Bearer <hidden> now"),
            ("https://hooks.example.com/api/webhooks/123/abc-def done", "https://hooks.example.com/api/webhooks/<hidden> done"),
            ("mysql://root:pw@db/x", "mysql://<hidden>@db/x"),
            ("wrong password for Bea, key: F5", "wrong password for Bea, key: F5"),
            ("{accessToken: 'abc', \"dbPassword\":\"x\"}", "{accessToken: '<hidden>', \"dbPassword\":\"<hidden>\"}"),
            ("sv_licenseKey=abc steam_webApiKey: abc dbPass=x authtoken=y", "sv_licenseKey=<hidden> steam_webApiKey: <hidden> dbPass=<hidden> authtoken=<hidden>"),
            ("bypass=1 compass: north monkey=2 PASS=3", "bypass=1 compass: north monkey=2 PASS=<hidden>"),
            ("naïve пароль ok", "naïve пароль ok"),
        ] {
            assert_eq!(redact_shown(text), want);
        }
        assert_eq!(redact_typed("set rcon_password hunter2 now"), "set rcon_password <hidden> now");
        assert_eq!(redact_typed("login --token=abc 25.1.2.3"), "login --token=<hidden> 25.1.2.3");
        assert_eq!(redact_typed("password \"two words\""), "password \"<hidden>\"");
        assert_eq!(redact_typed("say hi"), "say hi");
    }

    #[test]
    fn redacts_addresses_and_user_names() {
        let cases = [
            ("join  #1 \"Ann\" from 25.1.2.3:51234 as sixm:0123456789abcdef0123", "join  #1 \"Ann\" from <ip> as sixm:<hex>"),
            ("ban ip:192.168.1.20 ok", "ban ip:<ip> ok"),
            ("  12: 0x7ff6a1b2c3d4 - sixm_server::main", "  12: 0x<addr> - sixm_server::main"),
            ("at 0X1F", "at 0x<addr>"),
            ("peer [2001:db8::1]:4000 and ::1 and fe80::1ff:fe23:4567:890a", "peer <ip> and <ip> and <ip>"),
            ("a :: b", "a :: b"),
            ("C:\\Users\\Elena\\SixM\\server.toml", "C:\\Users\\<user>\\SixM\\server.toml"),
            ("/home/alex/sixm and /Users/sam/x", "/home/<user>/sixm and /Users/<user>/x"),
        ];
        for (input, want) in cases {
            assert_eq!(redact(input), want, "{input}");
        }
    }

    #[test]
    fn redacts_the_database_login() {
        for (input, want) in [
            ("set mysql_connection_string \"mysql://sixm:s3@cret/x@db.example/city\"", "set mysql_connection_string <hidden>"),
            ("set MySQL_Connection_String \"user=a;password=s3cret;host=b\"\nnext", "set MySQL_Connection_String <hidden>\nnext"),
            ("panicked at mysql://a:s3cret@h/d and http://127.0.0.1:1/x", "panicked at mysql://<hidden>@h/d and http://<ip>/x"),
        ] {
            assert_eq!(redact(input), want);
            assert!(!redact_strict(input).contains("s3"));
        }
        let keep = "no database server answers at the address in mysql_connection_string";
        assert_eq!(redact(keep), keep);
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        for keep in [
            "[   12.345] sixm-server 0.0.91 listening (proto 5) at 10:38:04",
            "tick mean 505 us p99 990 us, cafe, deadbeef, 1.2.3, 300.1.2.3",
            "server/src/main.rs:120:5",
            "bytes 123456789012",
            "über 0xyz",
        ] {
            assert_eq!(redact(keep), keep);
        }
    }

    #[test]
    fn strict_redaction_removes_paths_secrets_tokens_and_mail() {
        let cases = [
            ("loaded from C:\\Users\\Elena\\Games\\VODKA\\mods\\sixm-0.0.91.dll ok", "loaded from <path>\\sixm-0.0.91.dll ok"),
            ("cache D:/SixM/sixm-cache/assets", "cache <path>"),
            ("share \\\\nas\\games\\x.cfg", "share <path>\\x.cfg"),
            ("at /home/alex/.cargo/registry/src/x/lib.rs:12:5", "at <path>/lib.rs:12:5"),
            ("token=abc123 next", "token=<hidden> next"),
            ("password: \"hunter2\" and more", "password: \"<hidden>\" and more"),
            ("sv_licenseKey = zz9", "sv_licenseKey = zz9"),
            ("dashboard_token=q1", "dashboard_token=<hidden>"),
            ("Authorization: Bearer eyJhbGciOiJIUzI1NiJ9xyz", "Authorization: <hidden>"),
            ("sent Bearer abc", "sent Bearer <hidden>"),
            ("got Kj8sP2qLmN4vX7zR1tY6wB3e from it", "got <token> from it"),
            ("mail elena@example.org now", "mail <email> now"),
            ("from 25.1.2.3:4000 0x7ff6a1b2c3d4", "from <ip> 0x<addr>"),
        ];
        for (input, want) in cases {
            assert_eq!(redact_strict(input), want, "{input}");
        }
    }

    #[test]
    fn strict_redaction_keeps_source_places_and_symbols() {
        for keep in [
            "panicked at client/src/core/net.rs:120:5:",
            "  3: sixm_lua_client::ClientScripts::tick",
            "attempt to divide by zero",
            "version: 0.0.91",
            "a/b is a ratio",
        ] {
            assert_eq!(redact_strict(keep), keep);
        }
    }

    #[test]
    fn breadcrumbs_keep_the_newest_and_go_into_reports_redacted() {
        // Other threads reading the ring (as `Reports::write` does in parallel tests) must not make notes go missing.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = breadcrumbs();
                    }
                })
            })
            .collect();
        for i in 0..BREADCRUMBS + 5 {
            breadcrumb(&format!("step {i}"));
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for r in readers {
            r.join().unwrap();
        }
        breadcrumb(&format!("joined 25.1.2.3:4000 token=abc\nsecond line {}", "x".repeat(500)));
        let b = breadcrumbs();
        assert_eq!(b.len(), BREADCRUMBS);
        assert!(b[0].ends_with("step 6"), "{}", b[0]);
        assert!(b.last().unwrap().len() < BREADCRUMB_LEN + 20);
        let d = std::env::temp_dir().join(format!("sixm-crash-crumbs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let r = Reports::new(&d, 3);
        r.write("client", "0.0.91", "panic", "boom").unwrap();
        let text = &r.pending()[0].text;
        assert!(text.contains("recent actions (oldest first):") && text.contains("] step 36"), "{text}");
        assert!(text.contains("joined <ip> token=<hidden> second line") && !text.contains("25.1.2.3") && !text.contains("abc"), "{text}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn reports_are_written_redacted_kept_pending_and_pruned() {
        let d = std::env::temp_dir().join(format!("sixm-crash-reports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let r = Reports::new(&d, 3);
        for i in 0..5 {
            r.write("client", "0.0.91", "panic", &format!("run {i} at C:\\Users\\Elena\\x token=s3cr3t")).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let p = r.pending();
        assert_eq!(p.len(), 3);
        assert!(p[2].text.contains("run 4 at <path> token=<hidden>"), "{}", p[2].text);
        assert!(!p.iter().any(|x| x.text.contains("Elena") || x.text.contains("s3cr3t")));
        r.mark_sent(&p[0].name).unwrap();
        r.delete(&p[1].name).unwrap();
        assert_eq!(r.pending().iter().map(|x| x.name.clone()).collect::<Vec<_>>(), [p[2].name.clone()]);
        assert!(r.mark_sent("../evil.txt").is_err() && r.delete("client-..\\x.txt").is_err());
        let big = "x".repeat(MAX_REPORT * 2);
        r.write("client", "0.0.91", "panic", &big).unwrap();
        assert!(r.pending().iter().all(|x| x.text.len() <= MAX_REPORT));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
