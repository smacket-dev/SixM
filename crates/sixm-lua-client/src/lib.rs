//! SixM's client-side Lua runtime: runs the `shared_scripts` and `client_scripts` of the server's resources.
//!
//! [`ClientScripts`] is everything a client needs between its connection and the game:
//!
//! - it downloads resources' client files from the server and starts and stops them as the server says
//!   (protocol 6, [`revived_net::resources`]);
//! - it runs them in the shared engine ([`sixm_lua_core`]): the same sandbox, time and memory budgets and
//!   cleanup as the server's scripts;
//! - it carries network events both ways (`TriggerServerEvent`, and server events to handlers of resources
//!   that called `RegisterNetEvent`, with `source` 65535 as FiveM documents), and state bags
//!   (`LocalPlayer.state`, `Player(id).state`, `GlobalState`) through [`revived_net::statebag::StateView`];
//! - game natives (entities, health and armour, weapons, models, spawning, vehicles, clock, weather, notifications
//!   and help text) go through [`GameHost`], which the game client implements; [`MockHost`] stands in for the
//!   game in tests and the bot. A group the host turns off does nothing and logs why once per native;
//! - map and screen helpers (blips, markers, 2D and 3D text, rectangles, subtitles) go through the same host,
//!   and key mappings (`RegisterKeyMapping`, [`keys`]) run commands from the keys the host reads, with the
//!   player's bindings saved where [`ClientScripts::with_key_bindings`] says.
//!
//! No I/O and no clock: the caller feeds it every [`LinkEvent`], calls [`ClientScripts::tick`] once a frame
//! and sends the events it returns. The script API follows FiveM's public documentation, not its source.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;

use revived_net::latent::{LatentReceiver, LatentSender};
use revived_net::proto::netevent::{pack, split, unpack, Arg, Reassembly, AMBIENT_REMOVE_EVENT, FUNC_CALL_EVENT, FUNC_DROP_EVENT, FUNC_REPLY_EVENT, HANDOVER_EVENT, MAX_EVENT_PAYLOAD, MAX_HANDOVER_JSON, WARNING_EVENT, WARNING_GONE_EVENT};
use revived_net::proto::convar::ConvarView;
use revived_net::proto::{BagId, EntityWrite, Event, NetId, PlayerState};
use revived_net::resources::{ClientResources, ResourceAction};
use revived_net::statebag::{StateChange, StateView};
use revived_net::LinkEvent;
use sixm_lua_core::mlua::{self, Lua, MultiValue, Table, Value};
use sixm_lua_core::{latent, script_error as lua_err, Bag, ConsoleCall, Engine, Extension, NetOut, ResHandle, ScriptValue, Side, SERVER_SOURCE};

pub use sixm_lua_core::{FileSource, Limits, LogLine, ResourceStats, RuntimeUsage};

/// The server, among the peers whose functions scripts here may hold ([`Engine::net_args`]).
const SERVER_PEER: u8 = 0;

const CLIENT_PRELUDE: &str = concat!(include_str!("client.lua"), "\n", include_str!("../../sixm-lua-core/src/cars.lua"));

pub mod warning; // SixM v0.6: moderators' warnings
pub mod captures; // SixM v0.6: screenshots and crash reports
mod voice; // SixM v0.3: voice natives (protocol 9)
mod outfit; // SixM v0.4: what peds are to wear (protocol 35)
mod orders; // SixM v0.4: what server scripts have this game do (protocol 31)
mod fighter; // SixM v0.2: the server's health and weapons in this game
mod cars; // SixM v0.2: cars' damage, parts, plates and fuel (protocol 38)
mod entities; // SixM v0.2: the server's network entities in this game
mod effects; // SixM v0.2: explosions, fires and particle effects (protocol 18)
mod game;
mod nui; // SixM v0.5: browser UI natives
mod textbox; // SixM v0.5: the on-screen text box and the player's language
mod host;
pub mod map; // SixM v0.2 (protocol 12): the server's map state for the player's routing bucket
pub mod controls;
pub mod keys;

pub use entities::{RemoteVehicle, KEEP_M as NET_ENTITY_KEEP_M, MAKES_PER_FRAME, MAX_SHOWN as MAX_NET_ENTITIES_SHOWN, REMOVES_PER_FRAME, SHOW_M as NET_ENTITY_SHOW_M};
pub use effects::{DEFAULT_PTFX_ASSET, MAX_TRACKED as MAX_TRACKED_EFFECTS};
pub use fighter::Vitals;
pub use game::{hash_key, MAX_BLIPS, MAX_CHECKPOINTS, MAX_CHECKPOINTS_PER_RESOURCE, MAX_DRAWS, MAX_TAGS, MAX_TAGS_PER_RESOURCE};
pub use textbox::language_number;
pub use nui::{CALLBACK_EVENT_PREFIX, NUI_JSON};
pub use sixm_nui;
pub use host::{
    remote_ped, remote_player, AnimPlay, AttachTo, ScenarioPlay, BONE_TAG, REMOTE_PED_BASE,
    edit_feature, PartSlot,
    Align, Anchor, Blip, BlipAt, BlipInfo, BlockedControls, ClearArea, Density, Draw, Entity, EntityInfo, EntityKind, Explosion, Feature, Frame, FxAt, GameHost, HostError, HostResult, Key, LocalBody, Mapper, Marker,
    MockArms, MockHost, ModelInfo, Motion, Ptfx, SoundHandle, SoundSource, SoundSpec, Stroke, TextBoxEnd, TextBoxSpec, TextStyle, VehicleControl, Weather, FIRST_BLIP, LOCAL_PED,
};
pub use keys::{Bind, Device, KeyMapping, Rebind};
pub use map::MapSync;

fn bag_id(b: Bag) -> Option<BagId> {
    match b {
        Bag::Global => Some(BagId::Global),
        Bag::Player(id) => Some(BagId::Player(id)),
        Bag::Entity(id) => NetId::from_script(i64::from(id)).map(BagId::Entity),
    }
}

/// What only the client's scripts reach.
pub(crate) struct ClientSide {
    host: RefCell<Box<dyn GameHost>>,
    me: Cell<Option<u8>>,
    /// Players this client knows (itself included), by server ID.
    players: RefCell<BTreeMap<u8, String>>,
    /// `TriggerServerEvent` calls: (resource, name, packed arguments, the functions in them).
    server_events: RefCell<Vec<(String, String, Vec<u8>, NetOut)>>,
    /// SixM v0.4 (protocol 21): `TriggerLatentServerEvent` calls (id, name, bytes a second, packed arguments, the
    /// functions in them), and the latent events on their way.
    latent_events: RefCell<Vec<(u32, String, u32, Vec<u8>, NetOut)>>,
    latent: Rc<RefCell<latent::Book>>,
    /// Entities each resource created (deleted when it stops).
    owned: RefCell<BTreeMap<String, BTreeSet<Entity>>>,
    /// Models each resource asked for (released when it stops).
    models: RefCell<BTreeMap<String, BTreeSet<u64>>>,
    /// SixM v0.2 (protocol 25): resources that keep the player's long guns off its back.
    back_hidden: RefCell<BTreeSet<String>>,
    /// SixM v0.4: resources that keep SixM's own name tags off other players (`SixM.ShowNameTags`).
    tags_hidden: RefCell<BTreeSet<String>>,
    /// SixM v0.4: the other players near enough to be in this game, as it shows them now.
    remotes: RefCell<BTreeMap<u8, PlayerState>>,
    /// Blips scripts made: handle -> (resource, what it is now).
    blips: RefCell<BTreeMap<Blip, (String, BlipInfo)>>,
    next_blip: Cell<Blip>,
    /// What scripts drew this tick.
    draws: RefCell<Vec<Draw>>,
    /// SixM v0.4: checkpoints and gamer tags, drawn every frame until they are taken away, and the peds of the tags the
    /// host was last told to watch.
    checkpoints: RefCell<game::checkpoint::Checkpoints>,
    tags: RefCell<game::gamertag::Tags>,
    watched: RefCell<BTreeSet<Entity>>,
    /// Key mappings and the player's bindings.
    keys: RefCell<keys::Keys>,
    /// `IsControlJustPressed` and the like.
    controls: RefCell<controls::Controls>,
    /// SixM v0.4: the controls scripts turned off in this frame.
    blocked: RefCell<controls::Blocked>,
    /// SixM v0.4: the screen fade.
    fade: RefCell<game::Fade>,
    /// Keys whose "can't read" reason was logged.
    keys_said: RefCell<BTreeSet<String>>,
    /// SixM v0.3: voice controls, shared with the voice engine (voice.rs).
    voice: RefCell<sixm_voice::Control>,
    /// SixM v0.5: the browser UI (pages, messages, callbacks, focus).
    nui: RefCell<sixm_nui::Nui>,
    /// SixM v0.2 (protocol 15): scripts' sound ids, other players' sounds playing here, events for the server.
    sounds: RefCell<game::sound::Sounds>,
    /// SixM v0.5: the on-screen text box and what each resource got from it.
    boxes: RefCell<textbox::Boxes>,
    /// The game client finished (or skipped) its asset sync: loading screens may close once resources start.
    assets_ready: Cell<bool>,
    /// SixM v0.2 (protocol 18): fires and particle effects scripts started, and others' (effects.rs).
    fx: RefCell<effects::Fx>,
    /// SixM v0.2 (protocol 13): animations, scenarios, props and attachments (game/anim.rs).
    anims: RefCell<game::anim::Book>,
    /// SixM v0.2 (protocol 26): the server's pickups and their props (game/pickup.rs).
    pickups: RefCell<game::pickup::Props>,
    /// SixM v0.2: network entities and their copies in this game (entities.rs).
    net: RefCell<entities::NetEntities>,
    burn: RefCell<cars::Burn>,
    /// SixM v0.2: the server's health and weapons for the local player (fighter.rs).
    fighter: RefCell<fighter::Fighter>,
    /// SixM v0.4 (protocol 31): what the server's scripts have this game do (orders.rs).
    orders: RefCell<orders::Orders>,
    /// SixM v0.4 (protocol 35): what peds are to wear (outfit.rs), and what FiveM's clothing numbers stand for.
    clothes: RefCell<outfit::Clothes>,
    clothing: RefCell<sixm_lua_core::clothing::Clothing>,
    /// SixM v0.2 (protocol 17): other players' wanted levels as the server relays them, the wanted rules of this
    /// player's routing bucket (max, services off), and the limits client scripts set on top of them.
    wanted_seen: RefCell<BTreeMap<u8, u8>>,
    wanted_server: Cell<(u8, u32)>,
    wanted_script: Cell<(u8, u32)>,
    /// SixM v0.2: this frame's density multipliers (lowest set), the last ones given to the host, and the scenario
    /// types scripts turned off.
    density: RefCell<Density>,
    density_sent: Cell<Density>,
    scenarios_off: RefCell<BTreeSet<u32>>,
}

impl ClientSide {
    /// SixM v0.2 (protocol 17): on join and on close, forget the last server's wanted rules, other players'
    /// levels and the limits client scripts set there, and give the game back the title's own maximum and police
    /// dispatch. A limit a script set on one server must not apply on the next.
    fn wanted_reset(&self) {
        let none = (revived_net::proto::MAX_WANTED_LEVEL, 0);
        self.wanted_seen.borrow_mut().clear();
        self.wanted_server.set(none);
        if self.wanted_script.replace(none) != none {
            let _ = self.host.borrow_mut().set_wanted_limits(none.0, none.1);
        }
    }
}

impl Extension for ClientExt {
    fn natives(&self, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
        client_natives(&self.0, res, lua, n)?;
        voice::install(&self.0, res, lua, n)?; // SixM v0.3: voice targets, channels, ranges, volumes
        effects::install(&self.0, res, lua, n)?; // SixM v0.2 (protocol 18): explosions, fires, particle effects
        game::natives(&self.0, res, lua, n)?;
        textbox::natives(&self.0, res, lua, n)?;
        nui::natives(&self.0, res, lua, n)
    }
    fn prelude(&self) -> &'static str {
        CLIENT_PRELUDE
    }
    fn check_state_write(&self, bag: Bag) -> Result<(), String> {
        match bag {
            Bag::Player(id) if self.0.me.get() == Some(id) => Ok(()),
            Bag::Player(_) => Err("a client may only write its own player's state bag (LocalPlayer.state)".into()),
            Bag::Global => Err("GlobalState is read-only on clients".into()),
            Bag::Entity(id) => {
                let n = self.0.net.borrow();
                match NetId::from_script(i64::from(id)).and_then(|id| n.view().get(id)) {
                    None => Err("there is no such network entity any more".into()),
                    Some(e) if Some(e.owner) == self.0.me.get() => Ok(()),
                    Some(_) => Err("only the player who owns an entity may write its replicated state (state:set(key, value, false) keeps a value here)".into()),
                }
            }
        }
    }
    fn send_net(&self, _peer: u8, resource: &str, name: &str, payload: Vec<u8>, out: NetOut) {
        self.0.server_events.borrow_mut().push((resource.into(), name.into(), payload, out));
    }
    fn can_read_entity_state(&self, handle: u32) -> bool {
        NetId::from_script(i64::from(handle)).is_some_and(|id| self.0.net.borrow().view().get(id).is_some())
    }
}

struct ClientExt(Rc<ClientSide>);

/// A player argument as a server ID: an integer, a float with no fraction, or a numeric string.
fn player_arg(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        Value::Number(n) if n.fract() == 0.0 => Some(*n as i64),
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse().ok()),
        _ => None,
    }
}

fn client_natives(side: &Rc<ClientSide>, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let w = Rc::downgrade(side);
    let ctx = {
        let res = res.clone();
        move || -> mlua::Result<(Rc<ClientSide>, ResHandle)> {
            res.check()?;
            let side = w.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
            Ok((side, res.clone()))
        }
    };

    let c = ctx.clone();
    n.set("trigger_server", lua.create_function(move |_, (event, args): (String, MultiValue)| {
        let (side, res) = c()?;
        let (payload, out) = res.pack_event(&event, &args).map_err(|e| lua_err(format!("TriggerServerEvent {event}: {e}")))?;
        side.server_events.borrow_mut().push((res.name().to_string(), event, payload, out));
        Ok(())
    })?)?;

    // SixM v0.4 (protocol 21): TriggerLatentServerEvent(name, bps, ...).
    latent::install(n, lua, &side.latent, res)?;
    let c = ctx.clone();
    n.set("trigger_latent_server", lua.create_function(move |_, (event, bps, args): (String, Value, MultiValue)| {
        let (side, res) = c()?;
        let what = |e: String| lua_err(format!("TriggerLatentServerEvent {event}: {e}"));
        let bps = latent::rate_arg(&bps).map_err(what)?;
        let (payload, out) = res.pack_latent_event(&event, &args).map_err(what)?;
        let id = side.latent.borrow_mut().start(res.name(), payload.len()).map_err(what)?;
        side.latent_events.borrow_mut().push((id, event, bps, payload, out));
        Ok(id)
    })?)?;

    let c = ctx.clone();
    n.set("me", lua.create_function(move |_, ()| Ok(c()?.0.me.get().map_or(-1, i64::from)))?)?;

    let c = ctx.clone();
    n.set("server_id", lua.create_function(move |_, p: Value| {
        let (side, _) = c()?;
        Ok(match player_arg(&p) {
            Some(-1) => side.me.get().map_or(-1, i64::from),
            Some(id) if u8::try_from(id).is_ok_and(|id| side.players.borrow().contains_key(&id)) => id,
            _ => -1,
        })
    })?)?;

    let c = ctx.clone();
    n.set("from_server_id", lua.create_function(move |_, p: Value| {
        let (side, _) = c()?;
        Ok(match player_arg(&p) {
            Some(id) if u8::try_from(id).is_ok_and(|id| side.players.borrow().contains_key(&id)) => id,
            _ => -1,
        })
    })?)?;

    // SixM v0.2: another player's ped handle (host::remote_ped); 0 for a player this client doesn't know.
    let c = ctx.clone();
    n.set("remote_ped", lua.create_function(move |_, p: Value| {
        let (side, _) = c()?;
        Ok(match player_arg(&p).and_then(|id| u8::try_from(id).ok()) {
            Some(id) if side.me.get() != Some(id) && side.players.borrow().contains_key(&id) => host::remote_ped(id),
            _ => 0,
        })
    })?)?;

    let c = ctx.clone();
    n.set("active_players", lua.create_function(move |lua, ()| {
        let (side, _) = c()?;
        let ids: Vec<i64> = side.players.borrow().keys().map(|i| i64::from(*i)).collect();
        lua.create_sequence_from(ids)
    })?)?;

    let c = ctx.clone();
    n.set("player_name", lua.create_function(move |_, p: Value| {
        let (side, _) = c()?;
        let id = match player_arg(&p) {
            Some(-1) => side.me.get(),
            Some(id) => u8::try_from(id).ok(),
            None => None,
        };
        Ok(id.and_then(|id| side.players.borrow().get(&id).cloned()))
    })?)?;

    let c = ctx.clone();
    n.set("chat_line", lua.create_function(move |_, text: String| {
        let (side, _) = c()?;
        side.host.borrow_mut().chat_line(&text);
        Ok(())
    })?)?;

    let c = ctx;
    n.set("clear_chat", lua.create_function(move |_, ()| {
        let (side, _) = c()?;
        side.host.borrow_mut().clear_chat();
        Ok(())
    })?)?;
    Ok(())
}

/// SixM v0.4 (protocol 21): latent events client scripts may have on their way at once, and their payload bytes
/// together.
pub const MAX_LATENT_EVENTS: usize = 64;
pub const MAX_LATENT_BYTES: usize = 16 << 20;
/// Longest line `ExecuteCommand` sends to the server, without its `/`: what a chat event holds.
const MAX_COMMAND: usize = revived_net::proto::MAX_CHAT - 1;
/// Scripts waiting for the resources' other files start without them when nothing arrived for this long.
pub const FILES_QUIET_MS: u64 = 30_000;

/// The most a screenshot may be, whatever the server says (`sixm_assets::upload::HARD_MAX`).
const MAX_UPLOAD: usize = 16 << 20;

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClientScriptStats {
    /// Server events no resource registered (dropped, as FiveM does).
    pub unregistered_events: u64,
    /// Server events whose arguments didn't unpack.
    pub malformed_events: u64,
    /// `TriggerServerEvent` calls sent.
    pub sent_events: u64,
    /// SixM v0.4: `TriggerLatentServerEvent` calls accepted.
    pub latent_events: u64,
    /// SixM v0.2: ambient spawns the server's scripts canceled and asked this game to delete.
    pub ambient_removed: u64,
}

/// The client's script runtime: downloads, engine, events and state bags. See the crate docs.
pub struct ClientScripts {
    engine: Engine,
    side: Rc<ClientSide>,
    downloads: ClientResources,
    /// The names started resources answer to besides their own (`provide`), with which do.
    provided: BTreeMap<String, BTreeSet<String>>,
    /// The resources' other files are still on their way ([`ClientScripts::files_coming`]).
    files_coming: bool,
    /// When scripts began to wait for those files, or last saw more of them arrive.
    files_heard: Option<u64>,
    files_seen: f64,
    reassembly: Reassembly,
    /// SixM v0.4 (protocol 21): latent events both ways, and how many parts the connection has room for.
    latent_in: LatentReceiver,
    latent_out: LatentSender,
    latent_room: usize,
    state: StateView,
    /// SixM v0.4 (protocol 28): the server's replicated convars.
    convars: ConvarView,
    changes: mpsc::Receiver<StateChange>,
    outbox: Vec<Event>,
    log: Vec<String>,
    pub stats: ClientScriptStats,
    /// SixM v0.6: screenshots and crash reports for the game client to send.
    uploads: Vec<captures::Upload>,
    /// SixM v0.6: the moderator's warning on the screen.
    warnings: warning::Warnings,
    crash: Option<CrashState>,
    /// Where resources' key-value stores go, a folder for each server, and the key this server proved.
    kvp: Option<PathBuf>,
    /// Lines of the player's console binds to run ([`Self::take_bound`]).
    bound: Vec<String>,
    server: Option<[u8; 32]>,
    /// The handover data as it comes, and the part expected next.
    handover: (String, i64),
}

/// SixM v0.6: the player's crash reports and their choice about sending them.
struct CrashState {
    reports: sixm_crash::Reports,
    consent: captures::CrashConsent,
    /// Offered to this session's server already (at most once a session).
    offered: bool,
}

impl ClientScripts {
    /// `cache` keeps downloaded files between sessions (see [`ClientResources::with_cache`]).
    pub fn new(limits: Limits, host: Box<dyn GameHost>, cache: Option<PathBuf>) -> Self {
        let limits = Limits { kvp: sixm_lua_core::KvpLimits::CLIENT, ..limits };
        let side = Rc::new(ClientSide {
            host: RefCell::new(host),
            me: Cell::new(None),
            players: RefCell::default(),
            server_events: RefCell::default(),
            latent_events: RefCell::default(),
            latent: Rc::new(RefCell::new(latent::Book::new(MAX_LATENT_EVENTS, MAX_LATENT_BYTES))),
            owned: RefCell::default(),
            models: RefCell::default(),
            back_hidden: RefCell::default(),
            tags_hidden: RefCell::default(),
            remotes: RefCell::default(),
            blips: RefCell::default(),
            next_blip: Cell::new(FIRST_BLIP),
            draws: RefCell::default(),
            keys: RefCell::default(),
            controls: RefCell::default(),
            blocked: RefCell::default(),
            fade: RefCell::default(),
            keys_said: RefCell::default(),
            voice: RefCell::default(),
            nui: RefCell::new(sixm_nui::Nui::new()),
            boxes: RefCell::default(),
            sounds: RefCell::default(),
            assets_ready: Cell::new(false),
            fx: RefCell::default(),
            anims: RefCell::default(),
            pickups: RefCell::default(),
            net: RefCell::default(),
            burn: RefCell::default(),
            fighter: RefCell::default(),
            orders: RefCell::default(),
            clothes: RefCell::default(),
            checkpoints: RefCell::default(),
            tags: RefCell::default(),
            watched: RefCell::default(),
            clothing: RefCell::default(),
            wanted_seen: RefCell::new(BTreeMap::new()),
            wanted_server: Cell::new((revived_net::proto::MAX_WANTED_LEVEL, 0)),
            wanted_script: Cell::new((revived_net::proto::MAX_WANTED_LEVEL, 0)),
            density: RefCell::default(),
            density_sent: Cell::new(Density::default()),
            scenarios_off: RefCell::default(),
        });
        // Client scripts come from the server, not a folder: the root is never read.
        let mut engine = Engine::new(std::path::Path::new(""), limits, Side::Client, Rc::new(ClientExt(side.clone())));
        // SixM v0.4: `.js` client and shared scripts run beside Lua, in the same registry.
        sixm_js::JsRuntime::install(&mut engine);
        let (tx, rx) = mpsc::channel();
        let mut state = StateView::default();
        state.add_change_handler(None, None, move |c| {
            let _ = tx.send(c.clone());
        });
        let downloads = match cache {
            Some(dir) => ClientResources::with_cache(dir),
            None => ClientResources::new(),
        };
        Self {
            engine,
            side,
            provided: BTreeMap::new(),
            downloads,
            files_coming: false,
            files_heard: None,
            files_seen: 0.0,
            reassembly: Reassembly::default(),
            latent_in: LatentReceiver::default(),
            latent_out: LatentSender::client(),
            latent_room: 0,
            state,
            convars: ConvarView::default(),
            changes: rx,
            outbox: Vec::new(),
            log: Vec::new(),
            stats: Default::default(),
            uploads: Vec::new(),
            warnings: Default::default(),
            crash: None,
            kvp: None,
            bound: Vec::new(),
            server: None,
            handover: Default::default(),
        }
    }

    /// SixM v0.6: crash reports the game client keeps in `reports`, offered to servers as `consent` says.
    pub fn with_crash_reports(mut self, reports: sixm_crash::Reports, consent: captures::CrashConsent) -> Self {
        self.crash = Some(CrashState { reports, consent, offered: false });
        self
    }

    /// SixM v0.6: screenshots and crash reports to send to the server's asset port, in order.
    pub fn take_uploads(&mut self) -> Vec<captures::Upload> {
        std::mem::take(&mut self.uploads)
    }

    /// SixM v0.6: the moderator's warning to show, and how far the key that confirms it has been held, 0..1.
    pub fn warning(&self) -> Option<(&warning::Warning, f32)> {
        self.warnings.shown()
    }

    /// SixM v0.6: once a frame while [`ClientScripts::warning`] shows one: whether the key that confirms it is down.
    pub fn hold_warning(&mut self, down: bool, now_us: u64) {
        if let Some(id) = self.warnings.hold(down, now_us) {
            self.log.push(format!("you confirmed warning {id}"));
            self.warning_read(id);
        }
    }

    fn warning_read(&mut self, id: String) {
        self.internal_to_server(warning::WARNING_READ_EVENT, &[Arg::Str(id.into_bytes())]);
    }

    /// A runtime-owned event to the server.
    fn internal_to_server(&mut self, name: &str, args: &[Arg]) {
        self.side.server_events.borrow_mut().push(("sixm".into(), name.to_string(), pack(args), NetOut::default()));
    }

    /// A line in the player's chat, and the log.
    fn tell(&mut self, text: &str) {
        self.side.host.borrow_mut().chat_line(text);
        self.log.push(text.to_string());
    }

    /// A part of the loading screen's handover data: its number, how many there are, and the JSON text.
    fn handover_part(&mut self, args: &[Arg]) {
        let [Arg::Int(n), Arg::Int(of), Arg::Str(piece)] = args else {
            self.stats.malformed_events += 1;
            return;
        };
        if *n == 0 {
            self.handover = Default::default();
        }
        let (text, expected) = &mut self.handover;
        let piece = std::str::from_utf8(piece).ok().filter(|p| n == expected && n < of && text.len() + p.len() <= MAX_HANDOVER_JSON);
        let Some(piece) = piece else {
            self.handover = Default::default();
            self.stats.malformed_events += 1;
            return;
        };
        text.push_str(piece);
        *expected += 1;
        if *expected < *of {
            self.side.nui.borrow_mut().handover_coming();
            return;
        }
        let (text, _) = std::mem::take(&mut self.handover);
        let Ok(serde_json::Value::Object(mut all)) = serde_json::from_str(&text) else {
            self.stats.malformed_events += 1;
            return;
        };
        let data = match all.remove("data") {
            Some(serde_json::Value::Object(d)) => d,
            _ => Default::default(),
        };
        let cursor = match all.remove("cursor") {
            Some(serde_json::Value::Array(names)) => names.iter().filter_map(|n| n.as_str().map(str::to_string)).collect(),
            _ => Vec::new(),
        };
        self.side.nui.borrow_mut().set_handover(sixm_nui::Handover { data, cursor });
    }

    /// SixM v0.6: a screenshot the server asked for: tell the player, capture, encode, queue the upload.
    fn screenshot(&mut self, args: &[Arg]) {
        let text = |a: Option<&Arg>| match a {
            Some(Arg::Str(b)) => String::from_utf8_lossy(b).into_owned(),
            _ => String::new(),
        };
        let token = text(args.first());
        if token.len() != 32 || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
            self.stats.malformed_events += 1;
            return;
        }
        let reason: String = text(args.get(1)).chars().filter(|c| !c.is_control()).take(200).collect();
        let max = match args.get(2) {
            Some(Arg::Int(n)) if *n > 0 => (*n as usize).min(MAX_UPLOAD),
            _ => 2 << 20,
        };
        let notice = captures::notice(&reason);
        self.tell(&notice);
        let _ = self.side.host.borrow_mut().notify(&notice);
        let shot = self.side.host.borrow_mut().capture_screen();
        let result = match shot {
            Ok(f) if captures::all_black(&f) => Err("the captured screen was all black (exclusive full screen or a minimised game)".to_string()),
            Ok(f) => captures::encode_jpeg(&f, max),
            Err(e) => Err(e.to_string()),
        };
        match result {
            Ok(body) => {
                self.log.push(format!("screenshot: {} bytes for the server", body.len()));
                self.uploads.push(captures::Upload { path: format!("/sixm/upload/v1/{token}"), content_type: "image/jpeg", body, report: None });
            }
            Err(why) => {
                self.log.push(format!("screenshot: couldn't take it: {why}"));
                self.internal_to_server(captures::SCREENSHOT_FAILED_EVENT, &[Arg::Str(token.into_bytes()), Arg::Str(why.into_bytes())]);
            }
        }
    }

    /// SixM v0.6: on joining, says there are crash reports (or sends them, with consent `always`).
    fn crash_on_join(&mut self) {
        let Some(c) = &mut self.crash else { return };
        c.offered = false;
        let consent = c.consent;
        let n = c.reports.pending().len();
        if n == 0 || consent == captures::CrashConsent::Never {
            return;
        }
        if consent == captures::CrashConsent::Always {
            self.offer_crash_reports();
            return;
        }
        let s = if n == 1 { "" } else { "s" };
        self.tell(&format!(
            "[SixM] The game saved {n} crash report{s} from an earlier session. Type /{} send to share {} with this server's admins (file paths, addresses and tokens are removed), /{0} show to read {1} first, or /{0} delete.",
            captures::CRASH_COMMAND,
            if n == 1 { "it" } else { "them" },
        ));
    }

    fn offer_crash_reports(&mut self) {
        let Some(c) = &mut self.crash else { return };
        let n = c.reports.pending().len().min(captures::MAX_REPORTS_PER_OFFER);
        if n == 0 || c.offered || self.side.me.get().is_none() {
            return;
        }
        c.offered = true;
        self.internal_to_server(captures::CRASH_OFFER_EVENT, &[Arg::Int(n as i64)]);
    }

    /// `/sixm_crash send|show|delete`.
    fn crash_command(&mut self, args: &[&str]) {
        let Some(c) = &self.crash else {
            self.tell("[SixM] Crash reports are off in this game.");
            return;
        };
        let pending = c.reports.pending();
        match args.first().map(|a| a.to_ascii_lowercase()).as_deref() {
            Some("send") if pending.is_empty() => self.tell("[SixM] There are no crash reports to send."),
            Some("send") if self.crash.as_ref().is_some_and(|c| c.offered) => self.tell("[SixM] The crash reports were already offered to this server."),
            Some("send") => {
                self.offer_crash_reports();
                self.tell("[SixM] Offering the crash reports to the server...");
            }
            Some("delete") => {
                let n = pending.iter().filter(|p| c.reports.delete(&p.name).is_ok()).count();
                self.tell(&format!("[SixM] Deleted {n} crash reports."));
            }
            Some("show") => {
                if pending.is_empty() {
                    self.tell("[SixM] There are no crash reports.");
                }
                let lines: Vec<String> = pending
                    .iter()
                    .map(|p| {
                        let summary = p.text.lines().find(|l| l.starts_with("message:") || l.starts_with("fault:")).unwrap_or("").trim().to_string();
                        format!("[SixM] {}: {summary} ({} bytes; the whole report is in the sixm-crash-reports folder)", p.name, p.text.len())
                    })
                    .collect();
                for l in lines {
                    self.tell(&l);
                }
            }
            _ => self.tell(&format!("[SixM] Usage: /{} send | show | delete", captures::CRASH_COMMAND)),
        }
    }

    /// SixM v0.6: the server's tickets for an offer: one upload per pending report, oldest first.
    fn crash_tickets(&mut self, args: &[Arg]) {
        let Some(c) = &self.crash else { return };
        let max = match args.first() {
            Some(Arg::Int(n)) if *n > 0 => *n as usize,
            _ => return,
        };
        let tokens: Vec<String> = args[1..]
            .iter()
            .filter_map(|a| match a {
                Arg::Str(b) if b.len() == 32 && b.iter().all(u8::is_ascii_hexdigit) => Some(String::from_utf8_lossy(b).into_owned()),
                _ => None,
            })
            .take(captures::MAX_REPORTS_PER_OFFER)
            .collect();
        let mut queued = 0;
        for (token, mut report) in tokens.iter().zip(c.reports.pending()) {
            sixm_crash::cut(&mut report.text, max);
            self.uploads.push(captures::Upload {
                path: format!("/sixm/upload/v1/{token}"),
                content_type: "text/plain",
                body: report.text.into_bytes(),
                report: Some(report.name),
            });
            queued += 1;
        }
        if queued > 0 {
            self.tell(&format!("[SixM] Sending {queued} crash reports to the server. Thank you."));
        }
    }

    /// SixM v0.3: share voice controls with the voice engine (the game client's net thread).
    pub fn with_voice(self, control: sixm_voice::Control) -> Self {
        *self.side.voice.borrow_mut() = control;
        self
    }

    /// The voice controls scripts change.
    pub fn voice(&self) -> sixm_voice::Control {
        self.side.voice.borrow().clone()
    }

    /// The game host, for tests and for the game client to update.
    pub fn with_host<R>(&self, f: impl FnOnce(&mut dyn GameHost) -> R) -> R {
        f(&mut **self.side.host.borrow_mut())
    }

    /// The engine, for stats and tests.
    pub fn engine(&mut self) -> &mut Engine {
        &mut self.engine
    }

    /// Running resources.
    pub fn resources(&self) -> Vec<String> {
        self.engine.resources()
    }

    /// Resources announced and still downloading (or waiting for one that is).
    pub fn downloading(&self) -> Vec<&str> {
        self.downloads.waiting()
    }

    /// The download counters.
    pub fn download_stats(&self) -> revived_net::resources::DeliveryStats {
        self.downloads.stats
    }

    /// State bags as this client holds them.
    pub fn state(&self) -> &StateView {
        &self.state
    }

    /// SixM v0.4 (protocol 28): the server's replicated convars, as `GetConvar` reads them.
    pub fn convars(&self) -> &ConvarView {
        &self.convars
    }

    /// Feed it every [`LinkEvent`] from the connection, in order.
    pub fn on_link_event(&mut self, ev: &LinkEvent) {
        match ev {
            LinkEvent::Joined { player_id, .. } => self.side.fighter.borrow_mut().reset(Some(*player_id)),
            LinkEvent::Closed(_) => self.side.fighter.borrow_mut().reset(None),
            LinkEvent::Event(e) => self.side.fighter.borrow_mut().on_event(e),
            _ => {}
        }
        match ev {
            LinkEvent::Joined { .. } => {
                self.side.orders.borrow_mut().reset(true);
                self.side.clothes.borrow_mut().reset(true);
            }
            LinkEvent::Closed(_) => {
                self.side.orders.borrow_mut().reset(false);
                self.side.clothes.borrow_mut().reset(false);
            }
            LinkEvent::Event(e) => {
                self.side.orders.borrow_mut().on_event(e);
                self.side.clothes.borrow_mut().on_event(e);
            }
            _ => {}
        }
        match ev {
            LinkEvent::Joined { player_id, players } => {
                self.side.me.set(Some(*player_id));
                self.side.nui.borrow_mut().session_started();
                let mut p = self.side.players.borrow_mut();
                p.clear();
                p.extend(players.iter().cloned());
                p.insert(*player_id, String::new());
                drop(p);
                self.state.clear();
                entities::reset(&self.side);
                self.engine.clear_entity_bags();
                self.state.me = Some(*player_id);
                self.reassembly.reset();
                self.latent_reset();
                self.functions_reset();
                textbox::reset(&self.side);
                effects::reset(&self.side); // SixM v0.2 (protocol 18)
                self.crash_on_join();
                self.warnings.reset();
                game::anim::reset(&self.side);
                game::pickup::reset(&self.side);
                game::sound::reset_remote(&self.side);
                self.side.wanted_reset();
            }
            LinkEvent::Closed(_) => {
                self.warnings.reset();
                self.latent_reset();
                self.functions_reset();
                entities::reset(&self.side);
                *self.side.burn.borrow_mut() = Default::default();
                self.state.clear();
                self.engine.clear_entity_bags();
                textbox::reset(&self.side);
                self.side.wanted_reset();
                game::anim::reset(&self.side);
                game::pickup::reset(&self.side);
                game::sound::reset_remote(&self.side);
                self.side.me.set(None);
                self.side.players.borrow_mut().clear();
                self.side.nui.borrow_mut().shutdown();
                effects::reset(&self.side);
            }
            // SixM v0.2 (protocol 18): others' and the server's explosions, fires and particle effects.
            LinkEvent::Event(
                e @ (Event::Explosion { .. } | Event::Fire { .. } | Event::FireOut { .. } | Event::FireClear { .. } | Event::Ptfx { .. } | Event::PtfxStop { .. }),
            ) => effects::on_event(&self.side, e),
            LinkEvent::Event(ev @ Event::Join { id, name }) => {
                entities::on_event(&self.side, ev);
                self.side.players.borrow_mut().insert(*id, name.clone());
            }
            LinkEvent::Event(ev @ Event::Leave { id }) => {
                entities::on_event(&self.side, ev);
                if self.side.me.get() != Some(*id) {
                    self.side.players.borrow_mut().remove(id);
                    game::anim::player_left(&self.side, *id);
                    self.side.tags.borrow_mut().player_left(*id);
                }
                self.side.wanted_seen.borrow_mut().remove(id);
                game::sound::on_event(&self.side, ev);
            }
            // SixM v0.2 (protocol 17): `GetPlayerWantedLevel` of other players, and the bucket's wanted rules.
            LinkEvent::Event(Event::Wanted { id, level }) => {
                if self.side.players.borrow().contains_key(id) {
                    self.side.wanted_seen.borrow_mut().insert(*id, *level);
                }
            }
            LinkEvent::Event(Event::WantedRules { max, dispatch_off }) => {
                self.side.wanted_server.set((*max, *dispatch_off));
            }
            // SixM v0.2 (protocol 15): sounds other players' scripts play near this one.
            LinkEvent::Event(ev @ (Event::SoundPlay { .. } | Event::SoundStop { .. })) => game::sound::on_event(&self.side, ev),
            LinkEvent::Event(Event::ScriptEvent { head, data }) => {
                if let Some((name, payload)) = self.reassembly.push(head.clone(), data.clone()) {
                    self.server_event(&name, &payload);
                }
            }
            // SixM v0.4 (protocol 21): a part of a latent event; whole, it is an event like any other.
            LinkEvent::Event(Event::Latent { id, part, data }) => {
                if let Some((name, payload)) = self.latent_in.push(*id, part.clone(), data) {
                    self.server_event(&name, &payload);
                }
            }
            // SixM v0.2 (protocol 26): pickups; a routing bucket's go with its map state.
            LinkEvent::Event(e @ (Event::Pickup { .. } | Event::PickupOut { .. } | Event::MapReset)) => game::pickup::on_event(&self.side, e),
            // SixM v0.2 (protocol 13): other players' and server scripts' animations and attachments.
            LinkEvent::Event(e) if game::anim::server_event(&self.side, e) => {}
            // SixM v0.4 (protocol 28): `setr` convars. On a join they come ahead of the resources that read them.
            LinkEvent::Event(Event::Convars { parts }) => {
                for (name, value) in self.convars.apply(parts) {
                    self.engine.convar_changed(&name, value.as_deref());
                }
            }
            LinkEvent::Event(e) => {
                entities::on_event(&self.side, e);
                self.state.apply_event(e);
                // Another bucket may use the same id at once: the old entity's state must not show on it.
                if let Event::NetDelete { net } = e {
                    self.flush();
                    self.engine.clear_bag(Bag::Entity(net.to_script() as u32));
                }
            }
            LinkEvent::Entities { server_time_us, writes } => {
                entities::on_writes(&self.side, *server_time_us, writes);
                return; // nothing else listens to these, and they come many times a second
            }
            _ => {}
        }
        let actions = self.downloads.on_link_event(ev);
        self.run_resources(actions);
        // After the last session's resources stopped, so no listener runs for settings that merely ended.
        if matches!(ev, LinkEvent::Joined { .. } | LinkEvent::Closed(_)) {
            self.convars.clear();
            self.engine.clear_convars();
            // Half the key is plenty to tell servers apart, and keeps the path short.
            let dir = self.kvp.as_ref().zip(self.server.filter(|_| matches!(ev, LinkEvent::Joined { .. })));
            self.engine.set_kvp_dir(dir.map(|(base, key)| base.join(&revived_net::proto::hex32(&key)[..32])));
        }
        self.outbox.extend(self.downloads.wants());
        self.flush();
    }

    fn tell_stand_ins(&mut self) {
        let first = |(other, by): (&String, &BTreeSet<String>)| Some((other.clone(), by.first()?.clone()));
        self.engine.set_stand_ins(self.provided.iter().filter_map(first).collect());
    }

    fn run_resources(&mut self, actions: Vec<ResourceAction>) {
        if !actions.is_empty() {
            // So `GetResourceState` tells one that starts later from one the server doesn't run.
            self.engine.set_known_resources(self.downloads.announced().map(str::to_string).collect());
        }
        for action in actions {
            self.drain_log();
            match action {
                ResourceAction::Start { name, files, exports, provides } => {
                    for other in provides {
                        // The first by name, as on the server.
                        self.provided.entry(other).or_default().insert(name.clone());
                    }
                    self.tell_stand_ins();
                    // The page opens first, so messages sent while the scripts start wait for it.
                    self.side.nui.borrow_mut().resource_started(&name);
                    if let Err(e) = self.engine.start_sources_with(&name, files, &exports) {
                        self.side.nui.borrow_mut().resource_stopped(&name);
                        self.log.push(format!("[{name}] couldn't start: {e}"));
                    } else {
                        self.log.push(format!("started {name}"));
                    }
                }
                ResourceAction::Stop { name } => {
                    self.provided.retain(|_, by| {
                        by.remove(&name);
                        !by.is_empty()
                    });
                    self.tell_stand_ins();
                    if self.engine.resources().contains(&name) {
                        self.engine.stop_named(&name);
                        self.side.nui.borrow_mut().resource_stopped(&name);
                        self.drain_log();
                        textbox::cleanup(&self.side, &name);
                        let c = game::cleanup(&self.side, &name);
                        let fx = effects::cleanup(&self.side, &name);
                        if c.entities + c.models + c.blips + fx > 0 {
                            let fx = if fx > 0 { format!(", {fx} fires and effects ended") } else { String::new() };
                            self.log.push(format!(
                                "[{name}] cleanup: {} entities deleted, {} model requests released, {} blips removed{fx}",
                                c.entities, c.models, c.blips
                            ));
                        }
                        if c.anims > 0 {
                            self.log.push(format!("[{name}] cleanup: {} animations, scenarios and attachments ended", c.anims));
                        }
                        if c.drawn.iter().any(|n| *n > 0) {
                            let [checkpoints, tags, submixes] = c.drawn;
                            self.log.push(format!("[{name}] cleanup: {checkpoints} checkpoints, {tags} gamer tags and {submixes} voice submixes removed"));
                        }
                        self.log.push(format!("stopped {name}"));
                    }
                }
            }
        }
    }

    fn server_event(&mut self, name: &str, payload: &[u8]) {
        // SixM v0.2: the server canceled one of our ambient spawns (`entityCreating`): the game deletes it. No
        // resource can register this name, so scripts never see it.
        if name == AMBIENT_REMOVE_EVENT {
            match unpack(payload).as_deref() {
                Ok([Arg::Int(kind), Arg::Int(key)]) if (0..=1).contains(kind) && (0..=i64::from(u16::MAX)).contains(key) => {
                    self.stats.ambient_removed += 1;
                    if let Err(e) = self.side.host.borrow_mut().remove_ambient(*kind as u8, *key as u16) {
                        if self.stats.ambient_removed == 1 {
                            self.log.push(format!("the server asked to remove an ambient spawn, but {e}"));
                        }
                    }
                }
                _ => self.stats.malformed_events += 1,
            }
            return;
        }
        // SixM v0.4 (protocol 33): functions that crossed the network, called, answered and let go.
        if [FUNC_CALL_EVENT, FUNC_REPLY_EVENT, FUNC_DROP_EVENT].contains(&name) {
            if let Err(why) = self.engine.net_function(SERVER_PEER, name, payload) {
                self.stats.malformed_events += 1;
                self.log.push(format!("a function call or answer from the server was refused: {why}"));
            }
            return;
        }
        // SixM v0.6: the runtime's own events never reach scripts.
        if name.starts_with(sixm_lua_core::INTERNAL_EVENT_PREFIX) {
            let Ok(args) = unpack(payload) else {
                self.stats.malformed_events += 1;
                return;
            };
            match name {
                captures::SCREENSHOT_EVENT => self.screenshot(&args),
                captures::CRASH_TICKETS_EVENT => self.crash_tickets(&args),
                HANDOVER_EVENT => self.handover_part(&args),
                WARNING_EVENT | WARNING_GONE_EVENT => match self.warnings.on_event(name, &args) {
                    Ok(Some(again)) => self.warning_read(again),
                    Ok(None) => {}
                    Err(()) => self.stats.malformed_events += 1,
                },
                _ => self.stats.unregistered_events += 1,
            }
            self.flush();
            return;
        }
        // Read all the same if nobody handles it: the server is told that nobody here holds the functions in it.
        let args = self.engine.net_args(SERVER_PEER, payload);
        if !self.engine.is_net_event(name) {
            self.stats.unregistered_events += 1;
            return;
        }
        match args {
            Ok(args) => {
                self.engine.trigger_net_event(SERVER_SOURCE, name, args);
            }
            Err(why) => {
                self.stats.malformed_events += 1;
                self.drain_log();
                self.log.push(format!("network event {name} from the server was dropped: {why}"));
            }
        }
    }

    /// SixM v0.2 (protocol 13): copies of other players' props this game shows now.
    pub fn prop_copies(&self) -> usize {
        game::anim::copies(&self.side)
    }

    /// SixM v0.2 (protocol 26): pickups the player's routing bucket has out now, and how many of them this game shows.
    pub fn pickups(&self) -> (usize, usize) {
        game::pickup::counts(&self.side)
    }

    /// SixM v0.2: network entities of the player's routing bucket, and how many of them this game shows.
    pub fn network_entities(&self) -> (usize, usize) {
        entities::counts(&self.side)
    }

    /// SixM v0.2: this game's handle for a network entity, while it shows it.
    pub fn network_entity(&self, net: NetId) -> Option<Entity> {
        self.side.net.borrow().entity(net)
    }

    /// SixM v0.2: the vehicles other players sit in now, from their states. Tell it before every
    /// [`ClientScripts::tick`], so a network vehicle one of them drives isn't shown twice.
    pub fn set_remote_vehicles(&mut self, all: Vec<RemoteVehicle>) {
        entities::set_remote_vehicles(&self.side, all);
    }

    /// SixM v0.4: the other players this game has a state of, as it shows them now. What `GetEntityCoords`,
    /// `GetEntityHealth` and the other readers answer for their peds. Tell it before every [`ClientScripts::tick`].
    pub fn set_remote_players(&mut self, all: impl IntoIterator<Item = (u8, PlayerState)>) {
        *self.side.remotes.borrow_mut() = all.into_iter().collect();
    }

    /// SixM v0.2: where the network entities this player owns are, for `ClientLink::send_entities` after every
    /// [`ClientScripts::tick`].
    pub fn take_entity_writes(&mut self) -> Vec<EntityWrite> {
        std::mem::take(&mut self.side.net.borrow_mut().writes)
    }

    /// SixM v0.2: what the player's states must say about its health and life; `None` while the game hasn't applied
    /// the server's yet. The revision goes to [`revived_net::ClientLink::health_applied`].
    pub fn vitals(&self) -> Option<Vitals> {
        self.side.fighter.borrow().vitals()
    }

    /// SixM v0.4 (protocol 31): the newest of the server's orders this game has behind it, as of the state scripts
    /// were last ticked with. Goes to [`revived_net::ClientLink::orders_done`] before that state is sent.
    pub fn orders_done(&self) -> u16 {
        self.side.orders.borrow().done()
    }

    /// SixM v0.2: the server's health is written into this game: a `Hit` must not take any off as well.
    pub fn holds_health(&self) -> bool {
        self.side.fighter.borrow().holds_health(&**self.side.host.borrow())
    }

    /// Once a frame: runs due threads and timeouts at `now_ms` (what `GetGameTimer` returns), then returns
    /// the events to send to the server, in order.
    pub fn tick(&mut self, now_ms: u64) -> Vec<Event> {
        self.side.host.borrow_mut().begin_frame();
        // Before scripts, so a script's own change in the same frame comes last.
        self.side.fighter.borrow_mut().tick(&mut **self.side.host.borrow_mut(), now_ms, &mut self.outbox);
        self.log.append(&mut self.side.fighter.borrow_mut().log);
        self.side.orders.borrow_mut().tick(&mut **self.side.host.borrow_mut(), now_ms, &mut self.outbox);
        self.side.clothes.borrow_mut().tick(&mut **self.side.host.borrow_mut(), now_ms, &mut self.outbox);
        self.log.append(&mut self.side.clothes.borrow_mut().log);
        game::anim::tick(&self.side, now_ms);
        game::pickup::tick(&self.side, now_ms);
        self.log.append(&mut self.side.pickups.borrow_mut().log);
        entities::tick(&self.side, now_ms);
        cars::tick(&self.side, now_ms);
        self.log.append(&mut self.side.net.borrow_mut().log);
        self.side.fade.borrow_mut().tick(now_ms);
        self.start_held(now_ms);
        // Draws made since the last tick (also by events and commands between ticks) belong to this frame.
        self.poll_keys();
        self.text_box_tick();
        game::sound::tick(&self.side, now_ms);
        self.engine.tick(now_ms);
        self.text_box_tick(); // again: a page that just got the keyboard must find the box gone
        self.nui_tick(now_ms);
        self.flush();
        // SixM v0.2: density multipliers last a frame; the host hears them when they change.
        if let Some(d) = game::take_density(&self.side) {
            let _ = self.side.host.borrow_mut().set_density(d);
        }
        // Checkpoints and tags lie under what scripts draw themselves.
        let mut draws = game::checkpoint::tick(&self.side);
        draws.extend(game::gamertag::tick(&self.side));
        draws.append(&mut self.side.draws.borrow_mut());
        draws.extend(self.side.fade.borrow().draw());
        self.side.host.borrow_mut().draw(&draws);
        let blocked = self.side.blocked.borrow_mut().take();
        self.side.host.borrow_mut().block_controls(&blocked);
        self.latent_tick(now_ms);
        std::mem::take(&mut self.outbox)
    }

    /// SixM v0.4 (protocol 21): how many parts of latent events the connection has room for (`ClientLink::bulk_room`).
    /// Tell it before every [`ClientScripts::tick`], which uses it up: without it none are sent.
    pub fn set_latent_room(&mut self, parts: usize) {
        self.latent_room = parts;
    }

    /// Chunks and latent parts from the server that made no sense.
    pub fn broken_events(&self) -> u64 {
        self.reassembly.broken + self.latent_in.broken + self.convars.broken
    }

    /// The parts of latent events due this tick, behind what the tick already sends.
    fn latent_tick(&mut self, now_ms: u64) {
        if self.side.me.get().is_none() {
            return;
        }
        let queued = std::mem::take(&mut *self.side.latent_events.borrow_mut());
        for (id, name, bps, payload, out) in queued {
            self.side.latent.borrow_mut().taken(id);
            match self.latent_out.push(id, &name, payload.into(), bps) {
                Ok(()) => {
                    self.engine.net_sent(out, &[SERVER_PEER]);
                    self.stats.latent_events += 1;
                }
                Err(e) => self.log.push(format!("TriggerLatentServerEvent {name}: {e}")),
            }
        }
        let cancels = self.side.latent.borrow_mut().take_cancels();
        for id in cancels {
            self.outbox.extend(self.latent_out.cancel(id).1);
        }
        let room = std::mem::take(&mut self.latent_room);
        self.outbox.extend(self.latent_out.poll(now_ms.saturating_mul(1000), room));
        let mut book = self.side.latent.borrow_mut();
        if !book.is_empty() {
            book.sync(&self.latent_out.progress().map(|(id, sent, _)| (id, latent::Progress { sent, receivers: 1 })).collect());
        }
    }

    /// SixM v0.4 (protocol 33), for tests and diagnostics: functions of client scripts the server has, functions of the
    /// server's held here, and calls waiting for its answer.
    pub fn function_counts(&self) -> (usize, usize, usize) {
        self.engine.net_counts()
    }

    /// The session ended or started over: neither side has the other's functions any more, and nothing about them is sent.
    fn functions_reset(&mut self) {
        self.side.server_events.borrow_mut().retain(|(.., out)| !out.is_internal());
        self.engine.net_reset(SERVER_PEER);
    }

    /// The session ended or started over: latent events of the last one are gone, both ways.
    fn latent_reset(&mut self) {
        self.latent_in.reset();
        self.latent_out.clear();
        self.side.latent_events.borrow_mut().clear();
        self.side.latent.borrow_mut().clear();
    }

    /// Reads the keys of every key mapping and runs the commands of those pressed (and the `-` twins of
    /// `+` commands let go).
    fn poll_keys(&mut self) {
        let run = {
            let host = self.side.host.borrow();
            let mut said = self.side.keys_said.borrow_mut();
            let typing = self.side.boxes.borrow().is_open(); // SixM v0.5: what is typed into the text box is no command
            self.side.controls.borrow_mut().poll(|k| !typing && host.key_down(k).unwrap_or(false));
            self.side.keys.borrow_mut().poll(|k| if typing { Ok(false) } else { host.key_down(k).map_err(|e| e.to_string()) }, &mut said)
        };
        {
            let host = self.side.host.borrow();
            let typing = self.side.boxes.borrow().is_open();
            let running = self.engine.resources();
            let lines = self.side.keys.borrow_mut().poll_binds(|k| !typing && host.key_down(k).unwrap_or(false), |r| running.iter().any(|n| n == r));
            self.bound.extend(lines);
        }
        self.drain_log();
        self.log.append(&mut self.side.keys.borrow_mut().log);
        for (res, cmd) in run {
            if sixm_resources::Runtime::command(&self.engine, &cmd).is_none() {
                // FiveM only runs `-` twins that exist; a mapped command nobody registered is noted once.
                if !cmd.starts_with('-') && self.side.keys_said.borrow_mut().insert(format!("cmd:{cmd}")) {
                    self.drain_log();
                    self.log.push(format!("[{res}] key mapping: no client command /{cmd} is registered"));
                }
                continue;
            }
            self.run_command(&cmd);
        }
    }

    /// Command lines of the player's own console binds whose keys went down (or up) since the last call. They are the
    /// player's words, for the console to run; nothing a script does gets here.
    pub fn take_bound(&mut self) -> Vec<String> {
        std::mem::take(&mut self.bound)
    }

    /// Commands client scripts registered.
    pub fn commands(&self) -> Vec<String> {
        sixm_resources::Runtime::commands(&self.engine)
    }

    /// The player's console binds (`bind`, `rbind`).
    pub fn binds(&self) -> Vec<Bind> {
        self.side.keys.borrow().binds().to_vec()
    }

    /// The player's `bind` or `rbind`; saved at once.
    pub fn bind(&mut self, b: Bind) -> Result<(), String> {
        self.side.keys.borrow_mut().bind(b)
    }

    /// The player's `unbind`: how many binds of the key went.
    pub fn unbind(&mut self, key: &Key) -> usize {
        self.side.keys.borrow_mut().unbind(key)
    }

    /// Every key mapping of running resources, for a settings list.
    pub fn key_mappings(&self) -> Vec<KeyMapping> {
        self.side.keys.borrow().list()
    }

    /// The player's change to a key mapping; saved at once (see [`ClientScripts::with_key_bindings`]).
    pub fn rebind(&mut self, resource: &str, command: &str, device: Device, to: Rebind) -> Result<(), String> {
        let r = self.side.keys.borrow_mut().rebind(resource, command, device, to);
        self.log.append(&mut self.side.keys.borrow_mut().log);
        r
    }

    /// Keeps resources' key-value stores (`SetResourceKvp` and friends) under `dir`, apart for each server and
    /// resource. Without it, or with a server that proved no key ([`Self::set_server`]), those functions raise an error.
    pub fn with_kvp(mut self, dir: PathBuf) -> Self {
        self.kvp = Some(dir);
        self
    }

    /// The key the server proved. Say it before that server's [`LinkEvent::Joined`], which is when it counts.
    pub fn set_server(&mut self, key: Option<[u8; 32]>) {
        self.server = key;
    }

    /// The address and port this client reaches the server at. Say it before [`LinkEvent::Joined`]: loading screens read
    /// it as `window.nuiHandoverData.serverAddress`.
    pub fn set_server_address(&mut self, addr: Option<std::net::SocketAddr>) {
        self.side.nui.borrow_mut().set_server_address(addr.map(|a| a.to_string()));
    }

    /// Loads the player's key bindings from `path` and saves changes there.
    pub fn with_key_bindings(self, path: PathBuf) -> Self {
        self.side.keys.borrow_mut().load(path);
        self
    }

    /// Blips scripts have on the map now: (handle, resource, blip).
    pub fn blips(&self) -> Vec<(Blip, String, BlipInfo)> {
        self.side.blips.borrow().iter().map(|(id, (r, b))| (*id, r.clone(), b.clone())).collect()
    }

    /// Runs a script command typed by this player (`/name args` in chat or a console line), as FiveM's
    /// client `RegisterCommand` commands. Returns false if no client script registered it, so the line
    /// can go on to the server.
    pub fn run_command(&mut self, line: &str) -> bool {
        use sixm_resources::Runtime;
        let line = line.trim().trim_start_matches('/');
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else { return false };
        if name.eq_ignore_ascii_case(captures::CRASH_COMMAND) {
            let args: Vec<&str> = words.collect();
            self.crash_command(&args);
            self.flush();
            return true;
        }
        if self.engine.command(name).is_none() {
            return false;
        }
        let args: Vec<String> = words.map(str::to_string).collect();
        let source = self.side.me.get().map_or(0, u32::from);
        if let Err(e) = self.engine.run_command(source, name, &args, line) {
            self.log.push(format!("/{name}: {e}"));
        }
        self.flush();
        true
    }

    /// A client script's `ExecuteCommand`: a client script's own command runs here, any other goes to the server as if
    /// the player had typed it.
    fn execute(&mut self, call: ConsoleCall) {
        use sixm_resources::Runtime;
        let ConsoleCall::Line { resource, line } = call else { return };
        let line = line.trim().trim_start_matches('/').to_string();
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else { return };
        if self.engine.command(name).is_none() {
            if line.len() > MAX_COMMAND {
                self.log.push(format!("[{resource}] ExecuteCommand: the line is longer than {MAX_COMMAND} bytes, so it wasn't sent"));
                return;
            }
            self.side.host.borrow_mut().send_command(&format!("/{line}"));
            return;
        }
        let args: Vec<String> = words.map(str::to_string).collect();
        let source = self.side.me.get().map_or(0, u32::from);
        if let Err(e) = self.engine.run_command(source, name, &args, &line) {
            self.log.push(format!("/{name}: {e}"));
        }
    }

    /// Log lines since the last call: script output and errors (`[resource] ...`), starts and stops.
    pub fn take_log(&mut self) -> Vec<String> {
        self.drain_log();
        std::mem::take(&mut self.log)
    }

    /// Moves script output into the log, so lines keep the order things happened in.
    fn drain_log(&mut self) {
        self.log.extend(self.downloads.take_log());
        self.log.extend(self.engine.take_log().iter().map(ToString::to_string));
        self.log.extend(self.side.nui.borrow_mut().take_log());
        self.log.extend(self.side.sounds.borrow_mut().take_log());
    }

    /// SixM v0.5: the server's pages and the files they read (after each asset sync).
    pub fn nui_snapshot(&mut self, snap: sixm_nui::Snapshot) {
        self.side.nui.borrow_mut().set_snapshot(snap);
    }

    /// SixM v0.5: the asset sync finished, or there is none (an older server). Loading screens without
    /// `loadscreen_manual_shutdown` close once every announced resource has started too.
    pub fn set_assets_ready(&mut self, ready: bool) {
        self.side.assets_ready.set(ready);
    }

    /// Whether the resources' other files (`files` in the manifest) are still being fetched. Until they are here no
    /// resource starts, so its scripts find them with `LoadResourceFile` from their first line, as in FiveM. If
    /// nothing more arrives for [`FILES_QUIET_MS`], scripts start without them.
    pub fn files_coming(&mut self, coming: bool) {
        if coming && !self.files_coming {
            self.files_heard = None;
            let held = self.downloads.hold(true);
            debug_assert!(held.is_empty());
        }
        self.files_coming = coming;
    }

    fn start_held(&mut self, now_ms: u64) {
        if !self.downloads.held() {
            return;
        }
        if self.files_coming && !self.downloads.waiting().is_empty() {
            let heard = *self.files_heard.get_or_insert(now_ms);
            if now_ms.saturating_sub(heard) < FILES_QUIET_MS {
                return;
            }
            self.log.push("the resources' files haven't arrived: client scripts start without them, and LoadResourceFile may find nothing".into());
        } else if self.files_coming {
            return;
        }
        let actions = self.downloads.hold(false);
        self.run_resources(actions);
    }

    /// SixM v0.5: download progress for the loading screen (0..1).
    pub fn loading_progress(&mut self, fraction: f64) {
        if fraction != self.files_seen {
            self.files_seen = fraction;
            self.files_heard = None;
        }
        self.side.nui.borrow_mut().loading_progress(fraction);
    }

    /// SixM v0.5: an event from the browser. Callbacks run their resource's handler at once.
    pub fn nui_event(&mut self, ev: sixm_nui::Event) {
        self.side.nui.borrow_mut().on_event(ev);
        self.run_nui_calls();
        self.flush();
    }

    /// SixM v0.5: what the browser must do, in order. Call after every tick and [`Self::nui_event`].
    pub fn nui_commands(&mut self) -> Vec<sixm_nui::Command> {
        self.side.nui.borrow_mut().take_commands()
    }

    /// SixM v0.5: who has the keyboard and cursor now.
    pub fn nui_focus(&self) -> sixm_nui::FocusState {
        self.side.nui.borrow().focus().clone()
    }

    fn text_box_tick(&mut self) {
        textbox::tick(&self.side);
        self.drain_log();
        self.log.append(&mut self.side.boxes.borrow_mut().log);
    }

    /// SixM v0.5: a text box is open: what the player types is only for it.
    pub fn text_box_open(&self) -> bool {
        self.side.boxes.borrow().is_open()
    }

    /// SixM v0.5: closes the text box, as the session's end does.
    pub fn close_text_box(&mut self) {
        textbox::reset(&self.side);
    }

    /// SixM v0.5: the browser state, for tests and logs.
    pub fn with_nui<R>(&self, f: impl FnOnce(&mut sixm_nui::Nui) -> R) -> R {
        f(&mut self.side.nui.borrow_mut())
    }

    fn nui_tick(&mut self, now_ms: u64) {
        let joined = self.side.me.get().is_some();
        let loading = !(joined && self.side.assets_ready.get() && self.downloads.waiting().is_empty());
        let mut nui = self.side.nui.borrow_mut();
        nui.set_in_world(self.side.host.borrow().local_player().is_some());
        nui.set_loading(loading);
        nui.tick(now_ms);
        drop(nui);
        self.run_nui_calls();
    }

    fn run_nui_calls(&mut self) {
        let calls = self.side.nui.borrow_mut().take_calls();
        for c in calls {
            let body = ScriptValue::Str(c.body);
            let id = ScriptValue::Int(c.request as i64);
            self.engine.trigger_event_in(&c.resource, &format!("{CALLBACK_EVENT_PREFIX}{}", c.name), vec![body, id]);
        }
    }

    /// Moves what scripts did into the outbox and runs state bag handlers, a few rounds.
    fn flush(&mut self) {
        for _ in 0..8 {
            let mut busy = false;
            for call in self.engine.take_console_calls() {
                busy = true;
                self.execute(call);
            }
            for w in self.engine.take_state_writes() {
                busy = true;
                let value = w.value.as_ref().and_then(|v| v.to_state().ok());
                let Some(bag) = bag_id(w.bag) else { continue };
                if let Some(ev) = self.state.set(bag, &w.key, value, w.replicated) {
                    self.outbox.push(ev);
                }
            }
            while let Ok(c) = self.changes.try_recv() {
                busy = true;
                let bag = match c.bag {
                    BagId::Global => Bag::Global,
                    BagId::Player(id) => Bag::Player(id),
                    BagId::Entity(net) => Bag::Entity(net.to_script() as u32),
                };
                self.engine.state_changed(bag, &c.key, c.value.as_ref().map(ScriptValue::from_state), c.replicated);
            }
            let sounds = self.side.sounds.borrow_mut().take_out();
            if !sounds.is_empty() {
                busy = true;
                self.outbox.extend(sounds);
            }
            // SixM v0.2 (protocol 13): what scripts did to the local ped and its props, for the other games.
            let anims = game::anim::take_out(&self.side);
            busy |= !anims.is_empty();
            self.outbox.extend(anims);
            let events = std::mem::take(&mut *self.side.server_events.borrow_mut());
            for (res, name, payload, out) in events {
                busy = true;
                debug_assert!(payload.len() <= MAX_EVENT_PAYLOAD);
                match split(&name, &payload) {
                    Ok(chunks) => {
                        self.stats.sent_events += 1;
                        self.outbox.extend(chunks);
                        self.engine.net_sent(out, &[SERVER_PEER]);
                    }
                    Err(e) => self.log.push(format!("[{res}] TriggerServerEvent {name}: {e}")),
                }
            }
            // SixM v0.2: vehicle state of the player's network vehicles, and entities scripts deleted.
            let net = std::mem::take(&mut self.side.net.borrow_mut().out);
            busy |= !net.is_empty();
            self.outbox.extend(net);
            // SixM v0.2 (protocol 18): explosions, fires and effects for the server.
            let fx = std::mem::take(&mut self.side.fx.borrow_mut().out);
            if !fx.is_empty() {
                busy = true;
                self.outbox.extend(fx);
            }
            if !busy {
                break;
            }
        }
    }
}
