//! SixM v0.2: gives the game the server's map state (IPLs, interior entity sets, doors) and what client scripts ask
//! of the map, script fires and particle effects. NOT verified in game: see docs/sixm/map-state.md and effects.md.
//!
//! Runs on the game thread, from the world tick, once the player's ped is in the world. The server's map state comes
//! straight from the session (`crate::sixm::map_rules::MAP`), so it is applied with or without client scripts;
//! scripts' own requests come as ops through `script_game.rs`.
//!
//! **Build checks.** [`World::map_fx_off`] decides once which groups are on. Entity sets, fires and particle effects
//! use game routines whose bytes VIper pins for build 1.0.2.1, checked in the running game first. IPLs, doors and
//! `GET_INTERIOR_AT_COORDS` are known by name hash only (docs/sixm/natives.md): they are off when a name isn't in the
//! running game, and IPLs and doors also when a command's code doesn't take a 32-bit first argument
//! (`first_arg_is_32_bit`). A group that is off says why, and nothing of it is called.
use super::*;
use crate::sixm::game_bridge::{Op, Snapshot, MAX_WATCHED};
use crate::sixm::map_rules::{self, distance, held, door_hold, first_arg_is_32_bit, lit, same_fire, DOOR_NEAR_M};
use sixm_lua_client::{Feature, FxAt, GameHost, HostError, HostResult, MapSync, Ptfx};
use revived_proto::PlayerState;
use std::cell::RefCell;
use viper_rt::engine::{fire, AssetStore};
use viper_rt::hash::joaat;
use viper_rt::layout::{Command, Site};

/// Named in docs/sixm/natives.md, called with a name hash. What they take is inferred there, hence the code check.
const N_REQUEST_IPL_HASH: u64 = 0x8565_1925_A689_83A5;
const N_REMOVE_IPL: u64 = 0x4BFE_B469_A5C1_A308;
const N_IS_IPL_ACTIVE_HASH: u64 = 0xEF42_C483_2886_4646;
/// `(vec3) -> i32`, 0 where there is no interior.
const N_GET_INTERIOR_AT_COORDS: u64 = 0xA3B9_6F8F_322C_9361;
/// `(entity) -> u32` door id (0: not a door), and `(u32 door, f32 ratio, bool, int)`.
const N_GET_DOOR_FROM_ENTITY: u64 = 0x00D3_1BCE_4663_9701;
const N_SET_DOOR_OPEN_RATIO: u64 = 0xD861_1357_9EC7_9365;

/// How often what isn't tied to a frame is looked at again.
const STEP: Duration = Duration::from_millis(250);
/// Waiting entity sets and doors not found yet.
const RETRY: Duration = Duration::from_millis(500);
/// The player was out of the world this long: the game may have loaded it anew.
const RELOADED: Duration = Duration::from_secs(5);
/// How long an effect waits for its asset.
const ASSET_TIMEOUT: Duration = Duration::from_secs(10);
/// Before a fire or looped effect that went out is started again.
const AGAIN: Duration = Duration::from_secs(2);
/// An asset only SixM asked for is let go after this long unused.
const ASSET_KEEP: Duration = Duration::from_secs(30);
/// Looped effects farther than this from the player aren't started.
const FX_RANGE_M: f32 = 300.0;
/// Script fires, and looped effects, kept at once (each player's and the server's together).
const MAX_KEPT: usize = 1024;
/// No map goes farther out.
const MAX_COORD: f64 = 1.0e5;
/// One-shot effects waiting for their asset.
const MAX_SHOTS: usize = 64;

#[derive(Default)]
struct Door {
    model: u32,
    pos: [f64; 3],
    state: u8,
    ratio: Option<f32>,
    /// Who put it in the door system, and what the script asked of it.
    server: bool,
    script: Option<(u8, Option<f32>)>,
    /// The game's door object standing there: pointer, pool slot, door id.
    bound: Option<(usize, u32, u32)>,
    /// A state that is set once was.
    done: bool,
}

struct Loop {
    fx: Ptfx,
    /// The game's handle (0: not playing) and the entity it plays on.
    handle: u32,
    on: usize,
    since: Instant,
    tried: Option<Instant>,
}

struct Asset {
    object: u32,
    /// Scripts asked for it.
    script: bool,
    /// It wasn't in memory before. The game's own scripts hold assets with the same mark: theirs is left alone.
    ours: bool,
    used: Instant,
}

impl Asset {
    fn release(&self) {
        if self.ours {
            engine::release_streaming_object(self.object);
        }
    }
}

#[derive(Default)]
pub(super) struct MapFx {
    off: Option<BTreeMap<Feature, String>>,
    sync: MapSync,
    taken: u64,
    /// What failed since the server's state was last empty.
    failed: Vec<String>,
    last_tick: Option<Instant>,
    step: Option<Instant>,
    retry: Option<Instant>,
    doors: BTreeMap<u32, Door>,
    fires: BTreeMap<u32, [f64; 3]>,
    /// When a fire was last lit, and how often since it was last seen burning.
    fires_tried: BTreeMap<u32, (Instant, u32)>,
    loops: BTreeMap<u32, Loop>,
    shots: VecDeque<(Ptfx, Instant)>,
    assets: BTreeMap<u32, Asset>,
    /// The effects of the loaded assets, read at most every [`STEP`].
    effects: Option<(Instant, BTreeSet<u32>)>,
    /// What scripts asked about (oldest first), and the answers.
    ipls: VecDeque<String>,
    places: VecDeque<(i64, [f64; 3])>,
    sets: VecDeque<(i64, String)>,
    ipl_on: BTreeMap<String, bool>,
    interiors: BTreeMap<i64, i64>,
    set_on: BTreeMap<(i64, String), bool>,
    player_interior: Option<i64>,
    /// Interior numbers the game gave out since it loaded its world.
    known: RefCell<BTreeSet<i32>>,
    /// Scripts asked something new: answered before the next snapshot.
    look: bool,
}

fn v3(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

fn f64s(v: Vec3) -> [f64; 3] {
    [f64::from(v.x), f64::from(v.y), f64::from(v.z)]
}

/// The first of these sites that isn't as VIper pins it.
pub(super) fn differs(sites: &[Site]) -> Option<String> {
    let base = viper_rt::link::game_addr(0);
    sites.iter().find_map(|site| {
        let mut bytes = vec![0; site.bytes.len()];
        let ok = site.is_known() && crate::game::mem::read_into(base + site.rva as usize, &mut bytes) && (bytes == site.bytes || translated_lock(base, *site));
        (!ok).then(|| format!("the game's {} differs from the 1.0.2.1 build SixM checks", site.name))
    })
}

fn sites(commands: &[Command]) -> Vec<Site> {
    commands.iter().flat_map(|c| [c.handler, c.id]).collect()
}

fn takes_hash(handler: usize) -> bool {
    let mut code = [0; 96];
    crate::game::mem::read_into(handler, &mut code) && first_arg_is_32_bit(&code)
}

/// The game's map functions for [`MapSync`] and for scripts.
///
/// Every call is made on the game thread inside the tick hook, and only when `off` doesn't name its group: the
/// handler is then the running game's own, and its arguments are plain numbers.
struct MapHost<'a> {
    off: &'a BTreeMap<Feature, String>,
    request_ipl: usize,
    remove_ipl: usize,
    ipl_on: usize,
    interior_at: usize,
    known: &'a RefCell<BTreeSet<i32>>,
    doors: &'a mut BTreeMap<u32, Door>,
}

impl MapHost<'_> {
    fn on(&self, f: Feature) -> HostResult<()> {
        self.feature(f).map_err(HostError::Unsupported)
    }

    /// The interior as the commands take it, if the game itself gave out that number (a script may pass any, and
    /// whether the game checks them isn't known) and still has it.
    fn interior(&self, i: i64) -> HostResult<i32> {
        self.on(Feature::Interiors)?;
        let n = i32::try_from(i).ok().filter(|n| self.known.borrow().contains(n)).ok_or_else(|| HostError::failed("not an interior the game named"))?;
        let mut out = [0u64; 3];
        let p = out.as_mut_ptr();
        // SAFETY: see `MapHost`; the command writes a 16-byte vector and a u64, both inside `out`.
        unsafe { cmd::call(&g::GET_INTERIOR_LOCATION_AND_NAME, Args::new().i32(n).ptr(p).ptr(p.add(2)), 0) };
        if out[2] == 0 {
            return Err(HostError::failed(format!("the game has no interior {n}")));
        }
        Ok(n)
    }
}

impl GameHost for MapHost<'_> {
    fn local_player(&self) -> Option<PlayerState> {
        None
    }
    fn feature(&self, f: Feature) -> Result<(), String> {
        self.off.get(&f).map_or(Ok(()), |why| Err(why.clone()))
    }
    fn ipl_active(&self, name: &str) -> HostResult<bool> {
        self.on(Feature::Ipls)?;
        // SAFETY: see `MapHost`; the handler's code reads a 32-bit first argument.
        Ok(unsafe { cmd::invoke(self.ipl_on, Args::new().u32(joaat(name)), 1) }.bool())
    }
    fn set_ipl(&mut self, name: &str, active: bool) -> HostResult<()> {
        self.on(Feature::Ipls)?;
        // SAFETY: as above.
        unsafe { cmd::invoke(if active { self.request_ipl } else { self.remove_ipl }, Args::new().u32(joaat(name)), 0) };
        Ok(())
    }
    fn interior_at(&self, pos: [f64; 3]) -> HostResult<i64> {
        self.on(Feature::Interiors)?;
        // SAFETY: see `MapHost`.
        let i = i64::from(unsafe { cmd::invoke(self.interior_at, Args::new().vec3(v3(pos)), 1) }.i32());
        if i == 0 {
            return Ok(0);
        }
        self.known.borrow_mut().insert(i as i32);
        // A number the checked interior commands don't know is no interior.
        Ok(if self.interior(i).is_ok() { i } else { 0 })
    }
    fn entity_set_active(&self, interior: i64, name: &str) -> HostResult<bool> {
        let i = self.interior(interior)?;
        // SAFETY: see `MapHost`; an interior the game has.
        Ok(unsafe { cmd::call(&g::IS_INTERIOR_ENTITY_SET_ACTIVE, Args::new().i32(i).u32(joaat(name)), 1) }.bool())
    }
    fn set_entity_set(&mut self, interior: i64, name: &str, active: bool) -> HostResult<()> {
        let i = self.interior(interior)?;
        let c = if active { &g::ACTIVATE_INTERIOR_ENTITY_SET } else { &g::DEACTIVATE_INTERIOR_ENTITY_SET };
        // SAFETY: as above.
        unsafe { cmd::call(c, Args::new().i32(i).u32(joaat(name)), 0) };
        Ok(())
    }
    /// The commands above switch the props themselves; the game's own refresh isn't named.
    fn refresh_interior(&mut self, _interior: i64) -> HostResult<()> {
        Ok(())
    }
    // The server's doors ([`World::map_doors_step`] holds them). Scripts' doors are kept in the same list.
    fn add_door(&mut self, hash: u32, model: u32, pos: [f64; 3]) -> HostResult<()> {
        self.on(Feature::Doors)?;
        put_door(self.doors, hash, model, pos).server = true;
        Ok(())
    }
    fn remove_door(&mut self, hash: u32) -> HostResult<()> {
        self.on(Feature::Doors)?;
        if let Some(d) = self.doors.get_mut(&hash) {
            d.server = false;
            match d.script {
                Some((state, ratio)) => (d.state, d.ratio, d.done) = (state, ratio, false),
                None => {
                    self.doors.remove(&hash);
                }
            }
        }
        Ok(())
    }
    fn set_door_state(&mut self, hash: u32, state: u8) -> HostResult<()> {
        self.on(Feature::Doors)?;
        let d = self.doors.get_mut(&hash).ok_or_else(|| HostError::failed("no such door"))?;
        (d.state, d.done) = (state, false);
        Ok(())
    }
    fn set_door_ratio(&mut self, hash: u32, ratio: f32) -> HostResult<()> {
        self.on(Feature::Doors)?;
        let d = self.doors.get_mut(&hash).ok_or_else(|| HostError::failed("no such door"))?;
        if !ratio.is_finite() {
            return Err(HostError::failed("the ratio isn't a number"));
        }
        (d.ratio, d.done) = (Some(ratio.clamp(-1.0, 1.0)), false);
        Ok(())
    }
}

fn put_door(doors: &mut BTreeMap<u32, Door>, hash: u32, model: u32, pos: [f64; 3]) -> &mut Door {
    let d = doors.entry(hash).or_default();
    if d.model != model || d.pos != pos {
        (d.model, d.pos, d.bound, d.done) = (model, pos, None, false);
    }
    d
}

/// Adds to a list of at most [`MAX_WATCHED`]; what is dropped for it.
fn watch<T: PartialEq>(list: &mut VecDeque<T>, what: T) -> Option<T> {
    if list.contains(&what) {
        return None;
    }
    let old = if list.len() >= MAX_WATCHED { list.pop_front() } else { None };
    list.push_back(what);
    old
}

impl World {
    /// Which of these groups are off in this game, and why. Decided once.
    pub(super) fn map_fx_off(&mut self) -> BTreeMap<Feature, String> {
        if let Some(off) = &self.mapfx.off {
            return off.clone();
        }
        let mut off = BTreeMap::new();
        let mut set = |f: Feature, why: Option<String>| {
            if let Some(why) = why {
                off.insert(f, why);
            }
        };
        let mut hashed = |list: &[(u64, &str)], check: bool| {
            list.iter().find_map(|(h, n)| match self.native(*h) {
                None => Some(format!("{n} isn't in this game")),
                Some(at) if check && !takes_hash(at) => Some(format!("{n} doesn't take what SixM would give it in this game")),
                _ => None,
            })
        };
        let ipls = hashed(&[(N_REQUEST_IPL_HASH, "REQUEST_IPL_HASH"), (N_REMOVE_IPL, "REMOVE_IPL"), (N_IS_IPL_ACTIVE_HASH, "IS_IPL_ACTIVE_HASH")], true);
        let interior_at = hashed(&[(N_GET_INTERIOR_AT_COORDS, "GET_INTERIOR_AT_COORDS")], false);
        let doors = differs(&[g::OBJECT_POOL_READ]).or_else(|| hashed(&[(N_GET_DOOR_FROM_ENTITY, "GET_DOOR_FROM_ENTITY")], false)).or_else(|| hashed(&[(N_SET_DOOR_OPEN_RATIO, "SET_DOOR_OPEN_RATIO")], true));
        let sets = differs(&sites(&[
            g::ACTIVATE_INTERIOR_ENTITY_SET,
            g::DEACTIVATE_INTERIOR_ENTITY_SET,
            g::IS_INTERIOR_ENTITY_SET_ACTIVE,
            g::GET_INTERIOR_LOCATION_AND_NAME,
            g::GET_INTERIOR_FROM_ENTITY,
        ]));
        set(Feature::Ipls, ipls);
        set(Feature::Interiors, sets.or(interior_at));
        set(Feature::Doors, doors);
        // The fire pool's address is read from START_FIRE.
        set(Feature::Fire, differs(&[g::START_FIRE, g::START_WORLD_FIRE.handler, g::START_WORLD_FIRE.id]));
        set(Feature::FireClear, differs(&[g::START_FIRE]).filter(|_| self.native(script_game::N_STOP_FIRE_IN_RANGE).is_none()));
        set(
            Feature::Particles,
            differs(&[
                g::PTFX_ASSET_STORE_READ,
                g::PTFX_TRIGGER,
                g::PTFX_LISTS_READ,
                g::PTFX_LISTS_MASK_READ,
                g::PTFX_LIST_SLOTS_READ,
                g::PTFX_LOOPED_START,
                g::PTFX_LOOPED_STOP,
                g::PTFX_LOOPED_FIND,
                g::STREAMING_REQUEST,
                g::STREAMING_SET_FLAGS,
                g::STREAMING_CLEAR_FLAGS,
                g::STREAMING_HAS_LOADED,
            ]),
        );
        for (f, why) in &off {
            self.script.log.push(format!("map and effects: {f:?} is off: {why}"));
        }
        self.mapfx.off = Some(off.clone());
        off
    }

    /// Runs `f` with the game's map functions.
    fn with_map_host<T>(&mut self, f: impl FnOnce(&mut MapSync, &mut MapHost<'_>) -> T) -> T {
        let off = self.map_fx_off();
        let [request_ipl, remove_ipl, ipl_on, interior_at] = [N_REQUEST_IPL_HASH, N_REMOVE_IPL, N_IS_IPL_ACTIVE_HASH, N_GET_INTERIOR_AT_COORDS].map(|h| self.native(h).unwrap_or(0));
        let m = &mut self.mapfx;
        f(&mut m.sync, &mut MapHost { off: &off, request_ipl, remove_ipl, ipl_on, interior_at, known: &m.known, doors: &mut m.doors })
    }

    /// Once a world tick while the player's ped is in the world, before scripts' ops.
    pub(super) fn map_fx_tick(&mut self, local: usize) {
        let now = Instant::now();
        let away = self.mapfx.last_tick.replace(now).is_some_and(|t| now - t > RELOADED);
        let (want, seq, again) = map_rules::map(|m| (m.want.clone(), m.seq, std::mem::take(&mut m.again)));
        if away {
            // The game may number doors, interiors and effects anew.
            for d in self.mapfx.doors.values_mut() {
                (d.bound, d.done) = (None, false);
            }
            self.mapfx.interiors.clear();
            self.mapfx.known.borrow_mut().clear();
            for l in self.mapfx.loops.values_mut() {
                l.handle = 0;
            }
            self.with_map_host(|sync, host| sync.reapply(host));
        }
        if seq != self.mapfx.taken {
            let changes = self.mapfx.sync.view.changes_to(&want);
            self.with_map_host(|sync, host| {
                for e in &changes {
                    sync.apply(e, host);
                }
            });
            self.mapfx.taken = seq;
        }
        for hash in again {
            if let Some(d) = self.mapfx.doors.get_mut(&hash) {
                d.done = false;
            }
        }
        let retry = self.mapfx.retry.is_none_or(|t| now - t >= RETRY);
        if retry {
            self.mapfx.retry = Some(now);
            self.with_map_host(|sync, host| sync.tick(host));
        }
        if !self.mapfx.doors.is_empty() {
            // SAFETY: the game thread, inside the tick hook.
            unsafe { self.map_doors_step(local, retry) };
        }
        let step = self.mapfx.step.is_none_or(|t| now - t >= STEP);
        if step {
            self.mapfx.step = Some(now);
            if !self.mapfx.fires.is_empty() {
                // SAFETY: as above.
                unsafe { self.fires_step(local) };
            }
            self.map_watch_step(local, true);
        }
        // SAFETY: as above.
        unsafe { self.ptfx_step(local, step) };
        let lines = std::mem::take(&mut self.mapfx.sync.log);
        if !lines.is_empty() {
            self.mapfx.failed.extend(lines.iter().cloned());
            self.mapfx.failed.truncate(16);
            self.script.log.extend(lines);
        }
        if retry {
            self.map_report(&want);
        }
    }

    /// Tells the session how far the server's state got.
    fn map_report(&mut self, want: &revived_proto::map::MapView) {
        let off = self.map_fx_off();
        if want.is_empty() {
            self.mapfx.failed.clear();
        }
        let m = &self.mapfx;
        let mut problems: Vec<String> = [(Feature::Ipls, want.ipls.is_empty()), (Feature::Interiors, want.sets.is_empty()), (Feature::Doors, want.doors.is_empty())]
            .into_iter()
            .filter(|(_, unused)| !unused)
            .filter_map(|(f, _)| off.get(&f).map(|why| format!("{f:?} off: {why}")))
            .collect();
        if problems.is_empty() {
            problems.extend(m.failed.iter().cloned());
        }
        let waiting = m.sync.waiting() + m.doors.values().filter(|d| d.server && d.bound.is_none()).count();
        map_rules::map(|l| (l.taken, l.problems, l.waiting) = (m.taken, problems, waiting));
    }

    /// Finds the door objects standing at the wanted places, and holds them.
    ///
    /// # Safety
    /// The game thread, inside the tick hook, with a live local ped.
    unsafe fn map_doors_step(&mut self, local: usize, look: bool) {
        let (Some(door_of), Some(set_ratio)) = (self.native(N_GET_DOOR_FROM_ENTITY), self.native(N_SET_DOOR_OPEN_RATIO)) else { return };
        if self.map_fx_off().contains_key(&Feature::Doors) {
            return;
        }
        let pool = engine::Pool::Objects;
        for d in self.mapfx.doors.values_mut() {
            // SAFETY: the model is read only from an object that is still the same live one.
            if d.bound.is_some_and(|(ptr, slot, _)| pool.slot_of(ptr) != Some(slot) || unsafe { engine::model_of(ptr) } as u32 != d.model) {
                (d.bound, d.done) = (None, false);
            }
        }
        // SAFETY: a live ped (the caller's promise).
        let me = f64s(unsafe { engine::position(local) });
        if look && self.mapfx.doors.values().any(|d| d.bound.is_none() && distance(d.pos, me) <= f64::from(FX_RANGE_M)) {
            let models: BTreeSet<u32> = self.mapfx.doors.values().filter(|d| d.bound.is_none()).map(|d| d.model).collect();
            // SAFETY: `live` lists the pool's live objects, read in the same tick.
            let near: Vec<(usize, u32, [f64; 3])> = pool.live().into_iter().map(|o| (o, engine::model_of(o) as u32)).filter(|(_, m)| models.contains(m)).map(|(o, m)| (o, m, f64s(engine::position(o)))).collect();
            // One hash holds an object: two would fight over it.
            let mut taken: BTreeSet<usize> = self.mapfx.doors.values().filter_map(|d| d.bound.map(|b| b.0)).collect();
            for d in self.mapfx.doors.values_mut().filter(|d| d.bound.is_none()) {
                let best = near.iter().filter(|(o, m, _)| *m == d.model && !taken.contains(o)).map(|(o, _, at)| (distance(*at, d.pos), *o)).filter(|(m, _)| *m <= DOOR_NEAR_M).min_by(|a, b| a.0.total_cmp(&b.0));
                let Some((_, ptr)) = best else { continue };
                let Some(slot) = pool.slot_of(ptr) else { continue };
                // SAFETY: a live object's own handle, to a command that takes an entity and gives a number.
                let id = cmd::invoke(door_of, Args::new().handle(Handle(engine::script_handle(ptr))), 1).u32();
                if id != 0 {
                    d.bound = Some((ptr, slot, id));
                    taken.insert(ptr);
                }
            }
        }
        let near = held(self.mapfx.doors.iter().filter(|(_, d)| d.bound.is_some()).map(|(h, d)| (*h, d.pos)), me);
        for hash in near {
            let Some(d) = self.mapfx.doors.get_mut(&hash) else { continue };
            let (Some((.., id)), Some(hold)) = (d.bound, door_hold(d.state, d.ratio)) else { continue };
            if hold.keep || !d.done {
                // SAFETY: the door number the game gave for an object that is live now, and plain numbers; the command's
                // code reads a 32-bit door number (checked in `map_fx_off`).
                cmd::invoke(set_ratio, Args::new().u32(id).f32(hold.ratio).bool(false).i32(0), 0);
                d.done = true;
            }
        }
    }

    /// Keeps script fires near the player burning.
    ///
    /// # Safety
    /// As [`World::map_doors_step`]; the fire sites are checked (`Feature::Fire` on).
    unsafe fn fires_step(&mut self, local: usize) {
        if self.map_fx_off().contains_key(&Feature::Fire) {
            return;
        }
        // SAFETY: a live ped (the caller's promise); the fire pool's address and layout are checked (`Feature::Fire`).
        let me = f64s(engine::position(local));
        let mut burning: Vec<[f64; 3]> = fire::active_slots().iter().filter(|s| s.entity_handle == g::fire_slot::WORLD_ENTITY).map(|s| f64s(s.position)).collect();
        for id in lit(&self.mapfx.fires, me) {
            let at = self.mapfx.fires[&id];
            let tried = self.mapfx.fires_tried.get_mut(&id);
            if burning.iter().any(|b| same_fire(at, *b)) {
                if let Some((_, misses)) = tried {
                    *misses = 0;
                }
                continue;
            }
            // One that never shows is tried less and less often, so that it can't fill the game's fire pool.
            let misses = tried.map_or(0, |(_, m)| *m);
            if self.mapfx.fires_tried.get(&id).is_some_and(|(t, _)| t.elapsed() < AGAIN * (1 << misses.min(5))) {
                continue;
            }
            // SAFETY: the checked command, with a place within range of the player.
            fire::start_world(v3(at));
            burning.push(at);
            self.mapfx.fires_tried.insert(id, (Instant::now(), misses + 1));
        }
    }

    /// Puts out what burns for a script fire that was removed.
    ///
    /// # Safety
    /// As [`World::fires_step`].
    unsafe fn fire_out(&mut self, id: u32) {
        self.mapfx.fires_tried.remove(&id);
        let Some(at) = self.mapfx.fires.remove(&id) else { return };
        // SAFETY: the checked fire pool; `extinguish_slot` checks the index and that the slot burns.
        for s in fire::active_slots() {
            let burns = f64s(s.position);
            if s.entity_handle == g::fire_slot::WORLD_ENTITY && same_fire(at, burns) && !self.mapfx.fires.values().any(|o| same_fire(*o, burns)) {
                fire::extinguish_slot(usize::from(s.index));
            }
        }
    }

    /// Asks for an effect asset. `None`: the game has no such asset.
    fn ptfx_asset(&mut self, asset: u32, script: bool) -> Option<&mut Asset> {
        use std::collections::btree_map::Entry;
        let a = match self.mapfx.assets.entry(asset) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let object = AssetStore::ParticleAssets.object(u64::from(asset))?;
                let ours = !engine::streaming_object_loaded(object);
                engine::request_streaming_object(object);
                e.insert(Asset { object, script: false, ours, used: Instant::now() })
            }
        };
        a.script |= script;
        a.used = Instant::now();
        Some(a)
    }

    /// Whether an effect can play now: its asset is in memory and has it. An error: it never will.
    fn ptfx_ready(&mut self, fx: &Ptfx, since: Instant) -> Result<bool, String> {
        // Asset 0: the script named none, so the effect must be in one that is loaded.
        let loaded = fx.asset == 0
            || match self.ptfx_asset(fx.asset, false) {
                Some(a) => engine::streaming_object_loaded(a.object),
                None => return Err(format!("the game has no particle asset {:08x}", fx.asset)),
            };
        if loaded {
            if self.mapfx.effects.as_ref().is_none_or(|(t, _)| t.elapsed() >= STEP) {
                self.mapfx.effects = Some((Instant::now(), engine::particle_effects().into_iter().map(|(_, e)| e).collect()));
            }
            if self.mapfx.effects.as_ref().is_some_and(|(_, e)| e.contains(&fx.effect)) {
                return Ok(true);
            }
        }
        if since.elapsed() < ASSET_TIMEOUT {
            return Ok(false);
        }
        Err(if loaded { format!("particle asset {:08x} has no effect {:08x}", fx.asset, fx.effect) } else { format!("particle asset {:08x} didn't load", fx.asset) })
    }

    /// The entity an effect plays on (0: a world position) and where that is. `None`: it isn't here now.
    ///
    /// # Safety
    /// The game thread, inside the tick hook.
    unsafe fn ptfx_place(&self, local: usize, fx: &Ptfx) -> Option<(usize, Vec3)> {
        let ptr = match fx.at {
            FxAt::World => return Some((0, v3(fx.pos))),
            FxAt::Entity(e) => self.script_ent(local, e)?.0,
            FxAt::Player(id) => self.actors.get(&id).filter(|a| a.live())?.ptr,
        };
        // SAFETY: `script_ent` and `live` checked this tick that the entity is still there.
        Some((ptr, engine::position(ptr)))
    }

    /// Plays waiting effects and keeps looped ones going.
    ///
    /// # Safety
    /// The game thread, inside the tick hook, with a live local ped.
    unsafe fn ptfx_step(&mut self, local: usize, step: bool) {
        if (self.mapfx.loops.is_empty() && self.mapfx.shots.is_empty() && self.mapfx.assets.is_empty()) || self.map_fx_off().contains_key(&Feature::Particles) {
            return;
        }
        // SAFETY: a live ped (the caller's promise).
        let me = engine::position(local);
        let rad = |r: [f32; 3]| Vec3::new(r[0].to_radians(), r[1].to_radians(), r[2].to_radians());
        for (fx, since) in std::mem::take(&mut self.mapfx.shots) {
            match self.ptfx_ready(&fx, since) {
                Ok(true) => {
                    if let Some((on, _)) = self.ptfx_place(local, &fx).filter(|(_, at)| at.distance(me) <= FX_RANGE_M) {
                        // SAFETY: 0 or an entity `ptfx_place` just found live; the routine's bytes are checked.
                        engine::trigger_particle_effect(fx.effect, on, -1, v3(fx.pos), rad(fx.rot), fx.scale, None);
                    }
                }
                Ok(false) => self.mapfx.shots.push_back((fx, since)),
                Err(why) => self.script.log.push(format!("effects: {why}")),
            }
        }
        if !step {
            return;
        }
        for (id, mut l) in std::mem::take(&mut self.mapfx.loops) {
            let place = self.ptfx_place(local, &l.fx);
            let on = place.map(|(ptr, _)| ptr);
            // Its entity left or was made anew, or the game ended it.
            if l.handle != 0 && (on != Some(l.on) || !engine::is_looped_particle_active(l.handle)) {
                engine::stop_looped_particle_effect(l.handle);
                (l.handle, l.since) = (0, Instant::now());
            }
            if l.handle == 0 && place.is_some_and(|(_, at)| at.distance(me) <= FX_RANGE_M) && l.tried.is_none_or(|t| t.elapsed() >= AGAIN) {
                match self.ptfx_ready(&l.fx, l.since) {
                    Ok(true) => {
                        l.on = on.unwrap_or(0);
                        // SAFETY: as for one-shots.
                        l.handle = engine::start_looped_particle_effect(l.fx.effect, l.on, -1, v3(l.fx.pos), rad(l.fx.rot), l.fx.scale);
                        l.tried = Some(Instant::now());
                    }
                    Ok(false) => {}
                    Err(why) => {
                        self.script.log.push(format!("effects: {why}"));
                        continue;
                    }
                }
            } else if l.handle == 0 && place.is_none_or(|(_, at)| at.distance(me) > FX_RANGE_M) {
                l.since = Instant::now(); // the wait for its asset starts once it is near
            } else if let Some(a) = self.mapfx.assets.get_mut(&l.fx.asset) {
                a.used = Instant::now();
            }
            self.mapfx.loops.insert(id, l);
        }
        self.mapfx.assets.retain(|_, a| {
            let keep = a.script || a.used.elapsed() < ASSET_KEEP;
            if !keep {
                a.release();
            }
            keep
        });
    }

    /// Answers what scripts asked since the last look, before their snapshot is made.
    pub(super) fn map_fx_look(&mut self, local: usize) {
        if std::mem::take(&mut self.mapfx.look) {
            self.map_watch_step(local, false);
        }
    }

    /// Reads what scripts asked about: all of it, or only what has no answer yet.
    fn map_watch_step(&mut self, local: usize, all: bool) {
        let off = self.map_fx_off();
        if !crate::sixm::game_bridge::ACTIVE.load(Relaxed) {
            return;
        }
        let m = &self.mapfx;
        let ipls: Vec<String> = m.ipls.iter().filter(|n| all || !m.ipl_on.contains_key(*n)).cloned().collect();
        let places: Vec<(i64, [f64; 3])> = m.places.iter().filter(|(h, _)| all || !m.interiors.contains_key(h)).copied().collect();
        let sets: Vec<(i64, String)> = m.sets.iter().filter(|k| all || !m.set_on.contains_key(*k)).cloned().collect();
        let mut found = m.interiors.clone();
        let (ipl_on, set_on) = self.with_map_host(|_, host| {
            let ipl_on: BTreeMap<String, bool> = ipls.into_iter().map(|n| (host.ipl_active(&n).unwrap_or(false), n)).map(|(on, n)| (n, on)).collect();
            for (h, at) in places {
                if found.get(&h).is_none_or(|i| *i == 0) {
                    found.insert(h, host.interior_at(at).unwrap_or(0));
                }
            }
            let set_on: BTreeMap<(i64, String), bool> = sets
                .into_iter()
                .map(|(i, n)| (host.entity_set_active(found.get(&i).copied().unwrap_or(i), &n).unwrap_or(false), (i, n)))
                .map(|(on, k)| (k, on))
                .collect();
            (ipl_on, set_on)
        });
        self.mapfx.player_interior = (!off.contains_key(&Feature::Interiors)).then(|| {
            // SAFETY: the game thread, inside the tick hook; a live ped.
            i64::from(unsafe { cmd::call(&g::GET_INTERIOR_FROM_ENTITY, Args::new().handle(Handle(engine::script_handle(local))), 1) }.i32())
        });
        let m = &mut self.mapfx;
        if let Some(i) = m.player_interior.and_then(|i| i32::try_from(i).ok()).filter(|i| *i != 0) {
            m.known.borrow_mut().insert(i);
        }
        if all {
            // What is no longer watched goes.
            m.ipl_on.clear();
            m.set_on.clear();
        }
        m.ipl_on.extend(ipl_on);
        m.set_on.extend(set_on);
        m.interiors = found;
    }

    /// Does a script's map, fire or effect op (its group is on).
    ///
    /// # Safety
    /// The game thread, inside the tick hook, with a live local ped.
    pub(super) unsafe fn map_fx_op(&mut self, op: &Op) -> Result<(), String> {
        let said = |e: HostError| match e {
            HostError::Unsupported(why) | HostError::Failed(why) => format!("{op:?}: {why}"),
        };
        match op {
            Op::Fire(_, p) | Op::Ptfx(_, Ptfx { pos: p, .. }) if p.iter().any(|c| c.abs() > MAX_COORD) => return Err(format!("{op:?}: no such place")),
            Op::Fire(..) if self.mapfx.fires.len() >= MAX_KEPT => return Err("too many script fires".into()),
            Op::Ptfx(1.., _) if self.mapfx.loops.len() >= MAX_KEPT => return Err("too many looped effects".into()),
            Op::Fire(id, pos) => {
                self.mapfx.fires.insert(*id, *pos);
                self.mapfx.step = None;
            }
            Op::FireOut(id) => {
                if !self.map_fx_off().contains_key(&Feature::Fire) {
                    self.fire_out(*id);
                }
            }
            Op::StopFireInRange(p, r) => {
                let m = &mut self.mapfx;
                m.fires.retain(|_, at| distance(*at, *p) > f64::from(*r));
                m.fires_tried.retain(|id, _| m.fires.contains_key(id));
                if differs(&[g::START_FIRE]).is_none() {
                    // SAFETY: the fire pool's address was checked just now.
                    fire::extinguish_in_range(v3(*p), *r);
                } else {
                    let n = self.native(script_game::N_STOP_FIRE_IN_RANGE).ok_or("STOP_FIRE_IN_RANGE missing")?;
                    // SAFETY: the running game's handler, with plain numbers.
                    cmd::invoke(n, Args::new().vec3(v3(*p)).f32(*r), 0);
                }
            }
            Op::PtfxAsset(asset, true) => {
                self.ptfx_asset(*asset, true).ok_or_else(|| format!("the game has no particle asset {asset:08x}"))?;
            }
            Op::PtfxAsset(asset, false) => {
                if let Some(a) = self.mapfx.assets.get_mut(asset) {
                    a.script = false;
                }
            }
            Op::Ptfx(0, fx) => {
                if self.mapfx.shots.len() >= MAX_SHOTS {
                    self.mapfx.shots.pop_front();
                }
                self.mapfx.shots.push_back((fx.clone(), Instant::now()));
            }
            Op::Ptfx(id, fx) => {
                self.mapfx.loops.insert(*id, Loop { fx: fx.clone(), handle: 0, on: 0, since: Instant::now(), tried: None });
                self.mapfx.step = None;
            }
            Op::PtfxStop(id) => {
                if let Some(l) = self.mapfx.loops.remove(id) {
                    engine::stop_looped_particle_effect(l.handle);
                }
            }
            Op::Ipl(name, on) => {
                self.with_map_host(|_, h| h.set_ipl(name, *on)).map_err(said)?;
                self.mapfx.ipl_on.remove(name);
                self.mapfx.look = true;
            }
            Op::WatchIpl(name) => {
                watch(&mut self.mapfx.ipls, name.clone());
                self.mapfx.look = true;
            }
            Op::WatchInterior(handle, pos) => {
                if let Some((old, _)) = watch(&mut self.mapfx.places, (*handle, *pos)) {
                    self.mapfx.interiors.remove(&old);
                }
                self.mapfx.look = true;
            }
            Op::EntitySet(interior, name, on) => {
                let i = self.interior_number(*interior)?;
                self.with_map_host(|_, h| h.set_entity_set(i, name, *on)).map_err(said)?;
                self.mapfx.set_on.retain(|(_, n), _| n != name);
                self.mapfx.look = true;
            }
            Op::WatchEntitySet(interior, name) => {
                watch(&mut self.mapfx.sets, (*interior, name.clone()));
                self.mapfx.look = true;
            }
            Op::AddDoor(hash, model, pos) => {
                let d = put_door(&mut self.mapfx.doors, *hash, *model, *pos);
                d.script = d.script.or(Some((d.state, d.ratio)));
            }
            Op::DoorState(hash, _) | Op::DoorRatio(hash, _) => {
                self.with_map_host(|_, h| match op {
                    Op::DoorRatio(_, ratio) => h.set_door_ratio(*hash, *ratio),
                    Op::DoorState(_, state) => h.set_door_state(*hash, *state),
                    _ => Ok(()),
                })
                .map_err(said)?;
                if let Some(d) = self.mapfx.doors.get_mut(hash) {
                    d.script = Some((d.state, d.ratio));
                }
            }
            Op::RemoveDoor(hash) => {
                self.script_door_out(*hash);
            }
            _ => return Err(format!("{op:?}: not a map or effect op")),
        }
        Ok(())
    }

    /// The interior behind a number or handle a script holds.
    fn interior_number(&mut self, i: i64) -> Result<i64, String> {
        if i < crate::sixm::game_bridge::FIRST_INTERIOR {
            return Ok(i);
        }
        if let Some(n) = self.mapfx.interiors.get(&i).filter(|n| **n != 0) {
            return Ok(*n);
        }
        let at = self.mapfx.places.iter().find(|(h, _)| *h == i).map(|(_, p)| *p).ok_or("that interior was asked for too long ago")?;
        let n = self.with_map_host(|_, h| h.interior_at(at)).unwrap_or(0);
        if n == 0 {
            return Err(format!("no interior at {:.1}, {:.1}, {:.1}", at[0], at[1], at[2]));
        }
        self.mapfx.interiors.insert(i, n);
        Ok(n)
    }

    /// Takes a script's door out; one the server also holds goes back to the server's state.
    fn script_door_out(&mut self, hash: u32) {
        let Some(d) = self.mapfx.doors.get_mut(&hash) else { return };
        d.script = None;
        if !d.server {
            self.mapfx.doors.remove(&hash);
        } else if let Some(want) = self.mapfx.sync.view.doors.get(&hash) {
            let (state, ratio) = (want.state, want.ratio);
            let d = put_door(&mut self.mapfx.doors, hash, want.model, want.pos.map(f64::from));
            (d.state, d.ratio, d.done) = (state, ratio, false);
        }
    }

    /// Fills in what scripts may read.
    pub(super) fn map_fx_snapshot(&self, s: &mut Snapshot) {
        let m = &self.mapfx;
        s.ptfx_assets = m.assets.iter().filter(|(_, a)| a.script && engine::streaming_object_loaded(a.object)).map(|(h, _)| *h).collect();
        s.ipls = m.ipl_on.clone();
        s.interiors = m.interiors.clone();
        s.entity_sets = m.set_on.clone();
        s.player_interior = m.player_interior;
    }

    /// Scripts stopped: their fires, effects, assets and doors go. IPLs and entity sets they set stay, as in FiveM.
    ///
    /// # Safety
    /// The game thread, inside the tick hook.
    pub(super) unsafe fn map_fx_script_stop(&mut self) {
        for id in self.mapfx.fires.keys().copied().collect::<Vec<_>>() {
            self.fire_out(id);
        }
        for l in std::mem::take(&mut self.mapfx.loops).into_values() {
            engine::stop_looped_particle_effect(l.handle);
        }
        self.mapfx.shots.clear();
        for a in std::mem::take(&mut self.mapfx.assets).into_values() {
            a.release();
        }
        for hash in self.mapfx.doors.iter().filter(|(_, d)| d.script.is_some()).map(|(h, _)| *h).collect::<Vec<_>>() {
            self.script_door_out(hash);
        }
        let m = &mut self.mapfx;
        m.ipls.clear();
        m.places.clear();
        m.sets.clear();
        m.ipl_on.clear();
        m.interiors.clear();
        m.set_on.clear();
        m.fires_tried.clear();
    }
}
