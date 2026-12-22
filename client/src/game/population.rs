//! SixM v0.2: the game side of population control (`crate::sixm::game_bridge::POPULATION`): client scripts'
//! density multipliers, scenario types and `ClearArea`, and the server's removal of an ambient spawn its scripts
//! canceled (`entityCreating`).
//!
//! **Why SixM removes entities instead of calling the density natives.** On build 1.0.2.1 the per-frame density
//! multipliers are reset by the game every frame before SixM's tick runs, so a call from here never reaches the
//! population code (docs/research/native-handlers.md, section 3; measured in a92-10-density). What works is
//! removing the game's own NPCs and cars, as the A80 suppression already does while another player hosts, and
//! `DISABLE_AMBIENT_ROAD_POPULATION` for traffic (A-2). So a multiplier `m` keeps the share `m` of the game's own
//! ambient NPCs (or cars) near the player, picked by a stable hash of the entity's id, and removes the rest a few
//! at a time; 0 removes them all and, for traffic, turns road population off while it lasts. The per-frame
//! natives are still called, in case a later build reads them in time.
//!
//! Only entities the game made for its own population (`engine::is_ambient`) are touched: never the player, its
//! car, other players' bodies or cars, copies of a host's NPCs, script entities or entities a mission owns.
//! Nothing is culled while another player supplies the area (the A80 suppression clears everything then).
//!
//! **Build checks.** Deletion and the ambient test are VIper's, checked at install with the rest of the world
//! hooks. Scenario types need `IS_PED_ACTIVE_IN_SCENARIO` and `GET_SCENARIO_POINT_TYPE_PED_IS_USING` found by name
//! hash; without them `Feature::Scenarios` is off (`script_game.rs`). The scenario type hash the game returns is
//! assumed to be the name's `GetHashKey`, as A109's copies use it with `TASK_START_SCENARIO_IN_PLACE_HASH`
//! (still to check in game).
use super::*;
use crate::sixm::game_bridge::{self as bridge, PopulationIn};
use sixm_lua_client::{ClearArea, Density};

/// `DISABLE_AMBIENT_ROAD_POPULATION(bool, bool)` and `ENABLE_AMBIENT_ROAD_POPULATION()` (SHVI names; A-2).
const N_DISABLE_AMBIENT_ROAD_POPULATION: u64 = 0x577D_A37A_3923_3D5C;
const N_ENABLE_AMBIENT_ROAD_POPULATION: u64 = 0x1ADD_715E_436F_420B;
/// `SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(f32)` (SHVI).
const N_SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0xC729_E2B5_0120_5689;
/// Culling looks this far from the player (the ambient relay's radius).
const CULL_RADIUS_M: f32 = 150.0;
/// One culling pass every this long, removing at most these many of each kind.
const CULL_EVERY: Duration = Duration::from_millis(500);
const CULL_PEDS: usize = 8;
const CULL_CARS: usize = 3;
/// Most entities one `ClearArea` removes in a tick; the rest go on the next ticks.
const CLEAR_PER_TICK: usize = 40;
/// A removal the server asked for waits this long for the entity to be found (it may not be in the pool yet).
const REMOVE_WAIT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Population {
    road_off: bool,
    last_cull: Option<Instant>,
    /// Clears with entities left to remove.
    clearing: Vec<ClearArea>,
    /// The server's removals not found yet: (kind, key, since).
    removing: Vec<(u8, u16, Instant)>,
    pub(super) culled: u64,
    pub(super) cleared: u64,
    pub(super) removed: u64,
    pub(super) scenario_removed: u64,
}

/// Whether a multiplier keeps entity `id`: a stable share `m` of all ids.
fn keeps(id: u32, m: f32) -> bool {
    if m >= 1.0 {
        return true;
    }
    let h = id.wrapping_mul(0x9E37_79B9) ^ (id >> 16);
    (h as f64 / u32::MAX as f64) < f64::from(m.max(0.0))
}

impl World {
    /// SixM's own entities and everything else culling must never touch.
    fn population_keep(&self, local: usize) -> BTreeSet<usize> {
        let mine_car = unsafe { engine::ped_vehicle(local) };
        self.actors
            .values()
            .map(|a| a.ptr)
            .chain(self.cars.values().map(|c| c.ptr))
            .chain(self.parked.iter().map(|c| c.ptr))
            .chain(self.test_cars.iter().map(|c| c.ptr))
            .chain(self.amb_cars.values().map(|(c, _, _)| c.ptr))
            .chain(self.amb_parked.values().map(|(c, _, _)| c.ptr))
            .chain(self.amb_peds.values().map(|(a, _, _, _)| a.ptr))
            .chain(self.amb_swap.values().map(|s| s.0))
            .chain(self.local_cars.iter().copied())
            .chain(self.script.ent_ptrs())
            .chain(std::iter::once(local))
            .chain(mine_car)
            .chain(self.trainer.own_peds())
            .collect()
    }

    /// Removes an ambient car and the ambient peds in it. False if the game keeps it (a mission's, or someone
    /// who isn't population sits in it).
    unsafe fn population_drop_car(&self, car: usize, peds: &[usize], keep: &BTreeSet<usize>) -> bool {
        let inside: Vec<usize> = peds.iter().copied().filter(|p| engine::ped_vehicle(*p) == Some(car)).collect();
        if inside.iter().any(|p| keep.contains(p) || !engine::is_ambient(*p)) {
            return false;
        }
        if !engine::delete_vehicle(car) {
            return false;
        }
        for p in inside {
            engine::delete_ped(p);
        }
        true
    }

    /// Once a world tick, with the local ped. `supplied`: another player supplies this area (or the bucket's
    /// population is off), so the A80 suppression already removes the game's own population.
    pub(super) fn population_tick(&mut self, local: usize, supplied: bool) {
        let input = bridge::POPULATION.lock().ok().map(|mut p| {
            let p = p.get_or_insert_with(PopulationIn::default);
            (p.density, p.scenarios_off.clone(), std::mem::take(&mut p.clears), std::mem::take(&mut p.removals))
        });
        let Some((density, scenarios_off, clears, removals)) = input else { return };
        let hosting = AMBIENT_HOST.load(Relaxed) & 0x100 != 0;
        let now = Instant::now();
        self.population.removing.extend(removals.into_iter().map(|(k, key)| (k, key, now)));
        self.population.clearing.extend(clears);
        if self.population.removing.is_empty() && self.population.clearing.is_empty() && density == Density::default() && scenarios_off.is_empty() && !self.population.road_off {
            return;
        }
        let keep = self.population_keep(local);
        let peds = engine::Pool::Peds.live();
        let cars = engine::Pool::Vehicles.live();
        // SAFETY: the game thread inside the tick hook; every pointer comes from this tick's pool lists, and each
        // is checked ambient (spawned by the game's population, no mission owner) before it is deleted.
        unsafe {
            self.population_removals(hosting, &peds, &cars, &keep);
            self.population_clears(&peds, &cars, &keep);
            self.population_road(density, supplied);
            if !supplied && self.population.last_cull.is_none_or(|t| t.elapsed() >= CULL_EVERY) {
                self.population.last_cull = Some(now);
                self.population_cull(local, density, &scenarios_off, &peds, &cars, &keep);
            }
        }
    }

    unsafe fn population_removals(&mut self, hosting: bool, peds: &[usize], cars: &[usize], keep: &BTreeSet<usize>) {
        if !hosting {
            // Only a host reports, so only a host is asked; a request that crossed a handover is stale.
            self.population.removing.clear();
            return;
        }
        let pending = std::mem::take(&mut self.population.removing);
        for (kind, key, since) in pending {
            let pool: &[usize] = if kind == 1 { peds } else { cars };
            let found = pool.iter().copied().find(|e| (engine::entity_id(*e) & 0xffff) as u16 == key && !keep.contains(e) && engine::is_ambient(*e));
            let done = match found {
                Some(p) if kind == 1 => {
                    if engine::ped_vehicle(p).is_none() {
                        engine::delete_ped(p);
                        true
                    } else {
                        false // a driver goes with its car, or when it gets out
                    }
                }
                Some(car) => self.population_drop_car(car, peds, keep),
                None => false,
            };
            if done {
                self.population.removed += 1;
            } else if since.elapsed() < REMOVE_WAIT {
                self.population.removing.push((kind, key, since));
            }
        }
    }

    unsafe fn population_clears(&mut self, peds: &[usize], cars: &[usize], keep: &BTreeSet<usize>) {
        let clears = std::mem::take(&mut self.population.clearing);
        let mut budget = CLEAR_PER_TICK;
        for c in clears {
            let at = Vec3::new(c.pos[0] as f32, c.pos[1] as f32, c.pos[2] as f32);
            let near = |e: usize| engine::position(e).distance(at) <= c.radius;
            let mut left = false;
            if c.vehicles {
                for &car in cars.iter().filter(|e| !keep.contains(e) && near(**e) && engine::is_ambient(**e)) {
                    if budget == 0 {
                        left = true;
                        break;
                    }
                    if self.population_drop_car(car, peds, keep) {
                        budget -= 1;
                        self.population.cleared += 1;
                    }
                }
            }
            if c.peds {
                for &p in peds.iter().filter(|e| !keep.contains(e) && near(**e) && engine::ped_vehicle(**e).is_none() && engine::is_ambient(**e)) {
                    if budget == 0 {
                        left = true;
                        break;
                    }
                    engine::delete_ped(p);
                    budget -= 1;
                    self.population.cleared += 1;
                }
            }
            if left {
                self.population.clearing.push(c);
            }
        }
    }

    /// Traffic multiplier 0 turns the game's road population off while it lasts (and while nobody else supplies
    /// the area, whose suppression has its own way); the per-frame natives are called too.
    unsafe fn population_road(&mut self, d: Density, supplied: bool) {
        let want_off = d.vehicles <= 0.0 && !supplied;
        if want_off != self.population.road_off {
            let n = if want_off { self.native(N_DISABLE_AMBIENT_ROAD_POPULATION) } else { self.native(N_ENABLE_AMBIENT_ROAD_POPULATION) };
            if let Some(n) = n {
                if want_off {
                    cmd::invoke(n, Args::new().bool(true).bool(true), 0);
                } else {
                    cmd::invoke(n, &Args::new(), 0);
                }
            }
            self.population.road_off = want_off;
        }
        if supplied {
            return;
        }
        for (hash, v) in [
            (N_SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME, d.vehicles),
            (N_SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME, d.parked),
            (N_SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME, d.scenario_peds),
        ] {
            if v < 1.0 {
                if let Some(n) = self.native(hash) {
                    cmd::invoke(n, Args::new().f32(v), 0);
                }
            }
        }
    }

    unsafe fn population_cull(&mut self, local: usize, d: Density, scenarios_off: &BTreeSet<u32>, peds: &[usize], cars: &[usize], keep: &BTreeSet<usize>) {
        let me = engine::position(local);
        let near = |e: usize| engine::position(e).distance(me) <= CULL_RADIUS_M;
        let (mut moving, mut parked) = (0, 0);
        if d.vehicles < 1.0 || d.parked < 1.0 {
            for &car in cars.iter().filter(|e| !keep.contains(e) && near(**e) && engine::is_ambient(**e)) {
                let driven = peds.iter().any(|p| engine::ped_vehicle(*p) == Some(car));
                let v = engine::velocity(car).unwrap_or(Vec3::new(0.0, 0.0, 0.0));
                let is_parked = !driven && v.x * v.x + v.y * v.y + v.z * v.z < 0.25;
                let (m, count) = if is_parked { (d.parked, &mut parked) } else { (d.vehicles, &mut moving) };
                if *count >= CULL_CARS || keeps(engine::entity_id(car), m) {
                    continue;
                }
                if self.population_drop_car(car, peds, keep) {
                    *count += 1;
                    self.population.culled += 1;
                }
            }
        }
        let scenarios = !scenarios_off.is_empty() || d.scenario_peds < 1.0;
        if d.peds >= 1.0 && !scenarios {
            return;
        }
        let mut done = 0;
        for &p in peds.iter().filter(|e| !keep.contains(e) && near(**e) && engine::ped_vehicle(**e).is_none() && crate::game::puppet::human_ped(**e) && engine::is_ambient(**e)) {
            if done >= CULL_PEDS {
                break;
            }
            let id = engine::entity_id(p);
            let scenario = if scenarios { self.population_scenario(p) } else { None };
            let drop = match scenario {
                Some(ty) => scenarios_off.contains(&ty) || !keeps(id, d.scenario_peds),
                None => !keeps(id, d.peds),
            };
            if drop {
                engine::delete_ped(p);
                done += 1;
                if scenario.is_some_and(|ty| scenarios_off.contains(&ty)) {
                    self.population.scenario_removed += 1;
                } else {
                    self.population.culled += 1;
                }
            }
        }
    }

    /// The scenario type a ped is using (0 for one in a scenario whose type the game doesn't say), or `None`.
    unsafe fn population_scenario(&mut self, ped: usize) -> Option<u32> {
        if !ped_has_tasks(ped) {
            return None;
        }
        let (in_scn, ty) = (self.native(N_IS_PED_ACTIVE_IN_SCENARIO)?, self.native(N_GET_SCENARIO_POINT_TYPE_PED_IS_USING)?);
        let h = Handle(engine::script_handle(ped));
        if !cmd::invoke(in_scn, Args::new().handle(h).bool(false), 1).bool() {
            return None;
        }
        Some(cmd::invoke(ty, Args::new().handle(h), 1).u32())
    }
}

#[cfg(test)]
mod tests {
    use super::keeps;

    #[test]
    fn a_multiplier_keeps_about_its_share_and_the_same_ids() {
        for m in [0.0f32, 0.25, 0.5, 0.9] {
            let kept = (1..=10_000u32).filter(|id| keeps(*id, m)).count() as f32 / 10_000.0;
            assert!((kept - m).abs() < 0.03, "{m}: {kept}");
        }
        assert!((1..=1000u32).all(|id| keeps(id, 1.0)));
        assert!((1..=1000u32).all(|id| keeps(id, 0.3) == keeps(id, 0.3)));
        // A lower multiplier keeps a subset of a higher one: lowering it never brings removed NPCs back.
        assert!((1..=10_000u32).all(|id| !keeps(id, 0.3) || keeps(id, 0.6)));
    }
}
