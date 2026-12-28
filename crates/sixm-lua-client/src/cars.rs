//! SixM v0.2 (protocol 38): the locks, damage, parts, plates, dents and fuel of network vehicles in this game
//! (docs/sixm/vehicles.md "Damage, parts, plates and fuel").
//!
//! A copy is brought in line with what the server says of the car, thing by thing. When this player owns it, its game
//! decides how it is: what changed there is reported, but not while something the server asked for is still being done.
//! The car this player drives that is no network entity is reported by its model: only its plate and dents, because the
//! rest goes with `VehicleStatus` and `VehicleLook`.

use revived_net::proto::car::kind::{CONDITION, DENTS, PARTS, PLATE};
use revived_net::proto::car::{CarRef, Change, Dents, Doing, Edit, Sheet, DENT_CHUNK, FUEL_UNKNOWN, FULL};
use revived_net::proto::{Event, NetId};
use sixm_lua_core::cars::{capacity, edits, table, to_text};
use sixm_lua_core::mlua::{self, Lua, Table, Value};

use crate::entities::NetEntities;
use crate::game::{entity, Ctx};
use crate::host::{edit_feature, Entity, GameHost, HostError, LOCAL_PED};
use crate::ClientSide;

/// How long the game may take to do each, before what it has counts whatever it is.
const SETTLE_MS: [u64; 4] = [1_500, 10_000, 3_000, 3_000];
/// How far apart reports of one thing of one car are.
const EVERY_MS: [u64; 4] = [250, 1_000, 1_000, 3_000];
/// How far apart any two reports are, parts and plates counted together (dents: a millisecond for this many bytes). The server takes a little more.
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
    rev: [u16; 4],
    /// Under which epoch this player last had it for its own.
    mine: Option<u16>,
    /// What the game may not show of its condition yet.
    doing: Doing,
    /// Until when the game may still be busy with each other kind.
    busy: [u64; 4],
    sent: [u64; 4],
    /// Reported again whatever it is.
    again: [bool; 4],
}

fn differs(kind: usize, is: &Sheet, was: &Sheet) -> bool {
    match kind {
        CONDITION => is.condition.is_some_and(|c| was.condition.is_none_or(|w| c.differs(&w))),
        PARTS => is.parts.is_some() && is.parts != was.parts,
        PLATE => is.plate.is_some_and(|p| was.plate.is_none_or(|w| !p.reads_as(&w))),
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
        self.doing.add(change, now + SETTLE_MS[CONDITION]);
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
                    self.doing.add(c, now + SETTLE_MS[CONDITION]);
                }
                self.is.condition = Some(to);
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
    pub(crate) fn report(&mut self, host: &mut dyn GameHost, e: Entity, said: &mut Sheet, (net, epoch, rev): (NetId, u16, [u16; 4]), pace: &mut Pace, now: u64) -> Vec<Event> {
        // The server brings a condition in line by itself.
        for k in [PARTS, PLATE, DENTS] {
            self.again[k] |= rev[k] != self.rev[k] && self.sent[k] != 0 && now.saturating_sub(self.sent[k]) < UNSURE_MS;
        }
        self.rev = rev;
        let Ok(Some(mut has)) = host.car(e) else { return Vec::new() };
        if self.mine != Some(epoch) {
            self.mine = Some(epoch);
            self.take_over(host, e, &has, said, now);
        }
        has.condition = has.condition.map(|c| self.doing.over(&c, now).or(&said.condition.unwrap_or_default()));
        let mut out = Vec::new();
        for k in 0..4 {
            let gap = if k == PLATE { PARTS } else { k };
            if now < self.busy[k] {
                if differs(k, &has, &self.is) {
                    continue;
                }
                self.busy[k] = 0; // done
            }
            if !(differs(k, &has, said) || self.again[k] && has_any(k, &has)) || self.sent[k] != 0 && now < self.sent[k] + EVERY_MS[k] || now < pace.0[gap] {
                continue;
            }
            copy(k, &has, said);
            copy(k, &has, &mut self.is);
            (self.sent[k], self.again[k]) = (now, false);
            pace.0[gap] = now + if k == DENTS { dents_ms(has.bent()) } else { GAP_MS[k] };
            out.extend(has.tell(k, CarRef::Net { net, epoch }, rev[k]));
        }
        out
    }

    /// The car is this player's from now on. What happened to its copy in this game until now doesn't count: the car
    /// goes on from what everyone knows of it.
    fn take_over(&mut self, host: &mut dyn GameHost, e: Entity, has: &Sheet, said: &Sheet, now: u64) {
        let mut mended = false;
        if let Some(to) = said.condition.filter(|to| has.condition.is_some_and(|c| c.or(to).differs(to))) {
            for c in to.changes_from(&has.condition.unwrap_or_default()) {
                mended |= c == Change::Fix;
                let _ = host.edit_car(e, &Edit::Change(c));
                self.doing.add(c, now + SETTLE_MS[CONDITION]);
            }
            self.is.condition = Some(to);
        }
        for k in [PARTS, PLATE, DENTS] {
            if !has_any(k, said) || !(differs(k, said, has) || !has_any(k, has) || k == DENTS && mended) {
                continue;
            }
            let edit = match k {
                PARTS => Edit::Parts(said.parts.clone().unwrap_or_default()),
                PLATE => Edit::Plate(said.plate.expect("checked")),
                _ => Edit::Dents(said.bent().to_vec()),
            };
            let _ = host.edit_car(e, &edit);
            copy(k, said, &mut self.is);
            self.busy[k] = now + SETTLE_MS[k];
        }
    }
}

/// How long to wait after sending these: what the server counts, which takes every part of several for a full one.
fn dents_ms(packed: &[u8]) -> u64 {
    let bytes = if packed.len() <= DENT_CHUNK { packed.len().max(64) } else { packed.len().div_ceil(DENT_CHUNK) * DENT_CHUNK };
    bytes as u64 / DENT_BYTES_PER_MS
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
            let gap = if k == PLATE { PARTS } else { k };
            let first = self.sent[k] == 0 && has_any(k, &has);
            if !(first || differs(k, &has, &self.said)) || self.sent[k] != 0 && now < self.sent[k] + EVERY_MS[k] || now < pace.0[gap] {
                continue;
            }
            copy(k, &has, &mut self.said);
            self.sent[k] = now;
            pace.0[gap] = now + if k == DENTS { dents_ms(has.bent()) } else { GAP_MS[k] };
            out.extend(has.tell(k, CarRef::Player { id: 0, model }, 0));
        }
        out
    }
}

/// How fast this player's car burns fuel (`SetFuelConsumptionState`, `SetFuelConsumptionRateMultiplier`): the game burns
/// it, and what it took is taken again or given back.
pub(crate) struct Burn {
    pub(crate) on: bool,
    pub(crate) rate: f64,
    /// The car, what it should have in thousandths of its tank, and what the game last had.
    at: Option<(Entity, f64, u16)>,
    next_ms: u64,
}

impl Default for Burn {
    fn default() -> Self {
        Burn { on: true, rate: 1.0, at: None, next_ms: 0 }
    }
}

const BURN_EVERY_MS: u64 = 500;
/// A change to the tank for the game: this many thousandths.
const BURN_STEP: f64 = 3.0;

impl Burn {
    fn tick(&mut self, host: &mut dyn GameHost, net: &NetEntities, now: u64) {
        let rate = if self.on { self.rate } else { 0.0 };
        if rate == 1.0 {
            self.at = None;
            return;
        }
        if now < self.next_ms {
            return;
        }
        self.next_ms = now + BURN_EVERY_MS;
        // Another owner's game burns its fuel.
        let car = host.entity(LOCAL_PED).map(|p| p.vehicle).filter(|v| *v != 0 && !net.is_others(*v));
        let level = car.and_then(|v| Some((v, host.car(v).ok()??.condition?.fuel))).filter(|(_, f)| *f != FUEL_UNKNOWN);
        let Some((car, has)) = level else {
            self.at = None;
            return;
        };
        let Some((_, want, last)) = self.at.as_mut().filter(|a| a.0 == car) else {
            self.at = Some((car, has.into(), has));
            return;
        };
        let used = f64::from(*last) - f64::from(has);
        // Filled up: that counts as it is.
        *want = (*want - if used > 0.0 { used * rate } else { used }).clamp(0.0, f64::from(FULL));
        *last = has;
        let to = want.round() as u16;
        if ((*want - f64::from(has)).abs() >= BURN_STEP || to == 0 && has != 0) && host.edit_car(car, &Edit::Change(Change::Fuel(to))).is_ok() {
            *last = to;
        }
    }
}

pub(crate) fn tick(side: &ClientSide, now: u64) {
    side.burn.borrow_mut().tick(&mut **side.host.borrow_mut(), &side.net.borrow(), now);
}

/// What `cars.lua` and `client.lua` need.
pub(crate) fn natives(cx: &std::rc::Rc<Ctx>, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let c = cx.clone();
    n.set("car", lua.create_function(move |lua, (native, e): (String, Value)| {
        c.host(&native, |h| h.car(entity(&e)))?.flatten().map(|s| table(lua, &s)).transpose()
    })?)?;
    let c = cx.clone();
    n.set("car_dents", lua.create_function(move |_, e: Value| {
        let s = c.host("SixM.GetVehicleProperties", |h| h.car(entity(&e)))?.flatten();
        Ok(s.and_then(|s| s.dents).map(|d| to_text(&d)))
    })?)?;
    let c = cx.clone();
    n.set("car_edit", lua.create_function(move |_, (native, e, what, a, b): (String, Value, String, Value, Value)| {
        let e = entity(&e);
        let now = c.get()?.host.borrow().car(e).ok().flatten().unwrap_or_default();
        for edit in edits(&native, &what, &a, &b, &now)? {
            c.host(&native, |h| {
                h.feature(edit_feature(&edit)).map_err(HostError::Unsupported)?;
                h.edit_car(e, &edit)
            })?;
        }
        Ok(())
    })?)?;
    // The slots a car takes parts in; nil while the game hasn't read them.
    let c = cx.clone();
    n.set("car_slots", lua.create_function(move |lua, (native, e): (String, Value)| {
        let Some(slots) = c.host(&native, |h| h.part_slots(entity(&e)))?.flatten() else { return Ok(Value::Nil) };
        let all = slots.into_iter().map(|s| {
            let t = lua.create_table()?;
            t.set("slot", s.slot)?;
            t.set("options", s.options)?;
            Ok(t)
        });
        Ok(Value::Table(lua.create_sequence_from(all.collect::<mlua::Result<Vec<_>>>()?)?))
    })?)?;
    let c = cx.clone();
    n.set("car_capacity", lua.create_function(move |_, (native, e): (String, Value)| {
        Ok(c.host(&native, |h| h.car(entity(&e)))?.flatten().map_or(0.0, |s| capacity(&s)))
    })?)?;
    let c = cx.clone();
    n.set("burn", lua.create_function(move |_, (on, rate): (Option<bool>, Option<f64>)| {
        let side = c.get()?;
        let mut b = side.burn.borrow_mut();
        b.on = on.unwrap_or(b.on);
        b.rate = rate.filter(|r| r.is_finite()).unwrap_or(b.rate).clamp(0.0, 1000.0);
        Ok((b.on, b.rate))
    })?)?;
    Ok(())
}
