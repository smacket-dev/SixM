//! SixM v0.2 (protocol 24): the game side of cover, sitting, drive-bys and weapon attachments
//! (docs/sixm/stance.md). What is decided from numbers alone is in `game::stance`, with its tests.
//!
//! **Build checks.** Every native is found by its name hash; the part that needs a missing one stays off, and the
//! body then does what it did before: stands, ducks, or rides with its hands in its lap. Attachments use VIper's
//! inventory calls: [`validate`] checks at install the addresses the world's own list doesn't, and a mismatch turns
//! attachments off. Items' bytes are read through `mem::read_into`, which fails instead of faulting. `SIXM_WEAPON_LOOKS=0` turns attachments off and
//! `SIXM_POSTURES=0` the poses of other players' bodies.
use super::*;
use crate::game::stance::{self, CoverIn, CoverTrack, LookTrack, Posture, PostureIn, RawItem, SitTrack};
use revived_proto::Event;
use viper_rt::layout::game::inventory as inv_at;

/// (ped, Vec3 where, i32 timeout, bool, f32, bool, bool, i32, bool, bool, bool); the arguments after the place as
/// GTA V scripts pass them.
const N_TASK_PUT_PED_DIRECTLY_INTO_COVER: u64 = 0x941E_0131_BE8D_C6C1;
const N_IS_PED_DOING_DRIVEBY: u64 = 0xE407_0D40_4D3F_7933;
/// (ped, Vec3 at).
const N_TASK_VEHICLE_AIM_AT_COORD: u64 = 0x07BB_43F0_BB83_E161;

/// Item bytes looked at for a parent's key.
const ITEM_BYTES: usize = 0xC0;
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// Times a body is offered an attachment before this game is taken not to have it.
const LOOK_TRIES: u8 = 4;

/// For the status line and tests in game.
pub(super) static COVERS: AtomicU64 = AtomicU64::new(0);
pub(super) static COVERS_FAILED: AtomicU64 = AtomicU64::new(0);
pub(super) static SEATS: AtomicU64 = AtomicU64::new(0);
pub(super) static DRIVE_BYS: AtomicU64 = AtomicU64::new(0);
pub(super) static LOOKS_GIVEN: AtomicU64 = AtomicU64::new(0);

fn switch(cell: &'static OnceLock<bool>, name: &str) -> bool {
    *cell.get_or_init(|| std::env::var(name).map_or(true, |v| v != "0"))
}
fn postures_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    switch(&ON, "SIXM_POSTURES")
}
fn looks_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    LOOKS_CHECKED.load(Relaxed) && switch(&ON, "SIXM_WEAPON_LOOKS")
}

/// The item and inventory routines attachments call are this build's (set by [`validate`]).
static LOOKS_CHECKED: AtomicBool = AtomicBool::new(false);

/// Checks what `give_items`, `remove_item` and `item_def` call. Two globals have no bytes of their own: a checked
/// instruction reads each (`INV_TXN_NONE` in `INV_ADD_ITEMS_CHECKED`, `ITEMDEF_REGISTRY` in `ITEMDEF_REGISTRY_READ`).
pub(super) fn validate(base: usize) {
    let sites = [
        g::INV_ADD_ITEMS_CHECKED,
        g::INV_BEGIN_TXN,
        g::INV_TXN_REMOVE,
        g::INV_SUBMIT_TXN,
        g::ITEMDEF_FIND,
        g::ITEMDEF_REGISTRY_READ,
        g::ITEMDEF_NAME_LABEL,
    ];
    let ok = sites.iter().all(|site| {
        let mut bytes = vec![0; site.bytes.len()];
        site.is_known() && crate::game::mem::read_into(base + site.rva as usize, &mut bytes) && bytes == site.bytes
    });
    LOOKS_CHECKED.store(ok, Relaxed);
}

/// What we follow about the local player.
#[derive(Default)]
pub(super) struct LocalStance {
    began: Option<Instant>,
    joins: u64,
    cover: CoverTrack,
    pub(super) sit: SitTrack,
    look: LookTrack,
    look_at: Option<Instant>,
}

/// What another player's body was last told, by player id.
#[derive(Default)]
pub(super) struct BodyStance {
    /// The body this is about; another one starts from nothing.
    body: (usize, u32),
    now: Posture,
    /// Where and when the task for `now` was given.
    at: Option<(Vec3, Instant)>,
    /// When a seat or cover was last looked at.
    seated_check: Option<Instant>,
    seated_tries: u8,
    /// The body's tasks before it was told to take cover, and a spot where it didn't.
    before_cover: Vec<u16>,
    no_cover: Option<Vec3>,
    /// A scenario type that didn't start (or didn't hold) at this spot.
    no_seat: Option<(u32, Vec3)>,
    /// The place it aims at out of a vehicle.
    aim: Option<([f32; 3], Instant)>,
    drive_by: bool,
    look_at: Option<Instant>,
    /// Attachments we offered (hash, times), for this weapon.
    look_of: u32,
    offered: Vec<(u32, u8)>,
}

/// The natives the bodies need this tick.
#[derive(Clone, Copy, Default)]
pub(super) struct Natives {
    cover: Option<usize>,
    scenario: Option<usize>,
    in_scenario: Option<usize>,
    clear: Option<usize>,
    vehicle_aim: Option<usize>,
}

impl World {
    pub(super) fn posture_natives(&mut self) -> Natives {
        if !postures_on() {
            return Natives::default();
        }
        Natives {
            cover: self.native(N_TASK_PUT_PED_DIRECTLY_INTO_COVER),
            scenario: self.native(N_TASK_START_SCENARIO_IN_PLACE_HASH),
            in_scenario: self.native(N_IS_PED_ACTIVE_IN_SCENARIO),
            clear: self.native(N_CLEAR_PED_TASKS),
            vehicle_aim: self.native(N_TASK_VEHICLE_AIM_AT_COORD),
        }
    }

    /// Reads the local player once a tick: returns (in cover, aiming out of a vehicle) and queues seat and
    /// attachment changes for the session. `busy`: jumping or climbing.
    ///
    /// # Safety
    /// `local` is the live local ped.
    pub(super) unsafe fn local_stance(&mut self, local: usize, held: u32, dead: bool, busy: bool) -> (bool, bool) {
        let now = Instant::now();
        let began = *self.stance.began.get_or_insert(now);
        let now_ms = now.duration_since(began).as_millis() as u64;
        let joins = crate::game::STANCE_JOINS.load(Relaxed);
        if joins != self.stance.joins {
            self.stance.joins = joins;
            self.stance.sit.joined();
            self.stance.look.joined();
        }
        let me = Handle(engine::script_handle(local));
        let in_car = engine::ped_vehicle(local).is_some();
        let ask = |w: &mut World, hash: u64| w.native(hash).is_some_and(|n| cmd::invoke(n, Args::new().handle(me), 1).bool());

        let drive_by = in_car && !dead && ask(self, N_IS_PED_DOING_DRIVEBY);

        let asked = !in_car && !dead && (ask(self, N_IS_PED_GOING_INTO_COVER) || ask(self, N_IS_PED_AIMING_FROM_COVER));
        let tasks: Option<Vec<u16>> = self.stance.cover.wants_tasks(now_ms).then(|| ped_task_list(local).into_iter().map(|t| t.0).collect());
        let speed = engine::velocity(local).map_or(0.0, |v| v.x.hypot(v.y));
        let in_cover = self.stance.cover.update(now_ms, CoverIn { asked, tasks: tasks.as_deref(), speed, out: in_car || dead || busy });

        let mut scenario = 0;
        if !in_car && !dead {
            if let (Some(on), Some(ty)) = (self.native(N_IS_PED_ACTIVE_IN_SCENARIO), self.native(N_GET_SCENARIO_POINT_TYPE_PED_IS_USING)) {
                if cmd::invoke(on, Args::new().handle(me).bool(false), 1).bool() {
                    scenario = cmd::invoke(ty, Args::new().handle(me), 1).u32();
                }
            }
        }
        if let Some(scenario) = self.stance.sit.update(now_ms, scenario) {
            say(Event::Sit { id: 0, scenario });
        }

        if looks_on() && self.stance.look_at.is_none_or(|t| t.elapsed() >= LOOK_EVERY) {
            self.stance.look_at = Some(now);
            let weapon = if held == UNARMED || dead || !engine::weapon_exists(held) { 0 } else { held };
            let items = if weapon == 0 { Some(Vec::new()) } else { fitted(local, weapon) };
            if let Some((weapon, items)) = items.and_then(|items| self.stance.look.update(now_ms, weapon, items)) {
                say(Event::WeaponLook { id: 0, weapon, items });
            }
        }
        (in_cover, drive_by)
    }
}

fn say(ev: Event) {
    if let Ok(mut q) = crate::game::STANCE_OUT.lock() {
        if q.len() < 32 {
            q.push(ev);
        }
    }
}

/// The items fitted to `weapon` in a ped's inventory; `None` when it can't be read now.
unsafe fn fitted(ped: usize, weapon: u32) -> Option<Vec<u32>> {
    let inv = engine::inventory(ped);
    let item = if inv == 0 { 0 } else { engine::find_item(inv, weapon) };
    if item == 0 {
        return None;
    }
    let mut key = [0u8; 16];
    if !crate::game::mem::read_into(item + inv_at::ITEM_KEY, &mut key) {
        return None;
    }
    let mut items = Vec::new();
    for hash in engine::item_hashes(inv) {
        // Only what the game's own item table knows, and no second weapon.
        if hash == weapon || engine::weapon_exists(hash) {
            continue;
        }
        for at in engine::find_items(inv, hash) {
            let mut bytes = vec![0u8; ITEM_BYTES];
            if crate::game::mem::read_into(at, &mut bytes) {
                items.push(RawItem { at, hash, bytes });
            }
        }
    }
    Some(stance::fitted_to(item, key, inv_at::ITEM_KEY, &items))
}

impl BodyStance {
    /// Starts over for a new body.
    fn on(&mut self, actor: &Actor) {
        if self.body != (actor.ptr, actor.generation) {
            *self = BodyStance { body: (actor.ptr, actor.generation), ..Default::default() };
        }
    }

    /// Sitting or in cover: the body stays as it is while its player shoots.
    pub(super) fn holds(&self) -> bool {
        matches!(self.now, Posture::Cover | Posture::Sit(_))
    }

    /// It should duck: its player crouches, or is in cover that this game can't give the body.
    pub(super) fn ducks(&self) -> bool {
        self.now == Posture::Duck
    }

    /// A body on foot. True = it sits or is in cover: nothing else moves it this tick.
    ///
    /// # Safety
    /// `actor` is a live, dressed body on foot; `n` holds this game's natives.
    pub(super) unsafe fn on_foot(&mut self, n: &Natives, actor: &mut Actor, p: &Peer, speed: f32) -> bool {
        self.on(actor);
        let h = Handle(engine::script_handle(actor.ptr));
        if self.drive_by {
            self.end_drive_by(n, h);
        }
        let want = stance::posture(PostureIn {
            crouching: p.crouching,
            in_cover: p.in_cover,
            aiming: p.aiming,
            airborne: p.jumping || p.climbing,
            sitting: p.sitting,
            speed,
            cover_works: n.cover.is_some() && n.clear.is_some() && self.no_cover.is_none_or(|at| at.distance(p.at) > 1.5),
            sit_works: n.scenario.is_some() && n.clear.is_some() && self.no_seat.is_none_or(|(s, at)| s != p.sitting || at.distance(p.at) > 1.5),
        });
        if want != self.now {
            if self.holds() {
                if let Some(c) = n.clear {
                    cmd::invoke(c, Args::new().handle(h).bool(false).bool(false), 0);
                }
            }
            // Standing and ducking are the caller's: it gives the task anew at once instead of within 2 s.
            actor.held = None;
            actor.last_goal = None;
            (self.now, self.at, self.seated_check, self.seated_tries) = (want, None, None, 0);
        }
        let moved = self.at.map_or(f32::INFINITY, |(at, _)| at.distance(p.at));
        let since = self.at.map_or(Duration::MAX, |(_, t)| t.elapsed());
        match want {
            Posture::Stand | Posture::Duck => return false,
            Posture::Sit(scenario) => {
                let off = engine::position(actor.ptr).distance(p.at);
                let mut start = moved > 0.8;
                if !start && self.seated_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(3)) {
                    self.seated_check = Some(Instant::now());
                    let up = n.in_scenario.is_some_and(|f| !cmd::invoke(f, Args::new().handle(h).bool(false), 1).bool());
                    if since >= Duration::from_secs(3) && (off > 1.5 || (up && self.seated_tries >= 3)) {
                        // This game doesn't know the scenario here: the body stands, held and corrected as usual.
                        self.no_seat = Some((scenario, p.at));
                    } else if up && since >= Duration::from_secs(3) {
                        self.seated_tries += 1;
                        start = true;
                    }
                }
                if let Some(f) = n.scenario.filter(|_| start) {
                    engine::set_ped_position(actor.ptr, p.at, true);
                    engine::set_ped_heading(actor.ptr, p.heading);
                    // As ped copies start theirs: in place, without an end, with the way in.
                    cmd::invoke(f, Args::new().handle(h).u32(scenario).i32(-1).bool(true).u32(0).f32(-1.0).bool(false), 0);
                    self.at = Some((p.at, Instant::now()));
                    SEATS.fetch_add(1, Relaxed);
                }
            }
            Posture::Cover => {
                let off = engine::position(actor.ptr).distance(p.at);
                if moved > 0.35 && since >= Duration::from_millis(600) {
                    if off > 3.0 {
                        engine::set_ped_position(actor.ptr, p.at, true);
                        engine::set_ped_heading(actor.ptr, p.heading);
                    }
                    if self.at.is_none() {
                        self.before_cover = ped_task_list(actor.ptr).into_iter().map(|t| t.0).collect();
                    }
                    if let Some(f) = n.cover {
                        cmd::invoke(
                            f,
                            Args::new().handle(h).vec3(p.at).i32(-1).bool(false).f32(0.0).bool(false).bool(false).i32(0).bool(true).bool(false).bool(false),
                            0,
                        );
                    }
                    self.at = Some((p.at, Instant::now()));
                    COVERS.fetch_add(1, Relaxed);
                    self.seated_check = None;
                } else if since >= Duration::from_secs(2) && self.seated_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) && {
                    self.seated_check = Some(Instant::now());
                    let tasks: Vec<u16> = ped_task_list(actor.ptr).into_iter().map(|t| t.0).collect();
                    off > 1.5 || !stance::took_cover(&self.before_cover, &tasks)
                } {
                    // No cover for a body here (a car or a crate only that player's game has): duck instead.
                    self.no_cover = Some(p.at);
                    COVERS_FAILED.fetch_add(1, Relaxed);
                }
            }
        }
        // The usual corrections start from nothing once it gets up.
        actor.off_since = None;
        actor.high_since = None;
        actor.pinned = false;
        true
    }

    /// A body in a vehicle: a gun out of the window while its player has one.
    ///
    /// # Safety
    /// As [`Self::on_foot`], for a body in or on its way into a vehicle.
    pub(super) unsafe fn in_vehicle(&mut self, n: &Natives, actor: &mut Actor, p: &Peer) {
        self.on(actor);
        self.now = Posture::Stand; // getting in ended whatever it did
        self.at = None;
        let h = Handle(engine::script_handle(actor.ptr));
        let seated = engine::ped_vehicle(actor.ptr).is_some();
        let (true, true, Some(aim), Some(f)) = (seated && !p.lost, p.drive_by && p.weapon != 0, p.aim, n.vehicle_aim) else {
            if self.drive_by && seated {
                self.end_drive_by(n, h);
                arm(actor, 0);
            }
            return;
        };
        self.drive_by = true;
        arm(actor, p.weapon);
        let from = engine::position(actor.ptr);
        let from = [from.x, from.y, from.z + 0.4];
        if stance::aim_again(self.aim.map(|(a, t)| (a, t.elapsed().as_millis() as u64)), from, aim) {
            let at = stance::aim_place(from, aim);
            cmd::invoke(f, Args::new().handle(h).vec3(Vec3::new(at[0], at[1], at[2])), 0);
            self.aim = Some((at, Instant::now()));
            DRIVE_BYS.fetch_add(1, Relaxed);
        }
    }

    unsafe fn end_drive_by(&mut self, n: &Natives, h: Handle) {
        self.drive_by = false;
        self.aim = None;
        if let Some(c) = n.clear {
            // Not the "immediately" one: that throws a ped out of its vehicle.
            cmd::invoke(c, Args::new().handle(h).bool(false).bool(false), 0);
        }
    }

    /// Fits to the body's gun what is fitted to its player's.
    ///
    /// # Safety
    /// As [`Self::on_foot`].
    pub(super) unsafe fn weapon_look(&mut self, actor: &Actor, id: u8) {
        self.on(actor);
        if !looks_on() || self.look_at.is_some_and(|t| t.elapsed() < LOOK_EVERY) {
            return;
        }
        self.look_at = Some(Instant::now());
        let shown = actor.weapon_shown;
        if shown == 0 || actor.arming.is_some() || !engine::weapon_exists(shown) {
            return;
        }
        let want = crate::game::REMOTE_WEAPON_LOOKS.lock().ok().and_then(|m| m.get(&id).cloned()).filter(|(w, _)| *w == shown);
        let Some((_, want)) = want else { return };
        let inv = engine::inventory(actor.ptr);
        if inv == 0 {
            return;
        }
        // Only what we put there is taken off again: the last weapon's, or what its player removed.
        let same = self.look_of == shown;
        self.look_of = shown;
        self.offered.retain(|(hash, _)| {
            let keep = same && want.contains(hash);
            if !keep {
                let item = engine::find_item(inv, *hash);
                if item != 0 {
                    engine::remove_item(inv, item, g::ITEM_REMOVE_REASON);
                }
            }
            keep
        });
        for hash in want {
            let had = engine::find_item(inv, hash) != 0;
            let tries = self.offered.iter_mut().find(|(h, _)| *h == hash);
            // SAFETY of the hash (it came from another player): only an item this game's own table has, no weapon.
            if had || tries.as_ref().is_some_and(|(_, n)| *n >= LOOK_TRIES) || engine::weapon_exists(hash) || engine::item_def(hash).is_none() {
                continue;
            }
            match tries {
                Some((_, n)) => *n += 1,
                None => self.offered.push((hash, 1)),
            }
            if engine::give_items(inv, hash, 1) {
                LOOKS_GIVEN.fetch_add(1, Relaxed);
            }
        }
    }
}
