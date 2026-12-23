//! SixM v0.2 (protocol 24): cover, sitting, drive-bys and weapon attachments: every decision that needs no game
//! call, so it runs in the Linux tests. The game side is `posture.rs`; docs/sixm/stance.md describes both.

/// How long the task list is given to settle after the player went into cover, before the tasks that came with it
/// count as "the cover tasks".
const COVER_SETTLE_MS: u64 = 700;
/// None of the cover tasks runs any more for this long: out of cover.
const COVER_GONE_MS: u64 = 300;
/// Nobody creeps along a wall faster than this for [`COVER_FAST_MS`].
const COVER_FAST: f32 = 1.8;
const COVER_FAST_MS: u64 = 400;
/// Out of cover at once.
const COVER_RUN: f32 = 3.5;
/// The tasks from before cover are read this often.
const TASKS_EVERY_MS: u64 = 250;

/// What the game says about the local player this tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct CoverIn<'a> {
    /// The game says the player is going into cover or aims out of it. Nothing tells it is simply *in* cover.
    pub asked: bool,
    /// The types of the player's tasks; read only when [`CoverTrack::wants_tasks`] says so.
    pub tasks: Option<&'a [u16]>,
    pub speed: f32,
    /// In a vehicle, dead, jumping or climbing.
    pub out: bool,
}

/// Is the local player in cover? The game names the way in and aiming out of it, not staying there. So the tasks
/// that appeared with the way in are remembered, and cover lasts while one of them runs. Where the task list can't
/// be read, cover ends when the player walks off.
#[derive(Debug, Default)]
pub struct CoverTrack {
    since: Option<u64>,
    before: Vec<u16>,
    read_ms: Option<u64>,
    own: Vec<u16>,
    settled: bool,
    gone_since: Option<u64>,
    fast_since: Option<u64>,
}

impl CoverTrack {
    pub fn wants_tasks(&self, now_ms: u64) -> bool {
        self.since.is_some() || self.read_ms.is_none_or(|t| now_ms.saturating_sub(t) >= TASKS_EVERY_MS)
    }

    pub fn update(&mut self, now_ms: u64, i: CoverIn<'_>) -> bool {
        let Some(since) = self.since else {
            if i.asked && !i.out {
                self.since = Some(now_ms);
                (self.own, self.settled, self.gone_since, self.fast_since) = (Vec::new(), false, None, None);
                return true;
            }
            if let Some(t) = i.tasks {
                self.before = t.to_vec();
                self.read_ms = Some(now_ms);
            }
            return false;
        };
        let fast = held(&mut self.fast_since, i.speed > COVER_FAST, now_ms, COVER_FAST_MS);
        let arrived = now_ms.saturating_sub(since) >= COVER_SETTLE_MS;
        // An empty list is one that can't be read.
        let tasks = i.tasks.filter(|t| !t.is_empty());
        if let Some(t) = tasks.filter(|_| arrived && !self.settled) {
            self.settled = true;
            self.own = t.iter().copied().filter(|t| !self.before.contains(t)).collect();
        }
        // Until settled any new task counts, so a way in that was called off ends too.
        let running = tasks.is_none_or(|t| t.iter().any(|t| if self.settled { self.own.contains(t) } else { !self.before.contains(t) }));
        let gone = held(&mut self.gone_since, !i.asked && !running, now_ms, COVER_GONE_MS);
        // The way in can be a run: speed counts only once the player had time to arrive.
        let left = !i.asked && (gone || (arrived && (fast || i.speed > COVER_RUN)));
        if i.out || left {
            self.since = None;
            self.read_ms = None;
            return false;
        }
        true
    }
}

/// `on` has held for `ms`; `since` keeps when it began.
fn held(since: &mut Option<u64>, on: bool, now_ms: u64, ms: u64) -> bool {
    if !on {
        *since = None;
        return false;
    }
    now_ms.saturating_sub(*since.get_or_insert(now_ms)) >= ms
}

/// Said again this often while it holds: the server may have dropped it over its rate limit, or started anew.
const AGAIN_MS: u64 = 10_000;
const SIT_STABLE_MS: u64 = 300;
const SCRIPT_OVER_MS: u64 = 1_000;

/// When to report the scenario (bench, wall, stool) the local player uses.
#[derive(Debug, Default)]
pub struct SitTrack {
    seen: u32,
    seen_since: u64,
    sent: u32,
    sent_ms: u64,
    /// A client script started the running scenario: the server relays that by itself (`Event::Scenario`).
    script: bool,
    idle_since: Option<u64>,
}

impl SitTrack {
    pub fn script_started(&mut self) {
        self.script = true;
        self.idle_since = None;
    }

    /// A new session: whatever was said, was said to another server.
    pub fn joined(&mut self) {
        self.sent = 0;
    }

    /// `scenario`: the type in use, 0 = none, dead or in a vehicle. Some = report this.
    pub fn update(&mut self, now_ms: u64, scenario: u32) -> Option<u32> {
        if held(&mut self.idle_since, scenario == 0, now_ms, SCRIPT_OVER_MS) {
            self.script = false;
        }
        let scenario = if self.script { 0 } else { scenario };
        if scenario != self.seen {
            (self.seen, self.seen_since) = (scenario, now_ms);
        }
        let stable = scenario == 0 || now_ms.saturating_sub(self.seen_since) >= SIT_STABLE_MS;
        let again = scenario != 0 && now_ms.saturating_sub(self.sent_ms) >= AGAIN_MS;
        if !stable || (scenario == self.sent && !again) {
            return None;
        }
        (self.sent, self.sent_ms) = (scenario, now_ms);
        Some(scenario)
    }
}

/// When to report what is fitted to the held weapon.
#[derive(Debug, Default)]
pub struct LookTrack {
    seen: (u32, Vec<u32>),
    seen_since: u64,
    sent: Option<(u32, Vec<u32>)>,
    sent_ms: u64,
}

const LOOK_STABLE_MS: u64 = 500;

impl LookTrack {
    pub fn joined(&mut self) {
        self.sent = None;
    }

    pub fn update(&mut self, now_ms: u64, weapon: u32, mut items: Vec<u32>) -> Option<(u32, Vec<u32>)> {
        items.sort_unstable();
        items.dedup();
        items.truncate(revived_proto::MAX_WEAPON_LOOK);
        let now = (weapon, items);
        if now != self.seen {
            (self.seen, self.seen_since) = (now, now_ms);
        }
        let due = self.sent.as_ref() != Some(&self.seen) || now_ms.saturating_sub(self.sent_ms) >= AGAIN_MS;
        if weapon == 0 || !due || now_ms.saturating_sub(self.seen_since) < LOOK_STABLE_MS {
            return None;
        }
        (self.sent, self.sent_ms) = (Some(self.seen.clone()), now_ms);
        self.sent.clone()
    }
}

/// An inventory item as read: where it is, its definition's hash and the bytes from its start.
pub struct RawItem {
    pub at: usize,
    pub hash: u32,
    pub bytes: Vec<u8>,
}

/// The items that belong to `weapon` (an item address): those that name its 16-byte key somewhere besides their own
/// key at `key_at`. An item allocated just before the weapon would "contain" the weapon's own key past its end:
/// that place doesn't count.
pub fn fitted_to(weapon: usize, key: [u8; 16], key_at: usize, items: &[RawItem]) -> Vec<u32> {
    if key == [0; 16] {
        return Vec::new();
    }
    let names = |i: &RawItem| (0..i.bytes.len().saturating_sub(15)).step_by(4).any(|o| i.bytes[o..o + 16] == key && o != key_at && i.at + o != weapon + key_at);
    items.iter().filter(|i| i.at != weapon && i.hash != 0 && names(i)).map(|i| i.hash).collect()
}

/// How another player's body is held while it stays put.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Posture {
    #[default]
    Stand,
    Duck,
    Cover,
    /// Using this scenario type.
    Sit(u32),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PostureIn {
    pub crouching: bool,
    pub in_cover: bool,
    pub aiming: bool,
    /// Jumping or climbing.
    pub airborne: bool,
    pub sitting: u32,
    pub speed: f32,
    /// This game can put a body in cover, and it stayed there when last tried at this spot.
    pub cover_works: bool,
    pub sit_works: bool,
}

/// A body is put in cover below this speed.
const COVER_BODY_SPEED: f32 = 2.0;

pub fn posture(i: PostureIn) -> Posture {
    if i.airborne || i.aiming {
        // The aim task (or the jump) needs the body; it can't aim out of a cover it was put in.
        return if i.crouching { Posture::Duck } else { Posture::Stand };
    }
    if i.sitting != 0 && i.sit_works && i.speed < 0.8 {
        return Posture::Sit(i.sitting);
    }
    // Still running there (or away): the usual walking tasks do that better than one cover task after another.
    match (i.in_cover && i.speed < COVER_BODY_SPEED, i.cover_works, i.crouching) {
        (true, true, _) => Posture::Cover,
        (true, false, _) | (_, _, true) => Posture::Duck, // behind a low wall, ducking comes closest
        _ => Posture::Stand,
    }
}

/// The unit vector of an aim (yaw as a heading, pitch up).
pub fn aim_dir([yaw, pitch]: [f32; 2]) -> [f32; 3] {
    [-yaw.sin() * pitch.cos(), yaw.cos() * pitch.cos(), pitch.sin()]
}

/// The aim task takes a place in the world: this far out, so a moving vehicle doesn't pass it at once.
const DRIVE_BY_FAR_M: f32 = 200.0;
/// (radians the gun is off, ms since the last task): either is worth starting the pose over.
const DRIVE_BY_TURNS: [(f32, u64); 2] = [(0.05, 800), (0.35, 250)];
const DRIVE_BY_AGAIN_MS: u64 = 3_000;

/// The place a body at `from` is told to aim at.
pub fn aim_place(from: [f32; 3], aim: [f32; 2]) -> [f32; 3] {
    let d = aim_dir(aim);
    std::array::from_fn(|i| from[i] + d[i] * DRIVE_BY_FAR_M)
}

/// Whether a body at `from` that aims out of a vehicle needs its aim task again: `last` = the place it was given
/// and how long ago. The vehicle moves, so the angle that counts is from where the body is now.
pub fn aim_again(last: Option<([f32; 3], u64)>, from: [f32; 3], aim: [f32; 2]) -> bool {
    let Some((at, ago_ms)) = last else { return true };
    let to: [f32; 3] = std::array::from_fn(|i| at[i] - from[i]);
    let len = to.iter().map(|c| c * c).sum::<f32>().sqrt();
    let dot = to.iter().zip(aim_dir(aim)).map(|(a, b)| a * b).sum::<f32>() / len.max(1e-3);
    let off = if len < 1.0 { std::f32::consts::PI } else { dot.clamp(-1.0, 1.0).acos() };
    ago_ms >= DRIVE_BY_AGAIN_MS || DRIVE_BY_TURNS.iter().any(|(turn, ms)| off > *turn && ago_ms >= *ms)
}

/// Whether a body told to take cover did: a task runs that didn't before. An empty list can't be read: trusted.
pub fn took_cover(before: &[u16], now: &[u16]) -> bool {
    now.is_empty() || now.iter().any(|t| !before.contains(t))
}

/// Where a body's bullet starts, from its root at the hips: on foot 0.5 m ahead and 0.2 m to the right at chest
/// height; from a seat far enough out to clear the door.
pub fn muzzle(at: [f32; 3], dir: [f32; 3], seated: bool) -> [f32; 3] {
    let len = dir[0].hypot(dir[1]).max(1e-3);
    let (fx, fy) = (dir[0] / len, dir[1] / len);
    let (ahead, right, up) = if seated { (1.3, 0.0, 0.4) } else { (0.5, 0.2, 0.45) };
    [at[0] + fx * ahead + fy * right, at[1] + fy * ahead - fx * right, at[2] + up]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(c: &mut CoverTrack, t: &mut u64, ms: u64, i: CoverIn<'_>) -> bool {
        let end = *t + ms;
        let mut r = false;
        while *t < end {
            *t += 50;
            r = c.update(*t, i);
        }
        r
    }

    #[test]
    fn cover_lasts_while_its_tasks_run() {
        let (mut c, mut t) = (CoverTrack::default(), 0);
        let walk = CoverIn { tasks: Some(&[1, 2]), speed: 1.5, ..Default::default() };
        assert!(!step(&mut c, &mut t, 500, walk));
        assert!(step(&mut c, &mut t, 500, CoverIn { asked: true, tasks: Some(&[1, 9]), speed: 4.0, ..Default::default() }), "running in");
        let still = CoverIn { tasks: Some(&[1, 9]), ..Default::default() };
        assert!(step(&mut c, &mut t, 60_000, still));
        assert!(step(&mut c, &mut t, 3_000, CoverIn { speed: 1.2, ..still }), "creeping along the wall");
        assert!(step(&mut c, &mut t, 2_000, CoverIn { asked: true, tasks: Some(&[1, 7]), ..Default::default() }), "aiming out of it");
        assert!(step(&mut c, &mut t, 200, CoverIn { tasks: Some(&[1]), ..Default::default() }), "a gap between two tasks");
        assert!(!step(&mut c, &mut t, 500, CoverIn { tasks: Some(&[1, 2]), ..Default::default() }), "stood up");
        // And again.
        assert!(step(&mut c, &mut t, 100, CoverIn { asked: true, tasks: Some(&[1, 9]), ..Default::default() }));
        assert!(!step(&mut c, &mut t, 50, CoverIn { out: true, tasks: Some(&[1, 9]), ..Default::default() }), "got in a car");
    }

    #[test]
    fn a_way_into_cover_that_was_called_off_is_no_cover() {
        for asked_ms in [100, 500, 1_000] {
            let (mut c, mut t) = (CoverTrack::default(), 0);
            step(&mut c, &mut t, 300, CoverIn { tasks: Some(&[1, 2]), ..Default::default() });
            assert!(step(&mut c, &mut t, asked_ms, CoverIn { asked: true, tasks: Some(&[1, 2]), ..Default::default() }));
            assert!(!step(&mut c, &mut t, 400, CoverIn { tasks: Some(&[1, 2]), ..Default::default() }), "{asked_ms}");
        }
    }

    #[test]
    fn cover_ends_by_walking_off_where_tasks_cannot_be_read() {
        for tasks in [None, Some(&[][..])] {
            let (mut c, mut t) = (CoverTrack::default(), 0);
            let still = CoverIn { tasks, ..Default::default() };
            step(&mut c, &mut t, 100, CoverIn { asked: true, ..still });
            assert!(step(&mut c, &mut t, 30_000, still));
            assert!(step(&mut c, &mut t, 300, CoverIn { speed: 2.2, ..still }));
            assert!(!step(&mut c, &mut t, 300, CoverIn { speed: 2.2, ..still }));
        }
    }

    #[test]
    fn a_seat_is_reported_once_stable_and_kept_alive() {
        let mut s = SitTrack::default();
        let mut said = Vec::new();
        for t in (0..25_000u64).step_by(50) {
            let now = if (1_000..1_100).contains(&t) || (2_000..23_000).contains(&t) { 5 } else { 0 };
            said.extend(s.update(t, now).map(|v| (t, v)));
        }
        assert_eq!(said, [(2_300, 5), (12_300, 5), (22_300, 5), (23_000, 0)], "a flicker says nothing");
    }

    #[test]
    fn a_scripts_scenario_is_left_to_the_script() {
        let mut s = SitTrack::default();
        s.script_started();
        for t in (0..5_000u64).step_by(50) {
            // The scenario takes 400 ms to start.
            assert_eq!(s.update(t, if t < 400 { 0 } else { 5 }), None);
        }
        assert!((5_000..7_000).step_by(50).all(|t| s.update(t, 0).is_none()));
        assert!((7_000..8_000).step_by(50).any(|t| s.update(t, 5) == Some(5)), "the player's own seat after it");
    }

    #[test]
    fn attachments_are_reported_when_they_or_the_weapon_change() {
        let mut l = LookTrack::default();
        let mut said = Vec::new();
        for t in (0..4_000u64).step_by(100) {
            let (w, i) = match t {
                0..1_000 => (7, vec![3, 1, 3]),
                1_000..1_200 => (8, vec![]), // passing through while scrolling
                1_200..2_000 => (7, vec![1, 3]),
                2_000..3_000 => (0, vec![]),
                _ => (8, vec![]),
            };
            said.extend(l.update(t, w, i).map(|v| (t, v)));
        }
        assert_eq!(said, [(500, (7, vec![1, 3])), (3_500, (8, vec![]))]);
        assert_eq!(l.update(13_600, 8, vec![]), Some((8, vec![])));
        l.joined();
        assert_eq!(l.update(13_700, 8, vec![]), Some((8, vec![])));
        let many: Vec<u32> = (1..40).collect();
        l.update(14_000, 9, many.clone());
        assert_eq!(l.update(14_600, 9, many).unwrap().1.len(), revived_proto::MAX_WEAPON_LOOK);
    }

    #[test]
    fn only_items_that_name_the_weapon_count_as_fitted() {
        let key: [u8; 16] = std::array::from_fn(|i| i as u8 + 1);
        let item = |at: usize, hash: u32, places: &[usize]| {
            let mut bytes = vec![0u8; 0xC0];
            for p in places {
                bytes[*p..*p + 16].copy_from_slice(&key);
            }
            RawItem { at, hash, bytes }
        };
        let items = [
            item(0x1000, 7, &[0x20]),       // the weapon itself
            item(0x2000, 11, &[0x50]),      // a scope
            item(0x3000, 12, &[0x64]),      // 4-byte aligned
            item(0x4000, 13, &[]),          // ammo
            item(0x1000 - 0x80, 14, &[0xA0]), // the weapon's own key, seen past this item's end
            item(0x5000, 15, &[0x20]),      // says it has the same key: not a parent
        ];
        assert_eq!(fitted_to(0x1000, key, 0x20, &items), [11, 12]);
        assert!(fitted_to(0x1000, [0; 16], 0x20, &items).is_empty());
    }

    #[test]
    fn postures() {
        let i = PostureIn { cover_works: true, sit_works: true, ..Default::default() };
        assert_eq!(posture(i), Posture::Stand);
        assert_eq!(posture(PostureIn { crouching: true, ..i }), Posture::Duck);
        assert_eq!(posture(PostureIn { in_cover: true, crouching: true, ..i }), Posture::Cover);
        assert_eq!(posture(PostureIn { in_cover: true, cover_works: false, ..i }), Posture::Duck);
        assert_eq!(posture(PostureIn { in_cover: true, aiming: true, ..i }), Posture::Stand);
        assert_eq!(posture(PostureIn { in_cover: true, speed: 4.0, ..i }), Posture::Stand, "still running there");
        assert_eq!(posture(PostureIn { sitting: 4, in_cover: true, ..i }), Posture::Sit(4));
        assert_eq!(posture(PostureIn { sitting: 4, speed: 1.4, ..i }), Posture::Stand, "walked off before the news came");
        assert_eq!(posture(PostureIn { sitting: 4, sit_works: false, ..i }), Posture::Stand);
        assert_eq!(posture(PostureIn { sitting: 4, airborne: true, ..i }), Posture::Stand);
    }

    #[test]
    fn an_aim_out_of_a_vehicle_is_given_again_only_when_it_turned() {
        let me = [100.0, 50.0, 10.0];
        let last = |aim, ago| Some((aim_place(me, aim), ago));
        assert!(aim_again(None, me, [0.0, 0.0]));
        assert!(!aim_again(last([0.0, 0.0], 1_000), me, [0.03, 0.0]));
        assert!(aim_again(last([0.0, 0.0], 1_000), me, [0.0, 0.08]));
        assert!(!aim_again(last([0.0, 0.0], 400), me, [0.0, 0.08]), "a small turn waits");
        assert!(aim_again(last([0.0, 0.0], 400), me, [1.0, 0.0]));
        assert!(!aim_again(last([0.0, 0.0], 100), me, [1.0, 0.0]));
        assert!(aim_again(last([0.0, 0.0], 3_000), me, [0.0, 0.0]));
        let pi = std::f32::consts::PI;
        assert!(!aim_again(last([pi - 0.01, 0.0], 1_000), me, [-pi + 0.01, 0.0]), "across the wrap");
        // The car drove on: 40 m sideways the old place is 11 degrees off; past the place it is behind.
        assert!(aim_again(last([0.0, 0.0], 1_000), [140.0, 50.0, 10.0], [0.0, 0.0]));
        assert!(aim_again(last([0.0, 0.0], 300), [100.0, 260.0, 10.0], [0.0, 0.0]));
        assert!(aim_again(last([0.0, 0.0], 300), [100.0, 250.0, 10.0], [0.0, 0.0]), "on the place itself");
    }

    #[test]
    fn a_body_took_cover_when_a_new_task_runs() {
        assert!(took_cover(&[1, 2], &[1, 9]));
        assert!(!took_cover(&[1, 2], &[2]));
        assert!(took_cover(&[], &[]), "can't be read");
    }

    #[test]
    fn bullets_start_outside_the_body_or_the_door() {
        let m = muzzle([10.0, 20.0, 1.0], [0.0, 5.0, 0.0], false);
        assert!((m[0] - 10.2).abs() < 1e-5 && (m[1] - 20.5).abs() < 1e-5 && (m[2] - 1.45).abs() < 1e-5, "{m:?}");
        let m = muzzle([10.0, 20.0, 1.0], [-2.0, 0.0, 0.0], true);
        assert!((m[0] - 8.7).abs() < 1e-5 && (m[1] - 20.0).abs() < 1e-5);
        assert!(muzzle([0.0; 3], [0.0, 0.0, -1.0], true).iter().all(|c| c.is_finite()));
        let d = aim_dir([std::f32::consts::FRAC_PI_2, 0.0]);
        assert!((d[0] + 1.0).abs() < 1e-6, "west is +90 degrees");
    }
}
