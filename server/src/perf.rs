//! SixM: tick timing and traffic over a reporting window (`perf_every` in the server config).
//!
//! A tick is `Server::tick` plus sending what it returns. A tick is late when it starts more than
//! one tick period after its scheduled time. Bytes are UDP payloads, without IP and UDP headers.

use revived_net::proto::{Message, Packet};
use revived_net::Traffic;

#[derive(Default)]
pub struct PerfWindow {
    started_us: u64,
    traffic: Traffic,
    tick_us: Vec<u32>,
    late: u32,
}

// Select the original nearest ranks in place. After each selection only the
// unsorted suffix can contain a higher rank; small windows may reuse a rank.
fn tick_percentiles(samples: &mut [u32]) -> [u32; 3] {
    let len = samples.len() as u128;
    let mut result = [0; 3];
    if len == 0 {
        return result;
    }
    let mut remaining = samples;
    let mut start = 0;
    let mut value = 0;
    for (out, percentile) in result.iter_mut().zip([50_u8, 95, 99]) {
        let rank = (len * u128::from(percentile)).div_ceil(100) as usize - 1;
        if rank >= start {
            let (_, selected, tail) = remaining.select_nth_unstable(rank - start);
            value = *selected;
            remaining = tail;
            start = rank + 1;
        }
        *out = value;
    }
    result
}

impl PerfWindow {
    pub fn new(now_us: u64, traffic: Traffic) -> Self {
        Self { started_us: now_us, traffic, ..Default::default() }
    }

    /// One tick that took `took_us` and started `behind_us` after its scheduled time.
    pub fn tick(&mut self, took_us: u64, behind_us: u64, period_us: u64) {
        self.tick_us.push(took_us.min(u64::from(u32::MAX)) as u32);
        if behind_us > period_us {
            self.late += 1;
        }
    }

    /// The window's report line, then a new window starting now.
    pub fn report(&mut self, now_us: u64, traffic: Traffic, players: usize) -> String {
        let secs = (now_us.saturating_sub(self.started_us) as f64 / 1e6).max(1e-6);
        let rate = |now: u64, then: u64| now.saturating_sub(then) as f64 / secs;
        let mut t = std::mem::take(&mut self.tick_us);
        let (sum, max) = t.iter().fold((0_u128, 0), |(sum, max), &us| {
            (sum + u128::from(us), max.max(us))
        });
        let mean = if t.is_empty() { 0.0 } else { sum as f64 / t.len() as f64 };
        let [p50, p95, p99] = tick_percentiles(&mut t);
        let line = format!(
            "perf: {players} players, {} ticks in {secs:.1} s, tick mean {mean:.0} us p99 {p99} us max {max} us, {} late, \
             out {:.0} B/s {:.0} pkt/s, in {:.0} B/s {:.0} pkt/s; window p50 {p50} us p95 {p95} us",
            t.len(),
            self.late,
            rate(traffic.bytes_out, self.traffic.bytes_out),
            rate(traffic.datagrams_out, self.traffic.datagrams_out),
            rate(traffic.bytes_in, self.traffic.bytes_in),
            rate(traffic.datagrams_in, self.traffic.datagrams_in),
        );
        *self = Self::new(now_us, traffic);
        line
    }
}

/// SixM v0.3: what the bytes sent since the last report were for, on a line of its own after `perf:`. Reliable events count
/// apart from the packets they ride in; headers and the encryption's bytes count with the packet.
#[derive(Default)]
pub struct Kinds {
    started_us: u64,
    bytes: [u64; Self::NAMES.len()],
}

impl Kinds {
    const NAMES: [&str; 7] = ["movement", "ambient", "entities", "events", "voice", "bulk", "other"];

    pub fn new(now_us: u64) -> Self {
        Self { started_us: now_us, ..Default::default() }
    }

    /// `p` went out as a datagram of `len` bytes.
    pub fn sent(&mut self, p: &Packet, len: usize) {
        let events: usize = p.events.iter().map(|(_, e)| e.wire_len()).sum();
        self.bytes[3] += events as u64;
        let kind = match p.msg {
            Message::Snapshot { .. } => 0,
            Message::Ambient { .. } => 1,
            Message::Entities { .. } => 2,
            Message::Events => 3,
            Message::Voice { .. } => 4,
            Message::Bulk { .. } | Message::BulkAck { .. } => 5,
            _ => 6,
        };
        self.bytes[kind] += len.saturating_sub(events) as u64;
    }

    pub fn report(&mut self, now_us: u64) -> String {
        let secs = (now_us.saturating_sub(self.started_us) as f64 / 1e6).max(1e-6);
        let rates: Vec<_> = Self::NAMES.iter().zip(self.bytes).map(|(name, b)| format!("{name} {:.0}", b as f64 / secs)).collect();
        *self = Self::new(now_us);
        format!("perf sent: B/s by kind: {}", rates.join(", "))
    }
}

/// Tick-observed counts across worlds. A replay entry leaves its staging queue
/// before entering the connection's reliable queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueDepth {
    pub reliable_total: usize,
    pub reliable_max_one: usize,
    pub replay_total: usize,
    pub replay_max_one: usize,
    pub admissions_waiting: usize,
}

#[derive(Default)]
pub struct QueueWindow {
    latest: Option<QueueDepth>,
    peak: QueueDepth,
}

impl QueueWindow {
    pub fn observe(&mut self, sample: QueueDepth) {
        self.latest = Some(sample);
        let peak = &mut self.peak;
        peak.reliable_total = peak.reliable_total.max(sample.reliable_total);
        peak.reliable_max_one = peak.reliable_max_one.max(sample.reliable_max_one);
        peak.replay_total = peak.replay_total.max(sample.replay_total);
        peak.replay_max_one = peak.replay_max_one.max(sample.replay_max_one);
        peak.admissions_waiting = peak.admissions_waiting.max(sample.admissions_waiting);
    }

    /// A separate line so existing tick/traffic parsers keep their exact format.
    pub fn report(&mut self) -> Option<String> {
        let sample = self.latest.take()?;
        let peak = std::mem::take(&mut self.peak);
        Some(format!(
            "perf queues: tick-observed current/peak; reliable total {}/{} max-one {}/{}; \
             replay total {}/{} max-one {}/{}; admissions waiting {}/{}",
            sample.reliable_total, peak.reliable_total, sample.reliable_max_one, peak.reliable_max_one,
            sample.replay_total, peak.replay_total, sample.replay_max_one, peak.replay_max_one,
            sample.admissions_waiting, peak.admissions_waiting,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_split_between_a_packet_and_the_events_in_it() {
        let mut k = Kinds::new(0);
        let ev = revived_net::proto::Event::Leave { id: 1 };
        let n = ev.wire_len();
        k.sent(&Packet { header: Default::default(), events: vec![(0, ev)], msg: Message::Snapshot { server_time_us: 0, players: vec![] } }, 100 + n);
        k.sent(&Packet { header: Default::default(), events: vec![], msg: Message::Ping { t0: 0 } }, 30);
        assert_eq!(k.report(1_000_000), format!("perf sent: B/s by kind: movement 100, ambient 0, entities 0, events {n}, voice 0, bulk 0, other 30"));
        assert!(k.report(2_000_000).ends_with("movement 0, ambient 0, entities 0, events 0, voice 0, bulk 0, other 0"));
    }

    #[test]
    fn queue_windows_report_latest_independent_peaks_and_reset() {
        let mut w = QueueWindow::default();
        assert_eq!(w.report(), None);
        w.observe(QueueDepth { reliable_total: 9, reliable_max_one: 6, replay_total: 20,
            replay_max_one: 14, admissions_waiting: 1 });
        w.observe(QueueDepth { reliable_total: 8, reliable_max_one: 7, replay_total: 10,
            replay_max_one: 10, admissions_waiting: 2 });
        w.observe(QueueDepth::default());
        assert_eq!(w.report().as_deref(), Some(
            "perf queues: tick-observed current/peak; reliable total 0/9 max-one 0/7; replay total 0/20 max-one 0/14; admissions waiting 0/2"
        ));
        assert_eq!(w.report(), None);
        w.observe(QueueDepth::default());
        assert_eq!(w.report().as_deref(), Some(
            "perf queues: tick-observed current/peak; reliable total 0/0 max-one 0/0; replay total 0/0 max-one 0/0; admissions waiting 0/0"
        ));
    }

    fn sorted_reference(mut samples: Vec<u32>) -> [u32; 3] {
        samples.sort_unstable();
        [50_u8, 95, 99].map(|p| {
            if samples.is_empty() {
                0
            } else {
                let rank = (samples.len() as u128 * u128::from(p)).div_ceil(100) as usize;
                samples[rank - 1]
            }
        })
    }

    #[test]
    fn tick_percentiles_match_sorted_reference() {
        let mut seed = 0x6c31_725b_u32;
        let counts = (0..=257).chain([511, 1_200, 32_769, 1_310_700]);
        for count in counts {
            let mut samples: Vec<u32> = (0..count).map(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                match i % 7 {
                    0 => 0,
                    1 => u32::MAX,
                    2 | 3 | 4 => seed % 37,
                    _ => seed,
                }
            }).collect();
            let expected = sorted_reference(samples.clone());
            assert_eq!(tick_percentiles(&mut samples), expected, "sample count {count}");
            if count <= 1_200 {
                samples.sort_unstable();
                assert_eq!(tick_percentiles(&mut samples), expected, "ordered count {count}");
                samples.sort_unstable_by(|a, b| b.cmp(a));
                assert_eq!(tick_percentiles(&mut samples), expected, "reverse count {count}");
                samples.fill(u32::MAX);
                let all_max = if count == 0 { [0; 3] } else { [u32::MAX; 3] };
                assert_eq!(tick_percentiles(&mut samples), all_max, "equal count {count}");
            }
        }
    }

    #[test]
    fn reports_clamped_ticks_and_keeps_exact_extreme_values() {
        let mut w = PerfWindow::new(0, Traffic::default());
        w.tick(u64::MAX, 0, 50_000);
        w.tick(0, 50_000, 50_000);
        w.tick(u64::from(u32::MAX), 50_001, 50_000);
        assert_eq!(
            w.report(1_000_000, Traffic::default(), 1),
            "perf: 1 players, 3 ticks in 1.0 s, tick mean 2863311530 us p99 4294967295 us max 4294967295 us, 1 late, \
             out 0 B/s 0 pkt/s, in 0 B/s 0 pkt/s; window p50 4294967295 us p95 4294967295 us"
        );
    }

    #[test]
    fn reports_percentiles_late_ticks_and_rates_then_restarts() {
        let mut w = PerfWindow::new(1_000_000, Traffic::default());
        for i in 1..=100 {
            w.tick(i * 10, if i == 50 { 60_000 } else { 0 }, 50_000);
        }
        let now = Traffic { datagrams_out: 40, bytes_out: 4000, datagrams_in: 20, bytes_in: 1000 };
        assert_eq!(
            w.report(3_000_000, now, 3),
            "perf: 3 players, 100 ticks in 2.0 s, tick mean 505 us p99 990 us max 1000 us, 1 late, \
             out 2000 B/s 20 pkt/s, in 500 B/s 10 pkt/s; window p50 500 us p95 950 us"
        );
        assert_eq!(w.report(4_000_000, now, 3), "perf: 3 players, 0 ticks in 1.0 s, tick mean 0 us p99 0 us max 0 us, 0 late, out 0 B/s 0 pkt/s, in 0 B/s 0 pkt/s; window p50 0 us p95 0 us");
    }
}
