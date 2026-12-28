//! SixM v0.6: moderation screenshots and players' crash reports (docs/sixm/screenshots.md). No protocol change.
//!
//! - **Screenshots.** `screenshot <server ID> [reason]` (ACE `command.screenshot`; the dashboard and the admin menu
//!   run it too) issues a one-time upload ticket on the asset server for that player's address and sends the
//!   player the runtime-owned event `__sixm_internal:screenshot`. The player's game shows a notice, captures its
//!   screen and posts a JPEG. The server checks it is a JPEG within the size limit and keeps it in
//!   `screenshots/` with a small `.txt` beside it (who, when, asked by whom, why). Old ones are deleted by count,
//!   age and total size. Every request, arrival, refusal and timeout is a log line and an audit record.
//! - **Crash reports.** A player who agrees sends `__sixm_internal:crashOffer(count)` after joining; the server
//!   answers with up to three tickets (once a session per player). Reports arrive as plain text, are redacted again
//!   here (`sixm_crash::redact_strict`) and kept in `crash-reports/clients/`, the newest
//!   [`Limits::crash_keep`] only. The dashboard shows them to hosts.
//!
//! Nothing here is sent anywhere else: files stay in the server's folder.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use revived_net::proto::netevent::{pack, unpack, Arg};
use sixm_assets::{Ticket, Uploads};
use sixm_crash::events::{CRASH_OFFER as CRASH_OFFER_EVENT, CRASH_TICKETS as CRASH_TICKETS_EVENT, MAX_REPORTS_PER_OFFER, SCREENSHOT as SCREENSHOT_EVENT, SCREENSHOT_FAILED as SCREENSHOT_FAILED_EVENT};

use crate::netevent::{EventTarget, ScriptEventIn};
use crate::Server;

/// Where screenshots are kept, in the server's folder.
pub const SCREENSHOT_DIR: &str = "screenshots";
/// Where players' crash reports are kept.
pub const CLIENT_CRASH_DIR: &str = "crash-reports/clients";
/// How long a player's game has to send a screenshot.
pub const SCREENSHOT_WAIT: Duration = Duration::from_secs(30);
/// How long a crash report ticket lasts.
pub const CRASH_WAIT: Duration = Duration::from_secs(60);
/// One screenshot request per player in this time; more are refused.
pub const SCREENSHOT_SPACING: Duration = Duration::from_secs(5);
/// Largest crash report taken.
pub const MAX_CRASH_REPORT: usize = sixm_crash::MAX_REPORT;

/// Retention and size limits (`server.toml`: `screenshot_keep`, `screenshot_days`, `screenshot_max_kib`,
/// `screenshot_total_mib`, `client_crash_keep`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub keep: usize,
    pub days: u32,
    pub max_kib: usize,
    pub total_mib: u64,
    pub crash_keep: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { keep: 200, days: 30, max_kib: 2048, total_mib: 512, crash_keep: 100 }
    }
}

/// A `screenshot` command, for [`Captures::request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShotRequest {
    pub id: u8,
    /// Who asked: `console`, a player's name, or `<operator> (dashboard)`.
    pub by: String,
    pub reason: String,
}

/// Something to log and audit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub operator: String,
    pub action: &'static str,
    pub ok: bool,
    pub detail: String,
}

impl Note {
    pub fn line(&self) -> String {
        format!("{}: {}", self.action, self.detail)
    }
}

/// The player a request is for, as the console lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub name: String,
    pub endpoint: String,
    pub identifiers: Vec<String>,
    /// SixM: their uploads can come from another address than their game does (docs/sixm/proxies.md).
    pub any_address: bool,
}

impl Who {
    fn sixm(&self) -> String {
        self.identifiers.iter().find(|i| i.starts_with("sixm:")).cloned().unwrap_or_else(|| "sixm:?".into())
    }
    /// The address uploads have to come from.
    fn ip(&self) -> Option<IpAddr> {
        if self.any_address {
            return None;
        }
        self.endpoint.parse::<SocketAddr>().ok().map(|a| a.ip())
    }
}

#[derive(Clone, Debug)]
struct Waiting {
    id: u8,
    who: Who,
    by: String,
    reason: String,
}

/// Screenshot requests in flight and crash report offers.
#[derive(Debug)]
pub struct Captures {
    /// The server's folder: [`SCREENSHOT_DIR`] and [`CLIENT_CRASH_DIR`] are inside it.
    pub base: PathBuf,
    pub limits: Limits,
    waiting: BTreeMap<String, Waiting>,
    crash_tickets: BTreeMap<String, (u8, Who)>,
    /// Players whose crash offer this session was answered.
    offered: BTreeSet<u8>,
    last_request: BTreeMap<u8, Instant>,
    /// Players online at the last [`Captures::sync_players`].
    seen: BTreeSet<u8>,
}

impl Default for Captures {
    fn default() -> Self {
        Self::new(".", Limits::default())
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect::<String>().trim().to_string()
}

impl Captures {
    pub fn new(base: impl Into<PathBuf>, limits: Limits) -> Self {
        Self { base: base.into(), limits, waiting: BTreeMap::new(), crash_tickets: BTreeMap::new(), offered: BTreeSet::new(), last_request: BTreeMap::new(), seen: BTreeSet::new() }
    }

    pub fn screenshot_dir(&self) -> PathBuf {
        self.base.join(SCREENSHOT_DIR)
    }

    pub fn crash_dir(&self) -> PathBuf {
        self.base.join(CLIENT_CRASH_DIR)
    }

    /// Screenshots waiting for a player's game.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Asks player `req.id` for a screenshot. `Err` says why not (and is audited by the caller as failed).
    pub fn request(&mut self, server: &mut Server, uploads: Option<&Uploads>, req: &ShotRequest, who: Option<Who>) -> Note {
        let fail = |detail: String| Note { operator: req.by.clone(), action: "screenshot", ok: false, detail };
        let Some(who) = who else { return fail(format!("#{}: no such player", req.id)) };
        let Some(uploads) = uploads else {
            return fail(format!("#{} {:?}: screenshots need the asset server (assets = true in server.toml)", req.id, who.name));
        };
        let now = Instant::now();
        if self.last_request.get(&req.id).is_some_and(|t| now.duration_since(*t) < SCREENSHOT_SPACING) {
            return fail(format!("#{} {:?}: one screenshot every {} s per player", req.id, who.name, SCREENSHOT_SPACING.as_secs()));
        }
        let max = self.limits.max_kib.saturating_mul(1024);
        let ticket = Ticket {
            kind: "screenshot".into(),
            player: req.id,
            from: who.ip(),
            max_bytes: max,
            content_types: vec!["image/jpeg".into()],
            expires: now + SCREENSHOT_WAIT,
        };
        let token = match uploads.issue(ticket) {
            Ok(t) => t,
            Err(e) => return fail(format!("#{} {:?}: {e}", req.id, who.name)),
        };
        let reason = one_line(&req.reason);
        let payload = pack(&[Arg::Str(token.clone().into_bytes()), Arg::Str(reason.clone().into_bytes()), Arg::Int(max as i64)]);
        if let Err(e) = server.trigger_client_event(EventTarget::Player(req.id), SCREENSHOT_EVENT, &payload) {
            uploads.revoke(&token);
            return fail(format!("#{} {:?}: couldn't ask the game: {e}", req.id, who.name));
        }
        self.last_request.insert(req.id, now);
        let detail = format!("asked #{} {:?} ({}){}", req.id, who.name, who.sixm(), if reason.is_empty() { String::new() } else { format!(": {reason}") });
        self.waiting.insert(token, Waiting { id: req.id, who, by: req.by.clone(), reason });
        Note { operator: req.by.clone(), action: "screenshot", ok: true, detail }
    }

    /// A runtime-owned event from a player (names starting `__sixm_internal:`). Unknown ones are ignored.
    pub fn internal_event(&mut self, server: &mut Server, uploads: Option<&Uploads>, e: &ScriptEventIn, who: Option<Who>, out: &mut Vec<Note>) {
        let Ok(args) = unpack(&e.payload) else { return };
        let text = |i: usize| match args.get(i) {
            Some(Arg::Str(b)) => String::from_utf8_lossy(b).into_owned(),
            _ => String::new(),
        };
        match e.name.as_str() {
            SCREENSHOT_FAILED_EVENT => {
                let token = text(0);
                // Only the player asked can say it can't.
                if !self.waiting.get(&token).is_some_and(|w| w.id == e.source) {
                    return;
                }
                let w = self.waiting.remove(&token).expect("checked");
                if let Some(u) = uploads {
                    u.revoke(&token);
                }
                out.push(Note { operator: w.by, action: "screenshot", ok: false, detail: format!("#{} {:?} couldn't take it: {}", w.id, w.who.name, one_line(&sixm_crash::redact_strict(&text(1)))) });
            }
            CRASH_OFFER_EVENT => {
                let (Some(who), Some(uploads)) = (who, uploads) else { return };
                if !self.offered.insert(e.source) {
                    return;
                }
                let n = match args.first() {
                    Some(Arg::Int(n)) if *n > 0 => (*n as usize).min(MAX_REPORTS_PER_OFFER),
                    _ => return,
                };
                let mut tokens = vec![Arg::Int(MAX_CRASH_REPORT as i64)];
                for _ in 0..n {
                    let ticket = Ticket {
                        kind: "crash".into(),
                        player: e.source,
                        from: who.ip(),
                        max_bytes: MAX_CRASH_REPORT,
                        content_types: vec!["text/plain".into()],
                        expires: Instant::now() + CRASH_WAIT,
                    };
                    if let Ok(t) = uploads.issue(ticket) {
                        self.crash_tickets.insert(t.clone(), (e.source, who.clone()));
                        tokens.push(Arg::Str(t.into_bytes()));
                    }
                }
                if tokens.len() > 1 {
                    let _ = server.trigger_client_event(EventTarget::Player(e.source), CRASH_TICKETS_EVENT, &pack(&tokens));
                    out.push(Note { operator: format!("player:{}", who.name), action: "crash report", ok: true, detail: format!("#{} {:?} ({}) offers {n}", e.source, who.name, who.sixm()) });
                }
            }
            _ => {}
        }
    }

    /// Players online now: requests and tickets of anyone else end.
    pub fn sync_players(&mut self, online: &BTreeSet<u8>, uploads: Option<&Uploads>, out: &mut Vec<Note>) {
        let gone: Vec<String> = self.waiting.iter().filter(|(_, w)| !online.contains(&w.id)).map(|(t, _)| t.clone()).collect();
        for t in gone {
            let w = self.waiting.remove(&t).expect("listed");
            out.push(Note { operator: w.by, action: "screenshot", ok: false, detail: format!("#{} {:?} left before sending it", w.id, w.who.name) });
        }
        self.crash_tickets.retain(|_, (id, _)| online.contains(id));
        self.offered.retain(|id| online.contains(id));
        self.last_request.retain(|id, _| online.contains(id));
        // Tickets of players who left can't be used by whoever gets their address or ID next.
        if let Some(u) = uploads {
            for id in self.seen.difference(online) {
                u.revoke_player(*id);
            }
        }
        self.seen.clone_from(online);
    }

    /// What arrived, timed out or was refused since the last call. Stores what arrived.
    pub fn poll(&mut self, uploads: Option<&Uploads>) -> Vec<Note> {
        let mut out = Vec::new();
        let Some(u) = uploads else { return out };
        for r in u.take() {
            if let Some(w) = self.waiting.remove(&r.token) {
                out.push(self.store_screenshot(&w, &r.body));
            } else if let Some((id, who)) = self.crash_tickets.remove(&r.token) {
                out.push(self.store_crash(id, &who, &r.body));
            }
        }
        for (token, _, why) in u.take_refused() {
            if let Some(w) = self.waiting.remove(&token) {
                out.push(Note { operator: w.by, action: "screenshot", ok: false, detail: format!("#{} {:?}: the upload was refused: {why}", w.id, w.who.name) });
            } else if let Some((id, who)) = self.crash_tickets.remove(&token) {
                out.push(Note { operator: format!("player:{}", who.name), action: "crash report", ok: false, detail: format!("#{id} {:?}: refused: {why}", who.name) });
            }
        }
        for (token, _) in u.take_expired(Instant::now()) {
            if let Some(w) = self.waiting.remove(&token) {
                out.push(Note { operator: w.by, action: "screenshot", ok: false, detail: format!("#{} {:?} sent nothing within {} s", w.id, w.who.name, SCREENSHOT_WAIT.as_secs()) });
            }
            self.crash_tickets.remove(&token);
        }
        // Anything the asset server no longer holds (revoked) is over too.
        self.waiting.retain(|t, _| u.waiting(t));
        self.crash_tickets.retain(|t, _| u.waiting(t));
        out
    }

    fn store_screenshot(&self, w: &Waiting, body: &[u8]) -> Note {
        let fail = |detail: String| Note { operator: w.by.clone(), action: "screenshot", ok: false, detail };
        let jpeg = body.len() > 4 && body.starts_with(&[0xFF, 0xD8, 0xFF]) && body.ends_with(&[0xFF, 0xD9]);
        if !jpeg {
            return fail(format!("#{} {:?} sent something that isn't a JPEG ({} bytes); not kept", w.id, w.who.name, body.len()));
        }
        let dir = self.screenshot_dir();
        let at = unix_now();
        let stem = unique(&dir, &format!("{at}-{}", w.id), "jpg");
        let meta = format!(
            "player: {}\nid: {}\nidentifier: {}\nby: {}\nreason: {}\nat: {at}\nbytes: {}\n",
            one_line(&w.who.name),
            w.id,
            w.who.sixm(),
            one_line(&w.by),
            w.reason,
            body.len()
        );
        let written = std::fs::create_dir_all(&dir)
            .and_then(|_| write_new(&dir.join(format!("{stem}.txt")), meta.as_bytes()))
            .and_then(|_| write_new(&dir.join(format!("{stem}.jpg")), body));
        if let Err(e) = written {
            return fail(format!("#{} {:?}: couldn't keep it in {SCREENSHOT_DIR}/: {e}", w.id, w.who.name));
        }
        let removed = prune_screenshots(&dir, &self.limits, at);
        let removed = if removed > 0 { format!("; {removed} older removed") } else { String::new() };
        Note {
            operator: w.by.clone(),
            action: "screenshot",
            ok: true,
            detail: format!("#{} {:?}: {stem}.jpg ({} KiB) kept in {SCREENSHOT_DIR}/{removed}", w.id, w.who.name, body.len().div_ceil(1024)),
        }
    }

    fn store_crash(&self, id: u8, who: &Who, body: &[u8]) -> Note {
        let op = format!("player:{}", who.name);
        let Ok(text) = std::str::from_utf8(body) else {
            return Note { operator: op, action: "crash report", ok: false, detail: format!("#{id} {:?}: not text; not kept", who.name) };
        };
        let dir = self.crash_dir();
        let at = unix_now();
        let stem = unique(&dir, &format!("{at}-{id}"), "txt");
        let mut report = format!(
            "SixM client crash report from player {:?} ({}) received {at} (Unix)\n\n{}",
            one_line(&who.name),
            who.sixm(),
            sixm_crash::redact_strict(text)
        );
        sixm_crash::cut(&mut report, MAX_CRASH_REPORT + 1024);
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| write_new(&dir.join(format!("{stem}.txt")), report.as_bytes())) {
            return Note { operator: op, action: "crash report", ok: false, detail: format!("#{id} {:?}: couldn't keep it: {e}", who.name) };
        }
        prune_by_count(&dir, "txt", self.limits.crash_keep);
        Note { operator: op, action: "crash report", ok: true, detail: format!("#{id} {:?}: {stem}.txt kept in {CLIENT_CRASH_DIR}/", who.name) }
    }
}

/// `<stem>` not yet taken in `dir` (with `-2`, `-3`... added).
fn unique(dir: &Path, stem: &str, ext: &str) -> String {
    let mut s = stem.to_string();
    let mut n = 1;
    while dir.join(format!("{s}.{ext}")).exists() || dir.join(format!("{s}.txt")).exists() {
        n += 1;
        s = format!("{stem}-{n}");
    }
    s
}

fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// A kept screenshot, as the dashboard lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShotInfo {
    /// `<at>-<id>.jpg`
    pub file: String,
    pub at: u64,
    pub player: String,
    pub identifier: String,
    pub by: String,
    pub reason: String,
    pub bytes: u64,
}

fn stem_ok(name: &str, ext: &str) -> Option<String> {
    let stem = name.strip_suffix(ext)?.strip_suffix('.')?;
    (!stem.is_empty() && stem.len() <= 40 && stem.bytes().all(|c| c.is_ascii_digit() || c == b'-')).then(|| stem.to_string())
}

/// Kept screenshots, newest first.
pub fn list_screenshots(dir: &Path) -> Vec<ShotInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<ShotInfo> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let stem = stem_ok(&name, "jpg")?;
            let meta = std::fs::read_to_string(dir.join(format!("{stem}.txt"))).unwrap_or_default();
            let field = |k: &str| meta.lines().find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix(": "))).unwrap_or("").to_string();
            let bytes = e.metadata().map(|m| m.len()).unwrap_or(0);
            let at = field("at").parse().unwrap_or_else(|_| stem.split('-').next().and_then(|s| s.parse().ok()).unwrap_or(0));
            Some(ShotInfo { file: name, at, player: field("player"), identifier: field("identifier"), by: field("by"), reason: field("reason"), bytes })
        })
        .collect();
    v.sort_by(|a, b| b.at.cmp(&a.at).then(b.file.cmp(&a.file)));
    v
}

/// The JPEG `file` in `dir`, if `file` is one of ours.
pub fn read_screenshot(dir: &Path, file: &str) -> Option<Vec<u8>> {
    stem_ok(file, "jpg")?;
    std::fs::read(dir.join(file)).ok()
}

/// Kept client crash reports, newest first: (file, size).
pub fn list_client_crashes(dir: &Path) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<(String, u64)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            stem_ok(&name, "txt")?;
            Some((name, e.metadata().map(|m| m.len()).unwrap_or(0)))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v
}

/// The report `file` in `dir`, if `file` is one of ours.
pub fn read_client_crash(dir: &Path, file: &str) -> Option<String> {
    stem_ok(file, "txt")?;
    std::fs::read_to_string(dir.join(file)).ok()
}

/// Deletes screenshots (and their `.txt`) older than `days`, beyond `keep`, or past `total_mib` altogether,
/// oldest first. Returns how many went.
pub fn prune_screenshots(dir: &Path, l: &Limits, now: u64) -> usize {
    let shots = list_screenshots(dir); // newest first
    let mut total = 0u64;
    let mut removed = 0;
    for (i, s) in shots.iter().enumerate() {
        total += s.bytes;
        let old = l.days > 0 && now.saturating_sub(s.at) > u64::from(l.days) * 86_400;
        let over = i >= l.keep || total > l.total_mib.saturating_mul(1 << 20);
        if old || over {
            let stem = s.file.trim_end_matches(".jpg");
            let _ = std::fs::remove_file(dir.join(&s.file));
            let _ = std::fs::remove_file(dir.join(format!("{stem}.txt")));
            removed += 1;
        }
    }
    removed
}

fn prune_by_count(dir: &Path, ext: &str, keep: usize) {
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .map(|r| r.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| stem_ok(n, ext).is_some()).collect())
        .unwrap_or_default();
    files.sort();
    let extra = files.len().saturating_sub(keep);
    for f in files.into_iter().take(extra) {
        let _ = std::fs::remove_file(dir.join(f));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sixm-captures-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn shot(dir: &Path, at: u64, id: u8, bytes: usize) {
        std::fs::write(dir.join(format!("{at}-{id}.jpg")), vec![0u8; bytes]).unwrap();
        std::fs::write(dir.join(format!("{at}-{id}.txt")), format!("player: P{id}\nat: {at}\nreason: r\n")).unwrap();
    }

    #[test]
    fn retention_by_count_age_and_total_size() {
        let d = temp("retention");
        let now = 100 * 86_400;
        for i in 0..6u8 {
            shot(&d, now - u64::from(i) * 3600, i, 1000);
        }
        shot(&d, now - 40 * 86_400, 9, 10); // older than 30 days
        let l = Limits { keep: 4, days: 30, max_kib: 2048, total_mib: 512, crash_keep: 10 };
        assert_eq!(prune_screenshots(&d, &l, now), 3);
        let left: Vec<String> = list_screenshots(&d).into_iter().map(|s| s.file).collect();
        assert_eq!(left, ["8640000-0.jpg", "8636400-1.jpg", "8632800-2.jpg", "8629200-3.jpg"]);
        assert!(!d.join("8625600-4.txt").exists(), "sidecars go with their pictures");
        // Total size: 1 MiB at most keeps the newest that fit.
        for i in 0..3u8 {
            shot(&d, now + 10 + u64::from(i), 20 + i, 600 * 1024);
        }
        let l = Limits { keep: 100, total_mib: 1, ..l };
        prune_screenshots(&d, &l, now + 20);
        assert_eq!(list_screenshots(&d).len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_our_file_names_are_read() {
        let d = temp("names");
        shot(&d, 5, 1, 4);
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        assert!(read_screenshot(&d, "5-1.jpg").is_some());
        for bad in ["../5-1.jpg", "5-1.txt", "a.jpg", "/etc/passwd", "5-1.jpg/..", ""] {
            assert!(read_screenshot(&d, bad).is_none(), "{bad}");
        }
        assert!(read_client_crash(&d, "notes.txt").is_none());
        assert_eq!(list_screenshots(&d)[0].player, "P1");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
