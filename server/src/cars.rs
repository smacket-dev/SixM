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

use std::collections::BTreeMap;
use std::sync::Arc;

use revived_net::proto::car::{valid_parts, CarRef, Change, Condition, DentParts, Dents, Plate, Sheet, DENT_CHUNK};
use revived_net::proto::{net_kind, Event, NetId};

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
/// Most bytes of dents the cars of one routing bucket have together.
pub const MAX_WORLD_DENTS: usize = 4 << 20;

/// What the server holds of one network vehicle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Car {
    /// Raised by every change a script makes.
    pub rev: u16,
    pub sheet: Sheet,
    /// When owners' reports of its condition and dents may be passed on again.
    next_us: [u64; 2],
}

/// What a script does to a car.
#[derive(Clone, Debug, PartialEq)]
pub enum CarEdit {
    Change(Change),
    Parts(Vec<u32>),
    Plate(Plate),
    /// Packed ([`Dents::pack`]).
    Dents(Vec<u8>),
}

/// What an owner says of its car.
#[derive(Clone, Debug, PartialEq)]
pub enum CarReport {
    Condition(Condition),
    Parts(Vec<u32>),
    Plate(Plate),
    Dents(Vec<u8>),
}

/// The kinds of news of a car, by index.
const CONDITION: usize = 0;
const PARTS: usize = 1;
const PLATE: usize = 2;
const DENTS: usize = 3;

/// What of a car is still to be told.
#[derive(Clone, Debug, Default)]
pub(crate) struct News {
    /// Who not to tell, by kind: who said it. 0 tells everyone.
    skip: [Option<u8>; 4],
    /// Changes for its owner to carry out.
    sets: Vec<(u16, Change)>,
    /// A script's change waits for nothing.
    now: [bool; 4],
}

impl NetEntity {
    /// SixM v0.2 (protocol 38): what is known of a vehicle's locks, damage, parts, plate, dents and fuel.
    pub fn sheet(&self) -> Option<&Sheet> {
        self.car.as_ref().map(|c| &c.sheet)
    }

    /// The events that tell a game all of it.
    pub(crate) fn car_events(&self) -> Vec<Event> {
        self.car.as_ref().map(|c| c.sheet.events(self.id, self.epoch, c.rev)).unwrap_or_default()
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
        let sheet = &mut self.car_mut(net).expect("checked").sheet;
        let (kind, same) = match what {
            CarReport::Condition(c) => (CONDITION, sheet.condition.replace(c) == Some(c)),
            CarReport::Plate(p) => (PLATE, sheet.plate.replace(p) == Some(p)),
            CarReport::Parts(items) => {
                let same = sheet.parts.as_ref() == Some(&items);
                sheet.parts = Some(items);
                (PARTS, same)
            }
            CarReport::Dents(d) => {
                let same = sheet.dents.as_deref().unwrap_or(&[]) == &d[..];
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
        if epoch != e.epoch || rev != e.car.as_ref().map_or(0, |c| c.rev) {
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
        let ok = match &edit {
            CarEdit::Change(c) => c.is_valid(),
            CarEdit::Parts(items) => valid_parts(items),
            CarEdit::Plate(p) => p.is_valid(),
            CarEdit::Dents(d) => self.dents_fit(e, d),
        };
        if !ok {
            return false;
        }
        let car = self.car_mut(net).expect("checked");
        car.rev = car.rev.wrapping_add(1);
        let (rev, sheet) = (car.rev, &mut car.sheet);
        // Its owner is told what to do to it, or, of what is set as a whole, what everyone is told.
        let (kinds, change): (&[(usize, u8)], _) = match edit {
            CarEdit::Change(c) => {
                sheet.condition = Some(c.apply(&sheet.condition.unwrap_or_default()));
                if c == Change::Fix {
                    sheet.dents = Some(Arc::from([]));
                    (&[(CONDITION, owner), (DENTS, owner)], Some(c))
                } else {
                    (&[(CONDITION, owner)], Some(c))
                }
            }
            CarEdit::Parts(items) => {
                sheet.parts = Some(items);
                (&[(PARTS, 0)], None)
            }
            CarEdit::Plate(p) => {
                sheet.plate = Some(p);
                (&[(PLATE, 0)], None)
            }
            CarEdit::Dents(d) => {
                sheet.dents = Some(d.into());
                (&[(DENTS, 0)], None)
            }
        };
        let news = self.car_news.entry(net).or_default();
        for &(kind, skip) in kinds {
            news.skip[kind] = Some(if news.skip[kind].is_none_or(|s| s == skip) { skip } else { 0 });
            news.now[kind] = true;
        }
        if let Some(c) = change.filter(|_| owner != 0) {
            news.sets.push((rev, c));
        }
        true
    }

    /// `net` has another owner: it hears everything that wasn't told yet as news, not as something to do.
    pub(crate) fn car_new_owner(&mut self, net: NetId) {
        if let Some(n) = self.car_news.get_mut(&net) {
            n.skip.iter_mut().flatten().for_each(|s| *s = 0);
            n.sets.clear();
        }
    }

    /// What is to be told now: the car, its owner, and for each event who not to tell. The first list is for the owner
    /// only.
    fn take_car_news(&mut self, now_us: u64) -> Vec<(NetId, u8, Vec<Event>, Vec<(u8, Vec<Event>)>)> {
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
                let s = &car.sheet;
                let of = CarRef::Net { net, epoch };
                let evs = match kind {
                    CONDITION => s.condition.map(|condition| Event::CarCondition { net, epoch, rev: car.rev, condition }).into_iter().collect(),
                    PARTS => s.parts.clone().map(|items| Event::CarParts { net, epoch, rev: car.rev, items }).into_iter().collect(),
                    PLATE => s.plate.map(|plate| Event::CarPlate { car: of, rev: car.rev, plate }).into_iter().collect(),
                    _ => Dents::events(of, car.rev, s.dents.as_deref().unwrap_or(&[])),
                };
                told.push((skip, evs));
            }
            if news.skip.iter().any(Option::is_some) {
                later.insert(net, News { now: [false; 4], ..news });
            }
            out.push((net, owner, sets, told));
        }
        self.car_news = later;
        out
    }

    fn car_owner_epoch(&self, net: NetId) -> Option<(u8, u16)> {
        self.get(net).filter(|e| e.car.is_some()).map(|e| (e.owner, e.epoch))
    }

    /// Everything `from` knew of a car, for the same car in another world or one that was saved. Nobody is told: it goes
    /// with the spawn.
    pub(crate) fn bring_car(&mut self, net: NetId, sheet: Sheet) {
        if !sheet.is_empty() && self.vehicle(net).is_ok() {
            self.car_mut(net).expect("just found").sheet = sheet;
            self.car_news.insert(net, News { skip: [Some(0); 4], now: [true; 4], sets: Vec::new() });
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
    plate: Option<Plate>,
    dents: Option<Arc<[u8]>>,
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
            let car = CarRef::Player { id: self.id, model };
            out.extend(own.plate.map(|plate| Event::CarPlate { car, rev: 0, plate }));
            out.extend(own.dents.iter().filter(|d| !d.is_empty()).flat_map(|d| Dents::events(car, 0, d)));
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
                    (own.model, own.plate, own.dents) = (model, None, None);
                }
                let car = CarRef::Player { id, model };
                let evs = match what {
                    CarReport::Plate(plate) => {
                        own.plate = Some(plate);
                        vec![Event::CarPlate { car, rev: 0, plate }]
                    }
                    CarReport::Dents(d) => {
                        let evs = Dents::events(car, 0, &d);
                        own.dents = Some(d.into());
                        evs
                    }
                    _ => return,
                };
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
        for (net, owner, sets, told) in self.net.take_car_news(now_us) {
            for p in self.players.values_mut().filter(|p| p.knows(net)) {
                if p.id == owner {
                    p.backlog.extend(sets.iter().cloned());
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
        assert_eq!(r.report_car(1, last, 1, 1, CarReport::Dents(worst.clone())), Err(WriteReject::BadValue));
        // One that has as many gets others in their place.
        assert!(r.edit_car(NetId { index: 1, gen: 1 }, CarEdit::Dents(worst)));
    }
}
