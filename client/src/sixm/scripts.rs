//! SixM v0.4: the server's client scripts, run in the game client (`crates/sixm-lua-client`).
//!
//! The session feeds [`Scripts`] what the net thread passes on (joins, events, the end of a session) and ticks it
//! once a tick with the local player as the game last read it. Scripts reach the game through [`TickHost`]: reads
//! come from the game side's latest [`Snapshot`] (`game_bridge`), and what scripts ask the game to do becomes an
//! [`Op`] the game thread applies on its next frame. Chat lines and the local player's teleport go through the
//! `crate::game` statics the rest of the session uses.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use revived_net::proto::outfit::Item;
use revived_net::proto::{Event, PlayerState};
use revived_net::LinkEvent;
use revived_net::proto::car::{Edit, Sheet};
use sixm_lua_client::{
    remote_player, PartSlot, AnimPlay, AttachTo, ScenarioPlay,
    Blip, BlipAt, BlipInfo, ClearArea, ClientScripts, Density, Draw, Entity, EntityInfo, EntityKind, Explosion, Feature, FxAt, GameHost, HostError, HostResult, Key, KeyMapping, LocalBody,
    Limits, Mapper, ModelInfo, Motion, Ptfx, RemoteVehicle, SoundHandle, SoundSpec, TextBoxEnd, TextBoxSpec, Vitals, Weather, LOCAL_PED,
};

use crate::game::Camera;

use super::game_bridge::{self as bridge, Op, Snapshot};
use super::map_rules;

/// Script entities one client may have at once (each is a real ped or vehicle in this game).
pub const MAX_SCRIPT_ENTITIES: usize = 256;
/// Ops waiting for the game thread beyond this are dropped (the game isn't ticking: loading, a stall).
const MAX_QUEUED_OPS: usize = 4096;
/// Doors scripts may have in the door system at once.
const MAX_SCRIPT_DOORS: usize = 1024;
/// Handles scripts get for entities they make start here (1 is the local ped).
const FIRST_HANDLE: Entity = 0x100;

/// What scripts see of the game this tick, and what they asked of it.
#[derive(Default)]
struct HostState {
    local: Option<PlayerState>,
    snap: Arc<Snapshot>,
    /// The snapshot with the expected effect of every op the game hasn't applied yet.
    entities: BTreeMap<Entity, EntityInfo>,
    /// SixM v0.2: the same for the rotation and speed of entities scripts and the server made.
    motions: BTreeMap<Entity, Motion>,
    weapons: BTreeMap<Entity, std::collections::BTreeSet<u32>>,
    clock: Option<[u8; 3]>,
    weather: Option<Weather>,
    /// Ops sent and not yet applied by the game (sequence, op), and ops of this tick, not yet sent.
    pending: Vec<(u64, Op)>,
    out: Vec<(u64, Op)>,
    seq: u64,
    next_handle: Entity,
    /// Entities scripts made that are still theirs (until deleted), by kind.
    made: BTreeMap<Entity, EntityKind>,
    /// SixM v0.2: those of them that are network entities.
    nets: BTreeMap<revived_net::proto::NetId, Entity>,
    teleport: Option<[f64; 3]>,
    /// SixM v0.6: entities scripts asked `FreezeEntityPosition` to hold.
    frozen: std::collections::BTreeSet<Entity>,
    /// SixM v0.4 (protocol 35): script-made peds whose clothes the game side reads.
    outfits_watched: std::collections::BTreeSet<Entity>,
    /// Lines for the chat; `None` empties it.
    chat: Vec<Option<String>>,
    /// The game camera as the session last read it (for `GetScreenCoordFromWorldCoord`).
    camera: Option<Camera>,
    /// The overlay draws scripts' markers and text (`overlay = true`).
    overlay: bool,
    /// SixM v0.2: the last number given to a script fire or looped effect.
    last_fx: u32,
    /// SixM v0.2: what the game side was asked to watch, oldest first (IPLs, places with their handle, entity sets).
    ipls: VecDeque<String>,
    interiors: VecDeque<([i64; 3], i64)>,
    last_interior: i64,
    sets: VecDeque<(i64, String)>,
    /// SixM v0.2: doors scripts put in the door system: lock state and open ratio.
    doors: BTreeMap<u32, (u8, f32)>,
    /// SixM v0.2 (protocol 38): how vehicles are, and what fits which model the game side was asked, and when.
    cars: BTreeMap<Entity, Sheet>,
    slots_asked: BTreeMap<u64, std::time::Instant>,
    /// Pad buttons read this tick (read at the first pad mapping, once a tick).
    pad: std::cell::Cell<Option<u32>>,
    /// SixM v0.5: the open text box.
    text_box: Option<crate::overlay::text_box::Open>,
}

impl HostState {
    fn rebuild(&mut self) {
        let s = self.snap.clone();
        self.pending.retain(|(n, _)| *n > s.applied);
        self.entities = s.entities.clone();
        self.motions = s.motions.clone();
        self.cars = s.cars.clone();
        self.weapons = s.weapons.clone();
        self.clock = s.clock;
        self.weather = s.weather;
        let ops: Vec<Op> = self.pending.iter().chain(&self.out).map(|(_, o)| o.clone()).collect();
        for op in &ops {
            self.expect(op);
        }
    }

    /// Shows what `op` will do once the game applies it.
    fn expect(&mut self, op: &Op) {
        match op {
            Op::SetCoords(e, p) => {
                if let Some(i) = self.entities.get_mut(e) {
                    i.pos = *p;
                }
                if let Some(m) = self.motions.get_mut(e) {
                    m.pos = *p;
                }
            }
            Op::SetHeading(e, h) => {
                if let Some(i) = self.entities.get_mut(e) {
                    i.heading = *h;
                }
                if let Some(m) = self.motions.get_mut(e) {
                    m.rot = Motion::still(m.pos, *h).rot;
                }
            }
            Op::Place(e, m) => {
                if let Some(i) = self.entities.get_mut(e) {
                    (i.pos, i.heading) = (m.pos, m.heading());
                    self.motions.insert(*e, *m);
                }
            }
            Op::Car(e, edit) => {
                if let Some(c) = self.cars.get_mut(e) {
                    c.edit(edit.clone());
                }
            }
            Op::GetOut(ped, _) => {
                if let Some(i) = self.entities.get_mut(ped) {
                    i.vehicle = 0;
                }
            }
            Op::SetHealth(e, h) => {
                if let Some(i) = self.entities.get_mut(e) {
                    i.health = *h;
                }
            }
            Op::SetArmour(e, a) => {
                if let Some(i) = self.entities.get_mut(e) {
                    i.armour = *a;
                }
            }
            Op::GiveWeapon { ped, weapon, equip, .. } => {
                self.weapons.entry(*ped).or_default().insert(*weapon);
                if *equip {
                    if let Some(i) = self.entities.get_mut(ped) {
                        i.weapon = *weapon;
                    }
                }
            }
            Op::RemoveWeapon(ped, w) => {
                self.weapons.entry(*ped).or_default().remove(w);
                if let Some(i) = self.entities.get_mut(ped).filter(|i| i.weapon == *w) {
                    i.weapon = 0;
                }
            }
            Op::RemoveAllWeapons(ped) => {
                self.weapons.remove(ped);
                if let Some(i) = self.entities.get_mut(ped) {
                    i.weapon = 0;
                }
            }
            Op::SelectWeapon(ped, w) => {
                if let Some(i) = self.entities.get_mut(ped) {
                    i.weapon = *w;
                }
            }
            Op::Delete(e) => {
                self.entities.remove(e);
                self.motions.remove(e);
                self.cars.remove(e);
                for i in self.entities.values_mut() {
                    if i.vehicle == *e {
                        i.vehicle = 0;
                    }
                }
            }
            Op::EnterVehicle { ped, vehicle, .. } => {
                if self.entities.contains_key(vehicle) {
                    if let Some(i) = self.entities.get_mut(ped) {
                        i.vehicle = *vehicle;
                    }
                }
            }
            Op::SetClock(t) => self.clock = Some(*t),
            Op::SetWeather(w, _) => self.weather = Some(Weather { from: *w, to: *w, blend: 0.0 }),
            _ => {}
        }
    }

    fn send(&mut self, op: Op) {
        self.seq += 1;
        self.expect(&op);
        self.out.push((self.seq, op));
    }

    fn on(&self, f: Feature) -> HostResult<()> {
        // Drawing and input don't go through the game thread.
        match f {
            Feature::Draw if !self.overlay => return Err(HostError::unsupported("SixM's overlay is off (overlay = false / REVIVED_OVERLAY=0)")),
            Feature::Draw | Feature::Input => return Ok(()),
            Feature::TextInput if cfg!(windows) => return Ok(()),
            Feature::TextInput => return Err(HostError::unsupported("the text box needs Windows")),
            Feature::Sounds => return Err(HostError::unsupported(NO_AUDIO)),
            _ => {}
        }
        if self.snap.applied == 0 && self.snap.entities.is_empty() && self.snap.off.is_empty() && self.snap.models.is_none() {
            // No snapshot yet: the game side isn't running (not in the world yet, or SixM's game hooks are off).
            return Err(HostError::failed("the game isn't ready yet"));
        }
        self.snap.off.get(&f).map_or(Ok(()), |why| Err(HostError::Unsupported(why.clone())))
    }

    /// As [`HostState::on`], but before the game side's first snapshot it accepts: the op waits in the queue
    /// and the game thread checks the group when it applies it. For what resources typically do as they
    /// start (blips, subtitles), when the game side hasn't run yet.
    fn on_or_queue(&self, f: Feature) -> HostResult<()> {
        match self.on(f) {
            Err(HostError::Failed(_)) => Ok(()),
            r => r,
        }
    }

    fn next_fx(&mut self) -> u32 {
        self.last_fx = self.last_fx.wrapping_add(1).max(1);
        self.last_fx
    }

    /// The lock state and ratio of a door scripts or the server put in the door system.
    fn door(&self, hash: u32) -> Option<(u8, f32)> {
        self.doors.get(&hash).copied().or_else(|| map_rules::map(|m| m.want.doors.get(&hash).map(|d| (d.state, d.ratio.unwrap_or(0.0)))))
    }

    /// Remembers that the game side watches `what`, forgetting the oldest past the cap. False if it already did.
    fn watch<T: PartialEq>(list: &mut VecDeque<T>, what: T) -> bool {
        if list.contains(&what) {
            return false;
        }
        if list.len() >= bridge::MAX_WATCHED {
            list.pop_front();
        }
        list.push_back(what);
        true
    }

    fn ped(&self, e: Entity) -> HostResult<()> {
        // SixM v0.2: another player's body; the game side checks it is there when it applies the op.
        if remote_player(e).is_some() {
            return Ok(());
        }
        match self.entity(e) {
            Some(i) if i.kind == EntityKind::Ped => Ok(()),
            Some(_) => Err(HostError::failed(format!("entity {e} is not a ped"))),
            None => Err(HostError::failed(format!("no entity {e}"))),
        }
    }

    fn entity(&self, e: Entity) -> Option<EntityInfo> {
        if e == LOCAL_PED {
            let s = self.local?;
            return self.entities.get(&e).copied().or_else(|| {
                Some(EntityInfo {
                    kind: EntityKind::Ped,
                    model: u64::from(s.model),
                    pos: s.pos,
                    heading: f64::from(s.heading).to_degrees().rem_euclid(360.0),
                    health: i32::from(s.health),
                    max_health: 100,
                    armour: 0,
                    vehicle: 0,
                    weapon: s.weapon,
                    upright: 1.0,
                })
            });
        }
        self.entities.get(&e).copied()
    }

    fn model(&self, hash: u64) -> HostResult<Option<ModelInfo>> {
        self.on(Feature::Models)?;
        let index = self.snap.models.as_ref().ok_or_else(|| HostError::failed("the game's model list isn't read yet"))?;
        Ok(index.full(hash).map(|h| ModelInfo { hash: h, kind: index.kinds[&h], loaded: self.snap.loaded.contains(&h) }))
    }

    fn create(&mut self, kind: EntityKind, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity> {
        self.on(Feature::Spawning)?;
        let what = match kind {
            EntityKind::Ped => "ped",
            EntityKind::Vehicle => "vehicle",
            EntityKind::Object => "object",
        };
        let info = self.model(model)?.filter(|m| m.kind == kind).ok_or_else(|| HostError::failed(format!("{model:#x} is not a {what} model")))?;
        if !info.loaded {
            return Err(HostError::failed(format!("model {:#x} isn't loaded (RequestModel, then wait for HasModelLoaded)", info.hash)));
        }
        if self.made.len() >= MAX_SCRIPT_ENTITIES {
            return Err(HostError::failed(format!("scripts already have {MAX_SCRIPT_ENTITIES} entities in this game")));
        }
        let handle = self.next_handle.max(FIRST_HANDLE);
        self.next_handle = handle + 1;
        self.made.insert(handle, kind);
        self.send(Op::Create { handle, kind, model: info.hash, pos, heading });
        Ok(handle)
    }
}

#[derive(Clone, Default)]
struct TickHost(Rc<RefCell<HostState>>);

impl GameHost for TickHost {
    fn local_body(&self) -> Option<LocalBody> {
        self.0.borrow().snap.body.clone()
    }
    fn last_write(&self) -> u64 {
        self.0.borrow().seq
    }
    fn set_ammo(&mut self, ped: Entity, weapon: u32, ammo: i32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Ammo)?;
        s.ped(ped)?;
        s.send(Op::SetAmmo(ped, weapon, ammo.max(0)));
        Ok(())
    }
    fn revive_local(&mut self) -> HostResult<()> {
        // Scripts have no local ped while it is dead: the game side checks the body.
        let mut s = self.0.borrow_mut();
        s.on(Feature::Revive)?;
        s.send(Op::Revive);
        Ok(())
    }
    fn local_player(&self) -> Option<PlayerState> {
        self.0.borrow().local
    }
    fn begin_frame(&mut self) {
        let snap = bridge::SNAPSHOT.lock().ok().and_then(|s| s.clone());
        let mut s = self.0.borrow_mut();
        if let Some(snap) = snap {
            s.snap = snap;
        }
        s.pad.set(None);
        s.rebuild();
        // Entities the game no longer has (deleted by the game, or by a session change) are no longer scripts'.
        let gone: Vec<Entity> = s.made.keys().copied().filter(|e| !s.snap.entities.contains_key(e) && s.snap.applied >= s.seq && !s.out.iter().any(|(_, o)| matches!(o, Op::Create { handle, .. } if handle == e))).collect();
        for e in gone {
            s.made.remove(&e);
            s.outfits_watched.remove(&e);
        }
    }
    fn feature(&self, f: Feature) -> Result<(), String> {
        // Off only when the game side says so; "not ready yet" is for each call to say.
        match self.0.borrow().on_or_queue(f) {
            Ok(()) => Ok(()),
            Err(HostError::Unsupported(w) | HostError::Failed(w)) => Err(w),
        }
    }
    fn entity(&self, e: Entity) -> Option<EntityInfo> {
        self.0.borrow().entity(e)
    }
    fn teleport(&mut self, pos: [f64; 3]) -> bool {
        let mut s = self.0.borrow_mut();
        if s.local.is_none() {
            return false;
        }
        s.teleport = Some(pos);
        true
    }
    fn chat_line(&mut self, text: &str) {
        self.0.borrow_mut().chat.push(Some(text.to_string()));
    }
    fn clear_chat(&mut self) {
        self.0.borrow_mut().chat.push(None);
    }
    fn send_command(&mut self, line: &str) {
        // The way the F8 menu's lines go: a few a tick, and no more than fit.
        if let Ok(mut q) = crate::game::CHAT_OUT.lock() {
            if q.len() < 16 {
                q.push(line.to_string());
            }
        }
    }
    fn set_coords(&mut self, e: Entity, pos: [f64; 3]) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        if e == LOCAL_PED && s.frozen.contains(&e) {
            // SixM v0.6: held (an admin menu's noclip): moved at once by the game side, no long teleport.
            if s.local.is_none() {
                return Err(HostError::failed("the player isn't in the world"));
            }
            s.send(Op::SetCoords(e, pos));
            if let Some(i) = s.entities.get_mut(&e) {
                i.pos = pos;
            }
            return Ok(());
        }
        if e == LOCAL_PED {
            // Works before the game side runs too: the long teleport is the menu's.
            if s.local.is_none() {
                return Err(HostError::failed("the player isn't in the world"));
            }
            s.teleport = Some(pos);
            if let Some(i) = s.entities.get_mut(&e) {
                i.pos = pos;
            }
            return Ok(());
        }
        s.on(Feature::Entities)?;
        s.entity(e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        s.send(Op::SetCoords(e, pos));
        Ok(())
    }
    fn set_heading(&mut self, e: Entity, degrees: f64) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Entities)?;
        s.entity(e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        s.send(Op::SetHeading(e, degrees));
        Ok(())
    }
    fn freeze(&mut self, e: Entity, on: bool) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Freeze)?;
        s.entity(e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        s.send(Op::Freeze(e, on));
        if on {
            s.frozen.insert(e);
        } else {
            s.frozen.remove(&e);
        }
        Ok(())
    }
    fn travelling(&self) -> bool {
        let s = self.0.borrow();
        if s.teleport.is_some() || s.pending.iter().chain(&s.out).any(|(_, o)| matches!(o, Op::SetCoords(LOCAL_PED, _))) {
            return true;
        }
        crate::game::SCRIPT_TELEPORT.lock().is_ok_and(|t| t.is_some() || crate::game::SCRIPT_TRAVELLING.load(Relaxed))
    }
    fn set_velocity(&mut self, e: Entity, vel: [f64; 3]) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Velocity)?;
        if e != LOCAL_PED {
            return Err(HostError::unsupported("only the local player's ped can be given a velocity"));
        }
        s.send(Op::Velocity(vel));
        Ok(())
    }
    fn set_player_model(&mut self, model: Option<u64>) -> HostResult<()> {
        // The game side does it with or without scripts running, as the F8 menu's.
        let full = match model {
            Some(m) => {
                let s = self.0.borrow();
                s.on(Feature::PlayerModel)?;
                let info = s.model(m)?.filter(|i| i.kind == EntityKind::Ped);
                Some(info.ok_or_else(|| HostError::failed(format!("{m:#x} is not a ped model")))?.hash)
            }
            None => None,
        };
        let mut ask = crate::game::SCRIPT_MODEL.lock().map_err(|_| HostError::failed("the game side stopped"))?;
        *ask = Some(full);
        Ok(())
    }
    fn changing_model(&self) -> bool {
        crate::game::SCRIPT_MODEL.lock().is_ok_and(|m| m.is_some() || crate::game::SCRIPT_MODEL_BUSY.load(Relaxed))
    }
    fn body_id(&self) -> u64 {
        self.0.borrow().snap.body_id
    }
    fn outfit(&self, ped: Entity) -> HostResult<Option<Vec<Item>>> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Clothes)?;
        s.ped(ped)?;
        if let Some(id) = remote_player(ped) {
            let all = crate::game::REMOTE_OUTFITS.lock().map_err(|_| HostError::failed("the game side stopped"))?;
            return Ok(all.get(&id).map(|o| revived_net::proto::outfit::items(o).to_vec()).filter(|o| !o.is_empty()));
        }
        if ped != LOCAL_PED && s.outfits_watched.insert(ped) {
            s.send(Op::WatchOutfit(ped));
        }
        Ok(s.snap.outfits.get(&ped).cloned())
    }
    fn dress(&mut self, ped: Entity, items: &[Item]) -> HostResult<u64> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Clothes)?;
        s.ped(ped)?;
        s.send(Op::Dress(ped, items.to_vec()));
        Ok(s.seq)
    }
    fn dress_end(&mut self, ticket: u64) -> Option<Result<Vec<u32>, String>> {
        self.0.borrow().snap.dress_ends.get(&ticket).cloned()
    }
    fn leave_vehicle(&mut self, ped: Entity, flags: u32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::LeaveVehicle)?;
        if ped != LOCAL_PED {
            return Err(HostError::unsupported("only the local player's ped can be told to leave a vehicle"));
        }
        s.send(Op::LeaveVehicle(flags));
        Ok(())
    }
    fn set_player_control(&mut self, _on: bool, _flags: u32) -> HostResult<()> {
        self.0.borrow().on(Feature::PlayerControl)?;
        Err(HostError::unsupported("SET_PLAYER_CONTROL isn't named for GTA VI yet"))
    }
    fn frozen(&self, e: Entity) -> bool {
        self.0.borrow().frozen.contains(&e)
    }
    #[cfg(windows)]
    fn cursor_position(&self) -> Option<(i32, i32)> {
        crate::sixm::capture::cursor()
    }
    fn capture_screen(&mut self) -> HostResult<sixm_lua_client::Frame> {
        self.0.borrow().on_or_queue(Feature::Screenshot)?;
        #[cfg(windows)]
        return crate::sixm::capture::screen().map_err(HostError::failed);
        #[cfg(not(windows))]
        Err(HostError::unsupported("screen capture is only built for Windows"))
    }
    fn spectate(&mut self, _target: Option<u8>) -> HostResult<()> {
        self.0.borrow().on(Feature::Spectate)?;
        Err(HostError::unsupported("GTA VI's spectator camera isn't mapped for build 1.0.2.1 yet"))
    }
    fn set_health(&mut self, e: Entity, health: i32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Health)?;
        s.entity(e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        s.send(Op::SetHealth(e, health));
        Ok(())
    }
    fn set_armour(&mut self, ped: Entity, armour: i32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Armour)?;
        s.ped(ped)?;
        s.send(Op::SetArmour(ped, armour));
        Ok(())
    }
    fn give_weapon(&mut self, ped: Entity, weapon: u32, ammo: i32, equip: bool) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Weapons)?;
        s.ped(ped)?;
        if !s.snap.weapon_types.is_empty() && !s.snap.weapon_types.contains(&weapon) {
            return Err(HostError::failed(format!("the game has no weapon {weapon:#010x}")));
        }
        s.send(Op::GiveWeapon { ped, weapon, ammo, equip });
        Ok(())
    }
    fn remove_weapon(&mut self, ped: Entity, weapon: u32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Weapons)?;
        s.ped(ped)?;
        s.send(Op::RemoveWeapon(ped, weapon));
        Ok(())
    }
    fn remove_all_weapons(&mut self, ped: Entity) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Weapons)?;
        s.ped(ped)?;
        s.send(Op::RemoveAllWeapons(ped));
        Ok(())
    }
    fn has_weapon(&self, ped: Entity, weapon: u32) -> HostResult<bool> {
        let s = self.0.borrow();
        s.on(Feature::Weapons)?;
        s.ped(ped)?;
        Ok(s.weapons.get(&ped).is_some_and(|w| w.contains(&weapon)))
    }
    fn select_weapon(&mut self, ped: Entity, weapon: u32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Weapons)?;
        s.ped(ped)?;
        if weapon != 0 && !s.weapons.get(&ped).is_some_and(|w| w.contains(&weapon)) {
            return Err(HostError::failed(format!("the ped has no weapon {weapon:#010x}")));
        }
        s.send(Op::SelectWeapon(ped, weapon));
        Ok(())
    }
    fn model(&self, hash: u64) -> HostResult<Option<ModelInfo>> {
        self.0.borrow().model(hash)
    }
    fn model_by_name(&self, name: &str) -> HostResult<Option<u64>> {
        let s = self.0.borrow();
        s.on(Feature::Models)?;
        let index = s.snap.models.as_ref().ok_or_else(|| HostError::failed("the game's model list isn't read yet"))?;
        Ok(index.names.get(&name.trim().to_lowercase()).copied())
    }
    fn request_model(&mut self, hash: u64) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        let info = s.model(hash)?.ok_or_else(|| HostError::failed(format!("the game has no model {hash:#x}")))?;
        s.send(Op::RequestModel(info.hash));
        Ok(())
    }
    fn release_model(&mut self, hash: u64) {
        let mut s = self.0.borrow_mut();
        if s.on(Feature::Models).is_ok() {
            s.send(Op::ReleaseModel(hash));
        }
    }
    fn create_vehicle(&mut self, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity> {
        self.0.borrow_mut().create(EntityKind::Vehicle, model, pos, heading)
    }
    fn create_ped(&mut self, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity> {
        self.0.borrow_mut().create(EntityKind::Ped, model, pos, heading)
    }
    fn delete_entity(&mut self, e: Entity) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Spawning)?;
        if s.made.remove(&e).is_none() {
            return Err(HostError::failed(format!("entity {e} wasn't made by a script")));
        }
        s.send(Op::Delete(e));
        Ok(())
    }
    fn request_anim_dict(&mut self, dict: &str) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Animations)?;
        if !s.snap.anim_dicts.contains(dict) {
            s.send(Op::RequestAnimDict(dict.to_string()));
        }
        Ok(())
    }
    fn anim_dict_loaded(&self, dict: &str) -> HostResult<bool> {
        let s = self.0.borrow();
        s.on(Feature::Animations)?;
        Ok(s.snap.anim_dicts.contains(dict))
    }
    fn remove_anim_dict(&mut self, dict: &str) {
        let mut s = self.0.borrow_mut();
        if s.on(Feature::Animations).is_ok() {
            s.send(Op::RemoveAnimDict(dict.to_string()));
        }
    }
    fn play_anim(&mut self, ped: Entity, anim: &AnimPlay) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Animations)?;
        s.ped(ped)?;
        s.send(Op::PlayAnim(ped, anim.clone()));
        Ok(())
    }
    fn stop_anim(&mut self, ped: Entity, dict: &str, name: &str, blend_out: f32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Animations)?;
        s.ped(ped)?;
        s.send(Op::StopAnim { ped, dict: dict.to_string(), name: name.to_string(), blend_out });
        Ok(())
    }
    fn clear_tasks(&mut self, ped: Entity, how: u8) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Animations)?;
        s.ped(ped)?;
        s.send(Op::ClearTasks(ped, how));
        Ok(())
    }
    fn start_scenario(&mut self, ped: Entity, sc: &ScenarioPlay) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::ScenarioTasks)?;
        s.ped(ped)?;
        s.send(Op::Scenario(ped, sc.clone()));
        Ok(())
    }
    fn attach(&mut self, e: Entity, a: &AttachTo) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Attachments)?;
        let known = |h: Entity| remote_player(h).is_some() || s.entity(h).is_some();
        if !known(e) || !known(a.to) {
            return Err(HostError::failed(format!("no entity {} or {}", e, a.to)));
        }
        s.send(Op::Attach(e, *a));
        Ok(())
    }
    fn detach(&mut self, e: Entity, flags: u8) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Attachments)?;
        s.send(Op::Detach(e, flags));
        Ok(())
    }
    fn create_object(&mut self, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Objects)?;
        s.create(EntityKind::Object, model, pos, heading)
    }
    fn enter_vehicle(&mut self, ped: Entity, vehicle: Entity, seat: i32, warp: bool) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::EnterVehicle)?;
        if !(ped == LOCAL_PED || s.made.get(&ped) == Some(&EntityKind::Ped)) {
            return Err(HostError::failed(format!("{ped} is not the player's ped or a ped a script made")));
        }
        if s.made.get(&vehicle) != Some(&EntityKind::Vehicle) {
            return Err(HostError::failed(format!("{vehicle} is not a vehicle a script made")));
        }
        s.send(Op::EnterVehicle { ped, vehicle, seat, warp });
        Ok(())
    }
    fn vehicle_class_state(&self, veh: Entity) -> HostResult<(u8, revived_proto::VehicleExt)> {
        let s = self.0.borrow();
        s.on(Feature::Entities)?;
        s.snap.vehicles.get(&veh).copied().ok_or_else(|| HostError::failed(format!("{veh} is not a vehicle a script made or this player was in")))
    }
    fn control_vehicle(&mut self, veh: Entity, c: sixm_lua_client::VehicleControl) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(c.feature())?;
        if s.made.get(&veh) != Some(&EntityKind::Vehicle) && !s.snap.vehicles.contains_key(&veh) {
            return Err(HostError::failed(format!("{veh} is not a vehicle a script made or this player was in")));
        }
        s.send(Op::Vehicle(veh, c));
        Ok(())
    }
    // SixM v0.2 (protocol 38): damage, parts, plates, dents and fuel.
    fn car(&self, veh: Entity) -> HostResult<Option<Sheet>> {
        let s = self.0.borrow();
        s.on(Feature::VehicleCondition)?;
        if s.made.get(&veh) != Some(&EntityKind::Vehicle) && !s.snap.vehicles.contains_key(&veh) {
            return Err(HostError::failed(format!("{veh} is not a vehicle a script made or this player was in")));
        }
        Ok(s.cars.get(&veh).cloned())
    }
    fn edit_car(&mut self, veh: Entity, edit: &Edit) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(sixm_lua_client::edit_feature(edit))?;
        if s.made.get(&veh) != Some(&EntityKind::Vehicle) && !s.snap.vehicles.contains_key(&veh) {
            return Err(HostError::failed(format!("{veh} is not a vehicle a script made or this player was in")));
        }
        s.send(Op::Car(veh, edit.clone()));
        Ok(())
    }
    fn part_slots(&mut self, veh: Entity) -> HostResult<Option<Vec<PartSlot>>> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::VehicleParts)?;
        let model = s.entities.get(&veh).filter(|i| i.kind == EntityKind::Vehicle).map(|i| i.model).ok_or_else(|| HostError::failed(format!("{veh} is not a vehicle")))?;
        if let Some(slots) = s.snap.part_slots.get(&model) {
            return Ok(Some(slots.clone()));
        }
        let now = std::time::Instant::now();
        if s.slots_asked.get(&model).is_none_or(|t| now.duration_since(*t) >= std::time::Duration::from_secs(1)) {
            s.slots_asked.insert(model, now);
            s.send(Op::PartSlots(veh));
        }
        Ok(None)
    }
    fn own_car(&self) -> Option<(u64, u32, Sheet)> {
        bridge::OWN_CAR.lock().ok()?.clone()
    }
    fn player_car(&mut self, id: u8, car: Option<&revived_net::netview::PlayerCar>) {
        if let Ok(mut all) = bridge::PLAYER_CARS.lock() {
            match car {
                Some(c) => all.insert(id, c.clone()),
                None => all.remove(&id),
            };
        }
    }
    // SixM v0.2: network entities (`docs/sixm/entity-sync.md`). What moves every frame goes through statics of which
    // only the newest counts, not through OPS.
    fn networked(&mut self, all: &BTreeMap<revived_net::proto::NetId, Entity>) {
        let mut s = self.0.borrow_mut();
        for (net, e) in all {
            if s.nets.get(net) != Some(e) {
                s.send(Op::Networked(*e));
            }
        }
        s.nets.clone_from(all);
    }
    fn net_entity(&self, net: revived_net::proto::NetId) -> Option<Entity> {
        let s = self.0.borrow();
        s.nets.get(&net).copied().filter(|e| s.entities.contains_key(e))
    }
    fn motion(&self, e: Entity) -> Option<Motion> {
        self.0.borrow().motions.get(&e).copied()
    }
    fn place(&mut self, e: Entity, m: &Motion) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Entities)?;
        if !s.made.contains_key(&e) {
            return Err(HostError::failed(format!("entity {e} wasn't made by a script or the server")));
        }
        if !m.pos.iter().all(|c| c.is_finite()) || !m.rot.iter().chain(&m.vel).all(|c| c.is_finite()) {
            return Err(HostError::failed("the place isn't a number"));
        }
        s.send(Op::Place(e, *m));
        Ok(())
    }
    fn follow(&mut self, all: &[(Entity, Motion)]) {
        if let Ok(mut f) = bridge::FOLLOW.lock() {
            *f = (!all.is_empty()).then(|| (std::time::Instant::now(), all.to_vec()));
        }
    }
    fn net_drivers(&mut self, all: &[(u8, Entity)]) {
        if let Ok(mut d) = bridge::NET_DRIVERS.lock() {
            if !(d.is_empty() && all.is_empty()) {
                *d = all.iter().copied().collect();
            }
        }
    }
    fn eject(&mut self, ped: Entity, vehicle: Entity) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::EnterVehicle)?;
        s.send(Op::GetOut(ped, vehicle));
        Ok(())
    }
    fn set_vehicle_state(&mut self, veh: Entity, class: u8, ext: &revived_proto::VehicleExt) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Entities)?;
        if s.made.get(&veh) != Some(&EntityKind::Vehicle) {
            return Err(HostError::failed(format!("{veh} is not a vehicle a script or the server made")));
        }
        s.send(Op::VehicleState(veh, class, *ext));
        Ok(())
    }
    fn show_back_weapons(&mut self, on: bool) {
        crate::game::BACK_HIDDEN.store(!on, std::sync::atomic::Ordering::Relaxed);
    }
    fn show_name_tags(&mut self, on: bool) {
        crate::game::TAGS_HIDDEN.store(!on, std::sync::atomic::Ordering::Relaxed);
    }
    // SixM v0.2 (protocol 17): the game side applies these once a second with the server's rules (wanted_rules_tick).
    fn wanted_level(&self) -> HostResult<u8> {
        self.0.borrow().on(Feature::Wanted)?;
        Ok(crate::game::WANTED_LOCAL.load(std::sync::atomic::Ordering::Relaxed) as u8)
    }
    fn set_wanted_level(&mut self, level: u8) -> HostResult<()> {
        self.0.borrow().on(Feature::Wanted)?;
        if let Ok(mut w) = crate::game::WANTED_SCRIPT_SET.lock() {
            *w = Some(level);
        }
        Ok(())
    }
    fn set_wanted_limits(&mut self, max: u8, dispatch_off: u32) -> HostResult<()> {
        self.0.borrow().on(Feature::Wanted)?;
        crate::game::WANTED_SCRIPT_LIMITS.store(crate::game::pack_wanted(max, dispatch_off), std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
    fn clock(&self) -> HostResult<[u8; 3]> {
        let s = self.0.borrow();
        s.on(Feature::Clock)?;
        s.clock.ok_or_else(|| HostError::failed("the clock isn't read yet"))
    }
    fn set_clock(&mut self, hms: [u8; 3]) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Clock)?;
        s.send(Op::SetClock(hms));
        Ok(())
    }
    fn release_clock(&mut self) {
        self.0.borrow_mut().send(Op::ReleaseClock);
    }
    fn weather(&self) -> HostResult<Weather> {
        let s = self.0.borrow();
        s.on(Feature::Weather)?;
        s.weather.ok_or_else(|| HostError::failed("the weather isn't read yet"))
    }
    fn set_weather(&mut self, hash: u32, seconds: f32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Weather)?;
        if !s.snap.weather_types.is_empty() && !s.snap.weather_types.contains(&hash) {
            return Err(HostError::failed(format!("the game has no weather type {hash:#010x}")));
        }
        s.send(Op::SetWeather(hash, seconds));
        Ok(())
    }
    fn release_weather(&mut self) {
        self.0.borrow_mut().send(Op::ReleaseWeather);
    }
    fn notify(&mut self, text: &str) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Text)?;
        s.send(Op::Notify(text.chars().filter(|c| !c.is_control() || *c == '\n').take(200).collect()));
        Ok(())
    }
    fn help_text(&mut self, text: &str, ms: i32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::Text)?;
        s.send(Op::Help(text.chars().filter(|c| !c.is_control() || *c == '\n').take(400).collect(), ms));
        Ok(())
    }
    fn subtitle(&mut self, text: &str, ms: i32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Text)?;
        s.send(Op::Subtitle(text.chars().filter(|c| !c.is_control()).take(400).collect(), ms));
        Ok(())
    }
    fn set_blip(&mut self, id: Blip, info: &BlipInfo) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Blips)?;
        match info.at {
            BlipAt::Radius(..) => s.on_or_queue(Feature::RadiusBlips)?,
            BlipAt::Entity(e) if s.entity(e).is_none() => return Err(HostError::failed(format!("no entity {e}"))),
            _ => {}
        }
        if info.route {
            s.on_or_queue(Feature::BlipRoutes)?;
        }
        s.send(Op::SetBlip(id, info.clone()));
        Ok(())
    }
    fn remove_blip(&mut self, id: Blip) {
        self.0.borrow_mut().send(Op::RemoveBlip(id));
    }
    // SixM v0.2 (protocol 18): explosions and fire clears through the game's natives, script fires and
    // particle effects through VIper's checked routines (`game::map_fx`, which keeps them going until told to stop).
    fn add_explosion(&mut self, e: &Explosion) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Explosions)?;
        if !e.pos.iter().all(|c| c.is_finite()) {
            return Err(HostError::failed("the explosion's place isn't a number"));
        }
        s.send(Op::Explosion(e.clone()));
        Ok(())
    }
    fn stop_fire_in_range(&mut self, pos: [f64; 3], radius: f32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::FireClear)?;
        s.send(Op::StopFireInRange(pos, radius));
        Ok(())
    }
    fn start_fire(&mut self, pos: [f64; 3], _children: u8, _gas: bool) -> HostResult<u32> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Fire)?;
        if !pos.iter().all(|c| c.is_finite()) {
            return Err(HostError::failed("the fire's place isn't a number"));
        }
        let id = s.next_fx();
        s.send(Op::Fire(id, pos));
        Ok(id)
    }
    fn remove_fire(&mut self, fire: u32) {
        self.0.borrow_mut().send(Op::FireOut(fire));
    }
    fn request_ptfx_asset(&mut self, asset: u32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Particles)?;
        s.send(Op::PtfxAsset(asset, true)); // also when loaded: its release may still be on its way
        Ok(())
    }
    fn ptfx_asset_loaded(&self, asset: u32) -> HostResult<bool> {
        let s = self.0.borrow();
        s.on_or_queue(Feature::Particles)?;
        Ok(s.snap.ptfx_assets.contains(&asset))
    }
    fn release_ptfx_asset(&mut self, asset: u32) {
        self.0.borrow_mut().send(Op::PtfxAsset(asset, false));
    }
    fn start_ptfx(&mut self, fx: &Ptfx) -> HostResult<u32> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Particles)?;
        if !(fx.pos.iter().all(|c| c.is_finite()) && fx.rot.iter().all(|c| c.is_finite()) && fx.scale.is_finite()) {
            return Err(HostError::failed("the effect's place, rotation or scale isn't a number"));
        }
        if let FxAt::Entity(e) = fx.at {
            s.entity(e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        }
        let id = if fx.looped { s.next_fx() } else { 0 };
        s.send(Op::Ptfx(id, fx.clone()));
        Ok(id)
    }
    fn stop_ptfx(&mut self, fx: u32) {
        self.0.borrow_mut().send(Op::PtfxStop(fx));
    }
    // SixM v0.2: client scripts' own IPLs, entity sets and doors. The server's reach the game thread on their own
    // (`map_rules::MAP`), with or without client scripts. What scripts read is what the game side saw a frame ago;
    // the first question about an IPL or entity set answers false and starts the watching.
    fn ipl_active(&self, name: &str) -> HostResult<bool> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Ipls)?;
        let name = name.to_ascii_lowercase();
        if HostState::watch(&mut s.ipls, name.clone()) {
            s.send(Op::WatchIpl(name.clone()));
        }
        Ok(s.snap.ipls.get(&name).copied().unwrap_or(false))
    }
    fn set_ipl(&mut self, name: &str, active: bool) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Ipls)?;
        s.send(Op::Ipl(name.to_ascii_lowercase(), active));
        Ok(())
    }
    fn interior_at(&self, pos: [f64; 3]) -> HostResult<i64> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Interiors)?;
        // Where the player stands (scripts ask every frame): the interior the player is in.
        if let (Some(me), Some(i)) = (s.local, s.snap.player_interior) {
            if map_rules::distance(me.pos, pos) <= 1.0 {
                return Ok(i);
            }
        }
        let key = pos.map(|c| c.round() as i64); // to the metre, so that a small move isn't a new place
        let known = s.interiors.iter().find(|(k, _)| *k == key).map(|(_, h)| *h);
        let handle = known.unwrap_or_else(|| {
            let h = s.last_interior.max(bridge::FIRST_INTERIOR) + 1;
            s.last_interior = h;
            HostState::watch(&mut s.interiors, (key, h));
            s.send(Op::WatchInterior(h, pos));
            h
        });
        Ok(s.snap.interiors.get(&handle).copied().unwrap_or(handle))
    }
    fn entity_set_active(&self, interior: i64, name: &str) -> HostResult<bool> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Interiors)?;
        if interior == 0 {
            return Ok(false);
        }
        let key = (interior, name.to_ascii_lowercase());
        if HostState::watch(&mut s.sets, key.clone()) {
            s.send(Op::WatchEntitySet(key.0, key.1.clone()));
        }
        Ok(s.snap.entity_sets.get(&key).copied().unwrap_or(false))
    }
    fn set_entity_set(&mut self, interior: i64, name: &str, active: bool) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Interiors)?;
        if interior == 0 {
            return Err(HostError::failed("no interior there"));
        }
        s.send(Op::EntitySet(interior, name.to_ascii_lowercase(), active));
        Ok(())
    }
    // The game has no named REFRESH_INTERIOR; its entity set commands switch the props themselves.
    fn refresh_interior(&mut self, _interior: i64) -> HostResult<()> {
        self.0.borrow().on_or_queue(Feature::Interiors)
    }
    fn add_door(&mut self, hash: u32, model: u32, pos: [f64; 3]) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Doors)?;
        if s.doors.len() >= MAX_SCRIPT_DOORS && !s.doors.contains_key(&hash) {
            return Err(HostError::failed(format!("scripts already have {MAX_SCRIPT_DOORS} doors in this game")));
        }
        let was = s.door(hash).unwrap_or((0, 0.0));
        s.doors.entry(hash).or_insert(was);
        s.send(Op::AddDoor(hash, model, pos));
        Ok(())
    }
    fn remove_door(&mut self, hash: u32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Doors)?;
        s.doors.remove(&hash).ok_or_else(|| HostError::failed(format!("no script put door {hash:#010x} in the door system")))?;
        s.send(Op::RemoveDoor(hash));
        Ok(())
    }
    fn door(&self, hash: u32) -> HostResult<Option<(u8, f32)>> {
        let s = self.0.borrow();
        s.on_or_queue(Feature::Doors)?;
        Ok(s.door(hash))
    }
    fn set_door_state(&mut self, hash: u32, state: u8) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Doors)?;
        let d = s.doors.get_mut(&hash).ok_or_else(|| HostError::failed(format!("no script put door {hash:#010x} in the door system")))?;
        d.0 = state;
        s.send(Op::DoorState(hash, state));
        Ok(())
    }
    fn set_door_ratio(&mut self, hash: u32, ratio: f32) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on_or_queue(Feature::Doors)?;
        let d = s.doors.get_mut(&hash).ok_or_else(|| HostError::failed(format!("no script put door {hash:#010x} in the door system")))?;
        if !ratio.is_finite() {
            return Err(HostError::failed("the ratio isn't a number"));
        }
        d.1 = ratio;
        s.send(Op::DoorRatio(hash, ratio));
        Ok(())
    }
    fn draw(&mut self, items: &[Draw]) {
        if !self.0.borrow().overlay {
            return;
        }
        if let Ok(mut d) = bridge::DRAWS.lock() {
            if !(d.is_empty() && items.is_empty()) {
                *d = items.to_vec();
            }
        }
    }
    fn block_controls(&mut self, blocked: &sixm_lua_client::BlockedControls) {
        let on = self.0.borrow().on(Feature::Controls).is_ok() && *blocked != Default::default();
        if let Ok(mut b) = bridge::BLOCKED.lock() {
            *b = on.then(|| (blocked.clone(), std::time::Instant::now()));
        }
    }
    fn camera_pos(&self) -> Option<[f64; 3]> {
        self.0.borrow().camera.map(|c| c.pos)
    }
    fn watch(&mut self, peds: &std::collections::BTreeSet<Entity>) {
        if let Ok(mut s) = bridge::SIGHT.lock() {
            s.clone_from(peds);
        }
    }
    fn behind_wall(&self, ped: Entity) -> bool {
        self.0.borrow().snap.hidden.contains(&ped)
    }
    fn world_to_screen(&self, pos: [f64; 3]) -> Option<[f32; 2]> {
        let s = self.0.borrow();
        let p = s.camera?.project(pos)?;
        p.iter().all(|v| (0.0..=1.0).contains(v)).then_some(p)
    }
    fn key_down(&self, key: &Key) -> HostResult<bool> {
        let s = self.0.borrow();
        let pad = if key.mapper == Mapper::PadDigitalButton {
            let bits = s.pad.get().unwrap_or_else(super::input::pad_bits);
            s.pad.set(Some(bits));
            bits
        } else {
            0
        };
        super::input::key_down(key, pad).map_err(HostError::Unsupported)
    }
    // SixM v0.5: the text box is a window of ours (`overlay::text_box`), not the game's.
    fn open_text_box(&mut self, spec: &TextBoxSpec) -> HostResult<()> {
        let mut s = self.0.borrow_mut();
        s.on(Feature::TextInput)?;
        s.text_box = Some(crate::overlay::text_box::Open::new(spec).map_err(HostError::Failed)?);
        Ok(())
    }
    fn poll_text_box(&mut self) -> Option<TextBoxEnd> {
        self.0.borrow().text_box.as_ref()?.ended()
    }
    fn close_text_box(&mut self, to_page: bool) {
        if let Some(b) = self.0.borrow_mut().text_box.take() {
            b.close(to_page);
        }
    }
    fn pause_menu(&self) -> bool {
        bridge::PAUSE_MENU.load(Relaxed)
    }
    fn language(&self) -> i32 {
        self.0.borrow().snap.language.unwrap_or_else(system_language)
    }
    fn system_language(&self) -> i32 {
        system_language()
    }
    // SixM v0.2 (protocol 15): no GTA VI audio native (PLAY_SOUND_FROM_COORD, PLAY_SOUND_FRONTEND, STOP_SOUND...)
    // is named for this build yet (tools/shvi/shvi_native_names.json has none), so sounds don't play in this game.
    // Networked sounds still reach the server and other players; the scripts' logs say why once per native.
    fn play_sound(&mut self, _id: SoundHandle, _sound: &SoundSpec) -> HostResult<()> {
        Err(HostError::unsupported(NO_AUDIO))
    }
    fn sound_finished(&self, _id: SoundHandle) -> HostResult<bool> {
        Err(HostError::unsupported(NO_AUDIO))
    }
    fn set_sound_variable(&mut self, _id: SoundHandle, _name: &str, _value: f32) -> HostResult<()> {
        Err(HostError::unsupported(NO_AUDIO))
    }
    // SixM v0.2: population control goes straight to the game side (`game::population`), not through OPS.
    fn set_density(&mut self, d: Density) -> HostResult<()> {
        self.0.borrow().on_or_queue(Feature::Population)?;
        bridge::population(|p| p.density = d);
        Ok(())
    }
    fn clear_area(&mut self, c: ClearArea) -> HostResult<()> {
        self.0.borrow().on_or_queue(Feature::Population)?;
        bridge::population(|p| {
            if p.clears.len() < bridge::MAX_POPULATION_QUEUE {
                p.clears.push(c);
            }
        });
        Ok(())
    }
    fn set_scenarios_off(&mut self, types: &std::collections::BTreeSet<u32>) -> HostResult<()> {
        self.0.borrow().on_or_queue(Feature::Scenarios)?;
        bridge::population(|p| p.scenarios_off = types.clone());
        Ok(())
    }
    fn remove_ambient(&mut self, kind: u8, key: u16) -> HostResult<()> {
        // From the server, with or without client scripts: the game side checks it hosts and finds the entity.
        bridge::population(|p| {
            if p.removals.len() < bridge::MAX_POPULATION_QUEUE {
                p.removals.push((kind, key));
            }
        });
        Ok(())
    }
}

/// SixM v0.5: Windows' display language by GTA's numbers (0 outside Windows).
pub fn system_language() -> i32 {
    static LANGUAGE: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *LANGUAGE.get_or_init(|| {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
            let mut name = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
            // SAFETY: a plain call, and one that writes at most the buffer's length. It returns the length with the NUL.
            let n = unsafe { LCIDToLocaleName(u32::from(GetUserDefaultUILanguage()), name.as_mut_ptr(), name.len() as i32, 0) };
            sixm_lua_client::language_number(&String::from_utf16_lossy(&name[..(n.max(1) - 1) as usize]))
        }
        #[cfg(not(windows))]
        0
    })
}

/// SixM v0.2 (protocol 15): why sounds don't play in this game build.
const NO_AUDIO: &str = "GTA VI's audio natives aren't mapped for this build yet";

/// SixM v0.4 (protocol 21): how many parts of latent events the connection has room for, as the net thread last
/// saw it. The scripts take it all, so it is used once.
pub static LATENT_ROOM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The client script runtime as the session holds it.
pub struct Scripts {
    rt: ClientScripts,
    host: TickHost,
    /// The key mapping list as last published for the F8 menu.
    published: Vec<KeyMapping>,
    /// SixM v0.4: the asset set last given to scripts (`crate::sixm::assets::ACTIVE`), and to which resources.
    assets_seen: u64,
    assets_for: Vec<String>,
    /// SixM v0.5: the browser UI: the newest set and pages seen, the browser thread once started, and its log.
    ui_seen: u64,
    set: Option<Arc<sixm_assets::ActiveSet>>,
    ui: Option<Arc<sixm_assets::UiIndex>>,
    nui: Option<crate::sixm::nui::Link>,
    nui_tried: bool,
    /// A page is waiting for the browser, which waits for the game (`start_browser`), and what to tell it then.
    nui_wanted: bool,
    nui_held: Vec<sixm_lua_client::sixm_nui::Command>,
    nui_log: Arc<Mutex<Vec<String>>>,
    /// SixM v0.2 (protocol 18): the server sent health, an explosion, fire, effect, pickup or network entity this session: the game side
    /// runs even without client resources, so the game shows it.
    fx_seen: bool,
    /// SixM v0.6: what the upload threads said.
    upload_log: Arc<Mutex<Vec<String>>>,
    crash_reports: Option<sixm_crash::Reports>,
}

// SAFETY: `ClientScripts` and `TickHost` hold `Rc`s and Lua states, which are not `Send` because they must never be
// used from two threads at once, and their `Rc`s must never be cloned on one thread while another holds a clone.
// Every `Rc` and Lua handle stays inside this struct (nothing is handed out), and `Scripts` lives in the `Session`
// inside the `Ticker`'s `Mutex` (core/tick.rs), which both the game thread (frame mode) and `revived-main` lock
// before touching it. So only one thread uses it at a time, and the mutex orders each use after the last one.
// Lua itself keeps no thread-local state, so a state may move between threads between calls.
unsafe impl Send for Scripts {}

/// The key the server proved before the session (core/entry.rs sets it, on the net thread).
pub static SERVER_KEY: Mutex<Option<[u8; 32]>> = Mutex::new(None);

impl Scripts {
    /// `cache` keeps downloaded files between sessions and games.
    pub fn new(cache: Option<PathBuf>) -> Self {
        let host = TickHost::default();
        host.0.borrow_mut().overlay = true;
        // SixM v0.3: voice natives share the voice engine's controls (sixm/voice.rs).
        Self {
            rt: ClientScripts::new(Limits::default(), Box::new(host.clone()), cache).with_voice(crate::sixm::voice::control().clone()),
            host,
            published: Vec::new(),
            assets_seen: 0,
            assets_for: Vec::new(),
            ui_seen: 0,
            set: None,
            ui: None,
            nui: None,
            nui_tried: false,
            nui_wanted: false,
            nui_held: Vec::new(),
            fx_seen: false,
            nui_log: Arc::default(),
            upload_log: Arc::default(),
            crash_reports: None,
        }
    }

    /// SixM v0.6: crash reports kept in `reports`, offered to servers on join as `consent` says.
    pub fn with_crash_reports(mut self, reports: sixm_crash::Reports, consent: sixm_lua_client::captures::CrashConsent) -> Self {
        self.rt = self.rt.with_crash_reports(reports.clone(), consent);
        self.crash_reports = Some(reports);
        self
    }

    /// SixM v0.6: screenshots and crash reports for the server, each on a thread of its own.
    fn send_uploads(&mut self) {
        for u in self.rt.take_uploads() {
            let log = self.upload_log.clone();
            crate::sixm::uploads::send(u, self.crash_reports.clone(), move |l| {
                if let Ok(mut q) = log.lock() {
                    q.push(l);
                }
            });
        }
    }

    /// SixM v0.6: the moderator's warning to show (`overlay::warning`).
    pub fn warning(&self) -> Option<crate::overlay::warning::Panel> {
        self.rt.warning().map(|(w, held)| crate::overlay::warning::Panel { by: w.by.clone(), reason: w.reason.clone(), held })
    }

    /// SixM v0.6: whether the key that confirms it is held this frame.
    pub fn hold_warning(&mut self, down: bool, now_us: u64) {
        self.rt.hold_warning(down, now_us);
    }

    /// Whether SixM's overlay window runs (it draws scripts' markers and text).
    pub fn with_overlay(self, on: bool) -> Self {
        self.host.0.borrow_mut().overlay = on;
        self
    }

    /// Where the player's key bindings for script key mappings are kept.
    pub fn with_key_bindings(mut self, path: PathBuf) -> Self {
        self.rt = self.rt.with_key_bindings(path);
        self
    }

    /// Where servers' resources keep their key-value stores.
    pub fn with_kvp(mut self, dir: PathBuf) -> Self {
        self.rt = self.rt.with_kvp(dir);
        self
    }

    /// One link event the net thread passed on.
    pub fn on_link_event(&mut self, ev: &LinkEvent) {
        self.rt.files_coming(crate::sixm::assets::COMING.load(Relaxed));
        match ev {
            LinkEvent::Joined { .. } => {
                self.rt.set_server(SERVER_KEY.lock().map_or(None, |k| *k));
                self.rt.set_server_address(crate::sixm::uploads::SERVER.lock().map_or(None, |a| *a));
            }
            LinkEvent::Event(Event::Health { .. } | Event::Explosion { .. } | Event::Fire { .. } | Event::FireClear { .. } | Event::Ptfx { .. } | Event::Pickup { .. } | Event::PlayerOrder { .. } | Event::Dress { .. } | Event::NetSpawn { .. }) => self.fx_seen = true,
            LinkEvent::Closed(_) => {
                self.fx_seen = false;
                // The next session must not take this one's last reading for the game as it is then.
                Arc::make_mut(&mut self.host.0.borrow_mut().snap).body = None;
                self.host.0.borrow_mut().frozen.clear(); // the game side lets go of everything too
                if let Ok(mut s) = bridge::SNAPSHOT.lock() {
                    *s = None;
                }
            }
            _ => {}
        }
        self.rt.on_link_event(ev);
    }

    /// SixM (protocol 39): the server's form for the joining player ([`sixm_lua_client::sixm_nui::card`]).
    pub fn show_card(&mut self, id: u32, json: &str, in_world: bool) {
        self.rt.with_nui(|n| n.show_card(id, json, in_world));
        // The game may have been without pages so far.
        if !crate::sixm::nui::enabled() || (self.nui_tried && self.nui.is_none()) {
            self.rt.nui_event(sixm_lua_client::sixm_nui::Event::Gone("SixM's pages are off".into()));
        }
    }

    pub fn hide_card(&mut self) {
        self.rt.with_nui(|n| n.hide_card());
    }

    pub fn end_card(&mut self) {
        self.rt.with_nui(|n| n.end_card());
    }

    #[cfg(test)]
    pub fn nui_views(&self) -> Vec<String> {
        self.rt.with_nui(|n| n.views()).into_iter().map(|(v, _)| v.resource).collect()
    }

    pub fn take_card_asks(&mut self) -> Vec<sixm_lua_client::sixm_nui::card::Ask> {
        self.rt.with_nui(|n| n.take_card_asks())
    }

    /// SixM v0.4: the player left this server for good: its pages and files are nothing to the next one.
    pub fn forget_server(&mut self) {
        (self.set, self.ui) = (None, None);
        (self.assets_seen, self.ui_seen) = (0, 0);
        self.assets_for.clear();
        self.rt.nui_snapshot(Default::default());
    }

    /// SixM v0.4: command lines the player bound to keys that went down since the last call.
    pub fn take_bound(&mut self) -> Vec<String> {
        self.rt.take_bound()
    }

    pub fn binds(&self) -> Vec<sixm_lua_client::Bind> {
        self.rt.binds()
    }

    pub fn bind(&mut self, b: sixm_lua_client::Bind) -> Result<(), String> {
        self.rt.bind(b)
    }

    pub fn unbind(&mut self, key: &Key) -> usize {
        self.rt.unbind(key)
    }

    /// Commands of this server's scripts on `key`, for the player who binds it too.
    pub fn mappings_of(&self, key: &Key) -> Vec<String> {
        self.rt.key_mappings().into_iter().filter(|m| m.key.as_ref() == Some(key)).map(|m| m.command).collect()
    }

    /// Commands client scripts registered.
    pub fn commands(&self) -> Vec<String> {
        self.rt.commands()
    }

    /// The `profiler` command, for the player's own console only.
    pub fn profiler(&mut self, args: &[String], dir: &std::path::Path) -> Result<Vec<String>, String> {
        self.rt.engine().profiler_command(args, dir)
    }

    /// Time and memory of the client scripts running, by resource.
    pub fn usage(&mut self) -> Vec<(String, sixm_lua_client::RuntimeUsage)> {
        let names = self.rt.resources();
        let engine = self.rt.engine();
        names.into_iter().filter_map(|n| engine.runtime_usage(&n).map(|u| (n, u))).collect()
    }

    /// SixM v0.2: what the states sent must say about our health and life (`None`: nothing yet).
    pub fn vitals(&self) -> Option<Vitals> {
        self.rt.vitals()
    }

    /// SixM v0.4 (protocol 31): the newest of the server's orders the states sent from now on were read after.
    pub fn orders_done(&self) -> u16 {
        self.rt.orders_done()
    }

    /// SixM v0.2: the server's health is written into the game, so a `Hit` must not take any off too.
    pub fn holds_health(&self) -> bool {
        self.rt.holds_health()
    }

    /// SixM v0.2: the vehicles other players sit in, before every [`Scripts::tick`].
    pub fn set_remote_vehicles(&mut self, all: Vec<RemoteVehicle>) {
        self.rt.set_remote_vehicles(all);
    }

    /// SixM v0.4: the other players as this game shows them, before every [`Scripts::tick`].
    pub fn set_remote_players(&mut self, all: impl IntoIterator<Item = (u8, PlayerState)>) {
        self.rt.set_remote_players(all);
    }

    /// SixM v0.2: where the network entities this player owns are, after every [`Scripts::tick`].
    pub fn take_entity_writes(&mut self) -> Vec<revived_net::proto::EntityWrite> {
        self.rt.take_entity_writes()
    }

    /// Runs due script threads with the local player as the game last read it. Returns events for the server.
    pub fn tick(&mut self, local: Option<PlayerState>, camera: Option<Camera>, now_us: u64) -> Vec<Event> {
        {
            let mut s = self.host.0.borrow_mut();
            s.local = local;
            s.camera = camera;
        }
        // The player's changes in F8 > Settings > Server key bindings.
        for (res, cmd, dev, to) in bridge::REBINDS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default() {
            if let Err(why) = self.rt.rebind(&res, &cmd, dev, to) {
                self.rt.engine().log(&res, false, format!("key bindings: {why}"));
            }
        }
        self.nui_before_tick();
        self.take_assets(); // after asking whether files are still coming: scripts held for them start in this tick
        self.rt.set_latent_room(LATENT_ROOM.swap(0, Relaxed));
        let out = self.rt.tick(now_us / 1000);
        self.nui_after_tick();
        self.send_uploads();
        let maps = self.rt.key_mappings();
        if maps != self.published {
            if let Ok(mut m) = bridge::KEY_MAPPINGS.lock() {
                m.clone_from(&maps);
            }
            self.published = maps;
        }
        let (teleport, chat, ops) = {
            let mut s = self.host.0.borrow_mut();
            let ops = std::mem::take(&mut s.out);
            s.pending.extend(ops.iter().cloned());
            (s.teleport.take(), std::mem::take(&mut s.chat), ops)
        };
        let active = !self.rt.resources().is_empty() || self.fx_seen;
        if !active {
            // The game side lets go of everything scripts asked for (`map_fx_script_stop`).
            let mut s = self.host.0.borrow_mut();
            s.ipls.clear();
            s.interiors.clear();
            s.sets.clear();
            s.doors.clear();
            s.outfits_watched.clear();
        }
        bridge::ACTIVE.store(active, Relaxed);
        if !ops.is_empty() {
            if let Ok(mut q) = bridge::OPS.lock() {
                q.extend(ops);
                if q.len() > MAX_QUEUED_OPS {
                    let extra = q.len() - MAX_QUEUED_OPS;
                    q.drain(..extra);
                }
            }
        }
        if let Some(p) = teleport {
            if let Ok(mut t) = crate::game::SCRIPT_TELEPORT.lock() {
                *t = Some(p);
            }
        }
        for line in chat {
            match line {
                Some(line) => crate::game::chat_line(0, None, line),
                None => {
                    crate::overlay::chat::clear();
                    if let Ok(mut q) = crate::game::CHAT_LINES.lock() {
                        q.clear();
                    }
                }
            }
        }
        out
    }

    /// SixM v0.4: lets `LoadResourceFile` read the newest downloaded files, once per new set.
    /// SixM v0.5: and gives the browser UI the newest files and pages.
    fn take_assets(&mut self) {
        let newest = match crate::sixm::assets::ACTIVE.try_lock() {
            Ok(a) => a.as_ref().filter(|(n, _)| *n != self.assets_seen).cloned(),
            Err(_) => None,
        };
        let ui = match crate::sixm::assets::UI.try_lock() {
            Ok(u) => u.as_ref().filter(|(n, _)| *n != self.ui_seen).cloned(),
            Err(_) => None,
        };
        let changed = newest.is_some() || ui.is_some();
        if let Some((n, set)) = newest {
            self.assets_seen = n;
            self.apply_assets(&set);
            self.set = Some(set);
        }
        if let Some((n, ui)) = ui {
            self.ui_seen = n;
            self.ui = Some(ui);
        }
        if changed {
            let ui = self.ui.as_deref().cloned().unwrap_or_default();
            let snap = match &self.set {
                Some(set) => sixm_lua_client::sixm_nui::Snapshot::from_set(set, ui),
                None => sixm_lua_client::sixm_nui::Snapshot { ui, ..Default::default() },
            };
            let wants_browser = !snap.ui.entries.is_empty();
            self.rt.nui_snapshot(snap);
            self.nui_wanted |= wants_browser;
        }
    }

    /// Starts the browser, once a session, when a page wants it and the game runs its frames. Any sooner and
    /// WebView2 takes address space that GTA VI reserves while it starts, and the game stops on a failed
    /// allocation (seen with VODKA 0.9.1).
    fn start_browser(&mut self) {
        let game_runs = crate::sixm::nui::game_runs() || self.host.0.borrow().local.is_some();
        if !self.nui_wanted || !game_runs || std::mem::replace(&mut self.nui_tried, true) {
            return;
        }
        let log = self.nui_log.clone();
        match crate::sixm::nui::start(move |l| {
            if let Ok(mut q) = log.lock() {
                if q.len() < 256 {
                    q.push(l);
                }
            }
        }) {
            Ok(link) => self.nui = Some(link),
            Err(why) => self.rt.nui_event(sixm_lua_client::sixm_nui::Event::Gone(why)),
        }
    }

    /// SixM v0.5: what the browser reported, the asset sync's state, before scripts run.
    fn nui_before_tick(&mut self) {
        self.rt.set_assets_ready(crate::sixm::assets::READY.load(Relaxed));
        self.rt.files_coming(crate::sixm::assets::COMING.load(Relaxed));
        if let Some(p) = crate::sixm::assets::PROGRESS.try_lock().ok().and_then(|mut p| p.take()) {
            self.rt.loading_progress(p);
        }
        if let Some(link) = &self.nui {
            for ev in link.events() {
                self.rt.nui_event(ev);
            }
        }
    }

    /// SixM v0.5: hands the browser what scripts asked for, and turns script key mappings off while a page
    /// has the keyboard.
    fn nui_after_tick(&mut self) {
        use sixm_lua_client::sixm_nui::Command;
        let mut cmds = self.rt.nui_commands();
        if self.nui.is_none() && !self.nui_tried {
            // A reconnect can deliver a new Open in the same tick as the old
            // Shutdown. Keep only work belonging to the latest session.
            if let Some(end) = cmds.iter().rposition(|c| matches!(c, Command::Shutdown)) {
                self.nui_wanted = false;
                self.nui_held.clear();
                cmds.drain(..=end);
            }
            self.nui_wanted |= cmds.iter().any(|c| matches!(c, Command::Open { .. }));
            if self.nui_wanted {
                // Bound the queue even if the host stays on its startup screen.
                const MAX_HELD: usize = 1024;
                if self.nui_held.len().saturating_add(cmds.len()) > MAX_HELD {
                    self.nui_held.clear();
                    self.nui_tried = true;
                    self.nui_wanted = false;
                    self.rt.nui_event(sixm_lua_client::sixm_nui::Event::Gone(
                        "too many UI commands before the game started".into(),
                    ));
                } else {
                    self.nui_held.extend(cmds);
                    self.start_browser();
                }
            }
            if self.nui_tried {
                let held = std::mem::take(&mut self.nui_held);
                if let Some(link) = &self.nui {
                    // The files may have gone by before a page wanted them.
                    link.send(vec![self.rt.with_nui(|n| n.snapshot_command())]);
                    link.send(held);
                }
            }
        } else if let Some(link) = &self.nui {
            link.send(cmds);
        }
        crate::sixm::nui::set_blocks_input(self.nui.is_some() && self.rt.nui_focus().blocks_game_input());
    }

    fn apply_assets(&mut self, set: &sixm_assets::ActiveSet) {
        let engine = self.rt.engine();
        for name in std::mem::take(&mut self.assets_for) {
            engine.set_file_source(&name, None);
        }
        for name in set.resources() {
            engine.set_file_source(&name, Some(sixm_lua_client::FileSource::Files(set.files_of(&name))));
            self.assets_for.push(name);
        }
    }

    /// A `/command` this player typed: true if a client script registered it (it ran here).
    pub fn run_command(&mut self, line: &str) -> bool {
        line.starts_with('/') && self.rt.run_command(line)
    }

    /// Script output, errors, starts and stops since the last call, for the log.
    pub fn take_log(&mut self) -> Vec<String> {
        let mut out: Vec<String> = self.rt.take_log().into_iter().map(|l| format!("scripts: {l}")).collect();
        if let Ok(mut q) = self.nui_log.lock() {
            out.extend(q.drain(..).map(|l| format!("scripts: {l}")));
        }
        if let Ok(mut q) = self.upload_log.lock() {
            out.append(&mut q);
        }
        out
    }

    /// SixM v0.5: the session ended: pages close and the game gets its input back.
    pub fn close_ui(&mut self) {
        self.rt.close_text_box();
        self.rt.with_nui(|n| n.shutdown());
        self.nui_after_tick();
    }

    pub fn resources(&self) -> Vec<String> {
        self.rt.resources()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use revived_net::proto::resource::{self, FileList};

    /// These tests share the bridge statics (SNAPSHOT, OPS, SCRIPT_TELEPORT): one at a time.
    pub(crate) static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// WebView2 must not start before the game has reserved its memory; what pages asked for until then is kept.
    #[test]
    fn the_browser_waits_until_the_game_runs() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let page = || {
            let mut snap = sixm_lua_client::sixm_nui::Snapshot::default();
            snap.files.entry("load".into()).or_default().insert("ui/index.html".into(), "/cache/load".into());
            snap.ui.entries.push(sixm_assets::UiEntry {
                resource: "load".into(),
                source: sixm_assets::PageSource::File("ui/index.html".into()),
                loadscreen: true,
                manual_shutdown: true,
            });
            snap
        };
        // Joined, with the server's data for the loading screen there.
        let join = |s: &mut Scripts| {
            s.rt.with_nui(|n| {
                n.session_started();
                n.set_handover(Default::default());
            })
        };
        let opens = |s: &Scripts| s.nui_held.iter().filter(|c| matches!(c, sixm_lua_client::sixm_nui::Command::Open { .. })).count();
        let mut s = Scripts::new(None);
        s.nui_wanted = true;
        s.rt.nui_snapshot(page());
        join(&mut s);
        s.tick(None, None, 1_000);
        s.tick(None, None, 2_000);
        assert!(!s.nui_tried);
        let held = s.nui_held.len();
        assert_eq!((held > 0, opens(&s)), (true, 1));
        // The session ends as the game becomes ready. Shutdown still wins.
        s.host.0.borrow_mut().local = Some(PlayerState::default());
        s.close_ui();
        assert_eq!((s.nui_wanted, s.nui_held.len(), s.nui_tried), (false, 0, false));

        // A busy game can receive both the disconnect and the next welcome in one tick.
        let mut s = Scripts::new(None);
        s.rt.nui_snapshot(page());
        join(&mut s);
        s.tick(None, None, 1_000);
        assert_eq!(opens(&s), 1);
        s.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
        s.on_link_event(&LinkEvent::Joined { player_id: 2, players: vec![] });
        join(&mut s);
        s.tick(None, None, 2_000);
        assert_eq!(opens(&s), 1, "the replacement loading page must survive the previous shutdown");
        assert!(s.nui_wanted && !s.nui_tried);
        assert!(!s.nui_held.contains(&sixm_lua_client::sixm_nui::Command::Shutdown));

        let mut s = Scripts::new(None);
        s.nui_wanted = true;
        s.nui_held = vec![sixm_lua_client::sixm_nui::Command::Focus(Default::default()); 1024];
        s.rt.nui_snapshot(page());
        s.tick(None, None, 1_000);
        assert!(s.nui_held.is_empty() && s.nui_tried && s.nui.is_none());
        assert!(!s.rt.nui_focus().blocks_game_input());

        // The player is in the world: it starts, once.
        let mut s = Scripts::new(None);
        s.nui_wanted = true;
        s.rt.nui_snapshot(page());
        s.tick(None, None, 1_000);
        assert!(!s.nui_tried);
        s.tick(Some(PlayerState::default()), None, 2_000);
        assert_eq!((s.nui_tried, s.nui_held.len()), (true, 0));
    }

    #[test]
    fn scripts_read_the_tick_snapshot_and_hand_teleports_and_chat_to_the_game() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        *bridge::SNAPSHOT.lock().unwrap() = None;
        let mut s = Scripts::new(None);
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
        let files = vec![("c.lua".to_string(), b"CreateThread(function() Wait(0) local p = GetEntityCoords(PlayerPedId()) SixM.ChatLine(('at %.0f'):format(p.x)) SetEntityCoords(PlayerPedId(), 1.0, 2.0, 3.0) end)".to_vec())];
        let list = FileList::of(&files).encode();
        s.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: "t".into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        for blob in [&list, &files[0].1] {
            for ev in resource::split(blob) {
                s.on_link_event(&LinkEvent::Event(ev));
            }
        }
        assert_eq!(s.resources(), ["t"]);
        let me = PlayerState { pos: [42.0, 0.0, 0.0], ..Default::default() };
        let _ = s.tick(Some(me), None, 1_000);
        let _ = s.tick(Some(me), None, 2_000);
        assert_eq!(crate::game::SCRIPT_TELEPORT.lock().unwrap().take(), Some([1.0, 2.0, 3.0]));
        assert!(crate::game::CHAT_LINES.lock().unwrap().iter().any(|(id, l)| *id == 0 && l == "at 42"));
        assert_eq!(s.take_log(), ["scripts: started t"]);
    }

    #[test]
    fn game_natives_become_ops_and_read_back_from_the_game_side_snapshot() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        use sixm_lua_client::{EntityInfo, EntityKind, Feature};
        use std::sync::Arc;
        let mut index = bridge::ModelIndex::default();
        index.insert(0xAAAA_0000_1234_5678, EntityKind::Vehicle);
        let me = EntityInfo { kind: EntityKind::Ped, model: 7, pos: [1.0, 2.0, 3.0], heading: 0.0, health: 150, max_health: 200, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 };
        let mut snap = bridge::Snapshot { models: Some(Arc::new(index)), clock: Some([8, 30, 0]), ..Default::default() };
        snap.entities.insert(1, me);
        snap.off.insert(Feature::Armour, "GET_PED_ARMOUR isn't in this game".into());
        *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(snap.clone()));
        bridge::OPS.lock().unwrap().clear();

        let mut s = Scripts::new(None);
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
        let files = vec![("c.lua".to_string(), br#"
            CreateThread(function()
                local ped = PlayerPedId()
                SetEntityHealth(ped, 90); SetPedArmour(ped, 5)
                print(GetEntityHealth(ped), GetClockHours(), GetClockMinutes())
                local car = 0x12345678
                print(CreateVehicle(car, 0, 0, 0, 0))
                RequestModel(car)
                while not HasModelLoaded(car) do Wait(0) end
                veh = CreateVehicle(car, 5.0, 0.0, 0.0, 90.0)
                print(veh, DoesEntityExist(veh))
                while not DoesEntityExist(veh) do Wait(0) end
                SetPedIntoVehicle(ped, veh, -1)
                print('in', GetVehiclePedIsIn(ped) == veh)
            end)
        "#.to_vec())];
        let list = FileList::of(&files).encode();
        s.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: "g".into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        for blob in [&list, &files[0].1] {
            for ev in resource::split(blob) {
                s.on_link_event(&LinkEvent::Event(ev));
            }
        }
        let local = Some(PlayerState { pos: [1.0, 2.0, 3.0], ..Default::default() });
        let _ = s.tick(local, None, 1_000);
        let ops: Vec<Op> = bridge::OPS.lock().unwrap().drain(..).map(|(_, o)| o).collect();
        assert_eq!(ops, [Op::SetHealth(1, 90), Op::RequestModel(0xAAAA_0000_1234_5678)]);
        assert!(bridge::ACTIVE.load(Relaxed));
        // The game side applied both and loaded the model.
        snap.applied = 2;
        snap.loaded.insert(0xAAAA_0000_1234_5678);
        snap.entities.get_mut(&1).unwrap().health = 90;
        *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(snap.clone()));
        let _ = s.tick(local, None, 2_000);
        let ops: Vec<(u64, Op)> = bridge::OPS.lock().unwrap().drain(..).collect();
        assert!(matches!(ops.as_slice(), [(3, Op::Create { handle: 0x100, kind: EntityKind::Vehicle, model: 0xAAAA_0000_1234_5678, .. })]), "{ops:?}");
        // The car exists once the game side reports it.
        snap.applied = 3;
        snap.entities.insert(0x100, EntityInfo { kind: EntityKind::Vehicle, model: 0xAAAA_0000_1234_5678, pos: [5.0, 0.0, 0.0], heading: 90.0, health: 1000, max_health: 1000, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 });
        *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(snap.clone()));
        let _ = s.tick(local, None, 3_000);
        let ops: Vec<Op> = bridge::OPS.lock().unwrap().drain(..).map(|(_, o)| o).collect();
        assert_eq!(ops, [Op::EnterVehicle { ped: 1, vehicle: 0x100, seat: -1, warp: true }]);
        let log = s.take_log();
        assert_eq!(&log[1..], [
            "scripts: [g] SetPedArmour is turned off in this game (GET_PED_ARMOUR isn't in this game); calls do nothing",
            "scripts: [g] 90\t8\t30",
            "scripts: [g] CreateVehicle: model 0xaaaa000012345678 isn't loaded (RequestModel, then wait for HasModelLoaded) (logged once)",
            "scripts: [g] 0",
            "scripts: [g] 256\tfalse",
            "scripts: [g] in\ttrue",
        ]);
        bridge::ACTIVE.store(false, Relaxed);
        *bridge::SNAPSHOT.lock().unwrap() = None;
    }

    /// SixM v0.2: the server's health and weapons run the game side without any resource, count as applied once the
    /// game thread shows them, and leave nothing behind for the next session.
    #[test]
    fn the_servers_health_and_weapons_cross_to_the_game_side() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        use sixm_lua_client::{EntityInfo, EntityKind};
        let body = |health: f32, weapons: &[(u32, u16)], seen| LocalBody { health, max_health: 100.0, weapons: Some(weapons.iter().copied().collect()), seen, ..Default::default() };
        let me = EntityInfo { kind: EntityKind::Ped, model: 7, pos: [0.0; 3], heading: 0.0, health: 100, max_health: 100, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 };
        let publish = |b: LocalBody| {
            let mut snap = bridge::Snapshot { applied: b.seen, body: Some(b), ..Default::default() };
            snap.entities.insert(1, me);
            *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(snap));
        };
        let ops = || bridge::OPS.lock().unwrap().drain(..).map(|(_, o)| o).collect::<Vec<_>>();
        *bridge::SNAPSHOT.lock().unwrap() = None;
        ops();
        let mut s = Scripts::new(None);
        let local = Some(PlayerState { health: 100, ..Default::default() });
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
        s.on_link_event(&LinkEvent::Event(Event::Health { id: 3, health: 150, armor: 0, rev: 2 }));
        assert!(s.tick(local, None, 50_000).is_empty());
        assert!(bridge::ACTIVE.load(Relaxed), "the game side runs for it");
        assert!(!s.holds_health(), "no game yet");
        publish(body(100.0, &[(5, 9)], 0));
        assert_eq!(s.tick(local, None, 100_000), [Event::Loadout { rev: 0, current: 0, weapons: vec![(5, 9)] }]);
        assert_eq!((ops(), s.vitals(), s.holds_health()), (vec![Op::SetHealth(1, 75)], None, true));
        s.on_link_event(&LinkEvent::Event(Event::Loadout { rev: 1, current: 0, weapons: vec![(5, 20), (6, 3)] }));
        publish(body(75.0, &[(5, 9)], 1));
        s.tick(local, None, 150_000);
        assert_eq!(ops(), [Op::SetAmmo(1, 5, 20), Op::GiveWeapon { ped: 1, weapon: 6, ammo: 3, equip: false }]);
        assert_eq!(s.vitals(), Some(Vitals { health: 150, armor: 0, dead: false, rev: 2 }));
        // Dead: scripts have no ped, the server's revival still reaches the body.
        publish(LocalBody { dead: true, ..body(0.0, &[], 3) });
        s.on_link_event(&LinkEvent::Event(Event::Health { id: 3, health: 0, armor: 0, rev: 3 }));
        s.tick(None, None, 200_000);
        assert!(s.vitals().is_some_and(|v| v.dead && v.rev == 3));
        s.on_link_event(&LinkEvent::Event(Event::Health { id: 3, health: 200, armor: 0, rev: 4 }));
        s.tick(None, None, 250_000);
        assert_eq!(ops(), [Op::Revive]);
        s.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
        s.on_link_event(&LinkEvent::Event(Event::Health { id: 3, health: 200, armor: 0, rev: 0 }));
        s.tick(local, None, 300_000);
        assert_eq!((s.vitals(), ops()), (None, vec![]), "last session's body is gone");
        bridge::ACTIVE.store(false, Relaxed);
    }

    /// SixM v0.4 (protocol 31): a server script's orders reach the game side without any client script running.
    #[test]
    fn the_servers_orders_cross_to_the_game_side() {
        use revived_net::proto::{flags, PlayerOrder as O};
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        bridge::OPS.lock().unwrap().clear();
        crate::game::SCRIPT_TELEPORT.lock().unwrap().take();
        let mut models = bridge::ModelIndex::default();
        models.insert(0xAAAA_0000_0000_0C09, EntityKind::Ped);
        let models = Some(Arc::new(models));
        let show = |applied: u64| {
            let body = LocalBody { health: 200.0, max_health: 200.0, seen: applied, ..Default::default() };
            let off = [Feature::NetVehicles, Feature::PlayerControl].map(|f| (f, "not yet".to_string())).into();
            *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(Snapshot { applied, body: Some(body), off, models: models.clone(), ..Default::default() }));
        };
        let mut s = Scripts::new(None);
        s.on_link_event(&LinkEvent::Joined { player_id: 1, players: vec![] });
        let order = |s: &mut Scripts, rev, order| s.on_link_event(&LinkEvent::Event(Event::PlayerOrder { rev, order }));
        let mut me = PlayerState { health: 200, ..Default::default() };
        show(0);
        order(&mut s, 1, O::Coords { pos: [900.0, 0.0, 5.0] });
        order(&mut s, 2, O::Velocity { vel: [0.0, 0.0, 4.0] });
        s.tick(Some(me), None, 50_000);
        assert!(bridge::ACTIVE.load(Relaxed), "the game side runs for it");
        // The menu takes it, travels, lands.
        assert_eq!(crate::game::SCRIPT_TELEPORT.lock().unwrap().take(), Some([900.0, 0.0, 5.0]));
        crate::game::SCRIPT_TRAVELLING.store(true, Relaxed);
        for i in 2..100 {
            s.tick(Some(me), None, i * 50_000);
        }
        assert_eq!(s.orders_done(), 0);
        me.pos = [900.0, 0.0, 6.0];
        crate::game::SCRIPT_TRAVELLING.store(false, Relaxed);
        s.tick(Some(me), None, 5_050_000);
        assert_eq!(s.orders_done(), 1);
        let ops: Vec<(u64, Op)> = std::mem::take(&mut *bridge::OPS.lock().unwrap());
        assert_eq!(ops.iter().map(|(_, o)| o.clone()).collect::<Vec<_>>(), [Op::Velocity([0.0, 0.0, 4.0])]);
        show(ops[0].0);
        s.tick(Some(me), None, 5_100_000);
        assert_eq!(s.orders_done(), 2);
        // The model goes to the trainer by its full hash, and is done once the player has it.
        order(&mut s, 3, O::Model { model: 0xC09 });
        order(&mut s, 4, O::Control { on: false, flags: 0 });
        s.tick(Some(me), None, 5_150_000);
        assert_eq!(crate::game::SCRIPT_MODEL.lock().unwrap().take(), Some(Some(0xAAAA_0000_0000_0C09)));
        assert_eq!(s.orders_done(), 2);
        me.model = 0xC09;
        let out = s.tick(Some(me), None, 5_200_000);
        assert!(out.iter().any(|e| matches!(e, Event::PlayerOrderRefused { rev: 4, text, .. } if text == "not yet")), "{out:?}");
        // Leaving a vehicle.
        me.set_vehicle(Some(Default::default()));
        me.set(flags::IN_VEHICLE, true);
        order(&mut s, 5, O::Leave { flags: 16 });
        s.tick(Some(me), None, 5_250_000);
        assert_eq!(bridge::OPS.lock().unwrap().last().unwrap().1, Op::LeaveVehicle(16));
        // The end of the session gives the player its own character back.
        s.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
        s.tick(Some(me), None, 5_300_000);
        assert_eq!(crate::game::SCRIPT_MODEL.lock().unwrap().take(), Some(None));
        bridge::OPS.lock().unwrap().clear();
        *bridge::SNAPSHOT.lock().unwrap() = None;
    }

    /// SixM v0.2: map, fire and effect natives become ops; what they read comes from the game side a frame later.
    #[test]
    fn map_fire_and_effect_natives_cross_to_the_game_side() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        use sixm_lua_client::{EntityInfo, EntityKind};
        let me = EntityInfo { kind: EntityKind::Ped, model: 7, pos: [1.0, 2.0, 3.0], heading: 0.0, health: 150, max_health: 200, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 };
        let mut snap = bridge::Snapshot { player_interior: Some(77), ..Default::default() };
        snap.entities.insert(1, me);
        *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(snap.clone()));
        bridge::OPS.lock().unwrap().clear();
        let mut s = Scripts::new(None);
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
        let files = vec![("c.lua".to_string(), br#"
            CreateThread(function()
                RequestIpl('Hei_Carrier')
                print(IsIplActive('hei_carrier'), GetInteriorAtCoords(1.0, 2.0, 3.0))
                local i = GetInteriorAtCoords(500.0, 0.0, 0.0)
                print(i ~= 0, IsInteriorEntitySetActive(i, 'Bar'))
                ActivateInteriorEntitySet(i, 'bar')
                AddDoorToSystem(9, 11, 4.0, 5.0, 6.0, false, false, false)
                DoorSystemSetDoorState(9, 1, false, false)
                print(DoorSystemGetDoorState(9), IsDoorRegisteredWithSystem(9), IsDoorRegisteredWithSystem(10))
                fire = StartScriptFire(1.0, 2.0, 3.0, 2, false)
                RequestNamedPtfxAsset('core')
                Wait(0)
                print(IsIplActive('hei_carrier'), GetInteriorAtCoords(500.0, 0.0, 0.0), IsInteriorEntitySetActive(i, 'bar'), HasNamedPtfxAssetLoaded('core'))
                UseParticleFxAssetNextCall('core')
                local fx = StartParticleFxLoopedAtCoord('ent_amb_smoke', 1.0, 2.0, 3.0, 0.0, 0.0, 90.0, 1.5, false, false, false, false)
                StopParticleFxLooped(fx, false)
                RemoveScriptFire(fire)
                RemoveDoorFromSystem(9)
            end)
        "#.to_vec())];
        let list = FileList::of(&files).encode();
        s.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: "m".into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        for blob in [&list, &files[0].1] {
            for ev in resource::split(blob) {
                s.on_link_event(&LinkEvent::Event(ev));
            }
        }
        let local = Some(PlayerState { pos: [1.0, 2.0, 3.0], ..Default::default() });
        let ops = || -> Vec<Op> { bridge::OPS.lock().unwrap().drain(..).map(|(_, o)| o).collect() };
        let _ = s.tick(local, None, 1_000);
        let handle = bridge::FIRST_INTERIOR + 1;
        let core = 0xc27bfea1; // joaat("core")
        assert_eq!(ops(), [
            Op::Ipl("hei_carrier".into(), true),
            Op::WatchIpl("hei_carrier".into()),
            Op::WatchInterior(handle, [500.0, 0.0, 0.0]),
            Op::WatchEntitySet(handle, "bar".into()),
            Op::EntitySet(handle, "bar".into(), true),
            Op::AddDoor(9, 11, [4.0, 5.0, 6.0]),
            Op::DoorState(9, 1),
            Op::Fire(1, [1.0, 2.0, 3.0]),
            Op::PtfxAsset(core, true),
        ]);
        snap.applied = 9;
        snap.ipls.insert("hei_carrier".into(), true);
        snap.interiors.insert(handle, 1234);
        snap.entity_sets.insert((handle, "bar".into()), true);
        snap.ptfx_assets.insert(core);
        *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(snap.clone()));
        let _ = s.tick(local, None, 2_000);
        let got = ops();
        assert!(matches!(&got[0], Op::Ptfx(2, fx) if fx.asset == core && fx.looped && fx.rot == [0.0, 0.0, 90.0] && fx.scale == 1.5), "{got:?}");
        assert_eq!(&got[1..], [Op::PtfxStop(2), Op::FireOut(1), Op::RemoveDoor(9)]);
        let log = s.take_log();
        assert_eq!(&log[1..], [
            "scripts: [m] false\t77",
            "scripts: [m] true\tfalse",
            "scripts: [m] 1\ttrue\tfalse",
            "scripts: [m] true\t1234\ttrue\ttrue",
        ]);
        bridge::ACTIVE.store(false, Relaxed);
        *bridge::SNAPSHOT.lock().unwrap() = None;
    }

    /// SixM v0.2: a vehicle a server script made reaches the game side without any resource, follows its owner, and is
    /// reported once it is ours.
    #[test]
    fn a_network_vehicle_crosses_to_the_game_side_and_back() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        use revived_net::proto::{net_kind, EntityWrite, NetId, VehicleExt};
        const FULL: u64 = 0xAAAA_0000_1234_5678;
        let ops = || bridge::OPS.lock().unwrap().drain(..).map(|(_, o)| o).collect::<Vec<_>>();
        let publish = |s: &bridge::Snapshot| *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(s.clone()));
        ops();
        let mut index = bridge::ModelIndex::default();
        index.insert(FULL, EntityKind::Vehicle);
        let mut snap = bridge::Snapshot { models: Some(Arc::new(index)), ..Default::default() };
        publish(&snap);
        let mut s = Scripts::new(None);
        let local = Some(PlayerState { health: 100, ..Default::default() });
        let net = NetId { index: 4, gen: 1 };
        let spot = |x: f64| EntityWrite { net, epoch: 1, pos: [x, 5.0, 0.0], rot: [0.0, 0.0, 0.0, 1.0], vel: [0.0; 3], health: 900 };
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![(8, "Bea".into())] });
        s.on_link_event(&LinkEvent::Event(Event::NetSpawn { net, epoch: 1, owner: 8, kind: net_kind::VEHICLE, model: FULL as u32, pos: [5.0, 5.0, 0.0], req: 0 }));
        s.on_link_event(&LinkEvent::Entities { server_time_us: 1_000_000, writes: vec![spot(6.0)] });
        s.tick(local, None, 50_000);
        assert!(bridge::ACTIVE.load(Relaxed), "the game side runs for it");
        assert_eq!(ops(), [Op::RequestModel(FULL)]);
        (snap.applied, snap.loaded) = (1, [FULL].into());
        publish(&snap);
        s.tick(local, None, 100_000);
        let made = ops();
        assert!(matches!(made[0], Op::Create { handle: 0x100, kind: EntityKind::Vehicle, model: FULL, .. }), "{made:?}");
        assert!(made.contains(&Op::Networked(0x100)), "{made:?}");
        assert!(matches!(made[1], Op::Place(0x100, m) if m.pos == [6.0, 5.0, 0.0]), "{made:?}");
        // The game has it; its owner moves it.
        let at = |x: f64| Motion { pos: [x, 5.0, 0.0], ..Motion::still([0.0; 3], 0.0) };
        let info = |x: f64| EntityInfo { kind: EntityKind::Vehicle, model: FULL, pos: [x, 5.0, 0.0], heading: 0.0, health: 900, max_health: 1000, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 };
        snap.applied = 100;
        snap.entities.insert(0x100, info(6.0));
        snap.motions.insert(0x100, at(6.0));
        snap.vehicles.insert(0x100, (0, VehicleExt::default()));
        publish(&snap);
        s.on_link_event(&LinkEvent::Entities { server_time_us: 1_100_000, writes: vec![spot(7.0)] });
        for t in 3..20 {
            s.tick(local, None, t * 50_000);
        }
        let follow = bridge::FOLLOW.lock().unwrap().clone().expect("a list").1;
        assert!(matches!(follow.as_slice(), [(0x100, m)] if (m.pos[0] - 7.0).abs() < 0.1), "{follow:?}");
        assert!(s.take_entity_writes().is_empty(), "not ours");
        // Bea drives it: her own state moves it.
        s.set_remote_vehicles(vec![RemoteVehicle { player: 8, model: FULL as u32, seat: 0, pos: [7.0, 5.0, 0.0], vel: [0.0; 3] }]);
        s.tick(local, None, 1_050_000);
        assert_eq!(*bridge::NET_DRIVERS.lock().unwrap(), BTreeMap::from([(8, 0x100)]));
        // Ours now: this game says where it is.
        s.set_remote_vehicles(vec![]);
        s.on_link_event(&LinkEvent::Event(Event::NetOwner { net, epoch: 2, owner: 3 }));
        snap.motions.insert(0x100, at(9.0));
        snap.entities.insert(0x100, info(9.0));
        publish(&snap);
        s.tick(local, None, 1_100_000);
        let writes = s.take_entity_writes();
        assert!(matches!(writes.as_slice(), [w] if w.net == net && w.epoch == 2 && w.pos[0] == 9.0 && w.health == 900), "{writes:?}");
        assert!(bridge::NET_DRIVERS.lock().unwrap().is_empty());
        // The session ends with it: nothing is left to follow.
        s.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
        s.tick(None, None, 1_150_000);
        assert!(!bridge::ACTIVE.load(Relaxed) && bridge::FOLLOW.lock().unwrap().is_none());
        ops();
        *bridge::SNAPSHOT.lock().unwrap() = None;
    }

    /// SixM v0.2 (protocol 25): the vehicle this player sits in can be controlled though no script made it, but not deleted.
    #[test]
    fn a_vehicle_the_game_made_takes_lights_and_siren_but_no_delete() {
        use sixm_lua_client::VehicleControl as V;
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        const CAR: Entity = 0x7D00_0000_0001;
        let ped = EntityInfo { kind: EntityKind::Ped, model: 7, pos: [1.0, 2.0, 3.0], heading: 0.0, health: 150, max_health: 200, armour: 0, vehicle: CAR, weapon: 0, upright: 1.0 };
        let mut snap = bridge::Snapshot::default();
        snap.entities.insert(1, ped);
        snap.entities.insert(CAR, EntityInfo { kind: EntityKind::Vehicle, vehicle: 0, upright: -0.5, ..ped });
        let ext = revived_proto::VehicleExt { lights: revived_proto::light_bits::SIREN, ..Default::default() };
        snap.vehicles.insert(CAR, (0, ext));
        *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(snap));
        bridge::OPS.lock().unwrap().clear();
        let mut s = Scripts::new(None);
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
        let files = vec![("c.lua".to_string(), br#"
            CreateThread(function()
            local v = GetVehiclePedIsIn(PlayerPedId(), false)
            print(IsVehicleSirenOn(v), IsVehicleSirenAudioOn(v), IsEntityUpsidedown(v), IsEntityUpright(v, 60.0))
            SetVehicleHasMutedSirens(v, true) SetVehicleIndicatorLights(v, 1, true) SetVehicleOnGroundProperly(v)
            DeleteEntity(v)
            SetVehicleSiren(999, true)
            SixM.ShowBackWeapons(false)
            end)
        "#.to_vec())];
        let list = FileList::of(&files).encode();
        s.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: "v".into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        for blob in [&list, &files[0].1] {
            for ev in resource::split(blob) {
                s.on_link_event(&LinkEvent::Event(ev));
            }
        }
        let _ = s.tick(Some(PlayerState::default()), None, 1_000);
        let ops: Vec<Op> = bridge::OPS.lock().unwrap().drain(..).map(|(_, o)| o).collect();
        assert_eq!(ops, [Op::Vehicle(CAR, V::SirenMuted(true)), Op::Vehicle(CAR, V::Indicator { left: true, on: true }), Op::Vehicle(CAR, V::OnGround)]);
        assert!(crate::game::BACK_HIDDEN.load(Relaxed));
        s.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "v".into() }));
        assert!(!crate::game::BACK_HIDDEN.load(Relaxed), "a stopped resource hides nothing");
        let log = s.take_log();
        assert!(log.iter().any(|l| l.ends_with("true\ttrue\ttrue\tfalse")), "{log:?}");
        assert!(log.iter().any(|l| l.contains("SetVehicleSiren") && l.contains("this player was in")), "{log:?}");
        bridge::ACTIVE.store(false, Relaxed);
        *bridge::SNAPSHOT.lock().unwrap() = None;
    }

    /// SixM v0.4 (protocol 35): the server's outfit reaches the game side, what came of it goes back, and a new body is
    /// dressed again.
    #[test]
    fn the_servers_outfit_crosses_to_the_game_side_and_back() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let publish = |s: &bridge::Snapshot| *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(s.clone()));
        let dress = || bridge::OPS.lock().unwrap().drain(..).filter_map(|(n, o)| if let Op::Dress(e, items) = o { Some((n, e, items)) } else { None }).collect::<Vec<_>>();
        dress();
        let ped = EntityInfo { kind: EntityKind::Ped, model: 7, pos: [1.0, 2.0, 3.0], heading: 0.0, health: 150, max_health: 200, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 };
        let mut snap = bridge::Snapshot { body_id: 1, body: Some(Default::default()), ..Default::default() };
        snap.entities.insert(LOCAL_PED, ped);
        snap.outfits.insert(LOCAL_PED, vec![[1, 1]]);
        publish(&snap);
        let local = Some(PlayerState { health: 100, ..Default::default() });
        let mut s = Scripts::new(None);
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
        s.tick(local, None, 50_000);
        s.on_link_event(&LinkEvent::Event(Event::Dress { rev: 1, items: Some(vec![[8, 1], [9, 1]]) }));
        let (mut out, mut asked) = (vec![], vec![]);
        for t in 2..20 {
            out.extend(s.tick(local, None, t * 50_000));
            asked.extend(dress());
        }
        let [(ticket, LOCAL_PED, items)] = &asked[..] else { panic!("{asked:?}") };
        assert_eq!(items, &[[8, 1], [9, 1]]);
        assert!(!out.iter().any(|e| matches!(e, Event::Dressed { .. })), "not worn yet: {out:?}");
        // The game took one of the two.
        snap.dress_ends.insert(*ticket, Ok(vec![9]));
        snap.outfits.insert(LOCAL_PED, vec![[8, 1]]);
        publish(&snap);
        for t in 20..24 {
            out.extend(s.tick(local, None, t * 50_000));
        }
        assert!(out.iter().any(|e| matches!(e, Event::Dressed { rev: 1, why: 0, refused, .. } if refused == &[9])), "{out:?}");
        assert!(dress().is_empty());
        snap.body_id = 2;
        snap.outfits.insert(LOCAL_PED, vec![[1, 1]]);
        publish(&snap);
        for t in 24..80 {
            s.tick(local, None, t * 50_000);
        }
        assert!(matches!(&dress()[..], [(_, LOCAL_PED, items), ..] if items == &[[8, 1]]));
        s.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
        s.tick(None, None, 5_000_000);
        dress();
        bridge::ACTIVE.store(false, Relaxed);
        *bridge::SNAPSHOT.lock().unwrap() = None;
    }

    #[test]
    fn blips_subtitles_draws_and_key_mappings_cross_to_the_game_side() {
        use sixm_lua_client::{Device, Rebind};
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut snap = bridge::Snapshot::default();
        snap.off.insert(Feature::BlipRoutes, "GPS routes aren't mapped".into());
        snap.entities.insert(1, EntityInfo { kind: EntityKind::Ped, model: 7, pos: [1.0, 2.0, 3.0], heading: 0.0, health: 150, max_health: 200, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 });
        *bridge::SNAPSHOT.lock().unwrap() = Some(Arc::new(snap));
        bridge::OPS.lock().unwrap().clear();
        bridge::KEY_MAPPINGS.lock().unwrap().clear();

        let mut s = Scripts::new(None);
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
        let files = vec![("c.lua".to_string(), br#"
            RegisterKeyMapping('+aim', 'Aim', 'keyboard', 'q')
            local b = AddBlipForCoord(1.0, 2.0, 3.0)
            SetBlipColour(b, 2)
            RegisterCommand('route', function() SetBlipRoute(b, true) end, false)
            BeginTextCommandPrint('STRING'); AddTextComponentSubstringPlayerName('hi'); EndTextCommandPrint(1000, true)
            CreateThread(function() while true do DrawRect(0.5, 0.5, 0.1, 0.1, 255, 0, 0, 255) Wait(0) end end)
        "#.to_vec())];
        let list = FileList::of(&files).encode();
        s.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: "k".into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        for blob in [&list, &files[0].1] {
            for ev in resource::split(blob) {
                s.on_link_event(&LinkEvent::Event(ev));
            }
        }
        let local = Some(PlayerState { pos: [1.0, 2.0, 3.0], ..Default::default() });
        let _ = s.tick(local, None, 1_000);
        let ops: Vec<Op> = bridge::OPS.lock().unwrap().drain(..).map(|(_, o)| o).collect();
        assert!(matches!(&ops[..], [Op::SetBlip(65536, _), Op::SetBlip(65536, b), Op::Subtitle(t, 1000)] if b.colour == 2 && !b.route && t == "hi"), "{ops:?}");
        assert_eq!(bridge::DRAWS.lock().unwrap().len(), 1);
        let maps = bridge::KEY_MAPPINGS.lock().unwrap().clone();
        assert_eq!((maps.len(), maps[0].key.as_ref().unwrap().name.as_str()), (1, "Q"));
        // The F8 menu rebinds it; the next tick takes it and publishes the new list.
        bridge::REBINDS.lock().unwrap().push(("k".into(), "+aim".into(), Device::KeyboardMouse, Rebind::Clear));
        let _ = s.tick(local, None, 2_000);
        assert_eq!(bridge::KEY_MAPPINGS.lock().unwrap()[0].key, None);
        // Once the game side has a snapshot, a route it can't draw is refused with its reason.
        assert!(s.run_command("/route"));
        let log = s.take_log();
        assert!(log.iter().any(|l| l.contains("SetBlipRoute is turned off in this game (GPS routes aren't mapped)")), "{log:?}");
        bridge::ACTIVE.store(false, Relaxed);
        *bridge::SNAPSHOT.lock().unwrap() = None;
        bridge::DRAWS.lock().unwrap().clear();
    }

    /// Client scripts read the files the asset thread downloaded, and can't save or leave the resource.
    #[test]
    fn client_scripts_load_downloaded_files() {
        let base = std::env::temp_dir().join(format!("sixm-client-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("resources");
        std::fs::create_dir_all(root.join("t")).unwrap();
        std::fs::write(root.join("t/fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nfile 'cfg.json'\n").unwrap();
        std::fs::write(root.join("t/cfg.json"), "{\"laps\":3}").unwrap();
        std::fs::write(base.join("secret.txt"), "no").unwrap();
        let server = sixm_assets::serve("127.0.0.1:0".parse().unwrap(), Default::default()).unwrap();
        let found = sixm_resources::discover(&root);
        let (p, _) = sixm_assets::build(&root, &found.resources.iter().collect::<Vec<_>>(), &Default::default(), &mut Default::default());
        server.publish(p);
        let cache = sixm_assets::Cache::open(&base.join("cache"), 1 << 20).unwrap();
        cache.sync(&sixm_assets::HttpFetch::new(server.addr), "k", &Default::default(), &mut |_| {}).unwrap();

        let mut s = Scripts::new(None);
        s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
        s.apply_assets(&cache.active("k").unwrap());
        let files = vec![("c.lua".to_string(), b"print(LoadResourceFile('t', 'cfg.json')) print(LoadResourceFile('t', '../../secret.txt')) print(SaveResourceFile('t', 'x.txt', 'x', -1))".to_vec())];
        let list = FileList::of(&files).encode();
        s.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: "t".into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        for blob in [&list, &files[0].1] {
            for ev in resource::split(blob) {
                s.on_link_event(&LinkEvent::Event(ev));
            }
        }
        let _ = s.tick(None, None, 1_000);
        let log = s.take_log();
        assert!(log.iter().any(|l| l.ends_with("{\"laps\":3}")), "{log:?}");
        assert!(log.iter().any(|l| l.contains("LoadResourceFile(t, ../../secret.txt)")), "{log:?}");
        assert!(log.iter().any(|l| l.contains("files can only be saved by server scripts")), "{log:?}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(all(windows, test))]
#[path = "windows_example_pages.rs"]
mod windows_example_pages;
