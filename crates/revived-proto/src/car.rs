//! SixM v0.2 (protocol 38): how a car is, beyond where it is (docs/protocol.md "Cars").
//!
//! A network vehicle has a [`Condition`] (locks, doors, windows, tyres, health, dirt, fuel), the parts fitted to it, a
//! [`Plate`] and dents. Its owner reports them under its epoch, the server keeps the newest and tells everyone else,
//! late joiners and new owners included. A script on the server changes them with a [`Change`], which its owner carries
//! out; each raises the car's revision, and a report from before it is refused.
//!
//! The dents' limits and what a dent is made of follow VI:MP's vehicle deformation (GPL-3.0-or-later, commit 20f8e410,
//! `client/dentpacket.h`); the wire format is SixM's own.

use crate::codec::{Error, Reader, Result, Writer};
use crate::NetId;

/// Healths go from 0 to this.
pub const FULL: u16 = 1000;
/// [`Condition::dirt`] of a car as dirty as they get (FiveM's 15.0), and the value that says nothing about it.
pub const MAX_DIRT: u8 = 150;
pub const DIRT_UNKNOWN: u8 = u8::MAX;
/// [`Condition::fuel`] when nobody said.
pub const FUEL_UNKNOWN: u16 = u16::MAX;
/// The highest door lock status taken (FiveM documents 0 to 10).
pub const MAX_LOCK: u8 = 15;
/// Doors, windows and tyres are numbered below this.
pub const PARTS: u8 = 8;

/// [`Condition::bits`].
pub mod car_bits {
    /// Its tyres can't burst (`SetVehicleTyresCanBurst(vehicle, false)`).
    pub const TYRES_PROOF: u8 = 1;
    pub const ALL: u8 = 1;
}

/// What of a [`Condition`] a [`Change::All`] is about.
pub mod field {
    pub const LOCK: u16 = 1;
    pub const DOORS_OPEN: u16 = 1 << 1;
    pub const DOORS_BROKEN: u16 = 1 << 2;
    pub const TYRES: u16 = 1 << 3;
    pub const WINDOWS_GONE: u16 = 1 << 4;
    pub const WINDOWS_DOWN: u16 = 1 << 5;
    pub const BITS: u16 = 1 << 6;
    pub const DIRT: u16 = 1 << 7;
    pub const BODY: u16 = 1 << 8;
    pub const ENGINE: u16 = 1 << 9;
    pub const TANK: u16 = 1 << 10;
    pub const FUEL: u16 = 1 << 11;
    pub const CAPACITY: u16 = 1 << 12;
    pub const ALL: u16 = (1 << 13) - 1;
}

/// A car's locks, damage and fuel. In the masks, bit n is door, window or tyre n.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Condition {
    /// FiveM's door lock status: 0 none, 1 unlocked, 2 locked, ...
    pub lock: u8,
    pub doors_open: u8,
    pub doors_broken: u8,
    pub tyres: u8,
    pub windows_gone: u8,
    pub windows_down: u8,
    pub bits: u8,
    /// Tenths of FiveM's 0..15.
    pub dirt: u8,
    /// 0 to [`FULL`].
    pub body: u16,
    pub engine: u16,
    pub tank: u16,
    /// Thousandths of a full tank.
    pub fuel: u16,
    /// What the tank holds, in decilitres; 0: not known, or it has none.
    pub capacity: u16,
}

impl Default for Condition {
    /// Undamaged and shut. Of its dirt and fuel it says nothing.
    fn default() -> Self {
        Condition {
            lock: 0,
            doors_open: 0,
            doors_broken: 0,
            tyres: 0,
            windows_gone: 0,
            windows_down: 0,
            bits: 0,
            dirt: DIRT_UNKNOWN,
            body: FULL,
            engine: FULL,
            tank: FULL,
            fuel: FUEL_UNKNOWN,
            capacity: 0,
        }
    }
}

impl Condition {
    pub const LEN: usize = 18;

    pub fn encode(&self, w: &mut Writer) {
        w.bytes(&[self.lock, self.doors_open, self.doors_broken, self.tyres, self.windows_gone, self.windows_down, self.bits, self.dirt]);
        [self.body, self.engine, self.tank, self.fuel, self.capacity].into_iter().for_each(|v| w.u16(v));
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        let [lock, doors_open, doors_broken, tyres, windows_gone, windows_down, bits, dirt] = r.array()?;
        let c = Condition {
            lock,
            doors_open,
            doors_broken,
            tyres,
            windows_gone,
            windows_down,
            bits,
            dirt,
            body: r.u16()?,
            engine: r.u16()?,
            tank: r.u16()?,
            fuel: r.u16()?,
            capacity: r.u16()?,
        };
        c.is_valid().then_some(c).ok_or(Error::BadValue("car condition"))
    }

    /// As it travels, for storing.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer::default();
        self.encode(&mut w);
        w.buf
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        Self::decode(&mut Reader::new(b)).ok().filter(|_| b.len() == Self::LEN)
    }

    pub fn is_valid(&self) -> bool {
        self.lock <= MAX_LOCK
            && self.bits & !car_bits::ALL == 0
            && (self.dirt <= MAX_DIRT || self.dirt == DIRT_UNKNOWN)
            && [self.body, self.engine, self.tank].iter().all(|h| *h <= FULL)
            && (self.fuel <= FULL || self.fuel == FUEL_UNKNOWN)
    }

    /// Repaired: whole, shut and undamaged, with the locks, dirt and fuel it had.
    pub fn fixed(&self) -> Self {
        Condition { lock: self.lock, windows_down: self.windows_down, bits: self.bits, dirt: self.dirt, fuel: self.fuel, capacity: self.capacity, ..Default::default() }
    }

    /// Whether going from `had` to this takes a repair: something broken is whole again.
    pub fn heals(&self, had: &Self) -> bool {
        (had.doors_broken & !self.doors_broken) | (had.windows_gone & !self.windows_gone) != 0
    }

    /// What has to be done to a car that is as `had` says to make it this.
    pub fn changes_from(&self, had: &Self) -> Vec<Change> {
        let mut out = Vec::new();
        let mut had = *had;
        // Broken parts only come back with a repair, and a car with no damage left has no scratches either. An open door
        // is no damage.
        if self.heals(&had) || *self == self.fixed() && (Condition { doors_open: 0, ..had }) != had.fixed() {
            out.push(Change::Fix);
            had = had.fixed();
        }
        if self.lock != had.lock {
            out.push(Change::Lock(self.lock));
        }
        if self.bits != had.bits {
            out.push(Change::TyresProof(self.bits & car_bits::TYRES_PROOF != 0));
        }
        for i in 0..PARTS {
            let news = |now: u8, before: u8| ((now ^ before) >> i & 1 != 0).then_some(now >> i & 1 != 0);
            if news(self.doors_broken, had.doors_broken).is_some() {
                out.push(Change::DoorBroken(i));
            } else if let Some(on) = news(self.doors_open, had.doors_open).filter(|_| self.doors_broken >> i & 1 == 0) {
                out.push(Change::DoorOpen(i, on));
            }
            if news(self.windows_gone, had.windows_gone).is_some() {
                out.push(Change::WindowGone(i));
            } else if let Some(on) = news(self.windows_down, had.windows_down).filter(|_| self.windows_gone >> i & 1 == 0) {
                out.push(Change::WindowDown(i, on));
            }
            out.extend(news(self.tyres, had.tyres).map(|on| Change::Tyre(i, on)));
        }
        // Last: breaking parts may cost health.
        out.extend((self.body != had.body).then_some(Change::Body(self.body)));
        out.extend((self.engine != had.engine).then_some(Change::Engine(self.engine)));
        out.extend((self.tank != had.tank).then_some(Change::Tank(self.tank)));
        out.extend((self.dirt != had.dirt && self.dirt != DIRT_UNKNOWN).then_some(Change::Dirt(self.dirt)));
        out.extend((self.fuel != had.fuel && self.fuel != FUEL_UNKNOWN).then_some(Change::Fuel(self.fuel)));
        out
    }

    /// This, with what it doesn't know as `said` has it.
    pub fn or(&self, said: &Self) -> Self {
        Condition {
            dirt: if self.dirt == DIRT_UNKNOWN { said.dirt } else { self.dirt },
            fuel: if self.fuel == FUEL_UNKNOWN { said.fuel } else { self.fuel },
            capacity: if self.capacity == 0 { said.capacity } else { self.capacity },
            ..*self
        }
    }

    /// Whether the difference from `said` is worth telling: a game's healths wobble, and dirt and fuel change all the
    /// time.
    pub fn differs(&self, said: &Self) -> bool {
        let apart = |a: u16, b: u16, by: u16| a.abs_diff(b) >= by || (a == 0) != (b == 0) || (a == FULL) != (b == FULL) && a.abs_diff(b) > 2;
        let level = |a: u16, b: u16, unknown: u16, by: u16| (a == unknown) != (b == unknown) || a != unknown && (a.abs_diff(b) >= by || (a == 0) != (b == 0));
        (self.lock, self.doors_open, self.doors_broken, self.tyres, self.windows_gone, self.windows_down, self.bits, self.capacity)
            != (said.lock, said.doors_open, said.doors_broken, said.tyres, said.windows_gone, said.windows_down, said.bits, said.capacity)
            || apart(self.body, said.body, 20)
            || apart(self.engine, said.engine, 20)
            || apart(self.tank, said.tank, 20)
            || level(self.dirt.into(), said.dirt.into(), DIRT_UNKNOWN.into(), 10)
            || level(self.fuel, said.fuel, FUEL_UNKNOWN, 10)
    }
}

/// One thing a script does to a car's [`Condition`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Lock(u8),
    DoorOpen(u8, bool),
    DoorBroken(u8),
    WindowGone(u8),
    WindowDown(u8, bool),
    /// Burst, or whole again.
    Tyre(u8, bool),
    TyresProof(bool),
    Body(u16),
    Engine(u16),
    Tank(u16),
    Dirt(u8),
    Fuel(u16),
    /// `SetVehicleFixed`: [`Condition::fixed`], and no dents.
    Fix,
    /// Several at once (`SixM.SetVehicleProperties`): those that the [`field`] bits name.
    All(Condition, u16),
}

impl Change {
    fn parts(&self) -> (u8, u8, u16) {
        match *self {
            Change::Lock(v) => (0, 0, v.into()),
            Change::DoorOpen(i, on) => (1, i, on.into()),
            Change::DoorBroken(i) => (2, i, 0),
            Change::WindowGone(i) => (3, i, 0),
            Change::WindowDown(i, on) => (4, i, on.into()),
            Change::Tyre(i, on) => (5, i, on.into()),
            Change::TyresProof(on) => (6, 0, on.into()),
            Change::Body(v) => (7, 0, v),
            Change::Engine(v) => (8, 0, v),
            Change::Tank(v) => (9, 0, v),
            Change::Dirt(v) => (10, 0, v.into()),
            Change::Fuel(v) => (11, 0, v),
            Change::Fix => (12, 0, 0),
            Change::All(_, fields) => (13, 0, fields),
        }
    }

    pub fn encode(&self, w: &mut Writer) {
        let (what, index, value) = self.parts();
        w.u8(what);
        w.u8(index);
        w.u16(value);
        if let Change::All(c, _) = self {
            c.encode(w);
        }
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        let (what, i, v) = (r.u8()?, r.u8()?, r.u16()?);
        let byte = u8::try_from(v).map_err(|_| Error::BadValue("car change"));
        let on = v != 0;
        let c = match what {
            0 => Change::Lock(byte?),
            1 => Change::DoorOpen(i, on),
            2 => Change::DoorBroken(i),
            3 => Change::WindowGone(i),
            4 => Change::WindowDown(i, on),
            5 => Change::Tyre(i, on),
            6 => Change::TyresProof(on),
            7 => Change::Body(v),
            8 => Change::Engine(v),
            9 => Change::Tank(v),
            10 => Change::Dirt(byte?),
            11 => Change::Fuel(v),
            12 => Change::Fix,
            13 => Change::All(Condition::decode(r)?, v),
            _ => return Err(Error::BadValue("car change")),
        };
        c.is_valid().then_some(c).ok_or(Error::BadValue("car change"))
    }

    pub fn is_valid(&self) -> bool {
        match *self {
            Change::DoorOpen(i, _) | Change::DoorBroken(i) | Change::WindowGone(i) | Change::WindowDown(i, _) | Change::Tyre(i, _) => i < PARTS,
            Change::Lock(v) => v <= MAX_LOCK,
            Change::Body(v) | Change::Engine(v) | Change::Tank(v) | Change::Fuel(v) => v <= FULL,
            Change::Dirt(v) => v <= MAX_DIRT,
            Change::All(c, fields) => c.is_valid() && fields & !field::ALL == 0,
            Change::TyresProof(_) | Change::Fix => true,
        }
    }

    /// `c` with this done to it.
    pub fn apply(&self, c: &Condition) -> Condition {
        let mut c = *c;
        let set = |mask: &mut u8, i: u8, on: bool| *mask = *mask & !(1 << i) | u8::from(on) << i;
        match *self {
            Change::Lock(v) => c.lock = v,
            Change::DoorOpen(i, on) => set(&mut c.doors_open, i, on && c.doors_broken & 1 << i == 0),
            Change::DoorBroken(i) => {
                set(&mut c.doors_broken, i, true);
                set(&mut c.doors_open, i, false);
            }
            Change::WindowGone(i) => {
                set(&mut c.windows_gone, i, true);
                set(&mut c.windows_down, i, false);
            }
            Change::WindowDown(i, on) => set(&mut c.windows_down, i, on && c.windows_gone & 1 << i == 0),
            Change::Tyre(i, burst) => set(&mut c.tyres, i, burst && c.bits & car_bits::TYRES_PROOF == 0),
            Change::TyresProof(on) => c.bits = c.bits & !car_bits::TYRES_PROOF | u8::from(on),
            Change::Body(v) => c.body = v,
            Change::Engine(v) => c.engine = v,
            Change::Tank(v) => c.tank = v,
            Change::Dirt(v) => c.dirt = v,
            Change::Fuel(v) => c.fuel = v,
            Change::Fix => c = c.fixed(),
            // What it says nothing about stays.
            Change::All(to, fields) => {
                let on = |f: u16, said: bool| said && fields & f != 0;
                c = Condition {
                    lock: if on(field::LOCK, true) { to.lock } else { c.lock },
                    doors_open: if on(field::DOORS_OPEN, true) { to.doors_open } else { c.doors_open },
                    doors_broken: if on(field::DOORS_BROKEN, true) { to.doors_broken } else { c.doors_broken },
                    tyres: if on(field::TYRES, true) { to.tyres } else { c.tyres },
                    windows_gone: if on(field::WINDOWS_GONE, true) { to.windows_gone } else { c.windows_gone },
                    windows_down: if on(field::WINDOWS_DOWN, true) { to.windows_down } else { c.windows_down },
                    bits: if on(field::BITS, true) { to.bits } else { c.bits },
                    dirt: if on(field::DIRT, to.dirt != DIRT_UNKNOWN) { to.dirt } else { c.dirt },
                    body: if on(field::BODY, true) { to.body } else { c.body },
                    engine: if on(field::ENGINE, true) { to.engine } else { c.engine },
                    tank: if on(field::TANK, true) { to.tank } else { c.tank },
                    fuel: if on(field::FUEL, to.fuel != FUEL_UNKNOWN) { to.fuel } else { c.fuel },
                    capacity: if on(field::CAPACITY, to.capacity != 0) { to.capacity } else { c.capacity },
                };
                c.doors_open &= !c.doors_broken;
                c.windows_down &= !c.windows_gone;
            }
        }
        c
    }

    /// Whether nothing is left of `old` once this was done after it.
    pub fn replaces(&self, old: &Change) -> bool {
        match (self, old) {
            (Change::All(_, new), Change::All(_, old)) => old & !new == 0,
            (Change::All(..), _) | (_, Change::All(..)) => false,
            (Change::Fix, Change::DoorOpen(..) | Change::DoorBroken(_) | Change::WindowGone(_) | Change::Tyre(..) | Change::Body(_) | Change::Engine(_) | Change::Tank(_)) => true,
            _ => {
                let (a, b) = (self.parts(), old.parts());
                (a.0, a.1) == (b.0, b.1)
            }
        }
    }
}

/// Changes a game was asked for and may not show yet, each until a time (in ms).
#[derive(Clone, Debug, Default)]
pub struct Doing(Vec<(u64, Change)>);

impl Doing {
    pub fn add(&mut self, change: Change, until: u64) {
        self.0.retain(|(_, old)| !change.replaces(old));
        self.0.push((until, change));
    }

    /// What the game shows, as it is once they are done.
    pub fn over(&mut self, shown: &Condition, now: u64) -> Condition {
        self.0.retain(|(until, c)| *until > now && c.apply(shown) != *shown);
        self.0.iter().fold(*shown, |c, (_, change)| change.apply(&c))
    }
}

/// One thing done to a car.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Change(Change),
    /// The parts it is to have, in place of all others.
    Parts(Vec<u32>),
    Plate(Plate),
    /// Packed ([`Dents::pack`]).
    Dents(Vec<u8>),
}

impl Edit {
    pub fn is_valid(&self) -> bool {
        match self {
            Edit::Change(c) => c.is_valid(),
            Edit::Parts(items) => valid_parts(items),
            Edit::Plate(p) => p.is_valid(),
            Edit::Dents(d) => Dents::unpack(d).is_ok(),
        }
    }
}

/// A number plate's eight characters: capital letters, digits and spaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Plate(pub [u8; 8]);

impl Plate {
    /// The first eight characters of `text`, as a plate shows them: small letters become capitals, and what no plate
    /// has a glyph for becomes a space.
    pub fn new(text: &str) -> Self {
        let mut out = [b' '; 8];
        for (o, c) in out.iter_mut().zip(text.chars()) {
            *o = Some(c.to_ascii_uppercase()).filter(char::is_ascii_alphanumeric).map_or(b' ', |c| c as u8);
        }
        Plate(out)
    }

    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    /// Whether both read the same: the game puts a short text in the middle of the plate.
    pub fn reads_as(&self, other: &Self) -> bool {
        self.text().trim() == other.text().trim()
    }

    pub fn is_valid(&self) -> bool {
        self.0.iter().all(|c| matches!(c, b' ' | b'0'..=b'9' | b'A'..=b'Z'))
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        let p = Plate(r.array()?);
        p.is_valid().then_some(p).ok_or(Error::BadValue("number plate"))
    }
}

/// Which car an event is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CarRef {
    /// A network vehicle. c→s: `epoch` is its owner's; s→c: the current one.
    Net { net: NetId, epoch: u16 },
    /// The car player `id` drives (c→s: ignored, the sender), which the server doesn't know as an entity, and its
    /// model, so that what was said about their last car isn't taken for this one.
    Player { id: u8, model: u32 },
}

impl CarRef {
    pub fn encode(&self, w: &mut Writer) {
        match self {
            CarRef::Net { net, epoch } => {
                w.u8(0);
                net.encode(w);
                w.u16(*epoch);
            }
            CarRef::Player { id, model } => {
                w.u8(1);
                w.u8(*id);
                w.u32(*model);
            }
        }
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => CarRef::Net { net: NetId::decode(r)?, epoch: r.u16()? },
            1 => CarRef::Player { id: r.u8()?, model: r.u32()? },
            _ => return Err(Error::BadValue("car")),
        })
    }

    /// The network vehicle it names.
    pub fn net(&self) -> Option<NetId> {
        match self {
            CarRef::Net { net, .. } => Some(*net),
            CarRef::Player { .. } => None,
        }
    }
}

/// Most groups of a car's body, and points in them, that dents cover, and the groups' numbers' limit.
pub const MAX_DENT_GROUPS: usize = 256;
pub const MAX_DENT_POINTS: usize = 2048;
pub const MAX_DENT_GROUP: u16 = 4096;
/// How far a point can be from the car's middle on any axis, in metres, and the steps they are sent in.
pub const MAX_DENT_M: f32 = 64.0;
const DENT_STEPS: f32 = 512.0;
/// Most bytes of a car's dents, and of them in one event.
pub const MAX_DENTS: usize = 4 + MAX_DENT_GROUPS * 2 + MAX_DENT_POINTS * 6;
pub const DENT_CHUNK: usize = 860;
pub const MAX_DENT_PARTS: u8 = MAX_DENTS.div_ceil(DENT_CHUNK) as u8;

/// The dented groups of a car's body and where their points are. None: no dents.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dents {
    pub groups: Vec<u16>,
    pub points: Vec<[f32; 3]>,
}

impl Dents {
    /// As it is sent. `None` when it breaks a limit. No dents are no bytes.
    pub fn pack(&self) -> Option<Vec<u8>> {
        if self.groups.is_empty() && self.points.is_empty() {
            return Some(Vec::new());
        }
        let on = self.points.iter().flatten().all(|c| c.is_finite() && c.abs() <= MAX_DENT_M);
        if !on || !Self::shape(&self.groups, self.points.len()) {
            return None;
        }
        let mut w = Writer::default();
        w.u16(self.groups.len() as u16);
        w.u16(self.points.len() as u16);
        self.groups.iter().for_each(|g| w.u16(*g));
        self.points.iter().flatten().for_each(|c| w.u16((c * DENT_STEPS).round().clamp(-32767.0, 32767.0) as i16 as u16));
        Some(w.buf)
    }

    pub fn unpack(data: &[u8]) -> Result<Self> {
        if data.is_empty() {
            return Ok(Self::default());
        }
        let mut r = Reader::new(data);
        let (groups, points) = (r.u16()? as usize, r.u16()? as usize);
        if groups > MAX_DENT_GROUPS || points > MAX_DENT_POINTS || r.remaining() != groups * 2 + points * 6 {
            return Err(Error::BadValue("dents"));
        }
        let groups = (0..groups).map(|_| r.u16()).collect::<Result<Vec<_>>>()?;
        if !Self::shape(&groups, points) {
            return Err(Error::BadValue("dents"));
        }
        let mut axis = || Ok(f32::from(r.u16()? as i16) / DENT_STEPS);
        let points = (0..points).map(|_| Ok([axis()?, axis()?, axis()?])).collect::<Result<Vec<_>>>()?;
        Ok(Dents { groups, points })
    }

    /// Whether two cars' dents (packed) look different.
    pub fn differ(a: &[u8], b: &[u8]) -> bool {
        const SEEN_M: f32 = 0.02;
        if a == b {
            return false;
        }
        let (Ok(a), Ok(b)) = (Self::unpack(a), Self::unpack(b)) else { return true };
        a.groups != b.groups || a.points.len() != b.points.len() || a.points.iter().flatten().zip(b.points.iter().flatten()).any(|(x, y)| (x - y).abs() > SEEN_M)
    }

    fn shape(groups: &[u16], points: usize) -> bool {
        !groups.is_empty() && groups.len() <= MAX_DENT_GROUPS && (1..=MAX_DENT_POINTS).contains(&points) && groups.windows(2).all(|g| g[0] < g[1]) && groups[groups.len() - 1] < MAX_DENT_GROUP
    }

    /// The events that carry `data` (from [`Dents::pack`]) for `car`.
    pub fn events(car: CarRef, rev: u16, data: &[u8]) -> Vec<crate::Event> {
        let parts = data.len().div_ceil(DENT_CHUNK).max(1) as u8;
        (0..parts)
            .map(|part| {
                let at = usize::from(part) * DENT_CHUNK;
                crate::Event::CarDents { car, rev, part, parts, data: data[at..data.len().min(at + DENT_CHUNK)].to_vec() }
            })
            .collect()
    }
}

/// Puts the parts of one sender's [`crate::Event::CarDents`] together again: they come in order, one car's after
/// another's.
#[derive(Clone, Debug, Default)]
pub struct DentParts {
    open: Option<(CarRef, u16, u8, u8, Vec<u8>)>,
}

impl DentParts {
    /// Takes one part. The whole once it is complete and makes sense.
    pub fn push(&mut self, car: CarRef, rev: u16, part: u8, parts: u8, data: &[u8]) -> Option<Vec<u8>> {
        if part == 0 {
            self.open = Some((car, rev, parts, 0, Vec::new()));
        }
        let mut whole = {
            let open = self.open.as_mut().filter(|o| (o.0, o.1, o.2, o.3) == (car, rev, parts, part));
            let Some(open) = open else {
                self.open = None;
                return None;
            };
            open.3 += 1;
            open.4.extend_from_slice(data);
            if open.3 < parts {
                return None;
            }
            self.open.take()?.4
        };
        whole.shrink_to_fit();
        Dents::unpack(&whole).is_ok().then_some(whole)
    }
}

/// What is told of a car on its own, by index.
pub mod kind {
    pub const CONDITION: usize = 0;
    pub const PARTS: usize = 1;
    pub const PLATE: usize = 2;
    pub const DENTS: usize = 3;
    pub const ALL: usize = 4;
}

/// All of what is known of a car, as a receiver or the server keeps it. `None`: nobody said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub condition: Option<Condition>,
    /// The hashes of the parts fitted, in order.
    pub parts: Option<Vec<u32>>,
    pub plate: Option<Plate>,
    /// Packed ([`Dents::pack`]); empty: none.
    pub dents: Option<std::sync::Arc<[u8]>>,
}

impl Sheet {
    /// The events that tell one kind of it ([`kind`]). A player's own car has only a plate and dents.
    pub fn tell(&self, of: usize, car: CarRef, rev: u16) -> Vec<crate::Event> {
        use crate::Event;
        let one = |ev: Option<Event>| ev.into_iter().collect();
        match (of, car) {
            (kind::CONDITION, CarRef::Net { net, epoch }) => one(self.condition.map(|condition| Event::CarCondition { net, epoch, rev, condition })),
            (kind::PARTS, CarRef::Net { net, epoch }) => one(self.parts.clone().map(|items| Event::CarParts { net, epoch, rev, items })),
            (kind::PLATE, _) => one(self.plate.map(|plate| Event::CarPlate { car, rev, plate })),
            (kind::DENTS, _) => self.dents.as_ref().map(|d| Dents::events(car, rev, d)).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// What a receiver that never heard of `car` needs to know all of this.
    /// Each kind has a revision of its own.
    pub fn events(&self, car: CarRef, revs: [u16; kind::ALL]) -> Vec<crate::Event> {
        (0..kind::ALL).filter(|k| *k != kind::DENTS || !self.bent().is_empty()).flat_map(|k| self.tell(k, car, revs[k])).collect()
    }

    /// Whether `other` is a copy of this: cheap for one whose dents nobody touched since.
    pub fn same(&self, other: &Sheet) -> bool {
        let dents = match (&self.dents, &other.dents) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b) || a == b,
            (a, b) => a.is_none() == b.is_none(),
        };
        dents && (self.condition, self.plate, &self.parts) == (other.condition, other.plate, &other.parts)
    }

    pub fn is_empty(&self) -> bool {
        *self == Sheet::default()
    }

    /// Its dents, packed; none when nobody said.
    pub fn bent(&self) -> &[u8] {
        self.dents.as_deref().unwrap_or(&[])
    }

    /// Notes that `edit` was done to the car.
    pub fn edit(&mut self, edit: Edit) {
        match edit {
            Edit::Change(c) => {
                self.condition = Some(c.apply(&self.condition.unwrap_or_default()));
                if c == Change::Fix {
                    self.dents = Some(Vec::new().into());
                }
            }
            Edit::Parts(items) => self.parts = Some(items),
            Edit::Plate(p) => self.plate = Some(p),
            Edit::Dents(d) => self.dents = Some(d.into()),
        }
    }
}

/// Whether these can be a car's parts: sorted, none twice, none 0, no more than [`crate::MAX_LOOK`].
pub fn valid_parts(items: &[u32]) -> bool {
    items.len() <= crate::MAX_LOOK && items.windows(2).all(|i| i[0] < i[1]) && items.first() != Some(&0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Event, Header, Message, Packet, MAX_RELIABLE_IN_FLIGHT};

    const NET: NetId = NetId { index: 3, gen: 2 };

    fn back(ev: &Event) -> Result<Event> {
        let mut w = Writer::default();
        ev.encode(&mut w);
        let mut r = Reader::new(&w.buf);
        let out = Event::decode(&mut r)?;
        assert_eq!(r.remaining(), 0);
        Ok(out)
    }

    fn worst() -> Dents {
        Dents { groups: (0..MAX_DENT_GROUPS as u16).map(|g| g * 16).collect(), points: vec![[64.0, -64.0, 0.001]; MAX_DENT_POINTS] }
    }

    #[test]
    fn conditions_and_changes_survive_the_wire_and_nonsense_does_not() {
        let c = Condition { lock: 2, doors_open: 1, doors_broken: 2, tyres: 4, windows_gone: 8, windows_down: 16, bits: car_bits::TYRES_PROOF, dirt: 150, body: 1, engine: 999, tank: 0, fuel: 500, capacity: 650 };
        let ev = Event::CarCondition { net: NET, epoch: 4, rev: 9, condition: c };
        assert_eq!(back(&ev).unwrap(), ev);
        for change in [Change::Lock(2), Change::DoorOpen(7, true), Change::DoorBroken(1), Change::WindowGone(3), Change::WindowDown(0, false), Change::Tyre(5, true), Change::TyresProof(true), Change::Body(1000), Change::Engine(0), Change::Tank(5), Change::Dirt(150), Change::Fuel(1000), Change::Fix, Change::All(c, field::ALL)] {
            let ev = Event::CarSet { net: NET, epoch: 4, rev: 9, change };
            assert_eq!(back(&ev).unwrap(), ev);
        }
        for bad in [Condition { lock: 16, ..c }, Condition { bits: 2, ..c }, Condition { dirt: 151, ..c }, Condition { body: 1001, ..c }, Condition { tank: u16::MAX, ..c }, Condition { fuel: 1001, ..c }] {
            assert!(back(&Event::CarCondition { net: NET, epoch: 4, rev: 9, condition: bad }).is_err(), "{bad:?}");
            assert!(back(&Event::CarSet { net: NET, epoch: 4, rev: 9, change: Change::All(bad, field::ALL) }).is_err());
        }
        for bad in [Change::DoorOpen(8, true), Change::Tyre(255, true), Change::Body(1001), Change::Lock(99), Change::Dirt(200), Change::All(c, field::ALL + 1)] {
            assert!(back(&Event::CarSet { net: NET, epoch: 4, rev: 9, change: bad }).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_change_does_what_it_says_and_a_repair_keeps_locks_dirt_and_fuel() {
        let hurt = Condition { lock: 2, dirt: 40, fuel: 300, capacity: 600, engine: 100, ..Default::default() };
        let c = Change::DoorBroken(1).apply(&Change::DoorOpen(1, true).apply(&hurt));
        assert_eq!((c.doors_open, c.doors_broken), (0, 2));
        assert_eq!(Change::DoorOpen(1, true).apply(&c).doors_open, 0, "a door that is off can't open");
        assert!(Condition::default().heals(&c) && !c.heals(&Condition::default()));
        assert_eq!(Change::Fix.apply(&c), Condition { lock: 2, dirt: 40, fuel: 300, capacity: 600, ..Default::default() });
        assert_eq!(Change::All(Condition::default(), field::ALL).apply(&c).fuel, 300);
        let some = Change::All(Condition { lock: 4, body: 7, tyres: 1, ..Default::default() }, field::LOCK | field::BODY).apply(&c);
        assert_eq!(some, Condition { lock: 4, body: 7, ..c }, "the rest stays");
        let proof = Change::TyresProof(true).apply(&c);
        assert_eq!(Change::Tyre(0, true).apply(&proof).tyres, 0);
    }

    #[test]
    fn the_changes_between_two_conditions_lead_from_one_to_the_other() {
        let a = Condition { lock: 2, doors_open: 1, doors_broken: 4, tyres: 2, windows_gone: 8, windows_down: 1, dirt: 30, body: 400, engine: 0, tank: 900, fuel: 500, ..Default::default() };
        let b = Condition { doors_open: 2, windows_gone: 12, dirt: 10, fuel: 700, body: 300, ..Default::default() };
        let fresh = Condition { dirt: 0, fuel: 900, ..Default::default() };
        for (from, to) in [(a, b), (b, a), (fresh, a), (a, a.fixed()), (a, a), (fresh, b)] {
            let changes = to.changes_from(&from);
            let end = changes.iter().fold(from, |c, ch| ch.apply(&c));
            assert_eq!(end, to, "{changes:?}");
            assert_eq!(changes.contains(&Change::Fix), to.heals(&from) || from == a && to == a.fixed());
        }
        assert!(a.changes_from(&a).is_empty());
        assert!(Condition::default().changes_from(&fresh).is_empty(), "nothing said of dirt and fuel");
    }

    #[test]
    fn shutting_a_door_is_no_repair() {
        let open = Condition { doors_open: 1, ..Default::default() };
        assert_eq!(Condition::default().changes_from(&open), [Change::DoorOpen(0, false)]);
    }

    #[test]
    fn what_a_game_does_not_show_yet_hides_nothing_else() {
        let mut d = Doing::default();
        for i in 0..1000 {
            d.add(Change::Fuel(i), 1_000);
        }
        d.add(Change::DoorOpen(1, true), 1_000);
        assert_eq!(d.0.len(), 2);
        let c = Condition { fuel: 5, body: 100, ..Default::default() };
        assert_eq!(d.over(&c, 0), Condition { fuel: 999, doors_open: 2, ..c });
        assert_eq!(d.over(&Condition { fuel: 999, ..c }, 10), Condition { fuel: 999, doors_open: 2, ..c });
        assert_eq!(d.0.len(), 1, "done");
        assert_eq!(d.over(&c, 1_000), c, "late");
        d.add(Change::Tyre(1, true), 9_000);
        d.add(Change::Fix, 9_000);
        assert_eq!(d.0.len(), 1);
    }

    #[test]
    fn dents_differ_when_it_shows() {
        let d = |x: f32| Dents { groups: vec![1], points: vec![[x, 0.0, 0.0]] }.pack().unwrap();
        assert!(!Dents::differ(&d(0.5), &d(0.51)));
        assert!(Dents::differ(&d(0.5), &d(0.6)) && Dents::differ(&d(0.5), &[]) && !Dents::differ(&[], &[]));
    }

    #[test]
    fn small_changes_wait_and_large_ones_and_ends_do_not() {
        let c = Condition { fuel: 500, dirt: 10, body: 500, ..Default::default() };
        assert!(!Condition { fuel: 495, dirt: 15, body: 510, ..c }.differs(&c));
        assert!(Condition { fuel: 490, ..c }.differs(&c));
        assert!(Condition { body: 480, ..c }.differs(&c));
        assert!(Condition { fuel: 0, ..c }.differs(&Condition { fuel: 5, ..c }), "empty is news");
        assert!(Condition { body: 0, ..c }.differs(&Condition { body: 5, ..c }));
        assert!(Condition { lock: 2, ..c }.differs(&c));
    }

    #[test]
    fn plates_hold_what_a_plate_can_show() {
        assert_eq!(Plate::new("sixm 01").text(), "SIXM 01 ");
        assert_eq!(Plate::new("a-é_bcdefgh").text(), "A   BCDE");
        assert_eq!(Plate::new("").text(), "        ");
        let ev = Event::CarPlate { car: CarRef::Player { id: 3, model: 77 }, rev: 0, plate: Plate::new("ABC") };
        assert_eq!(back(&ev).unwrap(), ev);
        assert!(back(&Event::CarPlate { car: CarRef::Net { net: NET, epoch: 1 }, rev: 0, plate: Plate(*b"abc\0\0\0\0\0") }).is_err());
    }

    #[test]
    fn the_worst_dents_arrive_whole_in_packets_that_fit() {
        let data = worst().pack().unwrap();
        assert_eq!(data.len(), MAX_DENTS);
        let car = CarRef::Net { net: NET, epoch: 1 };
        let events = Dents::events(car, 5, &data);
        assert_eq!(events.len(), usize::from(MAX_DENT_PARTS));
        assert!(events.len() < MAX_RELIABLE_IN_FLIGHT);
        let mut parts = DentParts::default();
        let mut whole = None;
        for ev in events {
            let p = Packet { header: Header::default(), events: vec![(0, ev.clone())], msg: Message::Ping { t0: 0 } };
            assert!(p.encode().is_ok());
            let Event::CarDents { car, rev, part, parts: n, data } = back(&ev).unwrap() else { panic!() };
            assert!(whole.is_none());
            whole = parts.push(car, rev, part, n, &data);
        }
        let got = Dents::unpack(&whole.unwrap()).unwrap();
        assert_eq!(got.groups, worst().groups);
        assert!((got.points[7][0] - 64.0).abs() < 0.01 && got.points[7][2].abs() < 0.002);
    }

    #[test]
    fn dents_that_break_a_limit_are_refused() {
        assert_eq!(Dents::default().pack().unwrap(), Vec::<u8>::new());
        assert_eq!(Dents::unpack(&[]).unwrap(), Dents::default());
        let d = |groups: Vec<u16>, points: Vec<[f32; 3]>| Dents { groups, points }.pack();
        assert!(d(vec![1], vec![[0.0; 3]]).is_some());
        for bad in [d(vec![1], vec![]), d(vec![], vec![[0.0; 3]]), d(vec![2, 1], vec![[0.0; 3]]), d(vec![1, 1], vec![[0.0; 3]]), d(vec![4096], vec![[0.0; 3]]), d(vec![1], vec![[f32::NAN; 3]]), d(vec![1], vec![[65.0; 3]]), d(vec![1], vec![[0.0; 3]; 2049])] {
            assert_eq!(bad, None);
        }
        let ok = d(vec![1, 9], vec![[0.5; 3]; 3]).unwrap();
        assert!((1..ok.len()).all(|n| Dents::unpack(&ok[..n]).is_err()));
        assert!(Dents::unpack(&[&ok[..], &[0]].concat()).is_err());
        assert!(Dents::unpack(&[0, 0, 0, 0]).is_err(), "no dents have one form");
        let car = CarRef::Net { net: NET, epoch: 1 };
        for (part, parts, n) in [(0, 0, 0), (1, 1, 5), (0, MAX_DENT_PARTS + 1, 5), (0, 1, DENT_CHUNK + 1)] {
            assert!(back(&Event::CarDents { car, rev: 0, part, parts, data: vec![0; n] }).is_err(), "{part} of {parts}, {n} bytes");
        }
    }

    #[test]
    fn parts_out_of_order_or_of_two_cars_make_nothing() {
        let data = worst().pack().unwrap();
        let (a, b) = (CarRef::Net { net: NET, epoch: 1 }, CarRef::Player { id: 1, model: 2 });
        let put = |p: &mut DentParts, ev: &Event| {
            let Event::CarDents { car, rev, part, parts, data } = ev else { panic!() };
            p.push(*car, *rev, *part, *parts, data)
        };
        let mut evs = Dents::events(a, 0, &data);
        evs.remove(3);
        let mut p = DentParts::default();
        assert!(evs.iter().all(|e| put(&mut p, e).is_none()));
        // Another car's in between ends the first one.
        let evs = Dents::events(a, 0, &data);
        assert!(put(&mut p, &evs[0]).is_none());
        assert_eq!(put(&mut p, &Dents::events(b, 0, &[])[0]), Some(Vec::new()));
        assert!(evs[1..].iter().all(|e| put(&mut p, e).is_none()));
    }

    #[test]
    fn parts_of_a_car_are_a_sorted_set() {
        assert!(valid_parts(&[]) && valid_parts(&[1, 2, u32::MAX]));
        assert!(!valid_parts(&[0, 1]) && !valid_parts(&[2, 1]) && !valid_parts(&[1, 1]));
        assert!(!valid_parts(&(1..=201).collect::<Vec<_>>()));
        let ev = Event::CarParts { net: NET, epoch: 1, rev: 2, items: (1..=200).collect() };
        assert_eq!(back(&ev).unwrap(), ev);
        assert!(back(&Event::CarParts { net: NET, epoch: 1, rev: 2, items: vec![3, 3] }).is_err());
    }
}
