//! Where the tick's time goes (`SIXM_PROFILE=1`).
//!
//! Upstream's budget line (`core/budget.rs`) gives the tick's wall time only. Under VODKA the tick runs on
//! `revived-main`, not the game thread (`REVIVED_GAME_THREAD=0`: VODKA owns the frame hook), and the game keeps
//! every core busy, so wall time also counts time the thread sat descheduled. This adds, per 5 s window:
//! - the wall time of each part of `Session::tick` (ambient, game reads, remote bodies, the rest);
//! - the time the thread actually ran (`QueryThreadCycleTime`, converted with the TSC rate measured
//!   over the run), and so how much of the tick was waiting for a core.
//!
//! The counters always run (a few `Instant::now()` per tick); only the log line needs `SIXM_PROFILE=1`.

use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// `ambient_tick`: applying the host's world, reporting ours as host.
    Ambient,
    /// `in_world`, `local_state`, `camera`.
    Reads,
    /// Creating and driving other players' bodies.
    Bodies,
}

const PARTS: usize = 3;

#[derive(Debug, Default)]
struct Window {
    ticks: u64,
    wall_us: f64,
    wall_max_us: f64,
    cpu_us: f64,
    cpu_max_us: f64,
    part_us: [f64; PARTS],
    part_max_us: [f64; PARTS],
    /// Ticks whose wall time was over the budget while the CPU time was under it.
    over_waiting: u64,
    over_working: u64,
}

struct Profile {
    window: Window,
    started: Option<Instant>,
    /// (when, TSC) at the first tick: the TSC rate is measured against it.
    tsc0: Option<(Instant, u64)>,
}

static PROFILE: Mutex<Profile> = Mutex::new(Profile { window: Window { ticks: 0, wall_us: 0.0, wall_max_us: 0.0, cpu_us: 0.0, cpu_max_us: 0.0, part_us: [0.0; PARTS], part_max_us: [0.0; PARTS], over_waiting: 0, over_working: 0 }, started: None, tsc0: None });

thread_local! {
    static PARTS_NOW: std::cell::Cell<[f64; PARTS]> = const { std::cell::Cell::new([0.0; PARTS]) };
}

/// Adds the time since `since` to `part` for the tick in progress; returns now (for the next lap).
pub fn lap(part: Part, since: Instant) -> Instant {
    let now = Instant::now();
    let us = now.duration_since(since).as_secs_f64() * 1e6;
    PARTS_NOW.with(|p| {
        let mut v = p.get();
        v[part as usize] += us;
        p.set(v);
    });
    now
}

/// This thread's cycle count (TSC ticks while it ran). 0 where unsupported.
pub fn thread_cycles() -> u64 {
    #[cfg(windows)]
    {
        // Declared here rather than turning on windows-sys's WindowsProgramming feature in upstream's
        // Cargo.toml.
        #[link(name = "kernel32")]
        extern "system" {
            fn QueryThreadCycleTime(thread: windows_sys::Win32::Foundation::HANDLE, cycles: *mut u64) -> i32;
        }
        let mut c = 0u64;
        // SAFETY: the current-thread pseudo-handle and a valid out pointer.
        unsafe {
            QueryThreadCycleTime(windows_sys::Win32::System::Threading::GetCurrentThread(), &mut c);
        }
        c
    }
    #[cfg(not(windows))]
    0
}

fn tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: RDTSC is always available on x86_64.
    unsafe {
        core::arch::x86_64::_rdtsc()
    }
    #[cfg(not(target_arch = "x86_64"))]
    0
}

/// Ends a tick: its wall time and the thread cycles it used. Returns the window's log line every 5 s
/// when `SIXM_PROFILE=1`.
pub fn end_tick(wall_us: f64, cycles: u64, budget_us: f64) -> Option<String> {
    let parts = PARTS_NOW.with(|p| p.replace([0.0; PARTS]));
    let mut p = PROFILE.lock().ok()?;
    let now = Instant::now();
    let (t0, c0) = *p.tsc0.get_or_insert((now, tsc()));
    let secs = now.duration_since(t0).as_secs_f64();
    let mhz = if secs > 0.5 { (tsc().saturating_sub(c0)) as f64 / secs / 1e6 } else { 0.0 };
    let cpu_us = if mhz > 0.0 { cycles as f64 / mhz } else { f64::NAN };
    let w = &mut p.window;
    w.ticks += 1;
    w.wall_us += wall_us;
    w.wall_max_us = w.wall_max_us.max(wall_us);
    if cpu_us.is_finite() {
        w.cpu_us += cpu_us;
        w.cpu_max_us = w.cpu_max_us.max(cpu_us);
    }
    for i in 0..PARTS {
        w.part_us[i] += parts[i];
        w.part_max_us[i] = w.part_max_us[i].max(parts[i]);
    }
    if wall_us > budget_us {
        if cpu_us.is_finite() && cpu_us <= budget_us { w.over_waiting += 1 } else { w.over_working += 1 }
    }
    let started = *p.started.get_or_insert(now);
    if now.duration_since(started).as_secs_f64() < 5.0 {
        return None;
    }
    p.started = Some(now);
    let w = std::mem::take(&mut p.window);
    if !enabled() || w.ticks == 0 {
        return None;
    }
    Some(line(&w, mhz))
}

fn line(w: &Window, mhz: f64) -> String {
    let n = w.ticks as f64;
    let part = |i: usize| format!("{:.0} (max {:.0})", w.part_us[i] / n, w.part_max_us[i]);
    let named = w.part_us.iter().sum::<f64>();
    format!(
        "sixm profile: {} ticks; wall avg {:.0} us (max {:.0}) = ambient {}, reads {}, bodies {}, rest {:.0}; on cpu avg {:.0} us (max {:.0}); over budget: {} waiting for a core, {} working (TSC {:.0} MHz)",
        w.ticks,
        w.wall_us / n,
        w.wall_max_us,
        part(Part::Ambient as usize),
        part(Part::Reads as usize),
        part(Part::Bodies as usize),
        (w.wall_us - named) / n,
        w.cpu_us / n,
        w.cpu_max_us,
        w.over_waiting,
        w.over_working,
        mhz,
    )
}

fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("SIXM_PROFILE").is_ok_and(|v| v.trim() == "1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laps_add_up_per_part() {
        let t = Instant::now();
        let t = lap(Part::Ambient, t);
        std::thread::sleep(std::time::Duration::from_millis(2));
        lap(Part::Bodies, t);
        let parts = PARTS_NOW.with(|p| p.replace([0.0; PARTS]));
        assert!(parts[Part::Bodies as usize] >= 2000.0);
        assert_eq!(parts[Part::Reads as usize], 0.0);
    }

    #[test]
    fn the_line_names_every_part() {
        let w = Window { ticks: 2, wall_us: 1000.0, wall_max_us: 700.0, cpu_us: 400.0, cpu_max_us: 250.0, part_us: [600.0, 100.0, 100.0], part_max_us: [400.0, 60.0, 60.0], over_waiting: 1, over_working: 1 };
        let l = line(&w, 3000.0);
        assert!(l.contains("wall avg 500 us"), "{l}");
        assert!(l.contains("ambient 300 (max 400)"), "{l}");
        assert!(l.contains("rest 100"), "{l}");
        assert!(l.contains("on cpu avg 200 us"), "{l}");
        assert!(l.contains("1 waiting for a core, 1 working"), "{l}");
    }

    #[cfg(windows)]
    #[test]
    fn this_thread_has_cycles() {
        let a = thread_cycles();
        let mut x = 0u64;
        for i in 0..1_000_000u64 {
            x = x.wrapping_add(i * i);
        }
        std::hint::black_box(x);
        assert!(thread_cycles() > a);
    }
}
