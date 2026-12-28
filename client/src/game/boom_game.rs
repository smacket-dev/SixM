//! SixM v0.4: the game's own explosions and projectiles between games, on the game thread. Child of `dedicated.rs`; what
//! is decided is in `sixm::boom` and `sixm::throws`, tested without the game.
//!
//! Ported from VI:MP (https://github.com/VI-MP/VI-MP, commit 20f8e41), `client/boom.h` (the shield, `step`, `play`),
//! `client/polishsync.h` (`throwSend`, `throwStep`, `copiesKeepNoProjectiles`, `onBoom`) and `client/vimp.cpp`
//! (`askStandIn`, `entitiesNear`), GPL-3.0-or-later, Copyright (c) the VI:MP contributors.
//! Changed: written in Rust on VIper's engine calls, so entities are found, read, made and deleted as SixM does
//! elsewhere; a launch goes out at once, without its fall; our own cars are shielded too, as SixM's wire doesn't say
//! whose explosion may harm us; the others' copies don't play the throw.
//!
//! Three parts, each off for good with one log line when a native isn't in the game or its answer can't be right:
//! - **The shield.** `ADD_EXPLOSION` has no "no damage" argument in this game. An explosion that is only shown (another
//!   player's, or a script's with `noDamage`) is made while everyone near is explosion proof. Without the shield it is
//!   made at damage scale 0, which harms nobody and is hardly seen.
//! - **Ours.** Every frame the game is asked for explosions near the player; those nobody made for someone else are told.
//! - **Projectiles.** What we launch is told; what others launch flies here as a harmless stand-in, and what their
//!   bodies launch here themselves is deleted.
//!
//! NOT verified in game with SixM. VI:MP measured the shield and the projectile native on build 1.0.2.1.
use super::*;
use crate::sixm::boom::{self, Ask, Blasts, Shield};
use crate::sixm::throws::{self, Flight, Launch, Mine, Shots};
use revived_proto::{explosion_flags, Event};

/// `GET_ENTITY_PROOFS(entity) -> bits`, `SET_ENTITY_PROOFS(entity, bits, bool)`.
const N_GET_ENTITY_PROOFS: u64 = 0x05EF_7715_930F_2528;
const N_SET_ENTITY_PROOFS: u64 = 0x9076_F447_0511_F663;
/// `IS_EXPLOSION_IN_SPHERE(type, vector3, radius) -> bool`, `IS_EXPLOSION_IN_AREA(type, vector3, vector3) -> bool`.
const N_IS_EXPLOSION_IN_SPHERE: u64 = 0x27D3_446F_29D2_27B9;
const N_IS_EXPLOSION_IN_AREA: u64 = 0xEC5D_A52C_7C6E_45BC;
/// `_GET_PROJECTILE_LAUNCHED_BY_PED(ped) -> entity`: only in the frame after the launch, none otherwise (VI:MP; the native
/// databases have the hash and its types, without a name).
const N_PROJECTILE_LAUNCHED_BY: u64 = 0x45C3_1B9F_8782_A497;
/// What a stand-in is made harmless and moved with, as VI:MP calls them: `FREEZE_ENTITY_POSITION(entity, bool)`,
/// `SET_ENTITY_INVINCIBLE(entity, bool)`, `SET_ENTITY_COORDS_NO_OFFSET(entity, vector3, bool, bool, bool, float)`.
/// `SET_ENTITY_COLLISION(entity, bool, bool, bool)` is in `dedicated.rs`.
const N_FREEZE_ENTITY_POSITION: u64 = 0x294E_68AB_8261_0485;
const N_SET_ENTITY_INVINCIBLE: u64 = 0x3BD9_0347_5A3C_78C9;
const N_SET_ENTITY_COORDS_NO_OFFSET: u64 = 0x53E2_5C7A_DC65_CCAE;
/// `SET_ENTITY_ROTATION(entity, vector3, order, bool)`. VI:MP found that it takes radians in this game.
const N_SET_ENTITY_ROTATION: u64 = 0x0121_BBE1_6337_CEB2;

/// Messages kept for the session at most.
const MAX_OUT: usize = 64;
/// How long what we last held counts as what we threw: the last grenade leaves the hand empty.
const HELD_FOR: Duration = Duration::from_secs(2);
/// How often the counts are logged at most, when they changed.
const SUM_EVERY: Duration = Duration::from_secs(60);

/// An entity of one of the game's pools, as long as it is the same one.
#[derive(Clone, Copy, PartialEq)]
struct Same {
    pool: engine::Pool,
    ptr: usize,
    slot: u32,
}

impl Same {
    fn of(pool: engine::Pool, ptr: usize) -> Option<Self> {
        pool.slot_of(ptr).map(|slot| Self { pool, ptr, slot })
    }

    fn live(&self) -> bool {
        self.pool.slot_of(self.ptr) == Some(self.slot)
    }

    /// The handle the game's commands take.
    ///
    /// # Safety
    /// The entity must be live, on the game thread.
    unsafe fn handle(&self) -> Handle {
        // SAFETY: the caller's promise.
        Handle(engine::script_handle(self.ptr))
    }
}

/// A stand-in for another player's projectile.
struct StandIn {
    by: u8,
    flight: Flight,
    model: u64,
    id: u32,
    /// Our request for its model.
    request: u16,
    made: Option<Same>,
}

/// The commands a stand-in needs.
#[derive(Clone, Copy)]
struct Moves {
    collision: usize,
    freeze: usize,
    invincible: usize,
    place: usize,
    turn: Option<usize>,
}

#[derive(Default)]
pub(super) struct Booms {
    /// Time zero of the clock the decisions take.
    zero: Option<Instant>,
    blasts: Blasts,
    shield: Shield<Same>,
    /// Off for good.
    no_shield: bool,
    no_watch: bool,
    no_launch: bool,
    no_stand_ins: bool,
    /// Our projectiles.
    mine: Mine<Same>,
    launched: Option<Handle>,
    held: Option<(u32, Instant)>,
    /// Others'.
    flying: Vec<StandIn>,
    shots: Shots<(u8, [f64; 3], [f32; 3], u32)>,
    models: Option<std::collections::HashMap<u32, u64>>,
    /// Projectiles sent, shown, and launched here by others' bodies.
    counts: [u64; 3],
    said: Option<(Instant, [u64; 7])>,
}

/// The two questions about explosions.
struct Game {
    sphere: usize,
    area: usize,
}

impl Ask for Game {
    fn sphere(&mut self, kind: i32, at: [f32; 3], radius: f32) -> bool {
        // SAFETY: made only in `boom_watch`, on the game thread inside the tick hook, with this game's own handler; plain numbers.
        unsafe { cmd::invoke(self.sphere, Args::new().i32(kind).vec3(v3(at)).f32(radius), 1) }.bool()
    }
    fn area(&mut self, low: [f32; 3], high: [f32; 3]) -> bool {
        // SAFETY: as above.
        unsafe { cmd::invoke(self.area, Args::new().i32(-1).vec3(v3(low)).vec3(v3(high)), 1) }.bool()
    }
}

fn v3(p: [f32; 3]) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

fn f3(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

fn send(e: Event) {
    if let Ok(mut q) = crate::game::BLASTS_OUT.lock() {
        if q.len() < MAX_OUT {
            q.push(e);
        }
    }
}

impl World {
    fn boom_now(&mut self) -> u64 {
        self.boom.zero.get_or_insert_with(Instant::now).elapsed().as_millis() as u64
    }

    // ---- The shield ----

    /// An explosion is about to be made here at `at`. Returns the damage scale to make it with, `None` for one
    /// this game had by itself already.
    ///
    /// # Safety
    /// The game thread, inside the tick hook.
    pub(super) unsafe fn boom_making(&mut self, at: Vec3, e: &sixm_lua_client::Explosion) -> Option<f32> {
        let now = self.boom_now();
        let had = e.no_damage && self.boom.blasts.had(f3(at), e.kind, now);
        if !had {
            self.boom.blasts.made(f3(at), e.kind, now);
        }
        for s in &mut self.boom.flying {
            if s.flight.near_boom(f3(at), now) {
                s.flight.end();
            }
        }
        if had {
            return None;
        }
        if !e.no_damage {
            return Some(e.scale);
        }
        if e.invisible || e.scale <= 0.0 {
            return Some(0.0); // nothing to see, so nobody has to be proof against it
        }
        // SAFETY: the caller's promise.
        match self.boom_shield(at, now) {
            Ok(()) => Some(e.scale),
            Err(why) => {
                if !std::mem::replace(&mut self.boom.no_shield, true) {
                    self.script.log.push(format!("explosions: others' are only hinted at, so that they harm nobody here: {why}"));
                    for who in self.boom.shield.end() {
                        // SAFETY: as above.
                        self.boom_proof(who, false);
                    }
                }
                Some(0.0)
            }
        }
    }

    /// Everyone near is explosion proof from now on, for a while. Whoever a script made proof is left alone, now and later.
    ///
    /// # Safety
    /// As [`World::boom_making`].
    unsafe fn boom_shield(&mut self, at: Vec3, now: u64) -> Result<(), String> {
        if self.boom.no_shield {
            return Err(String::new()); // said already
        }
        let (Some(get), Some(_)) = (self.native(N_GET_ENTITY_PROOFS), self.native(N_SET_ENTITY_PROOFS)) else {
            return Err("GET_ENTITY_PROOFS or SET_ENTITY_PROOFS isn't in this game".into());
        };
        for pool in [engine::Pool::Peds, engine::Pool::Vehicles] {
            for ptr in pool.live() {
                // SAFETY: `live` lists the pool's live entities, in the same tick; one the world is still making is left alone.
                if engine::position(ptr).distance(at) > boom::SHIELD_M || world_pending(ptr) {
                    continue;
                }
                let Some(who) = Same::of(pool, ptr) else { continue };
                if self.boom.shield.extend(who, now) {
                    continue;
                }
                // SAFETY: a live entity's own handle, to a command that takes one and gives a number.
                let proof = || cmd::invoke(get, Args::new().handle(who.handle()), 1).u32() & boom::EXPLOSION_PROOF != 0;
                if proof() {
                    continue;
                }
                self.boom_proof(who, true);
                if !proof() {
                    return Err("SET_ENTITY_PROOFS doesn't do what SixM expects".into());
                }
                self.boom.shield.add(who, now);
            }
        }
        Ok(())
    }

    /// Turns one entity's explosion proof on or off; its other proofs stay as they are.
    ///
    /// # Safety
    /// As [`World::boom_making`].
    unsafe fn boom_proof(&mut self, who: Same, on: bool) {
        let (Some(get), Some(set)) = (self.native(N_GET_ENTITY_PROOFS), self.native(N_SET_ENTITY_PROOFS)) else { return };
        if !who.live() {
            return;
        }
        // SAFETY: a live entity's own handle and plain numbers.
        let h = who.handle();
        let had = cmd::invoke(get, Args::new().handle(h), 1).u32();
        let want = if on { had | boom::EXPLOSION_PROOF } else { had & !boom::EXPLOSION_PROOF };
        if want != had {
            cmd::invoke(set, Args::new().handle(h).u32(want).bool(false), 0);
        }
    }

    /// Every frame: whoever's time is over can be harmed by explosions again.
    ///
    /// # Safety
    /// As [`World::boom_making`].
    pub(super) unsafe fn boom_unshield(&mut self) {
        if self.boom.shield.is_empty() {
            return;
        }
        let now = self.boom_now();
        for who in self.boom.shield.over(now) {
            // SAFETY: the caller's promise.
            self.boom_proof(who, false);
        }
    }

    // ---- Every frame ----

    /// # Safety
    /// The game thread, inside the tick hook, with the live local ped.
    pub(super) unsafe fn boom_tick(&mut self, local: usize) {
        let now = self.boom_now();
        if crate::game::LOCAL_ID.load(Relaxed) == 0 {
            // No session: nobody to tell, and nothing of the last one stays.
            for s in std::mem::take(&mut self.boom.flying) {
                s.remove();
            }
            return;
        }
        // SAFETY: the caller's promise, for all of these.
        self.boom_launch(local, now);
        self.boom_bodies();
        self.boom_watch(local, now);
        self.boom_stand_ins(now);
        self.boom_sum();
    }

    fn boom_sum(&mut self) {
        let b = &self.boom.blasts;
        let [sent, shown, removed] = self.boom.counts;
        let n = [b.told, b.shown, b.others, b.kept_back, sent, shown, removed];
        let (at, last) = *self.boom.said.get_or_insert((Instant::now(), [0; 7]));
        if n != last && at.elapsed() >= SUM_EVERY {
            self.boom.said = Some((Instant::now(), n));
            self.script.log.push(format!(
                "explosions so far: {} told, {} made here for others or scripts, {} of those seen, {} kept back; projectiles: {} told, {} shown, {} of others' bodies removed",
                n[0], n[1], n[2], n[3], n[4], n[5], n[6]
            ));
        }
    }

    // ---- Our explosions ----

    /// # Safety
    /// As [`World::boom_tick`].
    unsafe fn boom_watch(&mut self, local: usize, now: u64) {
        if self.boom.no_watch {
            return;
        }
        // SAFETY: a live object, checked by `live`.
        self.boom.mine.follow(now, |p| p.live().then(|| unsafe { f3(engine::position(p.ptr)) }));
        let asked = match (self.native(N_IS_EXPLOSION_IN_SPHERE), self.native(N_IS_EXPLOSION_IN_AREA)) {
            // SAFETY: a live ped (the caller's promise).
            (Some(sphere), Some(area)) => self.boom.blasts.step(&mut Game { sphere, area }, f3(engine::position(local)), now),
            _ => Err("IS_EXPLOSION_IN_SPHERE or IS_EXPLOSION_IN_AREA isn't in this game"),
        };
        let own = match asked {
            Ok(own) => own,
            Err(why) => {
                self.boom.no_watch = true;
                self.script.log.push(format!("explosions: this game's own aren't told to the others: {why}"));
                return;
            }
        };
        for o in own {
            // Our grenade went off, seconds after the throw: what it does to another player's body is ours to report.
            if let Some(weapon) = self.boom.mine.caused(o.pos) {
                self.last_local_shot = Some(Instant::now());
                self.last_shot_weapon = weapon;
            }
            if o.tell {
                send(Event::Explosion { id: 0, kind: o.kind, pos: o.pos.map(f64::from), scale: 1.0, shake: 1.0, flags: explosion_flags::AUDIBLE, owner: 0 });
            }
        }
    }

    // ---- Our projectiles, and others' bodies' ----

    /// What `ped` launched in the last frame, if anything. An error: what the game gives is no object.
    ///
    /// # Safety
    /// `ped` must be a live ped, on the game thread, and `n` the handler of the command.
    unsafe fn launched_by(n: usize, ped: usize) -> Result<Option<(Handle, Same)>, ()> {
        // SAFETY: the caller's promise; the command takes a ped and gives a 16-byte handle.
        let h = cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ped))), 2).handle();
        if h.is_none() {
            return Ok(None);
        }
        // SAFETY: the game's own lookup of a handle it just gave (0 for one that is nothing now).
        match cmd::entity_from_handle(h) {
            0 => Ok(None),
            ptr => Same::of(engine::Pool::Objects, ptr).map(|s| Some((h, s))).ok_or(()),
        }
    }

    fn boom_no_launch(&mut self, why: &str) {
        self.boom.no_launch = true;
        self.script.log.push(format!("projectiles: ours aren't told, and others' bodies may keep theirs: {why}"));
    }

    /// # Safety
    /// As [`World::boom_tick`].
    unsafe fn boom_launch(&mut self, local: usize, now: u64) {
        if self.boom.no_launch {
            return;
        }
        let Some(n) = self.native(N_PROJECTILE_LAUNCHED_BY) else {
            return self.boom_no_launch("the game doesn't have the command that names a ped's projectile");
        };
        let held = crate::game::LOCAL_WEAPON.load(Relaxed) as u32;
        if ![0, script_game::NO_WEAPON, script_game::WEAPON_UNARMED].contains(&held) {
            self.boom.held = Some((held, Instant::now()));
        }
        // SAFETY: the caller's promise.
        let (h, it) = match Self::launched_by(n, local) {
            Ok(Some(x)) => x,
            Ok(None) => return,
            Err(()) => return self.boom_no_launch("it names something that is no object"),
        };
        if self.boom.launched.replace(h) == Some(h) {
            return;
        }
        let weapon = self.boom.held.filter(|(_, t)| t.elapsed() < HELD_FOR).map_or(0, |(w, _)| w);
        // SAFETY: a live object of the pool (`launched_by`).
        let (at, vel) = (engine::position(it.ptr), engine::velocity(it.ptr));
        self.boom.mine.launched(it, weapon, f3(at), now);
        let Some(vel) = vel else { return }; // no physics: it doesn't fly
        let l = Launch { weapon, model: engine::model_of(it.ptr) as u32, pos: f3(at).map(f64::from), vel: f3(vel) };
        if l.sane() {
            self.boom.counts[0] += 1;
            send(Event::Projectile { id: 0, weapon, model: l.model, origin: l.pos, vel: l.vel });
        }
    }

    /// Another player's body keeps no projectile of its own: it would go off here besides the blast its player's game
    /// tells. Deleted as an object in the frame after it leaves: `_REMOVE_ALL_PROJECTILES_OWNED_BY_PED` left a grenade
    /// there that went off (VI:MP, seen in the game).
    ///
    /// # Safety
    /// As [`World::boom_tick`].
    unsafe fn boom_bodies(&mut self) {
        if self.boom.no_launch {
            return;
        }
        let Some(n) = self.native(N_PROJECTILE_LAUNCHED_BY) else { return };
        let bodies: Vec<usize> = self.actors.values().filter(|a| a.live()).map(|a| a.ptr).collect();
        for ped in bodies {
            // SAFETY: a live body of ours.
            match Self::launched_by(n, ped) {
                Ok(None) => {}
                Ok(Some((_, it))) => {
                    if let Some(why) = map_fx::differs(&[g::OBJECT_DESTROY]) {
                        return self.boom_no_launch(&why);
                    }
                    // SAFETY: a live object, not the player's.
                    engine::delete_object(it.ptr);
                    self.boom.counts[2] += 1;
                }
                Err(()) => return self.boom_no_launch("it names something that is no object"),
            }
        }
    }

    // ---- Others' projectiles ----

    /// Other players' shots, without those that were throws.
    pub(super) fn boom_shots(&mut self, shots: Vec<(u8, [f64; 3], [f32; 3], u32)>) -> Vec<(u8, [f64; 3], [f32; 3], u32)> {
        let now = self.boom_now();
        // Known before their shots are looked at.
        if let Ok(q) = crate::game::PROJECTILES_IN.lock() {
            q.iter().for_each(|(by, l)| self.boom.shots.threw(*by, l.weapon));
        }
        for s in shots {
            self.boom.shots.arrived(s.0, s.3, s, now);
        }
        self.boom.shots.due(now)
    }

    fn boom_moves(&mut self) -> Result<Moves, String> {
        if let Some(why) = map_fx::differs(&[g::OBJECT_CREATE_AT, g::OBJECT_DESTROY]) {
            return Err(why);
        }
        let mut need = |hash: u64, name: &str| self.native(hash).ok_or_else(|| format!("{name} isn't in this game"));
        Ok(Moves {
            collision: need(N_SET_ENTITY_COLLISION, "SET_ENTITY_COLLISION")?,
            freeze: need(N_FREEZE_ENTITY_POSITION, "FREEZE_ENTITY_POSITION")?,
            invincible: need(N_SET_ENTITY_INVINCIBLE, "SET_ENTITY_INVINCIBLE")?,
            place: need(N_SET_ENTITY_COORDS_NO_OFFSET, "SET_ENTITY_COORDS_NO_OFFSET")?,
            turn: self.native(N_SET_ENTITY_ROTATION),
        })
    }

    /// # Safety
    /// As [`World::boom_tick`].
    unsafe fn boom_stand_ins(&mut self, now: u64) {
        let new = crate::game::PROJECTILES_IN.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        if self.boom.no_stand_ins || new.is_empty() && self.boom.flying.is_empty() {
            return;
        }
        let moves = match self.boom_moves() {
            Ok(m) => m,
            Err(why) => {
                self.boom.no_stand_ins = true;
                self.script.log.push(format!("projectiles: others' aren't shown: {why}"));
                return;
            }
        };
        for (by, l) in new {
            if !l.sane() || self.boom.flying.len() >= throws::MAX_FLIGHTS || self.boom.flying.iter().filter(|s| s.by == by).count() >= throws::MAX_FLIGHTS_EACH {
                continue;
            }
            let models = self.boom.models.get_or_insert_with(|| {
                let plain = |kind: u8| kind != g::archetype::TYPE_PED && kind != g::archetype::TYPE_VEHICLE;
                engine::all_models().into_iter().filter(|(_, kind)| plain(*kind)).map(|(h, _)| (h as u32, h)).collect()
            });
            let Some((model, info)) = models.get(&l.model).and_then(|h| Some((*h, engine::lookup_model(*h)?))) else { continue };
            self.boom.flying.push(StandIn { by, flight: Flight::new(l, now), model, id: info.id, request: engine::request_model(info.id), made: None });
        }
        for mut s in std::mem::take(&mut self.boom.flying) {
            // SAFETY: the caller's promise; `moves` are this game's own handlers.
            if !s.flight.over(now) && s.step(&moves, now, &mut self.boom.counts[1]) {
                self.boom.flying.push(s);
            } else {
                s.remove();
            }
        }
    }
}

impl StandIn {
    /// Makes it once its model is in, then keeps it on its curve. False: it is gone, or can't be made.
    ///
    /// # Safety
    /// The game thread, inside the tick hook; `m` are this game's handlers of those commands.
    unsafe fn step(&mut self, m: &Moves, now: u64, shown: &mut u64) -> bool {
        // SAFETY (all calls below): a live object's own handle and plain numbers, to commands that take them.
        if self.made.is_none() {
            if !engine::model_loaded(self.id) {
                return true;
            }
            let ptr = engine::create_object(self.model, v3(self.flight.place(now)), 0.0);
            let Some(it) = Same::of(engine::Pool::Objects, ptr).filter(|_| ptr != 0) else { return false };
            let h = it.handle();
            cmd::invoke(m.collision, Args::new().handle(h).bool(false).bool(false).bool(false), 0);
            cmd::invoke(m.freeze, Args::new().handle(h).bool(true), 0);
            cmd::invoke(m.invincible, Args::new().handle(h).bool(true), 0);
            self.made = Some(it);
            *shown += 1;
        }
        let Some(it) = self.made.filter(Same::live) else { return false };
        if !self.flight.resting() {
            let p = self.flight.place(now);
            // From a little above, or one that just passed through the ground would find the floor below.
            self.flight.land(engine::ground_z(Vec3::new(p[0], p[1], p[2] + 1.0)), now);
        }
        let h = it.handle();
        cmd::invoke(m.place, Args::new().handle(h).vec3(v3(self.flight.place(now))).bool(false).bool(false).bool(false).f32(-1.0), 0);
        if let Some(turn) = m.turn.filter(|_| !self.flight.resting()) {
            let (pitch, heading) = throws::facing(self.flight.velocity(now));
            cmd::invoke(turn, Args::new().handle(h).vec3(Vec3::new(pitch, 0.0, heading)).i32(2).bool(true), 0);
        }
        true
    }

    /// # Safety
    /// The game thread, inside the tick hook.
    unsafe fn remove(self) {
        if let Some(it) = self.made.filter(Same::live) {
            // SAFETY: a live object that this file made.
            engine::delete_object(it.ptr);
        }
        if self.request != 0 {
            engine::release_model_request(self.request);
        }
    }
}
