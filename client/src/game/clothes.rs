//! SixM v0.4 (protocol 35): the game side of outfits from scripts (docs/sixm/clothing.md): puts a list of items on the
//! local player or a script-made ped, and reads what those wear. What goes on whom is decided in
//! `crates/sixm-lua-client/src/outfit.rs`.
//!
//! It dresses a ped as other players' bodies are dressed (`Actor::stream_items`): an outfit of the game's, filled item
//! by item, streamed in, applied, and kept for a while after. All commands are the ones `script_game::validate` checks
//! for this group. NOT verified in game on the local player beyond the `wear` test command.
use super::*;
use crate::sixm::game_bridge::Snapshot;
use revived_proto::outfit::{self, Item};
use sixm_lua_client::{Entity, EntityKind, LOCAL_PED};

/// How long an outfit may take to stream in.
const LOAD_S: u64 = 10;
/// An applied outfit is read back this long after, and only then said to be on.
const SHOWS: Duration = Duration::from_millis(300);
/// How often a script-made ped's clothes are read, one ped a frame.
const READ_EVERY: Duration = Duration::from_secs(2);
/// How long the clothes a new ped is made with may take.
const FRESH_S: u64 = 8;
/// The two game functions that find and load a ped model's own clothes match this build.
pub(super) static PRESETS_OK: AtomicBool = AtomicBool::new(false);
/// Stands for a body the player left while a script's outfit was on it: it gets its own clothes back.
const LEFT: Entity = 0;
/// Results nobody asked for yet.
const MAX_ENDS: usize = 64;

/// An outfit on its way onto a ped.
struct Job {
    ticket: u64,
    ped: Entity,
    ptr: usize,
    slot: Option<u32>,
    outfit: u32,
    items: Vec<Item>,
    refused: Vec<u32>,
    since: Instant,
    /// When it was applied, and whether its result was given.
    applied: Option<(Instant, bool)>,
}

/// A ped just made: the game makes them undressed, and shows nothing of one that has no clothes.
struct Fresh {
    ptr: usize,
    slot: Option<u32>,
    /// The outfit asset of its model, being streamed in.
    asset: [u32; 3],
    since: Instant,
}

#[derive(Default)]
pub(super) struct Clothes {
    fresh: Vec<Fresh>,
    jobs: Vec<Job>,
    ends: BTreeMap<u64, Result<Vec<u32>, String>>,
    /// The script-made peds scripts asked about, and what the player and they wear.
    watched: BTreeMap<Entity, Option<Instant>>,
    worn: BTreeMap<Entity, Vec<Item>>,
    /// The local player's body: where it is, whether it is dead, its model, and a number for each one it had.
    body: (usize, Option<u32>, bool, u64),
    bodies: u64,
    /// The player's own clothes, while scripts' are on it.
    own: Option<Vec<Item>>,
}

impl Clothes {
    /// The local player's clothes as the world tick just read them.
    pub(super) fn read_local(&mut self, items: &[Item]) {
        let items = outfit::items(items);
        if !items.is_empty() && !self.changing(self.body.0) {
            self.worn.insert(LOCAL_PED, items.to_vec());
        }
    }

    /// The ped at `ptr` is about to wear its own clothes: what it wears now isn't them.
    fn changing(&self, ptr: usize) -> bool {
        self.fresh.iter().any(|f| f.ptr == ptr) || self.jobs.iter().any(|j| j.ptr == ptr && j.ticket == 0 && !matches!(j.applied, Some((_, true))))
    }

    fn end(&mut self, ticket: u64, end: Result<Vec<u32>, String>) {
        self.ends.insert(ticket, end);
        while self.ends.len() > MAX_ENDS {
            self.ends.pop_first();
        }
    }

    pub(super) fn snapshot(&self, snap: &mut Snapshot) {
        (snap.outfits, snap.dress_ends, snap.body_id) = (self.worn.clone(), self.ends.clone(), self.bodies);
    }

    pub(super) fn watch(&mut self, e: Entity) {
        self.watched.entry(e).or_default();
    }

    /// An outfit that was never tried.
    pub(super) fn skipped(&mut self, ticket: u64, why: &str) {
        self.end(ticket, Err(why.to_owned()));
    }
}

/// # Safety
/// The game thread, inside the tick hook; `h` came from OUTFIT_CREATE and is not used after.
unsafe fn release(h: u32) {
    cmd::call(&g::OUTFIT_RELEASE, Args::new().u32(h), 0);
}

impl World {
    /// Dresses a ped SixM just made in the clothes its model comes with, as NPC copies get theirs. NOT verified in game
    /// on these peds.
    ///
    /// # Safety
    /// The game thread, inside the tick hook; `ptr` is a live ped.
    pub(super) unsafe fn clothes_fresh(&mut self, ptr: usize) {
        if !PRESETS_OK.load(Relaxed) || script_game::group_off(sixm_lua_client::Feature::Clothes) {
            return;
        }
        let model = engine::model_of(ptr);
        match preset_default(model).filter(|r| preset_stream(*r)) {
            Some(asset) => self.script.clothes.fresh.push(Fresh { ptr, slot: engine::Pool::Peds.slot_of(ptr), asset, since: Instant::now() }),
            None => self.script.log.push(format!("outfit: the game names no clothes for ped model {:08x}", model as u32)),
        }
    }

    unsafe fn clothes_fresh_step(&mut self) {
        for f in std::mem::take(&mut self.script.clothes.fresh) {
            if f.slot.is_none() || engine::Pool::Peds.slot_of(f.ptr) != f.slot {
                continue;
            }
            let (lo, hi) = (f.asset[0] as u64 | (f.asset[1] as u64) << 32, f.asset[2] as u64);
            if cmd::call(&g::OUTFIT_REQUEST_IS_LOADED, Args::new().u64(lo).u64(hi), 1).bool() {
                let ok = cmd::call(&g::PED_APPLY_OUTFIT_REQUEST, Args::new().handle(Handle(engine::script_handle(f.ptr))).u64(lo).u64(hi).bool(false), 1).bool();
                self.script.log.push(format!("outfit: new ped {:08x} dressed={ok} after {:.1} s", engine::model_of(f.ptr) as u32, f.since.elapsed().as_secs_f32()));
                if f.ptr == self.script.clothes.body.0 {
                    self.outfit_read = None;
                }
            } else if f.since.elapsed() > Duration::from_secs(FRESH_S) {
                self.script.log.push(format!("outfit: the clothes of new ped {:08x} didn't load in {FRESH_S} s", engine::model_of(f.ptr) as u32));
            } else {
                self.script.clothes.fresh.push(f);
            }
        }
    }

    /// Starts putting `items` on `e`; what comes of it is told under `ticket`.
    ///
    /// # Safety
    /// The game thread, inside the tick hook; the commands were checked (`Feature::Clothes` is on).
    pub(super) unsafe fn clothes_dress(&mut self, local: usize, ticket: u64, e: Entity, items: &[Item]) {
        let start = self.clothes_start(local, ticket, e, items);
        if let Some(end) = start.transpose() {
            self.script.clothes.end(ticket, end);
        }
    }

    /// `None`: under way.
    unsafe fn clothes_start(&mut self, local: usize, ticket: u64, e: Entity, items: &[Item]) -> Result<Option<Vec<u32>>, String> {
        let Some((ptr, EntityKind::Ped)) = self.script_ent(local, e) else { return Err(format!("ped {e} isn't there")) };
        if ped_cloth(ptr).is_none() || self.script.clothes.changing(ptr) {
            return Err("the ped has no clothes yet".into());
        }
        if e == LOCAL_PED && self.script.clothes.own.is_none() {
            self.script.clothes.own = self.script.clothes.worn.get(&LOCAL_PED).cloned();
        }
        self.clothes_put(ticket, e, ptr, items)
    }

    /// Starts putting `items` on the live ped at `ptr`. `None`: under way.
    unsafe fn clothes_put(&mut self, ticket: u64, e: Entity, ptr: usize, items: &[Item]) -> Result<Option<Vec<u32>>, String> {
        let h = cmd::call(&g::OUTFIT_CREATE, &Args::new(), 1).u32();
        if h & 0xffff == 0xffff {
            return Err("the game has no room for another outfit".into());
        }
        outfit_allow(items);
        let mut refused = Vec::new();
        for [hash, variant] in items {
            if !cmd::call(&g::OUTFIT_ADD_ITEM, Args::new().u32(h).u64(*hash as u64 | (*variant as u64) << 32), 1).bool() {
                refused.push(*hash);
            }
        }
        if refused.len() == items.len() {
            release(h);
            return Ok(Some(refused));
        }
        if !engine::outfit_request(h) {
            release(h);
            return Err("the game didn't load the outfit".into());
        }
        // Scripts that change clothes all the time must not fill the game's outfits: of those kept for this ped, only
        // the newest stays.
        let kept: Vec<u32> = self.script.clothes.jobs.iter().filter(|j| j.ped == e && matches!(j.applied, Some((_, true)))).map(|j| j.outfit).collect();
        for old in &kept[..kept.len().saturating_sub(1)] {
            release(*old);
            self.script.clothes.jobs.retain(|j| j.outfit != *old);
        }
        self.script.clothes.jobs.push(Job { ticket, ped: e, ptr, slot: engine::Pool::Peds.slot_of(ptr), outfit: h, items: items.to_vec(), refused, since: Instant::now(), applied: None });
        Ok(None)
    }

    /// Once a world tick, also while no scripts run: what the last session's left comes off then.
    ///
    /// # Safety
    /// The game thread, inside the tick hook; `local` is the live local ped or 0.
    pub(super) unsafe fn clothes_step(&mut self, local: usize) {
        if local != 0 {
            let dead = engine::death_state(local) >= g::death_state::DYING;
            let body = (local, engine::Pool::Peds.slot_of(local), dead, engine::model_of(local));
            let was = std::mem::replace(&mut self.script.clothes.body, body);
            // Another ped, or back to life: the game may have dressed it anew.
            if (body.0, body.1) != (was.0, was.1) || (was.2 && !dead) {
                self.script.clothes.bodies += 1;
                self.script.clothes.worn.remove(&LOCAL_PED);
                self.outfit_read = None;
            }
            // The body it left may still be there, for the way back (trainer.rs): not in a script's outfit.
            if body.0 != was.0 && was.1.is_some() && engine::Pool::Peds.slot_of(was.0) == was.1 {
                if let Some(own) = self.script.clothes.own.clone() {
                    if let Err(why) = self.clothes_put(0, LEFT, was.0, &own) {
                        self.script.log.push(format!("outfit: the character left behind didn't get its own clothes back: {why}"));
                    }
                }
            }
            if body.3 != was.3 {
                self.script.clothes.own = None; // another model's
            }
        }
        self.clothes_fresh_step();
        for mut job in std::mem::take(&mut self.script.clothes.jobs) {
            let live = engine::Pool::Peds.slot_of(job.ptr) == job.slot && job.slot.is_some();
            // The player may have another body since, with the old one still there.
            let left = job.ped == LOCAL_PED && job.ptr != self.script.clothes.body.0;
            let end = match job.applied {
                Some((at, true)) => {
                    if live && at.elapsed() < Duration::from_secs(OUTFIT_KEEP_S) {
                        self.script.clothes.jobs.push(job);
                    } else {
                        release(job.outfit);
                    }
                    continue;
                }
                Some((at, false)) if live && left => {
                    self.script.clothes.end(job.ticket, Err("the player has another body now".into()));
                    job.applied = Some((at, true)); // worn by the old body: let go of later
                    self.script.clothes.jobs.push(job);
                    continue;
                }
                _ if !live || left => Err("the ped is gone".to_string()),
                Some((at, _)) if at.elapsed() >= SHOWS => {
                    if let Some(now) = read_outfit(job.ptr) {
                        let now = outfit::items(&now).to_vec();
                        let there = job.items.iter().filter(|i| now.contains(i)).count();
                        self.script.log.push(format!("outfit: ped {} wears {there} of the {} items asked for, {} in all, {} refused", job.ped, job.items.len(), now.len(), job.refused.len()));
                        if job.ped != LEFT {
                            self.script.clothes.worn.insert(job.ped, now);
                        }
                    }
                    if job.ptr == self.script.clothes.body.0 {
                        self.script.clothes.own.take_if(|o| *o == job.items);
                        self.outfit_read = None; // the others hear of it at once
                    }
                    Ok(std::mem::take(&mut job.refused))
                }
                Some(_) => {
                    self.script.clothes.jobs.push(job);
                    continue;
                }
                None => {
                    let req = cmd::call(&g::OUTFIT_REQUEST_ID, Args::new().u32(job.outfit), 2);
                    let (lo, hi) = (req.0[0], req.0[1] & 0xffff_ffff);
                    if cmd::call(&g::OUTFIT_REQUEST_IS_LOADED, Args::new().u64(lo).u64(hi), 1).bool() {
                        let ped = Handle(engine::script_handle(job.ptr));
                        if cmd::call(&g::PED_APPLY_OUTFIT_REQUEST, Args::new().handle(ped).u64(lo).u64(hi).bool(false), 1).bool() {
                            job.applied = Some((Instant::now(), false));
                            self.script.clothes.jobs.push(job);
                            continue;
                        }
                        Err("the game didn't put the outfit on".to_string())
                    } else if job.since.elapsed() > Duration::from_secs(LOAD_S) {
                        Err(format!("the outfit didn't load in {LOAD_S} s"))
                    } else {
                        self.script.clothes.jobs.push(job);
                        continue;
                    }
                }
            };
            let on = end.is_ok();
            self.script.clothes.end(job.ticket, end);
            if on {
                job.applied = job.applied.map(|(at, _)| (at, true));
                self.script.clothes.jobs.push(job);
            } else {
                release(job.outfit);
            }
        }
    }

    /// Reads what one of the peds scripts asked about wears.
    ///
    /// # Safety
    /// As [`World::clothes_step`].
    pub(super) unsafe fn clothes_look(&mut self, local: usize) {
        let gone: Vec<Entity> = self.script.clothes.watched.keys().copied().filter(|e| self.script_ent(local, *e).is_none()).collect();
        for e in gone {
            self.script.clothes.watched.remove(&e);
            self.script.clothes.worn.remove(&e);
        }
        let due = self.script.clothes.watched.iter().filter(|(_, t)| t.is_none_or(|t| t.elapsed() >= READ_EVERY)).min_by_key(|(_, t)| **t).map(|(e, _)| *e);
        let Some(e) = due else { return };
        self.script.clothes.watched.insert(e, Some(Instant::now()));
        if let Some((ptr, EntityKind::Ped)) = self.script_ent(local, e) {
            if let Some(items) = read_outfit(ptr).map(|i| outfit::items(&i).to_vec()).filter(|i| !i.is_empty()) {
                self.script.clothes.worn.insert(e, items);
            }
        }
    }

    /// Scripts stopped: the player gets its own clothes back, and nothing else is kept.
    ///
    /// # Safety
    /// As [`World::clothes_step`].
    pub(super) unsafe fn clothes_stop(&mut self, local: usize) {
        for mut job in std::mem::take(&mut self.script.clothes.jobs) {
            match job.applied {
                None if job.ped != LEFT => {
                    release(job.outfit);
                    continue;
                }
                Some((at, _)) => job.applied = Some((at, true)), // worn: let go of when others are (clothes_step)
                None => {}
            }
            self.script.clothes.jobs.push(job);
        }
        let own = self.script.clothes.own.take();
        self.script.clothes.ends.clear();
        self.script.clothes.watched.clear();
        self.script.clothes.worn.retain(|e, _| *e == LOCAL_PED);
        if let Some(own) = own {
            if let Err(why) = self.clothes_start(local, 0, LOCAL_PED, &own) {
                self.script.log.push(format!("outfit: the player's own clothes didn't come back: {why}"));
            }
            self.script.clothes.own = None;
            // Scripts that start again find a body without anything of theirs on it.
            self.script.clothes.bodies += 1;
            self.script.clothes.worn.remove(&LOCAL_PED);
            self.outfit_read = None;
        }
    }
}
