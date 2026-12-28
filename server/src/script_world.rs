//! SixM v0.4: applies server scripts' entity, player and routing bucket calls (`sixm_lua::WorldOp`) to the
//! server, and tells the runtime what the server holds (handles' entities, players' buckets and places).
//!
//! The runtime hands scripts entity handles; this side binds each handle to the world (routing bucket) and
//! network ID behind it. A handle survives a bucket move: the entity is made again in the new world under that
//! world's next ID, and the handle follows.

use std::collections::BTreeMap;

use revived_net::proto::{net_kind, net_refuse, NetId, PlayerOrder};
use sixm_lua::{AnimTarget, CombatInfo, ControlInfo, EntityInfo, Lockdown, LuaRuntime, MapChange, PlayerInfo, WantedRules, WeaponOp, WorldOp};

use crate::routing;
use crate::saved_entities::SavedEntities;
use crate::Server;

/// Handle to (bucket, network ID) of every entity scripts made that the server still holds.
#[derive(Default)]
pub struct ScriptWorld {
    handles: BTreeMap<u32, Binding>,
    by_identity: BTreeMap<u64, u32>,
    /// Entities scripts made that the server refused (world full and so on).
    pub refused: u64,
    /// SixM v0.2 (protocol 18): fire handle to (bucket, the world's fire number). Fire numbers are never reused
    /// in a world, so a stale one names no fire.
    fires: BTreeMap<u32, (u8, u32)>,
    /// SixM: the entities that outlive the server.
    pub saved: SavedEntities,
}

#[derive(Clone, Copy)]
struct Binding {
    bucket: u8,
    net: NetId,
    identity: u64,
}

impl Binding {
    fn live(self, server: &Server) -> Option<&crate::netid::NetEntity> {
        server.entity_in(self.bucket, self.net).filter(|e| e.identity == self.identity)
    }
}

fn refusal(code: u8) -> &'static str {
    match code {
        net_refuse::WORLD_FULL => "the routing bucket holds as many entities as it can",
        net_refuse::BAD_VALUE => "a bad kind or place",
        net_refuse::OWNER_LIMIT => "its owner holds as many entities as it can",
        _ => "refused",
    }
}

impl ScriptWorld {
    /// The bucket and network ID behind `handle`, while the server holds it.
    pub fn entity(&self, handle: u32) -> Option<(u8, NetId)> {
        self.handles.get(&handle).map(|b| (b.bucket, b.net))
    }

    pub(crate) fn live_entity(&self, handle: u32, server: &Server) -> Option<(u8, NetId)> {
        let b = self.handles.get(&handle)?;
        b.live(server)?;
        Some((b.bucket, b.net))
    }

    pub(crate) fn live_script_handle(&self, identity: u64, server: &Server) -> Option<u32> {
        let handle = *self.by_identity.get(&identity)?;
        self.handles.get(&handle).filter(|b| b.identity == identity)?.live(server)?;
        Some(handle)
    }

    pub(crate) fn retire_missing(&mut self, rt: &mut LuaRuntime, server: &Server) {
        let (identities, saved) = (&mut self.by_identity, &mut self.saved);
        self.handles.retain(|&handle, b| {
            if b.live(server).is_some() { return true }
            identities.remove(&b.identity);
            saved.deleted(handle);
            rt.world_entity(handle, None);
            false
        });
    }

    /// Applies what scripts asked for since the last call. Returns log lines. True in `.1` if anything ran.
    pub fn apply(&mut self, rt: &mut LuaRuntime, server: &mut Server, now_us: u64) -> (Vec<String>, bool) {
        let ops = rt.take_world_ops();
        let busy = !ops.is_empty();
        (self.apply_ops(ops, rt, server, now_us), busy)
    }

    pub(crate) fn apply_ops(&mut self, ops: Vec<WorldOp>, rt: &mut LuaRuntime, server: &mut Server, now_us: u64) -> Vec<String> {
        let mut out = Vec::new();
        for op in ops {
            match op {
                WorldOp::Create { handle, resource, kind, model, pos, heading, bucket } => {
                    match server.create_entity_in(bucket, kind, model, pos, heading, now_us) {
                        Ok(net) => {
                            let identity = server.entity_in(bucket, net).expect("freshly created entity").identity;
                            self.handles.insert(handle, Binding { bucket, net, identity });
                            self.by_identity.insert(identity, handle);
                        }
                        Err(code) => {
                            self.refused += 1;
                            out.push(format!("[{resource}] entity {handle} (model {model:#010x}) was not created: {}", refusal(code)));
                            rt.world_entity(handle, None);
                        }
                    }
                }
                // SixM: entities that outlive the server.
                WorldOp::Save { handle, resource, key } => match self.live_entity(handle, server) {
                    Some((bucket, net)) => out.extend(self.saved.save(handle, &resource, &key, server, bucket, net)),
                    // The server refused to make it. What the key held before stays.
                    None if self.saved.entity(&resource, &key).is_none() => rt.world_unsaved(&resource, Some(&key)),
                    None => self.saved.not_replaced(&resource, &key),
                },
                WorldOp::Forget { resource, key } => self.saved.forget(&resource, Some(&key)),
                WorldOp::Restore { handle, resource, key } => {
                    let Some(e) = self.saved.entity(&resource, &key) else {
                        rt.world_entity(handle, None);
                        rt.world_unsaved(&resource, Some(&key));
                        continue;
                    };
                    let (bucket, model) = (e.bucket, e.model);
                    match server.restore_entity(e, now_us) {
                        Ok(net) => {
                            let identity = server.entity_in(bucket, net).expect("freshly created entity").identity;
                            self.handles.insert(handle, Binding { bucket, net, identity });
                            self.by_identity.insert(identity, handle);
                            self.saved.restored(handle, &resource, &key);
                        }
                        Err(code) => {
                            self.refused += 1;
                            out.push(format!("[{resource}] saved entity {key:?} (model {model:#010x}) is not back: {}. It stays saved", refusal(code)));
                            rt.world_entity(handle, None);
                        }
                    }
                }
                WorldOp::Release { handle } => {
                    if let Some(b) = self.handles.remove(&handle) {
                        self.by_identity.remove(&b.identity);
                        if b.live(server).is_some() {
                            out.extend(self.saved.released(handle, server, b.bucket, b.net));
                            server.delete_entity_in(b.bucket, b.net, now_us);
                        } else {
                            self.saved.deleted(handle); // its owner was first
                        }
                    }
                    rt.world_entity(handle, None);
                }
                WorldOp::Delete { handle } => {
                    self.saved.deleted(handle);
                    if let Some(b) = self.handles.remove(&handle) {
                        self.by_identity.remove(&b.identity);
                        if b.live(server).is_some() {
                            server.delete_entity_in(b.bucket, b.net, now_us);
                        }
                    }
                    rt.world_entity(handle, None);
                }
                WorldOp::Move { handle, pos, heading } => {
                    if let Some(b) = self.handles.get(&handle).copied().filter(|b| b.live(server).is_some()) {
                        server.move_entity_in(b.bucket, b.net, pos, heading, now_us);
                    }
                }
                // SixM v0.2 (protocol 38).
                WorldOp::Car { handle, edit } => {
                    if let Some((bucket, net)) = self.live_entity(handle, server) {
                        server.edit_car(bucket, net, edit);
                    }
                }
                WorldOp::EntityBucket { handle, bucket } => {
                    if let Some(b) = self.handles.get(&handle).copied().filter(|b| b.live(server).is_some()) {
                        match server.move_entity_to(b.bucket, b.net, bucket, now_us) {
                            Ok(new) => {
                                self.handles.insert(handle, Binding { bucket, net: new, ..b });
                                if bucket != b.bucket {
                                    let args = [i64::from(handle), i64::from(bucket), i64::from(b.bucket)].map(sixm_lua::ScriptValue::Int);
                                    rt.trigger_event("onEntityBucketChange", args.into());
                                }
                            }
                            Err(code) => out.push(format!("entity {handle} could not move to routing bucket {bucket}: {}", refusal(code))),
                        }
                    }
                }
                WorldOp::PlayerBucket { player, bucket } => {
                    server.set_player_bucket(player, bucket, now_us);
                }
                // SixM v0.2 (protocol 7): weapons and armor of a player's ped.
                WorldOp::Weapons { player, op } => {
                    use crate::weapons::WeaponChange as C;
                    let change = match op {
                        WeaponOp::Give { weapon, ammo, in_hand } => C::Give { weapon, ammo, in_hand },
                        WeaponOp::Remove { weapon } => C::Remove { weapon },
                        WeaponOp::RemoveAll => C::RemoveAll,
                        WeaponOp::SetAmmo { weapon, ammo } => C::SetAmmo { weapon, ammo },
                        WeaponOp::SetArmor { armor } => C::SetArmor { armor },
                        WeaponOp::SetHealth { health } => C::SetHealth { health },
                        WeaponOp::Revive => C::Revive,
                    };
                    server.change_weapons(player, change);
                }
                WorldOp::Population { bucket, enabled } => {
                    server.set_population(bucket, enabled);
                }
                // SixM v0.6: a script moves this player on purpose (an admin menu's noclip or teleport).
                // The resource's own audit records say why; renewals every few seconds would flood the log.
                WorldOp::ExemptMovement { player, ms, resource: _ } => {
                    server.exempt_movement(player, u64::from(ms) * 1000, now_us);
                }
                // SixM v0.2 (protocol 18): explosions and fires (effects.rs).
                WorldOp::Explosion { bucket, kind, pos, scale, shake, audible, invisible, owner } => {
                    server.add_explosion(bucket, kind, pos, scale, shake, audible, invisible, owner);
                }
                WorldOp::Fire { handle, resource, bucket, pos, children, gas } => match server.start_fire(bucket, pos, children, gas, now_us) {
                    Some(fire) => {
                        self.fires.insert(handle, (bucket, fire));
                    }
                    None => {
                        out.push(format!("[{resource}] fire {handle} was not started: routing bucket {bucket} holds as many fires as it can"));
                        rt.world_fire_gone(handle);
                    }
                },
                WorldOp::FireOut { handle } => {
                    if let Some((bucket, fire)) = self.fires.remove(&handle) {
                        server.remove_fire(bucket, fire);
                    }
                }
                WorldOp::FireClear { bucket, pos, radius } => {
                    server.clear_fires(bucket, pos, radius);
                }
                // SixM v0.2 (protocol 13): animations and attachments go to the world the entity is in.
                WorldOp::Anim { target, to, mut event } => {
                    use revived_net::proto::{EntityRef, Event};
                    let place = |t: AnimTarget, server: &Server| -> Option<(u8, EntityRef)> {
                        match t {
                            AnimTarget::Player(id) => server.world_of(id).map(|b| (b, EntityRef::Player(id))),
                            AnimTarget::Entity(h) => self.live_entity(h, server).map(|(b, net)| (b, EntityRef::Net(net))),
                        }
                    };
                    let Some((bucket, who)) = place(target, server) else { continue };
                    let other = match to {
                        Some(t) => match place(t, server) {
                            Some((b, e)) if b == bucket => Some(e),
                            _ => {
                                out.push("AttachEntityToEntity: the two entities are not in the same routing bucket".to_string());
                                continue;
                            }
                        },
                        None => None,
                    };
                    match &mut event {
                        Event::Anim { ped, .. } | Event::AnimStop { ped, .. } | Event::TaskClear { ped, .. } | Event::Scenario { ped, .. } => *ped = who,
                        Event::Attach { entity, to, .. } => {
                            *entity = who;
                            *to = other.unwrap_or(who);
                        }
                        Event::Detach { entity, .. } => *entity = who,
                        _ => continue,
                    }
                    if !server.world_mut(bucket).anim_from_script(event, now_us) {
                        out.push("an animation or attachment call was refused (an attachment loop, or the world keeps too many)".to_string());
                    }
                }
                // SixM v0.2 (protocol 11): `CreateVehicleServerSetter`'s type, for everyone (the owner included).
                WorldOp::VehicleClass { handle, class } => {
                    if let Some(b) = self.handles.get(&handle).copied() {
                        let ext = b.live(server).and_then(|e| e.vehicle).map(|v| v.ext).unwrap_or_default();
                        server.set_vehicle_in(b.bucket, b.net, crate::netid::VehicleInfo { class, ext, engine: NetId::NONE });
                    }
                }
                // SixM v0.2 (protocol 17): wanted levels and the buckets' wanted rules.
                WorldOp::Wanted { player, level } => {
                    server.set_player_wanted(player, level);
                }
                WorldOp::MaxWanted { bucket, level } => server.set_max_wanted(bucket, level),
                WorldOp::Dispatch { bucket, service, active } => {
                    server.set_dispatch(bucket, service, active);
                }
                // SixM v0.2 (protocol 12): the runtime checked the change against its mirror; the server's own
                // checks are the same, so a refusal here means the two disagree.
                WorldOp::Map { bucket, change } => {
                    let done = match &change {
                        MapChange::Ipl { name, state } => server.set_map_ipl(bucket, name, *state).map(|_| ()),
                        MapChange::EntitySet { pos, name, state } => server.set_map_entity_set(bucket, *pos, name, *state).map(|_| ()),
                        MapChange::DoorAdd { hash, model, pos } => server.add_map_door(bucket, *hash, *model, *pos).map(|_| ()),
                        MapChange::DoorRemove { hash } => {
                            server.remove_map_door(bucket, *hash);
                            Ok(())
                        }
                        MapChange::DoorState { hash, state } => server.set_map_door_state(bucket, *hash, *state).map(|_| ()),
                        MapChange::DoorRatio { hash, ratio } => server.set_map_door_ratio(bucket, *hash, *ratio).map(|_| ()),
                    };
                    if let Err(why) = done {
                        out.push(format!("routing bucket {bucket} map change {change:?} was refused: {why}"));
                    }
                }
                // SixM v0.2 (protocol 26): pickups. Checked against the runtime's mirror, as map changes are.
                WorldOp::Pickup { bucket, id, change } => {
                    if let Err(why) = server.change_pickup(bucket, id, change) {
                        // Gone meanwhile (an ambient pickup somebody just collected) is no news.
                        if why != crate::pickups::PickupError::Unknown {
                            out.push(format!("pickup {id}: {why}"));
                        }
                        if matches!(change, sixm_lua::PickupChange::Create(_)) {
                            rt.world_pickup_gone(id);
                        }
                    }
                }
                // SixM v0.4 (protocol 31): for the player's own game to do (orders.rs).
                WorldOp::PlayerOrder { player, resource, mut order, vehicle } => {
                    let function = order.function();
                    if let PlayerOrder::Warp { net, .. } = &mut order {
                        match self.live_entity(vehicle, server) {
                            Some((b, n)) if server.world_of(player) == Some(b) => *net = n,
                            Some(_) => {
                                out.push(format!("[{resource}] {function} for player #{player} did nothing: the vehicle is in another routing bucket"));
                                continue;
                            }
                            None => {
                                out.push(format!("[{resource}] {function} for player #{player} did nothing: vehicle {vehicle} is gone"));
                                continue;
                            }
                        }
                    }
                    server.order_player(player, order, &resource, now_us); // false: the player left meanwhile
                }
                // SixM v0.4 (protocol 35): held by the server (dress.rs). False: the player left meanwhile.
                WorldOp::Dress { player, resource, items } => {
                    server.dress_player(player, items, &resource, now_us);
                }
                WorldOp::Lockdown { bucket, mode } => server.set_lockdown(
                    bucket,
                    match mode {
                        Lockdown::Inactive => routing::Lockdown::Inactive,
                        Lockdown::Relaxed => routing::Lockdown::Relaxed,
                        Lockdown::Strict => routing::Lockdown::Strict,
                    },
                ),
            }
        }
        out
    }

    /// SixM: notes how the entities are that scripts just saved, with what the scripts said about them since.
    pub(crate) fn save_fresh(&mut self, server: &Server) {
        for (handle, resource, key) in self.saved.take_fresh() {
            if let Some((bucket, net)) = self.live_entity(handle, server) {
                self.saved.update(&resource, &key, server, bucket, net);
            }
        }
    }

    /// SixM: notes how saved entities are now, a part of them on each call.
    pub(crate) fn autosave(&mut self, server: &Server, now_us: u64) -> Vec<String> {
        for (handle, resource, key) in self.saved.due(now_us) {
            if let Some((bucket, net)) = self.live_entity(handle, server) {
                self.saved.update(&resource, &key, server, bucket, net);
            }
        }
        self.saved.take_log()
    }

    /// Tells the runtime what the server holds now: every handle's entity (or that it is gone: deleted by
    /// its owner, cleaned up when its owner left) and every player's bucket and place.
    pub fn sync(&mut self, rt: &mut LuaRuntime, server: &Server) {
        self.retire_missing(rt, server);
        for h in rt.world_handles().into_iter().chain(self.handles.keys().copied()).collect::<std::collections::BTreeSet<_>>() {
            let info = self.handles.get(&h).and_then(|&b| {
                b.live(server).map(|e| EntityInfo {
                    kind: e.kind,
                    model: e.model,
                    pos: e.pos,
                    heading: e.heading_degrees(),
                    bucket: b.bucket,
                    net_id: b.net.to_script(),
                    owner: e.owner,
                    vehicle: e.vehicle.map(|v| sixm_lua::VehicleView { class: v.class, ext: v.ext, engine_net: v.engine.to_script() }),
                })
            });
            rt.world_entity(h, info);
            if let Some(sheet) = self.handles.get(&h).and_then(|b| b.live(server)).filter(|e| e.kind == net_kind::VEHICLE).and_then(|e| e.sheet()) {
                rt.world_car(h, sheet); // SixM v0.2 (protocol 38)
            }
        }
        // SixM v0.2 (protocol 18): fires cleared or burnt out since.
        let burning: std::collections::BTreeSet<(u8, u32)> =
            self.fires.values().map(|(b, _)| *b).collect::<std::collections::BTreeSet<_>>().into_iter().flat_map(|b| server.fires(b).into_iter().map(move |(f, _)| (b, f))).collect();
        self.fires.retain(|h, bf| {
            let live = burning.contains(bf);
            if !live {
                rt.world_fire_gone(*h);
            }
            live
        });
        sync_combat(rt, server);
        self.sync_control(rt, server);
        for (id, _) in server.player_names() {
            let (own, held) = server.player_outfit(id);
            rt.world_clothes(id, own, held);
        }
        sync_wanted(rt, server);
        rt.world_pickups(&server.all_pickups().map(|(_, id, p)| (id, p.taken_us.is_some())).collect()); // SixM v0.2 (protocol 26)
    }

    /// SixM v0.4 (protocol 31): every player's model, freeze and vehicle, for `GetEntityModel`,
    /// `IsEntityPositionFrozen` and `GetVehiclePedIsIn`.
    fn sync_control(&self, rt: &mut LuaRuntime, server: &Server) {
        for (id, _) in server.player_names() {
            let Some((bucket, c)) = server.controlled(id) else { continue };
            let handle = |net: Option<NetId>| {
                net.and_then(|n| server.entity_in(bucket, n)).and_then(|e| self.live_script_handle(e.identity, server)).unwrap_or(0)
            };
            rt.world_control(id, ControlInfo { frozen: c.frozen, model: c.model, vehicle: handle(c.seat), last_vehicle: handle(c.last_seat) });
        }
    }
}

/// SixM v0.2 (protocol 17): every player's wanted level and the buckets' wanted rules, for `GetPlayerWantedLevel`,
/// `GetMaxWantedLevel` and `IsDispatchServiceActive`.
pub fn sync_wanted(rt: &mut LuaRuntime, server: &Server) {
    for (id, _) in server.player_names() {
        if let Some(level) = server.player_wanted(id) {
            rt.world_wanted(id, level);
        }
    }
    let view = |r: crate::wanted::Rules| WantedRules { max: r.max, dispatch_off: r.dispatch_off };
    let changed: Vec<(u8, WantedRules)> = server.wanted_rules_changed().into_iter().map(|(b, r)| (b, view(r))).collect();
    rt.world_wanted_rules(view(crate::wanted::Rules::from_config(&server.cfg)), &changed);
}

/// Refresh the script mirror from one host clock tick, before script callbacks.
pub(crate) fn sync_observations(rt: &mut LuaRuntime, server: &Server, now_us: u64) {
    for (id, _) in server.player_names() {
        if let Some((bucket, pos, heading)) = server.player_place(id) {
            let observation = server.player_observation(id, now_us)
                .map(|(_, epoch, sample)| (epoch, sample));
            rt.world_player(id, PlayerInfo { bucket, pos, heading, observation });
        }
    }
}

/// SixM v0.2 (protocol 7): every player's health, life and weapons, for `GetEntityHealth` and the others.
pub fn sync_combat(rt: &mut LuaRuntime, server: &Server) {
    for (id, _) in server.player_names() {
        if let Some(f) = server.fighter(id) {
            let l = f.loadout.clone().unwrap_or_default();
            rt.world_combat(
                id,
                CombatInfo {
                    health: f.health,
                    max_health: crate::weapons::MAX_HEALTH,
                    armor: f.armor,
                    dead: !f.alive(),
                    weapon: l.current,
                    weapons: l.to_wire(),
                    killer: f.death_cause.0,
                    cause: f.death_cause.1,
                    back: server.back_weapons(id).to_vec(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::proto::MAX_NET_ENTITIES;

    #[test]
    fn script_binding_follows_a_move_but_rejects_an_equal_network_id_in_another_world() {
        let mut server = Server::new(crate::Config::default(), [0, 0, 0]);
        let a = server.create_entity_in(0, net_kind::VEHICLE, 1, [0.0; 3], 0.0, 0).unwrap();
        let other = server.create_entity_in(1, net_kind::VEHICLE, 2, [0.0; 3], 0.0, 0).unwrap();
        assert_eq!(a, other);
        let identity = server.entity_in(0, a).unwrap().identity;
        let binding = Binding { bucket: 0, net: a, identity };
        assert!(binding.live(&server).is_some());
        assert!(Binding { bucket: 1, ..binding }.live(&server).is_none());
        let new = server.move_entity_to(0, a, 1, 1).unwrap();
        assert!(binding.live(&server).is_none());
        let moved = Binding { bucket: 1, net: new, ..binding };
        assert_eq!(moved.live(&server).unwrap().model, 1);

        assert!(server.delete_entity_in(1, new, 2));
        let new_entity = server.create_entity_in(1, net_kind::VEHICLE, 3, [0.0; 3], 0.0, crate::netid::REUSE_DELAY_US + 2).unwrap();
        assert_eq!(new_entity.index, new.index);
        assert_ne!(server.entity_in(1, new_entity).unwrap().identity, identity);
        // Even with an equal generation (wire IDs cycle), a replacement cannot inherit this script handle.
        assert!(Binding { net: new_entity, ..moved }.live(&server).is_none());
    }

    #[test]
    fn full_destination_leaves_the_old_binding_live() {
        let mut server = Server::new(crate::Config::default(), [0, 0, 0]);
        let a = server.create_entity_in(0, net_kind::VEHICLE, 1, [0.0; 3], 0.0, 0).unwrap();
        let binding = Binding { bucket: 0, net: a, identity: server.entity_in(0, a).unwrap().identity };
        for _ in 0..MAX_NET_ENTITIES {
            server.create_entity_in(1, net_kind::VEHICLE, 2, [0.0; 3], 0.0, 0).unwrap();
        }
        assert_eq!(server.move_entity_to(0, a, 1, 1), Err(net_refuse::WORLD_FULL));
        assert_eq!(binding.live(&server).unwrap().model, 1);
    }
}
