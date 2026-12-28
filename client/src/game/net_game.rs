//! SixM v0.2: network entities in this game (`docs/sixm/entity-sync.md`): the vehicles, peds and props the server made,
//! under the handles the script runtime chose for them.
//!
//! What should be where is decided in `crates/sixm-lua-client/src/entities.rs`; this file only carries it out on the game
//! thread. Other players' entities follow [`bridge::FOLLOW`] as `sixm::steer` says, a vehicle another player drives is
//! that player's car (`World::drive_car`), and nobody is left in a vehicle that is deleted. The players' own cars,
//! traffic copies and the clearing of this game's population leave all of them alone.
//!
//! Vehicles are touched only once the world has finished making them (`Car::settle`), as every other vehicle SixM makes.
//! NOT verified in game.
use super::script_game::Ent;
use super::*;
use crate::sixm::{game_bridge as bridge, steer};
use revived_proto::{veh_class, VehicleExt};
use sixm_lua_client::{Entity, EntityKind, Motion, LOCAL_PED};

/// `SET_ENTITY_ROTATION(entity, vector3 radians, order, p3)` as both native databases have it (docs/sixm/natives.md).
/// Radians, unlike GTA V: ViceHook and VI:MP both found that in the game.
/// Without it, entities are only turned about the vertical.
const N_SET_ENTITY_ROTATION: u64 = 0x0121_BBE1_6337_CEB2;
/// Pitch, then roll, then yaw, as GTA V's scripts number it.
const ROTATION_ORDER: i32 = 2;
/// A vehicle about to be deleted waits this long for the people in it to be out.
const EMPTY_WAIT: Duration = Duration::from_secs(2);
/// A vehicle has to be this old before anything moves it (as `drive_car`).
const YOUNG: Duration = Duration::from_millis(500);
/// A standing vehicle that hasn't come closer to its place for this long is blocked.
const STUCK: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(super) struct NetGame {
    /// Handles of network entities.
    handles: BTreeSet<Entity>,
    /// Vehicles to delete once they are empty.
    emptying: Vec<(Ent, Instant)>,
    /// What each vehicle's owner said about it and hasn't been applied yet.
    wanted: BTreeMap<Entity, (u8, VehicleExt)>,
    /// Where vehicles the world hasn't finished yet are to be put.
    placing: BTreeMap<Entity, Motion>,
    /// How each entity others own has been doing.
    walk: BTreeMap<Entity, Walk>,
}

#[derive(Default)]
struct Walk {
    /// The closest a standing vehicle got to its place, and when.
    best: Option<(f32, Instant)>,
    /// A ped's last walk or stand task: when, and where to (`None`: standing).
    task: Option<(Instant, Option<Vec3>)>,
    /// Since when a ped is too far from its place.
    off: Option<Instant>,
}

impl NetGame {
    pub(super) fn forget(&mut self, e: Entity) {
        self.handles.remove(&e);
        self.wanted.remove(&e);
        self.placing.remove(&e);
        self.walk.remove(&e);
    }

    pub(super) fn emptying(&self) -> impl Iterator<Item = usize> + '_ {
        self.emptying.iter().map(|(e, _)| e.ptr)
    }
}

fn vec3(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

/// Where a live entity is, how it is turned and how fast it goes.
///
/// # Safety
/// `ptr` must be a live entity, on the game thread.
unsafe fn motion_of(ptr: usize) -> Motion {
    let v = engine::velocity(ptr).unwrap_or(Vec3::new(0.0, 0.0, 0.0));
    Motion { pos: super::super::vehicle::place(ptr), rot: super::super::vehicle::rotation(ptr), vel: [v.x, v.y, v.z] }
}

impl super::script_game::ScriptGame {
    /// Whether game vehicle `ptr` is the copy of a network vehicle: it stays the server's when its driver gets out, not
    /// a parked car of ours.
    pub(super) fn net_vehicle(&self, ptr: usize) -> bool {
        self.net.emptying().any(|p| p == ptr) || self.ents.iter().any(|(e, x)| x.ptr == ptr && self.net.handles.contains(e))
    }
}

impl World {
    /// A network entity just made.
    pub(super) fn net_mark(&mut self, e: Entity) {
        self.script.net.handles.insert(e);
    }

    /// The live network vehicles a player can sit in.
    pub(super) fn net_cars(&self) -> Vec<usize> {
        let ents = self.script.net.handles.iter().filter_map(|e| self.script.ents.get(e));
        ents.filter(|x| x.kind == EntityKind::Vehicle && x.slot.is_some() && engine::Pool::Vehicles.slot_of(x.ptr) == x.slot).map(|x| x.ptr).collect()
    }

    /// The same with those about to go: none of them is a spare car for another player.
    pub(super) fn net_vehicles(&self) -> Vec<usize> {
        self.net_cars().into_iter().chain(self.script.net.emptying()).collect()
    }

    /// Whether the world has finished vehicle `ptr`, so that it may be touched.
    ///
    /// # Safety
    /// `ptr` must be a live vehicle, on the game thread.
    pub(super) unsafe fn net_ready(&mut self, ptr: usize) -> bool {
        let Some(c) = self.test_cars.iter_mut().find(|c| c.ptr == ptr) else { return true };
        if !(c.live() && c.settle()) {
            return false;
        }
        if !c.awake {
            c.awake = engine::add_entity_to_world_and_wake(ptr);
        }
        c.born.elapsed() >= YOUNG
    }

    /// The network vehicle player `id` drives becomes that player's car, in place of one of our making. Returns false
    /// while `drive_car` has nothing to do this tick.
    ///
    /// # Safety
    /// `body` must be a live ped, on the game thread.
    pub(super) unsafe fn net_car(&mut self, id: u8, model: u32, body: usize) -> bool {
        let handle = bridge::NET_DRIVERS.lock().ok().and_then(|d| d.get(&id).copied());
        let net = handle.and_then(|e| self.script_ent(0, e)).filter(|(_, k)| *k == EntityKind::Vehicle).map(|(ptr, _)| ptr);
        let had = self.cars.get(&id).map(|c| c.ptr);
        let Some(ptr) = net else {
            if had.is_some_and(|p| self.script.net_vehicle(p)) {
                self.cars.remove(&id); // no longer theirs; it stays as it is
            }
            return true;
        };
        if had == Some(ptr) {
            return true;
        }
        if !self.net_ready(ptr) {
            return false;
        }
        // Someone else's until now (they changed seats).
        self.cars.retain(|_, c| c.ptr != ptr);
        self.parked.retain(|c| c.ptr != ptr);
        if had.is_some() && engine::ped_vehicle(body) != Some(ptr) {
            // Out of the car we made for them first: deleting a car can take who sits in it.
            engine::seat_ped(body, ptr, 0);
            if engine::ped_vehicle(body) == had {
                return false;
            }
        }
        if let Some(own) = self.cars.remove(&id) {
            own.remove();
        }
        self.entry_wait.remove(&id);
        self.cars.insert(id, Car { slot: engine::Pool::Vehicles.slot_of(ptr), settled: None, finished: false, ptr, model, params: None, born: Instant::now(), awake: true, seated: false, adopted: true, started: false, last_heading: None });
        true
    }

    /// Puts entity `e` somewhere, a vehicle once the world has finished making it.
    ///
    /// # Safety
    /// `ptr` must be the live entity behind `e`, on the game thread.
    pub(super) unsafe fn net_put(&mut self, e: Entity, ptr: usize, kind: EntityKind, m: &Motion) {
        if kind == EntityKind::Vehicle && !self.net_ready(ptr) {
            self.script.net.placing.insert(e, *m);
        } else {
            self.script.net.placing.remove(&e);
            self.net_place(ptr, kind, m);
        }
    }

    /// Where scripts are told entity `e` is: where it is about to be put, else where the game has it.
    ///
    /// # Safety
    /// As [`motion_of`].
    pub(super) unsafe fn net_motion(&self, e: Entity, ptr: usize) -> Motion {
        self.script.net.placing.get(&e).copied().unwrap_or_else(|| motion_of(ptr))
    }

    /// Puts an entity somewhere, turned and moving as `m` says.
    ///
    /// # Safety
    /// `ptr` must be a live entity of this kind, on the game thread.
    unsafe fn net_place(&mut self, ptr: usize, kind: EntityKind, m: &Motion) {
        let at = vec3(m.pos);
        if kind == EntityKind::Ped {
            engine::set_ped_position(ptr, at, true);
            engine::set_ped_heading(ptr, (m.heading() as f32).to_radians());
        } else {
            engine::set_entity_position(ptr, at, true);
            let [pitch, roll, yaw] = steer::degrees(m.rot);
            let turn = self.native(N_SET_ENTITY_ROTATION).filter(|_| pitch.abs() > 1.0 || roll.abs() > 1.0 || super::super::vehicle::upright(ptr) < 0.99);
            match turn {
                Some(n) => {
                    cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).vec3(Vec3::new(pitch.to_radians(), roll.to_radians(), yaw.to_radians())).i32(ROTATION_ORDER).bool(true), 0);
                }
                None => {
                    engine::set_entity_heading(ptr, (m.heading() as f32).to_radians());
                }
            }
        }
        if kind != EntityKind::Object || m.vel != [0.0; 3] {
            engine::set_velocity(ptr, Vec3::new(m.vel[0], m.vel[1], m.vel[2]));
        }
        if kind == EntityKind::Vehicle {
            wake_physics(ptr);
        }
    }

    /// What a vehicle's owner, or a script, said about it: applied once the vehicle is ready.
    pub(super) fn net_vehicle_state(&mut self, e: Entity, class: u8, ext: VehicleExt) {
        self.script.net.wanted.insert(e, (class, ext));
    }

    /// Deletes a script or network vehicle, once nobody sits in it.
    ///
    /// # Safety
    /// `x` must be a live vehicle, on the game thread.
    pub(super) unsafe fn net_delete_vehicle(&mut self, x: Ent) {
        // A player driving it gets a car of our making, if they still drive.
        self.cars.retain(|_, c| c.ptr != x.ptr);
        self.parked.retain(|c| c.ptr != x.ptr);
        if self.net_empty(x.ptr) {
            self.net_delete_now(x.ptr);
        } else {
            self.script.net.emptying.push((x, Instant::now()));
        }
    }

    /// Asks the player, other players' bodies and scripts' peds out of `veh`. True if none is in it.
    unsafe fn net_empty(&self, veh: usize) -> bool {
        let local = engine::local_ped();
        let peds = self.script.ents.values().filter(|x| x.kind == EntityKind::Ped && x.slot.is_some() && engine::Pool::Peds.slot_of(x.ptr) == x.slot).map(|x| x.ptr);
        let bodies = self.actors.values().filter(|a| a.live()).map(|a| a.ptr);
        let inside: Vec<usize> = peds.chain(bodies).chain((local != 0).then_some(local)).filter(|p| engine::ped_vehicle(*p) == Some(veh)).collect();
        for p in &inside {
            leave_vehicle(*p, veh, true);
        }
        inside.is_empty()
    }

    unsafe fn net_delete_now(&mut self, ptr: usize) {
        self.class_forget(ptr);
        self.car_forget(ptr);
        match self.test_cars.iter().position(|c| c.ptr == ptr) {
            Some(i) => self.test_cars.remove(i).remove(),
            None => release_and_delete(ptr),
        }
    }

    /// Vehicles waiting to be empty. Every tick, scripts running or not.
    ///
    /// # Safety
    /// The game thread, inside the tick hook.
    pub(super) unsafe fn net_emptying_step(&mut self) {
        for (x, since) in std::mem::take(&mut self.script.net.emptying) {
            if x.slot.is_none() || engine::Pool::Vehicles.slot_of(x.ptr) != x.slot {
                continue; // gone already
            }
            if self.net_empty(x.ptr) || since.elapsed() >= EMPTY_WAIT {
                self.net_delete_now(x.ptr);
            } else {
                self.script.net.emptying.push((x, since));
            }
        }
    }

    /// Moves the network entities other players own, and brings vehicles in line with what was said about them.
    ///
    /// # Safety
    /// The game thread, inside the tick hook; `local` is the local ped or 0.
    pub(super) unsafe fn net_step(&mut self, local: usize) {
        // Whoever no longer drives one (dead, too far away to have a body) doesn't hold it.
        let drivers = bridge::NET_DRIVERS.lock().map(|d| d.clone()).unwrap_or_default();
        let left: Vec<u8> = self.cars.iter().filter(|(id, c)| !drivers.contains_key(id) && self.script.net_vehicle(c.ptr)).map(|(id, _)| *id).collect();
        for id in left {
            self.cars.remove(&id);
        }
        for (e, m) in std::mem::take(&mut self.script.net.placing) {
            if let Some((ptr, kind)) = self.script_ent(local, e) {
                self.net_put(e, ptr, kind, &m);
            }
        }
        for (e, (class, ext)) in std::mem::take(&mut self.script.net.wanted) {
            let Some((ptr, EntityKind::Vehicle)) = self.script_ent(local, e) else { continue };
            if !self.net_ready(ptr) {
                self.script.net.wanted.insert(e, (class, ext));
            } else if !self.cars.values().any(|c| c.ptr == ptr) {
                // (Its driver's own state says so otherwise.)
                let speed = engine::velocity(ptr).map_or(0.0, |v| (v.x * v.x + v.y * v.y + v.z * v.z).sqrt());
                self.class_renew(ptr, class, &ext, speed);
            }
        }
        let (age, list) = match bridge::FOLLOW.lock().ok().and_then(|f| f.clone()) {
            Some((at, list)) if at.elapsed() < steer::FOLLOW_AGE => (at.elapsed(), list),
            _ => (Duration::ZERO, Vec::new()),
        };
        let mut walks = std::mem::take(&mut self.script.net.walk);
        walks.retain(|e, _| list.iter().any(|(l, _)| l == e));
        for (e, m) in list {
            if e == LOCAL_PED || self.script.frozen.contains_key(&e) {
                continue; // a script here holds it
            }
            let Some((ptr, kind)) = self.script_ent(local, e) else { continue };
            let to = steer::ahead(&m, age);
            let walk = walks.entry(e).or_default();
            match kind {
                EntityKind::Vehicle => {
                    if self.cars.values().any(|c| c.ptr == ptr) || !self.net_ready(ptr) {
                        continue;
                    }
                    self.net_steer(ptr, &to, walk);
                }
                EntityKind::Object => {
                    if steer::prop_moves(&motion_of(ptr), &to) {
                        self.net_place(ptr, kind, &to);
                    }
                }
                EntityKind::Ped => {
                    let busy = self.script.playing.get(&e).is_some_and(|p| !p.is_empty());
                    self.net_walk(ptr, &to, busy, walk);
                }
            }
        }
        self.script.net.walk = walks;
    }

    unsafe fn net_steer(&mut self, ptr: usize, to: &Motion, walk: &mut Walk) {
        let now = motion_of(ptr);
        let class = super::super::vehicle::veh_type(ptr).unwrap_or(veh_class::UNKNOWN);
        let err = vec3(now.pos).distance(vec3(to.pos));
        let standing = to.vel.iter().map(|c| c * c).sum::<f32>() < 0.09;
        let blocked = standing && {
            let best = walk.best.get_or_insert((err, Instant::now()));
            if err < best.0 - 0.1 {
                *best = (err, Instant::now());
            }
            best.1.elapsed() >= STUCK
        };
        if !standing {
            walk.best = None;
        }
        // Aircraft on the ground rest on their wheels like cars.
        let flies = veh_class::is_aircraft(class) && !standing;
        match steer::vehicle(&now, to, flies, blocked) {
            steer::Steer::Rest => {}
            steer::Steer::Place => {
                self.net_place(ptr, EntityKind::Vehicle, to);
                walk.best = None;
            }
            steer::Steer::Push { vel, spin } => {
                engine::set_velocity(ptr, Vec3::new(vel[0], vel[1], vel[2]));
                if let Some(n) = self.native(N_SET_ENTITY_ANGULAR_VELOCITY) {
                    cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).vec3(Vec3::new(spin[0], spin[1], spin[2])), 0);
                } else {
                    engine::set_entity_heading(ptr, (to.heading() as f32).to_radians());
                }
            }
        }
    }

    /// A ped walks with the game's own tasks, helped along like other players' bodies. `busy`: a script's animation
    /// plays on it, which a task would end.
    unsafe fn net_walk(&mut self, ptr: usize, to: &Motion, busy: bool, walk: &mut Walk) {
        if engine::ped_vehicle(ptr).is_some() || engine::death_state(ptr) >= g::death_state::DYING {
            return;
        }
        let (pos, at) = (engine::position(ptr), vec3(to.pos));
        let (dx, dy, dz) = (at.x - pos.x, at.y - pos.y, (at.z - pos.z).abs());
        let (err, speed) = (dx.hypot(dy), to.vel[0].hypot(to.vel[1]));
        let heading = (to.heading() as f32).to_radians();
        let allowed = 1.2 + speed;
        if err > allowed || dz > 1.5 {
            walk.off.get_or_insert_with(Instant::now);
        } else {
            walk.off = None;
        }
        if err > 8.0f32.max(allowed * 2.0) || dz > 8.0 || walk.off.is_some_and(|t| t.elapsed() >= Duration::from_secs(2)) {
            engine::set_ped_position(ptr, at, true);
            engine::set_ped_heading(ptr, heading);
            (walk.off, walk.task) = (None, None);
            return;
        }
        if busy {
            return;
        }
        let handle = Handle(engine::script_handle(ptr));
        if speed < 0.3 && err <= 0.6 {
            if !matches!(walk.task, Some((t, None)) if t.elapsed() < Duration::from_secs(2)) {
                if let Some(n) = self.native(N_TASK_STAND_STILL) {
                    cmd::invoke(n, Args::new().handle(handle).i32(2600), 0);
                }
                engine::set_ped_heading(ptr, heading);
                walk.task = Some((Instant::now(), None));
            }
            return;
        }
        let goal = Vec3::new(at.x + (to.vel[0] * 0.45).clamp(-2.0, 2.0), at.y + (to.vel[1] * 0.45).clamp(-2.0, 2.0), at.z);
        let due = match walk.task {
            Some((t, Some(last))) => t.elapsed() >= Duration::from_millis(450) && (last.distance(goal) > 0.65 || t.elapsed() >= Duration::from_secs(3)),
            _ => true,
        };
        if due {
            // The gait: walk, run, sprint.
            let gait = if speed > 5.0 { 3.0 } else if speed > 2.2 { 2.0 } else { 1.0 };
            cmd::call(&g::TASK_NAV_TO_COORD, Args::new().handle(handle).vec3(goal).f32(gait), 0);
            walk.task = Some((Instant::now(), Some(goal)));
        }
        if speed > 0.3 && err > 0.05 {
            let pull = (err * 2.0).min(3.0);
            let vz = engine::velocity(ptr).map_or(0.0, |v| v.z);
            engine::set_velocity(ptr, Vec3::new(to.vel[0] + dx / err * pull, to.vel[1] + dy / err * pull, vz));
        }
    }
}
