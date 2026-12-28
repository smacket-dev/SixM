//! The player's figures: `resmon`, `cl_drawfps`, `cl_drawperf` and `netgraph` in the console
//! (docs/sixm/player-console.md). Off by default. While all are off, a frame costs one atomic read, and nothing else
//! is measured: client scripts' time is metered for their limits either way.
//!
//! The overlay window draws the panel ([`crate::overlay::figures`]).

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::Instant;

use crate::overlay::figures::{Figures, Row};
use sixm_lua_client::RuntimeUsage;

/// What can be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Panel {
    /// `resmon`
    Resources = 1,
    /// `cl_drawfps`
    Fps = 2,
    /// `cl_drawperf`
    Perf = 4,
    /// `netgraph`
    Net = 8,
}

static ON: AtomicU8 = AtomicU8::new(0);

/// Turns a panel on or off, or over with `None`. Returns what it is now.
pub fn set(p: Panel, on: Option<bool>) -> bool {
    let bit = p as u8;
    match on {
        Some(true) => {
            ON.fetch_or(bit, Relaxed);
            true
        }
        Some(false) => {
            ON.fetch_and(!bit, Relaxed);
            false
        }
        None => ON.fetch_xor(bit, Relaxed) & bit == 0,
    }
}

/// Whether any of `panels` is on.
#[inline]
pub fn on(panels: &[Panel]) -> bool {
    let on = ON.load(Relaxed);
    on != 0 && panels.iter().any(|p| on & *p as u8 != 0)
}

/// Which of the game's functions counts frames: the first one that ran since the figures were turned on. Both run once
/// a frame, so counting both would say twice as many.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Source {
    Look = 1,
    Home = 2,
}

/// The frames counted since the last reading.
struct Counts {
    /// The [`Source`] that counts, 0 for none yet.
    source: AtomicU8,
    frames: AtomicU32,
    /// The longest gap between two frames in microseconds.
    worst_us: AtomicU32,
    /// When the last one was (µs since `BEGAN`).
    last_us: AtomicU64,
}

impl Counts {
    const fn new() -> Counts {
        Counts { source: AtomicU8::new(0), frames: AtomicU32::new(0), worst_us: AtomicU32::new(0), last_us: AtomicU64::new(0) }
    }
}

static COUNTS: Counts = Counts::new();

fn clock_us() -> u64 {
    static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// The game began a frame. Called on its own threads: no locks, no waiting.
#[inline]
pub fn frame(from: Source) {
    if on(&[Panel::Fps, Panel::Perf]) {
        COUNTS.count(from, clock_us());
    }
}

impl Counts {
    fn count(&self, from: Source, now_us: u64) {
        if let Err(first) = self.source.compare_exchange(0, from as u8, Relaxed, Relaxed) {
            if first != from as u8 {
                return;
            }
        }
        let last = self.last_us.load(Relaxed);
        let gap = now_us.saturating_sub(last);
        // Several workers may call within one frame; no game runs at 2,000 frames a second.
        if last != 0 && gap < 500 {
            return;
        }
        self.last_us.store(now_us, Relaxed);
        if last != 0 {
            self.frames.fetch_add(1, Relaxed);
            self.worst_us.fetch_max(gap.min(u64::from(u32::MAX)) as u32, Relaxed);
        }
    }
}

/// What the net thread measured over the last second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Net {
    pub ping_ms: Option<f32>,
    /// Packets from the server that didn't arrive, 0..100, over the last [`LOSS_S`] seconds.
    pub loss: f32,
    pub packets_in: f32,
    pub packets_out: f32,
    pub bytes_in: f32,
    pub bytes_out: f32,
}

/// Seconds the packet loss is counted over: a lost packet a second would read 0 % or 2 % otherwise.
pub const LOSS_S: usize = 5;

static NET: Mutex<Option<Net>> = Mutex::new(None);

/// The net thread's side: what it had counted when it last looked.
#[derive(Default)]
pub struct NetMeter {
    last: Option<(u64, revived_net::Traffic)>,
    /// Packets that should have come and those that did, for each of the last seconds.
    seconds: std::collections::VecDeque<(u64, u64)>,
    counted: (u64, u64),
}

impl NetMeter {
    /// Once a loop pass. `counted`: packets the server sent, and those that came, both since the join.
    pub fn poll(&mut self, now_us: u64, read: impl FnOnce() -> (revived_net::Traffic, (u64, u64), Option<u64>)) {
        if !on(&[Panel::Perf, Panel::Net]) {
            if self.last.take().is_some() {
                *NET.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            return;
        }
        if self.last.is_some_and(|(t, _)| now_us.saturating_sub(t) < 1_000_000) {
            return;
        }
        let (traffic, counted, rtt_us) = read();
        let Some((t, before)) = self.last.replace((now_us, traffic)) else {
            self.seconds.clear();
            self.counted = counted;
            return;
        };
        // A new session counts from the start again.
        let (due, came) = if counted.0 >= self.counted.0 && counted.1 >= self.counted.1 { (counted.0 - self.counted.0, counted.1 - self.counted.1) } else { (0, 0) };
        self.counted = counted;
        self.seconds.push_back((due, came));
        if self.seconds.len() > LOSS_S {
            self.seconds.pop_front();
        }
        let (due, came) = self.seconds.iter().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        let s = now_us.saturating_sub(t) as f32 / 1e6;
        let rate = |now: u64, was: u64| now.saturating_sub(was) as f32 / s;
        *NET.lock().unwrap_or_else(|e| e.into_inner()) = Some(Net {
            ping_ms: rtt_us.map(|r| r as f32 / 1000.0),
            loss: if due == 0 { 0.0 } else { due.saturating_sub(came) as f32 * 100.0 / due as f32 },
            packets_in: rate(traffic.datagrams_in, before.datagrams_in),
            packets_out: rate(traffic.datagrams_out, before.datagrams_out),
            bytes_in: rate(traffic.bytes_in, before.bytes_in),
            bytes_out: rate(traffic.bytes_out, before.bytes_out),
        });
    }

    /// The session ended: old figures go.
    pub fn end(&mut self) {
        *self = Self::default();
        *NET.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// How often the panel changes, and most resources in it.
const EVERY_US: u64 = 500_000;
const MAX_ROWS: usize = 10;

/// The tick's side: makes the panel.
#[derive(Default)]
pub struct Meter {
    last_us: Option<u64>,
    /// Frames a second, and the average and longest frame in milliseconds.
    frames: Option<(f32, f32, f32)>,
}

impl Meter {
    /// The new panel when one is due. `Some(None)`: nothing is shown any more.
    pub fn poll(&mut self, now_us: u64, usage: impl FnOnce() -> Vec<(String, RuntimeUsage)>) -> Option<Option<Figures>> {
        self.read(&COUNTS, now_us, usage)
    }

    fn read(&mut self, counts: &Counts, now_us: u64, usage: impl FnOnce() -> Vec<(String, RuntimeUsage)>) -> Option<Option<Figures>> {
        if ON.load(Relaxed) == 0 {
            counts.source.store(0, Relaxed);
            counts.last_us.store(0, Relaxed);
            self.frames = None;
            return self.last_us.take().map(|_| None);
        }
        if !on(&[Panel::Fps, Panel::Perf]) {
            counts.last_us.store(0, Relaxed); // nobody counts now: the gap until the next frame counted is no frame's
        }
        if self.last_us.is_some_and(|t| now_us.saturating_sub(t) < EVERY_US) {
            return None;
        }
        let s = self.last_us.replace(now_us).map(|t| now_us.saturating_sub(t) as f32 / 1e6);
        let (n, worst) = (counts.frames.swap(0, Relaxed), counts.worst_us.swap(0, Relaxed));
        self.frames = s.filter(|_| n > 0).map(|s| (n as f32 / s, s * 1000.0 / n as f32, worst as f32 / 1000.0));
        let net = *NET.lock().unwrap_or_else(|e| e.into_inner());
        let usage = if on(&[Panel::Resources]) { usage() } else { Vec::new() };
        Some(Some(figures(ON.load(Relaxed), self.frames, net, usage)))
    }
}

fn size(bytes: f32) -> String {
    if bytes >= 1024.0 * 1024.0 {
        format!("{:.1} MiB/s", bytes / 1048576.0)
    } else {
        format!("{:.1} KiB/s", bytes / 1024.0)
    }
}

fn figures(on: u8, frames: Option<(f32, f32, f32)>, net: Option<Net>, mut usage: Vec<(String, RuntimeUsage)>) -> Figures {
    let has = |p: Panel| on & p as u8 != 0;
    let mut rows = Vec::new();
    let mut row = |a: &str, b: String, c: String| rows.push(Row { cells: [a.to_string(), b, c], ..Default::default() });
    let dash = || "-".to_string();
    if has(Panel::Fps) || has(Panel::Perf) {
        row("Frames", frames.map_or_else(dash, |f| format!("{:.0} fps", f.0)), String::new());
    }
    if has(Panel::Perf) {
        row("Frame time", frames.map_or_else(dash, |f| format!("{:.1} ms", f.1)), frames.map_or_else(String::new, |f| format!("max {:.1}", f.2)));
    }
    if has(Panel::Perf) || has(Panel::Net) {
        row("Ping", net.and_then(|n| n.ping_ms).map_or_else(dash, |p| format!("{p:.0} ms")), String::new());
        row("Packet loss", net.map_or_else(dash, |n| format!("{:.1} %", n.loss)), String::new());
    }
    if has(Panel::Net) {
        row("In", net.map_or_else(dash, |n| format!("{:.0}/s", n.packets_in)), net.map_or_else(String::new, |n| size(n.bytes_in)));
        row("Out", net.map_or_else(dash, |n| format!("{:.0}/s", n.packets_out)), net.map_or_else(String::new, |n| size(n.bytes_out)));
    }
    if has(Panel::Resources) {
        rows.push(Row { cells: ["Client scripts".into(), "ms per tick".into(), "memory".into()], head: true, ..Default::default() });
        usage.sort_by(|a, b| b.1.tick_us.cmp(&a.1.tick_us).then(b.1.memory_bytes.cmp(&a.1.memory_bytes)).then(a.0.cmp(&b.0)));
        let ms = |us: u64| format!("{:.2}", us as f32 / 1000.0);
        let mib = |b: usize| format!("{:.1} MiB", b as f32 / 1048576.0);
        for (name, u) in usage.iter().take(MAX_ROWS) {
            rows.push(Row { cells: [name.clone(), ms(u.tick_us), mib(u.memory_bytes)], hot: u.over, ..Default::default() });
        }
        if usage.len() > MAX_ROWS {
            let rest = &usage[MAX_ROWS..];
            rows.push(Row { cells: [format!("{} more", rest.len()), ms(rest.iter().map(|r| r.1.tick_us).sum()), mib(rest.iter().map(|r| r.1.memory_bytes).sum())], ..Default::default() });
        }
        rows.push(Row { cells: ["Total".into(), ms(usage.iter().map(|r| r.1.tick_us).sum()), mib(usage.iter().map(|r| r.1.memory_bytes).sum())], ..Default::default() });
    }
    Figures { rows }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The switches are this process's.
    pub(crate) static SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn figures_are_off_until_asked_for_and_show_what_was_asked() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        ON.store(0, Relaxed);
        // Its own: sessions that other tests run read the process's.
        let counts = Counts::new();
        let mut m = Meter::default();
        let mut n = NetMeter::default();
        frame(Source::Look);
        assert_eq!((COUNTS.frames.load(Relaxed), COUNTS.last_us.load(Relaxed)), (0, 0), "nothing is counted while off");
        n.poll(0, || panic!("read while off"));
        assert_eq!(m.read(&counts, 0, || panic!("read while off")), None);

        assert!(set(Panel::Perf, None));
        assert!(set(Panel::Net, Some(true)) && set(Panel::Net, Some(true)));
        m.read(&counts, 1_000_000, Vec::new);
        // Another function of the game that also runs each frame doesn't count, nor a second call in one frame.
        for i in 0..=30 {
            let t = 5_000_000 + i * 16_000;
            counts.count(Source::Look, t);
            counts.count(Source::Look, t + 100);
            counts.count(Source::Home, t + 5_000);
        }
        counts.count(Source::Look, 5_000_000 + 30 * 16_000 + 40_000);
        let traffic = |n: u64| revived_net::Traffic { datagrams_out: n, bytes_out: n * 100, datagrams_in: n * 2, bytes_in: n * 2048 };
        n.poll(0, || (traffic(0), (0, 0), None));
        n.poll(500_000, || panic!("once a second"));
        n.poll(1_000_000, || (traffic(20), (50, 48), Some(42_400)));
        let rows = |f: Option<Option<Figures>>| f.unwrap().unwrap().rows.into_iter().map(|r| r.cells.join("|")).collect::<Vec<_>>();
        assert_eq!(
            rows(m.read(&counts, 1_500_000, || panic!("resmon is off"))),
            ["Frames|62 fps|", "Frame time|16.1 ms|max 40.0", "Ping|42 ms|", "Packet loss|4.0 %|", "In|40/s|40.0 KiB/s", "Out|20/s|2.0 KiB/s"]
        );
        assert!(!set(Panel::Perf, None) && !set(Panel::Net, Some(false)));

        assert!(set(Panel::Resources, None));
        let budget = sixm_lua_client::ClientScripts::new(Default::default(), Box::new(sixm_lua_client::MockHost::default()), None).engine().budgets().0;
        let u = |tick_us, mib: usize, over| RuntimeUsage { tick_us, memory_bytes: mib << 20, over, pending: 0, budget_overruns: 0, tick_max_us: 0, total_us: 0, budget };
        let mut all: Vec<_> = (0..11).map(|i| (format!("r{i:02}"), u(10, 1, false))).collect();
        all.push(("busy".into(), u(3200, 40, true)));
        let f = m.read(&counts, 2_000_000, || all).unwrap().unwrap();
        assert!(f.rows[0].head && f.rows[1].hot);
        assert_eq!(f.rows[1].cells, ["busy", "3.20", "40.0 MiB"]);
        assert_eq!(f.rows[11].cells, ["2 more", "0.02", "2.0 MiB"]);
        assert_eq!(f.rows[12].cells, ["Total", "3.31", "51.0 MiB"]);
        set(Panel::Resources, Some(false));
        assert_eq!(m.read(&counts, 2_100_000, Vec::new), Some(None), "the panel goes at once");
        assert_eq!(m.read(&counts, 2_200_000, Vec::new), None);
        n.poll(9_000_000, || panic!("off again"));
    }

    /// What the frame hook costs with everything off and with the frame figures on:
    /// `cargo test --release -p revived --lib frame_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn frame_cost() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        const N: u32 = 5_000_000;
        for on in [false, true] {
            set(Panel::Perf, Some(on));
            let t = Instant::now();
            for _ in 0..N {
                frame(std::hint::black_box(Source::Look));
            }
            println!("figures {}: {:.2} ns a frame", if on { "on" } else { "off" }, t.elapsed().as_nanos() as f64 / f64::from(N));
        }
        set(Panel::Perf, Some(false));
    }
}
