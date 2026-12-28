//! SixM's Lua 5.4 script engine, shared by the server (`sixm-lua`) and the client (`sixm-lua-client`).
//!
//! [`Engine`] runs a resource's `shared_scripts` and then its `server_scripts` or `client_scripts` (see
//! [`Side`]), and releases everything the resource made when it stops. The script API follows FiveM's public
//! [scripting manual](https://docs.fivem.net/docs/scripting-manual/) and Lua function lists; it was written from
//! those pages only. See `docs/sixm/scripting.md` for what is supported. What only one side has (sending to
//! players, game natives) comes from an [`Extension`] the side crate supplies.
//!
//! Isolation:
//!
//! - Every resource gets its own Lua state, so globals are shared by a resource's scripts and by
//!   nothing else. Stopping a resource drops its state: its handlers, threads, timeouts,
//!   exports, commands and state bag handlers go with it.
//! - The state only has the `coroutine`, `table`, `string`, `utf8`, `math` and a reduced `os`
//!   library (time, clock, date, difftime). `debug` has `getinfo` and `traceback` only. There is no `io`, `package`/`require`,
//!   `dofile`, `loadfile` or `string.dump`, and `load` only takes text.
//! - A resource's state may hold at most [`Limits::memory`] bytes, or what [`Engine::change_budget`] set. Running past the limit is a Lua
//!   memory error in that resource only.
//! - Each entry into a resource (a script file, a thread resuming, a handler, an export call)
//!   may run for [`Limits::call`] ([`Limits::start`] for script files). Past that, the running
//!   code gets a Lua error, so a runaway loop ends without stopping the host.
//! - A resource's time in each tick and its memory are measured, and one that stays over its budget is
//!   reported to the host, which stops it ([`budget`]).
//! - Script errors are logged with the resource's name and never reach other resources: a
//!   failing event handler does not stop the other handlers of that event.
//! - Values passed to another resource are copied ([`ScriptValue`]). A function stays where it is; the other
//!   resource gets a reference to call it by ([`FuncRef`]).

pub mod budget; // SixM: per-resource time and memory budgets
pub mod cars; // SixM v0.2: cars' damage, parts, plates and fuel as scripts see them (protocol 38)
pub mod clothing; // SixM v0.4: outfits as scripts see them, and what FiveM's numbers stand for
mod convar; // SixM v0.4: convars as scripts see them
pub mod json; // SixM v0.5: shared by server and client scripts
pub mod kvp;
pub mod latent; // SixM v0.4: latent events' ids, progress and cancelling
mod debuglib;
pub mod files; // SixM: server scripts' files
pub mod folder; // SixM: files inside one folder and nowhere else
mod luaio; // SixM: Lua's io and os on them
pub mod dialect;
mod netref; // SixM v0.4 (protocol 33): functions sent to the other side
mod profiler; // SixM v0.4: records what scripts do
mod refs; // SixM: functions passed between resources
mod value;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::chunk::ChunkMode;
use mlua::thread::ThreadStatus;
use mlua::{Function, HookTriggers, Lua, LuaOptions, MultiValue, StdLib, Table, Thread, Value, VmState};
use sixm_resources::{Resource, Runtime, ScriptKind, Source as Script};

pub use mlua;
pub use convar::{ConsoleCall, ConvarKind, MAX_PENDING_WRITES};
pub use kvp::{KvpLimits, KvpValue};
pub use netref::{Called, NetOut, Reply, Waiting, MAX_GIVEN, MAX_HELD, MAX_PEER_CALLS};
pub use refs::{FuncRef, MAX_REFS};

/// Registry table (weak keys) from each function that calls a [`FuncRef`] to that reference.
const REF_CALLERS: &str = "sixm.ref_callers";
pub use revived_proto::netevent::Vector;
pub use value::{CopyBudget, ScriptValue, COMPONENTS, MAX_DEPTH, MAX_ENTRIES};
use refs::{RefTable, Released};

const PRELUDE: &str = include_str!("prelude.lua");

const NO_FINALIZERS: &str = r#"
local set, get, put, type = setmetatable, rawget, rawset, type
function setmetatable(t, mt)
    local gc = type(mt) == 'table' and get(mt, '__gc')
    if not gc then return set(t, mt) end
    put(mt, '__gc', nil)
    set(t, mt)
    put(mt, '__gc', gc)
    return t
end
"#;

/// `_NO_SYNC` KVP writes reach the disk at least this often (milliseconds of the host clock).
pub const KVP_FLUSH_MS: u64 = 1000;
/// Offers the global function named by its argument as an export ([`Engine::offer_globals`]).
const OFFER_GLOBAL: &str = r#"
local name, globals = ..., _G
exports(name, function(...)
    local f = rawget(globals, name)
    if type(f) ~= 'function' then error('there is no global function ' .. name, 0) end
    return f(...)
end)
"#;

/// What errors call script `file` of `resource`: `resource/file`, or the other resource's for a borrowed one.
pub fn chunk_name(resource: &str, file: &str) -> String {
    if file.starts_with('@') { file.to_string() } else { format!("@{resource}/{file}") }
}

/// Calls between resources (events, exports) may nest this deep.
pub const MAX_NESTING: usize = 32;
/// Instructions between two time checks.
const HOOK_EVERY: u32 = 1000;
const BUDGET_ERROR: &str = "script ran past its time budget and was stopped (Wait in long loops)";

/// What a resource may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Most bytes one resource's Lua state may hold.
    pub memory: usize,
    /// Longest a thread may run before it waits, or a handler or export call may run.
    pub call: Duration,
    /// Longest one script file may run while the resource starts.
    pub start: Duration,
    /// Once a resource's threads and timers took this long in one tick, the rest of them wait for the next.
    pub tick: Duration,
    /// Most threads and timeouts one resource may have waiting.
    pub threads: usize,
    /// What one resource may keep in its key-value store.
    pub kvp: KvpLimits,
}

impl Default for Limits {
    fn default() -> Self {
        Self { memory: 64 * 1024 * 1024, call: Duration::from_millis(250), start: Duration::from_secs(2), tick: Duration::from_millis(250), threads: 10_000, kvp: KvpLimits::default() }
    }
}

/// A state bag scripts can reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Bag {
    /// `GlobalState`.
    Global,
    /// `Player(id).state`.
    Player(u8),
    /// A server Lua script handle, never a wire network ID.
    Entity(u32),
}

impl Bag {
    /// Parses FiveM's bag names: `global`, `player:<id>` and `entity:<script handle>`.
    pub fn parse(name: &str) -> Option<Bag> {
        if name == "global" {
            return Some(Bag::Global);
        }
        if let Some(id) = name.strip_prefix("player:") {
            return id.parse().ok().map(Bag::Player);
        }
        name.strip_prefix("entity:")?.parse::<u32>().ok().filter(|&id| id != 0).map(Bag::Entity)
    }
}

impl fmt::Display for Bag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Bag::Global => f.write_str("global"),
            Bag::Player(id) => write!(f, "player:{id}"),
            Bag::Entity(handle) => write!(f, "entity:{handle}"),
        }
    }
}

/// A state bag write by a script, for the host to apply to the server's state bags.
#[derive(Debug, Clone, PartialEq)]
pub struct StateWrite {
    pub resource: String,
    pub bag: Bag,
    pub key: String,
    /// `None` removes the key. Anything else can be a state value ([`ScriptValue::to_state`]).
    pub value: Option<ScriptValue>,
    pub replicated: bool,
}

/// The server's ordered drain preserves the private authority marker until it applies the write.
pub struct QueuedStateWrite {
    pub write: StateWrite,
    entity_author: Option<u64>,
}

impl QueuedStateWrite {
    pub fn is_scoped_entity_write(&self) -> bool {
        self.entity_author.is_some()
    }
}

const OWNED_ENTITY_PENDING_PER_RESOURCE: usize = 16;
const OWNED_ENTITY_PENDING_TOTAL: usize = 128;

/// A line for the host's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub resource: String,
    pub error: bool,
    pub text: String,
}

impl fmt::Display for LogLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.error {
            write!(f, "[{}] script error: {}", self.resource, self.text)
        } else {
            write!(f, "[{}] {}", self.resource, self.text)
        }
    }
}

/// What a running resource holds, for diagnostics and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResourceStats {
    pub handlers: usize,
    pub exports: usize,
    pub commands: usize,
    pub state_handlers: usize,
    /// Threads and timeouts waiting to run.
    pub threads: usize,
    /// Bytes the resource's Lua state holds.
    pub memory: usize,
    /// Times a call ran past its time budget.
    pub overruns: u64,
}

/// Cheap aggregate counters for one running resource (Lua plus any foreign VM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeUsage {
    pub memory_bytes: usize,
    pub pending: usize,
    pub budget_overruns: u64,
    /// Microseconds per tick over the last window ([`budget::WINDOW_MS`]): average and longest.
    pub tick_us: u64,
    pub tick_max_us: u64,
    /// Microseconds since the resource started, loading included.
    pub total_us: u64,
    pub budget: budget::Budget,
    /// It stayed over its budget long enough to be warned about, and still is.
    pub over: bool,
}

/// Numeric, inclusive wall-time measurements for one explicitly selected resource.
#[derive(Debug, Clone, Copy, Default)]
pub struct RuntimeMeasurement {
    pub slices: u64,
    pub total_us: u64,
    pub max_us: u64,
    pub error_lines: u64,
}

fn us(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

impl RuntimeMeasurement {
    fn record(&mut self, duration: Duration) {
        let us = us(duration);
        self.slices = self.slices.saturating_add(1);
        self.total_us = self.total_us.saturating_add(us);
        self.max_us = self.max_us.max(us);
    }
}

struct Capture {
    target: std::rc::Weak<Res>,
    numbers: RuntimeMeasurement,
}

impl Capture {
    fn owns(&self, res: &Rc<Res>) -> bool {
        self.target.as_ptr() == Rc::as_ptr(res)
    }
}

/// Which scripts an engine runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// `shared_scripts`, then `server_scripts`.
    Server,
    /// `shared_scripts`, then `client_scripts`.
    Client,
}

impl Side {
    fn kind(self) -> ScriptKind {
        match self {
            Side::Server => ScriptKind::Server,
            Side::Client => ScriptKind::Client,
        }
    }

    /// FiveM's side-specific start and stop events, after `onResourceStart`/`onResourceStop`.
    fn start_event(self) -> &'static str {
        match self {
            Side::Server => "onServerResourceStart",
            Side::Client => "onClientResourceStart",
        }
    }

    fn stop_event(self) -> &'static str {
        match self {
            Side::Server => "onServerResourceStop",
            Side::Client => "onClientResourceStop",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Side::Server => "server",
            Side::Client => "client",
        }
    }
}

/// FiveM's `source` for network events from the server, on the client (its server-security page:
/// "server will send net id 65535 for events from the server").
pub const SERVER_SOURCE: u32 = 65535;

/// SixM v0.4: events whose names start with this are the runtime's own (HTTP responses and requests):
/// only [`Engine::trigger_event_in`] delivers them, to one resource. Scripts and players can't trigger them.
pub const INTERNAL_EVENT_PREFIX: &str = revived_proto::netevent::INTERNAL_NAME_PREFIX;

/// Who an event came from.
#[derive(Clone, Copy)]
enum From {
    /// This side: `source` is an empty string.
    Server,
    /// The other side: `source` is a player's server ID on the server, [`SERVER_SOURCE`] on a client.
    Player(u32),
}

impl From {
    fn source(self) -> Source {
        match self {
            From::Server => Source::Local,
            From::Player(id) => Source::Remote(id),
        }
    }
}

/// What a [`Foreign`] runtime sets the global `source` to for a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Leave `source` alone (threads, exports, commands, state bag handlers).
    None,
    /// An event from this side: an empty string.
    Local,
    /// An event from the other side: a player's server ID on the server, [`SERVER_SOURCE`] on a client.
    Remote(u32),
}

/// Event arguments: still in the caller's Lua state, or already copied.
enum Args<'a> {
    Lua(&'a Rc<Res>, MultiValue),
    Copied(Vec<ScriptValue>),
}

struct Sleeper {
    wake: u64,
    seq: u64,
    thread: Thread,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Started,
    Stopping,
}

/// A `StartFindKvp` walk: the prefix and the last key returned.
type Find = (Vec<u8>, Option<Vec<u8>>);

/// One running resource.
struct Res {
    name: String,
    incarnation: u64,
    owned_entity_pending: Cell<usize>,
    /// Functions the runtime keeps for this resource (handlers, exports, commands), by id.
    funcs: RefCell<HashMap<u64, Function>>,
    sleepers: RefCell<Vec<Sleeper>>,
    deadline: Rc<Cell<Option<Instant>>>,
    /// Hook checks past the deadline since the outermost entry (0: within budget).
    tripped: Rc<Cell<u32>>,
    overruns: Rc<Cell<u64>>,
    /// SixM: its time per tick and how long it has been over its budget.
    meter: Rc<budget::Meter>,
    /// SixM: the most bytes each of its runtimes may hold.
    memory: Rc<Cell<usize>>,
    phase: Cell<Phase>,
    /// On the server: the scripts it was started with, to start this copy again if a newer one can't start.
    sources: Vec<Script>,
    metadata: Option<std::sync::Arc<[sixm_resources::MetadataEntry]>>,
    /// Open `StartFindKvp` handles: handle to (prefix, last key returned).
    finds: RefCell<HashMap<i32, Find>>,
    /// Function ids (handlers, exports, commands, state handlers) held by a [`Foreign`] runtime, with
    /// the runtime's slot (its place in [`Shared::foreign`]).
    foreign_ids: RefCell<HashMap<u64, usize>>,
    /// Slots of the [`Foreign`] runtimes that run some of this resource's files, in start order.
    foreign_slots: RefCell<Vec<usize>>,
    /// SixM: functions this resource passed to other resources' exports (function references).
    refs: RefCell<RefTable>,
    /// Threads another resource's code waits for, by address, with who gets their results. An entry's thread is
    /// always among the sleepers, or running.
    replies: RefCell<HashMap<usize, Reply>>,
    // Last: everything above refers into it.
    lua: Lua,
}

impl Res {
    fn func(&self, id: u64) -> Option<Function> {
        self.funcs.borrow().get(&id).cloned()
    }

    fn forget(&self, id: u64) {
        self.funcs.borrow_mut().remove(&id);
        self.foreign_ids.borrow_mut().remove(&id);
    }
}

/// What happens when a function called from another resource waits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// That is an error, and the function goes no further.
    Refuse,
    /// It carries on by itself, and its caller gets nothing.
    Abandon,
    /// Its caller gets the answer later.
    Answer,
}

/// How a call into another resource stands, for the prelude's `finish`.
const CALL_DONE: i64 = 0;
const CALL_WAITS: i64 = 1;
const CALL_OWN: i64 = 2;

/// A registered function: in the resource's Lua state, or in the [`Foreign`] runtime.
enum Callee {
    Lua(Function),
    Foreign(Rc<dyn Foreign>),
}

#[derive(Default)]
struct Registry {
    /// Event name to (resource, function id), in registration order.
    handlers: BTreeMap<String, Vec<(String, u64)>>,
    /// Server-local connection callbacks (resource, function id), in registration order.
    connecting: Vec<(String, u64)>,
    /// (resource, event) pairs clients may trigger.
    net_events: BTreeSet<(String, String)>,
    /// (resource, export) to function id.
    exports: BTreeMap<(String, String), u64>,
    /// Lowercase command name to (resource, function id, restricted).
    commands: BTreeMap<String, (String, u64, bool)>,
    /// (id, resource, key filter, bag filter).
    state_handlers: Vec<(u64, String, Option<String>, Option<String>)>,
    /// (id, resource, name filter).
    convar_handlers: Vec<(u64, String, convar::Filter)>,
}

impl Registry {
    fn forget(&mut self, res: &str) {
        for list in self.handlers.values_mut() {
            list.retain(|(r, _)| r != res);
        }
        self.handlers.retain(|_, l| !l.is_empty());
        self.connecting.retain(|(r, _)| r != res);
        self.net_events.retain(|(r, _)| r != res);
        self.exports.retain(|(r, _), _| r != res);
        self.commands.retain(|_, (r, ..)| r != res);
        self.state_handlers.retain(|(_, r, ..)| r != res);
        self.convar_handlers.retain(|(_, r, _)| r != res);
    }
}

#[derive(Clone, Copy)]
enum CancellationState {
    Event(bool),
    Connecting(bool),
    Isolated,
}

impl CancellationState {
    fn canceled(self) -> bool {
        match self {
            Self::Event(flag) | Self::Connecting(flag) => flag,
            Self::Isolated => false,
        }
    }
}

#[derive(Default)]
struct Cancellation {
    frames: RefCell<Vec<CancellationState>>,
}

impl Cancellation {
    fn push(&self, state: CancellationState) -> CancellationFrame<'_> {
        let mut frames = self.frames.borrow_mut();
        let depth = frames.len();
        frames.push(state);
        CancellationFrame { cancellation: self, depth }
    }

    fn cancel(&self) {
        if let Some(CancellationState::Event(flag) | CancellationState::Connecting(flag)) = self.frames.borrow_mut().last_mut() {
            *flag = true;
        }
    }

    fn was_canceled(&self) -> bool {
        self.frames.borrow().last().is_some_and(|frame| frame.canceled())
    }

    fn after_callback(&self, run: impl FnOnce()) {
        let isolate = matches!(self.frames.borrow().last(), Some(CancellationState::Connecting(_)));
        let _isolated = isolate.then(|| self.push(CancellationState::Isolated));
        run();
    }
}

struct CancellationFrame<'a> {
    cancellation: &'a Cancellation,
    depth: usize,
}

impl CancellationFrame<'_> {
    fn canceled(&self) -> bool {
        self.cancellation.frames.borrow().get(self.depth).is_some_and(|frame| frame.canceled())
    }
}

impl Drop for CancellationFrame<'_> {
    fn drop(&mut self) {
        self.cancellation.frames.borrow_mut().truncate(self.depth);
    }
}

struct Shared {
    root: PathBuf,
    limits: Limits,
    side: Side,
    ext: Rc<dyn Extension>,
    clock: Cell<u64>,
    seq: Cell<u64>,
    resources: RefCell<BTreeMap<String, Rc<Res>>>,
    reg: RefCell<Registry>,
    /// Resources executing now, outermost first.
    stack: RefCell<Vec<String>>,
    /// Resources that aren't running but exist: the host's list, and those that ran once.
    known: RefCell<BTreeSet<String>>,
    ran: RefCell<BTreeSet<String>>,
    /// The resource that stands in for each name no resource has (`provide`).
    stand_ins: RefCell<BTreeMap<String, String>>,
    cancel: Cancellation,
    log: RefCell<Vec<LogLine>>,
    capture: RefCell<Option<Capture>>,
    stopwatch: budget::Stopwatch,
    profiler: profiler::Profiler,
    budgets: RefCell<budget::Budgets>,
    /// How long each resource has been over its budget, by name; kept while it restarts.
    limit_records: RefCell<BTreeMap<String, Rc<budget::Record>>>,
    limit_notices: RefCell<Vec<budget::LimitNotice>>,
    convars: RefCell<convar::Convars>,
    state: RefCell<BTreeMap<(Bag, String), ScriptValue>>,
    state_writes: RefCell<Vec<QueuedStateWrite>>,
    owned_entity_pending: Cell<usize>,
    resource_incarnation: Cell<u64>,
    commands_out: RefCell<Vec<ConsoleCall>>,
    /// Where resources' key-value stores live; `None` turns resource KVP off.
    kvp_dir: RefCell<Option<PathBuf>>,
    /// Open key-value stores, by resource. Opened on first use, closed when the resource stops.
    kvp: RefCell<BTreeMap<String, kvp::KvpStore>>,
    last_kvp_flush: Cell<u64>,
    /// What the files of stores that aren't open take, as of the last time one opened or closed.
    kvp_closed_bytes: Cell<u64>,
    /// SixM v0.4: where each resource's files are, for `LoadResourceFile` and `SaveResourceFile`.
    files: RefCell<BTreeMap<String, FileSource>>,
    /// SixM: the server scripts' files (files.rs).
    disk: files::Files,
    /// The runtimes for script files that aren't Lua (JavaScript, C#), by slot.
    foreign: RefCell<Vec<Rc<dyn Foreign>>>,
    /// SixM: this runtime, for function references made inside it.
    this: std::rc::Weak<Shared>,
    /// SixM: function references nobody holds any more.
    released: Released,
    /// SixM v0.4 (protocol 33): functions the other side has, and those of it held here.
    net: RefCell<netref::Net>,
}

/// SixM v0.4: where a resource's files come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileSource {
    /// The resource's folder (the server): reads and, from the resource itself, writes.
    Folder(PathBuf),
    /// Files the host downloaded (the client): resource-relative path to the file on disk. Read-only.
    Files(BTreeMap<String, PathBuf>),
}

/// Largest file `LoadResourceFile` reads and `SaveResourceFile` writes (also capped by the Lua memory limit).
pub const MAX_RESOURCE_FILE: u64 = 16 * 1024 * 1024;

fn lua_err(msg: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(msg.into())
}

/// The first line of an error, with mlua's wrapping removed, plus Lua's traceback if any.
fn describe(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, traceback } => {
            let mut s = describe(cause);
            if !traceback.is_empty() {
                s.push('\n');
                s.push_str(traceback);
            }
            s
        }
        mlua::Error::RuntimeError(m) | mlua::Error::MemoryError(m) | mlua::Error::SyntaxError { message: m, .. } => {
            if matches!(e, mlua::Error::MemoryError(_)) {
                format!("out of memory ({m})")
            } else {
                m.clone()
            }
        }
        other => other.to_string(),
    }
}

/// Whether a script ended because its memory limit was reached.
fn out_of_memory(e: &mlua::Error) -> bool {
    match e {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. } => out_of_memory(cause),
        _ => false,
    }
}

/// How long a thread that yielded `vals` waits.
fn wait_ms(vals: &MultiValue) -> u64 {
    match vals.front() {
        Some(Value::Integer(i)) => (*i).max(0) as u64,
        Some(Value::Number(n)) if n.is_finite() && *n > 0.0 => *n as u64,
        _ => 0,
    }
}

/// Leaves a resource when dropped.
struct Entered<'a> {
    sh: &'a Shared,
    res: Rc<Res>,
    set_deadline: bool,
    measured_at: Option<Instant>,
}

impl Drop for Entered<'_> {
    fn drop(&mut self) {
        self.sh.stack.borrow_mut().pop();
        self.sh.stopwatch.leave();
        self.sh.profiler.leave();
        if self.set_deadline {
            self.res.deadline.set(None);
            if let Some(at) = self.measured_at {
                self.sh.record_elapsed(&self.res, at);
            }
        }
    }
}

impl Shared {
    fn now(&self) -> u64 {
        self.clock.get()
    }

    fn next_id(&self) -> u64 {
        let n = self.seq.get() + 1;
        self.seq.set(n);
        n
    }

    fn get(&self, name: &str) -> Option<Rc<Res>> {
        self.resources.borrow().get(name).cloned()
    }

    fn foreign(&self, slot: usize) -> Option<Rc<dyn Foreign>> {
        self.foreign.borrow().get(slot).cloned()
    }

    /// Where function `id` of `res` lives, if it's still registered.
    fn callee(&self, res: &Res, id: u64) -> Option<Callee> {
        if let Some(f) = res.func(id) {
            return Some(Callee::Lua(f));
        }
        if let Some(slot) = res.foreign_ids.borrow().get(&id).copied() {
            return self.foreign(slot).map(Callee::Foreign);
        }
        None
    }

    fn is_live(&self, res: &Rc<Res>) -> bool {
        self.resources.borrow().get(&res.name).is_some_and(|r| Rc::ptr_eq(r, res))
    }

    fn say(&self, res: &str, error: bool, text: impl Into<String>) {
        if error {
            if let Some(capture) = self.capture.borrow_mut().as_mut() {
                if self.get(res).is_some_and(|r| capture.owns(&r)) {
                    capture.numbers.error_lines = capture.numbers.error_lines.saturating_add(1);
                }
            }
        }
        self.log.borrow_mut().push(LogLine { resource: res.to_string(), error, text: text.into() });
    }

    fn measured_at(&self, res: &Rc<Res>, now: Instant) -> Option<Instant> {
        self.capture.borrow().as_ref().filter(|c| c.owns(res)).map(|_| now)
    }

    fn record_elapsed(&self, res: &Rc<Res>, at: Instant) {
        if let Some(capture) = self.capture.borrow_mut().as_mut().filter(|c| c.owns(res)) {
            capture.numbers.record(at.elapsed());
        }
    }

    /// Starts running code of `res`, with `budget` if nothing of it runs yet.
    fn enter(&self, res: &Rc<Res>, budget: Duration) -> mlua::Result<Entered<'_>> {
        if self.stack.borrow().len() >= MAX_NESTING {
            return Err(lua_err(format!("calls between resources nest more than {MAX_NESTING} deep")));
        }
        let set_deadline = res.deadline.get().is_none();
        let now = Instant::now();
        let measured_at = if set_deadline {
            res.deadline.set(Some(now + budget));
            res.tripped.set(0);
            self.measured_at(res, now)
        } else {
            None
        };
        self.stack.borrow_mut().push(res.name.clone());
        self.stopwatch.enter(&res.meter, now);
        self.profiler.enter(&res.name, "script");
        Ok(Entered { sh: self, res: res.clone(), set_deadline, measured_at })
    }

    /// Runs `call`, which enters a resource, under a name for the profiler.
    fn named<R>(&self, name: &str, call: impl FnOnce() -> R) -> R {
        self.profiler.label(|| name.into());
        let out = call();
        self.profiler.unlabel();
        out
    }

    /// Has `thread` run in `wait_ms`. Returns what [`Self::wake`] and `ClearTimeout` find it by.
    fn schedule(&self, res: &Res, thread: Thread, wait_ms: u64) -> mlua::Result<u64> {
        let mut s = res.sleepers.borrow_mut();
        if s.len() >= self.limits.threads {
            return Err(lua_err(format!("more than {} threads and timeouts are waiting", self.limits.threads)));
        }
        let seq = self.next_id();
        s.push(Sleeper { wake: self.now().saturating_add(wait_ms), seq, thread });
        Ok(seq)
    }

    /// Resumes a thread of `res`, logging its error or scheduling it again if it waits.
    fn resume(&self, res: &Rc<Res>, thread: Thread, args: MultiValue, from: Option<From>, budget: Duration, what: &str) {
        let waited_for = if res.replies.borrow().is_empty() { None } else { res.replies.borrow_mut().remove(&(thread.to_pointer() as usize)) };
        let failed = |reply: Option<Reply>, e: String| match reply {
            Some(r) => r.answer(Err(e)),
            None => self.say(&res.name, true, format!("{what}: {e}")),
        };
        self.profiler.label(|| match what {
            "thread" => profiler::thread_name(&thread),
            // The other side's name isn't for the file, and would make one entry per player.
            w if w.starts_with("function called by ") => "function called over the network".into(),
            w => w.into(),
        });
        let entered = self.enter(res, budget);
        self.profiler.unlabel();
        let entered = match entered {
            Ok(e) => e,
            Err(e) => return failed(waited_for, describe(&e)),
        };
        let globals = res.lua.globals();
        if let Some(from) = from {
            let v = match from {
                From::Server => res.lua.create_string("").map(Value::String),
                From::Player(id) => Ok(Value::Integer(i64::from(id))),
            };
            if let Ok(v) = v {
                let _ = globals.raw_set("source", v);
            }
        }
        let r = thread.resume::<MultiValue>(args);
        if from.is_some() {
            // FiveM's docs: `source` is only valid for the initial call; after a Wait it is back to default.
            let _ = globals.raw_set("source", Value::Nil);
        }
        let tripped = res.tripped.get() > 0;
        drop(entered);
        match r {
            // Suspended by the time budget (it escapes pcall that way): the thread ends here.
            Ok(_) if tripped && thread.status() == ThreadStatus::Resumable => {
                failed(waited_for, BUDGET_ERROR.into());
            }
            Ok(vals) if thread.status() == ThreadStatus::Resumable => {
                let at = thread.to_pointer() as usize;
                match self.schedule(res, thread, wait_ms(&vals)) {
                    Ok(_) => {
                        if let Some(reply) = waited_for {
                            res.replies.borrow_mut().insert(at, reply);
                        }
                    }
                    Err(e) => failed(waited_for, describe(&e)),
                }
            }
            Ok(vals) => {
                if let Some(reply) = waited_for {
                    reply.answer(self.results_of(res, &vals));
                }
            }
            Err(e) => {
                if out_of_memory(&e) {
                    res.meter.memory_refused();
                }
                failed(waited_for, describe(&e));
            }
        }
    }

    /// Runs `f` of `res` as a new thread now.
    fn spawn(&self, res: &Rc<Res>, f: Function, args: MultiValue, from: Option<From>, budget: Duration, what: &str) {
        match res.lua.create_thread(f) {
            Ok(t) => self.resume(res, t, args, from, budget, what),
            Err(e) => self.say(&res.name, true, format!("{what}: {}", describe(&e))),
        }
    }

    /// Runs every handler of `event`. Returns true if one called `CancelEvent`. Errors in a handler
    /// are logged and do not stop the others. Fails only if the arguments can't be copied.
    fn trigger(&self, event: &str, args: Args, from: From, net_only: bool) -> Result<bool, String> {
        self.trigger_in(None, event, args, from, net_only)
    }

    /// With `only`, just that resource's handlers run; that is how the runtime delivers its own
    /// [`INTERNAL_EVENT_PREFIX`] events, which nothing else may trigger.
    fn trigger_in(&self, only: Option<&str>, event: &str, args: Args, from: From, net_only: bool) -> Result<bool, String> {
        if only.is_none() && event.starts_with(INTERNAL_EVENT_PREFIX) {
            return Err(format!("events named {INTERNAL_EVENT_PREFIX}* belong to the runtime and can't be triggered"));
        }
        let list: Vec<(String, u64)> = {
            let reg = self.reg.borrow();
            let mut all = reg.handlers.get(event).cloned().unwrap_or_default();
            if let Some(only) = only {
                all.retain(|(r, _)| r == only);
            }
            if net_only {
                all.into_iter().filter(|(r, _)| reg.net_events.contains(&(r.clone(), event.to_string()))).collect()
            } else {
                all
            }
        };
        let targets: Vec<(Rc<Res>, u64, Callee)> = list
            .into_iter()
            .filter_map(|(r, id)| {
                let res = self.get(&r)?;
                let f = self.callee(&res, id)?;
                Some((res, id, f))
            })
            .collect();
        // Copy once, before any handler runs, if any handler is in another resource or another
        // language: an argument that can't be copied fails the whole trigger.
        let needs_copy = targets
            .iter()
            .any(|(r, _, f)| matches!(f, Callee::Foreign(_)) || !matches!(&args, Args::Lua(c, _) if Rc::ptr_eq(c, r)));
        let copied: Vec<ScriptValue> = match &args {
            Args::Copied(v) => v.clone(),
            Args::Lua(caller, mv) if needs_copy => mv
                .iter()
                .enumerate()
                .map(|(i, v)| self.copy_with_refs(caller, v).map_err(|e| format!("argument {}: {e}", i + 1)))
                .collect::<Result<_, _>>()?,
            Args::Lua(..) => Vec::new(),
        };
        let cancellation = self.cancel.push(CancellationState::Event(false));
        for (res, id, callee) in targets {
            let f = match callee {
                Callee::Lua(f) => f,
                Callee::Foreign(rt) => {
                    if self.is_live(&res) {
                        let what = format!("event {event}");
                        self.named(&what, || rt.call(&res.name, id, copied.clone(), from.source(), &what));
                    }
                    continue;
                }
            };
            let call_args = match &args {
                Args::Lua(caller, mv) if Rc::ptr_eq(caller, &res) => mv.clone(),
                _ => match copied.iter().map(|v| self.to_lua_with_refs(&res, v)).collect::<mlua::Result<Vec<_>>>() {
                    Ok(v) => MultiValue::from_iter(v),
                    Err(e) => {
                        self.say(&res.name, true, format!("event {event}: {}", describe(&e)));
                        continue;
                    }
                },
            };
            self.spawn(&res, f, call_args, Some(from), self.limits.call, &format!("event {event}"));
        }
        Ok(cancellation.canceled())
    }

    /// `exports.<target>:<name>(...)` in `caller`. Returns what the prelude's `finish` takes: how the call stands,
    /// then its results, a box to wait on, or the function to call with the arguments.
    fn call_export(&self, caller: &Rc<Res>, target: &str, name: &str, can_wait: bool, args: MultiValue) -> mlua::Result<MultiValue> {
        let missing = || lua_err(format!("No such export {name} in resource {target}"));
        let res = self.answers_for(target).ok_or_else(missing)?;
        let target = res.name.as_str();
        let id = *self.reg.borrow().exports.get(&(target.to_string(), name.to_string())).ok_or_else(missing)?;
        if Rc::ptr_eq(caller, &res) {
            if let Some(f) = res.func(id) {
                let mut out = args;
                out.push_front(Value::Function(f));
                out.push_front(Value::Integer(CALL_OWN));
                return Ok(out);
            }
        }
        let copied: Vec<ScriptValue> = args
            .iter()
            .enumerate()
            .map(|(i, v)| self.copy_with_refs(caller, v).map_err(|e| lua_err(format!("export {target}.{name}: argument {}: {e}", i + 1))))
            .collect::<mlua::Result<_>>()?;
        let wait = if can_wait { Wait::Answer } else { Wait::Refuse };
        let called = self.call_export_copied(target, name, copied, wait).map_err(lua_err)?;
        self.called_in_lua(caller, called)
    }

    /// How a call into another resource stands, as the prelude's `finish` takes it.
    fn called_in_lua(&self, caller: &Rc<Res>, called: Called) -> mlua::Result<MultiValue> {
        let mut out = match called {
            Called::Done(results) => {
                let mut out = results.iter().map(|v| self.to_lua_with_refs(caller, v)).collect::<mlua::Result<MultiValue>>()?;
                out.push_front(Value::Integer(CALL_DONE));
                return Ok(out);
            }
            Called::Waits(w) => {
                let helpers: Table = caller.lua.named_registry_value(netref::REMOTE_HELPERS)?;
                let (waiting, settle): (Value, Function) = helpers.raw_get::<Function>("waiting")?.call(())?;
                let ScriptValue::Func(settle) = self.reference_to(caller, &settle) else {
                    return Err(lua_err("no function to answer to"));
                };
                w.settle(settle);
                MultiValue::from_iter([waiting])
            }
        };
        out.push_front(Value::Integer(CALL_WAITS));
        Ok(out)
    }

    /// SixM: copies `v` out of `owner`'s state, turning each function into a reference others can call while
    /// `owner` runs (FiveM's function references: `exports.spawnmanager:spawnPlayer(idx, cb)`,
    /// `TriggerEvent('shop:getObject', function(obj) .. end)`).
    fn copy_with_refs(&self, owner: &Rc<Res>, v: &Value) -> Result<ScriptValue, String> {
        ScriptValue::from_lua_with(v, &mut |f| Ok(self.reference_to(owner, f)))
    }

    /// [`Self::copy_with_refs`], taking its entries and bytes from `budget`.
    fn copy_within(&self, owner: &Rc<Res>, v: &Value, budget: &mut CopyBudget) -> Result<ScriptValue, String> {
        ScriptValue::from_lua_within(v, budget, &mut |f| Ok(self.reference_to(owner, f)))
    }

    fn reference_to(&self, owner: &Rc<Res>, f: &Function) -> ScriptValue {
        // Another resource's function goes on as that, not as one of this resource's that calls it.
        if let Some(r) = Self::reference_behind(&owner.lua, f) {
            return ScriptValue::Func(r);
        }
        let ptr = f.to_pointer() as usize;
        if let Some(r) = owner.refs.borrow().of_function(ptr) {
            return ScriptValue::Func(r);
        }
        let id = self.next_id();
        owner.funcs.borrow_mut().insert(id, f.clone());
        ScriptValue::Func(self.give_ref(owner, id, Some(ptr)))
    }

    /// The reference `f` calls, if [`Self::to_lua_with_refs`] made it.
    fn reference_behind(lua: &Lua, f: &Function) -> Option<FuncRef> {
        let made: Table = lua.named_registry_value(REF_CALLERS).ok()?;
        let r: mlua::AnyUserData = made.raw_get(f).ok()?;
        let r = r.borrow::<FuncRef>().ok()?.clone();
        Some(r)
    }

    /// Notes that `f` calls `r`, for as long as `f` lives.
    fn note_reference(lua: &Lua, f: &Function, r: &FuncRef) -> mlua::Result<()> {
        let made: Table = match lua.named_registry_value::<Option<Table>>(REF_CALLERS)? {
            Some(t) => t,
            None => {
                let (t, meta) = (lua.create_table()?, lua.create_table()?);
                meta.raw_set("__mode", "k")?;
                t.set_metatable(Some(meta))?;
                lua.set_named_registry_value(REF_CALLERS, &t)?;
                t
            }
        };
        made.raw_set(f, lua.create_any_userdata(r.clone())?)
    }

    /// A reference to function `id` of `owner`, which is already registered.
    fn give_ref(&self, owner: &Rc<Res>, id: u64, ptr: Option<usize>) -> FuncRef {
        self.free_released();
        let r = FuncRef::new(&owner.name, owner.incarnation, id, &self.released);
        owner.refs.borrow_mut().insert(&r, ptr);
        if owner.refs.borrow_mut().grown() {
            self.make_room(owner);
        }
        r
    }

    /// `owner` gave out many functions: lets go of what is past the limits, those only players have apart from the rest,
    /// so players can't push out what resources here hold.
    fn make_room(&self, owner: &Rc<Res>) {
        let mut given = self.only_given(&owner.name);
        if owner.refs.borrow().len() - given.len() > MAX_REFS + refs::REFS_SLACK {
            // Holders in Lua let go only when Lua collects.
            let all: Vec<Rc<Res>> = self.resources.borrow().values().cloned().collect();
            for res in all {
                let _ = res.lua.gc_collect();
            }
            self.free_released();
            given = self.only_given(&owner.name);
            let over = (owner.refs.borrow().len() - given.len()).saturating_sub(MAX_REFS);
            let old = owner.refs.borrow().oldest(over, &given);
            for id in old {
                self.forget_ref(owner, id);
            }
        }
        if given.len() > netref::MAX_GIVEN_RESOURCE {
            self.take_back(&given, netref::MAX_GIVEN_RESOURCE);
            self.free_released();
        }
    }

    /// Lets go of the functions whose references nobody holds any more.
    fn free_released(&self) {
        let notes = self.released.take();
        for (owner, id) in notes.local {
            if let Some(res) = self.get(&owner) {
                self.forget_ref(&res, id);
            }
        }
        if !notes.remote.is_empty() {
            self.remote_released(notes.remote);
        }
    }

    fn forget_ref(&self, owner: &Rc<Res>, id: u64) {
        // Ids are never used twice, so one of an earlier run of the resource isn't here.
        if !owner.refs.borrow_mut().remove(id) {
            return;
        }
        let slot = owner.foreign_ids.borrow_mut().remove(&id);
        let f = owner.funcs.borrow_mut().remove(&id);
        drop(f);
        if let Some(rt) = slot.and_then(|s| self.foreign(s)) {
            rt.forget_ref(&owner.name, id);
        }
    }

    /// Makes `v` in `res`'s Lua state, with each function reference as a function that calls its owner. The
    /// owner's own function comes back as itself.
    fn to_lua_with_refs(&self, res: &Rc<Res>, v: &ScriptValue) -> mlua::Result<Value> {
        v.to_lua_with(&res.lua, &|r| {
            if r.owner() == res.name && r.incarnation() == res.incarnation && res.refs.borrow().holds(r.id()) {
                if let Some(f) = res.func(r.id()) {
                    return Ok(Value::Function(f));
                }
            }
            if r.is_remote() {
                let f = self.remote_caller(res, r)?;
                Self::note_reference(&res.lua, &f, r)?;
                return Ok(Value::Function(f));
            }
            let (this, called, holder) = (self.this.clone(), r.clone(), Rc::downgrade(res));
            let call = res.lua.create_function(move |_, (can_wait, args): (bool, MultiValue)| {
                let sh = this.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
                let holder = holder.upgrade().ok_or_else(|| lua_err("this resource has stopped"))?;
                let copied = args.iter().enumerate()
                    .map(|(i, v)| sh.copy_with_refs(&holder, v).map_err(|e| lua_err(format!("function of {}: argument {}: {e}", called.owner(), i + 1))))
                    .collect::<mlua::Result<Vec<_>>>()?;
                let out = sh.call_ref_copied(&called, copied, if can_wait { Wait::Answer } else { Wait::Abandon }).map_err(lua_err)?;
                sh.called_in_lua(&holder, out)
            })?;
            let helpers: Table = res.lua.named_registry_value(netref::REMOTE_HELPERS)?;
            let f: Function = helpers.raw_get::<Function>("caller")?.call(call)?;
            Self::note_reference(&res.lua, &f, r)?;
            Ok(Value::Function(f))
        })
    }

    /// Calls a function reference with copied arguments, in whichever runtime its function is.
    fn call_ref_copied(&self, r: &FuncRef, copied: Vec<ScriptValue>, wait: Wait) -> Result<Called, String> {
        let owner = r.owner();
        if r.is_remote() {
            return Err(format!("a function of {owner} answers later, so it can't be called here"));
        }
        let gone = || format!("function reference into {owner}: that resource has stopped or restarted since");
        let res = self.get(owner).filter(|o| o.incarnation == r.incarnation()).ok_or_else(gone)?;
        if !res.refs.borrow().holds(r.id()) {
            return Err(format!("function reference into {owner}: it was let go (a resource keeps its newest {MAX_REFS})"));
        }
        match self.callee(&res, r.id()).ok_or_else(gone)? {
            Callee::Lua(f) => self.run_copied(&res, f, &format!("function of {owner}"), copied, wait),
            Callee::Foreign(rt) if wait == Wait::Answer => {
                Ok(self.answered(&res, &format!("function of {owner}"), |reply| rt.call_waiting(owner, r.id(), copied, false, reply))?)
            }
            Callee::Foreign(rt) => self.named(&format!("function of {owner}"), || rt.call_ref(owner, r.id(), copied)).map(Called::Done).map_err(|e| format!("function of {owner} failed: {e}")),
        }
    }

    /// Makes a call of a [`Foreign`] runtime's function that may answer at once or later.
    fn answered(&self, res: &Rc<Res>, label: &str, call: impl FnOnce(Reply)) -> Result<Called, String> {
        let (reply, waiting) = self.local_reply(res, label);
        self.named(label, || call(reply));
        waiting.stands()
    }

    /// What a function of `res` returned, copied.
    fn results_of(&self, res: &Rc<Res>, out: &MultiValue) -> Result<Vec<ScriptValue>, String> {
        out.iter().map(|v| self.copy_with_refs(res, v).map_err(|e| format!("result: {e}"))).collect()
    }

    /// Runs `f` of `res` as a thread with copied arguments and copies its results out. `wait` says what happens if it
    /// waits.
    fn run_copied(&self, res: &Rc<Res>, f: Function, label: &str, copied: Vec<ScriptValue>, wait: Wait) -> Result<Called, String> {
        self.profiler.label(|| label.into());
        let entered = self.enter(res, self.limits.call);
        self.profiler.unlabel();
        let _entered = entered.map_err(|e| describe(&e))?;
        let vals = copied.iter().map(|v| self.to_lua_with_refs(res, v)).collect::<mlua::Result<Vec<_>>>().map_err(|e| describe(&e))?;
        // A thread, so the time budget can end it even inside pcall.
        let thread = res.lua.create_thread(f).map_err(|e| describe(&e))?;
        let out: MultiValue = thread
            .resume(MultiValue::from_iter(vals))
            .map_err(|e| {
                if out_of_memory(&e) {
                    res.meter.memory_refused();
                }
                format!("{label} failed: {}", describe(&e))
            })?;
        if thread.status() == ThreadStatus::Resumable {
            if res.tripped.get() > 0 {
                return Err(format!("{label} failed: {BUDGET_ERROR}"));
            }
            if wait == Wait::Refuse {
                return Err(format!("{label} called Wait or Citizen.Await, and its caller can't wait: call it from a thread"));
            }
            let at = thread.to_pointer() as usize;
            self.schedule(res, thread, wait_ms(&out)).map_err(|e| format!("{label}: {}", describe(&e)))?;
            if wait == Wait::Abandon {
                return Ok(Called::Done(Vec::new()));
            }
            let (reply, waiting) = self.local_reply(res, label);
            res.replies.borrow_mut().insert(at, reply);
            return Ok(Called::Waits(waiting));
        }
        self.results_of(res, &out).map(Called::Done).map_err(|e| format!("{label}: {e}"))
    }

    /// Calls an export with copied arguments, in whichever runtime holds it.
    fn call_export_copied(&self, target: &str, name: &str, copied: Vec<ScriptValue>, wait: Wait) -> Result<Called, String> {
        let missing = || format!("No such export {name} in resource {target}");
        let res = self.answers_for(target).ok_or_else(missing)?;
        let target = res.name.as_str();
        let id = *self.reg.borrow().exports.get(&(target.to_string(), name.to_string())).ok_or_else(missing)?;
        let f = match self.callee(&res, id).ok_or_else(missing)? {
            Callee::Lua(f) => f,
            Callee::Foreign(rt) if wait == Wait::Answer => {
                return self.answered(&res, &format!("export {target}.{name}"), |reply| rt.call_waiting(&res.name, id, copied, true, reply));
            }
            Callee::Foreign(rt) => {
                return self.named(&format!("export {target}.{name}"), || rt.call_export(&res.name, id, copied)).map(Called::Done).map_err(|e| format!("export {target}.{name} failed: {e}"));
            }
        };
        self.run_copied(&res, f, &format!("export {target}.{name}"), copied, wait)
    }

    fn state_set(&self, res: &str, bag: &str, key: String, value: Value, replicated: bool) -> mlua::Result<()> {
        let value = ScriptValue::from_lua_with(&value, &mut |_| Err("state bag values can't hold functions".into())).map_err(lua_err)?;
        let value = Some(value);
        self.state_set_copied(res, bag, key, value, replicated).map_err(lua_err)
    }

    fn state_set_copied(&self, res: &str, bag: &str, key: String, value: Option<ScriptValue>, replicated: bool) -> Result<(), String> {
        let bag = Bag::parse(bag).ok_or_else(|| format!("unknown state bag {bag:?}"))?;
        match bag {
            // On a client anyone may keep a value of their own on an entity; one everyone gets is the owner's to write.
            Bag::Entity(h) if self.side == Side::Client && !replicated && self.ext.can_read_entity_state(h) => {}
            _ => self.ext.check_state_write(bag)?,
        }
        let value = value.filter(|v| *v != ScriptValue::Nil);
        if let Some(v) = &value {
            v.to_state().map_err(|e| format!("state {key:?}: {e}"))?;
        }
        match &value {
            Some(v) => self.state.borrow_mut().insert((bag, key.clone()), v.clone()),
            None => self.state.borrow_mut().remove(&(bag, key.clone())),
        };
        self.state_writes.borrow_mut().push(QueuedStateWrite {
            write: StateWrite { resource: res.to_string(), bag, key, value, replicated },
            entity_author: None,
        });
        Ok(())
    }

    fn retire_owned_write(&self, write: &QueuedStateWrite) {
        if let Some(author) = write.entity_author {
            self.owned_entity_pending.set(self.owned_entity_pending.get().saturating_sub(1));
            if let Some(r) = self.get(&write.write.resource).filter(|r| r.incarnation == author) {
                r.owned_entity_pending.set(r.owned_entity_pending.get().saturating_sub(1));
            }
        }
    }

    /// Runs `f` on `res`'s key-value store, opening it first if needed.
    fn with_kvp<T>(&self, res: &str, f: impl FnOnce(&mut kvp::KvpStore) -> mlua::Result<T>) -> mlua::Result<T> {
        let mut open = self.kvp.borrow_mut();
        if !open.contains_key(res) {
            let dir = self.kvp_dir.borrow().clone().ok_or_else(|| lua_err(format!("resource KVP storage is off on this {}", self.side.name())))?;
            let (store, report) = kvp::KvpStore::open(&dir, res, self.limits.kvp)
                .map_err(|e| lua_err(format!("can't open this resource's KVP store in {}: {e}", dir.display())))?;
            if report.torn_bytes > 0 {
                self.say(res, true, format!(
                    "KVP store {}: dropped {} bytes of a write that never finished (the {} stopped mid-write); earlier values are intact",
                    store.path().display(),
                    report.torn_bytes,
                    self.side.name()
                ));
            }
            open.insert(res.to_string(), store);
            self.count_closed_kvp(&dir, &open);
        }
        f(open.get_mut(res).expect("opened above"))
    }

    fn count_closed_kvp(&self, dir: &std::path::Path, open: &BTreeMap<String, kvp::KvpStore>) {
        if self.limits.kvp.folder.is_some() {
            self.kvp_closed_bytes.set(kvp::folder_bytes(dir, |f| open.values().any(|s| s.path().file_name() == Some(f))));
        }
    }

    /// Whether `more` bytes still fit in what all resources' stores may take together.
    fn kvp_room(&self, more: usize) -> mlua::Result<()> {
        let Some(most) = self.limits.kvp.folder else { return Ok(()) };
        let open: u64 = self.kvp.borrow().values().map(|s| s.log_len() + s.pending() as u64).sum();
        if self.kvp_closed_bytes.get() + open + more as u64 > most {
            return Err(lua_err(format!("this server's resources already keep all of the {} MiB they may on this {}", most >> 20, self.side.name())));
        }
        Ok(())
    }

    /// Writes every resource's buffered `_NO_SYNC` KVP changes to disk, logging failures.
    fn flush_kvp(&self) {
        for (name, store) in self.kvp.borrow_mut().iter_mut() {
            if let Err(e) = store.flush() {
                self.say(name, true, format!("KVP flush: {e}"));
            }
        }
    }

    /// Flushes and closes `res`'s key-value store.
    fn close_kvp(&self, res: &str) {
        let store = self.kvp.borrow_mut().remove(res);
        if let Some(mut store) = store {
            if let Err(e) = store.flush() {
                self.say(res, true, format!("KVP flush: {e}; changes made with a _NoSync write since the last flush are lost"));
            }
            if let Some(dir) = store.path().parent() {
                self.count_closed_kvp(dir, &self.kvp.borrow());
            }
        }
    }

    /// The running resource other scripts mean by `name`: its own, or the one that stands in for it.
    fn answers_for(&self, name: &str) -> Option<Rc<Res>> {
        self.get(name).or_else(|| self.get(&self.stand_in(name)?))
    }

    /// Who stands in for `name`, unless a resource of that name is here.
    fn stand_in(&self, name: &str) -> Option<String> {
        if self.resources.borrow().contains_key(name) || self.known.borrow().contains(name) {
            return None;
        }
        self.stand_ins.borrow().get(name).cloned()
    }

    fn remove(&self, name: &str) -> Option<Rc<Res>> {
        self.reg.borrow_mut().forget(name);
        self.forget_net(name);
        let res = self.resources.borrow_mut().remove(name)?;
        if res.owned_entity_pending.get() != 0 {
            self.state_writes.borrow_mut().retain(|w| {
                if w.entity_author != Some(res.incarnation) { return true }
                self.retire_owned_write(w);
                false
            });
        }
        for slot in res.foreign_slots.borrow().clone() {
            if let Some(rt) = self.foreign(slot) {
                rt.stop(name);
            }
        }
        res.sleepers.borrow_mut().clear();
        res.funcs.borrow_mut().clear();
        res.foreign_ids.borrow_mut().clear();
        drop(res.replies.take());
        res.finds.borrow_mut().clear();
        self.close_kvp(name);
        Some(res)
    }
}

/// Decode before taking the storage borrow. Only raw reads and bounded
/// copies occur here. Entries are [string key, string value or false].
type KvpBatch = Vec<(Vec<u8>, Option<Vec<u8>>)>;

fn decode_kvp_batch(changes: Table, limits: KvpLimits) -> mlua::Result<KvpBatch> {
    let invalid = || lua_err("resource KVP batch expects a dense list of [key, string or false] pairs");
    let size = changes.raw_len();
    if !(1..=kvp::BATCH_ENTRIES).contains(&size) {
        return Err(lua_err("resource KVP batch expects 1 to 16 changes"));
    }
    if changes.clone().pairs::<Value, Value>().take(size + 1).count() != size {
        return Err(invalid());
    }
    let mut bytes = 0usize;
    let mut out: KvpBatch = Vec::with_capacity(size);
    for i in 1..=size {
        let entry: Table = changes.raw_get(i)?;
        if entry.raw_len() != 2 || entry.clone().pairs::<Value, Value>().take(3).count() != 2 {
            return Err(invalid());
        }
        let Value::String(key) = entry.raw_get::<Value>(1)? else {
            return Err(invalid());
        };
        let value: Value = entry.raw_get(2)?;
        let value = match value {
            Value::String(s) => Some(s),
            Value::Boolean(false) => None,
            _ => return Err(invalid()),
        };
        let key = key.as_bytes();
        let value = value.as_ref().map(|s| s.as_bytes());
        bytes = bytes.saturating_add(key.len()).saturating_add(value.as_ref().map_or(0, |v| v.len()));
        if bytes > kvp::BATCH_BYTES {
            return Err(lua_err("resource KVP batch input exceeds 16 KiB"));
        }
        if key.is_empty() || key.len() > limits.key.min(usize::from(u16::MAX))
            || value.as_ref().is_some_and(|v| v.len() > limits.value)
        {
            return Err(lua_err("invalid resource KVP batch key or value size"));
        }
        if out.iter().any(|(k, _)| k.as_slice() == &*key) {
            return Err(lua_err("duplicate resource KVP batch key"));
        }
        out.push((key.to_vec(), value.map(|v| v.to_vec())));
    }
    Ok(out)
}

/// Native functions for one resource's prelude.
fn natives(sh: &Rc<Shared>, lua: &Lua, me: &str) -> mlua::Result<Table> {
    let n = lua.create_table()?;
    let handle = ResHandle { sh: Rc::downgrade(sh), name: me.to_string() };
    let w = Rc::downgrade(sh);
    let me = me.to_string();
    // Each native gets the runtime and its own resource; both may be gone once the resource stops.
    let ctx = move || -> mlua::Result<(Rc<Shared>, Rc<Res>)> {
        let sh = w.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
        let res = sh.get(&me).ok_or_else(|| lua_err("this resource has stopped"))?;
        Ok((sh, res))
    };

    n.set("resource_name", lua.create_string(me_name(&ctx)?)?)?;

    let c = ctx.clone();
    n.set("log", lua.create_function(move |_, s: String| {
        let (sh, res) = c()?;
        sh.say(&res.name, false, s.trim_end_matches('\n'));
        Ok(())
    })?)?;

    n.set("plain", lua.create_function(|lua, src: mlua::LuaString| {
        let bytes = src.as_bytes();
        match dialect::plain(&bytes) {
            std::borrow::Cow::Borrowed(_) => Ok(src.clone()),
            std::borrow::Cow::Owned(text) => lua.create_string(&text),
        }
    })?)?;
    // SixM v0.4: `msgpack`: the bytes of an event's arguments, or of one value.
    n.set("pack", lua.create_function(|lua, (one, args): (bool, MultiValue)| {
        use revived_proto::netevent::{self, MAX_LATENT_PAYLOAD};
        let mut budget = value::CopyBudget::new(MAX_LATENT_PAYLOAD);
        let args = args.iter().map(|v| {
            ScriptValue::from_lua_within(v, &mut budget, &mut |_| Err("a function can't be packed: send it with an event".into())).map(|v| v.to_arg())
        }).collect::<Result<Vec<_>, String>>().map_err(lua_err)?;
        let packed = netevent::pack(&args);
        if packed.len() > MAX_LATENT_PAYLOAD {
            return Err(lua_err(format!("msgpack: over {MAX_LATENT_PAYLOAD} bytes")));
        }
        lua.create_string(if one { &packed[1..] } else { &packed[..] })
    })?)?;
    n.set("unpack", lua.create_function(|lua, (one, packed): (bool, mlua::LuaString)| {
        let packed = packed.as_bytes();
        if packed.len() > revived_proto::netevent::MAX_LATENT_PAYLOAD {
            return Err(lua_err("msgpack: too long"));
        }
        let args = if one {
            let mut list = vec![0x91];
            list.extend_from_slice(&packed);
            revived_proto::netevent::unpack(&list)
        } else {
            revived_proto::netevent::unpack(&packed)
        };
        let args = args.map_err(|e| lua_err(format!("msgpack: {e}")))?;
        args.iter().map(|a| ScriptValue::from_arg(a).to_lua(lua)).collect::<mlua::Result<MultiValue>>()
    })?)?;
    n.set("joaat", lua.create_function(|_, s: mlua::LuaString| Ok(dialect::joaat(&s.as_bytes())))?)?;

    let c = ctx.clone();
    n.set("schedule", lua.create_function(move |_, (f, ms): (Function, f64)| {
        let (sh, res) = c()?;
        let t = res.lua.create_thread(f)?;
        let ms = if ms.is_finite() && ms > 0.0 { ms as u64 } else { 0 };
        sh.schedule(&res, t, ms)
    })?)?;

    let c = ctx.clone();
    n.set("run_now", lua.create_function(move |_, f: Function| {
        let (sh, res) = c()?;
        sh.spawn(&res, f, MultiValue::new(), None, sh.limits.call, "thread");
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("unschedule", lua.create_function(move |_, id: u64| {
        let (_, res) = c()?;
        let gone: Vec<Sleeper> = res.sleepers.borrow_mut().extract_if(.., |s| s.seq == id).collect();
        for s in &gone {
            let waited_for = res.replies.borrow_mut().remove(&(s.thread.to_pointer() as usize));
            drop(waited_for);
        }
        drop(gone);
        Ok(())
    })?)?;

    // Goes on with a waiting thread at once, however long it still had to wait (Citizen.Await): what settles a promise
    // finds the waiting thread's work done when it goes on itself. Calls that nest deep leave it to the next tick.
    let c = ctx.clone();
    n.set("wake", lua.create_function(move |_, thread: Thread| {
        let (sh, res) = c()?;
        let mut waiting = res.sleepers.borrow_mut();
        let Some(at) = waiting.iter().position(|s| s.thread == thread) else { return Ok(()) };
        if sh.stack.borrow().len() >= MAX_NESTING / 2 {
            waiting[at].wake = 0;
            return Ok(());
        }
        let s = waiting.remove(at);
        drop(waiting);
        sh.resume(&res, s.thread, MultiValue::new(), None, sh.limits.call, "thread");
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("profiler_enter", lua.create_function({
        let c = ctx.clone();
        move |_, name: mlua::LuaString| {
            let (sh, res) = c()?;
            sh.profiler.enter_scope(&res.name, &name.to_string_lossy());
            Ok(())
        }
    })?)?;
    n.set("profiler_exit", lua.create_function({
        let c = ctx.clone();
        move |_, ()| {
            c()?.0.profiler.exit_scope();
            Ok(())
        }
    })?)?;
    n.set("profiler_on", lua.create_function({
        let c = ctx.clone();
        move |_, ()| Ok(c()?.0.profiler.is_recording())
    })?)?;
    n.set("now", lua.create_function(move |_, ()| Ok(c()?.0.now() as i64))?)?;

    let c = ctx.clone();
    n.set("add_handler", lua.create_function(move |_, (event, f): (String, Function)| {
        let (sh, res) = c()?;
        let id = sh.next_id();
        res.funcs.borrow_mut().insert(id, f);
        sh.reg.borrow_mut().handlers.entry(event).or_default().push((res.name.clone(), id));
        Ok(id)
    })?)?;

    if sh.side == Side::Server {
        let c = ctx.clone();
        n.set("add_connecting_handler", lua.create_function(move |_, f: Function| {
            let (sh, res) = c()?;
            let id = sh.next_id();
            res.funcs.borrow_mut().insert(id, f);
            sh.reg.borrow_mut().connecting.push((res.name.clone(), id));
            Ok(id)
        })?)?;
    }

    let c = ctx.clone();
    n.set("remove_handler", lua.create_function(move |_, id: u64| {
        let (sh, res) = c()?;
        let mut reg = sh.reg.borrow_mut();
        for list in reg.handlers.values_mut() {
            list.retain(|(r, i)| !(*r == res.name && *i == id));
        }
        reg.handlers.retain(|_, l| !l.is_empty());
        reg.connecting.retain(|(r, i)| !(*r == res.name && *i == id));
        res.funcs.borrow_mut().remove(&id);
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("register_net", lua.create_function(move |_, event: String| {
        let (sh, res) = c()?;
        sh.reg.borrow_mut().net_events.insert((res.name.clone(), event));
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("trigger", lua.create_function(move |_, (event, args): (String, MultiValue)| {
        let (sh, res) = c()?;
        // SixM: whether a handler canceled it (FiveM's TriggerEvent returns nothing; this is an addition).
        sh.trigger(&event, Args::Lua(&res, args), From::Server, false)
            .map_err(|e| lua_err(format!("TriggerEvent {event}: {e}")))
    })?)?;

    let c = ctx.clone();
    n.set("cancel", lua.create_function(move |_, ()| {
        let (sh, _) = c()?;
        sh.cancel.cancel();
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("was_canceled", lua.create_function(move |_, ()| Ok(c()?.0.cancel.was_canceled()))?)?;

    let c = ctx.clone();
    n.set("export", lua.create_function(move |_, (name, f): (String, Function)| {
        let (sh, res) = c()?;
        let id = sh.next_id();
        res.funcs.borrow_mut().insert(id, f);
        if let Some(old) = sh.reg.borrow_mut().exports.insert((res.name.clone(), name), id) {
            res.funcs.borrow_mut().remove(&old);
        }
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("call_export", lua.create_function(move |_, (target, name, can_wait, args): (String, String, bool, MultiValue)| {
        let (sh, res) = c()?;
        sh.call_export(&res, &target, &name, can_wait, args)
    })?)?;

    let c = ctx.clone();
    n.set("register_command", lua.create_function(move |_, (name, f, restricted): (String, Function, bool)| {
        let (sh, res) = c()?;
        let key = name.to_ascii_lowercase();
        if key.is_empty() || key.chars().any(char::is_whitespace) {
            return Err(lua_err(format!("RegisterCommand: {name:?} is not a command name")));
        }
        let mut reg = sh.reg.borrow_mut();
        if let Some((owner, ..)) = reg.commands.get(&key) {
            if *owner != res.name {
                return Err(lua_err(format!("RegisterCommand: /{key} is already registered by resource {owner}")));
            }
        }
        let id = sh.next_id();
        res.funcs.borrow_mut().insert(id, f);
        if let Some((_, old, _)) = reg.commands.insert(key, (res.name.clone(), id, restricted)) {
            res.funcs.borrow_mut().remove(&old);
        }
        Ok(id)
    })?)?;

    // Only a command of the resource's own Lua scripts: ids are easy to guess.
    let c = ctx.clone();
    n.set("unregister_command", lua.create_function(move |_, id: u64| {
        let (sh, res) = c()?;
        let mut reg = sh.reg.borrow_mut();
        let before = reg.commands.len();
        reg.commands.retain(|_, (owner, i, _)| !(*owner == res.name && *i == id && res.funcs.borrow().contains_key(&id)));
        if reg.commands.len() != before {
            res.funcs.borrow_mut().remove(&id);
        }
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("execute", lua.create_function(move |_, line: String| {
        let (sh, res) = c()?;
        sh.ext.command_asked(&res.name, &line);
        sh.commands_out.borrow_mut().push(ConsoleCall::Line { resource: res.name.clone(), line });
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("resource_command", lua.create_function(move |_, (start, name): (bool, String)| {
        let (sh, res) = c()?;
        let verb = if start { "start" } else { "stop" };
        sh.commands_out.borrow_mut().push(ConsoleCall::Resource { resource: res.name.clone(), verb, name });
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("convar", lua.create_function(move |_, name: String| {
        let (sh, res) = c()?;
        let read = sh.convars.borrow_mut().read(&res.name, &name);
        Ok(read.unwrap_or_else(|()| {
            sh.say(&res.name, true, format!("may not read the convar {name}: add_convar_permission gave it to other resources, so this one gets the default"));
            None
        }))
    })?)?;
    convar::install(&n, lua, &ctx, sh.side)?;

    let c = ctx.clone();
    n.set("invoking", lua.create_function(move |_, ()| {
        let (sh, res) = c()?;
        let stack = sh.stack.borrow();
        let below = stack.len().checked_sub(2).and_then(|i| stack.get(i));
        Ok(below.filter(|n| **n != res.name).cloned())
    })?)?;

    let c = ctx.clone();
    n.set("resource_names", lua.create_function(move |lua, ()| {
        let (sh, _) = c()?;
        let names: Vec<String> = sh.resources.borrow().keys().map(|k| k.to_string()).collect();
        lua.create_sequence_from(names)
    })?)?;

    let c = ctx.clone();
    n.set("resource_state", lua.create_function(move |_, name: String| {
        let (sh, _) = c()?;
        let name = sh.stand_in(&name).unwrap_or(name);
        Ok(match sh.get(&name).map(|r| r.phase.get()) {
            Some(Phase::Starting) => "starting",
            Some(Phase::Started) => "started",
            Some(Phase::Stopping) => "stopping",
            None if sh.known.borrow().contains(&name) || sh.ran.borrow().contains(&name) => "stopped",
            None => "missing",
        })
    })?)?;

    if sh.side == Side::Server {
        let c = ctx.clone();
        n.set("resource_metadata_count", lua.create_function(move |_, (resource, key): (Value, Value)| {
            let (sh, _) = c()?;
            let (Value::String(resource), Value::String(key)) = (resource, key) else { return Ok(0) };
            let (Ok(resource), Ok(key)) = (resource.to_str(), key.to_str()) else { return Ok(0) };
            Ok(sh.get(&resource).filter(|r| r.phase.get() == Phase::Started)
                .and_then(|r| r.metadata.as_ref().map(|entries| entries.iter().filter(|e| e.key == &*key).count()))
                .unwrap_or(0))
        })?)?;
        let c = ctx.clone();
        n.set("resource_metadata", lua.create_function(move |_, (resource, key, index): (Value, Value, Value)| {
            let (sh, _) = c()?;
            let (Value::String(resource), Value::String(key)) = (resource, key) else { return Ok(None) };
            let (Ok(resource), Ok(key)) = (resource.to_str(), key.to_str()) else { return Ok(None) };
            let index = match index {
                Value::Integer(n) => usize::try_from(n).ok(),
                Value::Number(n) if n >= 0.0 && n <= f64::from(u32::MAX) && n.fract() == 0.0 => Some(n as usize),
                _ => None,
            };
            let Some(index) = index else { return Ok(None) };
            Ok(sh.get(&resource).filter(|r| r.phase.get() == Phase::Started)
                .and_then(|r| r.metadata.as_ref().and_then(|entries| entries.iter().filter(|e| e.key == &*key).nth(index).map(|e| e.value.clone()))))
        })?)?;
    }

    let c = ctx.clone();
    n.set("state_get", lua.create_function(move |lua, (bag, key): (String, String)| {
        let (sh, _) = c()?;
        let Some(bag) = Bag::parse(&bag) else { return Ok(Value::Nil) };
        if matches!(bag, Bag::Entity(h) if sh.ext.check_state_write(bag).is_err() && !sh.ext.can_read_entity_state(h)) { return Ok(Value::Nil) }
        let v = sh.state.borrow().get(&(bag, key)).cloned();
        v.map_or(Ok(Value::Nil), |v| v.to_lua(lua))
    })?)?;

    let c = ctx.clone();
    n.set("state_set", lua.create_function(move |_, (bag, key, value, replicated): (String, String, Value, bool)| {
        let (sh, res) = c()?;
        sh.state_set(&res.name, &bag, key, value, replicated)
    })?)?;

    let c = ctx.clone();
    n.set("add_state_handler", lua.create_function(move |_, (key, bag, f): (Option<String>, Option<String>, Function)| {
        let (sh, res) = c()?;
        let id = sh.next_id();
        res.funcs.borrow_mut().insert(id, f);
        let nonempty = |s: Option<String>| s.filter(|s| !s.is_empty());
        sh.reg.borrow_mut().state_handlers.push((id, res.name.clone(), nonempty(key), nonempty(bag)));
        Ok(id)
    })?)?;

    // SixM: io, os and GetResourcePath: servers only.
    if sh.side == Side::Server {
        let (_, res) = ctx()?;
        luaio::install(lua, sh, &res)?;
        let c = ctx.clone();
        n.set("resource_path", lua.create_function(move |_, name: String| Ok(c()?.0.disk.shown(&name)))?)?;
    }

    // SixM v0.4: LoadResourceFile and SaveResourceFile, inside the named resource's files only.
    let c = ctx.clone();
    n.set("load_file", lua.create_function(move |lua, (resource, path): (String, String)| {
        let (sh, res) = c()?;
        let limit = MAX_RESOURCE_FILE.min((sh.limits.memory / 2) as u64);
        let source = sh.files.borrow().get(&resource).cloned();
        let read = files::load(&sh, source, &resource, &path, limit);
        match read {
            Ok(Some(bytes)) => Ok(Value::String(lua.create_string(&bytes)?)),
            Ok(None) => Ok(Value::Nil),
            Err(e) => {
                sh.say(&res.name, true, format!("LoadResourceFile({resource}, {path}): {e}"));
                Ok(Value::Nil)
            }
        }
    })?)?;

    let c = ctx.clone();
    n.set("save_file", lua.create_function(move |_, (resource, path, data, len): (String, String, mlua::LuaString, Option<i64>)| {
        let (sh, res) = c()?;
        let refuse = |why: String| {
            sh.say(&res.name, true, format!("SaveResourceFile({resource}, {path}): {why}"));
            Ok(false)
        };
        if sh.side == Side::Client {
            return refuse("files can only be saved by server scripts".into());
        }
        if sh.disk.shown(&resource).is_none() {
            return refuse("this resource has no folder".into());
        }
        if resource != res.name && !sh.disk.may_write(&res.name, &resource) {
            return refuse(format!(
                "a resource may only save into its own folder ({0}), unless the owner allows it: add_filesystem_permission {0} write {resource}",
                res.name
            ));
        }
        let bytes = data.as_bytes();
        let n = match len {
            None | Some(-1) => bytes.len(),
            Some(l) if l >= 0 => (l as usize).min(bytes.len()),
            Some(_) => return refuse("the length must be -1 or at least 0".into()),
        };
        if n as u64 > MAX_RESOURCE_FILE {
            return refuse(format!("the file takes {n} bytes; at most {MAX_RESOURCE_FILE} are allowed"));
        }
        let rel = match sixm_resources::files::clean_path(&path) {
            Ok(rel) => rel,
            Err(e) => return refuse(e.to_string()),
        };
        match files::Disk::new(&sh, &res).patient().save(&format!("@{resource}/{rel}"), &bytes[..n]) {
            Ok(()) => Ok(true),
            Err(e) => refuse(e.to_string()),
        }
    })?)?;

    // Resource KVP. Keys and string values are Lua strings (bytes); kinds are 's', 'i' and 'f'.
    let c = ctx.clone();
    n.set("kvp_set", lua.create_function(move |_, (key, kind, value, sync): (mlua::LuaString, String, Value, bool)| {
        let (sh, res) = c()?;
        let v = match (kind.as_str(), &value) {
            ("s", Value::String(s)) => KvpValue::Str(s.as_bytes().to_vec()),
            ("s", Value::Integer(_) | Value::Number(_)) => KvpValue::Str(value.to_string()?.into_bytes()),
            // FiveM's KVP natives take 32-bit ints and floats, as native arguments do.
            ("i", Value::Integer(i)) => KvpValue::Int(*i as i32),
            ("i", Value::Number(n)) if n.is_finite() => KvpValue::Int(*n as i64 as i32),
            ("f", Value::Integer(i)) => KvpValue::Float(*i as f32),
            ("f", Value::Number(n)) => KvpValue::Float(*n as f32),
            ("s", _) => return Err(lua_err(format!("SetResourceKvp: the value must be a string, not a {}", value.type_name()))),
            (k, _) => {
                let what = if k == "i" { "SetResourceKvpInt" } else { "SetResourceKvpFloat" };
                return Err(lua_err(format!("{what}: the value must be a number, not a {}", value.type_name())));
            }
        };
        sh.with_kvp(&res.name, |_| Ok(()))?;
        // The record's own bytes, a new file's header and room for the other values.
        sh.kvp_room(key.as_bytes().len() + v.len() + 20)?;
        sh.with_kvp(&res.name, |st| st.write(&key.as_bytes(), Some(v), sync).map_err(lua_err))
    })?)?;

    if sh.side == Side::Server {
        let c = ctx.clone();
        n.set("kvp_batch", lua.create_function(move |_, changes: Table| {
            let (sh, res) = c()?;
            let changes = decode_kvp_batch(changes, sh.limits.kvp)?;
            #[cfg(unix)]
            {
                let mut open = sh.kvp.borrow_mut();
                let store = open.get_mut(&res.name).ok_or_else(|| lua_err("open this resource's KVP store with an ordinary KVP call before a batch"))?;
                store.write_batch(changes).map_err(lua_err)?;
                Ok(true)
            }
            #[cfg(not(unix))]
            {
                let _ = (sh, res, changes);
                Err::<bool, _>(lua_err("resource KVP batches are unavailable on this platform"))
            }
        })?)?;
    }

    let c = ctx.clone();
    n.set("kvp_get", lua.create_function(move |lua, (key, kind): (mlua::LuaString, String)| {
        let (sh, res) = c()?;
        // Copy the value out first: making Lua values can run finalizers, which may call back in.
        let v = sh.with_kvp(&res.name, |st| Ok(st.get(&key.as_bytes()).cloned()))?;
        // A missing key, or one holding another type, reads as nil, 0 or 0.0.
        Ok(match (kind.as_str(), v) {
            ("s", Some(KvpValue::Str(s))) => Value::String(lua.create_string(s)?),
            ("s", _) => Value::Nil,
            ("i", Some(KvpValue::Int(i))) => Value::Integer(i64::from(i)),
            ("i", _) => Value::Integer(0),
            (_, Some(KvpValue::Float(f))) => Value::Number(f64::from(f)),
            _ => Value::Number(0.0),
        })
    })?)?;

    let c = ctx.clone();
    n.set("kvp_delete", lua.create_function(move |_, (key, sync): (mlua::LuaString, bool)| {
        let (sh, res) = c()?;
        sh.with_kvp(&res.name, |st| st.write(&key.as_bytes(), None, sync).map_err(lua_err))
    })?)?;

    let c = ctx.clone();
    n.set("kvp_flush", lua.create_function(move |_, ()| {
        let (sh, res) = c()?;
        sh.with_kvp(&res.name, |st| st.flush().map_err(lua_err))
    })?)?;

    let c = ctx.clone();
    n.set("kvp_find_start", lua.create_function(move |_, prefix: mlua::LuaString| {
        let (sh, res) = c()?;
        sh.with_kvp(&res.name, |_| Ok(()))?;
        let mut finds = res.finds.borrow_mut();
        if finds.len() >= sh.limits.kvp.finds {
            return Ok(-1);
        }
        let h = loop {
            // Handles are unique in the runtime, so another resource's handle never finds anything here.
            let h = (sh.next_id() % i32::MAX as u64) as i32;
            if h > 0 && !finds.contains_key(&h) {
                break h;
            }
        };
        finds.insert(h, (prefix.as_bytes().to_vec(), None));
        Ok(h)
    })?)?;

    let c = ctx.clone();
    n.set("kvp_find_next", lua.create_function(move |lua, handle: Value| {
        let (sh, res) = c()?;
        let Some(h) = (match handle {
            Value::Integer(i) => i32::try_from(i).ok(),
            Value::Number(n) if n.fract() == 0.0 => i32::try_from(n as i64).ok(),
            _ => None,
        }) else {
            return Ok(Value::Nil);
        };
        let next = {
            let mut finds = res.finds.borrow_mut();
            let Some((prefix, last)) = finds.get_mut(&h) else { return Ok(Value::Nil) };
            let next = sh.with_kvp(&res.name, |st| Ok(st.next_key(prefix, last.as_deref()).map(<[u8]>::to_vec)))?;
            if let Some(k) = &next {
                *last = Some(k.clone());
            }
            next
        };
        match next {
            Some(k) => Ok(Value::String(lua.create_string(&k)?)),
            None => Ok(Value::Nil),
        }
    })?)?;

    let c = ctx.clone();
    n.set("kvp_find_end", lua.create_function(move |_, handle: Value| {
        let (_, res) = c()?;
        if let Value::Integer(i) = handle {
            if let Ok(h) = i32::try_from(i) {
                res.finds.borrow_mut().remove(&h);
            }
        }
        Ok(())
    })?)?;

    let c = ctx;
    n.set("remove_state_handler", lua.create_function(move |_, id: u64| {
        let (sh, res) = c()?;
        sh.reg.borrow_mut().state_handlers.retain(|(i, r, ..)| !(*i == id && *r == res.name));
        res.funcs.borrow_mut().remove(&id);
        Ok(())
    })?)?;

    sh.ext.natives(&handle, lua, &n)?;
    Ok(n)
}

/// A running resource, as an [`Extension`]'s natives see it.
#[derive(Clone)]
pub struct ResHandle {
    sh: std::rc::Weak<Shared>,
    name: String,
}

impl ResHandle {
    /// The resource's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Which run of the resource this is; see [`Engine::resource_run`]. 0: it has stopped.
    pub fn run(&self) -> u64 {
        self.sh.upgrade().and_then(|sh| Some(sh.get(&self.name)?.incarnation)).unwrap_or(0)
    }

    /// Fails with a script error once the resource or the engine is gone (a native kept past a stop).
    pub fn check(&self) -> mlua::Result<()> {
        let sh = self.sh.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
        sh.get(&self.name).map(|_| ()).ok_or_else(|| lua_err("this resource has stopped"))
    }

    /// SixM: a reference to this resource's function `f`, for the host to call with [`Engine::call_ref`].
    pub fn reference(&self, f: &Function) -> Result<FuncRef, String> {
        let sh = self.sh.upgrade().ok_or("the script runtime has shut down")?;
        let res = sh.get(&self.name).ok_or("this resource has stopped")?;
        match sh.reference_to(&res, f) {
            ScriptValue::Func(f) => Ok(f),
            _ => Err("this function can't be called from outside".into()),
        }
    }

    /// Adds a line to the host's log, as this resource.
    pub fn log(&self, error: bool, text: impl Into<String>) {
        if let Some(sh) = self.sh.upgrade() {
            sh.say(&self.name, error, text);
        }
    }

    /// The engine's clock, in milliseconds (what `GetGameTimer` returns).
    pub fn now(&self) -> u64 {
        self.sh.upgrade().map_or(0, |sh| sh.now())
    }

    /// SixM v0.4: copies and packs a network event's arguments (`TriggerClientEvent`, `TriggerServerEvent`).
    /// The error names what is wrong: the event name, an argument that can't cross, or a payload over
    /// [`revived_proto::netevent::MAX_EVENT_PAYLOAD`]. The host gives the [`NetOut`] back to
    /// [`Engine::net_sent`] once the event is on its way.
    pub fn pack_event(&self, event: &str, args: &MultiValue) -> Result<(Vec<u8>, NetOut), String> {
        use revived_proto::netevent::{SendError, MAX_EVENT_PAYLOAD};
        let (payload, out) = self.pack_args(event, args, usize::MAX)?;
        if payload.len() > MAX_EVENT_PAYLOAD {
            return Err(SendError::TooLarge(payload.len()).to_string());
        }
        Ok((payload, out))
    }

    /// SixM v0.4 (protocol 21): [`Self::pack_event`] for latent events, which carry up to
    /// [`revived_proto::netevent::MAX_LATENT_PAYLOAD`] bytes.
    pub fn pack_latent_event(&self, event: &str, args: &MultiValue) -> Result<(Vec<u8>, NetOut), String> {
        use revived_proto::netevent::{SendError, MAX_LATENT_PAYLOAD};
        let (payload, out) = self.pack_args(event, args, MAX_LATENT_PAYLOAD)?;
        if payload.len() > MAX_LATENT_PAYLOAD {
            return Err(SendError::LatentSize(payload.len()).to_string());
        }
        Ok((payload, out))
    }

    fn pack_args(&self, event: &str, args: &MultiValue, limit: usize) -> Result<(Vec<u8>, NetOut), String> {
        use revived_proto::netevent::{valid_event_name, MAX_EVENT_NAME};
        if !valid_event_name(event) {
            return Err(format!("event names are 1 to {MAX_EVENT_NAME} bytes without control characters"));
        }
        if event.starts_with(INTERNAL_EVENT_PREFIX) {
            return Err(format!("names starting {INTERNAL_EVENT_PREFIX} belong to SixM"));
        }
        let sh = self.sh.upgrade().ok_or("the script runtime has shut down")?;
        let res = sh.get(&self.name).ok_or("this resource has stopped")?;
        sh.pack_args(&res, args, limit)
    }
}

/// Operations on a server-issued connection scope. Not addressable by a script-supplied ID.
pub enum ConnectingAction {
    Defer,
    Update(String),
    Done(Option<String>),
    /// An Adaptive Card, as JSON or as a table of it, and the function the player's answers go to.
    PresentCard { card: ScriptValue, cb: Option<FuncRef> },
    KickReason(String),
    Handover(Vec<(ScriptValue, ScriptValue)>),
    CallbackFailed,
}

/// The bound, server-validated effect of a connection callback operation.
pub type ConnectingEffect = Rc<dyn Fn(ConnectingAction) -> Result<(), String>>;

/// A callback's current server connection and exact resource. Only the engine can create one.
#[derive(Clone)]
pub struct ConnectingScope {
    action: ConnectingEffect,
    revoked: Rc<Cell<bool>>,
}

impl ConnectingScope {
    pub fn apply(&self, action: ConnectingAction) -> Result<(), String> {
        if self.revoked.get() { return Ok(()); }
        (self.action)(action)
    }

    pub fn revoke(&self) {
        self.revoked.set(true);
    }
}

/// What one side adds to the shared engine: the server's `TriggerClientEvent` and players, the client's
/// `TriggerServerEvent` and game natives.
pub trait Extension {
    /// Adds this side's native functions to `n`, the table the preludes get. Called once per resource
    /// start, for that resource's Lua state. Natives that keep state capture it themselves.
    fn natives(&self, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()>;

    /// Lua run after the shared prelude, with `(N, H)`: `N` the natives table, `H` the shared prelude's
    /// helpers (`H.bag(name)` makes a state bag proxy).
    fn prelude(&self) -> &'static str;

    /// Whether scripts on this side may write `bag` now. The error is the script's error message.
    fn check_state_write(&self, bag: Bag) -> Result<(), String>;

    /// Whether scripts may read this entity's state mirror now: JavaScript on a server, any script on a client.
    fn can_read_entity_state(&self, _handle: u32) -> bool { false }

    /// Whether this exact author still holds an accepted entity it created.
    fn can_write_owned_entity_state(&self, _author: &str, _handle: u32) -> bool { false }

    /// SixM v0.4 (protocol 33): sends one of the runtime's own events to `peer` (a player; 0 on a client: the server),
    /// in order with what scripts send, then calls [`Engine::net_sent`]. `resource` is for the log.
    fn send_net(&self, _peer: u8, _resource: &str, _name: &str, _payload: Vec<u8>, _out: NetOut) {}

    /// `resource` called `ExecuteCommand(line)`, which the console runs once the script yields.
    fn command_asked(&self, _resource: &str, _line: &str) {}

    /// Binds host operations to the current incarnation of an already pending connection.
    fn bind_connecting(&self, _temp: u32, _owner: &str) -> Option<ConnectingEffect> { None }
}

/// A runtime for script files that aren't Lua (SixM's JavaScript runtime, `sixm-js`). The engine keeps one
/// registry for both: events, exports, commands and state bag handlers registered through [`Host`] are
/// called through this trait, with copied values, so Lua and the other language reach each other.
///
/// Every call names the resource; the runtime keeps one isolated context per resource. Before running a
/// resource's code, the runtime must call [`Host::enter`] (nesting limit, `GetInvokingResource`).
pub trait Foreign {
    /// Whether this runtime runs `file` (by its extension).
    fn handles(&self, file: &str) -> bool;
    /// Makes `res`'s context. Called once per start, before its first file runs.
    fn create(&self, host: Host, res: &str) -> Result<(), String>;
    /// Runs one script file of `res`, logging its errors.
    fn run_file(&self, res: &str, file: &str, text: &[u8]);
    /// Calls handler `func` of `res` (an event, command or state bag handler), logging its errors.
    fn call(&self, res: &str, func: u64, args: Vec<ScriptValue>, source: Source, what: &str);
    /// Calls a typed server connection callback; reports synchronous failure to the host.
    fn call_connecting(&self, _res: &str, _func: u64, _temp: u32, _name: &str, _scope: ConnectingScope) -> Result<(), String> {
        Err("this runtime has no server connection callbacks".into())
    }
    /// Calls export `func` of `res` and returns its results.
    fn call_export(&self, res: &str, func: u64, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String>;
    /// SixM: calls function `func` of `res`, which others hold a reference to ([`Host::new_ref`]). One that
    /// doesn't finish at once carries on by itself and returns nothing.
    fn call_ref(&self, res: &str, func: u64, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String> {
        self.call_export(res, func, args)
    }
    /// SixM v0.4 (protocol 33): the other side calls function `func` of `res`. `reply` takes what it returns, whenever
    /// that is ready.
    fn call_net(&self, res: &str, func: u64, args: Vec<ScriptValue>, _source: Source, reply: Reply) {
        reply.answer(self.call_ref(res, func, args));
    }
    /// Calls function `func` of `res` for another resource that can wait for the answer: an `export`, or one it holds
    /// a reference to. A runtime whose functions may finish later overrides this and answers then.
    fn call_waiting(&self, res: &str, func: u64, args: Vec<ScriptValue>, export: bool, reply: Reply) {
        reply.answer(if export { self.call_export(res, func, args) } else { self.call_ref(res, func, args) });
    }
    /// SixM: nobody holds a reference to function `func` of `res` any more.
    fn forget_ref(&self, _res: &str, _func: u64) {}
    /// SixM v0.4: offers `res`'s global function `name` as an export (a manifest's `export` line), looked up on every
    /// call. False if there is no such function.
    fn offer_global(&self, _res: &str, _name: &str) -> bool {
        false
    }
    /// Runs the timers due at `now` (the engine's clock, in milliseconds).
    fn tick(&self, now: u64);
    /// Drops `res`'s context and everything in it.
    fn stop(&self, res: &str);
    /// `(memory in bytes, timers waiting, overruns)` of `res`.
    fn stats(&self, res: &str) -> Option<(usize, usize, u64)>;
    /// SixM: with `start`, begins freeing what `res`'s code no longer uses. Without, whether that is finished;
    /// [`Foreign::stats`] then tells what is still held. Default: nothing to do.
    fn collect(&self, _res: &str, _start: bool) -> bool {
        true
    }
    /// SixM: the operator changed `res`'s memory limit while it runs. Default: it applies on the next start.
    fn set_memory_limit(&self, _res: &str, _bytes: usize) {}
    /// The language, for messages ("JavaScript", "C#").
    fn language(&self) -> &'static str {
        "JavaScript"
    }
    /// What [`Foreign::create`] makes, for messages.
    fn context_name(&self) -> &'static str {
        "JavaScript context"
    }
}

/// What a [`Foreign`] runtime reaches in the engine: the shared registry, state bags and the resource's
/// Lua-side natives. Holds the engine weakly; every call fails once it is gone.
#[derive(Clone)]
pub struct Host {
    sh: std::rc::Weak<Shared>,
    /// The [`Foreign`] runtime this handle was given to: functions it registers are called through it.
    slot: usize,
}

/// Private host capability captured while constructing one foreign resource.
pub struct OwnedEntityStateWriter {
    sh: std::rc::Weak<Shared>,
    res: std::rc::Weak<Res>,
}

impl OwnedEntityStateWriter {
    /// Enqueue in the ordinary FIFO, without projecting an unaccepted value into the script mirror.
    pub fn queue(&self, handle: u32, key: String, value: Option<ScriptValue>, replicated: bool) -> bool {
        let (Some(sh), Some(r)) = (self.sh.upgrade(), self.res.upgrade()) else { return false };
        if sh.side != Side::Server || r.phase.get() != Phase::Started || !sh.is_live(&r)
            || !sh.stack.borrow().last().is_some_and(|caller| *caller == r.name)
            || !sh.ext.can_write_owned_entity_state(&r.name, handle)
            || !revived_proto::valid_key(&key)
            || r.owned_entity_pending.get() >= OWNED_ENTITY_PENDING_PER_RESOURCE
            || sh.owned_entity_pending.get() >= OWNED_ENTITY_PENDING_TOTAL
        {
            return false;
        }
        if !match &value {
            None | Some(ScriptValue::Bool(_) | ScriptValue::Int(_)) => true,
            Some(ScriptValue::Num(n)) => n.is_finite(),
            Some(ScriptValue::Str(bytes)) => bytes.len() <= revived_proto::MAX_STATE_VALUE && std::str::from_utf8(bytes).is_ok(),
            _ => false,
        } {
            return false;
        }
        sh.state_writes.borrow_mut().push(QueuedStateWrite {
            write: StateWrite { resource: r.name.clone(), bag: Bag::Entity(handle), key, value, replicated },
            entity_author: Some(r.incarnation),
        });
        r.owned_entity_pending.set(r.owned_entity_pending.get() + 1);
        sh.owned_entity_pending.set(sh.owned_entity_pending.get() + 1);
        true
    }
}

/// Leaves a resource when dropped (see [`Host::enter`]).
pub struct HostEntered {
    sh: Rc<Shared>,
    res: Rc<Res>,
    set_deadline: bool,
    measured_at: Option<Instant>,
}

impl Drop for HostEntered {
    fn drop(&mut self) {
        self.sh.stack.borrow_mut().pop();
        self.sh.stopwatch.leave();
        self.sh.profiler.leave();
        if self.set_deadline {
            self.res.deadline.set(None);
            if let Some(at) = self.measured_at {
                self.sh.record_elapsed(&self.res, at);
            }
        }
    }
}

impl Host {
    fn sh(&self) -> Result<Rc<Shared>, String> {
        self.sh.upgrade().ok_or_else(|| "the script runtime has shut down".to_string())
    }

    /// Post-callback jobs must not participate in a synchronous connection verdict. Other
    /// frames (including a nested ordinary event's own frame) retain their usual behavior.
    pub fn run_post_callback_jobs(&self, run: impl FnOnce()) {
        if let Some(sh) = self.sh.upgrade() {
            sh.cancel.after_callback(run);
        } else {
            run();
        }
    }

    fn res(&self, name: &str) -> Result<(Rc<Shared>, Rc<Res>), String> {
        let sh = self.sh()?;
        let res = sh.get(name).ok_or_else(|| "this resource has stopped".to_string())?;
        Ok((sh, res))
    }

    /// Marks `res` as running for the length of the guard: calls between resources nest at most
    /// [`MAX_NESTING`] deep, and `GetInvokingResource` sees it. Lua code it reaches (natives written
    /// in Lua) gets `budget` if nothing of the resource runs yet.
    pub fn enter(&self, res: &str, budget: Duration) -> Result<HostEntered, String> {
        let (sh, r) = self.res(res)?;
        if sh.stack.borrow().len() >= MAX_NESTING {
            return Err(format!("calls between resources nest more than {MAX_NESTING} deep"));
        }
        let set_deadline = r.deadline.get().is_none();
        let now = Instant::now();
        let measured_at = if set_deadline {
            r.deadline.set(Some(now + budget));
            r.tripped.set(0);
            sh.measured_at(&r, now)
        } else {
            None
        };
        sh.stack.borrow_mut().push(r.name.clone());
        sh.stopwatch.enter(&r.meter, now);
        // What the engine calls has a label; what a runtime does by itself is its timers.
        sh.profiler.enter(&r.name, "timers");
        Ok(HostEntered { sh, res: r, set_deadline, measured_at })
    }

    /// The engine's side.
    pub fn side(&self) -> Option<Side> {
        self.sh.upgrade().map(|sh| sh.side)
    }

    /// The engine's limits (each runtime of a resource gets them on its own).
    pub fn limits(&self) -> Option<Limits> {
        self.sh.upgrade().map(|sh| sh.limits)
    }

    /// SixM: the most bytes each runtime of `res` may hold.
    pub fn memory_limit(&self, res: &str) -> Option<usize> {
        self.res(res).ok().map(|(_, r)| r.memory.get())
    }

    /// SixM: `res` used up [`Limits::tick`] in this tick: its other due timers should wait for the next.
    pub fn tick_spent(&self, res: &str) -> bool {
        self.res(res).is_ok_and(|(sh, r)| r.meter.this_tick() >= sh.limits.tick)
    }

    /// SixM: code of `res` ran out of memory.
    pub fn memory_refused(&self, res: &str) {
        if let Ok((_, r)) = self.res(res) {
            r.meter.memory_refused();
        }
    }

    /// The engine's clock in milliseconds.
    pub fn now(&self) -> u64 {
        self.sh.upgrade().map_or(0, |sh| sh.now())
    }

    /// Adds a line to the host's log as `res`.
    pub fn log(&self, res: &str, error: bool, text: impl Into<String>) {
        if let Some(sh) = self.sh.upgrade() {
            sh.say(res, error, text);
        }
    }

    fn own(&self, res: &str) -> Result<(Rc<Shared>, Rc<Res>, u64), String> {
        let (sh, r) = self.res(res)?;
        let id = sh.next_id();
        r.foreign_ids.borrow_mut().insert(id, self.slot);
        Ok((sh, r, id))
    }

    /// Registers a handler of `event` for `res`; the engine calls it through [`Foreign::call`].
    pub fn add_handler(&self, res: &str, event: &str) -> Result<u64, String> {
        let (sh, r, id) = self.own(res)?;
        sh.reg.borrow_mut().handlers.entry(event.to_string()).or_default().push((r.name.clone(), id));
        Ok(id)
    }

    /// Registers a server-only connection callback outside ordinary event routing.
    pub fn add_connecting_handler(&self, res: &str) -> Result<u64, String> {
        if self.sh()?.side != Side::Server {
            return Err("playerConnecting is server-only".into());
        }
        let (sh, r, id) = self.own(res)?;
        sh.reg.borrow_mut().connecting.push((r.name.clone(), id));
        Ok(id)
    }

    /// Removes a handler, export, command or state bag handler `res` registered.
    pub fn remove(&self, res: &str, id: u64) {
        let Ok((sh, r)) = self.res(res) else { return };
        if r.foreign_ids.borrow().get(&id) != Some(&self.slot) {
            return;
        }
        let mut reg = sh.reg.borrow_mut();
        for list in reg.handlers.values_mut() {
            list.retain(|(n, i)| !(*n == r.name && *i == id));
        }
        reg.handlers.retain(|_, l| !l.is_empty());
        reg.connecting.retain(|(n, i)| !(*n == r.name && *i == id));
        reg.state_handlers.retain(|(i, n, ..)| !(*i == id && *n == r.name));
        reg.convar_handlers.retain(|(i, n, _)| !(*i == id && *n == r.name));
        reg.exports.retain(|(n, _), i| !(*n == r.name && *i == id));
        reg.commands.retain(|_, (n, i, _)| !(*n == r.name && *i == id));
        r.forget(id);
    }

    /// `RegisterNetEvent`: lets the other side trigger `event` in `res`.
    pub fn register_net(&self, res: &str, event: &str) -> Result<(), String> {
        let (sh, r) = self.res(res)?;
        sh.reg.borrow_mut().net_events.insert((r.name.clone(), event.to_string()));
        Ok(())
    }

    /// `TriggerEvent` from `res`'s code: runs every handler in every runtime (`source` is an empty string).
    pub fn trigger(&self, event: &str, args: Vec<ScriptValue>) -> Result<(), String> {
        self.sh()?.trigger(event, Args::Copied(args), From::Server, false).map(|_| ())
    }

    /// Offers export `name` of `res`; the engine calls it through [`Foreign::call_export`].
    pub fn export(&self, res: &str, name: &str) -> Result<u64, String> {
        let (sh, r, id) = self.own(res)?;
        if let Some(old) = sh.reg.borrow_mut().exports.insert((r.name.clone(), name.to_string()), id) {
            r.forget(old);
        }
        Ok(id)
    }

    /// Calls export `name` of resource `target`, in whichever runtime offers it. One that waits is an error.
    pub fn call_export(&self, target: &str, name: &str, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String> {
        self.sh()?.call_export_copied(target, name, args, Wait::Refuse).map(Called::now)
    }

    /// [`Self::call_export`] for a caller that can wait for the answer.
    pub fn start_export(&self, target: &str, name: &str, args: Vec<ScriptValue>) -> Result<Called, String> {
        self.sh()?.call_export_copied(target, name, args, Wait::Answer)
    }

    /// SixM: a reference to a function of `res`, for another resource to call; the engine calls it through
    /// [`Foreign::call_ref`] by [`FuncRef::id`] until [`Foreign::forget_ref`].
    pub fn new_ref(&self, res: &str) -> Result<FuncRef, String> {
        let (sh, r, id) = self.own(res)?;
        Ok(sh.give_ref(&r, id, None))
    }

    /// SixM: the id of `res`'s own function behind `f`, if it is one of this runtime's.
    pub fn own_ref(&self, res: &str, f: &FuncRef) -> Option<u64> {
        let (_, r) = self.res(res).ok()?;
        let mine = f.owner() == r.name && f.incarnation() == r.incarnation
            && r.refs.borrow().holds(f.id()) && r.foreign_ids.borrow().get(&f.id()) == Some(&self.slot);
        mine.then(|| f.id())
    }

    /// SixM: the reference with this owner and id, while somebody holds it.
    pub fn held_ref(&self, owner: &str, id: u64) -> Option<FuncRef> {
        if let Some(f) = self.sh().ok()?.remote_ref(id) {
            return Some(f);
        }
        let (_, r) = self.res(owner).ok()?;
        let f = r.refs.borrow().get(id);
        f
    }

    /// SixM v0.4 (protocol 33): calls a function of the other side for `res`. `settle`, one of `res`'s own
    /// ([`Self::new_ref`]), is called with `true` and the results, or `false` and why it failed.
    pub fn call_remote(&self, res: &str, f: &FuncRef, args: &[ScriptValue], settle: FuncRef) -> Result<(), String> {
        let (sh, r) = self.res(res)?;
        sh.call_remote(&r, f, args, settle)
    }

    /// SixM: calls a function reference. One that waits carries on by itself, and nothing comes back.
    pub fn call_ref(&self, f: &FuncRef, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String> {
        self.sh()?.call_ref_copied(f, args, Wait::Abandon).map(Called::now)
    }

    /// [`Self::call_ref`] for a caller that can wait for the answer.
    pub fn start_ref(&self, f: &FuncRef, args: Vec<ScriptValue>) -> Result<Called, String> {
        self.sh()?.call_ref_copied(f, args, Wait::Answer)
    }

    /// `RegisterCommand` for `res`; the engine calls it through [`Foreign::call`] with
    /// `(source, args, raw)`.
    pub fn register_command(&self, res: &str, name: &str, restricted: bool) -> Result<u64, String> {
        let (sh, r) = self.res(res)?;
        let key = name.to_ascii_lowercase();
        if key.is_empty() || key.chars().any(char::is_whitespace) {
            return Err(format!("RegisterCommand: {name:?} is not a command name"));
        }
        if let Some((owner, ..)) = sh.reg.borrow().commands.get(&key) {
            if *owner != r.name {
                return Err(format!("RegisterCommand: /{key} is already registered by resource {owner}"));
            }
        }
        let (sh, r, id) = self.own(res)?;
        if let Some((_, old, _)) = sh.reg.borrow_mut().commands.insert(key, (r.name.clone(), id, restricted)) {
            r.forget(old);
        }
        Ok(id)
    }

    /// What scripts on this side read for a state bag key.
    pub fn state_get(&self, bag: &str, key: &str) -> Option<ScriptValue> {
        let sh = self.sh.upgrade()?;
        let bag = Bag::parse(bag)?;
        if let Bag::Entity(handle) = bag {
            if !sh.ext.can_read_entity_state(handle) {
                return None;
            }
        }
        let v = sh.state.borrow().get(&(bag, key.to_string())).cloned();
        v
    }

    /// Bind the private server-only writer to the resource that is being initialized.
    pub fn owned_entity_state_writer(&self, res: &str) -> Option<OwnedEntityStateWriter> {
        let (sh, r) = self.res(res).ok()?;
        (sh.side == Side::Server && r.phase.get() == Phase::Starting)
            .then(|| OwnedEntityStateWriter { sh: Rc::downgrade(&sh), res: Rc::downgrade(&r) })
    }

    /// A state bag write by `res` (`None` removes the key).
    pub fn state_set(&self, res: &str, bag: &str, key: &str, value: Option<ScriptValue>, replicated: bool) -> Result<(), String> {
        let (sh, _) = self.res(res)?;
        sh.state_set_copied(res, bag, key.to_string(), value, replicated)
    }

    /// `AddStateBagChangeHandler` for `res`; the engine calls it through [`Foreign::call`] with
    /// `(bag, key, value, 0, replicated)`.
    pub fn add_state_handler(&self, res: &str, key: Option<String>, bag: Option<String>) -> Result<u64, String> {
        let (sh, r, id) = self.own(res)?;
        let nonempty = |s: Option<String>| s.filter(|s| !s.is_empty());
        sh.reg.borrow_mut().state_handlers.push((id, r.name.clone(), nonempty(key), nonempty(bag)));
        Ok(id)
    }

    /// `AddConvarChangeListener` for `res`; the engine calls it through [`Foreign::call`] with `(name, nil)`.
    pub fn add_convar_handler(&self, res: &str, filter: Option<String>) -> Result<u64, String> {
        let filter = convar::Filter::new(filter)?;
        let (sh, r, id) = self.own(res)?;
        sh.reg.borrow_mut().convar_handlers.push((id, r.name.clone(), filter));
        Ok(id)
    }

    /// The functions `res`'s Lua state offers as natives: global functions whose names start with a
    /// capital letter, and `Table.Function` for global plain tables with such names (`SixM.ChatLine`).
    /// The other runtime calls them with [`Host::call_native`], so both languages share one native layer.
    pub fn natives(&self, res: &str) -> Vec<String> {
        let Ok((_, r)) = self.res(res) else { return Vec::new() };
        let mut out = Vec::new();
        let capital = |k: &str| k.chars().next().is_some_and(|c| c.is_ascii_uppercase());
        for pair in r.lua.globals().pairs::<Value, Value>() {
            let Ok((Value::String(k), v)) = pair else { continue };
            let Ok(k) = k.to_str().map(|k| k.to_string()) else { continue };
            if LUA_ONLY.contains(&k.as_str()) || !capital(&k) {
                continue;
            }
            match v {
                Value::Function(_) => out.push(k),
                Value::Table(t) if t.metatable().is_none() => {
                    for pair in t.pairs::<Value, Value>() {
                        let Ok((Value::String(f), Value::Function(_))) = pair else { continue };
                        if let Ok(f) = f.to_str() {
                            if capital(&f) {
                                out.push(format!("{k}.{}", &*f));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        out.sort();
        out
    }

    /// Calls native `path` (from [`Host::natives`]) in `res`'s Lua state with copied values.
    pub fn call_native(&self, res: &str, path: &str, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String> {
        let (sh, r) = self.res(res)?;
        let lua = &r.lua;
        let g = lua.globals();
        if LUA_ONLY.contains(&path) { return Err(format!("{path} is available only to Lua")) }
        let f: Function = match path.split_once('.') {
            None => g.raw_get(path),
            Some((t, f)) => g.raw_get::<Table>(t).and_then(|t| t.raw_get(f)),
        }
        .map_err(|_| format!("{path} is not a native"))?;
        let vals = args.iter().map(|v| sh.to_lua_with_refs(&r, v)).collect::<mlua::Result<Vec<_>>>().map_err(|e| describe(&e))?;
        let out: MultiValue = f.call(MultiValue::from_iter(vals)).map_err(|e| describe(&e))?;
        out.iter().map(ScriptValue::from_lua).collect()
    }
}

/// Why [`Engine::net_args`] gives no arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetArgsError {
    /// The payload makes no sense.
    Malformed(String),
    /// Scripts would hold more of the sender's functions than they may.
    TooMany(String),
}

impl fmt::Display for NetArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (NetArgsError::Malformed(why) | NetArgsError::TooMany(why)) = self;
        f.write_str(why)
    }
}

/// An extension that adds nothing (tests and tools).
pub struct NoExtension;

impl Extension for NoExtension {
    fn natives(&self, _: &ResHandle, _: &Lua, _: &Table) -> mlua::Result<()> {
        Ok(())
    }
    fn prelude(&self) -> &'static str {
        ""
    }
    fn check_state_write(&self, _: Bag) -> Result<(), String> {
        Ok(())
    }
}

/// A script error with this message (for [`Extension`] natives).
pub fn script_error(msg: impl Into<String>) -> mlua::Error {
    lua_err(msg)
}

/// The first line of an mlua error, with its wrapping removed, plus Lua's traceback if any.
pub fn describe_error(e: &mlua::Error) -> String {
    describe(e)
}

fn me_name(ctx: &impl Fn() -> mlua::Result<(Rc<Shared>, Rc<Res>)>) -> mlua::Result<String> {
    Ok(ctx()?.1.name.clone())
}

/// Builds a resource's sandboxed Lua state, without the SixM API.
fn build_state(
    deadline: Rc<Cell<Option<Instant>>>,
    tripped: Rc<Cell<u32>>,
    overruns: Rc<Cell<u64>>,
    memory: Rc<Cell<usize>>,
) -> mlua::Result<Lua> {
    let lua = Lua::new_with(
        StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH | StdLib::OS,
        LuaOptions::new(),
    )?;
    lua.set_memory_limit(memory.get())?;
    // The time budget: every HOOK_EVERY instructions, in every coroutine of this state.
    // The first check past the deadline raises an error, so the code can see why. After that,
    // checks alternate between raising it and suspending the thread: pcall can catch an error
    // but not a suspension, and the runtime ends a suspended thread that is over budget.
    // Code that cannot be suspended (inside a C function such as table.sort) still gets errors.
    let deadline_for_patterns = deadline.clone();
    lua.set_app_data(json::MemoryLimit(memory.clone()));
    lua.set_global_hook(HookTriggers::new().every_nth_instruction(HOOK_EVERY), move |_, _| {
        match deadline.get() {
            Some(d) if Instant::now() > d => {
                let n = tripped.get().saturating_add(1);
                tripped.set(n);
                if n == 1 {
                    overruns.set(overruns.get() + 1);
                }
                if n % 2 == 1 {
                    Err(lua_err(BUDGET_ERROR))
                } else {
                    Ok(VmState::Yield)
                }
            }
            _ => Ok(VmState::Continue),
        }
    })?;
    let g = lua.globals();
    for unsafe_fn in ["dofile", "loadfile", "require", "package", "io", "collectgarbage"] {
        g.raw_set(unsafe_fn, Value::Nil)?;
    }
    debuglib::install(&lua)?;
    let os: Table = g.get("os")?;
    let safe_os = lua.create_table()?;
    for f in ["time", "clock", "date", "difftime"] {
        safe_os.raw_set(f, os.get::<Value>(f)?)?;
    }
    g.raw_set("os", safe_os)?;
    let string: Table = g.get("string")?;
    string.raw_set("dump", Value::Nil)?;
    // A finalizer runs inside the garbage collector, where Lua turns the hook off: an endless one would hang
    // the server. Lua looks for `__gc` only when a metatable is set, so it is out of sight for that moment.
    lua.load(NO_FINALIZERS).set_name("=sixm-sandbox").set_mode(ChunkMode::Text).exec()?;
    lua.load(sixm_resources::lua::SAFE_LIBRARY).set_name("=sixm-sandbox").set_mode(ChunkMode::Text).exec()?;
    // Lua's pattern functions run in C, out of the hook's reach; these check the deadline.
    sixm_resources::lua::pattern::install(&lua, &string, deadline_for_patterns, memory)?;
    Ok(lua)
}

/// Global functions the other languages don't get: they take or give what only a Lua state has (threads, packed bytes).
pub const LUA_ONLY: [&str; 7] = [
    "Entity", "CreateThreadNow", "TriggerEventInternal", "TriggerClientEventInternal", "TriggerLatentClientEventInternal",
    "TriggerServerEventInternal", "TriggerLatentServerEventInternal",
];

/// A Lua engine for one side. The server's and the client's runtimes wrap one each.
pub struct Engine {
    sh: Rc<Shared>,
}

impl Engine {
    /// Reports whether this exact resource/name key is present in the live registry.
    /// Does not invoke the export or validate its behavior.
    pub fn has_registered_export(&self, resource: &str, name: &str) -> bool {
        self.sh.reg.borrow().exports.contains_key(&(resource.to_owned(), name.to_owned()))
    }

    /// Live commands registered by this exact resource, sorted by command name.
    pub fn registered_resource_commands(&self, resource: &str) -> Vec<(String, bool)> {
        let reg = self.sh.reg.borrow();
        let mut commands: Vec<_> = reg.commands.iter()
            .filter(|(_, (owner, _, _))| owner == resource)
            .map(|(name, (_, _, restricted))| (name.clone(), *restricted))
            .collect();
        commands.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        commands
    }

    /// `root` is the resources folder the manager scans (resource paths are relative to it).
    pub fn new(root: &Path, limits: Limits, side: Side, ext: Rc<dyn Extension>) -> Self {
        Self {
            sh: Rc::new_cyclic(|this| Shared {
                this: this.clone(),
                released: Released::default(),
                net: RefCell::default(),
                root: root.to_path_buf(),
                limits,
                side,
                ext,
                clock: Cell::new(0),
                seq: Cell::new(0),
                resources: RefCell::default(),
                reg: RefCell::default(),
                stack: RefCell::default(),
                known: RefCell::default(),
                ran: RefCell::default(),
                stand_ins: RefCell::default(),
                cancel: Cancellation::default(),
                log: RefCell::default(),
                capture: RefCell::default(),
                stopwatch: Default::default(),
                budgets: RefCell::new(budget::Budgets {
                    // A client only measures: what runs there is the server operator's choice.
                    default: budget::Budget::new(limits.memory, if side == Side::Server { budget::Action::Stop } else { budget::Action::Off }),
                    named: BTreeMap::new(),
                }),
                profiler: Default::default(),
                limit_notices: RefCell::default(),
                limit_records: RefCell::default(),
                convars: RefCell::default(),
                state: RefCell::default(),
                state_writes: RefCell::default(),
                owned_entity_pending: Cell::new(0),
                resource_incarnation: Cell::new(0),
                commands_out: RefCell::default(),
                kvp_dir: RefCell::default(),
                disk: files::Files::default(),
                kvp: RefCell::default(),
                last_kvp_flush: Cell::new(0),
                kvp_closed_bytes: Cell::new(0),
                files: RefCell::default(),
                foreign: RefCell::default(),
            }),
        }
    }

    pub fn limits(&self) -> Limits {
        self.sh.limits
    }

    /// Runs files `rt` handles (JavaScript) with it, sharing this engine's registry, in place of every
    /// runtime added before. Without one, only Lua files run.
    pub fn set_foreign(&mut self, rt: Rc<dyn Foreign>) {
        *self.sh.foreign.borrow_mut() = vec![rt];
    }

    /// SixM v0.4: adds another runtime beside those already there (C# beside JavaScript). A file goes to
    /// the first runtime that [handles](Foreign::handles) it.
    pub fn add_foreign(&mut self, rt: Rc<dyn Foreign>) {
        self.sh.foreign.borrow_mut().push(rt);
    }

    /// A handle on this engine for the first [`Foreign`] runtime.
    pub fn host(&self) -> Host {
        self.host_for(0)
    }

    fn host_for(&self, slot: usize) -> Host {
        Host { sh: Rc::downgrade(&self.sh), slot }
    }

    pub fn side(&self) -> Side {
        self.sh.side
    }

    /// The resources that exist on this side, running or not, for `GetResourceState`.
    pub fn set_known_resources(&mut self, names: Vec<String>) {
        self.sh.ran.borrow_mut().clear();
        *self.sh.known.borrow_mut() = names.into_iter().collect();
    }

    /// The resource that stands in for each name no resource has (`provide`): exports and `GetResourceState` of
    /// that name are the stand-in's.
    pub fn set_stand_ins(&mut self, provided: BTreeMap<String, String>) {
        *self.sh.stand_ins.borrow_mut() = provided;
    }

    /// The scripts running `name` was started with. Server only; empty for a resource without any.
    pub fn running_sources(&self, name: &str) -> Option<Vec<Script>> {
        let res = self.sh.get(name)?;
        (self.sh.side == Side::Server).then(|| res.sources.clone())
    }

    /// Keeps resources' key-value stores (`SetResourceKvp` and friends) in `dir`, one file per
    /// resource. Without a folder, resource KVP natives raise an error. Stores already open
    /// are flushed and closed first.
    pub fn set_kvp_dir(&mut self, dir: Option<PathBuf>) {
        let names: Vec<String> = self.sh.kvp.borrow().keys().cloned().collect();
        for n in names {
            self.sh.close_kvp(&n);
        }
        *self.sh.kvp_dir.borrow_mut() = dir;
    }

    /// Writes every resource's buffered `_NO_SYNC` KVP changes to disk now. [`Engine::tick`]
    /// does this every [`KVP_FLUSH_MS`]; stopping a resource and dropping the engine do it too.
    pub fn flush_kvp(&mut self) {
        self.sh.flush_kvp();
    }

    /// The resources folder.
    pub fn root(&self) -> &Path {
        &self.sh.root
    }

    /// Runs every thread and timeout due at `now_ms` (milliseconds on the host's clock, which
    /// `GetGameTimer` returns). Threads that become due while this runs wait for the next call.
    pub fn tick(&mut self, now_ms: u64) {
        self.sh.clock.set(now_ms.max(self.sh.clock.get()));
        if let Some(done) = self.sh.profiler.frame() {
            self.sh.say(profiler::LOG_NAME, false, done);
        }
        self.sh.free_released();
        self.sh.net_tick();
        let now = self.sh.now();
        let all: Vec<Rc<Res>> = self.sh.resources.borrow().values().cloned().collect();
        for res in &all {
            self.judge(res, now);
        }
        for res in all {
            let mut due: Vec<Sleeper> = {
                let mut s = res.sleepers.borrow_mut();
                let (due, wait): (Vec<_>, Vec<_>) = s.drain(..).partition(|x| x.wake <= now);
                *s = wait;
                due
            };
            due.sort_by_key(|x| (x.wake, x.seq));
            let mut due = due.into_iter();
            let mut ran = false;
            while let Some(s) = due.next() {
                if !self.sh.is_live(&res) {
                    break;
                }
                if ran && res.meter.this_tick() >= self.sh.limits.tick {
                    // SixM: the rest wait for the next tick, still ahead of what is scheduled later. One always
                    // runs, because calls from other resources may have used up the tick.
                    let mut waiting = res.sleepers.borrow_mut();
                    waiting.push(s);
                    waiting.extend(due);
                    break;
                }
                ran = true;
                self.sh.resume(&res, s.thread, MultiValue::new(), None, self.sh.limits.call, "thread");
            }
        }
        let runtimes = self.sh.foreign.borrow().clone();
        for rt in runtimes {
            rt.tick(now);
        }
        if now.saturating_sub(self.sh.last_kvp_flush.get()) >= KVP_FLUSH_MS {
            self.sh.last_kvp_flush.set(now);
            self.sh.flush_kvp();
        }
    }

    /// SixM v0.4: the `profiler` console command, for the operator or the player at this side's own console: never let
    /// a script or the other side reach it. Files go into `dir`.
    pub fn profiler_command(&mut self, args: &[String], dir: &Path) -> Result<Vec<String>, String> {
        self.sh.profiler.command(args, dir, self.sh.side.name())
    }

    /// Whether the profiler records.
    pub fn is_profiling(&self) -> bool {
        self.sh.profiler.is_recording()
    }

    /// SixM: ends `res`'s tick on its meter and, once a second, compares its usage with its budget.
    fn judge(&self, res: &Rc<Res>, now: u64) {
        let Some(window) = res.meter.roll(now) else { return };
        let budget = self.sh.budgets.borrow().of(&res.name);
        let notices = res.meter.judge(&res.name, window, budget, || self.memory_of(res), |start| self.collect(res, start));
        self.sh.limit_notices.borrow_mut().extend(notices);
    }

    /// Frees what `res`'s scripts no longer use, on the resource's own time.
    /// Without `start`, returns whether every runtime has finished.
    fn collect(&self, res: &Rc<Res>, start: bool) -> bool {
        let Ok(_entered) = self.sh.named("memory collection", || self.sh.enter(res, self.sh.limits.call)) else { return true };
        if start {
            let _ = res.lua.gc_collect();
        }
        let mut done = true;
        for slot in res.foreign_slots.borrow().iter() {
            if let Some(rt) = self.sh.foreign(*slot) {
                done &= self.sh.named("memory collection", || rt.collect(&res.name, start));
            }
        }
        done
    }

    fn memory_of(&self, res: &Res) -> usize {
        let foreign = res.foreign_slots.borrow().iter().filter_map(|slot| self.sh.foreign(*slot)?.stats(&res.name)).map(|(m, ..)| m).sum::<usize>();
        res.lua.used_memory().saturating_add(foreign)
    }

    /// SixM: resources that stayed over their budget since the last call. The host logs each and stops
    /// the ones marked [`stop`](budget::LimitNotice::stop).
    pub fn take_limit_notices(&mut self) -> Vec<budget::LimitNotice> {
        std::mem::take(&mut self.sh.limit_notices.borrow_mut())
    }

    /// SixM: the budget of `resource`, running or not.
    pub fn budget(&self, resource: &str) -> budget::Budget {
        self.sh.budgets.borrow().of(resource)
    }

    /// SixM: the default budget, and the resources with settings of their own.
    pub fn budgets(&self) -> (budget::Budget, Vec<(String, budget::Budget)>) {
        let b = self.sh.budgets.borrow();
        (b.default, b.named.keys().map(|n| (n.clone(), b.of(n))).collect())
    }

    /// SixM: changes the default budget (`None`) or one resource's, now and for later starts. A running C#
    /// process keeps its memory limit until it restarts.
    pub fn change_budget(&mut self, resource: Option<&str>, change: budget::BudgetChange) {
        {
            let mut b = self.sh.budgets.borrow_mut();
            match resource {
                Some(name) => b.named.entry(name.to_string()).or_default().merge(change),
                None => b.default = change.over(b.default),
            }
        }
        self.apply_memory_limits();
    }

    /// SixM: gives `resource` the default budget again. Returns false if it had no settings of its own.
    pub fn reset_budget(&mut self, resource: &str) -> bool {
        let had = self.sh.budgets.borrow_mut().named.remove(resource).is_some();
        self.apply_memory_limits();
        had
    }

    fn apply_memory_limits(&self) {
        let all: Vec<Rc<Res>> = self.sh.resources.borrow().values().cloned().collect();
        for res in all {
            let bytes = self.budget(&res.name).memory;
            if res.memory.replace(bytes) == bytes {
                continue;
            }
            let _ = res.lua.set_memory_limit(bytes);
            for slot in res.foreign_slots.borrow().iter() {
                if let Some(rt) = self.sh.foreign(*slot) {
                    rt.set_memory_limit(&res.name, bytes);
                }
            }
        }
    }

    /// Script output and errors since the last call.
    pub fn take_log(&mut self) -> Vec<LogLine> {
        std::mem::take(&mut self.sh.log.borrow_mut())
    }

    /// Adds a line to the log as `resource` (for the side runtimes).
    pub fn log(&mut self, resource: &str, error: bool, text: impl Into<String>) {
        self.sh.say(resource, error, text);
    }

    /// Ordinary state bag writes for the client/legacy host. A scoped write must
    /// never be forwarded without its server-side authority metadata.
    pub fn take_state_writes(&mut self) -> Vec<StateWrite> {
        self.take_ordered_state_writes().into_iter()
            .filter(|w| !w.is_scoped_entity_write()).map(|w| w.write).collect()
    }

    /// Server host drain, preserving the order of ordinary and scoped writes.
    pub fn take_ordered_state_writes(&mut self) -> Vec<QueuedStateWrite> {
        let writes = std::mem::take(&mut *self.sh.state_writes.borrow_mut());
        if self.sh.owned_entity_pending.get() != 0 {
            for write in &writes {
                self.sh.retire_owned_write(write);
            }
        }
        writes
    }

    /// Revalidate after world operations, before asking the server to apply the write.
    pub fn admits_scoped_entity_write(&self, write: &QueuedStateWrite) -> bool {
        let (Some(author), Bag::Entity(handle)) = (write.entity_author, write.write.bag) else { return false };
        self.sh.side == Side::Server && self.sh.get(&write.write.resource).is_some_and(|r| {
            r.incarnation == author && r.phase.get() == Phase::Started
                && self.sh.ext.can_write_owned_entity_state(&r.name, handle)
        })
    }

    /// SixM v0.4: whether any running resource called `RegisterNetEvent` for `event`. FiveM drops a network
    /// event nobody registered.
    pub fn is_net_event(&self, event: &str) -> bool {
        self.sh.reg.borrow().net_events.iter().any(|(_, e)| e == event)
    }

    /// SixM v0.2: whether any running resource has a handler for `event` (`AddEventHandler`), so the host can
    /// skip building an event nobody listens to.
    pub fn has_handler(&self, event: &str) -> bool {
        self.sh.reg.borrow().handlers.get(event).is_some_and(|l| !l.is_empty())
    }

    /// Every event name some running resource registered with `RegisterNetEvent`.
    pub fn net_events(&self) -> BTreeSet<String> {
        self.sh.reg.borrow().net_events.iter().map(|(_, e)| e.clone()).collect()
    }

    /// Triggers an event on this side with copied arguments (`source` is an empty string). Returns true
    /// if a handler canceled it.
    pub fn trigger_event(&mut self, event: &str, args: Vec<ScriptValue>) -> bool {
        self.sh.trigger(event, Args::Copied(args), From::Server, false).unwrap_or(false)
    }

    /// SixM v0.4: runs only `resource`'s handlers of `event` (`source` is an empty string). The runtime's
    /// own [`INTERNAL_EVENT_PREFIX`] events go this way. Returns true if a handler canceled it.
    pub fn trigger_event_in(&mut self, resource: &str, event: &str, args: Vec<ScriptValue>) -> bool {
        self.sh.trigger_in(Some(resource), event, Args::Copied(args), From::Server, false).unwrap_or(false)
    }

    /// Triggers an event with `source` set to `source` (a player's server ID on the server).
    pub fn trigger_event_from(&mut self, source: u32, event: &str, args: Vec<ScriptValue>) -> bool {
        self.sh.trigger(event, Args::Copied(args), From::Player(source), false).unwrap_or(false)
    }

    /// SixM: calls a function the host was given. One that waits carries on by itself.
    pub fn call_ref(&mut self, f: &FuncRef, args: Vec<ScriptValue>) -> Result<(), String> {
        self.sh.call_ref_copied(f, args, Wait::Abandon).map(drop)
    }

    /// Dispatches an already-started server connection check, in registration order.
    /// This is not an event that ordinary script or network event routing can deliver.
    pub fn dispatch_player_connecting(&mut self, temp: u32, name: &str) -> bool {
        let sh = &self.sh;
        if sh.side != Side::Server {
            return false;
        }
        let callbacks = sh.reg.borrow().connecting.clone();
        let targets: Vec<_> = callbacks.into_iter().filter_map(|(owner, id)| {
            let res = sh.get(&owner)?;
            let f = sh.callee(&res, id)?;
            Some((res, id, f))
        }).collect();

        let cancellation = sh.cancel.push(CancellationState::Connecting(false));
        for (res, id, f) in targets {
            match f {
                Callee::Lua(f) => match res.lua.create_string(name) {
                    Ok(v) => sh.spawn(&res, f, MultiValue::from_iter([Value::String(v)]),
                        Some(From::Player(temp)), sh.limits.call, "event playerConnecting"),
                    Err(e) => sh.say(&res.name, true, format!("event playerConnecting: {}", describe(&e))),
                },
                Callee::Foreign(rt) => {
                    if !sh.is_live(&res) || !res.foreign_ids.borrow().contains_key(&id) { continue; }
                    let Some(bound) = sh.ext.bind_connecting(temp, &res.name) else { continue };
                    let owner = Rc::downgrade(&res);
                    let engine = Rc::downgrade(sh);
                    let action: ConnectingEffect = Rc::new(move |action| {
                        if let (Some(sh), Some(owner)) = (engine.upgrade(), owner.upgrade()) {
                            if sh.is_live(&owner) { return bound(action); }
                        }
                        Ok(())
                    });
                    let scope = ConnectingScope { action: action.clone(), revoked: Rc::new(Cell::new(false)) };
                    if let Err(e) = sh.named("event playerConnecting", || rt.call_connecting(&res.name, id, temp, name, scope.clone())) {
                        scope.revoke();
                        sh.say(&res.name, true, format!("event playerConnecting: {e}"));
                        let _ = action(ConnectingAction::CallbackFailed);
                    }
                }
            }
        }
        cancellation.canceled()
    }

    /// Triggers an event that came over the network from `source` (a player's server ID on the server,
    /// [`SERVER_SOURCE`] on a client): only handlers of resources that called `RegisterNetEvent` for it run.
    pub fn trigger_net_event(&mut self, source: u32, event: &str, args: Vec<ScriptValue>) -> bool {
        self.sh.trigger(event, Args::Copied(args), From::Player(source), true).unwrap_or(false)
    }

    /// SixM v0.4 (protocol 33): the arguments of an event from `peer` (a player; 0 on a client: the server), whose
    /// functions scripts here can call. Values dropped unused let go of theirs, so also read events nobody handles.
    pub fn net_args(&self, peer: u8, payload: &[u8]) -> Result<Vec<ScriptValue>, NetArgsError> {
        let args = revived_proto::netevent::unpack_event(payload).map_err(|e| NetArgsError::Malformed(e.to_string()))?;
        self.sh.args_in(peer, &args).map_err(NetArgsError::TooMany)
    }

    /// `peer` calls a function, answers a call or lets functions go. The error says why the event makes no sense, for
    /// the log and as evidence: an honest peer never sends such a one.
    pub fn net_function(&mut self, peer: u8, name: &str, payload: &[u8]) -> Result<(), String> {
        self.sh.net_function(peer, name, payload)
    }

    /// Who an event went to: only they can call the functions in it.
    pub fn net_sent(&mut self, out: NetOut, to: &[u8]) {
        self.sh.net_sent(out, to);
    }

    /// `peer` left, or its game or the connection started over: neither side has the other's functions any more.
    pub fn net_reset(&mut self, peer: u8) {
        self.sh.peer_reset(peer);
    }

    /// (functions of this side peers have, functions of peers held here, calls waiting for an answer).
    pub fn net_counts(&self) -> (usize, usize, usize) {
        self.sh.free_released();
        self.sh.net_counts()
    }

    /// A state bag change the host accepted. Updates what scripts read and runs matching
    /// `AddStateBagChangeHandler` handlers.
    pub fn state_changed(&mut self, bag: Bag, key: &str, value: Option<ScriptValue>, replicated: bool) {
        self.set_state_value(bag, key, value.clone());
        let bag_name = bag.to_string();
        let list: Vec<(String, u64)> = self
            .sh
            .reg
            .borrow()
            .state_handlers
            .iter()
            .filter(|(_, _, k, b)| k.as_deref().is_none_or(|k| k == key) && b.as_deref().is_none_or(|b| b == bag_name))
            .map(|(id, r, ..)| (r.clone(), *id))
            .collect();
        for (rname, id) in list {
            let Some(res) = self.sh.get(&rname) else { continue };
            let f = match self.sh.callee(&res, id) {
                Some(Callee::Lua(f)) => f,
                Some(Callee::Foreign(rt)) => {
                    let args = vec![
                        ScriptValue::str(&bag_name),
                        ScriptValue::str(key),
                        value.clone().unwrap_or(ScriptValue::Nil),
                        ScriptValue::Int(0),
                        ScriptValue::Bool(replicated),
                    ];
                    let what = "state bag change handler";
                    self.sh.named(what, || rt.call(&rname, id, args, Source::None, what));
                    continue;
                }
                None => continue,
            };
            let lua = &res.lua;
            let args = (|| -> mlua::Result<MultiValue> {
                Ok(MultiValue::from_iter([
                    Value::String(lua.create_string(&bag_name)?),
                    Value::String(lua.create_string(key)?),
                    value.as_ref().map_or(Ok(Value::Nil), |v| v.to_lua(lua))?,
                    Value::Integer(0),
                    Value::Boolean(replicated),
                ]))
            })();
            match args {
                Ok(a) => self.sh.spawn(&res, f, a, None, self.sh.limits.call, "state bag change handler"),
                Err(e) => self.sh.say(&rname, true, format!("state bag change handler: {}", describe(&e))),
            }
        }
    }

    /// Sets what scripts read for a state bag key without running handlers (for example after
    /// the host refused a script's write).
    pub fn set_state_value(&mut self, bag: Bag, key: &str, value: Option<ScriptValue>) {
        let mut s = self.sh.state.borrow_mut();
        match value {
            Some(v) => s.insert((bag, key.to_string()), v),
            None => s.remove(&(bag, key.to_string())),
        };
    }

    /// Retires a bag without running handlers, discarding writes queued before retirement.
    pub fn clear_bag(&mut self, bag: Bag) {
        self.sh.state.borrow_mut().retain(|(b, _), _| *b != bag);
        self.sh.state_writes.borrow_mut().retain(|write| {
            if write.write.bag != bag { return true }
            self.sh.retire_owned_write(write);
            false
        });
    }

    /// [`Engine::clear_bag`] for every entity's bag (a client's session ended).
    pub fn clear_entity_bags(&mut self) {
        let mut bags: Vec<Bag> = self.sh.state.borrow().keys().map(|(b, _)| *b).filter(|b| matches!(b, Bag::Entity(_))).collect();
        bags.extend(self.sh.state_writes.borrow().iter().map(|w| w.write.bag).filter(|b| matches!(b, Bag::Entity(_))));
        bags.into_iter().for_each(|b| self.clear_bag(b));
    }

    /// A number for this run of a resource: a restart gives it another. `None`: it doesn't run.
    pub fn resource_run(&self, name: &str) -> Option<u64> {
        self.sh.resources.borrow().get(name).map(|r| r.incarnation)
    }

    /// Running resources.
    pub fn resources(&self) -> Vec<String> {
        self.sh.resources.borrow().keys().cloned().collect()
    }

    /// Begin a private host diagnostic for one live server resource. No script binding.
    pub fn start_runtime_measurement(&mut self, name: &str) -> Result<(), &'static str> {
        let res = self.measurement_target(name)?;
        let mut capture = self.sh.capture.borrow_mut();
        if capture.is_some() {
            return Err("a runtime measurement is already active");
        }
        *capture = Some(Capture { target: Rc::downgrade(&res), numbers: RuntimeMeasurement::default() });
        Ok(())
    }

    /// Take the selected resource's current measurement and turn off collection.
    pub fn finish_runtime_measurement(&mut self, name: &str) -> Result<RuntimeMeasurement, &'static str> {
        let res = self.measurement_target(name)?;
        let mut capture = self.sh.capture.borrow_mut();
        if !capture.as_ref().is_some_and(|c| c.owns(&res)) {
            return Err("no runtime measurement is active for the selected resource");
        }
        Ok(capture.take().expect("matched active measurement").numbers)
    }

    fn measurement_target(&self, name: &str) -> Result<Rc<Res>, &'static str> {
        if self.sh.side == Side::Server {
            if let Some(res) = self.sh.get(name).filter(|r| r.phase.get() == Phase::Started) {
                return Ok(res);
            }
        }
        Err("the selected resource is not running")
    }

    /// Read VM counters without traversing the shared handler registry.
    pub fn runtime_usage(&self, name: &str) -> Option<RuntimeUsage> {
        let res = self.sh.get(name)?;
        (res.phase.get() == Phase::Started).then(|| self.usage_for(&res))
    }

    fn usage_for(&self, res: &Res) -> RuntimeUsage {
        let (mut memory, mut pending, mut overruns) = (0usize, 0usize, 0u64);
        for slot in res.foreign_slots.borrow().iter() {
            if let Some((m, p, o)) = self.sh.foreign(*slot).and_then(|rt| rt.stats(&res.name)) {
                memory = memory.saturating_add(m);
                pending = pending.saturating_add(p);
                overruns = overruns.saturating_add(o);
            }
        }
        RuntimeUsage {
            memory_bytes: res.lua.used_memory().saturating_add(memory),
            pending: res.sleepers.borrow().len().saturating_add(pending),
            budget_overruns: res.overruns.get().saturating_add(overruns),
            tick_us: us(res.meter.last().mean),
            tick_max_us: us(res.meter.last().max),
            total_us: us(res.meter.total()),
            budget: self.budget(&res.name),
            over: res.meter.is_over(),
        }
    }

    pub fn stats(&self, name: &str) -> Option<ResourceStats> {
        let res = self.sh.get(name)?;
        let reg = self.sh.reg.borrow();
        let mine = |r: &str| r == name;
        let usage = self.usage_for(&res);
        Some(ResourceStats {
            handlers: reg.handlers.values().flatten().chain(reg.connecting.iter()).filter(|(r, _)| mine(r)).count(),
            exports: reg.exports.keys().filter(|(r, _)| mine(r)).count(),
            commands: reg.commands.values().filter(|(r, ..)| mine(r)).count(),
            state_handlers: reg.state_handlers.iter().filter(|(_, r, ..)| mine(r)).count(),
            threads: usage.pending,
            memory: usage.memory_bytes,
            overruns: usage.budget_overruns,
        })
    }

    /// Starts `r` from script sources the host already has (`(file, text)`, shared scripts first, in
    /// manifest order). The client gets them from the server instead of a folder.
    pub fn start_sources(&mut self, name: &str, sources: Vec<(String, Vec<u8>)>) -> Result<(), String> {
        self.start_sources_with(name, sources, &[])
    }

    /// SixM v0.4: [`Self::start_sources`], offering the global functions its manifest names (`export 'name'`) to other
    /// resources.
    pub fn start_sources_with(&mut self, name: &str, sources: Vec<(String, Vec<u8>)>, exports: &[String]) -> Result<(), String> {
        self.start_with_metadata(name, sources.into_iter().map(|(f, b)| (f, b.into())).collect(), None, exports)
    }

    fn start_with_metadata(
        &mut self,
        name: &str,
        sources: Vec<Script>,
        metadata: Option<std::sync::Arc<[sixm_resources::MetadataEntry]>>,
        exports: &[String],
    ) -> Result<(), String> {
        if self.sh.get(name).is_some() {
            return Err(format!("{name} is already loaded"));
        }
        let foreign = self.sh.foreign.borrow().clone();
        let is_lua = |f: &str| f.to_ascii_lowercase().ends_with(".lua");
        let slot_of = |f: &str| foreign.iter().position(|rt| rt.handles(f));
        if let Some((f, _)) = sources.iter().find(|(f, _)| !is_lua(f) && slot_of(f).is_none()) {
            let runs = match self.sh.side {
                Side::Server => "Lua (.lua), JavaScript (.js) and C# (.net.dll) scripts only",
                Side::Client => "Lua (.lua) and JavaScript (.js) scripts only (C# runs on the server only)",
            };
            return Err(format!("{f}: the {} runs {runs}", self.sh.side.name()));
        }
        let mut used_slots: Vec<usize> = Vec::new();
        for (f, _) in &sources {
            if let Some(slot) = (!is_lua(f)).then(|| slot_of(f)).flatten() {
                if !used_slots.contains(&slot) {
                    used_slots.push(slot);
                }
            }
        }
        let deadline = Rc::new(Cell::new(None));
        let tripped = Rc::new(Cell::new(0));
        let overruns = Rc::new(Cell::new(0));
        let memory = Rc::new(Cell::new(self.budget(name).memory));
        let lua = build_state(deadline.clone(), tripped.clone(), overruns.clone(), memory.clone()).map_err(|e| describe(&e))?;
        let incarnation = self.sh.resource_incarnation.get().checked_add(1)
            .ok_or("resource incarnations are exhausted")?;
        self.sh.resource_incarnation.set(incarnation);
        let res = Rc::new(Res {
            name: name.to_string(),
            incarnation,
            owned_entity_pending: Cell::new(0),
            funcs: RefCell::default(),
            sleepers: RefCell::default(),
            deadline,
            tripped,
            overruns,
            meter: Rc::new(budget::Meter::new(self.sh.limit_records.borrow_mut().entry(name.to_string()).or_default().clone())),
            memory,
            phase: Cell::new(Phase::Starting),
            sources: if self.sh.side == Side::Server { sources.clone() } else { Vec::new() },
            metadata,
            finds: RefCell::default(),
            foreign_ids: RefCell::default(),
            replies: RefCell::default(),
            foreign_slots: RefCell::default(),
            refs: RefCell::default(),
            lua,
        });
        self.sh.ran.borrow_mut().insert(name.to_string());
        self.sh.resources.borrow_mut().insert(name.to_string(), res.clone());
        let setup = (|| -> mlua::Result<()> {
            let n = natives(&self.sh, &res.lua, name)?;
            let helpers: Table = res.lua.load(PRELUDE).set_name("=sixm-prelude").set_mode(ChunkMode::Text).call(n.clone())?;
            res.lua.set_named_registry_value(value::VECTOR_METAS, helpers.raw_get::<Table>("vector_metas")?)?;
            res.lua.set_named_registry_value(netref::REMOTE_HELPERS, helpers.raw_get::<Table>("remote")?)?;
            let side = self.sh.ext.prelude();
            if !side.is_empty() {
                res.lua
                    .load(side)
                    .set_name(format!("=sixm-{}-prelude", self.sh.side.name()))
                    .set_mode(ChunkMode::Text)
                    .call::<()>((n, helpers))?;
            }
            Ok(())
        })();
        if let Err(e) = setup {
            self.sh.remove(name);
            return Err(format!("couldn't set up the Lua state: {}", describe(&e)));
        }
        for slot in used_slots {
            let rt = &foreign[slot];
            res.foreign_slots.borrow_mut().push(slot);
            if let Err(e) = self.sh.named("start", || rt.create(self.host_for(slot), name)) {
                self.sh.remove(name);
                return Err(format!("couldn't set up the {}: {e}", rt.context_name()));
            }
        }
        // FiveM keeps a resource started when one of its scripts fails, so errors are logged only.
        for (file, text) in sources {
            if !is_lua(&file) {
                if self.sh.is_live(&res) {
                    if let Some(slot) = slot_of(&file) {
                        self.sh.named(&file, || foreign[slot].run_file(name, &file, &text));
                    }
                }
                continue;
            }
            let text = dialect::plain(&text);
            let chunk = res.lua.load(&text[..]).set_name(chunk_name(name, &file)).set_mode(ChunkMode::Text);
            match chunk.into_function() {
                Ok(f) => self.sh.spawn(&res, f, MultiValue::new(), None, self.sh.limits.start, &file),
                Err(e) => self.sh.say(name, true, format!("{file}: {}", describe(&e))),
            }
        }
        self.offer_globals(&res, exports);
        res.phase.set(Phase::Started);
        for event in ["onResourceStart", self.sh.side.start_event()] {
            let _ = self.sh.trigger(event, Args::Copied(vec![ScriptValue::str(name)]), From::Server, false);
        }
        res.meter.started();
        Ok(())
    }

    /// SixM v0.4: the manifest's `export` lines: each names a global function of `res`, in whichever runtime has it,
    /// looked up again on every call. One the scripts offered with `exports(name, fn)` themselves stays.
    fn offer_globals(&self, res: &Rc<Res>, exports: &[String]) {
        for export in exports {
            if !self.sh.is_live(res) {
                return;
            }
            if self.sh.reg.borrow().exports.contains_key(&(res.name.clone(), export.clone())) {
                continue;
            }
            let in_lua = res.lua.globals().raw_get::<Value>(export.as_str()).is_ok_and(|v| v.is_function());
            if !in_lua {
                let slots = res.foreign_slots.borrow().clone();
                let foreign = self.sh.foreign.borrow().clone();
                if slots.iter().any(|s| foreign[*s].offer_global(&res.name, export)) {
                    continue;
                }
                self.sh.say(&res.name, false, format!("the manifest exports {export}, but no script has a global function {export} yet"));
            }
            let offer = res.lua.load(OFFER_GLOBAL).set_name("=sixm-exports").set_mode(ChunkMode::Text).call::<()>(export.as_str());
            if let Err(e) = offer {
                self.sh.say(&res.name, true, format!("export {export}: {}", describe(&e)));
            }
        }
    }

    /// SixM v0.4: where `LoadResourceFile` finds `name`'s files (`None` forgets them). The server sets each
    /// started resource's folder itself; the client sets the files it downloaded.
    pub fn set_file_source(&mut self, name: &str, source: Option<FileSource>) {
        let mut files = self.sh.files.borrow_mut();
        match source {
            Some(s) => {
                files.insert(name.to_string(), s);
            }
            None => {
                files.remove(name);
            }
        }
    }

    /// Stops a running resource by name: `onResourceStop` and this side's stop event run, then its Lua
    /// state and everything it registered are dropped.
    pub fn stop_named(&mut self, name: &str) {
        let Some(res) = self.sh.get(name) else { return };
        {
            let mut capture = self.sh.capture.borrow_mut();
            if capture.as_ref().is_some_and(|c| c.owns(&res)) {
                *capture = None;
            }
        }
        res.phase.set(Phase::Stopping);
        for event in ["onResourceStop", self.sh.side.stop_event()] {
            let _ = self.sh.trigger(event, Args::Copied(vec![ScriptValue::str(name)]), From::Server, false);
        }
        drop(res);
        // Dropping the last reference closes the Lua state and frees all it holds.
        self.sh.remove(name);
    }

    /// The script files of `r` this side runs, in order: shared scripts, then this side's.
    pub fn script_files<'a>(&self, r: &'a Resource) -> Vec<&'a String> {
        r.shared_scripts.iter().chain(r.scripts(self.sh.side.kind())).collect()
    }

    /// Starts `r` from `sources`, its scripts in the order of [`Self::script_files`], read ahead of time.
    pub fn start_prepared_restart(&mut self, r: &Resource, sources: Vec<Script>) -> Result<(), String> {
        let expected = self.script_files(r);
        if let Some(i) = (0..expected.len().max(sources.len())).find(|i| expected.get(*i).copied() != sources.get(*i).map(|(f, _)| f)) {
            return Err(match expected.get(i) {
                Some(f) => format!("prepared script order does not match {f}"),
                None => "unexpected extra prepared scripts".into(),
            });
        }
        self.load(r, sources)
    }

    /// The scripts of `r` this side runs, from its folder.
    fn read_sources(&self, r: &Resource) -> Result<Vec<Script>, String> {
        let dir = self.sh.root.join(&r.path);
        self.script_files(r).into_iter().map(|f| {
            let text = if f.starts_with('@') {
                r.read_script(&self.sh.root, f, MAX_RESOURCE_FILE).map_err(|e| format!("can't read {e}"))?
            } else {
                std::fs::read(dir.join(f)).map_err(|e| format!("can't read {f}: {e}"))?
            };
            Ok((f.clone(), text.into()))
        }).collect()
    }

    fn load(&mut self, r: &Resource, sources: Vec<Script>) -> Result<(), String> {
        if self.sh.get(&r.name).is_some() {
            return Err(format!("{} is already loaded", r.name));
        }
        let metadata = if self.sh.side == Side::Server { r.manifest.as_ref().map(|m| m.metadata.clone()) } else { None };
        let exports: Vec<String> = r.manifest.as_ref().map(|m| m.exports(self.sh.side.kind()).into_iter().map(str::to_string).collect()).unwrap_or_default();
        if self.sh.side == Side::Server && self.sh.trigger("onResourceStarting", Args::Copied(vec![ScriptValue::str(&r.name)]), From::Server, false).unwrap_or(false) {
            return Err("a script canceled its start (onResourceStarting)".into());
        }
        let dir = self.sh.root.join(&r.path);
        self.sh.disk.mount(&r.name, &dir);
        let folder = FileSource::Folder(dir);
        let before = self.sh.files.borrow_mut().insert(r.name.clone(), folder);
        let started = self.start_with_metadata(&r.name, sources, metadata, &exports);
        if started.is_err() {
            self.set_file_source(&r.name, before);
        }
        started
    }
}

impl Runtime for Engine {
    fn start(&mut self, resource: &Resource) -> Result<(), String> {
        self.load(resource, self.read_sources(resource)?)
    }

    fn stop(&mut self, resource: &Resource) {
        self.stop_named(&resource.name);
    }

    fn convar(&mut self, name: &str, value: &str) {
        self.convar_changed(name, Some(value));
    }

    fn convar_is_kept(&self, name: &str) -> bool {
        Engine::convar_is_kept(self, name)
    }

    fn permit_convar(&mut self, resource: &str, name: &str) {
        Engine::permit_convar(self, resource, name);
    }

    fn command(&self, name: &str) -> Option<bool> {
        self.sh.reg.borrow().commands.get(&name.to_ascii_lowercase()).map(|(_, _, r)| *r)
    }

    fn commands(&self) -> Vec<String> {
        self.sh.reg.borrow().commands.keys().cloned().collect()
    }

    fn run_command(&mut self, source: u32, name: &str, args: &[String], raw: &str) -> Result<(), String> {
        let key = name.to_ascii_lowercase();
        let (rname, id) = match self.sh.reg.borrow().commands.get(&key) {
            Some((r, id, _)) => (r.clone(), *id),
            None => return Err(format!("no script command `{name}`")),
        };
        let res = self.sh.get(&rname).ok_or("its resource stopped")?;
        let f = match self.sh.callee(&res, id).ok_or("its resource stopped")? {
            Callee::Lua(f) => f,
            Callee::Foreign(rt) => {
                let list = args.iter().enumerate().map(|(i, a)| (ScriptValue::Int(i as i64 + 1), ScriptValue::str(a))).collect();
                let a = vec![ScriptValue::Int(i64::from(source)), ScriptValue::Table(list), ScriptValue::str(raw)];
                let what = format!("command /{key}");
                self.sh.named(&what, || rt.call(&rname, id, a, Source::None, &what));
                return Ok(());
            }
        };
        let lua = &res.lua;
        let a = (|| -> mlua::Result<MultiValue> {
            Ok(MultiValue::from_iter([
                Value::Integer(i64::from(source)),
                Value::Table(lua.create_sequence_from(args.iter().map(String::as_str))?),
                Value::String(lua.create_string(raw)?),
            ]))
        })()
        .map_err(|e| describe(&e))?;
        self.sh.spawn(&res, f, a, None, self.sh.limits.call, &format!("command /{key}"));
        Ok(())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Break nothing: closures hold only weak references. Clear in order anyway so every
        // Lua state closes before the registry goes.
        let names: Vec<String> = self.sh.resources.borrow().keys().cloned().collect();
        for n in names {
            self.sh.remove(&n);
        }
    }
}

#[cfg(test)]
mod measurement_tests {
    use super::{Duration, RuntimeMeasurement};

    #[test]
    fn measurement_accumulates_whole_microseconds_and_saturates() {
        let mut m = RuntimeMeasurement::default();
        m.record(Duration::from_nanos(999));
        m.record(Duration::from_micros(7));
        m.record(Duration::from_micros(2));
        assert_eq!((m.slices, m.total_us, m.max_us), (3, 9, 7));
        m.slices = u64::MAX;
        m.record(Duration::MAX);
        m.record(Duration::from_micros(1));
        assert_eq!((m.slices, m.total_us, m.max_us), (u64::MAX, u64::MAX, u64::MAX));
    }
}

#[cfg(test)]
mod cancellation_tests {
    use super::{Cancellation, CancellationState};

    #[test]
    fn cancellation_isolation_restores_outer_and_nested_frames_even_after_unwind() {
        let cancellation = Cancellation::default();
        let outer = cancellation.push(CancellationState::Connecting(false));
        cancellation.after_callback(|| {
            cancellation.cancel();
            assert!(!cancellation.was_canceled());
            {
                let nested = cancellation.push(CancellationState::Event(false));
                cancellation.after_callback(|| cancellation.cancel());
                assert!(nested.canceled());
            }
            assert!(!cancellation.was_canceled());
            assert!(!outer.canceled());
        });
        cancellation.cancel();
        assert!(outer.canceled());

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cancellation.after_callback(|| {
                let _nested = cancellation.push(CancellationState::Event(false));
                panic!("synthetic cancellation guard unwind");
            });
        }));
        assert!(result.is_err());
        assert!(cancellation.was_canceled(), "the synchronous enclosing verdict survives");
        {
            let sibling = cancellation.push(CancellationState::Connecting(false));
            assert!(!sibling.canceled(), "subsequent dispatch starts clean");
        }
        assert!(outer.canceled());
        drop(outer);
        assert!(cancellation.frames.borrow().is_empty());
    }
}
