//! Audio submixes: buses voices go through on their way to the speakers, with effects, connections and a volume for each
//! ear. Written from FiveM's public voice documentation and native reference (`CreateAudioSubmix`,
//! `SetAudioSubmixEffectRadioFx`, `AddAudioSubmixOutput`, `SetAudioSubmixOutputVolumes`, `MumbleSetSubmixForServerId`).
//!
//! [`Submixes`] is what scripts set, part of [`crate::control::ControlState`]. [`Buses`] is the sound: the mixer's own,
//! so filters keep their state between frames and run without the controls' lock.

use std::collections::{BTreeMap, BTreeSet};

use crate::{FRAME, SAMPLE_RATE};

/// The game's master submix, and the one its effects play through: here both are simply the speakers.
pub const MASTER: i32 = 0;
pub const GAME_EFFECTS: i32 = 1;
/// Ids scripts' submixes get.
const FIRST: i32 = 8;
pub const MAX_SUBMIXES: usize = 64;
pub const MAX_PER_RESOURCE: usize = 16;
/// Effect slots and outputs a submix has.
pub const MAX_SLOTS: usize = 4;
pub const MAX_OUTPUTS: usize = 4;

/// The radio effect. The voice is cut to `low`..`high` Hz, overdriven, ring modulated and cut again to
/// `out_low`..`out_high`. FiveM names these numbers and says no more, so what `fudge` does and the defaults are SixM's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadioFx {
    pub enabled: bool,
    pub low: f32,
    pub high: f32,
    /// Overdrive: 0 is none.
    pub fudge: f32,
    pub mod_freq: f32,
    /// 0 no ring modulation, 1 nothing else.
    pub mod_mix: f32,
    pub out_low: f32,
    pub out_high: f32,
}

impl RadioFx {
    /// A handheld radio.
    pub const PRESET: RadioFx = RadioFx { enabled: true, low: 300.0, high: 3400.0, fudge: 0.5, mod_freq: 0.0, mod_mix: 0.0, out_low: 200.0, out_high: 5000.0 };
}

/// What `SetAudioSubmixEffectParamInt` and `...Float` can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    Enabled,
    Default,
    Low,
    High,
    Fudge,
    ModFreq,
    ModMix,
    OutLow,
    OutHigh,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Output {
    pub to: i32,
    /// Left and right ear.
    pub volume: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Submix {
    pub name: String,
    /// Resources that asked for it by name; it goes with the last of them.
    owners: BTreeSet<String>,
    pub effects: [Option<RadioFx>; MAX_SLOTS],
    pub outputs: Vec<Output>,
    /// Each output's volume, also set before the output is there: scripts do that in either order.
    volumes: [[f32; 2]; MAX_OUTPUTS],
}

impl Default for Submix {
    fn default() -> Self {
        Submix { name: String::new(), owners: BTreeSet::new(), effects: Default::default(), outputs: Vec::new(), volumes: [[1.0; 2]; MAX_OUTPUTS] }
    }
}

/// What scripts have set up.
#[derive(Clone, Debug, Default)]
pub struct Submixes {
    made: i32,
    list: BTreeMap<i32, Submix>,
    /// Player -> (submix, the resource that chose it).
    players: BTreeMap<u8, (i32, String)>,
    /// For players without one of their own.
    everyone: Option<(i32, String)>,
    version: u64,
}

impl Submixes {
    /// The submix called `name`, made if there is none; `None` past the limits.
    pub fn create(&mut self, name: &str, resource: &str) -> Option<i32> {
        let known = self.list.iter().find(|(_, s)| s.name == name).map(|(id, _)| *id);
        if !known.is_some_and(|id| self.list[&id].owners.contains(resource)) {
            let theirs = self.list.values().filter(|s| s.owners.contains(resource)).count();
            if theirs >= MAX_PER_RESOURCE || (known.is_none() && self.list.len() >= MAX_SUBMIXES) {
                return None;
            }
        }
        let id = known.unwrap_or_else(|| {
            self.made += 1;
            FIRST + self.made - 1
        });
        let s = self.list.entry(id).or_default();
        s.name = name.to_string();
        s.owners.insert(resource.to_string());
        self.version += 1;
        Some(id)
    }

    /// A new session: nothing is left. Ids go on, so that an old one never means a new submix.
    pub fn clear(&mut self) {
        *self = Submixes { made: self.made, version: self.version + 1, ..Default::default() };
    }

    pub fn get(&self, id: i32) -> Option<&Submix> {
        self.list.get(&id)
    }

    /// Puts a radio effect, still off, into a slot.
    pub fn radio(&mut self, id: i32, slot: usize) -> Result<(), &'static str> {
        let e = self.slot(id, slot)?;
        *e = Some(RadioFx { enabled: false, ..RadioFx::PRESET });
        self.version += 1;
        Ok(())
    }

    fn slot(&mut self, id: i32, slot: usize) -> Result<&mut Option<RadioFx>, &'static str> {
        let s = self.list.get_mut(&id).ok_or("there is no such submix")?;
        s.effects.get_mut(slot).ok_or("a submix has effect slots 0 to 3")
    }

    pub fn param(&mut self, id: i32, slot: usize, p: Param, v: f32) -> Result<(), &'static str> {
        let fx = self.slot(id, slot)?.as_mut().ok_or("there is no effect in that slot")?;
        if !v.is_finite() {
            return Err("the value must be a finite number");
        }
        let hz = v.clamp(0.0, 20_000.0);
        match p {
            Param::Enabled => fx.enabled = v != 0.0,
            Param::Default if v != 0.0 => *fx = RadioFx::PRESET,
            Param::Default => {}
            Param::Low => fx.low = hz,
            Param::High => fx.high = hz,
            Param::Fudge => fx.fudge = v.clamp(0.0, 10.0),
            Param::ModFreq => fx.mod_freq = hz,
            Param::ModMix => fx.mod_mix = v.clamp(0.0, 1.0),
            Param::OutLow => fx.out_low = hz,
            Param::OutHigh => fx.out_high = hz,
        }
        self.version += 1;
        Ok(())
    }

    /// Connects `id` to the speakers or another submix. Connecting twice changes nothing.
    pub fn connect(&mut self, id: i32, to: i32) -> Result<(), &'static str> {
        let known = |x| self.list.contains_key(&x);
        if !known(id) || !(known(to) || (MASTER..=GAME_EFFECTS).contains(&to)) {
            return Err("there is no such submix");
        }
        if to == id || self.reaches(to, id) {
            return Err("that would lead the sound back into itself");
        }
        let s = self.list.get_mut(&id).expect("checked");
        if s.outputs.iter().any(|o| o.to == to) {
            return Ok(());
        }
        if s.outputs.len() >= MAX_OUTPUTS {
            return Err("a submix has at most 4 outputs");
        }
        s.outputs.push(Output { to, volume: s.volumes[s.outputs.len()] });
        self.version += 1;
        Ok(())
    }

    fn reaches(&self, from: i32, to: i32) -> bool {
        let (mut open, mut seen) = (vec![from], BTreeSet::new());
        while let Some(x) = open.pop() {
            if x == to {
                return true;
            }
            if seen.insert(x) {
                open.extend(self.list.get(&x).into_iter().flat_map(|s| s.outputs.iter().map(|o| o.to)));
            }
        }
        false
    }

    pub fn volumes(&mut self, id: i32, output: usize, volume: [f32; 2]) -> Result<(), &'static str> {
        let s = self.list.get_mut(&id).ok_or("there is no such submix")?;
        let volume = volume.map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 });
        *s.volumes.get_mut(output).ok_or("a submix has outputs 0 to 3")? = volume;
        if let Some(o) = s.outputs.get_mut(output) {
            o.volume = volume;
        }
        self.version += 1;
        Ok(())
    }

    /// Sends `player`'s voice through `id`; a negative one ends that. `false`: there is no such submix.
    pub fn set_player(&mut self, player: u8, id: i32, resource: &str) -> bool {
        if id < 0 {
            self.players.remove(&player);
            return true;
        }
        let ok = self.may_play(id);
        if ok {
            self.players.insert(player, (id, resource.to_string()));
        }
        ok
    }

    /// The same for everyone who has none of their own, players who join later too.
    pub fn set_everyone(&mut self, id: i32, resource: &str) -> bool {
        if id < 0 {
            self.everyone = None;
            return true;
        }
        let ok = self.may_play(id);
        if ok {
            self.everyone = Some((id, resource.to_string()));
        }
        ok
    }

    fn may_play(&self, id: i32) -> bool {
        id <= GAME_EFFECTS || self.list.contains_key(&id)
    }

    /// Where `player`'s voice goes: a submix, or straight to the speakers.
    pub fn of(&self, player: u8) -> Option<i32> {
        self.players.get(&player).or(self.everyone.as_ref()).map(|(id, _)| *id).filter(|id| self.list.contains_key(id))
    }

    /// A player left: the next one with the id starts without.
    pub fn player_left(&mut self, player: u8) {
        self.players.remove(&player);
    }

    /// A resource stopped: its choices go, and the submixes nobody else asked for. How many those were.
    pub fn forget(&mut self, resource: &str) -> usize {
        self.players.retain(|_, (_, r)| r != resource);
        self.everyone.take_if(|(_, r)| r == resource);
        let before = self.list.len();
        self.list.retain(|_, s| !s.owners.remove(resource) || !s.owners.is_empty());
        let list = &self.list;
        let live = |id: i32| id <= GAME_EFFECTS || list.contains_key(&id);
        self.players.retain(|_, (id, _)| live(*id));
        self.everyone.take_if(|(id, _)| !live(*id));
        let gone = before - self.list.len();
        let left: BTreeSet<i32> = self.list.keys().copied().collect();
        for s in self.list.values_mut() {
            s.outputs.retain(|o| o.to <= GAME_EFFECTS || left.contains(&o.to));
        }
        self.version += 1;
        gone
    }

    /// The submixes in an order where each comes before those it leads to.
    fn order(&self) -> Vec<i32> {
        fn visit(list: &BTreeMap<i32, Submix>, id: i32, seen: &mut BTreeSet<i32>, out: &mut Vec<i32>) {
            let Some(s) = list.get(&id).filter(|_| seen.insert(id)) else { return };
            for o in &s.outputs {
                visit(list, o.to, seen, out);
            }
            out.push(id);
        }
        let (mut seen, mut out) = (BTreeSet::new(), Vec::new());
        for id in self.list.keys() {
            visit(&self.list, *id, &mut seen, &mut out);
        }
        out.reverse();
        out
    }
}

/// A second-order filter section (Robert Bristow-Johnson's audio EQ cookbook), transposed direct form II.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
}

impl Biquad {
    fn new(high_pass: bool, hz: f32, q: f32) -> Self {
        let w = std::f32::consts::TAU * hz / SAMPLE_RATE as f32;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let (edge, mid) = if high_pass { ((1.0 + cos) / 2.0, -(1.0 + cos)) } else { ((1.0 - cos) / 2.0, 1.0 - cos) };
        Biquad { b: [edge / a0, mid / a0, edge / a0], a: [-2.0 * cos / a0, (1.0 - alpha) / a0] }
    }

    fn run(&self, s: &mut [f32; 2], x: f32) -> f32 {
        let y = self.b[0] * x + s[0];
        s[0] = self.b[1] * x - self.a[0] * y + s[1];
        s[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Butterworth sections for a fourth-order edge, and for a second-order one.
const STEEP: [f32; 2] = [0.541_196_1, 1.306_563];
const SOFT: [f32; 1] = [std::f32::consts::FRAC_1_SQRT_2];
/// An edge beyond these cuts nothing one can hear, and isn't run.
const LOWEST: f32 = 20.0;
const HIGHEST: f32 = 19_000.0;

/// An effect ready to run.
#[derive(Clone, Debug)]
struct Fx {
    band: Vec<Biquad>,
    drive: f32,
    mod_step: f32,
    mod_mix: f32,
    out: Vec<Biquad>,
}

/// What an effect remembers between samples: at most 4 sections in and 2 out.
#[derive(Clone, Copy, Debug, Default)]
struct Memory {
    band: [[f32; 2]; 4],
    out: [[f32; 2]; 2],
    phase: f32,
}

impl Fx {
    fn new(r: &RadioFx) -> Self {
        let band = |low: f32, high: f32, q: &[f32]| {
            let mut v = Vec::new();
            if low > LOWEST {
                v.extend(q.iter().map(|q| Biquad::new(true, low, *q)));
            }
            if high < HIGHEST {
                v.extend(q.iter().map(|q| Biquad::new(false, high.max(LOWEST), *q)));
            }
            v
        };
        Fx {
            band: band(r.low, r.high, &STEEP),
            drive: 1.0 + 4.0 * r.fudge,
            mod_step: r.mod_freq / SAMPLE_RATE as f32,
            mod_mix: r.mod_mix,
            out: band(r.out_low, r.out_high, &SOFT),
        }
    }

    fn run(&self, m: &mut Memory, mut x: f32) -> f32 {
        for (f, s) in self.band.iter().zip(&mut m.band) {
            x = f.run(s, x);
        }
        if self.drive > 1.0 {
            x = (x * self.drive).tanh() / self.drive.sqrt();
        }
        if self.mod_mix > 0.0 {
            x *= 1.0 - self.mod_mix + self.mod_mix * (m.phase * std::f32::consts::TAU).sin();
            m.phase = (m.phase + self.mod_step).fract();
        }
        for (f, s) in self.out.iter().zip(&mut m.out) {
            x = f.run(s, x);
        }
        x
    }
}

/// Frames a bus goes on after the last voice, for its filters to ring out.
const TAIL: u8 = 5;

struct Bus {
    sound: Box<[[f32; 2]; FRAME]>,
    /// The two ears differ; else only the left is worked out.
    wide: bool,
    left: u8,
    memory: [[Memory; 2]; MAX_SLOTS],
}

impl Default for Bus {
    fn default() -> Self {
        Bus { sound: Box::new([[0.0; 2]; FRAME]), wide: false, left: 0, memory: Default::default() }
    }
}

impl Bus {
    fn add(&mut self, from: &[[f32; 2]; FRAME], volume: [f32; 2], wide: bool) {
        self.left = TAIL;
        self.wide |= wide || volume[0] != volume[1];
        for (o, s) in self.sound.iter_mut().zip(from) {
            o[0] += s[0] * volume[0];
            o[1] += s[1] * volume[1];
        }
    }
}

/// The mixer's side: the sound in each submix.
#[derive(Default)]
pub struct Buses {
    version: Option<u64>,
    /// In running order: the submix, its effects by slot, its outputs.
    plan: Vec<(i32, [Option<Fx>; MAX_SLOTS], Vec<Output>)>,
    buses: BTreeMap<i32, Bus>,
}

impl Buses {
    /// Takes over what scripts changed since the last frame.
    pub fn update(&mut self, set: &Submixes) {
        if self.version == Some(set.version) {
            return;
        }
        self.version = Some(set.version);
        self.plan = set
            .order()
            .into_iter()
            .map(|id| {
                let s = &set.list[&id];
                (id, s.effects.each_ref().map(|e| e.as_ref().filter(|e| e.enabled).map(Fx::new)), s.outputs.clone())
            })
            .collect();
        self.buses.retain(|id, _| set.list.contains_key(id));
    }

    /// A voice into submix `id`.
    pub fn feed(&mut self, id: i32, voice: &[f32; FRAME], gain: f32) {
        let bus = self.buses.entry(id).or_default();
        bus.left = TAIL;
        for (o, v) in bus.sound.iter_mut().zip(voice) {
            let v = v * gain;
            o[0] += v;
            o[1] += v;
        }
    }

    /// Runs every submix with sound in it and adds what reaches the speakers to `out`.
    pub fn run(&mut self, out: &mut [[f32; 2]; FRAME]) {
        for (id, effects, outputs) in &self.plan {
            // Taken out while it runs, so that it can write into the others.
            let Some(mut bus) = self.buses.remove(id) else { continue };
            for (fx, memory) in effects.iter().zip(&mut bus.memory) {
                let Some(fx) = fx else { continue };
                for s in bus.sound.iter_mut() {
                    s[0] = fx.run(&mut memory[0], s[0]);
                    s[1] = if bus.wide { fx.run(&mut memory[1], s[1]) } else { s[0] };
                }
                if !bus.wide {
                    memory[1] = memory[0];
                }
            }
            for o in outputs {
                if o.to <= GAME_EFFECTS {
                    for (o_s, s) in out.iter_mut().zip(bus.sound.iter()) {
                        o_s[0] += s[0] * o.volume[0];
                        o_s[1] += s[1] * o.volume[1];
                    }
                } else {
                    self.buses.entry(o.to).or_default().add(&bus.sound, o.volume, bus.wide);
                }
            }
            bus.left = bus.left.saturating_sub(1);
            if bus.left > 0 {
                bus.sound.fill([0.0; 2]);
                self.buses.insert(*id, bus);
            }
        }
    }

    /// Silence at once: what is held belongs to the last session.
    pub fn clear(&mut self) {
        self.buses.clear();
    }

    /// Submixes with sound in them.
    pub fn busy(&self) -> usize {
        self.buses.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_owners_and_limits() {
        let mut s = Submixes::default();
        let a = s.create("radio", "one").unwrap();
        assert!(a > GAME_EFFECTS);
        assert_eq!((s.create("radio", "two"), s.create("radio", "one")), (Some(a), Some(a)), "one submix a name");
        assert!(s.connect(a, MASTER).is_ok() && s.set_player(3, a, "one") && s.set_everyone(a, "two"));
        // Its first resource stops: what that one chose goes, the submix stays for the other.
        assert_eq!(s.forget("one"), 0);
        assert_eq!((s.of(3), s.of(4)), (Some(a), Some(a)), "3 has the choice for everyone now");
        assert_eq!(s.forget("two"), 1);
        assert!(s.get(a).is_none() && s.of(3).is_none());
        for i in 0..MAX_PER_RESOURCE {
            assert!(s.create(&format!("m{i}"), "one").is_some());
        }
        assert_eq!(s.create("more", "one"), None);
        assert_ne!(s.create("more", "two"), Some(a), "ids aren't used again");
        assert!(!s.set_player(3, 999, "one"));
    }

    #[test]
    fn connections_make_no_circle() {
        let mut s = Submixes::default();
        let [a, b, c] = ["a", "b", "c"].map(|n| s.create(n, "r").unwrap());
        assert!(s.connect(c, b).is_ok() && s.connect(b, a).is_ok() && s.connect(a, GAME_EFFECTS).is_ok());
        assert!(s.connect(a, c).is_err() && s.connect(a, a).is_err() && s.connect(a, 999).is_err());
        assert_eq!(s.order(), [c, b, a]);
        assert!(s.connect(a, GAME_EFFECTS).is_ok());
        assert_eq!(s.get(a).unwrap().outputs.len(), 1);
        assert!(s.volumes(a, 4, [1.0; 2]).is_err() && s.volumes(a, 0, [f32::NAN, 7.0]).is_ok());
        assert_eq!(s.get(a).unwrap().outputs[0].volume, [1.0; 2]);
    }

    #[test]
    fn effects_are_off_until_enabled_and_take_only_their_slots() {
        let mut s = Submixes::default();
        let a = s.create("a", "r").unwrap();
        assert!(s.param(a, 0, Param::Low, 1.0).is_err(), "no effect there");
        assert!(s.radio(a, MAX_SLOTS).is_err() && s.radio(a, 1).is_ok());
        assert!(!s.get(a).unwrap().effects[1].unwrap().enabled);
        s.param(a, 1, Param::Default, 1.0).unwrap();
        s.param(a, 1, Param::Low, -5.0).unwrap();
        s.param(a, 1, Param::High, 1e9).unwrap();
        assert!(s.param(a, 1, Param::High, f32::NAN).is_err());
        assert_eq!(s.get(a).unwrap().effects[1], Some(RadioFx { low: 0.0, high: 20_000.0, ..RadioFx::PRESET }));
    }

    /// Whatever numbers a script sets, the sound stays finite and ends.
    #[test]
    fn no_setting_makes_it_blow_up() {
        for (low, high) in [(0.0, 20_000.0), (20_000.0, 0.0), (18_999.0, 21.0), (3000.0, 3000.0)] {
            let mut s = Submixes::default();
            let a = s.create("a", "r").unwrap();
            for slot in 0..MAX_SLOTS {
                s.radio(a, slot).unwrap();
                for (p, v) in [(Param::Enabled, 1.0), (Param::Low, low), (Param::High, high), (Param::OutLow, low), (Param::OutHigh, high), (Param::Fudge, 1e9), (Param::ModMix, 9.0), (Param::ModFreq, 1e9)] {
                    s.param(a, slot, p, v).unwrap();
                }
            }
            s.connect(a, MASTER).unwrap();
            let mut b = Buses::default();
            b.update(&s);
            let loud: [f32; FRAME] = std::array::from_fn(|i| if i % 7 < 3 { 4.0 } else { -4.0 });
            for frame in 0..60 {
                let mut out = [[0.0; 2]; FRAME];
                if frame < 40 {
                    b.feed(a, &loud, 4.0);
                }
                b.run(&mut out);
                assert!(out.iter().flatten().all(|x| x.is_finite() && x.abs() < 50.0), "{low} {high}");
            }
            assert_eq!(b.busy(), 0);
        }
    }

    /// Common voice scripts set the volumes first.
    #[test]
    fn volumes_may_come_before_the_output() {
        let mut s = Submixes::default();
        let id = s.create("radio", "a").unwrap();
        s.volumes(id, 0, [1.0, 0.25]).unwrap();
        s.connect(id, MASTER).unwrap();
        assert_eq!(s.get(id).unwrap().outputs, [Output { to: MASTER, volume: [1.0, 0.25] }]);
    }
}
