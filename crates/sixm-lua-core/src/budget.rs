//! How much server time and memory each resource uses, and what happens when one keeps using too much.
//!
//! Two layers stop a script. [`crate::Limits`] ends one call that runs too long and refuses memory past the
//! limit. This module looks at the resource as a whole: its time in every host tick and the memory all its
//! runtimes hold together. A resource that stays over its [`Budget`] is reported with a [`LimitNotice`], first
//! as a warning and then, if it goes on, as a request to stop it. The host does the stopping, because only its
//! resource manager knows what depends on the resource.
//!
//! Time is wall time while the resource's code runs, natives included. When code of one resource calls
//! another (an event, an export), the time inside the call belongs to the other one.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Usage is averaged and judged over windows this long (milliseconds of the host clock).
pub const WINDOW_MS: u64 = 1000;
/// A resource over its budget this long is warned about.
/// The server's tick, for which time budgets are given.
const TICK_MS: u64 = 50;
/// Windows a background collection may take before memory is judged without it.
const COLLECT_WINDOWS: u32 = 5;
pub const WARN_AFTER_MS: u64 = 5000;
/// Memory counts as over its budget from this share of the limit: past it, allocations are about to fail.
pub const MEMORY_FULL_PERCENT: usize = 90;
/// What [`Budget::tick`] may be, in milliseconds.
pub const TICK_MS_RANGE: (f64, f64) = (0.1, 1000.0);
/// What [`Budget::memory`] may be, in MiB.
pub const MEMORY_MIB_RANGE: (usize, usize) = (8, 4096);
/// What [`Budget::stop_after`] may be, in seconds.
pub const STOP_AFTER_RANGE: (u64, u64) = (10, 3600);

const MIB: usize = 1024 * 1024;

/// What happens to a resource that stays over its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Usage is measured, nothing else.
    Off,
    /// It is reported again and again while it lasts.
    Warn,
    /// It is reported, then stopped.
    Stop,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Off => "off",
            Action::Warn => "warn",
            Action::Stop => "stop",
        }
    }
}

/// What one resource may use before it is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Average time in one host tick.
    pub tick: Duration,
    /// Bytes: the hard limit of each of the resource's runtimes, and the budget of all of them together.
    pub memory: usize,
    pub action: Action,
    /// How long it may stay over before it is stopped.
    pub stop_after: Duration,
}

impl Budget {
    pub(crate) fn new(memory: usize, action: Action) -> Self {
        Self { tick: Duration::from_millis(10), memory, action, stop_after: Duration::from_secs(30) }
    }
}

impl fmt::Display for Budget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "tick={} memory={} action={} after={}",
            self.tick.as_secs_f64() * 1000.0,
            self.memory / MIB,
            self.action.name(),
            self.stop_after.as_secs()
        )
    }
}

/// The settings of a [`Budget`] an operator changed; the rest come from the default budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BudgetChange {
    pub tick: Option<Duration>,
    pub memory: Option<usize>,
    pub action: Option<Action>,
    pub stop_after: Option<Duration>,
}

impl BudgetChange {
    /// Parses `tick=<ms> memory=<MiB> action=<off|warn|stop> after=<seconds>`, each optional, at least one.
    pub fn parse<S: AsRef<str>>(words: &[S]) -> Result<Self, String> {
        let mut c = Self::default();
        if words.is_empty() {
            return Err("nothing to set".into());
        }
        for w in words {
            let w = w.as_ref();
            let (key, value) = w.split_once('=').ok_or_else(|| format!("`{w}` isn't setting=value"))?;
            match key.to_ascii_lowercase().as_str() {
                "tick" => {
                    let (lo, hi) = TICK_MS_RANGE;
                    let ms = value.parse::<f64>().ok().filter(|ms| (lo..=hi).contains(ms));
                    let ms = ms.ok_or_else(|| format!("tick is {lo} to {hi} milliseconds, not `{value}`"))?;
                    c.tick = Some(Duration::from_secs_f64(ms / 1000.0));
                }
                "memory" => {
                    let (lo, hi) = MEMORY_MIB_RANGE;
                    let mib = value.parse::<usize>().ok().filter(|m| (lo..=hi).contains(m));
                    c.memory = Some(mib.ok_or_else(|| format!("memory is {lo} to {hi} MiB, not `{value}`"))? * MIB);
                }
                "action" => {
                    c.action = Some(match value.to_ascii_lowercase().as_str() {
                        "off" => Action::Off,
                        "warn" => Action::Warn,
                        "stop" => Action::Stop,
                        _ => return Err(format!("action is off, warn or stop, not `{value}`")),
                    });
                }
                "after" => {
                    let (lo, hi) = STOP_AFTER_RANGE;
                    let s = value.parse::<u64>().ok().filter(|s| (lo..=hi).contains(s));
                    c.stop_after = Some(Duration::from_secs(s.ok_or_else(|| format!("after is {lo} to {hi} seconds, not `{value}`"))?));
                }
                _ => return Err(format!("unknown setting `{key}` (tick, memory, action, after)")),
            }
        }
        Ok(c)
    }

    pub(crate) fn over(self, base: Budget) -> Budget {
        Budget {
            tick: self.tick.unwrap_or(base.tick),
            memory: self.memory.unwrap_or(base.memory),
            action: self.action.unwrap_or(base.action),
            stop_after: self.stop_after.unwrap_or(base.stop_after),
        }
    }

    pub(crate) fn merge(&mut self, newer: Self) {
        self.tick = newer.tick.or(self.tick);
        self.memory = newer.memory.or(self.memory);
        self.action = newer.action.or(self.action);
        self.stop_after = newer.stop_after.or(self.stop_after);
    }
}

/// The default budget and the resources that have their own.
pub(crate) struct Budgets {
    pub default: Budget,
    pub named: BTreeMap<String, BudgetChange>,
}

impl Budgets {
    pub fn of(&self, resource: &str) -> Budget {
        self.named.get(resource).map_or(self.default, |c| c.over(self.default))
    }
}

/// Which budget a resource is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overuse {
    /// Average time per tick, against [`Budget::tick`].
    Time { used: Duration, limit: Duration },
    /// Bytes held, against [`Budget::memory`]. `refused`: a script ran out of memory in the last window.
    Memory { used: usize, limit: usize, refused: bool },
}

/// A resource that stayed over its budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitNotice {
    pub resource: String,
    pub what: Overuse,
    /// The host should stop it now. False: a warning.
    pub stop: bool,
    /// For a warning: how much longer it may stay over before it is stopped, if it will be.
    pub stops_in: Option<Duration>,
}

impl fmt::Display for LimitNotice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.what {
            Overuse::Time { used, limit } => write!(
                f,
                "{} is over its time budget: {:.1} ms per tick, {} ms allowed",
                self.resource,
                used.as_secs_f64() * 1000.0,
                limit.as_secs_f64() * 1000.0
            )?,
            Overuse::Memory { used, limit, refused } => write!(
                f,
                "{} is {} its memory limit: {:.1} MiB of {} MiB{}",
                self.resource,
                if used > limit { "over" } else { "at" },
                used as f64 / MIB as f64,
                limit / MIB,
                if refused { ", and scripts ran out of memory" } else { "" }
            )?,
        }
        match self.stops_in {
            Some(d) if !self.stop => write!(f, "; it will be stopped if this goes on for {} s", d.as_secs().max(1)),
            _ => Ok(()),
        }
    }
}

/// How long a resource has been over one of its budgets. Time under the budget counts back down, so a
/// resource that is over most of the time is caught too.
#[derive(Default)]
struct Strikes {
    over_ms: Cell<u64>,
    warned: Cell<bool>,
    /// Warned about, and still over in the last window.
    over: Cell<bool>,
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Fine,
    Warn { left_ms: u64 },
    Stop,
}

impl Strikes {
    /// Whether [`Strikes::judge`] would report something if this window were over.
    fn due(&self, add_ms: u64, stop_ms: u64) -> bool {
        let next = self.over_ms.get().saturating_add(add_ms);
        if self.warned.get() { next >= stop_ms } else { next >= WARN_AFTER_MS }
    }

    /// Counts one window. A stop always comes in a later window than its warning.
    fn judge(&self, over: bool, add_ms: u64, stop_ms: u64) -> Verdict {
        if !over {
            self.over.set(false);
            self.over_ms.set(self.over_ms.get().saturating_sub(add_ms));
            if self.over_ms.get() == 0 {
                self.forgive();
            }
            return Verdict::Fine;
        }
        let due = self.due(add_ms, stop_ms);
        let total = self.over_ms.get().saturating_add(add_ms);
        self.over_ms.set(total);
        if !due {
            if self.warned.get() {
                self.over.set(true);
            }
            return Verdict::Fine;
        }
        if self.warned.replace(true) {
            self.over_ms.set(0);
            self.warned.set(false);
            return Verdict::Stop;
        }
        self.over.set(true);
        Verdict::Warn { left_ms: stop_ms.saturating_sub(total) }
    }

    fn forgive(&self) {
        self.over_ms.set(0);
        self.warned.set(false);
        self.over.set(false);
    }
}

/// What one resource has used of its budgets lately. It outlives a restart, unfinished window included, so a
/// resource can't escape a stop by restarting itself, however often.
#[derive(Default)]
pub(crate) struct Record {
    time: Strikes,
    memory: Strikes,
    /// Time since the last host tick began.
    turn_ns: Cell<u64>,
    window_start: Cell<Option<u64>>,
    window_ns: Cell<u64>,
    window_max_ns: Cell<u64>,
    window_ticks: Cell<u64>,
    /// A script ran out of memory since the last window.
    refused: Cell<bool>,
}

impl Record {
    /// The resource starts (again): a count that ended with a stop leaves nothing behind.
    fn started(&self) {
        for s in [&self.time, &self.memory] {
            if s.over_ms.get() == 0 {
                s.forgive();
            }
        }
    }
}

/// One finished window of a resource.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Window {
    /// Time per host tick of [`TICK_MS`]: the average over the ticks that ran, or the share of the clock time if
    /// that is less. When something else makes ticks long, each brings more work, which isn't this resource's
    /// fault.
    pub mean: Duration,
    /// The longest tick.
    pub max: Duration,
    /// How much this window counts for: its length, but no more than a second or the time the resource
    /// really ran in it, so a clock that jumps (a sleeping computer) doesn't stop anything.
    pub weight_ms: u64,
}

/// One running resource's usage.
#[derive(Default)]
pub(crate) struct Meter {
    record: Rc<Record>,
    total_ns: Cell<u64>,
    last: Cell<Window>,
    /// Windows since a collection was started because a memory notice was due; 0 when none is awaited.
    collecting: Cell<u32>,
}

impl Meter {
    pub fn new(record: Rc<Record>) -> Self {
        Self { record, ..Self::default() }
    }

    pub fn charge(&self, d: Duration) {
        let ns = u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
        self.record.turn_ns.set(self.record.turn_ns.get().saturating_add(ns));
        self.total_ns.set(self.total_ns.get().saturating_add(ns));
    }

    /// The resource has loaded. Its first load isn't judged; loading again is, or restarting in a loop would
    /// be free.
    pub fn started(&self) {
        if self.record.window_start.get().is_none() {
            self.record.turn_ns.set(0);
            self.record.refused.set(false);
        }
        self.record.started();
    }

    pub fn this_tick(&self) -> Duration {
        Duration::from_nanos(self.record.turn_ns.get())
    }

    pub fn total(&self) -> Duration {
        Duration::from_nanos(self.total_ns.get())
    }

    pub fn last(&self) -> Window {
        self.last.get()
    }

    pub fn memory_refused(&self) {
        self.record.refused.set(true);
    }

    /// Whether the resource was warned about and is still over.
    pub fn is_over(&self) -> bool {
        self.record.time.over.get() || self.record.memory.over.get()
    }

    /// A host tick begins at `now_ms`: what ran since the last one counts as that tick's. Returns the
    /// window this ends, if it ends one.
    pub fn roll(&self, now_ms: u64) -> Option<Window> {
        let r = &*self.record;
        let turn = r.turn_ns.replace(0);
        let Some(start) = r.window_start.get() else {
            // The first tick after the start, whose time isn't a whole tick's.
            r.window_start.set(Some(now_ms));
            return None;
        };
        let sum = r.window_ns.get().saturating_add(turn);
        r.window_ns.set(sum);
        r.window_max_ns.set(r.window_max_ns.get().max(turn));
        r.window_ticks.set(r.window_ticks.get() + 1);
        let len = now_ms.saturating_sub(start);
        if len < WINDOW_MS {
            return None;
        }
        let w = Window {
            mean: Duration::from_nanos((sum / r.window_ticks.get()).min(sum / len * TICK_MS)),
            max: Duration::from_nanos(r.window_max_ns.get()),
            weight_ms: len.min((sum / 1_000_000).max(WINDOW_MS)),
        };
        self.last.set(w);
        r.window_start.set(Some(now_ms));
        r.window_ns.set(0);
        r.window_max_ns.set(0);
        r.window_ticks.set(0);
        Some(w)
    }

    /// Judges a finished window. `memory` measures the bytes held. `collect(true)` starts freeing what the
    /// scripts no longer use; it is slow and a C# process does it in the background, so it runs only when a
    /// notice depends on it, and a later window decides, once `collect(false)` says it is done.
    pub fn judge(&self, name: &str, w: Window, b: Budget, memory: impl Fn() -> usize, collect: impl Fn(bool) -> bool) -> Vec<LimitNotice> {
        let Record { time, memory: full_for, .. } = &*self.record;
        let refused = self.record.refused.replace(false);
        if b.action == Action::Off {
            time.forgive();
            full_for.forgive();
            return Vec::new();
        }
        let stop_ms = u64::try_from(b.stop_after.as_millis()).unwrap_or(u64::MAX);
        let full = b.memory / 100 * MEMORY_FULL_PERCENT;
        let mut skip_memory = false;
        let waited = self.collecting.replace(0);
        let collected = waited > 0 && (collect(false) || waited >= COLLECT_WINDOWS);
        let held = memory();
        if waited > 0 && !collected {
            self.collecting.set(waited + 1);
            skip_memory = !refused;
        } else if collected {
            if held < full && !refused {
                full_for.forgive();
            }
        } else if held >= full && !refused && full_for.due(w.weight_ms, stop_ms) {
            collect(true);
            self.collecting.set(1);
            skip_memory = true;
        }
        let mut out = Vec::new();
        let checks = [
            (time, w.mean > b.tick, Overuse::Time { used: w.mean, limit: b.tick }),
            (full_for, refused || held >= full, Overuse::Memory { used: held, limit: b.memory, refused }),
        ];
        for (strikes, over, what) in checks {
            if skip_memory && matches!(what, Overuse::Memory { .. }) {
                continue;
            }
            let (stop, left_ms) = match strikes.judge(over, w.weight_ms, stop_ms) {
                Verdict::Fine => continue,
                Verdict::Warn { left_ms } => (false, left_ms),
                // Only reported: the count starts again, so the warning comes back while this lasts.
                Verdict::Stop if b.action == Action::Warn => continue,
                Verdict::Stop => (true, 0),
            };
            let stops_in = (!stop && b.action == Action::Stop).then(|| Duration::from_millis(left_ms));
            out.push(LimitNotice { resource: name.to_string(), what, stop, stops_in });
        }
        out
    }
}

/// Splits time between the resources running now, innermost first.
#[derive(Default)]
pub(crate) struct Stopwatch {
    stack: RefCell<Vec<Rc<Meter>>>,
    mark: Cell<Option<Instant>>,
}

impl Stopwatch {
    pub fn enter(&self, m: &Rc<Meter>, now: Instant) {
        self.lap(now);
        self.stack.borrow_mut().push(m.clone());
    }

    pub fn leave(&self) {
        self.lap(Instant::now());
        self.stack.borrow_mut().pop();
    }

    /// Charges the time since the last lap to the resource that ran it.
    fn lap(&self, now: Instant) {
        if let (Some(m), Some(at)) = (self.stack.borrow().last(), self.mark.get()) {
            m.charge(now.saturating_duration_since(at));
        }
        self.mark.set(Some(now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn budget(action: Action) -> Budget {
        Budget::new(64 * MIB, action)
    }

    /// Runs `seconds` one-second windows of 20 ticks of `per_tick` and returns each notice with its second.
    fn run(m: &Meter, from_s: u64, seconds: u64, per_tick: Duration, b: Budget, held: usize) -> Vec<(u64, LimitNotice)> {
        let mut out = Vec::new();
        for s in from_s..from_s + seconds {
            for t in 1..=20 {
                m.charge(per_tick);
                if let Some(w) = m.roll(s * 1000 + t * 50) {
                    out.extend(m.judge("race", w, b, || held, |_| true).into_iter().map(|n| (s, n)));
                }
            }
        }
        out
    }

    fn started() -> Meter {
        let m = Meter::default();
        m.charge(Duration::from_secs(9)); // loading doesn't count
        m.started();
        m.roll(0);
        m
    }

    #[test]
    fn a_slow_resource_is_warned_about_and_then_stopped() {
        let m = started();
        assert!(run(&m, 0, 60, 9 * MS, budget(Action::Stop), 0).is_empty(), "within the budget");
        assert_eq!((m.last().mean, m.last().max), (9 * MS, 9 * MS));
        let n = run(&m, 60, 30, 20 * MS, budget(Action::Stop), 0);
        assert_eq!(n.iter().map(|(s, n)| (*s, n.stop)).collect::<Vec<_>>(), [(64, false), (89, true)]);
        assert_eq!(
            n[0].1.to_string(),
            "race is over its time budget: 20.0 ms per tick, 10 ms allowed; it will be stopped if this goes on for 25 s"
        );
        assert_eq!(n[1].1.to_string(), "race is over its time budget: 20.0 ms per tick, 10 ms allowed");
    }

    #[test]
    fn short_peaks_are_forgiven_and_flapping_is_not() {
        let m = started();
        for i in 0..20 {
            assert!(run(&m, i * 10, 4, 40 * MS, budget(Action::Stop), 0).is_empty());
            assert!(run(&m, i * 10 + 4, 6, MS, budget(Action::Stop), 0).is_empty());
        }
        let m = started();
        let n: Vec<_> = (0..40)
            .flat_map(|i| {
                let mut n = run(&m, i * 4, 3, 40 * MS, budget(Action::Stop), 0);
                n.extend(run(&m, i * 4 + 3, 1, MS, budget(Action::Stop), 0));
                n
            })
            .collect();
        assert!(!n[0].1.stop && n[1].1.stop, "{n:?}");
    }

    #[test]
    fn warn_repeats_and_never_stops_and_off_only_measures() {
        let m = started();
        let n = run(&m, 0, 100, 20 * MS, budget(Action::Warn), 0);
        assert_eq!(n.iter().map(|(s, _)| *s).collect::<Vec<_>>(), [4, 34, 64, 94]);
        assert!(n.iter().all(|(_, n)| !n.stop && n.stops_in.is_none()));
        let m = started();
        assert!(run(&m, 0, 100, 20 * MS, budget(Action::Off), 64 * MIB).is_empty());
        assert_eq!(m.last().mean, 20 * MS);
    }

    #[test]
    fn full_memory_is_judged_after_freeing_garbage() {
        let m = started();
        // Each notice comes a second late, after a collection that didn't help.
        let n = run(&m, 0, 32, MS, budget(Action::Stop), 60 * MIB);
        assert_eq!(n.iter().map(|(s, n)| (*s, n.stop)).collect::<Vec<_>>(), [(5, false), (31, true)]);
        assert_eq!(
            n[0].1.to_string(),
            "race is at its memory limit: 60.0 MiB of 64 MiB; it will be stopped if this goes on for 25 s"
        );
        // All of it garbage: collected once, when a warning is due, and forgiven.
        let m = started();
        let (collected, held) = (Cell::new(0), Cell::new(63 * MIB));
        for t in 1..=400 {
            if let Some(w) = m.roll(t * 50) {
                let n = m.judge("race", w, budget(Action::Stop), || held.replace(63 * MIB), |start| {
                    if start {
                        collected.set(collected.get() + 1);
                    }
                    held.set(MIB);
                    true
                });
                assert!(n.is_empty(), "{n:?}");
            }
        }
        assert!((2..=4).contains(&collected.get()), "{}", collected.get());
    }

    #[test]
    fn running_out_of_memory_counts_even_when_little_is_held() {
        let m = started();
        let mut n = Vec::new();
        for s in 0..5 {
            m.memory_refused();
            n.extend(run(&m, s, 1, MS, budget(Action::Stop), 40 * MIB));
        }
        assert_eq!(n.len(), 1);
        assert!(n[0].1.to_string().starts_with("race is at its memory limit: 40.0 MiB of 64 MiB, and scripts ran out of memory"), "{}", n[0].1);
    }

    #[test]
    fn long_stalls_count_fully_and_clock_jumps_do_not() {
        // One tick that blocked for 40 s: a warning, and a stop only if the next window is over as well.
        let m = started();
        m.charge(Duration::from_secs(40));
        let w = m.roll(40_000).unwrap();
        assert_eq!(w.weight_ms, 40_000);
        let n = m.judge("race", w, budget(Action::Stop), || 0, |_| true);
        assert!(n.len() == 1 && !n[0].stop, "{n:?}");
        m.charge(Duration::from_secs(1));
        assert!(m.judge("race", m.roll(41_000).unwrap(), budget(Action::Stop), || 0, |_| true)[0].stop);
        // Eight hours asleep.
        let m = started();
        m.charge(20 * MS);
        assert_eq!(m.roll(8 * 3_600_000).unwrap().weight_ms, WINDOW_MS);
    }

    #[test]
    fn time_goes_to_the_innermost_resource() {
        let (a, b) = (Rc::new(Meter::default()), Rc::new(Meter::default()));
        let w = Stopwatch::default();
        let t = Instant::now();
        w.enter(&a, t);
        w.enter(&b, t + 3 * MS);
        w.lap(t + 10 * MS);
        w.stack.borrow_mut().pop();
        w.lap(t + 12 * MS);
        w.stack.borrow_mut().pop();
        w.lap(t + 50 * MS); // nothing runs
        assert_eq!((a.total(), b.total()), (5 * MS, 7 * MS));
    }

    #[test]
    fn settings_parse_and_fall_back_to_the_default() {
        let c = BudgetChange::parse(&["tick=2.5", "MEMORY=128", "action=Warn", "after=60"]).unwrap();
        let b = c.over(budget(Action::Stop));
        assert_eq!(b.to_string(), "tick=2.5 memory=128 action=warn after=60");
        let mut c = BudgetChange::parse(&["tick=5"]).unwrap();
        c.merge(BudgetChange::parse(&["memory=16"]).unwrap());
        assert_eq!(c.over(budget(Action::Stop)).to_string(), "tick=5 memory=16 action=stop after=30");
        for bad in ["tick", "tick=0", "tick=NaN", "tick=inf", "tick=-1", "memory=1", "memory=99999999999", "memory=1.5", "action=kill", "after=1", "cpu=1", "="] {
            assert!(BudgetChange::parse(&[bad]).is_err(), "{bad}");
        }
        assert!(BudgetChange::parse::<&str>(&[]).is_err());
    }

    #[test]
    fn long_ticks_caused_by_others_do_not_count_against_a_resource() {
        // 9 ms of work per 50 ms, but another resource makes each tick 200 ms long: 36 ms per tick.
        let m = started();
        for t in 1..=300 {
            m.charge(36 * MS);
            if let Some(w) = m.roll(t * 200) {
                assert_eq!((w.mean, w.max), (9 * MS, 36 * MS));
                assert!(m.judge("race", w, budget(Action::Stop), || 0, |_| true).is_empty());
            }
        }
        // The one that makes them long is over.
        let m = started();
        let mut n = 0;
        for t in 1..=100 {
            m.charge(150 * MS);
            if let Some(w) = m.roll(t * 200) {
                n += m.judge("race", w, budget(Action::Stop), || 0, |_| true).len();
            }
        }
        assert_eq!(n, 1);
    }

    #[test]
    fn restarting_within_a_window_does_not_hide_its_time() {
        let record = Rc::new(Record::default());
        let mut m = Meter::new(record.clone());
        m.started();
        let mut stops = 0;
        for t in 0..1200 {
            if t % 18 == 17 {
                m = Meter::new(record.clone());
                m.started();
            }
            m.charge(20 * MS);
            if let Some(w) = m.roll(t * 50) {
                stops += m.judge("race", w, budget(Action::Stop), || 0, |_| true).iter().filter(|n| n.stop).count();
            }
        }
        assert!(stops >= 1);
    }

    #[test]
    fn over_ends_with_the_first_window_under_the_budget() {
        let m = started();
        run(&m, 0, 20, 20 * MS, budget(Action::Stop), 0);
        assert!(m.is_over());
        run(&m, 20, 1, MS, budget(Action::Stop), 0);
        assert!(!m.is_over());
        run(&m, 21, 1, 20 * MS, budget(Action::Stop), 0);
        assert!(m.is_over());
    }

    #[test]
    fn memory_waits_for_a_background_collection() {
        let m = started();
        let polls = Cell::new(0);
        let mut n = Vec::new();
        for t in 1..=200 {
            if let Some(w) = m.roll(t * 50) {
                n.extend(m.judge("race", w, budget(Action::Stop), || 63 * MIB, |start| {
                    polls.set(polls.get() + 1);
                    !start && polls.get() > 3
                }).into_iter().map(|n| (t / 20, n.stop)));
            }
        }
        // Started in the fifth second, done in the eighth.
        assert_eq!((n, polls.get()), (vec![(8, false)], 4));
    }
}
