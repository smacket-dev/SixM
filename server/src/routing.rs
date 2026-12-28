//! SixM routing buckets. Only the root owns additional worlds. Each world runs
//! the existing session code with its own players, queues and simulation.
//! No routing identifier is accepted from the wire.

use super::{clean_name, netid, statebag, BagId, Config, Event, LogLine, Message, NetId, Packet, Player, RefuseReason, Server, SocketAddr, Value};
use revived_net::proto::{ChannelId, net_refuse, state_refuse, AMBIENT_POPULATION_OFF};
use super::ambient;

/// SixM v0.2: see [`revived_net::proto::netevent::AMBIENT_REMOVE_EVENT`].
pub use revived_net::proto::netevent::AMBIENT_REMOVE_EVENT;
use revived_net::statebag::BagFilter;
use std::collections::{BTreeMap, BTreeSet};

/// Names are a session organization tool. They are chosen by clients and do
/// not prove identity. Match the server's ASCII case-insensitive name checks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Assignments(BTreeMap<String, u8>);

impl Assignments {
    pub(crate) fn add(&mut self, key: &str, names: &str) -> Result<(), String> {
        let id = key
            .parse::<u8>()
            .ok()
            .filter(|id| (1..=15).contains(id))
            .ok_or("bucket id must be 1..15 (0 is the default world)")?;
        if self.0.values().any(|v| *v == id) {
            return Err(format!("bucket {id} already configured"));
        }
        for name in names.split(',').map(str::trim) {
            if name.is_empty() || clean_name(name) != name {
                return Err(format!(
                    "bucket {id} needs nonempty names up to {} bytes without control characters",
                    super::MAX_NAME
                ));
            }
            if self.0.insert(name.to_ascii_lowercase(), id).is_some() {
                return Err(format!("duplicate bucket assignment for {name:?}"));
            }
        }
        Ok(())
    }

    /// SixM v0.4: no names are assigned to buckets.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// SixM v0.2: whether bucket `id` has assigned players.
    pub fn has(&self, id: u8) -> bool {
        self.0.values().any(|v| *v == id)
    }

    pub fn bucket_for(&self, name: &str) -> u8 {
        self.0
            .get(&clean_name(name).to_ascii_lowercase())
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn worlds(&self, cfg: &Config, version: [u16; 3]) -> BTreeMap<u8, Server> {
        let ids: BTreeSet<_> = self.0.values().copied().collect();
        ids.into_iter().map(|id| (id, new_world(cfg, version, id))).collect()
    }
}

/// An empty world for bucket `id`, configured like the root.
fn new_world(cfg: &Config, version: [u16; 3], id: u8) -> Server {
    let local = Config {
        buckets: Assignments::default(),
        streaming: cfg.streaming_for(id), // SixM v0.2: the bucket's own radii
        bucket_streaming: Default::default(),
        ..cfg.clone()
    };
    let mut world = Server::new(local, version);
    world.bucket_id = id; // SixM v0.2: state bag changes name their bucket
    world
}

/// SixM v0.4: a routing bucket's entity lockdown (FiveM's `SetRoutingBucketEntityLockdownMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lockdown {
    /// Players' games may create network entities (the default).
    #[default]
    Inactive,
    /// Players' games may not create network entities. SixM's ambient population (NPCs and traffic synced
    /// from a host) still syncs: FiveM's relaxed mode only blocks entities scripts create.
    Relaxed,
    /// Players' games may not create network entities and their ambient population isn't synced.
    Strict,
}

impl Server {
    /// SixM v0.3: packets made outside a world's `handle` (deferral updates and verdicts), from every world.
    fn outbox_now(&mut self) -> Vec<(Packet, SocketAddr)> {
        let mut out = std::mem::take(&mut self.outbox);
        for w in self.buckets.values_mut() {
            out.append(&mut w.outbox);
        }
        out
    }

    pub(crate) fn worlds(&self) -> impl Iterator<Item = (u8, &Server)> {
        std::iter::once((0, self)).chain(self.buckets.iter().map(|(&id, world)| (id, world)))
    }

    /// Runs `f` on every world with its bucket, the root's first.
    pub(crate) fn each_world(&mut self, mut f: impl FnMut(u8, &mut Server)) {
        f(0, self);
        for (&id, w) in &mut self.buckets {
            f(id, w);
        }
    }

    pub(super) fn all_players(&self) -> impl Iterator<Item = &Player> {
        self.worlds().flat_map(|(_, world)| world.players.values())
    }

    /// SixM (protocol 27): the encrypted channels of every player and waiting join, and of players removed lately, who may
    /// have to hear their goodbye again.
    pub fn channels(&self) -> Vec<revived_net::proto::ChannelId> {
        let worlds = self.worlds().flat_map(|(_, w)| w.players.values().map(|p| p.conn.channel).chain(w.connecting.iter().map(|p| p.channel)));
        worlds.chain(self.removed.iter().map(|r| r.bye.header.channel)).collect()
    }

    /// Per-world membership for the operator. Never included in discovery replies.
    pub fn bucket_rosters(&self) -> impl Iterator<Item = (u8, Vec<(u8, &str)>)> {
        self.worlds().map(|(id, world)| {
            (
                id,
                world
                    .players
                    .values()
                    .map(|p| (p.id, p.name.as_str()))
                    .collect(),
            )
        })
    }

    /// Route a datagram to exactly one world. Only Hello can select a world.
    /// A live endpoint cannot change worlds via a delayed or renamed Hello.
    pub fn handle(
        &mut self,
        p: Packet,
        from: SocketAddr,
        now_us: u64,
    ) -> Vec<(Packet, SocketAddr)> {
        self.clock_us = self.clock_us.max(now_us); // SixM v0.2 (protocol 7)
        // A proof or a newly vacant slot can arrive between ticks. Expire old waits first.
        if self.worlds().any(|(_, w)| !w.connecting.is_empty()) {
            self.expire_connecting(now_us);
        }
        if let Some(bye) = self.goodbye_again(&p, from, now_us) {
            return vec![bye];
        }
        let channel = p.header.channel;
        let mut out = self.route(p, from, now_us);
        // SixM (protocol 27): an answer to a packet outside a session goes back on the channel it came in on.
        for (q, _) in out.iter_mut().filter(|(q, to)| *to == from && q.header.channel == ChannelId::default()) {
            q.header.channel = channel;
        }
        out.extend(self.run_queue(now_us)); // SixM v0.3: a join that just passed may go straight in
        self.dispatch_state_changes(); // SixM v0.2
        out
    }

    fn route(
        &mut self,
        p: Packet,
        from: SocketAddr,
        now_us: u64,
    ) -> Vec<(Packet, SocketAddr)> {
        if self.buckets.is_empty() {
            return self.handle_local(p, from, now_us, &[]);
        }
        let current = self
            .worlds()
            .find(|(_, w)| w.by_addr.contains_key(&from) || w.is_connecting(from)) // SixM v0.3: or waiting to join
            .map(|(id, _)| id);
        let mut reserved = Vec::new();
        let mut proof = None;
        let target = if let Message::Hello { name, .. } = &p.msg {
            // A generated playerN name could collide with a configured assignment.
            if clean_name(name).is_empty() && !self.cfg.buckets.is_empty() {
                return vec![self.refuse(
                    from,
                    RefuseReason::NameTaken,
                    "choose a player name to join this server".into(),
                )];
            }
            let mut target = self.cfg.buckets.bucket_for(name);
            // SixM v0.4: a player a script moved stays in that world when its Hello is resent.
            if let Some(cur) = current.filter(|&c| self.worlds().any(|(id, w)| id == c && w.by_addr.get(&from).is_some_and(|p| w.players[p].placed))) {
                target = cur;
            }
            if current.is_some_and(|id| id != target) {
                return vec![self.refuse(
                    from,
                    RefuseReason::NameTaken,
                    "disconnect before switching worlds".into(),
                )];
            }
            for (_, world) in self.worlds().filter(|(id, _)| *id != target) {
                reserved.extend(world.players.keys().copied());
            }
            target
        } else if let Message::AuthProof { key, nonce, .. } = &p.msg {
            // SixM v0.3: the proof goes to the world that challenged this address (or that it is in).
            // One it refused lately hears the refusal again there (the first may have been lost).
            let knows = |w: &Server| w.auth_pending.iter().any(|a| a.addr == from) || w.auth_refused.iter().any(|r| r.0 == from && r.1 == *nonce);
            let Some(target) = current.or_else(|| self.worlds().find(|(_, w)| knows(w)).map(|(id, _)| id)) else {
                return Vec::new();
            };
            // One identity plays once on the whole server, not once per world. SixM: one that went quiet in another world
            // (a script moved it there) comes back here; its old self goes below, once this world took the proof.
            let pending = self.world(target).and_then(|w| w.auth_pending.iter().find(|a| a.addr == from)).map(|a| (a.issued_us, clean_name(&a.name)));
            let others = || self.worlds().filter(|(id, _)| *id != target).map(|(_, w)| w);
            if pending.as_ref().is_some_and(|(issued, _)| others().any(|w| w.old_self_leaving(*issued, from, key, now_us))) {
                return Vec::new();
            }
            let heard = |p: &Player| now_us.saturating_sub(p.last_heard_us) < super::TAKEOVER_SILENT_US;
            if others().any(|w| w.players.values().any(|p| p.key == *key && heard(p))) {
                return vec![self.refuse(from, RefuseReason::Identity, "this identity is already playing on this server".into())];
            }
            // SixM v0.4: names are unique on the whole server, now that scripts move players between worlds. Asked here and
            // not at the Hello, which doesn't tell a player coming back from someone else with the name.
            if let Some((_, name)) = pending.filter(|(_, n)| !n.is_empty()) {
                if others().any(|w| w.players.values().any(|p| p.key != *key && p.name.eq_ignore_ascii_case(&name))) {
                    return vec![self.refuse(from, RefuseReason::NameTaken, format!("the name {name:?} is taken"))];
                }
            }
            proof = Some(*key);
            for (_, world) in self.worlds().filter(|(id, _)| *id != target) {
                reserved.extend(world.players.keys().copied());
            }
            target
        } else if let Some(id) = current {
            id
        } else {
            return Vec::new();
        };
        if target == 0 {
            let out = self.handle_local(p, from, now_us, &reserved);
            self.old_selves_leave(target, from, proof, now_us);
            return out;
        }
        let world = self.buckets.get_mut(&target).expect("configured bucket");
        let out = world.handle_local(p, from, now_us, &reserved);
        self.log.append(&mut world.log);
        self.commands.append(&mut world.commands); // SixM v0.4
        self.dropped_events += std::mem::take(&mut world.dropped_events);
        self.old_selves_leave(target, from, proof, now_us);
        out
    }

    /// SixM: world `target` took the proof of `key` from `from`: the same player's old self in another world makes room.
    fn old_selves_leave(&mut self, target: u8, from: SocketAddr, key: Option<[u8; 32]>, now_us: u64) {
        let Some(key) = key else { return };
        let taken = |w: &Server| w.by_addr.get(&from).is_some_and(|id| w.players[id].key == key) || w.connecting.iter().any(|p| p.addr == from && p.key == key);
        if !self.world(target).is_some_and(taken) {
            return;
        }
        let old: Vec<(u8, u8)> = self.worlds().filter(|(w, _)| *w != target).flat_map(|(w, s)| s.players.values().filter(|p| p.key == key).map(move |p| (w, p.id))).collect();
        for (bucket, id) in old {
            let world = self.world_mut(bucket);
            world.remove(id, "restarted (same identity)", now_us);
            let log = std::mem::take(&mut world.log);
            self.log.extend(log);
        }
    }

    /// Advance every world with the same server clock, including empty worlds
    /// whose object histories will be replayed to future joiners.
    pub fn tick(&mut self, now_us: u64) -> Vec<(Packet, SocketAddr)> {
        let mut out = std::mem::take(&mut self.outbox); // SixM v0.5: kicks
        self.clock_us = self.clock_us.max(now_us); // SixM v0.2 (protocol 7)
        self.removed.retain(|r| now_us.saturating_sub(r.at_us) < super::REMOVED_US);
        self.voice_membership_changes(); // SixM v0.3 (protocol 9): server channel changes drain first
        self.tidy_latent(now_us); // SixM v0.4 (protocol 21)
        self.send_convar_changes(now_us); // SixM v0.4 (protocol 28)
        out.extend(self.tick_local(now_us));
        for world in self.buckets.values_mut() {
            out.extend(world.tick_local(now_us));
            self.log.append(&mut world.log);
        }
        // SixM v0.3: joins that left or ran out of time, then slots freed this tick go to the queue.
        self.expire_connecting(now_us);
        out.extend(self.run_queue(now_us));
        out.append(&mut self.outbox_now());
        self.dispatch_state_changes(); // SixM v0.2
        out
    }

    // SixM v0.2: state bags (docs/protocol.md "State bags"). The scripting runtime's GlobalState,
    // Player(id).state and Entity(net).state land here.

    /// Sets (with `None` removes) `key` of `bag`, as the server: replicated to the bag's world (`GlobalState` to
    /// every world) unless `replicated` is false. `bucket` names the world of an entity bag; the global bag and
    /// player bags find their own. Returns the change's revision, or a [`state_refuse`] code (an unknown bag, a
    /// key or value out of limits, a full bag).
    pub fn set_state(&mut self, bucket: u8, bag: BagId, key: &str, value: Option<Value>, replicated: bool) -> Result<u64, u8> {
        let r = match bag {
            BagId::Global => {
                let rev = self.state.next_rev();
                let r = self.apply_state(bag, key, value.clone(), replicated, Some(rev), 0);
                if r.is_ok() {
                    // Every world holds the same copy under the root's revision; handlers hear it once.
                    for world in self.buckets.values_mut() {
                        let _ = world.apply_state(bag, key, value.clone(), replicated, Some(rev), 0);
                        world.state.changes.clear();
                    }
                }
                r
            }
            BagId::Player(id) => match self.world_of(id) {
                Some(0) => self.apply_state(bag, key, value, replicated, None, 0),
                Some(b) => self.buckets.get_mut(&b).expect("world of a player").apply_state(bag, key, value, replicated, None, 0),
                None => Err(state_refuse::UNKNOWN_BAG),
            },
            BagId::Entity(_) => match bucket {
                0 => self.apply_state(bag, key, value, replicated, None, 0),
                b => match self.buckets.get_mut(&b) {
                    Some(w) => w.apply_state(bag, key, value, replicated, None, 0),
                    None => Err(state_refuse::UNKNOWN_BAG),
                },
            },
        };
        self.dispatch_state_changes();
        r
    }

    /// The server's value of `key` in `bag` (local-only values included). `bucket` as in [`Server::set_state`].
    pub fn state(&self, bucket: u8, bag: BagId, key: &str) -> Option<&statebag::Entry> {
        let world = match bag {
            BagId::Global => 0,
            BagId::Player(id) => self.world_of(id)?,
            BagId::Entity(_) => bucket,
        };
        self.worlds().find(|(id, _)| *id == world)?.1.state.get(bag, key)
    }

    /// The world (bucket) player `id` is in.
    pub fn world_of(&self, id: u8) -> Option<u8> {
        self.worlds().find(|(_, w)| w.players.contains_key(&id)).map(|(b, _)| b)
    }

    /// FiveM's `AddStateBagChangeHandler` on the server: `handler` runs after every accepted change, from the
    /// server or a client, in any world, whose key is `key` (None: any) and whose bag `bag` matches (None: any).
    /// Handlers run after the change is applied and queued, outside the server's borrow: a handler that needs to
    /// set state queues it for the caller. Returns a cookie for [`Server::remove_state_handler`].
    pub fn add_state_handler(&mut self, key: Option<&str>, bag: Option<BagFilter>, handler: impl FnMut(&statebag::StateChange) + Send + 'static) -> u32 {
        self.state_cookie += 1;
        self.state_handlers.push((self.state_cookie, key.map(str::to_owned), bag, Box::new(handler)));
        self.state_cookie
    }

    pub fn remove_state_handler(&mut self, cookie: u32) -> bool {
        let n = self.state_handlers.len();
        self.state_handlers.retain(|(c, ..)| *c != cookie);
        n != self.state_handlers.len()
    }

    fn dispatch_state_changes(&mut self) {
        let mut changes = std::mem::take(&mut self.state.changes);
        for world in self.buckets.values_mut() {
            changes.append(&mut world.state.changes);
        }
        for c in &changes {
            for (_, key, bag, f) in &mut self.state_handlers {
                let bag_ok = match bag {
                    None => true,
                    Some(BagFilter::Exactly(b)) => *b == c.bag,
                    Some(BagFilter::AnyPlayer) => matches!(c.bag, BagId::Player(_)),
                    Some(BagFilter::AnyEntity) => matches!(c.bag, BagId::Entity(_)),
                };
                if bag_ok && key.as_deref().is_none_or(|k| k == c.key) {
                    f(c);
                }
            }
        }
    }
}

// SixM v0.4: what server scripts do to entities and routing buckets (FiveM's server natives, through
// scripting.rs). Buckets 1..=255 that no configuration names are made the first time a script uses them.
impl Server {
    pub(crate) fn world(&self, bucket: u8) -> Option<&Server> {
        if bucket == 0 {
            Some(self)
        } else {
            self.buckets.get(&bucket)
        }
    }

    /// The world of `bucket`, made empty (configured like the root, with the global state bag) if needed.
    pub(crate) fn world_mut(&mut self, bucket: u8) -> &mut Server {
        if bucket == 0 {
            return self;
        }
        if !self.buckets.contains_key(&bucket) {
            let mut w = new_world(&self.cfg, self.version, bucket);
            w.deferrals = self.deferrals; // SixM v0.3
            w.admissions_paused = self.admissions_paused;
            w.script_commands = self.script_commands.clone();
            w.voice_channels = self.voice_channels.clone(); // SixM v0.3
            // SixM v0.4: its players' downloads and restarted games need these too.
            w.client_files = self.client_files.clone();
            w.client_convars = self.client_convars.clone();
            w.chat_to_scripts = self.chat_to_scripts; // SixM v0.4: stock chat
            w.limits = self.limits.clone();
            w.script_gate = self.script_gate; // SixM v0.2: its hits and pickups wait for scripts too
            let global: Vec<(String, statebag::Entry)> = self.state.keys(BagId::Global).map(|(k, e)| (k.to_owned(), e.clone())).collect();
            for (k, e) in global {
                let _ = w.apply_state(BagId::Global, &k, Some(e.value), e.replicated, Some(e.rev), 0);
            }
            w.state.changes.clear();
            self.buckets.insert(bucket, w);
        }
        self.buckets.get_mut(&bucket).expect("just made")
    }

    /// The entity `net` of `bucket`'s world.
    pub fn entity_in(&self, bucket: u8, net: NetId) -> Option<&netid::NetEntity> {
        self.world(bucket)?.net.get(net)
    }

    /// A server script's entity: made in `bucket`, owned like [`Server::create_entity`], facing `heading`
    /// degrees. Errors with a [`net_refuse`] code.
    pub fn create_entity_in(&mut self, bucket: u8, kind: u8, model: u32, pos: [f64; 3], heading: f32, now_us: u64) -> Result<NetId, u8> {
        let w = self.world_mut(bucket);
        let net = w.create_entity(kind, model, pos, now_us)?;
        if heading != 0.0 {
            w.net.server_move(net, None, Some(heading.to_radians()), now_us);
        }
        Ok(net)
    }

    /// Every value in the state bag `bag` of `bucket`'s world.
    pub fn bag_in(&self, bucket: u8, bag: BagId) -> impl Iterator<Item = (&str, &statebag::Entry)> {
        self.world(bucket).into_iter().flat_map(move |w| w.state.keys(bag))
    }

    /// Every entity of `bucket`'s world.
    pub fn entities_in(&self, bucket: u8) -> impl Iterator<Item = &netid::NetEntity> {
        self.world(bucket).into_iter().flat_map(|w| w.net.entities())
    }

    /// A script's saved entity as [`crate::saved_entities`] stored it, made again. Its state is news to the server's
    /// handlers. Errors like [`Server::create_entity_in`].
    pub(crate) fn restore_entity(&mut self, e: crate::saved_entities::SavedEntity, now_us: u64) -> Result<NetId, u8> {
        let net = self.create_entity_in(e.bucket, e.kind, e.model, e.pos, e.heading, now_us)?;
        let w = self.world_mut(e.bucket);
        if let Some(class) = e.class {
            let _ = w.net.set_vehicle(0, net, 0, netid::VehicleInfo { class, ext: Default::default(), engine: NetId::NONE });
        }
        w.net.bring_car(net, e.sheet);
        for (key, s) in e.state {
            if w.apply_state(BagId::Entity(net), &key, Some(s.value), s.replicated, None, 0).is_ok() {
                w.state.keep_writer(BagId::Entity(net), &key, s.by_client);
            }
        }
        self.dispatch_state_changes();
        Ok(net)
    }

    pub fn delete_entity_in(&mut self, bucket: u8, net: NetId, now_us: u64) -> bool {
        self.world(bucket).is_some() && self.world_mut(bucket).delete_entity(net, now_us)
    }

    /// `SetEntityCoords` / `SetEntityHeading` (degrees): see [`netid::Registry::server_move`].
    pub fn move_entity_in(&mut self, bucket: u8, net: NetId, pos: Option<[f64; 3]>, heading: Option<f32>, now_us: u64) -> bool {
        self.world(bucket).is_some() && self.world_mut(bucket).net.server_move(net, pos, heading.map(f32::to_radians), now_us)
    }

    /// `SetEntityRoutingBucket`: the entity leaves `from`'s world (its players see it deleted) and is made in
    /// `to`'s with the same kind, model, place, heading and orphan mode, and its state bag. Every world numbers its
    /// own entities, so it gets a new network ID there (FiveM keeps the ID). Errors with a [`net_refuse`] code
    /// (`BAD_VALUE` for an unknown entity), leaving the entity where it was.
    pub fn move_entity_to(&mut self, from: u8, net: NetId, to: u8, now_us: u64) -> Result<NetId, u8> {
        let e = self.entity_in(from, net).ok_or(net_refuse::BAD_VALUE)?.clone();
        if from == to {
            return Ok(net);
        }
        let bag: Vec<(String, statebag::Entry)> =
            self.world(from).map(|w| w.state.keys(BagId::Entity(net)).map(|(k, e)| (k.to_owned(), e.clone())).collect()).unwrap_or_default();
        let dst = self.world_mut(to);
        let new = dst.create_entity(e.kind, e.model, e.pos, now_us)?;
        dst.net.inherit_identity(new, e.identity);
        if let Some(n) = dst.net.get(new).map(|n| n.id) {
            if let Some((_, w)) = e.state {
                dst.net.server_move(n, None, Some(netid::quat_yaw(w.rot)), now_us);
            }
            dst.net.set_orphan(n, e.orphan);
            // SixM v0.2 (protocol 11): its class state goes with it; a train link names the old world's ids, so
            // it is dropped (scripts move a train's carriages and link them again).
            if let Some(v) = e.vehicle {
                let _ = dst.net.set_vehicle(0, n, 0, netid::VehicleInfo { engine: NetId::NONE, ..v });
            }
            // SixM v0.2 (protocol 38): and its damage, parts and plate.
            if let Some(sheet) = e.sheet() {
                dst.net.bring_car(n, sheet.clone());
            }
        }
        dst.bring_bag(BagId::Entity(new), bag);
        self.world_mut(from).delete_entity(net, now_us);
        Ok(new)
    }

    /// A server script's animation, scenario or attachment on an entity or player of `bucket`. False: refused.
    pub fn script_anim(&mut self, bucket: u8, ev: Event, now_us: u64) -> bool {
        self.world(bucket).is_some() && self.world_mut(bucket).anim_from_script(ev, now_us)
    }

    /// SixM v0.2 (protocol 11): a script sets vehicle `net`'s class state in `bucket` ([`netid::Registry::set_vehicle`]).
    pub fn set_vehicle_in(&mut self, bucket: u8, net: NetId, info: netid::VehicleInfo) -> bool {
        self.world(bucket).is_some() && self.world_mut(bucket).set_vehicle_info(net, info)
    }

    /// SixM v0.2 (protocol 38): a script changes vehicle `net` of `bucket` ([`netid::Registry::edit_car`]).
    pub fn edit_car(&mut self, bucket: u8, net: NetId, edit: crate::cars::CarEdit) -> bool {
        self.world(bucket).is_some() && self.world_mut(bucket).edit_vehicle(net, edit)
    }

    /// `SetRoutingBucketEntityLockdownMode`.
    pub fn set_lockdown(&mut self, bucket: u8, mode: Lockdown) {
        self.world_mut(bucket).lockdown = mode;
    }

    pub fn lockdown(&self, bucket: u8) -> Lockdown {
        self.world(bucket).map_or(Lockdown::default(), |w| w.lockdown)
    }

    /// SixM v0.2: FiveM's `SetRoutingBucketPopulationEnabled`. Off: every player in the bucket (and every one who
    /// joins it later) is told [`AMBIENT_POPULATION_OFF`], so its game stops making NPCs and traffic and clears its
    /// own near it, the bucket's ambient sync drops what it held and takes no reports, and who hosts where stays
    /// in the books. On again: every player hears its real ambient source (0: its game runs its own population).
    /// Other buckets are untouched. Returns false when the bucket already was so.
    pub fn set_population(&mut self, bucket: u8, enabled: bool) -> bool {
        let w = self.world_mut(bucket);
        if w.population == enabled {
            return false;
        }
        w.population = enabled;
        if !enabled {
            w.ambient.clear_entities();
        }
        let ids: Vec<u8> = w.players.keys().copied().collect();
        for id in ids {
            let host = if enabled { w.ambient.source_of(id) } else { AMBIENT_POPULATION_OFF };
            let following = enabled && !w.cfg.scoped_sync && host != 0 && host != id;
            let outfits = if following { w.ambient.outfits_for_joiner(host) } else { Vec::new() };
            let looks = if following { w.ambient.looks_for_joiner(host) } else { Vec::new() };
            if let Some(p) = w.players.get_mut(&id) {
                p.conn.send_event(Event::AmbientHost { id: host });
                p.scope.clear_appearances();
                p.backlog.retain(|e| !crate::names_ambient(e));
                p.backlog.extend(outfits.into_iter().map(|(key, items)| Event::AmbientOutfit { key, items }));
                p.backlog.extend(looks.into_iter().map(|(key, items)| Event::VehicleLook { id: 0, key, items }));
            }
        }
        self.log.push(LogLine::Population { bucket, enabled });
        true
    }

    /// SixM v0.2: ambient sync counters over every world.
    pub fn ambient_stats(&self) -> ambient::AmbientStats {
        let mut s = self.ambient.stats;
        for w in self.buckets.values() {
            s.add(&w.ambient.stats);
        }
        s
    }

    /// SixM v0.2: whether bucket `bucket`'s population is on (`SetRoutingBucketPopulationEnabled`).
    pub fn population(&self, bucket: u8) -> bool {
        self.world(bucket).is_none_or(|w| w.population)
    }

    /// SixM v0.2: while on, new ambient entities in every world wait for `entityCreating` handlers
    /// ([`Server::take_ambient_creating`], [`Server::resolve_ambient_creating`]). Off: relayed as reported.
    pub fn set_ambient_gate(&mut self, on: bool) {
        self.ambient.set_gate(on);
        for w in self.buckets.values_mut() {
            w.ambient.set_gate(on);
        }
    }

    /// SixM v0.2: new ambient entities waiting for `entityCreating` handlers, with their bucket, in every world.
    pub fn take_ambient_creating(&mut self) -> Vec<(u8, ambient::Creating)> {
        let root = self.bucket_id;
        let mut out: Vec<(u8, ambient::Creating)> = self.ambient.take_creating().into_iter().map(|c| (root, c)).collect();
        for (b, w) in self.buckets.iter_mut() {
            out.extend(w.ambient.take_creating().into_iter().map(|c| (*b, c)));
        }
        out
    }

    /// SixM v0.2: what `entityCreating` handlers decided for `c` in `bucket`. A canceled entity is never relayed,
    /// and its host's game is asked to delete it ([`AMBIENT_REMOVE_EVENT`]: its kind and key).
    pub fn resolve_ambient_creating(&mut self, bucket: u8, c: &ambient::Creating, canceled: bool) {
        let w = if bucket == self.bucket_id { &mut *self } else if let Some(w) = self.buckets.get_mut(&bucket) { w } else { return };
        if !w.ambient.resolve(c, canceled) {
            return;
        }
        let payload = revived_net::proto::netevent::pack(&[
            revived_net::proto::netevent::Arg::Int(i64::from(c.entity.kind as u8)),
            revived_net::proto::netevent::Arg::Int(i64::from(c.entity.key)),
        ]);
        let _ = self.trigger_client_event(crate::netevent::EventTarget::Player(c.host), AMBIENT_REMOVE_EVENT, &payload);
    }

    /// Player `id`'s routing bucket, newest place (if its game sent one) and heading in degrees.
    pub fn player_place(&self, id: u8) -> Option<(u8, Option<[f64; 3]>, f32)> {
        let b = self.world_of(id)?;
        let p = &self.world(b)?.players[&id];
        Some((b, p.state.map(|(_, s)| s.pos), p.state.map_or(0.0, |(_, s)| s.heading.to_degrees().rem_euclid(360.0))))
    }

    /// Server receipt metadata, not proof of a player's physical place. A previous
    /// transport session or bucket visit cannot provide this epoch's position.
    pub fn player_observation(&self, id: u8, now_us: u64) -> Option<(u8, u64, Option<([f64; 3], u64, u64, u64)>)> {
        let bucket = self.world_of(id)?;
        let p = self.world(bucket)?.players.get(&id)?;
        let sample = p.state.filter(|_| p.position_receipts > 0)
            .map(|(at, state)| (state.pos, now_us.saturating_sub(at), p.position_receipts, at));
        Some((bucket, p.position_epoch, sample))
    }

    /// `SetPlayerRoutingBucket`: player `id` leaves its world and joins `to`'s on the same connection. The
    /// players it leaves see it leave; it sees them leave and that world's entities deleted, then joins `to` like
    /// a new player (others see it join; it gets their outfits, the world's objects, entities and state bags). Its
    /// entities stay behind (they migrate or are cleaned up by their orphan mode); its player state bag goes
    /// with it. False if it is unknown or already there.
    pub fn set_player_bucket(&mut self, id: u8, to: u8, now_us: u64) -> bool {
        let Some(from) = self.world_of(id) else { return false };
        if from == to {
            return false;
        }
        let (mut p, bag) = self.world_mut(from).detach_player(id, now_us).expect("world_of found it");
        if from != 0 {
            let lines = std::mem::take(&mut self.world_mut(from).log);
            self.log.extend(lines); // SixM: scripts hear that it left their scopes before that it moved
        }
        p.placed = true;
        p.position_epoch = super::next_position_epoch();
        p.position_receipts = 0;
        self.world_mut(to).attach_player(p, bag, now_us);
        self.log.push(LogLine::Moved { id, from, to });
        true
    }

    /// Takes player `id` out of this world without a Leave in the log (it stays on the server).
    fn detach_player(&mut self, id: u8, now_us: u64) -> Option<(Player, Vec<(String, statebag::Entry)>)> {
        // Everything the player knows of this world goes, as if the world had emptied.
        let entities: Vec<NetId> = self.known_entities(id).unwrap_or_else(|| self.net.entities().map(|e| e.id).collect());
        // SixM v0.3 (protocol 9): nobody here keeps its voice, and it keeps none of this world's.
        self.voice_end_speaker(id);
        self.voice_end_listener(id);
        // SixM v0.2 (protocol 15): its sounds end here, and it stops hearing this world's.
        self.sounds_player_leaves(id, true);
        self.leaves_scopes(id);
        let mut p = self.players.remove(&id)?;
        self.by_addr.remove(&p.addr);
        // SixM v0.2 (protocol 18): its fires and looped effects end here, and it forgets this world's.
        self.effects_left(id, Some(&mut p.conn));
        for other in self.players.values_mut() {
            other.scope.forget(id);
            other.backlog.retain(|ev| !matches!(ev, Event::StateSet { bag: BagId::Player(b), .. } if *b == id) && !crate::anims::about(ev, |e| e.player() == Some(id)));
        }
        self.pvp.leave(&p.name, now_us);
        self.broadcast(Event::Leave { id }, None);
        let bag: Vec<(String, statebag::Entry)> = self.state.keys(BagId::Player(id)).map(|(k, e)| (k.to_owned(), e.clone())).collect();
        self.state.remove_bag(BagId::Player(id));
        let changed = self.ambient.remove(id);
        self.tell_sources(&changed);
        p.anims_carry = self.anim_take_player(id, now_us); // SixM v0.2 (protocol 13)
        let places: Vec<(u8, Option<[f64; 3]>)> = self.players.values().map(|o| (o.id, o.state.map(|(_, s)| s.pos))).collect();
        self.release_unwatched(id); // SixM
        let changes = self.net.player_left(id, &places, now_us);
        self.net_changes(&changes);
        p.forget_entities();
        p.backlog.clear(); // about this world, and not sent yet
        p.pvp_known.clear();
        p.orders_leave(); // SixM v0.4 (protocol 31): before the NetDeletes, and the next world's NetSpawns
        p.flying = None; // SixM v0.2 (protocol 25): its aircraft stayed behind
        // SixM v0.2 (protocol 12): it undoes this bucket's IPLs, entity sets and doors before the next bucket's.
        p.conn.send_event(Event::MapReset);
        self.map_stats.resets += 1;
        for other in self.players.keys() {
            p.scope.forget(*other);
            p.conn.send_event(Event::Leave { id: *other });
        }
        for net in entities {
            p.conn.send_event(Event::NetDelete { net });
        }
        Some((p, bag))
    }

    /// Puts player `p` (from another world) into this one, as [`Server::admit`] does a new player.
    fn attach_player(&mut self, mut p: Player, bag: Vec<(String, statebag::Entry)>, now_us: u64) {
        let id = p.id;
        if let Some((prev, next, blend)) = self.weather_now {
            p.conn.send_event(Event::WorldWeather { prev, next, blend });
        }
        if self.cfg.ambient {
            // Appearance keys and revisions belong to the destination world's host.
            // Reusing the departing world's cache can suppress its first settled look.
            p.scope.clear_appearances();
            for (q, source) in self.ambient.join(id) {
                self.log.push(LogLine::AmbientSource { id: q, source });
            }
        }
        for other in self.players.values() {
            p.conn.send_event(Event::Join { id: other.id, name: other.name.clone() });
        }
        // SixM v0.2: the source of the world it left (or that world's population being off) doesn't hold here:
        // say "no host" first; queue_outfits names this world's source, if it has one.
        p.conn.send_event(Event::AmbientHost { id: 0 });
        let mut backlog = self.queue_outfits(&mut p.conn, id);
        self.prepend_objects(&mut backlog);
        self.prepend_map(&mut backlog); // SixM v0.2 (protocol 12)
        backlog.extend(self.net_backlog());
        backlog.extend(self.state_backlog());
        backlog.extend(self.anim_backlog(now_us)); // SixM v0.2 (protocol 13)
        backlog.extend(self.pickup_backlog()); // SixM v0.2 (protocol 26)
        p.backlog = backlog;
        p.settling = crate::Settling::Sending(p.backlog.len());
        p.refresh = (0, 0);
        let carried = std::mem::take(&mut p.anims_carry);
        p.roster = self.roster_for(id);
        self.broadcast(Event::Join { id, name: p.name.clone() }, None);
        // SixM v0.2 (protocol 25): what it carries on its back, after the Join that names it.
        if let Some(ev) = p.back_event() {
            self.broadcast(ev, None);
        }
        p.dress.show(); // SixM v0.4 (protocol 35): and its outfit
        let name = p.name.clone();
        self.by_addr.insert(p.addr, id);
        self.players.insert(id, p);
        self.health_roster(id); // SixM v0.2 (protocol 7): who is hurt or dead here, and how it is
        self.effects_roster(id); // SixM v0.2 (protocol 18)
        self.stance_bring(id); // SixM v0.2 (protocol 24)
        self.own_car_bring(id); // SixM v0.2 (protocol 38)
        self.wanted_joiner(id); // SixM v0.2 (protocol 17): this bucket's wanted rules; its level, capped here
        self.bring_bag(BagId::Player(id), bag);
        self.adopt_orphans(id);
        self.pvp.join(&name, now_us);
        self.anim_bring_player(id, carried, now_us); // SixM v0.2 (protocol 13): its ped's animation and props
    }
}
