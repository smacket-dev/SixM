//! SixM v0.2 (protocol 38): locks, damage, parts, plates, dents and fuel of cars ([`revived_net::proto::car`],
//! docs/sixm/vehicles.md "Damage, parts, plates and fuel").
//!
//! A network vehicle's owner reports how it is; the server keeps the newest and tells everyone else, those who come
//! later too. A script's change raises the car's revision, and until the owner has heard of it its reports are refused:
//! they would undo the change. The owner carries a change of the condition out itself ([`Event::CarSet`]), so what its
//! game did to the car in the meantime stays.
//!
//! The car a player drives that is no network entity is known by the player and its model. The server only keeps what
//! that player said last, for who joins later.

use std::collections::{BTreeMap, VecDeque};

use revived_net::proto::car::kind::{self, CONDITION, DENTS, PARTS, PLATE};
use revived_net::proto::car::{valid_parts, CarRef, Change, Condition, DentParts, Dents, Plate, Sheet, DENT_CHUNK};
use revived_net::proto::{net_kind, Event, NetId};

pub use revived_net::proto::car::Edit as CarEdit;

use crate::combat::Bucket;
use crate::netid::{NetEntity, Registry, WriteReject};
use crate::{Player, Server};

/// Owners' reports of one car's condition are passed on this far apart at least, its dents this far.
const CONDITION_EVERY_US: u64 = 250_000;
const DENTS_EVERY_US: u64 = 1_000_000;
/// What one player may report: conditions, parts and plates a second and at once, and bytes of dents.
const CONDITIONS: (f64, f64) = (40.0, 80.0);
const FITTINGS: (f64, f64) = (5.0, 40.0);
const DENT_BYTES: (f64, f64) = (6_000.0, 48_000.0);
/// How many changes to a condition a report may have crossed.
const CROSSED: usize = 64;
/// Most bytes of dents the cars of one routing bucket have together.
pub const MAX_WORLD_DENTS: usize = 4 << 20;

/// What the server holds of one network vehicle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Car {
    /// Of each kind: raised by every change a script makes.
    pub rev: [u16; kind::ALL],
    /// The newest of them to its condition: they are done again to a report that crossed them.
    done: VecDeque<Change>,
    pub sheet: Sheet,
    /// When owners' reports of its condition and dents may be passed on again.
    next_us: [u64; 2],
}

/// What an owner says of its car.
#[derive(Clone, Debug, PartialEq)]
pub enum CarReport {
    Condition(Condition),
    Parts(Vec<u32>),
    Plate(Plate),
    Dents(Vec<u8>),
}

/// What of a car is still to be told.
#[derive(Clone, Debug, Default)]
pub(crate) struct News {
    /// Who not to tell, by kind: who said it. 0 tells everyone.
    skip: [Option<u8>; kind::ALL],
    /// Changes for its owner to carry out.
    sets: Vec<(u16, Change)>,
    /// A script's change waits for nothing.
    now: [bool; kind::ALL],
    /// Who owned it before, and may show what the server never heard or refused.
    former: u8,
}

impl NetEntity {
    /// SixM v0.2 (protocol 38): what is known of a vehicle's locks, damage, parts, plate, dents and fuel.
    pub fn sheet(&self) -> Option<&Sheet> {
        self.car.as_ref().map(|c| &c.sheet)
    }

    /// The events that tell a game all of it.
    pub(crate) fn car_events(&self) -> Vec<Event> {
        self.car.as_ref().map(|c| c.sheet.events(CarRef::Net { net: self.id, epoch: self.epoch }, c.rev)).unwrap_or_default()
    }
}

/// How `ev` is about a car: which one and what of it, for [`Player::tell_car`].
fn subject(ev: &Event) -> Option<(CarRef, usize)> {
    let net = |net| CarRef::Net { net, epoch: 0 };
    match ev {
        Event::CarCondition { net: n, .. } => Some((net(*n), CONDITION)),
        Event::CarParts { net: n, .. } => Some((net(*n), PARTS)),
        Event::CarPlate { car, .. } => Some((car.net().map_or(*car, net), PLATE)),
        Event::CarDents { car, .. } => Some((car.net().map_or(*car, net), DENTS)),
        _ => None,
    }
}

impl Registry {
    /// Its owner `from` says how `net` is.
    pub fn report_car(&mut self, from: u8, net: NetId, epoch: u16, rev: u16, what: CarReport) -> Result<(), WriteReject> {
        let r = self.check_report(from, net, epoch, rev, &what);
        if r.is_err() {
            self.stats.car_refused += 1;
        }
        r?;
        let car = self.car_mut(net).expect("checked");
        let crossed = match what {
            CarReport::Condition(_) => car.done.range(car.done.len() - usize::from(car.rev[CONDITION].wrapping_sub(rev))..).copied().collect(),
            _ => Vec::new(),
        };
        let sheet = &mut car.sheet;
        let (kind, same) = match what {
            CarReport::Condition(c) => {
                let c = crossed.iter().fold(c, |c, done| done.apply(&c));
                (CONDITION, sheet.condition.replace(c) == Some(c))
            }
            CarReport::Plate(p) => (PLATE, sheet.plate.replace(p) == Some(p)),
            CarReport::Parts(items) => {
                let same = sheet.parts.as_ref() == Some(&items);
                sheet.parts = Some(items);
                (PARTS, same)
            }
            CarReport::Dents(d) => {
                let same = sheet.bent() == &d[..];
                sheet.dents = Some(d.into());
                (DENTS, same)
            }
        };
        self.stats.car_accepted += 1;
        if !same {
            let news = self.car_news.entry(net).or_default();
            // A script's change that wasn't told yet still goes to everyone.
            news.skip[kind] = Some(if news.skip[kind].is_none_or(|s| s == from) { from } else { 0 });
        }
        Ok(())
    }

    fn check_report(&self, from: u8, net: NetId, epoch: u16, rev: u16, what: &CarReport) -> Result<(), WriteReject> {
        let e = self.vehicle(net)?;
        if from == 0 || e.owner != from {
            return Err(WriteReject::NotOwner);
        }
        let kind = match what {
            CarReport::Condition(_) => CONDITION,
            CarReport::Parts(_) => PARTS,
            CarReport::Plate(_) => PLATE,
            CarReport::Dents(_) => DENTS,
        };
        let (now, crossed) = e.car.as_ref().map_or((0, 0), |c| (c.rev[kind], if kind == CONDITION { c.done.len() } else { 0 }));
        if epoch != e.epoch || usize::from(now.wrapping_sub(rev)) > crossed {
            return Err(WriteReject::StaleEpoch);
        }
        let ok = match what {
            CarReport::Condition(c) => c.is_valid(),
            CarReport::Parts(items) => valid_parts(items),
            CarReport::Plate(p) => p.is_valid(),
            CarReport::Dents(d) => self.dents_fit(e, d),
        };
        if ok { Ok(()) } else { Err(WriteReject::BadValue) }
    }

    fn vehicle(&self, net: NetId) -> Result<&NetEntity, WriteReject> {
        match self.get(net) {
            Some(e) if e.kind == net_kind::VEHICLE => Ok(e),
            Some(_) => Err(WriteReject::BadValue),
            None => Err(WriteReject::Unknown),
        }
    }

    /// Whether these are dents, and the world has room for them.
    fn dents_fit(&self, e: &NetEntity, d: &[u8]) -> bool {
        let of = |e: &NetEntity| e.sheet().and_then(|s| s.dents.as_ref()).map_or(0, |d| d.len());
        d.len() <= of(e) && Dents::unpack(d).is_ok() || Dents::unpack(d).is_ok() && self.entities().map(of).sum::<usize>() - of(e) + d.len() <= MAX_WORLD_DENTS
    }

    /// A script changes `net`. False for an unknown vehicle or a value no car can have.
    pub fn edit_car(&mut self, net: NetId, edit: CarEdit) -> bool {
        let Ok(e) = self.vehicle(net) else { return false };
        let owner = e.owner;
        if !edit.is_valid() || matches!(&edit, CarEdit::Dents(d) if !self.dents_fit(e, d)) {
            return false;
        }
        // Its owner is told what to do to it, or, of what is set as a whole, what everyone is told.
        let (kinds, change): (&[(usize, u8)], _) = match &edit {
            CarEdit::Change(Change::Fix) => (&[(CONDITION, owner), (DENTS, 0)], Some(Change::Fix)),
            CarEdit::Change(c) => (&[(CONDITION, owner)], Some(*c)),
            CarEdit::Parts(_) => (&[(PARTS, 0)], None),
            CarEdit::Plate(_) => (&[(PLATE, 0)], None),
            CarEdit::Dents(_) => (&[(DENTS, 0)], None),
        };
        let car = self.car_mut(net).expect("checked");
        for (kind, _) in kinds {
            car.rev[*kind] = car.rev[*kind].wrapping_add(1);
        }
        if let Some(c) = change {
            car.done.push_back(c);
            if car.done.len() > CROSSED {
                car.done.pop_front();
            }
        }
        let rev = car.rev[CONDITION];
        car.sheet.edit(edit);
        let news = self.car_news.entry(net).or_default();
        for &(kind, skip) in kinds {
            news.skip[kind] = Some(if news.skip[kind].is_none_or(|s| s == skip) { skip } else { 0 });
            news.now[kind] = true;
        }
        if let Some(c) = change.filter(|_| owner != 0) {
            news.sets.retain(|(_, old)| !c.replaces(old));
            news.sets.push((rev, c));
        }
        true
    }

    /// `net` has another owner: it hears everything that wasn't told yet as news, not as something to do.
    /// `former` hears all of it, in place of what its own game made of the car.
    pub(crate) fn car_new_owner(&mut self, net: NetId, former: u8) {
        if former != 0 && self.get(net).is_some_and(|e| e.car.is_some()) {
            self.car_news.entry(net).or_default().former = former;
        }
        if let Some(n) = self.car_news.get_mut(&net) {
            n.skip.iter_mut().flatten().for_each(|s| *s = 0);
            n.sets.clear();
        }
    }

    /// What is to be told now: the car, its owner, and for each event who not to tell. The first list is for the owner
    /// only, the last one for its owner before.
    #[allow(clippy::type_complexity)]
    fn take_car_news(&mut self, now_us: u64) -> Vec<(NetId, u8, Vec<Event>, Vec<(u8, Vec<Event>)>, (u8, Vec<Event>))> {
        let mut out = Vec::new();
        let mut later = BTreeMap::new();
        for (net, mut news) in std::mem::take(&mut self.car_news) {
            let Some(e) = self.car_owner_epoch(net) else { continue };
            let (owner, epoch) = e;
            let car = self.car_mut(net).expect("just found");
            let sets = std::mem::take(&mut news.sets).into_iter().map(|(rev, change)| Event::CarSet { net, epoch, rev, change }).collect();
            let mut told = Vec::new();
            for (kind, wait, every) in [(CONDITION, Some(0), CONDITION_EVERY_US), (PARTS, None, 0), (PLATE, None, 0), (DENTS, Some(1), DENTS_EVERY_US)] {
                let Some(skip) = news.skip[kind] else { continue };
                if let Some(w) = wait {
                    if !news.now[kind] && now_us < car.next_us[w] {
                        continue;
                    }
                    car.next_us[w] = now_us + every;
                }
                news.skip[kind] = None;
                told.push((skip, car.sheet.tell(kind, CarRef::Net { net, epoch }, car.rev[kind])));
            }
            let former = std::mem::take(&mut news.former);
            let all = if former == 0 || former == owner { Vec::new() } else { (0..kind::ALL).flat_map(|k| car.sheet.tell(k, CarRef::Net { net, epoch }, car.rev[k])).collect() };
            if news.skip.iter().any(Option::is_some) {
                later.insert(net, News { now: [false; 4], ..news });
            }
            out.push((net, owner, sets, told, (former, all)));
        }
        self.car_news = later;
        out
    }

    fn car_owner_epoch(&self, net: NetId) -> Option<(u8, u16)> {
        self.get(net).filter(|e| e.car.is_some()).map(|e| (e.owner, e.epoch))
    }

    /// Everything `from` knew of a car, for the same car in another world or one that was saved. Nobody is told: it goes
    /// with the spawn.
    /// Dents the world has no room for are left out.
    pub(crate) fn bring_car(&mut self, net: NetId, mut sheet: Sheet) {
        if self.vehicle(net).is_ok_and(|e| !self.dents_fit(e, sheet.bent())) {
            sheet.dents = None;
        }
        if !sheet.is_empty() && self.vehicle(net).is_ok() {
            self.car_mut(net).expect("just found").sheet = sheet;
            self.car_news.insert(net, News { skip: [Some(0); 4], now: [true; 4], ..Default::default() });
        }
    }
}

/// What one player says about cars, and what it may.
pub(crate) struct Reporting {
    conditions: Bucket,
    fittings: Bucket,
    dent_bytes: Bucket,
    dents: DentParts,
    /// Its own car's, by model: status and parts as `VehicleStatus` and `VehicleLook` name them, plate and dents.
    own: OwnCar,
}

#[derive(Default)]
struct OwnCar {
    status: Option<(u32, Event)>,
    look: Option<(u32, Event)>,
    model: u32,
    sheet: Sheet,
}

impl Default for Reporting {
    fn default() -> Self {
        Reporting { conditions: Bucket::new(CONDITIONS.1), fittings: Bucket::new(FITTINGS.1), dent_bytes: Bucket::new(DENT_BYTES.1), dents: DentParts::default(), own: OwnCar::default() }
    }
}

impl Player {
    /// The model of the car it drives.
    fn drives(&self) -> Option<u32> {
        self.state.and_then(|(_, s)| s.vehicle).filter(|v| v.seat == 0).map(|v| v.model)
    }

    /// Notes the status or parts it sent of its own car (`VehicleStatus`, `VehicleLook` under key 0).
    pub(crate) fn note_own_car(&mut self, ev: &Event) {
        let Some(model) = self.drives() else { return };
        match ev {
            Event::VehicleStatus { .. } => self.cars.own.status = Some((model, ev.clone())),
            Event::VehicleLook { .. } => self.cars.own.look = Some((model, ev.clone())),
            _ => {}
        }
    }

    /// What a joiner needs to know of the car it drives now.
    pub(crate) fn own_car_events(&self) -> Vec<Event> {
        let Some(model) = self.drives() else { return Vec::new() };
        let own = &self.cars.own;
        let mut out: Vec<Event> = [&own.status, &own.look].into_iter().flatten().filter(|(m, _)| *m == model).map(|(_, ev)| ev.clone()).collect();
        if own.model == model {
            out.extend(own.sheet.events(CarRef::Player { id: self.id, model }, [0; 4]));
        }
        out
    }

    /// Tells its game about a car, behind what still waits: the car's spawn may be there. Newer news of the same thing
    /// takes the place of older, and of dents of which some parts have left already.
    pub(crate) fn tell_car(&mut self, evs: &[Event]) {
        if let Some(first) = evs.first().and_then(subject) {
            self.backlog.retain(|b| subject(b) != Some(first));
        }
        self.backlog.extend(evs.iter().cloned());
    }

    /// Has its game change a car it owns. What still waits and no longer matters is left out, so that a script that sets
    /// something all the time doesn't fill the queue of a slow player.
    fn set_car(&mut self, net: NetId, sets: &[Event]) {
        for set in sets {
            if let Event::CarSet { change, epoch, .. } = set {
                self.backlog.retain(|b| !matches!(b, Event::CarSet { net: n, epoch: e, change: old, .. } if *n == net && e == epoch && change.replaces(old)));
            }
            self.backlog.push_back(set.clone());
        }
    }
}

impl Server {
    /// `SetVehicleDoorsLocked` and its kin on the server. False for an unknown vehicle or a value no car can have.
    pub fn edit_vehicle(&mut self, net: NetId, edit: CarEdit) -> bool {
        self.net.edit_car(net, edit)
    }

    /// A player's `CarCondition`, `CarParts`, `CarPlate` or part of its dents.
    pub(crate) fn car_event(&mut self, id: u8, ev: Event, now_us: u64) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let r = &mut p.cars;
        let room = match &ev {
            Event::CarCondition { .. } => r.conditions.take(now_us, CONDITIONS.0, CONDITIONS.1),
            Event::CarDents { part: 0, parts, data, .. } => {
                let bytes = if *parts == 1 { data.len().max(64) } else { usize::from(*parts) * DENT_CHUNK };
                let ok = r.dent_bytes.take_n(now_us, DENT_BYTES.0, DENT_BYTES.1, bytes as f64);
                if !ok {
                    r.dents = DentParts::default(); // the parts that follow belong to nothing
                }
                ok
            }
            Event::CarDents { .. } => true,
            _ => r.fittings.take(now_us, FITTINGS.0, FITTINGS.1),
        };
        if !room {
            self.dropped_events += 1;
            return;
        }
        let (car, rev, what) = match ev {
            Event::CarCondition { net, epoch, rev, condition } => (CarRef::Net { net, epoch }, rev, CarReport::Condition(condition)),
            Event::CarParts { net, epoch, rev, items } => (CarRef::Net { net, epoch }, rev, CarReport::Parts(items)),
            Event::CarPlate { car, rev, plate } => (car, rev, CarReport::Plate(plate)),
            Event::CarDents { car, rev, part, parts, data } => match r.dents.push(car, rev, part, parts, &data) {
                Some(whole) => (car, rev, CarReport::Dents(whole)),
                None => return,
            },
            _ => return,
        };
        match car {
            CarRef::Net { net, epoch } => {
                if self.net.report_car(id, net, epoch, rev, what).is_err() {
                    self.dropped_events += 1;
                }
            }
            CarRef::Player { model, .. } => {
                let own = &mut r.own;
                if own.model != model {
                    (own.model, own.sheet) = (model, Sheet::default());
                }
                let of = match what {
                    CarReport::Plate(p) => {
                        own.sheet.plate = Some(p);
                        PLATE
                    }
                    CarReport::Dents(d) => {
                        own.sheet.dents = Some(d.into());
                        DENTS
                    }
                    _ => return,
                };
                let evs = own.sheet.tell(of, CarRef::Player { id, model }, 0);
                self.players.values_mut().filter(|p| p.id != id).for_each(|p| p.tell_car(&evs));
            }
        }
    }

    /// Player `id` arrived in this world with its car.
    pub(crate) fn own_car_bring(&mut self, id: u8) {
        let evs = self.players.get(&id).map(Player::own_car_events).unwrap_or_default();
        for ev in evs.chunk_by(|a, b| subject(a).is_some() && subject(a) == subject(b)) {
            self.players.values_mut().filter(|p| p.id != id).for_each(|p| p.tell_car(ev));
        }
    }

    /// Passes on what changed on cars. Called every tick, before the backlogs drain.
    pub(crate) fn cars_tick(&mut self, now_us: u64) {
        for (net, owner, sets, told, (former, all)) in self.net.take_car_news(now_us) {
            for p in self.players.values_mut().filter(|p| p.knows(net)) {
                if p.id == owner {
                    p.set_car(net, &sets);
                }
                if p.id == former {
                    for evs in all.chunk_by(|a, b| subject(a) == subject(b)) {
                        p.tell_car(evs);
                    }
                }
                for (skip, evs) in &told {
                    if *skip != p.id {
                        p.tell_car(evs);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netid::Orphan;

    #[test]
    fn a_world_holds_only_so_many_dents() {
        let mut r = Registry::default();
        let worst = Dents { groups: (0..256).collect(), points: vec![[1.0; 3]; 2048] }.pack().unwrap();
        let fit = MAX_WORLD_DENTS / worst.len();
        let mut last = NetId::NONE;
        for i in 0..=fit {
            last = r.create(1, net_kind::VEHICLE, 7, [0.0; 3], Orphan::Keep, 0).unwrap();
            assert_eq!(r.edit_car(last, CarEdit::Dents(worst.clone())), i < fit, "{i}");
        }
        assert!(r.edit_car(last, CarEdit::Dents(Vec::new())));
        r.bring_car(last, Sheet { plate: Some(Plate::new("A")), dents: Some(worst.clone().into()), ..Default::default() });
        assert_eq!(r.get(last).unwrap().sheet(), Some(&Sheet { plate: Some(Plate::new("A")), ..Default::default() }));
        assert_eq!(r.report_car(1, last, 1, 1, CarReport::Dents(worst.clone())), Err(WriteReject::BadValue));
        // One that has as many gets others in their place.
        assert!(r.edit_car(NetId { index: 1, gen: 1 }, CarEdit::Dents(worst)));
    }
}
