//! Previous sessions: each LAUNCH gets a folder in `%APPDATA%\ReVIved\sessions\<yyyyMMdd-HHmmss>\` with
//! `session.toml` (what was launched) and the client log(s) the DLL writes there (`REVIVED_LOG`):
//! `client.log`, and `client-2.log` for split screen's second game. The stats come from those logs, so they
//! work with any ReVIved build: every 5 s the client logs a summary line (`..., rtt 2.1 ms`), a `dedicated:`
//! line with its sync counters, and a `budget:` line; joins and leaves are logged as they happen.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What was launched (written at LAUNCH, `ended` filled in when larp is seen closing).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Meta {
    /// Seconds since 1970 (UTC).
    pub started: i64,
    pub ended: Option<i64>,
    pub host: String,
    pub port: u16,
    /// Player names this PC played as (two for split screen).
    pub names: Vec<String>,
    /// "join", "split", "plain".
    pub mode: String,
    pub console: String,
    pub launcher: String,
}

pub fn root() -> PathBuf {
    crate::config::dir().join("sessions")
}

/// Makes a new session folder with its `session.toml`.
pub fn create(meta: &Meta, stamp: &str) -> std::io::Result<PathBuf> {
    let base = root();
    std::fs::create_dir_all(&base)?;
    let dir = crate::saves::free_dir(&base, stamp);
    std::fs::create_dir_all(&dir)?;
    write_meta(&dir, meta)?;
    Ok(dir)
}

pub fn write_meta(dir: &Path, meta: &Meta) -> std::io::Result<()> {
    let text = toml::to_string(meta).map_err(std::io::Error::other)?;
    std::fs::write(dir.join("session.toml"), text)
}

pub fn read_meta(dir: &Path) -> Option<Meta> {
    toml::from_str(&std::fs::read_to_string(dir.join("session.toml")).ok()?).ok()
}

/// The log of game `n` (1 or 2) in a session folder.
pub fn log_path(dir: &Path, n: u8) -> PathBuf {
    dir.join(if n <= 1 { "client.log".to_string() } else { format!("client-{n}.log") })
}

pub fn status_path(dir: &Path, n: u8) -> PathBuf {
    dir.join(if n <= 1 { "status.json".to_string() } else { format!("status-{n}.json") })
}

/// One thing that went out of sync, with how often.
#[derive(Clone, Debug, PartialEq)]
pub struct Count {
    pub what: &'static str,
    /// What it means, for the page.
    pub means: &'static str,
    pub n: u64,
    /// Out of how many, when that matters (slow ticks out of all ticks).
    pub of: Option<u64>,
}

/// What one game's log says about its session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub version: Option<String>,
    pub server: Option<String>,
    pub name: Option<String>,
    pub player_id: Option<u8>,
    /// Seconds from the DLL loading to its last line.
    pub seconds: f64,
    /// When it first joined (seconds since load).
    pub joined_at: Option<f64>,
    pub refused: Option<String>,
    /// Total time connected, excluding time spent offline after a disconnect.
    pub connected_seconds: f64,
    /// The last client-reported disconnect, including the older generic message.
    pub disconnect: Option<String>,
    /// None when the log contains no joined world-state sample.
    pub world_observed: Option<bool>,
    /// A connected client can still be missing dedicated player bodies.
    pub bodies_disabled: Option<String>,
    pub ping_min: Option<f64>,
    pub ping_max: Option<f64>,
    pub ping_avg: Option<f64>,
    pub ping_samples: u32,
    /// Most players in the session at once, this one included.
    pub players_max: usize,
    /// Everyone else seen in the session.
    pub others: BTreeSet<String>,
    pub sync: Vec<Count>,
    pub errors: Vec<String>,
    pub error_count: u32,
}

impl Stats {
    pub fn joined_seconds(&self) -> Option<f64> {
        self.joined_at.map(|_| self.connected_seconds)
    }

    pub fn sync_total(&self) -> u64 {
        self.sync.iter().map(|c| c.n).sum()
    }
}

/// `[  123.456] message` -> (123.456, "message").
fn split_line(line: &str) -> Option<(f64, &str)> {
    let rest = line.strip_prefix('[')?;
    let (t, msg) = rest.split_once(']')?;
    Some((t.trim().parse().ok()?, msg.strip_prefix(' ').unwrap_or(msg)))
}

/// The number after `key` (`key=12`, `key 12`), up to the next non-number.
fn number_after(s: &str, key: &str) -> Option<f64> {
    let i = s.find(key)? + key.len();
    let tail = s[i..].trim_start_matches(['=', ' ']);
    let end = tail.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(tail.len());
    tail[..end].parse().ok()
}

/// The quoted names in `already in: [(1, "riley"), (3, "x")]`.
fn quoted(s: &str) -> Vec<String> {
    s.split('"').skip(1).step_by(2).map(str::to_string).collect()
}

pub fn parse_log(text: &str) -> Stats {
    let mut st = Stats::default();
    let mut connected_since = None;
    let mut others: BTreeSet<String> = BTreeSet::new();
    let (mut ping_sum, mut seen) = (0.0, BTreeSet::new());
    // Counters the client keeps for the whole session (take the largest) and per-5-s ones (add up).
    let (mut car_warps, mut amb_warps, mut weapons_unknown, mut hits_ignored) = (0u64, 0u64, 0u64, 0u64);
    let mut ticks = 0u64;
    let (mut heading_snaps, mut over_budget, mut stalls, mut shots_dropped, mut hits_dropped) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let add_error = |st: &mut Stats, msg: &str| {
        st.error_count += 1;
        let short: String = msg.chars().take(160).collect();
        if st.errors.len() < 12 && !st.errors.contains(&short) {
            st.errors.push(short);
        }
    };
    for line in text.lines() {
        let Some((t, msg)) = split_line(line) else { continue };
        st.seconds = st.seconds.max(t);
        if let Some(v) = msg.strip_prefix("SixM ").or_else(|| msg.strip_prefix("ReVIved ")) { // SixM: name
            st.version = v.split_whitespace().next().map(str::to_string);
        } else if let Some(v) = msg.strip_prefix("net: connecting to ") {
            // `25.1.2.3:7777 as "Morgan"`
            st.server = v.split_whitespace().next().map(str::to_string);
            st.name = quoted(v).into_iter().next();
        } else if let Some(v) = msg.strip_prefix("joined as #") {
            if let Some((id, rest)) = v.split_once(';') {
                // The join itself: `joined as #2; already in: [...]`.
                st.player_id = id.trim().parse().ok();
                st.joined_at.get_or_insert(t);
                connected_since.get_or_insert(t);
                others = quoted(rest).into_iter().collect();
                st.others.extend(others.iter().cloned());
            } else {
                if let Some((_, rest)) = v.split_once(", in world ") {
                    match rest.split(',').next() {
                        Some("true") => st.world_observed = Some(true),
                        Some("false") => { st.world_observed.get_or_insert(false); }
                        _ => {}
                    }
                }
                // The 5-second summary: `joined as #2, in world true, ..., rtt 2.1 ms`.
                if let Some(r) = number_after(v, "rtt ").filter(|_| seen.insert(t.to_bits())) {
                    st.ping_samples += 1;
                    ping_sum += r;
                    st.ping_min = Some(st.ping_min.map_or(r, |m: f64| m.min(r)));
                    st.ping_max = Some(st.ping_max.map_or(r, |m: f64| m.max(r)));
                }
                if let Some(n) = number_after(v, "local shots dropped ") {
                    shots_dropped = shots_dropped.max(n as u64);
                }
                if let Some(h) = v.find("hits sent ") {
                    if let Some(n) = number_after(&v[h..], ") dropped ") {
                        hits_dropped = hits_dropped.max(n as u64);
                    }
                }
            }
        } else if msg.starts_with('#') && (msg.ends_with(" joined") || msg.ends_with(" left")) {
            if let Some(name) = quoted(msg).into_iter().next() {
                if msg.ends_with(" joined") {
                    st.others.insert(name.clone());
                    others.insert(name);
                } else {
                    others.remove(&name);
                }
            }
        } else if let Some(v) = msg.strip_prefix("refused by the server: ") {
            st.refused = Some(v.to_string());
            add_error(&mut st, msg);
        } else if let Some(reason) = msg.strip_prefix("session closed: ")
            .or_else(|| msg.starts_with("server closed the session").then_some(msg))
        {
            if let Some(start) = connected_since.take() {
                st.connected_seconds += (t - start).max(0.0);
            }
            st.disconnect = Some(reason.chars().filter(|c| !c.is_control()).take(160).collect());
            add_error(&mut st, msg);
        } else if let Some(reason) = msg.strip_prefix("dedicated disabled: ") {
            // The bytes that were found instead are for whoever reads the log.
            let reason = reason.split(" (found ").next().unwrap_or(reason);
            st.bodies_disabled = Some(reason.chars().filter(|c| !c.is_control()).take(160).collect());
            add_error(&mut st, msg);
        } else if msg.starts_with("dedicated: ") {
            let n = |k: &str| number_after(msg, k).unwrap_or(0.0) as u64;
            car_warps = car_warps.max(n(" car_warps="));
            amb_warps = amb_warps.max(n(" amb_warps="));
            weapons_unknown = weapons_unknown.max(n(" weapons_unknown="));
            hits_ignored = hits_ignored.max(n(" hits_ignored="));
            heading_snaps += n(" heading_snaps=");
            if msg.contains(" STALL[") {
                stalls += 1;
                add_error(&mut st, "the game's main thread stopped for 5 s or more (STALL)");
            }
        } else if msg.starts_with("budget: ") {
            // `budget: 301 ticks, avg 54.3 us, max 710.8 us, 5 over 300 us`
            ticks += msg["budget: ".len()..].split_whitespace().next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            if let Some(i) = msg.rfind(" us, ") {
                let tail = &msg[i + 5..];
                if let Some(n) = tail.split_whitespace().next().and_then(|x| x.parse::<u64>().ok()) {
                    if tail.contains(" over ") {
                        over_budget += n;
                    }
                }
            }
        } else {
            let l = msg.to_ascii_lowercase();
            if l.starts_with("off:") || l.contains("can't") || l.contains("failed") || l.contains("error") || l.contains("panic") {
                add_error(&mut st, msg);
            }
        }
        st.players_max = st.players_max.max(if st.joined_at.is_some() { others.len() + 1 } else { 0 });
    }
    if let Some(start) = connected_since {
        st.connected_seconds += (st.seconds - start).max(0.0);
    }
    if st.ping_samples > 0 {
        st.ping_avg = Some(ping_sum / f64::from(st.ping_samples));
    }
    st.sync = vec![
        Count { what: "Car corrections", means: "another player's car was too far from where it should be and was put back", n: car_warps, of: None },
        Count { what: "Traffic corrections", means: "shared traffic or people were put back in place (ambient sync)", n: amb_warps, of: None },
        Count { what: "Turn snaps", means: "another player's heading jumped instead of turning smoothly", n: heading_snaps, of: None },
        Count { what: "Unknown weapons", means: "a weapon another player held isn't known to this build", n: weapons_unknown, of: None },
        Count { what: "Shots dropped", means: "your shots that weren't sent (too many at once)", n: shots_dropped, of: None },
        Count { what: "Hits dropped or ignored", means: "hits that didn't count on one side", n: hits_dropped + hits_ignored, of: None },
        Count { what: "Slow ticks", means: "The mod's 60 Hz update took longer than 0.3 ms (a hitch, not always visible)", n: over_budget, of: Some(ticks) }, // SixM: name
        Count { what: "Game stalls", means: "5-second spans where the game's main thread didn't run", n: stalls, of: None },
    ];
    st
}

/// A session on the page: its folder (if it has one), what was launched, one Stats per game.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub dir: Option<PathBuf>,
    pub meta: Meta,
    pub games: Vec<Stats>,
    /// Shown instead of a folder name: "Older log" for Larp\mods\revived-lan-client.log.
    pub note: Option<String>,
}

impl Session {
    /// When it started, seconds since 1970.
    pub fn started(&self) -> i64 {
        self.meta.started
    }

    /// How long it lasted: from `session.toml`'s times, else the longest log.
    pub fn seconds(&self) -> f64 {
        let logs = self.games.iter().map(|g| g.seconds).fold(0.0, f64::max);
        match self.meta.ended {
            Some(e) if e > self.meta.started => ((e - self.meta.started) as f64).max(logs),
            _ => logs,
        }
    }
}

/// Every session folder, newest first.
pub fn list() -> Vec<Session> {
    let mut v: Vec<Session> = std::fs::read_dir(root())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| load(&e.path()))
        .collect();
    v.sort_by_key(|s| std::cmp::Reverse(s.meta.started));
    v
}

pub fn load(dir: &Path) -> Option<Session> {
    let meta = read_meta(dir)?;
    let games = (1..=2u8)
        .filter_map(|n| std::fs::read(log_path(dir, n)).ok())
        .map(|b| parse_log(&String::from_utf8_lossy(&b)))
        .collect();
    Some(Session { dir: Some(dir.to_path_buf()), meta, games, note: None })
}

/// The log the old Join-Larp.ps1 kit wrote (`Larp\mods\revived-lan-client.log`), if there is one.
pub fn older(larp_root: &Path) -> Option<Session> {
    let p = [crate::brand::CLIENT_LOG, crate::brand::OLD_CLIENT_LOG].iter().map(|n| larp_root.join("mods").join(n)).find(|p| p.is_file())?; // SixM: name
    let bytes = std::fs::read(&p).ok()?;
    let stats = parse_log(&String::from_utf8_lossy(&bytes));
    let modified = std::fs::metadata(&p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    let meta = Meta {
        started: modified - stats.seconds as i64,
        ended: Some(modified),
        host: stats.server.clone().unwrap_or_default(),
        names: stats.name.clone().into_iter().collect(),
        mode: "join".into(),
        ..Default::default()
    };
    Some(Session { dir: None, meta, games: vec![stats], note: Some("Before the launcher (Join-Larp)".into()) })
}

/// Deletes a session folder (only one directly in the sessions folder).
pub fn delete(dir: &Path) -> std::io::Result<()> {
    let base = root();
    if dir.parent() != Some(base.as_path()) || !dir.join("session.toml").is_file() {
        return Err(std::io::Error::other("not a session folder"));
    }
    std::fs::remove_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = r#"[    0.014] ReVIved 0.0.46 loaded from C:\Larp\mods\revived-0.0.46-lan.dll
[    1.528] net: connecting to 25.1.2.3:7777 as "Morgan"
[    1.544] joined as #2; already in: [(1, "riley")]
[    1.544] chat #0: ReVIved two-PC test
[    6.527] joined as #2, in world false, sent 0, snapshots 100, rtt 2.1 ms
[    6.527] dedicated: home=0 calls=0 car_err_max=0.00m heading_snaps=2 car_warps=0 weapons_unknown=0 blips: on=true lost=0
[    6.527] budget: 301 ticks, avg 3.9 us, max 10.2 us, 0 over 300 us (held)
[    9.000] #3 "Third" joined
[   11.528] joined as #2, in world true, sent 10, snapshots 200, rtt 5.9 ms, local shots dropped 3, hits sent 4 taken 1 (damage 20) dropped 2
[   11.528] dedicated: home=1 calls=9 car_err_max=1.20m heading_snaps=1 car_warps=16 weapons_unknown=1 hits_ignored=1 STALL[1] tables
[   11.528] budget: 296 ticks, avg 29.3 us, max 4366.2 us, 2 over 300 us (held)
[   14.000] #3 "Third" left
[   16.545] joined as #2, in world true, sent 20, snapshots 300, rtt 1.0 ms
[   16.546] game-thread hook: not installed: can't find it
[   20.000] server closed the session or went silent
"#;

    #[test]
    fn reads_a_session_log() {
        let s = parse_log(LOG);
        assert_eq!(s.version.as_deref(), Some("0.0.46"));
        assert_eq!(s.server.as_deref(), Some("25.1.2.3:7777"));
        assert_eq!(s.name.as_deref(), Some("Morgan"));
        assert_eq!((s.player_id, s.joined_at), (Some(2), Some(1.544)));
        assert_eq!(s.seconds, 20.0);
        assert_eq!(s.ping_samples, 3);
        assert_eq!((s.ping_min, s.ping_max), (Some(1.0), Some(5.9)));
        assert!((s.ping_avg.unwrap() - 3.0).abs() < 1e-9);
        assert_eq!(s.players_max, 3);
        assert_eq!(s.others.iter().cloned().collect::<Vec<_>>(), ["Third", "riley"]);
        let n = |w: &str| s.sync.iter().find(|c| c.what == w).unwrap().n;
        assert_eq!(n("Car corrections"), 16);
        assert_eq!(n("Turn snaps"), 3);
        assert_eq!(n("Unknown weapons"), 1);
        assert_eq!(n("Shots dropped"), 3);
        assert_eq!(n("Hits dropped or ignored"), 3);
        assert_eq!(n("Slow ticks"), 2);
        assert_eq!(s.sync.iter().find(|c| c.what == "Slow ticks").unwrap().of, Some(597));
        assert_eq!(n("Game stalls"), 1);
        assert_eq!(s.disconnect.as_deref(), Some("server closed the session or went silent"));
        assert_eq!(s.world_observed, Some(true));
        assert_eq!(s.error_count, 3, "{:?}", s.errors);
        assert_eq!(s.joined_seconds(), Some(20.0 - 1.544));
    }

    #[test]
    fn client_disconnects_stop_the_session_clock() {
        use revived_net::CloseReason;
        for why in [CloseReason::Shutdown, CloseReason::Silent, CloseReason::Removed, CloseReason::Ended { reason: 9 }] {
            let s = parse_log(&format!("[1] joined as #1; already in: []\n[5] session closed: {why}\n[16] closed as #1"));
            assert_eq!(s.disconnect, Some(why.to_string()));
            assert_eq!(s.joined_seconds(), Some(4.0));
            assert_eq!(s.error_count, 1);
            assert_eq!(s.world_observed, None);
        }
        let s = parse_log("[1] session closed: no network socket");
        assert_eq!(s.disconnect.as_deref(), Some("no network socket"));
        assert_eq!(s.joined_seconds(), None);
    }

    #[test]
    fn distinguishes_network_join_from_world_entry_and_counts_rejoins() {
        let log = "[1] joined as #1; already in: []\n[6] joined as #1, in world false, sent 0, snapshots 100, rtt -";
        let s = parse_log(log);
        assert_eq!(s.world_observed, Some(false));
        assert_eq!(s.joined_seconds(), Some(5.0));
        assert_eq!(s.ping_samples, 0);
        let s = parse_log(&format!("{log}\n[7] session closed: the server shut down\n[10] joined as #2; already in: []\n\
            [15] joined as #2, in world true, sent 2, snapshots 10, rtt -\n[20] joined as #2, in world false, sent 2, snapshots 12, rtt -"));
        assert_eq!(s.joined_seconds(), Some(16.0));
        assert_eq!(s.world_observed, Some(true));
    }

    #[test]
    fn body_validation_failure_is_independent_of_network_and_world_entry() {
        let s = parse_log("[0.043] dedicated disabled: mapped title differs at LOCK_ENTER (found [e9, 01])\n\
            [1] joined as #1; already in: []\n[10] joined as #1, in world true, sent 5, snapshots 40, rtt 2 ms");
        assert_eq!(s.world_observed, Some(true));
        assert_eq!(s.bodies_disabled.as_deref(), Some("mapped title differs at LOCK_ENTER"));
        assert_eq!(s.error_count, 1);
        assert_eq!(s.disconnect, None);
    }

    #[test]
    fn refusal_is_not_a_disconnect() {
        let s = parse_log("[1] refused by the server: Full: try later\n[2] chat #3: session closed: no network socket");
        assert_eq!(s.refused.as_deref(), Some("Full: try later"));
        assert_eq!(s.disconnect, None);
        assert_eq!(s.joined_seconds(), None);
    }

    #[test]
    fn empty_log() {
        let s = parse_log("garbage\n");
        assert_eq!((s.ping_samples, s.players_max, s.error_count), (0, 0, 0));
    }
}

#[cfg(test)]
#[test]
#[ignore]
fn real_log() {
    let p = std::env::var("REAL_LOG").unwrap();
    let s = parse_log(&String::from_utf8_lossy(&std::fs::read(p).unwrap()));
    eprintln!("build {:?}, duration {}, joined {:?}, world observed {:?}, disconnected {}",
        s.version, s.seconds, s.joined_seconds(), s.world_observed, s.disconnect.is_some());
    eprintln!("ping {:?} {:?} {:?} n={} players {} errors {}", s.ping_min, s.ping_avg, s.ping_max, s.ping_samples, s.players_max, s.error_count);
    for c in &s.sync { eprintln!("{} = {}", c.what, c.n); }
}
