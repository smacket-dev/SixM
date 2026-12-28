//! SixM v0.2: a receiver's view of the world's network entities (docs/protocol.md "Network entities").
//!
//! Feeds on the server's `NetSpawn`, `NetOwner` and `NetDelete` events and its relayed `Entities` writes.
//! A write is applied only if its id names the live entity (same slot and generation), its epoch is the
//! entity's current one, and it is not older than the newest applied (by the relay's server time). So a
//! late relay from before a migration, a delete or a slot reuse never moves the next entity. Keys are
//! [`NetId`]s, never the receiving game's local handles: binding those is the caller's job.

use std::collections::BTreeMap;
use std::sync::Arc;

use revived_proto::car::{kind, CarRef, Edit, DentParts, Plate, Sheet};
use revived_proto::{EntityWrite, Event, NetId, VehicleExt};

#[derive(Clone, Debug, PartialEq)]
pub struct NetEntityView {
    pub id: NetId,
    pub kind: u8,
    pub model: u32,
    pub owner: u8,
    pub epoch: u16,
    pub pos: [f64; 3],
    /// Newest applied write and its relay's server time.
    pub last: Option<(u64, EntityWrite)>,
    /// SixM v0.2 (protocol 11): a vehicle's class (`revived_proto::veh_class`), boat, aircraft or train state and
    /// the engine of its train, from the server's newest `NetVehicle`.
    pub vehicle: Option<(u8, VehicleExt, NetId)>,
    /// SixM v0.2 (protocol 38): a vehicle's locks, damage, fuel, parts, plate and dents as last heard, and the revision
    /// its owner's reports must carry.
    pub sheet: Sheet,
    pub rev: [u16; 4],
    /// The newest relay heard when it spawned: an older one is about the slot's last entity, which may have had
    /// this very id in another routing bucket.
    since: u64,
}

/// SixM v0.2 (protocol 38): what is known of the car a player drives that isn't a network entity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerCar {
    pub model: u32,
    pub plate: Option<Plate>,
    /// Packed; empty: none.
    pub dents: Option<Arc<[u8]>>,
}

#[derive(Clone, Debug, Default)]
pub struct NetView {
    live: BTreeMap<u16, NetEntityView>,
    /// Server time of the newest relay heard in this session.
    newest: u64,
    /// `NetCreate` request number -> the id the server gave it (for the creator to bind its local entity).
    pub created: BTreeMap<u16, NetId>,
    /// Writes ignored: unknown or stale id, old epoch, or older than one applied.
    pub ignored: u64,
    /// SixM v0.2 (protocol 38): by player.
    player_cars: BTreeMap<u8, PlayerCar>,
    dents: DentParts,
}

impl NetView {
    /// SixM v0.2 (protocol 38): the car player `id` was last said to drive.
    pub fn player_car(&self, id: u8) -> Option<&PlayerCar> {
        self.player_cars.get(&id)
    }

    pub fn player_cars(&self) -> impl Iterator<Item = u8> + '_ {
        self.player_cars.keys().copied()
    }

    fn vehicle_mut(&mut self, net: NetId) -> Option<&mut NetEntityView> {
        self.live.get_mut(&net.index).filter(|e| e.id == net)
    }

    /// SixM v0.2 (protocol 38): notes what this receiver reported as the owner.
    pub fn own_sheet(&mut self, net: NetId, sheet: Sheet) {
        if let Some(e) = self.vehicle_mut(net) {
            e.sheet = sheet;
        }
    }

    /// What `car` names, with what was said about another car of that player forgotten.
    fn about(&mut self, car: CarRef, kind: usize, rev: u16, set: impl FnOnce(&mut Option<Plate>, &mut Option<Arc<[u8]>>)) {
        match car {
            CarRef::Net { net, .. } => {
                if let Some(e) = self.vehicle_mut(net) {
                    e.rev[kind] = rev;
                    set(&mut e.sheet.plate, &mut e.sheet.dents);
                }
            }
            CarRef::Player { id, model } => {
                let c = self.player_cars.entry(id).or_default();
                if c.model != model {
                    *c = PlayerCar { model, ..Default::default() };
                }
                set(&mut c.plate, &mut c.dents);
            }
        }
    }

    pub fn get(&self, net: NetId) -> Option<&NetEntityView> {
        self.live.get(&net.index).filter(|e| e.id == net)
    }

    pub fn entities(&self) -> impl Iterator<Item = &NetEntityView> {
        self.live.values()
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    /// A new session: nothing from the old one is valid.
    pub fn clear(&mut self) {
        self.live.clear();
        self.created.clear();
        self.newest = 0;
        self.player_cars.clear();
        self.dents = DentParts::default();
    }

    /// Applies one server event; others are ignored. Returns true if it was a network entity event.
    pub fn apply_event(&mut self, ev: &Event) -> bool {
        match *ev {
            Event::NetSpawn { net, owner, epoch, req, kind, model, pos } => {
                // A spawn for a slot we hold under an older generation replaces it (we missed nothing: the
                // delete is reliable and ordered before it, but a new session's backlog may skip it).
                let older = self.live.get(&net.index).is_some_and(|e| e.id.gen != net.gen || e.epoch != epoch || e.owner != owner);
                if older || !self.live.contains_key(&net.index) {
                    self.live.insert(net.index, NetEntityView { id: net, kind, model, owner, epoch, pos: pos.map(f64::from), last: None, vehicle: None, sheet: Sheet::default(), rev: [0; 4], since: self.newest });
                }
                if req != 0 {
                    self.created.insert(req, net);
                }
                true
            }
            Event::NetOwner { net, owner, epoch } => {
                if let Some(e) = self.live.get_mut(&net.index).filter(|e| e.id == net) {
                    e.owner = owner;
                    e.epoch = epoch;
                }
                true
            }
            Event::NetDelete { net } => {
                if self.get(net).is_some() {
                    self.live.remove(&net.index);
                    for e in self.live.values_mut() {
                        if let Some(v) = e.vehicle.as_mut().filter(|v| v.2 == net) {
                            v.2 = NetId::NONE;
                        }
                    }
                }
                true
            }
            // Reliable and in order from the server, so the newest one wins whatever its epoch.
            Event::NetVehicle { net, class, ext, engine, .. } => {
                if let Some(e) = self.live.get_mut(&net.index).filter(|e| e.id == net) {
                    e.vehicle = Some((class, ext, engine));
                }
                true
            }
            // SixM v0.2 (protocol 38). As above. Its owner hears of a script's change by `CarSet`.
            Event::CarCondition { net, rev, condition, .. } => {
                if let Some(e) = self.vehicle_mut(net) {
                    (e.sheet.condition, e.rev[kind::CONDITION]) = (Some(condition), rev);
                }
                true
            }
            Event::CarSet { net, rev, change, .. } => {
                if let Some(e) = self.vehicle_mut(net) {
                    e.sheet.edit(Edit::Change(change));
                    e.rev[kind::CONDITION] = rev;
                }
                true
            }
            Event::CarParts { net, rev, ref items, .. } => {
                if let Some(e) = self.vehicle_mut(net) {
                    (e.sheet.parts, e.rev[kind::PARTS]) = (Some(items.clone()), rev);
                }
                true
            }
            Event::CarPlate { car, rev, plate } => {
                self.about(car, kind::PLATE, rev, |p, _| *p = Some(plate));
                true
            }
            Event::CarDents { car, rev, part, parts, ref data } => {
                if let Some(whole) = self.dents.push(car, rev, part, parts, data) {
                    self.about(car, kind::DENTS, rev, |_, d| *d = Some(whole.into()));
                }
                true
            }
            // Whoever had this number before took their car along.
            Event::Join { id, .. } | Event::Leave { id } => {
                self.player_cars.remove(&id);
                false
            }
            _ => false,
        }
    }

    /// SixM v0.2 (protocol 11): the carriages of the train `engine` pulls, front to back (by carriage index).
    pub fn train(&self, engine: NetId) -> Vec<NetId> {
        let mut cars: Vec<(u8, NetId)> = self.live.values().filter_map(|e| e.vehicle.filter(|v| v.2 == engine && !engine.is_none()).map(|v| (v.1.carriage, e.id))).collect();
        cars.sort();
        cars.into_iter().map(|(_, n)| n).collect()
    }

    /// Applies a relayed write stamped with the relay's `server_time_us`. Returns whether it was applied.
    pub fn apply_write(&mut self, server_time_us: u64, w: &EntityWrite) -> bool {
        self.newest = self.newest.max(server_time_us);
        let ok = match self.live.get_mut(&w.net.index) {
            Some(e) if e.id == w.net && e.epoch == w.epoch && server_time_us >= e.since && e.last.is_none_or(|(t, _)| server_time_us >= t) => {
                e.pos = w.pos;
                e.last = Some((server_time_us, *w));
                true
            }
            _ => false,
        };
        if !ok {
            self.ignored += 1;
        }
        ok
    }

    /// Notes a write this receiver sent as the owner. The server doesn't relay it back, and the view must go on
    /// from there when someone else becomes the owner.
    pub fn apply_own(&mut self, w: &EntityWrite) {
        if let Some(e) = self.live.get_mut(&w.net.index).filter(|e| e.id == w.net && e.epoch == w.epoch) {
            e.pos = w.pos;
            e.last = Some((e.last.map_or(e.since, |(t, _)| t), *w));
        }
    }

    /// Notes a vehicle state this receiver reported as the owner.
    pub fn own_vehicle(&mut self, net: NetId, class: u8, ext: VehicleExt) {
        if let Some(e) = self.live.get_mut(&net.index).filter(|e| e.id == net) {
            e.vehicle = Some((class, ext, e.vehicle.map_or(NetId::NONE, |v| v.2)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_proto::car::{Change, Condition, Dents};

    #[test]
    fn a_car_keeps_what_was_said_about_it_until_it_goes() {
        let mut v = NetView::default();
        v.apply_event(&spawn(A, 1, 1));
        let hurt = Condition { doors_broken: 1, ..Default::default() };
        v.apply_event(&Event::CarCondition { net: A, epoch: 1, rev: 3, condition: hurt });
        let bent = Dents { groups: vec![4], points: vec![[1.0; 3]] }.pack().unwrap();
        Dents::events(CarRef::Net { net: A, epoch: 1 }, 3, &bent).iter().for_each(|e| assert!(v.apply_event(e)));
        let e = v.get(A).unwrap();
        assert_eq!((e.rev[0], e.sheet.condition, e.sheet.dents.as_deref()), (3, Some(hurt), Some(&bent[..])));
        v.apply_event(&Event::CarSet { net: A, epoch: 1, rev: 4, change: Change::Fix });
        let e = v.get(A).unwrap();
        assert_eq!((e.rev[0], e.sheet.condition, e.sheet.dents.as_deref()), (4, Some(Condition::default()), Some(&[][..])));
        v.apply_event(&spawn(NetId { index: 1, gen: 2 }, 1, 1));
        assert!(v.entities().all(|e| e.sheet.is_empty()));
        // A player's own car, by its model.
        let plate = |model| Event::CarPlate { car: CarRef::Player { id: 5, model }, rev: 0, plate: Plate::new("A") };
        v.apply_event(&plate(7));
        Dents::events(CarRef::Player { id: 5, model: 8 }, 0, &bent).iter().for_each(|e| assert!(v.apply_event(e)));
        assert_eq!(v.player_car(5), Some(&PlayerCar { model: 8, plate: None, dents: Some(bent.into()) }));
        v.apply_event(&Event::Leave { id: 5 });
        assert_eq!(v.player_car(5), None);
    }

    const A: NetId = NetId { index: 1, gen: 1 };

    fn spawn(net: NetId, owner: u8, epoch: u16) -> Event {
        Event::NetSpawn { net, owner, epoch, req: 0, kind: 1, model: 7, pos: [0.0; 3] }
    }

    fn w(net: NetId, epoch: u16, x: f64) -> EntityWrite {
        EntityWrite { net, epoch, pos: [x, 0.0, 0.0], ..Default::default() }
    }

    #[test]
    fn late_writes_from_before_a_migration_or_reuse_are_ignored() {
        let mut v = NetView::default();
        v.apply_event(&spawn(A, 1, 1));
        assert!(v.apply_write(10, &w(A, 1, 1.0)));
        assert!(!v.apply_write(5, &w(A, 1, 0.5)), "older relay");
        v.apply_event(&Event::NetOwner { net: A, owner: 2, epoch: 2 });
        assert!(!v.apply_write(20, &w(A, 1, 9.0)), "previous owner's epoch");
        assert!(v.apply_write(21, &w(A, 2, 2.0)));
        v.apply_event(&Event::NetDelete { net: A });
        let b = NetId { index: 1, gen: 2 };
        v.apply_event(&spawn(b, 3, 1));
        assert!(!v.apply_write(30, &w(A, 1, 9.0)), "the slot's previous generation");
        assert!(!v.apply_write(30, &w(A, 2, 9.0)));
        assert!(v.apply_write(30, &w(b, 1, 3.0)));
        assert_eq!(v.get(b).unwrap().pos, [3.0, 0.0, 0.0]);
        assert!(v.get(A).is_none());
        assert_eq!(v.ignored, 4);
    }

    #[test]
    fn a_late_relay_never_moves_the_same_id_of_another_world() {
        let mut v = NetView::default();
        v.apply_event(&spawn(A, 1, 1));
        assert!(v.apply_write(50, &w(A, 1, 1.0)));
        // The player moves to a bucket whose first entity has the same slot, generation and epoch.
        v.apply_event(&Event::NetDelete { net: A });
        v.apply_event(&spawn(A, 1, 1));
        assert!(!v.apply_write(40, &w(A, 1, 1.0)), "sent before the move");
        assert!(v.apply_write(60, &w(A, 1, 7.0)));
        v.apply_own(&w(A, 1, 8.0));
        v.apply_own(&w(A, 2, 9.0));
        assert_eq!(v.get(A).unwrap().pos[0], 8.0, "own writes count under the current epoch only");
        assert!(!v.apply_write(55, &w(A, 1, 1.0)) && v.apply_write(61, &w(A, 1, 2.0)));
    }

    #[test]
    fn creator_learns_the_id_of_its_request() {
        let mut v = NetView::default();
        v.apply_event(&Event::NetSpawn { net: A, owner: 1, epoch: 1, req: 42, kind: 2, model: 7, pos: [1.0, 2.0, 3.0] });
        assert_eq!(v.created.get(&42), Some(&A));
        // A stale delete or owner change for an id we don't hold changes nothing.
        v.apply_event(&Event::NetDelete { net: NetId { index: 1, gen: 9 } });
        v.apply_event(&Event::NetOwner { net: NetId { index: 1, gen: 9 }, owner: 4, epoch: 9 });
        assert_eq!(v.get(A).map(|e| (e.owner, e.epoch)), Some((1, 1)));
    }
}
