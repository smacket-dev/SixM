//! SixM's server-side Lua 5.4 runtime for resources.
//!
//! [`LuaRuntime`] implements [`sixm_resources::Runtime`]: the resource manager decides the order,
//! this runtime loads a resource's `shared_scripts` and then its `server_scripts`, and releases
//! everything the resource made when it stops. The script engine (sandbox, budgets, threads, events,
//! exports, state bags) is [`sixm_lua_core`], shared with the client; this crate adds what only the
//! server has: players, `TriggerClientEvent`, `playerJoining` and `playerDropped`. The script API
//! follows FiveM's public [scripting manual](https://docs.fivem.net/docs/scripting-manual/) and
//! [Lua server function list](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/server-functions/);
//! it was written from those pages only. See `docs/sixm/scripting.md` for what is supported.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;
use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, MultiValue, Table, Value};
use sixm_lua_core::{latent, script_error as lua_err, ConnectingAction, ConnectingEffect, Engine, Extension, FuncRef, ResHandle, Side};
use sixm_resources::{PreparedRestartSources, Resource, RestartSourceBudget, Runtime, ScriptKind};

pub use sixm_lua_core::latent::Progress as LatentProgress;
pub use sixm_lua_core::budget::{self, Action as LimitAction, Budget, BudgetChange, LimitNotice, Overuse};
use sixm_lua_core::files::FileAccess;
pub use sixm_lua_core::{NetArgsError, NetOut};
pub use sixm_lua_core::{kvp, Bag, ConsoleCall, ConvarKind, INTERNAL_EVENT_PREFIX, KvpLimits, KvpValue, Limits, LogLine, QueuedStateWrite, ResourceStats, RuntimeMeasurement, RuntimeUsage, ScriptValue, StateWrite, KVP_FLUSH_MS, MAX_DEPTH, MAX_ENTRIES, MAX_NESTING};

mod db;
mod http;
mod voice; // SixM v0.3: voice channels and mute (protocol 9)
mod world;

pub use voice::VoiceHost;

pub use db::CONVAR as DATABASE_CONVAR;
pub use http::{describe as describe_http_policy, CONVAR_ALLOWED as HTTP_CONVAR_ALLOWED, CONVAR_PRIVATE as HTTP_CONVAR_PRIVATE};
pub use sixm_http::{Incoming as HttpIncoming, Policy as HttpPolicy, Reply as HttpReply};

pub use world::{hash_key, AnimTarget, CombatInfo, ControlInfo, EntityInfo, Lockdown, MapChange, PickupChange, PickupReward, PickupSpec, PlayerInfo, VehicleView, WantedRules, WeaponOp, WorldOp, MAX_EXEMPT_MS, MAX_FIRE_CHILDREN, MAX_FIRE_RADIUS, MAX_SAVED, MAX_SAVED_KEY, MAX_SAVED_PER_RESOURCE};

/// The server's Lua: what only server scripts have, then the entity, player and bucket natives (world.rs).
const SERVER_PRELUDE: &str = concat!(include_str!("server.lua"), "\n", include_str!("natives.lua"), "\n", include_str!("../../sixm-lua-core/src/cars.lua"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientEventTarget {
    All,
    Player(u8),
    Bucket(u8),
}

/// SixM v0.4 (protocol 21): how to send a latent event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Latent {
    /// Its id among this server's latent events.
    pub id: u32,
    /// Payload bytes a second to each player; 0: as fast as the connection allows.
    pub bps: u32,
}

/// Latent events server scripts may have on their way at once, and their payload bytes together.
pub const MAX_LATENT_EVENTS: usize = 256;
pub const MAX_LATENT_BYTES: usize = 64 << 20;

/// A server script event for the host to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientEvent {
    pub resource: String,
    pub target: ClientEventTarget,
    pub name: String,
    /// The arguments, packed (`revived_proto::netevent::pack`); never over `MAX_EVENT_PAYLOAD`
    /// (`MAX_LATENT_PAYLOAD` for a latent event).
    pub payload: Vec<u8>,
    /// SixM v0.4: a `TriggerLatentClientEvent`.
    pub latent: Option<Latent>,
    /// SixM v0.4 (protocol 33): the functions in the arguments. Goes to [`LuaRuntime::net_sent`] with who got the event.
    pub out: NetOut,
}

/// SixM v0.3 (protocol 8): what scripts decided about a connecting player, for the host to apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectOutcome {
    /// `deferrals.update`: progress the player sees, in place of any card.
    Update { temp: u32, text: String },
    /// `deferrals.presentCard`: an Adaptive Card as JSON, and its words for players whose game can't draw it. Answers go to
    /// [`LuaRuntime::card_answered`] with the number of the card, which counts this join's cards from 1.
    Card { temp: u32, json: String, text: String },
    /// Every resource that deferred called `done()` (or none deferred and nobody canceled): `Ok`; a `done(reason)`,
    /// `CancelEvent`, a script error or a stopped resource: `Err(reason)`.
    Done { temp: u32, verdict: Result<(), String> },
}

/// A join scripts are checking.
#[derive(Default)]
struct Connect {
    /// The actual pending connection's identity, independent of its numeric temporary ID.
    lifetime: Rc<()>,
    name: String,
    identifiers: Vec<String>,
    /// Resources that called `deferrals.defer()` and not yet `done()`.
    deferring: std::collections::BTreeSet<String>,
    /// The `playerConnecting` handlers have all returned (or yielded).
    dispatched: bool,
    decided: bool,
    kick_reason: Option<String>,
    /// SixM (protocol 39): how many cards were shown, and the last one's callback and its resource while it is shown.
    cards: u32,
    card_cb: Option<(String, FuncRef)>,
    handover: Vec<(ScriptValue, ScriptValue)>,
}

/// Most bytes of handover data one join may carry (copied values, roughly).
pub const MAX_HANDOVER: usize = 16 * 1024;

/// What only the server's scripts reach.
#[derive(Default)]
struct ServerSide {
    /// SixM v0.3: joins scripts are checking, by temporary id, and what they decided.
    connecting: RefCell<BTreeMap<u32, Connect>>,
    connect_out: RefCell<Vec<ConnectOutcome>>,
    /// SixM v0.3: `deferrals.handover` data of joined players.
    handovers: RefCell<BTreeMap<u8, Vec<(ScriptValue, ScriptValue)>>>,
    /// Players that joined since [`LuaRuntime::take_joined`].
    joined: RefCell<Vec<u8>>,
    players: RefCell<BTreeMap<u8, String>>,
    /// When each of them joined (`GetPlayerTimeOnline`).
    joined_at: RefCell<BTreeMap<u8, Instant>>,
    client_events: RefCell<Vec<ClientEvent>>,
    /// SixM v0.4 (protocol 21): latent events on their way.
    latent: LatentBook,
    /// SixM v0.5: players' identifiers (`GetPlayerIdentifiers`).
    identifiers: RefCell<BTreeMap<u8, Vec<String>>>,
    /// SixM v0.5: `DropPlayer` calls since the last `take_drops`: (player, reason).
    drops_out: RefCell<Vec<(u8, String)>>,
    /// The resource whose `DropPlayer` a player leaves by, for `playerDropped`.
    dropped_by: RefCell<BTreeMap<u8, String>>,
    /// SixM v0.4: entity handles, players' places and queued world changes (world.rs).
    world: RefCell<world::World>,
    /// SixM v0.4: PerformHttpRequest and SetHttpHandler (http.rs).
    http: RefCell<http::Http>,
    /// SixM v0.4: scripts' MySQL or MariaDB database (db.rs).
    db: RefCell<db::Database>,
    /// SixM v0.3: the server's voice channels (voice.rs).
    voice: RefCell<Option<Rc<dyn VoiceHost>>>,
    /// SixM v0.6: `IsPlayerAceAllowed(player, object)`, answered by the host's access list. `None`: always no.
    ace: RefCell<Option<Rc<dyn AceCheck>>>,
    /// SixM v0.6: `SixM.AuditLog` records since the last `take_audits`.
    audits: RefCell<Vec<ScriptAudit>>,
    /// SixM v0.6: the host's player records, for `SixM.FindPlayers` and its kin.
    records: RefCell<Option<Rc<dyn PlayerRecords>>>,
    /// SixM v0.6: what scripts did to players through them since the last `take_moderation`.
    moderation: RefCell<Vec<Moderation>>,
}

/// SixM v0.6: the host's player records, as scripts read them (docs/sixm/player-records.md).
pub trait PlayerRecords {
    /// The players `query` finds, as an array of tables.
    fn find(&self, query: &str, limit: usize) -> ScriptValue;
    /// Everything on one player, named by server ID or identifier.
    fn get(&self, target: &str) -> Option<ScriptValue>;
    /// Who asks for a place on the allowlist.
    fn requests(&self) -> ScriptValue;
}

/// SixM v0.6: a warning, note, kick, ban or the like a script asked for: a console line the resource may run, checked
/// again when it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moderation {
    pub resource: String,
    /// Who it is by, in the script's words; the host adds the resource's name.
    pub author: Option<String>,
    pub line: String,
}

/// Most [`Moderation`]s kept between two `take_moderation` calls.
const MAX_PENDING_MODERATION: usize = 256;

struct LatentBook(Rc<RefCell<latent::Book>>);

impl Default for LatentBook {
    fn default() -> Self {
        LatentBook(Rc::new(RefCell::new(latent::Book::new(MAX_LATENT_EVENTS, MAX_LATENT_BYTES))))
    }
}

/// SixM v0.6: the host's access list, as scripts ask it.
pub trait AceCheck {
    /// `IsPlayerAceAllowed(player, object)`.
    fn player(&self, id: u8, object: &str) -> bool;
    /// `IsPrincipalAceAllowed(principal, object)`.
    fn principal(&self, principal: &str, object: &str) -> bool;
    /// `IsAceAllowed(object)` of `resource`.
    fn resource(&self, resource: &str, object: &str) -> bool;
    /// `resource` called `ExecuteCommand(line)`. The console runs it once the script yields, but as in FiveM a change
    /// of the list counts for the very next check, if the resource may make it.
    fn asked(&self, _resource: &str, _line: &str) {}
}

/// Most `SixM.AuditLog` records kept between two `take_audits` calls; later ones are dropped and counted.
pub const MAX_PENDING_AUDITS: usize = 256;

/// SixM v0.6: an audit record a server script asked for (`SixM.AuditLog`), for the host's audit log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptAudit {
    /// The resource that wrote it (the host shows it, so one resource can't pose as another).
    pub resource: String,
    /// The player who acted, if any (0 = the server or console).
    pub player: u8,
    pub action: String,
    /// `ok`, `denied` or `failed`.
    pub outcome: AuditOutcome,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditOutcome {
    Ok,
    Denied,
    Failed,
}

impl AuditOutcome {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ok" => Some(AuditOutcome::Ok),
            "denied" => Some(AuditOutcome::Denied),
            "failed" => Some(AuditOutcome::Failed),
            _ => None,
        }
    }
}

/// A player argument: an integer, a float with no fraction, or a numeric string.
fn player_id(id: &Value) -> Option<u8> {
    match id {
        Value::Integer(i) => u8::try_from(*i).ok(),
        Value::Number(n) => (n.fract() == 0.0 && (0.0..=255.0).contains(n)).then_some(*n as u8),
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse().ok()),
        _ => None,
    }
}

/// A player or connecting player argument: a player id, or a temporary id ([`FIRST_TEMP_ID`] and up).
fn any_id(id: &Value) -> Option<u32> {
    match id {
        Value::Integer(i) => u32::try_from(*i).ok(),
        Value::Number(n) => (n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n)).then_some(*n as u32),
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse().ok()),
        _ => None,
    }
}

/// FiveM's temporary ids for connecting players start here (the server's `connecting::FIRST_TEMP_ID`).
pub const FIRST_TEMP_ID: u32 = 65_536;

fn size_of(v: &ScriptValue) -> usize {
    match v {
        ScriptValue::Str(b) => b.len() + 8,
        ScriptValue::Table(t) => t.iter().map(|(k, v)| size_of(k) + size_of(v)).sum::<usize>() + 8,
        _ => 8,
    }
}

/// The largest card, as JSON: a logo as a `data:` address fits.
pub const MAX_CARD: usize = revived_proto::card::MAX_CARD;

/// A script's card as compact JSON, and the words on it.
fn read_card(card: &ScriptValue) -> Result<(String, String), String> {
    let json = match card {
        ScriptValue::Str(s) if s.len() > MAX_CARD => return Err(format!("a card has at most {MAX_CARD} bytes, this one has {}", s.len())),
        ScriptValue::Str(s) => serde_json::from_slice(s).map_err(|e| format!("the card isn't JSON: {e}"))?,
        other => other.to_json(),
    };
    if !json.is_object() {
        return Err("a card is a table or a string of JSON with an Adaptive Card".into());
    }
    let text = card_text(&json);
    let json = json.to_string();
    if json.len() > MAX_CARD {
        return Err(format!("a card has at most {MAX_CARD} bytes, this one has {}", json.len()));
    }
    Ok((json, text))
}

/// The `text` and `title` of a card's parts, for the progress line of a game that can't draw it.
fn card_text(card: &serde_json::Value) -> String {
    fn walk<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a str>) {
        match v {
            _ if out.len() >= 20 => {}
            serde_json::Value::Object(o) => {
                out.extend(["title", "text"].iter().filter_map(|k| o.get(*k)?.as_str()).filter(|s| !s.trim().is_empty()));
                o.values().for_each(|v| walk(v, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut parts = Vec::new();
    walk(card, &mut parts);
    parts.join(" | ")
}

impl ServerSide {
    /// Decides join `temp` once: the outcome goes to the host.
    fn decide(&self, temp: u32, verdict: Result<(), String>) {
        if let Some(c) = self.connecting.borrow_mut().get_mut(&temp) {
            if c.decided {
                return;
            }
            c.decided = true;
            c.card_cb = None;
            self.connect_out.borrow_mut().push(ConnectOutcome::Done { temp, verdict });
        }
    }

    /// Admits join `temp` if its handlers have run and nobody is still deferring.
    fn settle(&self, temp: u32) {
        let ready = self.connecting.borrow().get(&temp).is_some_and(|c| c.dispatched && c.deferring.is_empty() && !c.decided);
        if ready {
            self.decide(temp, Ok(()));
        }
    }

    fn defer_connect(&self, temp: u32, owner: &str) {
        if let Some(conn) = self.connecting.borrow_mut().get_mut(&temp).filter(|c| !c.decided) {
            conn.deferring.insert(owner.to_string());
        }
    }

    fn update_connect(&self, temp: u32, text: String) {
        let mut map = self.connecting.borrow_mut();
        let Some(c) = map.get_mut(&temp).filter(|c| !c.decided) else { return };
        let old = c.card_cb.take();
        drop(map);
        drop(old); // may let go of the function
        self.connect_out.borrow_mut().push(ConnectOutcome::Update { temp, text });
    }

    fn present_card(&self, temp: u32, owner: &str, card: &ScriptValue, cb: Option<FuncRef>) -> Result<(), String> {
        let (json, text) = read_card(card).map_err(|e| format!("deferrals.presentCard: {e}"))?;
        let mut map = self.connecting.borrow_mut();
        let Some(c) = map.get_mut(&temp).filter(|c| !c.decided) else { return Ok(()) };
        c.cards = c.cards.wrapping_add(1).max(1);
        let old = std::mem::replace(&mut c.card_cb, cb.map(|cb| (owner.to_string(), cb)));
        drop(map);
        drop(old);
        self.connect_out.borrow_mut().push(ConnectOutcome::Card { temp, json, text });
        Ok(())
    }

    fn done_connect(&self, temp: u32, owner: &str, reason: Option<String>) {
        {
            let mut map = self.connecting.borrow_mut();
            let Some(conn) = map.get_mut(&temp) else { return };
            conn.deferring.remove(owner);
        }
        match reason {
            Some(reason) => self.decide(temp, Err(reason)),
            None => self.settle(temp),
        }
    }

    fn set_connect_kick_reason(&self, temp: u32, text: String) {
        if let Some(conn) = self.connecting.borrow_mut().get_mut(&temp) {
            conn.kick_reason = Some(text);
        }
    }

    fn handover_connect(&self, temp: u32, pairs: Vec<(ScriptValue, ScriptValue)>) -> Result<(), String> {
        let mut map = self.connecting.borrow_mut();
        let Some(conn) = map.get_mut(&temp) else { return Ok(()) };
        for (k, v) in pairs {
            conn.handover.retain(|(old, _)| *old != k);
            conn.handover.push((k, v));
        }
        let size: usize = conn.handover.iter().map(|(k, v)| size_of(k) + size_of(v)).sum();
        if size > MAX_HANDOVER {
            conn.handover.clear();
            return Err(format!("deferrals.handover: more than {MAX_HANDOVER} bytes of data; all of it was dropped"));
        }
        Ok(())
    }

    /// Only a resource that deferred and did not yet finish can refuse by failing its callback.
    fn connect_callback_failed(&self, temp: u32, owner: &str) {
        let deferred = self.connecting.borrow().get(&temp).is_some_and(|c| c.deferring.contains(owner));
        if deferred {
            self.decide(temp, Err(format!("a server script ({owner}) failed while checking your connection")));
        }
    }

    fn check_state_write(&self, bag: Bag) -> Result<(), String> {
        if let Bag::Player(id) = bag {
            if !self.players.borrow().contains_key(&id) {
                return Err(format!("no player {id} is connected"));
            }
        }
        if let Bag::Entity(handle) = bag {
            if !self.world.borrow().has_script_entity(handle) {
                return Err(format!("no server script entity {handle}"));
            }
        }
        Ok(())
    }
}

/// The extension the engine holds: the server's state, reached weakly by natives.
struct ServerExt(Rc<ServerSide>);

impl Extension for ServerExt {
    fn natives(&self, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
        server_natives(&self.0, res, lua, n)
    }
    fn prelude(&self) -> &'static str {
        SERVER_PRELUDE
    }
    fn check_state_write(&self, bag: Bag) -> Result<(), String> {
        self.0.check_state_write(bag)
    }
    fn can_read_entity_state(&self, handle: u32) -> bool {
        self.0.world.borrow().has_live_script_entity(handle)
    }
    fn can_write_owned_entity_state(&self, author: &str, handle: u32) -> bool {
        self.0.world.borrow().has_live_entity_created_by(handle, author)
    }
    fn send_net(&self, peer: u8, resource: &str, name: &str, payload: Vec<u8>, out: NetOut) {
        self.0.client_events.borrow_mut().push(ClientEvent {
            resource: resource.into(), target: ClientEventTarget::Player(peer), name: name.into(), payload, latent: None, out,
        });
    }
    fn command_asked(&self, resource: &str, line: &str) {
        let check = self.0.ace.borrow().clone();
        if let Some(check) = check {
            check.asked(resource, line);
        }
    }
    fn bind_connecting(&self, temp: u32, owner: &str) -> Option<ConnectingEffect> {
        let token = Rc::downgrade(&self.0.connecting.borrow().get(&temp)?.lifetime);
        let side = Rc::downgrade(&self.0);
        let owner = owner.to_string();
        Some(Rc::new(move |action| {
            let (Some(side), Some(token)) = (side.upgrade(), token.upgrade()) else { return Ok(()) };
            let live = side.connecting.borrow().get(&temp)
                .is_some_and(|join| !join.decided && Rc::ptr_eq(&join.lifetime, &token));
            if !live { return Ok(()); }
            match action {
                ConnectingAction::Defer => side.defer_connect(temp, &owner),
                ConnectingAction::Update(text) => side.update_connect(temp, text),
                ConnectingAction::Done(reason) => side.done_connect(temp, &owner, reason),
                ConnectingAction::KickReason(reason) => side.set_connect_kick_reason(temp, reason),
                ConnectingAction::PresentCard { card, cb } => return side.present_card(temp, &owner, &card, cb),
                ConnectingAction::Handover(pairs) => return side.handover_connect(temp, pairs),
                ConnectingAction::CallbackFailed => side.connect_callback_failed(temp, &owner),
            }
            Ok(())
        }))
    }
}

/// `TriggerClientEvent`'s target: a player's server ID, or -1. `None` is a player still connecting (a temporary id),
/// whose scripts aren't running yet: as in FiveM, nobody gets the event and it isn't an error.
fn event_target(v: &Value) -> Result<Option<ClientEventTarget>, String> {
    let id = match v {
        Value::Integer(i) => Some(*i),
        Value::Number(n) if n.fract() == 0.0 => Some(*n as i64),
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse::<i64>().ok()),
        _ => None,
    };
    match id {
        Some(-1) => Ok(Some(ClientEventTarget::All)),
        Some(id @ 1..=255) => Ok(Some(ClientEventTarget::Player(id as u8))),
        Some(id) if u32::try_from(id).is_ok_and(|id| id >= FIRST_TEMP_ID) => Ok(None),
        _ => Err("the target must be a player's server ID or -1 for everyone".into()),
    }
}

fn server_natives(side: &Rc<ServerSide>, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
    sixm_lua_core::json::install(lua)?;
    world::install(n, lua, Rc::downgrade(side), res)?; // SixM v0.4: entities, players, buckets
    http::install(n, lua, Rc::downgrade(side), res)?; // SixM v0.4: PerformHttpRequest, SetHttpHandler
    db::install(n, lua, Rc::downgrade(side), res)?; // SixM v0.4: the database
    voice::install(n, lua, Rc::downgrade(side), res)?; // SixM v0.3: voice channels and mute
    let w = Rc::downgrade(side);
    let ctx = {
        let res = res.clone();
        move || -> mlua::Result<(Rc<ServerSide>, ResHandle)> {
            res.check()?;
            let side = w.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
            Ok((side, res.clone()))
        }
    };

    // SixM v0.4: TriggerClientEvent(name, target, ...). The arguments are copied and packed now, so a value
    // that can't cross or a payload that is too large is an error in the calling script.
    let c = ctx.clone();
    n.set("trigger_client", lua.create_function(move |_, (event, target, args): (String, Value, MultiValue)| {
        let (side, res) = c()?;
        let what = |e: String| lua_err(format!("TriggerClientEvent {event}: {e}"));
        let Some(target) = event_target(&target).map_err(what)? else { return Ok(()) };
        let (payload, out) = res.pack_event(&event, &args).map_err(what)?;
        side.client_events.borrow_mut().push(ClientEvent { resource: res.name().to_string(), target, name: event, payload, latent: None, out });
        Ok(())
    })?)?;

    // SixM v0.4 (protocol 21): TriggerLatentClientEvent(name, target, bps, ...).
    latent::install(n, lua, &side.latent.0, res)?;
    let c = ctx.clone();
    n.set("trigger_latent_client", lua.create_function(move |_, (event, target, bps, args): (String, Value, Value, MultiValue)| {
        let (side, res) = c()?;
        let what = |e: String| lua_err(format!("TriggerLatentClientEvent {event}: {e}"));
        let Some(target) = event_target(&target).map_err(what)? else { return Ok(None) };
        let bps = latent::rate_arg(&bps).map_err(what)?;
        let (payload, out) = res.pack_latent_event(&event, &args).map_err(what)?;
        let id = side.latent.0.borrow_mut().start(res.name(), payload.len()).map_err(what)?;
        side.client_events.borrow_mut().push(ClientEvent { resource: res.name().to_string(), target, name: event, payload, latent: Some(Latent { id, bps }), out });
        Ok(Some(id))
    })?)?;

    let c = ctx.clone();
    n.set("trigger_bucket_client", lua.create_function(move |_, (bucket, event, args): (Value, String, MultiValue)| {
        let (side, res) = c()?;
        let what = |e: String| lua_err(format!("SixM.TriggerBucketClientEvent {event}: {e}"));
        let bucket = match bucket {
            Value::Integer(i @ 0..=255) => i as u8,
            Value::Number(n) if n.fract() == 0.0 && (0.0..=255.0).contains(&n) => n as u8,
            _ => return Err(what("the bucket must be an integer from 0 to 255".into())),
        };
        let (payload, out) = res.pack_event(&event, &args).map_err(what)?;
        side.client_events.borrow_mut().push(ClientEvent {
            resource: res.name().to_string(), target: ClientEventTarget::Bucket(bucket), name: event, payload, latent: None, out,
        });
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("players", lua.create_function(move |lua, ()| {
        let (side, _) = c()?;
        let ids: Vec<String> = side.players.borrow().keys().map(u8::to_string).collect();
        lua.create_sequence_from(ids)
    })?)?;

    let c = ctx.clone();
    n.set("player_name", lua.create_function(move |_, id: Value| {
        let (side, _) = c()?;
        if let Some(t) = any_id(&id).filter(|t| *t >= FIRST_TEMP_ID) {
            return Ok(side.connecting.borrow().get(&t).map(|c| c.name.clone())); // SixM v0.3: a connecting player
        }
        Ok(player_id(&id).and_then(|id| side.players.borrow().get(&id).cloned()))
    })?)?;

    let c = ctx.clone();
    n.set("player_online", lua.create_function(move |_, id: Value| {
        let (side, _) = c()?;
        let joined = player_id(&id).and_then(|id| side.joined_at.borrow().get(&id).copied());
        Ok(joined.map_or(0, |at| at.elapsed().as_secs()))
    })?)?;

    // SixM v0.5: GetPlayerIdentifiers and DropPlayer.
    let c = ctx.clone();
    n.set("player_identifiers", lua.create_function(move |lua, id: Value| {
        let (side, _) = c()?;
        let ids = match any_id(&id).filter(|t| *t >= FIRST_TEMP_ID) {
            Some(t) => side.connecting.borrow().get(&t).map(|c| c.identifiers.clone()), // SixM v0.3: while connecting
            None => player_id(&id).and_then(|id| side.identifiers.borrow().get(&id).cloned()),
        }
        .unwrap_or_default();
        lua.create_sequence_from(ids)
    })?)?;

    // SixM v0.3 (protocol 8): deferrals of a connecting player (temporary id). Calls for a join that was already
    // decided, ended or never existed do nothing, as a deferral outliving its player does in FiveM.
    let c = ctx.clone();
    n.set("connect_defer", lua.create_function(move |_, temp: Value| {
        let (side, res) = c()?;
        if let Some(t) = any_id(&temp) { side.defer_connect(t, res.name()); }
        Ok(())
    })?)?;
    let c = ctx.clone();
    n.set("connect_update", lua.create_function(move |_, (temp, text): (Value, String)| {
        let (side, _) = c()?;
        if let Some(t) = any_id(&temp) { side.update_connect(t, text); }
        Ok(())
    })?)?;
    let c = ctx.clone();
    n.set("connect_card", lua.create_function(move |_, (temp, card, cb): (Value, Value, Option<mlua::Function>)| {
        let (side, res) = c()?;
        let Some(t) = any_id(&temp) else { return Ok(()) };
        let card = ScriptValue::from_lua(&card).map_err(|e| lua_err(format!("deferrals.presentCard: {e}")))?;
        let cb = cb.map(|f| res.reference(&f)).transpose().map_err(lua_err)?;
        side.present_card(t, res.name(), &card, cb).map_err(lua_err)
    })?)?;
    let c = ctx.clone();
    n.set("connect_done", lua.create_function(move |_, (temp, reason): (Value, Option<String>)| {
        let (side, res) = c()?;
        if let Some(t) = any_id(&temp) { side.done_connect(t, res.name(), reason); }
        Ok(())
    })?)?;
    let c = ctx.clone();
    n.set("connect_kick_reason", lua.create_function(move |_, (temp, text): (Value, String)| {
        let (side, _) = c()?;
        if let Some(t) = any_id(&temp) { side.set_connect_kick_reason(t, text); }
        Ok(())
    })?)?;
    let c = ctx.clone();
    n.set("connect_handover", lua.create_function(move |_, (temp, data): (Value, Table)| {
        let (side, _) = c()?;
        let Some(t) = any_id(&temp) else { return Ok(()) };
        let copied = ScriptValue::from_lua(&Value::Table(data)).map_err(|e| lua_err(format!("deferrals.handover: {e}")))?;
        let ScriptValue::Table(pairs) = copied else { return Ok(()) };
        side.handover_connect(t, pairs).map_err(lua_err)
    })?)?;
    let c = ctx.clone();
    n.set("connect_error", lua.create_function(move |_, temp: Value| {
        let (side, res) = c()?;
        if let Some(t) = any_id(&temp) { side.connect_callback_failed(t, res.name()); }
        Ok(())
    })?)?;
    let c = ctx.clone();
    n.set("player_handover", lua.create_function(move |lua, id: Value| {
        let (side, _) = c()?;
        let t = lua.create_table()?;
        if let Some(pairs) = player_id(&id).and_then(|id| side.handovers.borrow().get(&id).cloned()) {
            for (k, v) in pairs {
                t.raw_set(k.to_lua(lua)?, v.to_lua(lua)?)?;
            }
        }
        Ok(t)
    })?)?;

    let c = ctx.clone();
    n.set("drop", lua.create_function(move |_, (id, reason): (Value, Option<String>)| {
        let (side, res) = c()?;
        if let Some(t) = any_id(&id).filter(|t| *t >= FIRST_TEMP_ID) {
            side.decide(t, Err(reason.filter(|r| !r.is_empty()).unwrap_or_else(|| "a server script refused your connection".into())));
            return Ok(());
        }
        if let Some(id) = player_id(&id).filter(|id| side.players.borrow().contains_key(id)) {
            side.drops_out.borrow_mut().push((id, reason.unwrap_or_default()));
            side.dropped_by.borrow_mut().entry(id).or_insert_with(|| res.name().to_string());
        }
        Ok(())
    })?)?;

    // SixM v0.6: IsPlayerAceAllowed(player, object). An unknown player, a bad object or a host without an
    // access list is a no.
    let c = ctx.clone();
    n.set("ace_allowed", lua.create_function(move |_, (id, object): (Value, Value)| {
        let (side, _) = c()?;
        let Some(id) = player_id(&id).filter(|id| side.players.borrow().contains_key(id)) else { return Ok(false) };
        let Value::String(object) = object else { return Ok(false) };
        let Ok(object) = object.to_str() else { return Ok(false) };
        let check = side.ace.borrow().clone();
        Ok(check.is_some_and(|f| f.player(id, &object)))
    })?)?;
    // IsPrincipalAceAllowed(principal, object); with nil, IsAceAllowed(object): this resource's own.
    let c = ctx.clone();
    n.set("principal_allowed", lua.create_function(move |_, (principal, object): (Value, Value)| {
        let (side, res) = c()?;
        let Value::String(object) = object else { return Ok(false) };
        let Ok(object) = object.to_str() else { return Ok(false) };
        let Some(check) = side.ace.borrow().clone() else { return Ok(false) };
        Ok(match principal {
            Value::Nil => check.resource(res.name(), &object),
            Value::String(p) => p.to_str().is_ok_and(|p| check.principal(&p, &object)),
            _ => false,
        })
    })?)?;

    // SixM v0.6: SixM.AuditLog(player, action, outcome, detail): one line in the server's audit log.
    let c = ctx.clone();
    n.set("audit", lua.create_function(move |_, (id, action, outcome, detail): (Value, String, Option<String>, Option<String>)| {
        let (side, res) = c()?;
        let player = match &id {
            Value::Nil => 0,
            v => player_id(v).ok_or_else(|| lua_err("SixM.AuditLog: the player must be a server ID (0 for the server)"))?,
        };
        let outcome = match outcome.as_deref() {
            None => AuditOutcome::Ok,
            Some(o) => AuditOutcome::parse(o).ok_or_else(|| lua_err(format!("SixM.AuditLog: outcome {o:?} is not ok, denied or failed")))?,
        };
        let action: String = action.chars().filter(|c| !c.is_control()).take(64).collect();
        if action.trim().is_empty() {
            return Err(lua_err("SixM.AuditLog: the action can't be empty"));
        }
        let mut q = side.audits.borrow_mut();
        if q.len() >= MAX_PENDING_AUDITS {
            return Ok(false);
        }
        q.push(ScriptAudit { resource: res.name().to_string(), player, action, outcome, detail: detail.unwrap_or_default() });
        Ok(true)
    })?)?;

    // SixM v0.6: player records (server.lua SixM.FindPlayers and on). A resource needs the ACE the command has.
    let may = |side: &ServerSide, resource: &str, object: &str| side.ace.borrow().clone().is_some_and(|a| a.resource(resource, object));
    let c = ctx.clone();
    n.set("records_find", lua.create_function(move |lua, (query, limit): (Option<String>, Option<i64>)| {
        let (side, res) = c()?;
        if !may(&side, res.name(), "command.player.find") {
            return Ok(Value::Nil);
        }
        let Some(r) = side.records.borrow().clone() else { return Ok(Value::Nil) };
        r.find(&query.unwrap_or_default(), limit.map_or(50, |l| l.clamp(1, 200) as usize)).to_lua(lua)
    })?)?;
    let c = ctx.clone();
    n.set("records_get", lua.create_function(move |lua, target: String| {
        let (side, res) = c()?;
        if !may(&side, res.name(), "command.player.show") {
            return Ok(Value::Nil);
        }
        let Some(r) = side.records.borrow().clone() else { return Ok(Value::Nil) };
        r.get(&target).map_or(Ok(Value::Nil), |v| v.to_lua(lua))
    })?)?;
    let c = ctx.clone();
    n.set("records_requests", lua.create_function(move |lua, ()| {
        let (side, res) = c()?;
        if !may(&side, res.name(), "command.allowlist.requests") {
            return Ok(Value::Nil);
        }
        let Some(r) = side.records.borrow().clone() else { return Ok(Value::Nil) };
        r.requests().to_lua(lua)
    })?)?;
    // (ACE object, author or nil, the command's words...): false when the resource may not.
    let c = ctx.clone();
    n.set("moderate", lua.create_function(move |_, (object, author, words): (String, Option<String>, mlua::Variadic<String>)| {
        let (side, res) = c()?;
        let mut q = side.moderation.borrow_mut();
        if !may(&side, res.name(), &object) || q.len() >= MAX_PENDING_MODERATION {
            return Ok(false);
        }
        let word = |w: &String| format!("\"{}\"", w.chars().map(|c| if c == '"' { '\'' } else if c.is_control() { ' ' } else { c }).take(1000).collect::<String>());
        let line = words.iter().map(word).collect::<Vec<_>>().join(" ");
        q.push(Moderation { resource: res.name().to_string(), author: author.filter(|a| !a.trim().is_empty()), line });
        Ok(true)
    })?)?;
    Ok(())
}

/// The server-side Lua runtime. One per server.
pub struct LuaRuntime {
    engine: Engine,
    side: Rc<ServerSide>,
}

impl LuaRuntime {
    /// `root` is the resources folder the manager scans (resource paths are relative to it).
    pub fn new(root: &Path, limits: Limits) -> Self {
        let side = Rc::new(ServerSide::default());
        let mut engine = Engine::new(root, limits, Side::Server, Rc::new(ServerExt(side.clone())));
        // SixM v0.4: `.js` server and shared scripts run beside Lua, in the same registry.
        sixm_js::JsRuntime::install(&mut engine);
        // SixM v0.4: `.net.dll` server scripts run in their own .NET process each (crates/sixm-dotnet).
        sixm_dotnet::DotNetRuntime::install(&mut engine, sixm_dotnet::Config::default());
        // What FiveM's frameworks look at before they let anyone in. The server always holds the world's state, as
        // FiveM does with OneSync Infinity; a server.cfg may still say otherwise.
        for (name, value) in [("onesync", "on"), ("onesync_enabled", "true"), ("onesync_enableInfinity", "true"), ("gamename", "gta6")] {
            engine.convar(name, value);
        }
        Self { engine, side }
    }

    /// SixM v0.3: the server's voice channels, for `CreateVoiceChannel`, `MumbleSetPlayerMuted` and the rest.
    pub fn set_voice_host(&mut self, host: Rc<dyn VoiceHost>) {
        *self.side.voice.borrow_mut() = Some(host);
    }

    pub fn has_voice_host(&self) -> bool {
        self.side.voice.borrow().is_some()
    }

    /// Exact live registry lookup for host diagnostics only.
    pub fn has_registered_export(&self, resource: &str, name: &str) -> bool {
        self.engine.has_registered_export(resource, name)
    }

    /// Server host diagnostics; registration restriction is not a permission decision.
    pub fn registered_resource_commands(&self, resource: &str) -> Vec<(String, bool)> {
        self.engine.registered_resource_commands(resource)
    }

    /// The shared engine, for what this wrapper doesn't forward.
    pub fn engine(&mut self) -> &mut Engine {
        &mut self.engine
    }

    pub fn limits(&self) -> Limits {
        self.engine.limits()
    }

    /// The resources folder.
    pub fn root(&self) -> &Path {
        self.engine.root()
    }

    /// Keeps resources' key-value stores (`SetResourceKvp` and friends) in `dir`, one file per
    /// resource. Without a folder, resource KVP natives raise an error. Stores already open
    /// are flushed and closed first.
    pub fn set_kvp_dir(&mut self, dir: Option<std::path::PathBuf>) {
        self.engine.set_kvp_dir(dir)
    }

    /// Writes every resource's buffered `_NO_SYNC` KVP changes to disk now. [`LuaRuntime::tick`]
    /// does this every [`KVP_FLUSH_MS`]; stopping a resource and dropping the runtime do it too.
    pub fn flush_kvp(&mut self) {
        self.engine.flush_kvp()
    }

    /// SixM v0.5: `DropPlayer` calls since the last call, in order: (player, reason). The host removes
    /// each player that is still there.
    pub fn take_drops(&mut self) -> Vec<(u8, String)> {
        std::mem::take(&mut self.side.drops_out.borrow_mut())
    }

    /// SixM v0.6: answers `IsPlayerAceAllowed` and its kin from now on (`None`: every answer is no).
    pub fn set_ace_check(&mut self, check: Option<Rc<dyn AceCheck>>) {
        *self.side.ace.borrow_mut() = check;
    }

    /// SixM v0.6: where `SixM.FindPlayers` and its kin look from now on.
    pub fn set_player_records(&mut self, records: Rc<dyn PlayerRecords>) {
        *self.side.records.borrow_mut() = Some(records);
    }

    pub fn has_player_records(&self) -> bool {
        self.side.records.borrow().is_some()
    }

    /// SixM v0.6: what scripts did to players since the last call, in order, for the host's console.
    pub fn take_moderation(&mut self) -> Vec<Moderation> {
        std::mem::take(&mut self.side.moderation.borrow_mut())
    }

    /// SixM v0.6: `SixM.AuditLog` records since the last call, in order.
    pub fn take_audits(&mut self) -> Vec<ScriptAudit> {
        std::mem::take(&mut self.side.audits.borrow_mut())
    }

    /// SixM v0.5: a player's identifiers, for `GetPlayerIdentifiers`. Call before [`Self::player_joined`].
    pub fn player_identifiers(&mut self, id: u8, identifiers: Vec<String>) {
        self.side.identifiers.borrow_mut().insert(id, identifiers);
    }

    /// Runs every thread and timeout due at `now_ms` (milliseconds on the host's clock, which
    /// `GetGameTimer` returns). Threads that become due while this runs wait for the next call.
    pub fn tick(&mut self, now_ms: u64) {
        self.engine.tick(now_ms);
        // SixM v0.4: finished HTTP requests run their callbacks.
        http::pump(&self.side, &mut self.engine);
        // SixM v0.4: and so do answers of the database.
        db::pump(&self.side, &mut self.engine);
    }

    /// SixM v0.4: runs the database queries still waiting, for at most `most`, and logs what fails. For the server's
    /// end, once the resources have stopped: scripts save on stop. How many were left undone.
    pub fn finish_database(&mut self, most: std::time::Duration) -> usize {
        db::finish(&self.side, &mut self.engine, most)
    }

    /// SixM v0.4: a request from the server's listener for a resource's `SetHttpHandler` handler. The
    /// answer goes to `req.reply`: at once (404) if the resource has no handler, else when the script
    /// answers; 503 if the resource stops first.
    pub fn http_incoming(&mut self, req: HttpIncoming) {
        http::incoming(&self.side, &mut self.engine, req)
    }

    /// SixM v0.4: whether `resource` has a `SetHttpHandler` handler.
    pub fn has_http_handler(&self, resource: &str) -> bool {
        self.side.http.borrow().has_handler(resource)
    }

    /// SixM v0.4: incoming requests waiting for a handler's answer.
    pub fn http_pending(&self) -> usize {
        self.side.http.borrow().pending()
    }

    /// SixM v0.4: what scripts' requests may reach. Convars (`sixm_httpAllowedHosts`...) change it too.
    pub fn http_policy(&self) -> HttpPolicy {
        self.side.http.borrow().policy().clone()
    }

    pub fn set_http_policy(&mut self, p: HttpPolicy) {
        self.side.http.borrow_mut().set_policy(p)
    }

    /// Script output and errors since the last call.
    pub fn take_log(&mut self) -> Vec<LogLine> {
        self.engine.take_log()
    }

    /// State bag writes since the last call, in order, for the host to apply.
    pub fn take_state_writes(&mut self) -> Vec<StateWrite> {
        self.engine.take_state_writes()
    }

    /// What `ExecuteCommand` and `SetConvar` ask of the console since the last call, in order.
    pub fn take_console_calls(&mut self) -> Vec<ConsoleCall> {
        self.engine.take_console_calls()
    }

    /// SixM v0.4: `TriggerClientEvent` calls since the last call, in order, for the host to send.
    pub fn take_client_events(&mut self) -> Vec<ClientEvent> {
        let out = std::mem::take(&mut *self.side.client_events.borrow_mut());
        let mut book = self.side.latent.0.borrow_mut();
        for l in out.iter().filter_map(|e| e.latent) {
            book.taken(l.id);
        }
        out
    }

    /// SixM v0.4 (protocol 21): latent events scripts cancelled since the last call. Take the client events first.
    pub fn take_latent_cancels(&mut self) -> Vec<u32> {
        self.side.latent.0.borrow_mut().take_cancels()
    }

    /// SixM v0.4 (protocol 21): whether any latent event is on its way, so
    /// [`LuaRuntime::sync_latent`] has something to do.
    pub fn has_latent(&self) -> bool {
        !self.side.latent.0.borrow().is_empty()
    }

    /// SixM v0.4 (protocol 21): how far the host is with every latent event it still sends.
    pub fn sync_latent(&mut self, now: &BTreeMap<u32, latent::Progress>) {
        self.side.latent.0.borrow_mut().sync(now);
    }

    /// SixM v0.4: whether any running resource called `RegisterNetEvent` for `event`. FiveM drops a network
    /// event nobody registered.
    pub fn is_net_event(&self, event: &str) -> bool {
        self.engine.is_net_event(event)
    }

    /// Triggers a server event with copied arguments, as the server. Returns true if a handler
    /// canceled it.
    pub fn trigger_event(&mut self, event: &str, args: Vec<ScriptValue>) -> bool {
        self.engine.trigger_event(event, args)
    }

    /// Triggers an event that came from player `source` over the network: only handlers of
    /// resources that called `RegisterNetEvent` for it run.
    pub fn trigger_net_event(&mut self, source: u8, event: &str, args: Vec<ScriptValue>) -> bool {
        self.engine.trigger_net_event(u32::from(source), event, args)
    }

    /// SixM v0.4 (protocol 33): the arguments of an event from player `source` ([`Engine::net_args`]).
    pub fn net_args(&self, source: u8, payload: &[u8]) -> Result<Vec<ScriptValue>, NetArgsError> {
        self.engine.net_args(source, payload)
    }

    /// SixM v0.4 (protocol 33): one of the runtime's events about functions from player `source`
    /// ([`Engine::net_function`]). The error says why it makes no sense.
    pub fn net_function(&mut self, source: u8, name: &str, payload: &[u8]) -> Result<(), String> {
        self.engine.net_function(source, name, payload)
    }

    /// SixM v0.4 (protocol 33): the players an event went to ([`Engine::net_sent`]).
    pub fn net_sent(&mut self, out: NetOut, to: &[u8]) {
        self.engine.net_sent(out, to);
    }

    /// SixM v0.4 (protocol 33): player `id`'s game started over: functions of its last session are gone, both ways.
    pub fn net_reset(&mut self, id: u8) {
        self.engine.net_reset(id);
    }

    /// SixM v0.4 (protocol 33), for tests and diagnostics: [`Engine::net_counts`].
    pub fn net_counts(&self) -> (usize, usize, usize) {
        self.engine.net_counts()
    }

    /// A player joined: `GetPlayers` lists them and `playerJoining` runs with `source` set.
    pub fn player_joined(&mut self, id: u8, name: &str) {
        self.player_joined_from(id, name, None)
    }

    /// SixM v0.3: as [`Self::player_joined`], for a player that connected as `temp`: its handover data moves to
    /// it and `playerJoining` gets `temp` as its oldID argument (a string).
    pub fn player_joined_from(&mut self, id: u8, name: &str, temp: Option<u32>) {
        self.engine.net_reset(id);
        self.side.players.borrow_mut().insert(id, name.to_string());
        self.side.joined_at.borrow_mut().insert(id, Instant::now());
        self.side.joined.borrow_mut().push(id);
        self.side.world.borrow_mut().player_joined(id);
        let mut args = Vec::new();
        if let Some(t) = temp {
            if let Some(c) = self.side.connecting.borrow_mut().remove(&t) {
                if !c.handover.is_empty() {
                    self.side.handovers.borrow_mut().insert(id, c.handover);
                }
            }
            args.push(ScriptValue::str(&t.to_string()));
        }
        self.engine.trigger_event_from(u32::from(id), "playerJoining", args);
    }

    /// Players that joined since the last call, whose loading screens wait for [`Self::handover_json`].
    pub fn take_joined(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.side.joined.borrow_mut())
    }

    /// The JSON text of [`HANDOVER_EVENT`](revived_proto::netevent::HANDOVER_EVENT) for joined player `id` (none: without
    /// anybody's data), with the resources whose loading screens show a cursor.
    pub fn handover_json(&self, id: Option<u8>, cursor: &[&str]) -> String {
        let pairs = id.and_then(|id| self.side.handovers.borrow().get(&id).cloned()).unwrap_or_default();
        // A list stays an object: pages read this by name.
        let data: serde_json::Map<_, _> = match ScriptValue::Table(pairs).to_json() {
            serde_json::Value::Object(o) => o,
            serde_json::Value::Array(a) => a.into_iter().zip(1..).map(|(v, i)| (i.to_string(), v)).collect(),
            _ => Default::default(),
        };
        serde_json::json!({ "data": data, "cursor": cursor }).to_string()
    }

    /// SixM v0.3 (protocol 8): a player is connecting under temporary id `temp` (65536 and up): every running
    /// resource's `playerConnecting` handlers run with `source` = `temp`. What they decide comes out of
    /// [`Self::take_connect_outcomes`]: at once when nobody defers, later when deferrals finish.
    pub fn player_connecting(&mut self, temp: u32, name: &str, identifiers: Vec<String>) {
        self.side.connecting.borrow_mut().insert(temp, Connect { name: name.to_string(), identifiers, ..Default::default() });
        let canceled = self.engine.dispatch_player_connecting(temp, name);
        if canceled {
            let reason = self.side.connecting.borrow().get(&temp).and_then(|c| c.kick_reason.clone());
            self.side.decide(temp, Err(reason.filter(|r| !r.is_empty()).unwrap_or_else(|| "a server script refused your connection".into())));
            return;
        }
        if let Some(c) = self.side.connecting.borrow_mut().get_mut(&temp) {
            c.dispatched = true;
        }
        self.side.settle(temp);
    }

    /// SixM v0.3: join `temp` ended before it was admitted (left, timed out, refused): its deferrals are forgotten.
    pub fn connect_ended(&mut self, temp: u32) {
        self.side.connecting.borrow_mut().remove(&temp);
    }

    /// SixM (protocol 39): the player joining as `temp` answered card number `card` with `raw`, a JSON object: the callback
    /// of its `presentCard` gets it as a table and as it came. An answer to a card that isn't shown any more is dropped.
    pub fn card_answered(&mut self, temp: u32, card: u32, raw: &str) {
        fn depth(v: &serde_json::Value) -> usize {
            match v {
                serde_json::Value::Object(o) => 1 + o.values().map(depth).max().unwrap_or(0),
                serde_json::Value::Array(a) => 1 + a.iter().map(depth).max().unwrap_or(0),
                _ => 0,
            }
        }
        let cb = self.side.connecting.borrow().get(&temp).filter(|c| !c.decided && c.cards == card).and_then(|c| c.card_cb.clone());
        let Some((owner, f)) = cb else { return };
        let data = serde_json::from_str(raw).ok().filter(|v: &serde_json::Value| v.is_object() && depth(v) <= MAX_DEPTH);
        let Some(data) = data else {
            self.engine.log(&owner, true, format!("a card's answer from {temp} was ignored: it isn't a JSON object"));
            return;
        };
        if let Err(e) = self.engine.call_ref(&f, vec![ScriptValue::from_json(&data), ScriptValue::str(raw)]) {
            self.engine.log(&owner, true, format!("presentCard's callback: {e}"));
            self.side.connect_callback_failed(temp, &owner);
        }
    }

    /// SixM v0.3: deferral updates and verdicts since the last call, in order, for the host to apply.
    pub fn take_connect_outcomes(&mut self) -> Vec<ConnectOutcome> {
        std::mem::take(&mut self.side.connect_out.borrow_mut())
    }

    /// SixM v0.3: the temporary ids of joins scripts are still checking.
    pub fn connecting(&self) -> Vec<u32> {
        self.side.connecting.borrow().iter().filter(|(_, c)| !c.decided).map(|(t, _)| *t).collect()
    }

    /// A player left: `playerDropped(reason, resourceName, clientDropReason)` runs with `source` set, then the player
    /// and their state bag are forgotten. The resource is the one that called `DropPlayer`, else "". FiveM's public
    /// docs don't list the numbers of its drop reasons, so the last argument is always 0.
    pub fn player_dropped(&mut self, id: u8, reason: &str) {
        let by = self.side.dropped_by.borrow_mut().remove(&id).unwrap_or_default();
        self.engine.trigger_event_from(u32::from(id), "playerDropped", vec![ScriptValue::str(reason), ScriptValue::str(&by), ScriptValue::Int(0)]);
        self.engine.net_reset(id);
        self.side.players.borrow_mut().remove(&id);
        self.side.joined_at.borrow_mut().remove(&id);
        self.side.world.borrow_mut().player_dropped(id);
        self.side.identifiers.borrow_mut().remove(&id);
        self.side.handovers.borrow_mut().remove(&id);
        self.engine.clear_bag(Bag::Player(id));
    }

    /// SixM v0.4: the server stops, so everyone who is still here leaves: `playerDropped(reason)` runs for each, as in
    /// FiveM, and frameworks save the player there. Their threads go on for at most `most` while the database works.
    /// Call it before the resources stop.
    pub fn drop_everyone(&mut self, reason: &str, most: std::time::Duration) {
        let players: Vec<u8> = self.side.players.borrow().keys().copied().collect();
        for id in players {
            self.player_dropped(id, reason);
        }
        // A script saves in steps, with a tick or two between them.
        const QUIET: std::time::Duration = std::time::Duration::from_millis(100);
        let (start, first) = (Instant::now(), self.engine.host().now());
        let mut busy = Instant::now();
        while self.side.db.borrow().waiting() > 0 || busy.elapsed() < QUIET && self.side.db.borrow().is_on() {
            if start.elapsed() >= most { break; }
            if self.side.db.borrow().waiting() > 0 { busy = Instant::now(); }
            self.tick(first + start.elapsed().as_millis() as u64);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// A state bag change the server accepted (from a script, the server or a client). Updates
    /// what scripts read and runs matching `AddStateBagChangeHandler` handlers.
    pub fn state_changed(&mut self, bag: Bag, key: &str, value: Option<ScriptValue>, replicated: bool) {
        self.engine.state_changed(bag, key, value, replicated)
    }

    /// Sets what scripts read for a state bag key without running handlers (for example after
    /// the server refused a script's write).
    pub fn set_state_value(&mut self, bag: Bag, key: &str, value: Option<ScriptValue>) {
        self.engine.set_state_value(bag, key, value)
    }

    pub fn take_ordered_state_writes(&mut self) -> Vec<sixm_lua_core::QueuedStateWrite> {
        self.engine.take_ordered_state_writes()
    }

    pub fn admits_scoped_entity_write(&self, write: &sixm_lua_core::QueuedStateWrite) -> bool {
        self.engine.admits_scoped_entity_write(write)
    }

    /// SixM v0.4: entity, routing and lockdown changes scripts asked for since the last call, in order,
    /// for the host to apply (world.rs).
    pub fn take_world_ops(&mut self) -> Vec<WorldOp> {
        self.side.world.borrow_mut().take_ops()
    }

    /// SixM v0.4: what the server holds for entity `handle` now; `None` once it is gone (deleted, refused,
    /// cleaned up).
    pub fn world_entity(&mut self, handle: u32, info: Option<EntityInfo>) {
        self.side.world.borrow_mut().set_entity(handle, info);
        if info.is_none() {
            self.engine.clear_bag(Bag::Entity(handle));
        }
    }

    /// SixM v0.2 (protocol 38): how the vehicle behind `handle` is now. After [`LuaRuntime::world_entity`].
    pub fn world_car(&mut self, handle: u32, sheet: &revived_proto::car::Sheet) {
        self.side.world.borrow_mut().set_car(handle, sheet);
    }

    /// SixM v0.2 (protocol 18): the fire behind `handle` is out (cleared, burnt out, refused): `RemoveScriptFire`
    /// on it does nothing from now on.
    pub fn world_fire_gone(&mut self, handle: u32) {
        self.side.world.borrow_mut().fire_gone(handle);
    }

    /// SixM v0.2 (protocol 26): the server refused to make pickup `id`.
    pub fn world_pickup_gone(&mut self, id: u32) {
        self.side.world.borrow_mut().pickup_gone(id);
    }

    /// SixM v0.2 (protocol 26): whether scripts still have pickup `id` in `bucket`, with what they changed since the
    /// server last heard from them.
    pub fn world_pickup_lies(&self, bucket: u8, id: u32) -> bool {
        self.side.world.borrow().pickup_lies(bucket, id)
    }

    /// SixM v0.2 (protocol 26): a player just collected pickup `id`, for the handlers about to run.
    pub fn world_pickup_taken(&mut self, id: u32) {
        self.side.world.borrow_mut().pickup_taken(id);
    }

    /// SixM v0.2 (protocol 26): every pickup the server holds, and whether it is collected and not back yet. Call
    /// once the operations scripts queued are applied.
    pub fn world_pickups(&mut self, held: &std::collections::BTreeMap<u32, bool>) {
        self.side.world.borrow_mut().sync_pickups(held);
    }

    /// SixM v0.2 (protocol 18): fire handles scripts still hold.
    pub fn world_fire_handles(&self) -> Vec<u32> {
        self.side.world.borrow().fire_handles()
    }

    /// Whether this runtime still holds an entity created by a script, including a pending creation.
    pub fn has_script_entity(&self, handle: u32) -> bool {
        self.side.world.borrow().has_script_entity(handle)
    }

    /// SixM: which entities the host has stored, as (resource, key). Call before any resource starts.
    pub fn set_saved_entities(&mut self, known: Vec<(String, String)>) {
        self.side.world.borrow_mut().set_saved(known);
    }

    /// SixM: the host has nothing stored under `key` of `resource`, or nothing at all for it.
    pub fn world_unsaved(&mut self, resource: &str, key: Option<&str>) {
        self.side.world.borrow_mut().unsaved(resource, key);
    }

    /// SixM: runs `start` with the resource's saved entities on their way, and takes back everything it made if it
    /// can't start.
    fn starting(&mut self, resource: &Resource, start: impl FnOnce(&mut Engine) -> Result<(), String>) -> Result<(), String> {
        let running = self.engine.running_sources(&resource.name).is_some();
        if !running {
            self.side.world.borrow_mut().restore(&resource.name);
        }
        let done = start(&mut self.engine);
        if done.is_err() && !running {
            self.side.world.borrow_mut().release(&resource.name);
        }
        done
    }

    /// SixM v0.4: the handles of entities the server made for scripts, for the host to report on.
    pub fn world_handles(&self) -> Vec<u32> {
        self.side.world.borrow().handles()
    }

    /// SixM v0.4: where player `id` is now (its routing bucket and its ped's place).
    pub fn world_player(&mut self, id: u8, info: PlayerInfo) {
        self.side.world.borrow_mut().set_player(id, info);
    }

    /// SixM v0.2 (protocol 7): player `id`'s health, life and weapons as the server holds them now.
    pub fn world_combat(&mut self, id: u8, info: CombatInfo) {
        self.side.world.borrow_mut().set_combat(id, info);
    }

    /// SixM v0.4 (protocol 31): what the server holds of player `id`'s ped beside its place and health.
    pub fn world_control(&mut self, id: u8, info: ControlInfo) {
        self.side.world.borrow_mut().set_control(id, info);
    }

    /// SixM v0.4 (protocol 35): what player `id` wears of its own, as its game said, and what scripts put on it.
    pub fn world_clothes(&mut self, id: u8, own: Option<&[revived_proto::outfit::Item]>, held: Option<&[revived_proto::outfit::Item]>) {
        self.side.world.borrow_mut().set_clothes(id, own, held);
    }

    /// SixM v0.2 (protocol 17): player `id`'s wanted level as the server holds it now.
    pub fn world_wanted(&mut self, id: u8, level: u8) {
        self.side.world.borrow_mut().set_wanted(id, level);
    }

    /// SixM v0.2 (protocol 17): the server's wanted rules: `default` for every routing bucket not in `buckets`.
    pub fn world_wanted_rules(&mut self, default: WantedRules, buckets: &[(u8, WantedRules)]) {
        self.side.world.borrow_mut().set_wanted_rules(default, buckets);
    }

    /// SixM v0.2 (protocol 7): a game event from player `source` (`weaponDamageEvent`, `explosionEvent`,
    /// `startProjectileEvent`): every handler runs with `source` set and the arguments `(sender, data)`. Returns
    /// true if one called `CancelEvent`.
    pub fn trigger_game_event(&mut self, source: u8, event: &str, data: ScriptValue) -> bool {
        let args = vec![ScriptValue::Int(i64::from(source)), data];
        self.engine.trigger_event_from(u32::from(source), event, args)
    }

    /// SixM v0.2: whether any running resource handles `event` (`AddEventHandler`).
    pub fn has_handler(&self, event: &str) -> bool {
        self.engine.has_handler(event)
    }

    /// SixM v0.2: FiveM's `entityCreating` for an ambient NPC or car a host's game made: every handler runs with the
    /// entity's handle as its argument; `GetEntityModel`, `GetEntityCoords`, `GetEntityType`,
    /// `GetEntityPopulationType`, `GetEntityRoutingBucket` and `NetworkGetEntityOwner` (the host) read it there.
    /// The handle lasts only while the handlers run: ambient entities are the host's, not the server's. Returns
    /// true if one called `CancelEvent` (the server drops the entity and asks the host's game to delete it).
    pub fn ambient_creating(&mut self, info: EntityInfo, population: u8) -> bool {
        let Some(h) = self.side.world.borrow_mut().begin_creating(info, population) else { return false };
        let canceled = self.engine.trigger_event("entityCreating", vec![ScriptValue::Int(i64::from(h))]);
        self.side.world.borrow_mut().end_creating(h);
        canceled
    }

    /// SixM v0.2 (protocol 7): an event about player `source` (`baseevents:onPlayerKilled` and the like) with
    /// `source` set, to every handler. Returns true if one called `CancelEvent`.
    pub fn trigger_player_event(&mut self, source: u8, event: &str, args: Vec<ScriptValue>) -> bool {
        self.engine.trigger_event_from(u32::from(source), event, args)
    }

    /// Running resources.
    pub fn resources(&self) -> Vec<String> {
        self.engine.resources()
    }

    pub fn start_runtime_measurement(&mut self, name: &str) -> Result<(), &'static str> {
        self.engine.start_runtime_measurement(name)
    }

    pub fn finish_runtime_measurement(&mut self, name: &str) -> Result<RuntimeMeasurement, &'static str> {
        self.engine.finish_runtime_measurement(name)
    }

    pub fn runtime_usage(&self, name: &str) -> Option<RuntimeUsage> {
        self.engine.runtime_usage(name)
    }

    pub fn stats(&self, name: &str) -> Option<ResourceStats> {
        self.engine.stats(name)
    }

    /// SixM: resources that stayed over their time or memory budget since the last call. The host logs
    /// each one and stops those marked [`LimitNotice::stop`].
    pub fn take_limit_notices(&mut self) -> Vec<LimitNotice> {
        self.engine.take_limit_notices()
    }
}

impl Runtime for LuaRuntime {
    fn restart_source_limit(&self) -> u64 { (self.limits().memory / 2) as u64 }

    fn preflight_restart(
        &self, resource: &Resource, budget: &mut RestartSourceBudget,
    ) -> Result<Option<PreparedRestartSources>, String> {
        let limit = self.limits().memory;
        let mut compiler = None;
        let mut sources = Vec::new();
        for file in resource.shared_scripts.iter().chain(resource.scripts(ScriptKind::Server)) {
            let lower = file.to_ascii_lowercase();
            let lua_file = lower.ends_with(".lua");
            let js_file = lower.ends_with(".js");
            let check = if lua_file { "Lua restart preflight" } else if js_file { "JavaScript restart staging" } else { "restart staging" };
            let bytes_left = budget.next_entry().map_err(|e| format!("{check}, {file}: {e}"))?;
            let text = resource.read_script(self.root(), file, bytes_left.min(sixm_lua_core::MAX_RESOURCE_FILE))
                .map_err(|e| format!("{check}, {e}"))?;
            budget.record_bytes(text.len() as u64).map_err(|e| format!("{check}, {file}: {e}"))?;
            if lua_file {
                if compiler.is_none() {
                    let lua = mlua::Lua::new();
                    lua.set_memory_limit(limit).map_err(|e| format!("Lua restart preflight: {e}"))?;
                    compiler = Some(lua);
                }
                compiler.as_ref().expect("Lua compiler initialized").load(&sixm_lua_core::dialect::plain(&text)[..])
                    .set_name(sixm_lua_core::chunk_name(&resource.name, file))
                    .set_mode(mlua::chunk::ChunkMode::Text).into_function()
                    .map_err(|e| format!("{check}, {file}: {e}"))?;
            } else if js_file {
                sixm_js::check_syntax(&text, &sixm_lua_core::chunk_name(&resource.name, file), limit)
                    .map_err(|e| format!("{check}, {file}: {e}"))?;
            }
            sources.push((file.clone(), text.into()));
        }
        Ok(Some(PreparedRestartSources::new(resource, sources)))
    }

    fn start_prepared(&mut self, resource: &Resource, prepared: PreparedRestartSources) -> Result<(), String> {
        let sources = prepared.into_sources(resource)?;
        self.starting(resource, |e| e.start_prepared_restart(resource, sources))
    }

    fn start(&mut self, resource: &Resource) -> Result<(), String> {
        self.starting(resource, |e| e.start(resource))
    }

    fn stop(&mut self, resource: &Resource) {
        self.engine.stop(resource);
        // SixM v0.3: a resource that stops while it defers a join can no longer finish: the join is refused.
        let waiting: Vec<u32> = self.side.connecting.borrow().iter().filter(|(_, c)| c.deferring.contains(&resource.name)).map(|(t, _)| *t).collect();
        for t in waiting {
            self.side.decide(t, Err(format!("a server script ({}) stopped while checking your connection", resource.name)));
        }
        self.side.world.borrow_mut().release(&resource.name); // SixM v0.4: its entities go with it
        self.side.http.borrow_mut().stop(&resource.name); // SixM v0.4: and its HTTP handler and requests
    }

    fn found(&mut self, names: Vec<String>) {
        self.engine.set_known_resources(names);
    }

    fn folders(&mut self, folders: Vec<(String, std::path::PathBuf)>) {
        self.engine.set_resource_folders(folders);
    }

    fn permit_files(&mut self, resource: &str, write: bool, target: &str) {
        self.engine.permit_files(resource, if write { FileAccess::Write } else { FileAccess::Read }, target);
    }

    fn stand_ins(&mut self, provided: std::collections::BTreeMap<String, String>) {
        self.engine.set_stand_ins(provided);
    }

    fn running_sources(&self, resource: &Resource) -> Option<PreparedRestartSources> {
        Some(PreparedRestartSources::new(resource, self.engine.running_sources(&resource.name)?))
    }

    fn convar_is_kept(&self, name: &str) -> bool {
        self.engine.convar_is_kept(name)
    }

    fn permit_convar(&mut self, resource: &str, name: &str) {
        self.engine.permit_convar(resource, name);
    }

    fn convar(&mut self, name: &str, value: &str) {
        // SixM v0.4: scripts read the database's name in it, but not its address and password.
        let shown = db::for_scripts(name, value);
        self.engine.convar(name, shown.as_deref().unwrap_or(value));
        self.side.db.borrow_mut().convar(name, value);
        // SixM v0.4: the HTTP allowlist and limits.
        if let Some(warn) = self.side.http.borrow_mut().convar(name, value) {
            self.engine.log("http", true, warn);
        }
    }

    fn usage_report(&self, name: Option<&str>) -> Result<Vec<String>, String> {
        let names = match name {
            Some(n) => vec![n.to_string()],
            None => self.resources(),
        };
        let mut rows: Vec<(String, RuntimeUsage)> = names.into_iter().filter_map(|n| self.runtime_usage(&n).map(|u| (n, u))).collect();
        if rows.is_empty() {
            return match name {
                Some(n) => Err(format!("{n} is not running")),
                None => Ok(vec!["no resources are running".into()]),
            };
        }
        rows.sort_by(|a, b| b.1.tick_us.cmp(&a.1.tick_us).then_with(|| a.0.cmp(&b.0)));
        let ms = |us: u64| us as f64 / 1000.0;
        let mib = |b: usize| b as f64 / (1024.0 * 1024.0);
        let mut out = vec![format!("{:<28} {:>8} {:>8} {:>7} {:>9} {:>7}  state", "resource", "ms/tick", "max ms", "budget", "MiB", "limit")];
        for (n, u) in &rows {
            let state = match (u.over, u.budget.action) {
                (true, _) => "over its budget",
                (_, LimitAction::Off) => "ok (not limited)",
                _ => "ok",
            };
            out.push(format!(
                "{n:<28} {:>8.2} {:>8.2} {:>7} {:>9.1} {:>7}  {state}",
                ms(u.tick_us),
                ms(u.tick_max_us),
                u.budget.tick.as_secs_f64() * 1000.0,
                mib(u.memory_bytes),
                u.budget.memory / (1024 * 1024),
            ));
        }
        if name.is_none() {
            let (time, memory) = rows.iter().fold((0, 0), |(t, m), (_, u)| (t + u.tick_us, m + u.memory_bytes));
            out.push(format!("{:<28} {:>8.2} {:>8} {:>7} {:>9.1}", format!("total ({})", rows.len()), ms(time), "", "", mib(memory)));
        }
        Ok(out)
    }

    fn profiler(&mut self, args: &[String], dir: &std::path::Path) -> Result<Vec<String>, String> {
        self.engine.profiler_command(args, dir)
    }

    fn resource_limit(&mut self, args: &[String]) -> Result<Vec<String>, String> {
        const USAGE: &str = "usage: resource_limit [<resource or *> [default | tick=<ms> memory=<MiB> action=<off|warn|stop> after=<seconds>]]";
        let Some(target) = args.first() else {
            let (default, named) = self.engine.budgets();
            let mut out = vec![format!("* {default}")];
            out.extend(named.iter().map(|(n, b)| format!("{n} {b}")));
            return Ok(out);
        };
        if target.is_empty() || target.contains('=') || target.starts_with('[') {
            return Err(USAGE.into());
        }
        let name = (target != "*").then_some(target.as_str());
        match (&args[1..], name) {
            ([], _) => {}
            ([word], Some(n)) if word.eq_ignore_ascii_case("default") => {
                self.engine.reset_budget(n);
            }
            (words, _) => self.engine.change_budget(name, BudgetChange::parse(words).map_err(|e| format!("{e}; {USAGE}"))?),
        }
        Ok(vec![match name {
            Some(n) => format!("{n} {}", self.engine.budget(n)),
            None => format!("* {}", self.engine.budgets().0),
        }])
    }

    fn command(&self, name: &str) -> Option<bool> {
        self.engine.command(name)
    }

    fn commands(&self) -> Vec<String> {
        self.engine.commands()
    }

    fn run_command(&mut self, source: u32, name: &str, args: &[String], raw: &str) -> Result<(), String> {
        self.engine.run_command(source, name, args, raw)
    }
}
