//! SixM v0.2 (protocol 38): the locks, damage, parts, plates, dents and fuel of network vehicles in this game
//! (docs/sixm/vehicles.md "Damage, parts, plates and fuel").
//!
//! A copy is brought in line with what the server says of the car, thing by thing. When this player owns it, its game
//! decides how it is: what changed there is reported, but not while something the server asked for is still being done.
//! The car this player drives that is no network entity is reported by its model: only its plate and dents, because the
//! rest goes with `VehicleStatus` and `VehicleLook`.

use revived_net::proto::car::kind::{CONDITION, DENTS, PARTS, PLATE};
use revived_net::proto::car::{CarRef, Change, Dents, Edit, Sheet};
use revived_net::proto::{Event, NetId};

use crate::host::{Entity, GameHost};

/// How long the game may take to do each, before what it has counts whatever it is.
const SETTLE_MS: [u64; 4] = [1_500, 10_000, 3_000, 3_000];
/// How far apart reports of one thing of one car are.
const EVERY_MS: [u64; 4] = [250, 1_000, 1_000, 3_000];
/// How far apart any two reports are (dents: a millisecond for this many bytes). The server takes a little more.
const GAP_MS: [u64; 3] = [30, 250, 250];
const DENT_BYTES_PER_MS: u64 = 5;
/// After the server changed a car, what was reported this shortly before may not have counted.
const UNSURE_MS: u64 = 5_000;

/// When this player may report the next one of each kind.
#[derive(Default)]
pub(crate) struct Pace([u64; 4]);

/// One car's copy.
#[derive(Default)]
pub(crate) struct Track {
    /// What the copy was brought to, or reported as.
    is: Sheet,
    rev: u16,
    /// Until when the game may still be busy with each kind.
    busy: [u64; 4],
    sent: [u64; 4],
    /// Reported again whatever it is.
    again: [bool; 4],
}

fn differs(kind: usize, is: &Sheet, was: &Sheet) -> bool {
    match kind {
        CONDITION => is.condition.is_some_and(|c| was.condition.is_none_or(|w| c.differs(&w))),
        PARTS => is.parts.is_some() && is.parts != was.parts,
        PLATE => is.plate.is_some() && is.plate != was.plate,
        _ => is.dents.is_some() && Dents::differ(is.bent(), was.bent()),
    }
}

fn copy(kind: usize, from: &Sheet, to: &mut Sheet) {
    match kind {
        CONDITION => to.condition = from.condition,
        PARTS => to.parts.clone_from(&from.parts),
        PLATE => to.plate = from.plate,
        _ => to.dents.clone_from(&from.dents),
    }
}

impl Track {
    /// A script on the server did this to a car this player owns: done to what the game has now, not to what was last
    /// reported.
    pub(crate) fn change(&mut self, host: &mut dyn GameHost, e: Entity, change: Change, now: u64) {
        let _ = host.edit_car(e, &Edit::Change(change));
        self.is.edit(Edit::Change(change));
        self.busy[CONDITION] = now + SETTLE_MS[CONDITION];
        if change == Change::Fix {
            self.busy[DENTS] = now + SETTLE_MS[DENTS];
        }
    }

    /// Brings the copy in line with what the server says of the car.
    pub(crate) fn follow(&mut self, host: &mut dyn GameHost, e: Entity, sheet: &Sheet, now: u64) {
        let mut mended = false;
        if sheet.condition != self.is.condition {
            if let Some(to) = sheet.condition {
                for c in to.changes_from(&self.is.condition.unwrap_or_default()) {
                    mended |= c == Change::Fix;
                    let _ = host.edit_car(e, &Edit::Change(c));
                }
                self.is.condition = Some(to);
                self.busy[CONDITION] = now + SETTLE_MS[CONDITION];
            }
        }
        if let Some(items) = sheet.parts.as_ref().filter(|i| self.is.parts.as_ref() != Some(*i)) {
            let _ = host.edit_car(e, &Edit::Parts(items.clone()));
            copy(PARTS, sheet, &mut self.is);
            self.busy[PARTS] = now + SETTLE_MS[PARTS];
        }
        if let Some(p) = sheet.plate.filter(|p| self.is.plate != Some(*p)) {
            let _ = host.edit_car(e, &Edit::Plate(p));
            self.is.plate = Some(p);
            self.busy[PLATE] = now + SETTLE_MS[PLATE];
        }
        // A repair takes the dents out too, the ones that stay included.
        if sheet.dents.is_some() && sheet.bent() != self.is.bent() || mended && !sheet.bent().is_empty() {
            let _ = host.edit_car(e, &Edit::Dents(sheet.bent().to_vec()));
            copy(DENTS, sheet, &mut self.is);
            self.busy[DENTS] = now + SETTLE_MS[DENTS];
        }
    }

    /// What this game made of a car this player owns, for the server; `said` is what everyone knows of it.
    pub(crate) fn report(&mut self, host: &dyn GameHost, e: Entity, said: &mut Sheet, (net, epoch, rev): (NetId, u16, u16), pace: &mut Pace, now: u64) -> Vec<Event> {
        if rev != self.rev {
            self.rev = rev;
            for k in 0..4 {
                self.again[k] |= self.sent[k] != 0 && now.saturating_sub(self.sent[k]) < UNSURE_MS;
            }
        }
        let Ok(Some(has)) = host.car(e) else { return Vec::new() };
        let mut out = Vec::new();
        for k in 0..4 {
            if now < self.busy[k] {
                if differs(k, &has, &self.is) {
                    continue;
                }
                self.busy[k] = 0; // done
            }
            if !(differs(k, &has, said) || self.again[k] && has_any(k, &has)) || self.sent[k] != 0 && now < self.sent[k] + EVERY_MS[k] || now < pace.0[k] {
                continue;
            }
            copy(k, &has, said);
            copy(k, &has, &mut self.is);
            (self.sent[k], self.again[k]) = (now, false);
            pace.0[k] = now + if k == DENTS { (has.bent().len() as u64).max(64) / DENT_BYTES_PER_MS } else { GAP_MS[k] };
            out.extend(has.tell(k, CarRef::Net { net, epoch }, rev));
        }
        out
    }
}

fn has_any(kind: usize, s: &Sheet) -> bool {
    match kind {
        CONDITION => s.condition.is_some(),
        PARTS => s.parts.is_some(),
        PLATE => s.plate.is_some(),
        _ => s.dents.is_some(),
    }
}

/// This player's own car, when it is no network entity.
#[derive(Default)]
pub(crate) struct OwnCar {
    /// Which one: the game's number for it and its model.
    car: Option<(u64, u32)>,
    said: Sheet,
    sent: [u64; 4],
}

impl OwnCar {
    pub(crate) fn report(&mut self, host: &dyn GameHost, pace: &mut Pace, now: u64) -> Vec<Event> {
        let Some((id, model, has)) = host.own_car() else { return Vec::new() };
        if self.car != Some((id, model)) {
            *self = OwnCar { car: Some((id, model)), ..Default::default() };
        }
        let mut out = Vec::new();
        for k in [PLATE, DENTS] {
            // A car of the same model may have been dented before this one.
            let first = self.sent[k] == 0 && has_any(k, &has);
            if !(first || differs(k, &has, &self.said)) || self.sent[k] != 0 && now < self.sent[k] + EVERY_MS[k] || now < pace.0[k] {
                continue;
            }
            copy(k, &has, &mut self.said);
            self.sent[k] = now;
            pace.0[k] = now + if k == DENTS { (has.bent().len() as u64).max(64) / DENT_BYTES_PER_MS } else { GAP_MS[k] };
            out.extend(has.tell(k, CarRef::Player { id: 0, model }, 0));
        }
        out
    }
}

/// The parts of a car after a script fitted option `index` (from 0; below 0: none) of the slot with these options.
pub(crate) fn fitted(parts: &[u32], options: &[u32], index: i64) -> Option<Vec<u32>> {
    let new = match usize::try_from(index) {
        Ok(i) => Some(*options.get(i)?),
        Err(_) => None,
    };
    let mut out: Vec<u32> = parts.iter().copied().filter(|p| !options.contains(p)).chain(new).collect();
    out.sort_unstable();
    out.dedup();
    revived_net::proto::car::valid_parts(&out).then_some(out)
}
