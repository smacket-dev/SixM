//! SixM v0.6: scheduled restarts with in-game warnings, like txAdmin's restart schedule.
//!
//! `restart_times` in the server config lists local clock times ("06:00, 18:00"). Before each, every
//! player hears a server chat line at each `restart_warnings` lead time (minutes, txAdmin's 30, 15, 10,
//! 5, 4, 3, 2 and 1 by default). At the time the server says why, sends everyone a Bye (the protocol's
//! shutdown reason, so no protocol change) and exits with [`EXIT_RESTART`], which the supervisor
//! (`sixm-server --supervise`, see [`crate::supervise`]) answers by starting it again at once.
//! The console's `restart_server <minutes> [reason]` plans a one-off restart the same way.
//!
//! This module only decides *when*: the caller passes Unix time and the local UTC offset, so tests
//! need no clock.

/// The exit code of a server that stopped for a planned restart.
pub const EXIT_RESTART: u8 = 3;

/// txAdmin's default warning lead times, in minutes.
pub const DEFAULT_WARNINGS: &[u32] = &[30, 15, 10, 5, 4, 3, 2, 1];

/// The longest lead `restart_server` and `restart_warnings` accept, in minutes (a day).
pub const MAX_MINUTES: u32 = 1440;

/// Parses `restart_times`: comma-separated `HH:MM` local times. Returns minutes after midnight, sorted
/// and without repeats.
pub fn parse_times(s: &str) -> Result<Vec<u16>, String> {
    let mut out = Vec::new();
    for t in s.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let bad = || format!("restart_times: {t:?} is not a time like 06:00");
        let (h, m) = t.split_once(':').ok_or_else(bad)?;
        let (h, m): (u16, u16) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
        if h > 23 || m > 59 || t.len() > 5 {
            return Err(bad());
        }
        out.push(h * 60 + m);
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// Parses `restart_warnings`: comma-separated minutes before a restart, each 1..=1440. Returns them
/// longest first, without repeats. An empty string means no warnings.
pub fn parse_warnings(s: &str) -> Result<Vec<u32>, String> {
    let mut out = Vec::new();
    for t in s.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        match t.parse::<u32>() {
            Ok(m) if (1..=MAX_MINUTES).contains(&m) => out.push(m),
            _ => return Err(format!("restart_warnings: {t:?} is not a number of minutes from 1 to {MAX_MINUTES}")),
        }
    }
    out.sort_unstable_by(|a, b| b.cmp(a));
    out.dedup();
    Ok(out)
}

/// "5 minutes", "1 minute", "45 seconds", "2 minutes 30 seconds".
pub fn describe(secs: u64) -> String {
    let unit = |n: u64, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let (m, s) = (secs / 60, secs % 60);
    match (m, s) {
        (0, s) => unit(s, "second"),
        (m, 0) => unit(m, "minute"),
        (m, s) => format!("{} {}", unit(m, "minute"), unit(s, "second")),
    }
}

/// What the server should do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Tell every player this line.
    Warn(String),
    /// Stop for a restart; the line is what players hear before their Bye.
    Restart(String),
}

/// A restart that is coming.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    /// Unix seconds.
    pub at: u64,
    pub reason: String,
    /// From `restart_times` (rather than `restart_server`).
    pub daily: bool,
    /// The local UTC offset a daily restart was planned with, to plan it again when it changes (DST).
    offset: i64,
    /// Seconds before `at` of the last warning given; later warnings must be shorter.
    warned: Option<u64>,
}

/// The restart schedule.
#[derive(Clone, Debug, Default)]
pub struct Restarts {
    /// Minutes after local midnight.
    times: Vec<u16>,
    /// Lead times in seconds, longest first.
    leads: Vec<u64>,
    next: Option<Planned>,
    /// A cancelled daily restart's time: the next one is planned after it.
    skip_until: u64,
}

const DAY: i64 = 86_400;

impl Restarts {
    /// `times` from [`parse_times`], `warnings` (minutes) from [`parse_warnings`].
    pub fn new(times: Vec<u16>, warnings: &[u32]) -> Self {
        Self { times, leads: warnings.iter().map(|&m| u64::from(m) * 60).collect(), ..Default::default() }
    }

    /// Whether any restart is configured or planned.
    pub fn is_active(&self) -> bool {
        !self.times.is_empty() || self.next.is_some()
    }

    pub fn next(&self) -> Option<&Planned> {
        self.next.as_ref()
    }

    /// The first configured local time strictly after `after` (Unix seconds), for local offset `offset`.
    fn next_daily(&self, after: u64, offset: i64) -> Option<u64> {
        let local = after as i64 + offset;
        let midnight = local - local.rem_euclid(DAY);
        [midnight, midnight + DAY]
            .iter()
            .flat_map(|day| self.times.iter().map(move |&m| day + i64::from(m) * 60 - offset))
            .filter(|&t| t > after as i64)
            .min()
            .map(|t| t as u64)
    }

    /// Plans a restart in `secs` seconds, replacing any planned one, and returns its announcement.
    pub fn schedule_in(&mut self, now: u64, secs: u64, reason: &str) -> String {
        let reason = if reason.trim().is_empty() { "restart requested by an admin".to_string() } else { reason.trim().to_string() };
        self.next = Some(Planned { at: now + secs, reason: reason.clone(), daily: false, offset: 0, warned: Some(secs) });
        if secs == 0 {
            format!("Server restarting now: {reason}")
        } else {
            format!("Server restarting in {}: {reason}", describe(secs))
        }
    }

    /// Cancels the planned restart. A cancelled daily restart is skipped; the one after it stays.
    pub fn cancel(&mut self) -> Option<Planned> {
        let p = self.next.take()?;
        self.skip_until = self.skip_until.max(p.at);
        Some(p)
    }

    /// What to do at `now` (Unix seconds), with the local UTC offset `offset` (seconds). Call it often
    /// (every second or more): a lead time passed between calls gives one warning, not several.
    pub fn poll(&mut self, now: u64, offset: i64) -> Vec<Action> {
        // A daily restart planned under another offset (clocks changed) is planned again.
        if self.next.as_ref().is_some_and(|p| p.daily && p.offset != offset) {
            let warned = self.next.take().and_then(|p| p.warned);
            self.plan_daily(now, offset);
            if let Some(p) = &mut self.next {
                p.warned = warned.filter(|&w| w < p.at.saturating_sub(now)).or(p.warned);
            }
        }
        if self.next.is_none() {
            self.plan_daily(now, offset);
        }
        let Some(p) = &mut self.next else { return Vec::new() };
        if now >= p.at {
            let reason = self.next.take().expect("checked").reason;
            return vec![Action::Restart(format!("Server restarting now: {reason}"))];
        }
        let left = p.at - now;
        // The shortest lead already reached and not yet given.
        let due = self.leads.iter().copied().filter(|&l| l >= left && p.warned.is_none_or(|w| l < w)).min();
        match due {
            Some(l) => {
                // Said once for the shortest lead reached; longer ones passed with it are skipped.
                p.warned = Some(l.min(left));
                // On time (within a second or two of the lead) say the lead itself; late (the server was busy,
                // or the restart was planned inside it) say what is really left.
                let said = if l - left <= 2 { l } else { left };
                vec![Action::Warn(format!("Server restarting in {}: {}", describe(said), p.reason))]
            }
            None => Vec::new(),
        }
    }

    fn plan_daily(&mut self, now: u64, offset: i64) {
        if let Some(at) = self.next_daily(now.max(self.skip_until), offset) {
            // Leads longer than what is left were missed (the server started inside them): no catch-up burst
            // of old warnings, only the shortest one reached, from `poll`.
            self.next = Some(Planned { at, reason: "scheduled restart".into(), daily: true, offset, warned: None });
        }
    }
}

/// The local time's offset from UTC in seconds at `unix` (positive east of Greenwich), or 0 when the
/// system can't say. Asked again on every call, so daylight saving changes are followed.
pub fn local_offset(unix: u64) -> i64 {
    sys::local_offset(unix)
}

/// Days from 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's `days_from_civil`).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

    fn secs(t: &SYSTEMTIME) -> i64 {
        super::days_from_civil(i64::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay)) * 86_400
            + i64::from(t.wHour) * 3600
            + i64::from(t.wMinute) * 60
            + i64::from(t.wSecond)
    }

    pub fn local_offset(_unix: u64) -> i64 {
        // SAFETY: both functions only write the SYSTEMTIME passed to them, which is a valid, writable,
        // properly aligned local of the documented type; they have no other preconditions.
        let (mut local, mut utc): (SYSTEMTIME, SYSTEMTIME) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        unsafe {
            GetSystemTime(&mut utc);
            GetLocalTime(&mut local);
        }
        // The two reads are microseconds apart: round to the minute (offsets are whole minutes).
        let d = secs(&local) - secs(&utc);
        (d as f64 / 60.0).round() as i64 * 60
    }
}

#[cfg(unix)]
mod sys {
    pub fn local_offset(unix: u64) -> i64 {
        let Ok(t) = libc::time_t::try_from(unix) else { return 0 };
        // SAFETY: `localtime_r` reads the time_t behind a valid pointer and writes only the `tm` behind
        // the other, a writable local; it is the thread-safe form (no shared static buffer). A null
        // return means failure and leaves nothing to read.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
        if ok {
            i64::from(tm.tm_gmtoff)
        } else {
            0
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod sys {
    pub fn local_offset(_unix: u64) -> i64 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-14 00:00:00 UTC.
    const MIDNIGHT: u64 = 1_797_206_400;

    #[test]
    fn civil_days_match_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2026, 12, 14) * 86_400, MIDNIGHT as i64);
    }

    #[test]
    fn parses_times_and_warnings() {
        assert_eq!(parse_times("18:00, 06:00,06:00").unwrap(), vec![360, 1080]);
        assert_eq!(parse_times("").unwrap(), Vec::<u16>::new());
        for bad in ["6", "24:00", "12:60", "ab:00", "06:00:00", "-1:00"] {
            assert!(parse_times(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_warnings("1, 30,5,5").unwrap(), vec![30, 5, 1]);
        assert_eq!(parse_warnings("").unwrap(), Vec::<u32>::new());
        for bad in ["0", "1441", "x", "-5"] {
            assert!(parse_warnings(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn describes_durations() {
        assert_eq!(describe(60), "1 minute");
        assert_eq!(describe(1800), "30 minutes");
        assert_eq!(describe(45), "45 seconds");
        assert_eq!(describe(1), "1 second");
        assert_eq!(describe(150), "2 minutes 30 seconds");
    }

    /// Polls every second from `from` to `to` and keeps what happened, with the second it happened.
    fn run(r: &mut Restarts, from: u64, to: u64, offset: i64) -> Vec<(u64, Action)> {
        (from..=to).flat_map(|t| r.poll(t, offset).into_iter().map(move |a| (t, a))).collect()
    }

    #[test]
    fn warns_at_each_lead_then_restarts_at_the_local_time() {
        // 06:00 in UTC-5 is 11:00 UTC.
        let mut r = Restarts::new(parse_times("06:00").unwrap(), DEFAULT_WARNINGS);
        let at = MIDNIGHT + 11 * 3600;
        let got = run(&mut r, at - 3600, at, -5 * 3600);
        let warned: Vec<u64> = got.iter().filter(|(_, a)| matches!(a, Action::Warn(_))).map(|(t, _)| at - t).collect();
        assert_eq!(warned, vec![1800, 900, 600, 300, 240, 180, 120, 60]);
        assert_eq!(got[0].1, Action::Warn("Server restarting in 30 minutes: scheduled restart".into()));
        assert_eq!(got.last().unwrap(), &(at, Action::Restart("Server restarting now: scheduled restart".into())));
        // The next one is tomorrow's.
        assert_eq!(r.poll(at + 1, -5 * 3600), vec![]);
        assert_eq!(r.next().unwrap().at, at + 86_400);
    }

    #[test]
    fn starting_inside_the_warnings_gives_one_late_warning_not_a_burst() {
        let mut r = Restarts::new(parse_times("00:10").unwrap(), DEFAULT_WARNINGS);
        let at = MIDNIGHT + 600;
        let got = run(&mut r, at - 400, at - 1, 0);
        assert_eq!(
            got,
            vec![
                (at - 400, Action::Warn("Server restarting in 6 minutes 40 seconds: scheduled restart".into())),
                (at - 300, Action::Warn("Server restarting in 5 minutes: scheduled restart".into())),
                (at - 240, Action::Warn("Server restarting in 4 minutes: scheduled restart".into())),
                (at - 180, Action::Warn("Server restarting in 3 minutes: scheduled restart".into())),
                (at - 120, Action::Warn("Server restarting in 2 minutes: scheduled restart".into())),
                (at - 60, Action::Warn("Server restarting in 1 minute: scheduled restart".into())),
            ]
        );
    }

    #[test]
    fn a_stall_past_several_leads_warns_once() {
        let mut r = Restarts::new(parse_times("00:30").unwrap(), DEFAULT_WARNINGS);
        let at = MIDNIGHT + 1800;
        assert_eq!(r.poll(at - 2000, 0), vec![]);
        // Asleep from 33 minutes to 3 minutes 20 before: one warning with the real time left.
        assert_eq!(r.poll(at - 200, 0), vec![Action::Warn("Server restarting in 3 minutes 20 seconds: scheduled restart".into())]);
        assert_eq!(r.poll(at - 199, 0), vec![]);
        assert_eq!(r.poll(at - 180, 0), vec![Action::Warn("Server restarting in 3 minutes: scheduled restart".into())]);
    }

    #[test]
    fn picks_the_nearest_of_several_times_across_midnight() {
        let r = Restarts::new(parse_times("06:00, 23:30").unwrap(), &[]);
        assert_eq!(r.next_daily(MIDNIGHT + 23 * 3600 + 3540, 0), Some(MIDNIGHT + 86_400 + 6 * 3600));
        assert_eq!(r.next_daily(MIDNIGHT + 3600, 0), Some(MIDNIGHT + 6 * 3600));
        // UTC+2: 06:00 local is 04:00 UTC.
        assert_eq!(r.next_daily(MIDNIGHT + 3600, 7200), Some(MIDNIGHT + 4 * 3600));
        assert_eq!(Restarts::new(Vec::new(), &[]).next_daily(MIDNIGHT, 0), None);
    }

    #[test]
    fn manual_restart_announces_warns_and_cancels() {
        let mut r = Restarts::new(Vec::new(), DEFAULT_WARNINGS);
        assert!(!r.is_active());
        let now = MIDNIGHT;
        assert_eq!(r.schedule_in(now, 600, " new map "), "Server restarting in 10 minutes: new map");
        // The 10-minute lead was the announcement itself.
        let got = run(&mut r, now, now + 600, 0);
        let leads: Vec<u64> = got.iter().map(|(t, _)| now + 600 - t).collect();
        assert_eq!(leads, vec![300, 240, 180, 120, 60, 0]);
        assert_eq!(got.last().unwrap().1, Action::Restart("Server restarting now: new map".into()));

        assert_eq!(r.schedule_in(now, 120, ""), "Server restarting in 2 minutes: restart requested by an admin");
        assert!(r.cancel().is_some());
        assert_eq!(run(&mut r, now, now + 200, 0), vec![]);
        assert!(r.cancel().is_none());
    }

    #[test]
    fn cancelling_a_daily_restart_skips_only_that_one() {
        let mut r = Restarts::new(parse_times("01:00").unwrap(), &[5]);
        r.poll(MIDNIGHT, 0);
        assert_eq!(r.cancel().unwrap().at, MIDNIGHT + 3600);
        assert_eq!(run(&mut r, MIDNIGHT + 3000, MIDNIGHT + 3700, 0), vec![]);
        assert_eq!(r.next().unwrap().at, MIDNIGHT + 86_400 + 3600);
    }

    #[test]
    fn a_clock_change_plans_the_daily_restart_again() {
        let mut r = Restarts::new(parse_times("03:00").unwrap(), &[]);
        r.poll(MIDNIGHT, 0);
        assert_eq!(r.next().unwrap().at, MIDNIGHT + 3 * 3600);
        r.poll(MIDNIGHT + 60, 3600);
        assert_eq!(r.next().unwrap().at, MIDNIGHT + 2 * 3600);
    }

    #[test]
    fn local_offset_is_whole_minutes_within_a_day() {
        let o = local_offset(MIDNIGHT);
        assert_eq!(o % 60, 0);
        assert!(o.abs() < 86_400);
    }
}
