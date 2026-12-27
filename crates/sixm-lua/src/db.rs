//! SixM v0.4: server scripts' database (docs/sixm/database.md). [`sixm_db`] does the work on its own threads; here
//! are the convars that set it up, the natives under `SixM.Database*` that the stock resource `oxmysql` uses, and
//! the way back: `__sixm_internal:dbResult(id, value, error)`, to the one resource that asked.
//!
//! The connection string stays in [`Target`] and is written nowhere.

use std::collections::{BTreeMap, VecDeque};
use std::rc::Weak;
use std::time::{Duration, Instant};

use sixm_db::{Cell, Db, Finished, IsolationLevel, Kind, Limits, Note, Param, Reply, Rows, Target, Tls, Work};
use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::{script_error as lua_err, Engine, ResHandle, ScriptValue};

use crate::ServerSide;

pub const RESULT_EVENT: &str = "__sixm_internal:dbResult";

/// The operator's convars, in server.cfg. The first four have oxmysql's names.
pub const CONVAR: &str = "mysql_connection_string";
const CONVAR_SLOW: &str = "mysql_slow_query_warning";
const CONVAR_DEBUG: &str = "mysql_debug";
const CONVAR_ISOLATION: &str = "mysql_transaction_isolation_level";
const CONVAR_CONNECTIONS: &str = "sixm_mysqlConnections";
const CONVAR_TIMEOUT: &str = "sixm_mysqlTimeout";
const CONVAR_RESULT: &str = "sixm_mysqlMaxResultBytes";

/// The name the log shows for what no resource caused.
const LOG: &str = "mysql";
/// How often the log shows one resource's same error within how long. A database that is away fails every query.
const SAME_ERROR: (u32, Duration) = (5, Duration::from_secs(10));
/// Longest that answers hold up one tick; at least one is handed over.
const PUMP: Duration = Duration::from_millis(4);
/// The longest list of values, or of sets of them.
const MAX_LIST: usize = 1 << 20;
/// Most a call's values take together. A list's gaps count too: players' tables can reach a query.
const MAX_BYTES: usize = 32 << 20;
/// Most places that a call's lists skip together: a statement has no more placeholders.
const MAX_GAPS: usize = u16::MAX as usize;

/// What a call's values may still take.
struct Room {
    bytes: usize,
    gaps: usize,
}

impl Room {
    fn new() -> Self {
        Room { bytes: MAX_BYTES, gaps: MAX_GAPS }
    }

    fn take(&mut self, bytes: usize) -> Result<(), String> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or_else(|| format!("the parameters are over {} MiB", MAX_BYTES >> 20))?;
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Debugged {
    #[default]
    None,
    All,
    Only(Vec<String>),
}

/// What is to happen with an answer besides handing it over.
struct Asked {
    /// The resource's run that asked: after a restart there is nobody to answer.
    run: u64,
    /// An error goes to the log.
    loud: bool,
    /// The resource it is really for, if one asked through the other's export.
    caller: Option<String>,
}

/// The runtime's database.
pub(crate) struct Database {
    target: Option<Target>,
    /// Why there is no target though the convar is set.
    problem: Option<String>,
    limits: Limits,
    /// `connections` was set by a convar.
    connections: Option<usize>,
    slow: Duration,
    debug: Debugged,
    /// The settings changed since `db` was made.
    stale: bool,
    db: Option<Db>,
    /// Earlier ones, with other settings, that still have requests.
    old: Vec<Db>,
    next: u64,
    asked: BTreeMap<u64, Asked>,
    /// Requests that failed before the database saw them.
    failed: VecDeque<Finished>,
    refused: u64,
    /// Errors shown lately, by resource and text: since when, and how often.
    shown: BTreeMap<(String, String), (Instant, u32)>,
    /// Lines for the log: whether an error, and the text.
    say: Vec<(bool, String)>,
}

impl Default for Database {
    fn default() -> Self {
        Self {
            target: None, problem: None, limits: Limits::default(), connections: None, slow: Duration::from_millis(200), debug: Debugged::None,
            stale: false, db: None, old: Vec::new(), next: 1, asked: BTreeMap::new(), shown: BTreeMap::new(), failed: VecDeque::new(), refused: 0, say: Vec::new(),
        }
    }
}

/// What scripts read in the connection string's place: its database's name (ESX looks for it) and nothing else.
pub(crate) fn for_scripts(name: &str, value: &str) -> Option<String> {
    name.eq_ignore_ascii_case(CONVAR).then(|| Target::parse(value).map(|t| t.for_scripts()).unwrap_or_default())
}

impl Database {
    /// A convar changed.
    pub fn convar(&mut self, name: &str, value: &str) {
        let value = value.trim();
        let is = |n: &str| name.eq_ignore_ascii_case(n);
        let number = |least: u64, most: u64| value.parse::<u64>().ok().filter(|n| (least..=most).contains(n));
        let mut wrong = |what: &str| self.say.push((true, format!("{name}: {:?} is not {what}", value.chars().take(40).collect::<String>())));
        if is(CONVAR) {
            // Its value is a secret: nothing below may repeat it.
            (self.target, self.problem) = match Target::parse(value) {
                _ if value.is_empty() => (None, None),
                Ok(t) => (Some(t), None),
                Err(e) => (None, Some(format!("{CONVAR} can't be used: {e}"))),
            };
            if let Some(p) = &self.problem {
                self.say.push((true, p.clone()));
            }
            if let Some(t) = &self.target {
                if !t.ignored.is_empty() {
                    self.say.push((false, format!("{CONVAR}: these options do nothing in SixM: {}", t.ignored.join(", "))));
                }
                if t.tls == Tls::Off && !t.is_local() {
                    self.say.push((true, "the database is on another PC and the connection to it isn't encrypted: others on the way can read and change it. See \"Encryption\" in docs/sixm/database.md".into()));
                }
            }
        } else if is(CONVAR_SLOW) {
            match number(0, 3_600_000) {
                Some(ms) => self.slow = Duration::from_millis(ms),
                None => wrong("a number of milliseconds"),
            }
            return;
        } else if is(CONVAR_DEBUG) {
            self.debug = match value.to_ascii_lowercase().as_str() {
                "" | "false" | "0" | "off" => Debugged::None,
                "true" | "1" | "on" => Debugged::All,
                _ => Debugged::Only(value.split([',', ' ', '[', ']', '"', '\'']).filter(|n| !n.is_empty()).map(Into::into).collect()),
            };
            return;
        } else if is(CONVAR_ISOLATION) {
            match value {
                "1" => self.limits.isolation = IsolationLevel::RepeatableRead,
                "2" => self.limits.isolation = IsolationLevel::ReadCommitted,
                "3" => self.limits.isolation = IsolationLevel::ReadUncommitted,
                "4" => self.limits.isolation = IsolationLevel::Serializable,
                _ => wrong("a number from 1 to 4"),
            }
        } else if is(CONVAR_CONNECTIONS) {
            match number(1, 32) {
                Some(n) => self.connections = Some(n as usize),
                None => wrong("a number from 1 to 32"),
            }
        } else if is(CONVAR_TIMEOUT) {
            match number(1, 600) {
                Some(n) => self.limits.timeout = Duration::from_secs(n),
                None => wrong("a number of seconds from 1 to 600"),
            }
        } else if is(CONVAR_RESULT) {
            match number(1024, 256 << 20) {
                Some(n) => self.limits.result_bytes = n as usize,
                None => wrong("a number of bytes from 1024 to 268435456"),
            }
        } else {
            return;
        }
        self.stale = true;
    }

    /// Puts changed settings to use. Waits for the first tick or query, so that a server.cfg's lines count together.
    fn refresh(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        let mut limits = self.limits;
        limits.connections = self.connections.or(self.target.as_ref().and_then(|t| t.pool)).unwrap_or(limits.connections).clamp(1, 32);
        if self.db.as_ref().is_some_and(|d| Some(d.target()) == self.target.as_ref() && *d.limits() == limits) {
            return;
        }
        if let Some(old) = self.db.take() {
            self.next = old.next_id();
            old.close();
            self.old.push(old);
        }
        self.db = self.target.clone().map(|t| Db::new(t, limits, self.next));
    }

    fn submit(&mut self, owner: &str, work: Result<Work, String>, asked: Asked) -> u64 {
        self.refresh();
        let what = work.as_ref().map(Work::describe).unwrap_or_default();
        let got = work.and_then(|w| match &mut self.db {
            Some(db) => db.submit(owner, w),
            None => Err(self.problem.clone().unwrap_or_else(|| format!("there is no database: set {CONVAR} in server.cfg (docs/sixm/database.md)"))),
        });
        let id = got.unwrap_or_else(|e| {
            // Numbers of its own, that no database gives.
            self.refused += 1;
            let id = (1 << 52) + self.refused;
            self.failed.push_back(Finished { id, owner: owner.into(), result: Err(e), took: Duration::ZERO, what });
            id
        });
        self.asked.insert(id, asked);
        id
    }

    fn state(&mut self) -> &'static str {
        self.refresh();
        match &self.db {
            Some(d) if d.connected() => "ready",
            Some(_) => "connecting",
            None => "off",
        }
    }

    /// Queries that are not answered yet.
    pub fn waiting(&self) -> usize {
        self.failed.len() + self.old.iter().chain(&self.db).map(Db::waiting).sum::<usize>()
    }

    pub fn is_on(&self) -> bool {
        self.db.is_some()
    }

    fn poll(&mut self) -> Option<Finished> {
        if let Some(f) = self.failed.pop_front() {
            return Some(f);
        }
        if let Some(f) = self.old.iter_mut().find_map(Db::poll) {
            return Some(f);
        }
        self.db.as_mut()?.poll()
    }

    /// Lines about the connection since the last call.
    fn said(&mut self) -> Vec<(bool, String)> {
        let mut out = std::mem::take(&mut self.say);
        for n in self.db.as_mut().map(Db::notes).unwrap_or_default() {
            out.push(match n {
                Note::Connected(server) => (false, format!("connected to {server}")),
                Note::Lost(why) => (true, format!("no database: {why}")),
            });
        }
        out
    }

    /// Whether who asked still runs (`run`: the resource's run now), and what the log says about the answer: whether
    /// an error, and the text.
    fn lines(&mut self, f: &Finished, run: Option<u64>) -> (bool, Vec<(bool, String)>) {
        let asked = self.asked.remove(&f.id).unwrap_or(Asked { run: 0, loud: true, caller: None });
        let alive = run == Some(asked.run);
        let from = asked.caller.as_ref().map(|c| format!(" (for {c})")).unwrap_or_default();
        let mut out = Vec::new();
        let ms = f.took.as_millis();
        match &f.result {
            // Nobody else hears of what a stopped resource left behind.
            Err(e) if asked.loud || !alive => {
                let (most, span) = SAME_ERROR;
                self.shown.retain(|_, (since, _)| since.elapsed() < span);
                let (_, times) = self.shown.entry((f.owner.clone(), e.clone())).or_insert((Instant::now(), 0));
                *times += 1;
                if *times <= most {
                    out.push((true, format!("database error{from}: {}", with_sql(e, &f.what))));
                }
                if *times == most {
                    out.push((true, format!("the same database error is not shown again for {} s", span.as_secs())));
                }
            }
            _ => {}
        }
        if self.slow > Duration::ZERO && f.took >= self.slow {
            out.push((false, format!("slow database query{from}, {ms} ms: {}", f.what)));
        } else if match &self.debug {
            Debugged::None => false,
            Debugged::All => true,
            Debugged::Only(names) => names.iter().any(|n| *n == f.owner || Some(n) == asked.caller.as_ref()),
        } {
            out.push((false, format!("database query{from}, {ms} ms: {}", f.what)));
        }
        (alive, out)
    }
}

fn with_sql(error: &str, sql: &str) -> String {
    if sql.is_empty() { error.into() } else { format!("{error} (in: {sql})") }
}

/// A script's value as a parameter. `depth` ends tables that hold themselves.
fn param(v: &Value, depth: usize, room: &mut Room) -> Result<Param, String> {
    room.take(size_of::<Param>() + if let Value::String(s) = v { s.as_bytes().len() } else { 0 })?;
    Ok(match v {
        Value::Nil => Param::Null,
        Value::Boolean(b) => Param::Bool(*b),
        Value::Integer(i) => Param::Int(*i),
        Value::Number(n) => Param::Num(*n),
        Value::String(s) => Param::Text(s.as_bytes().to_vec()),
        Value::Table(_) if depth > 4 => return Err("the parameters hold tables in tables: store them as text with json.encode".into()),
        Value::Table(t) => {
            if t.metatable().is_some() && matches!(ScriptValue::from_lua(v), Ok(ScriptValue::Vec(_))) {
                return Err("a parameter is a vector: store it as text with json.encode, or its x, y and z".into());
            }
            table(t, depth, room)?
        }
        other => return Err(format!("a {} can't be a parameter", other.type_name())),
    })
}

fn table(t: &Table, depth: usize, room: &mut Room) -> Result<Param, String> {
    let (mut list, mut named, mut most) = (Vec::new(), Vec::new(), 0);
    for pair in t.pairs::<Value, Value>() {
        let (k, v) = pair.map_err(|e| e.to_string())?;
        let v = param(&v, depth + 1, room)?;
        match k {
            Value::Integer(i) if (1..=MAX_LIST as i64).contains(&i) => {
                most = most.max(i as usize);
                list.push((i as usize, v));
            }
            Value::String(s) => {
                room.take(s.as_bytes().len())?;
                named.push((s.to_string_lossy(), v));
            }
            _ => return Err("the parameters are neither a list from 1 on nor names with values".into()),
        }
    }
    if named.is_empty() {
        room.gaps = room.gaps.checked_sub(most - list.len()).ok_or("the parameters are a list with too many gaps")?;
        let mut out = vec![Param::Null; most];
        for (i, v) in list { out[i - 1] = v; }
        Ok(Param::List(out))
    } else if list.is_empty() {
        Ok(Param::Map(named))
    } else {
        Err("the parameters mix a list with names".into())
    }
}

fn text(v: &Value, what: &str) -> Result<String, String> {
    match v {
        Value::String(s) => s.to_str().map(|s| s.to_string()).map_err(|_| format!("{what} is not UTF-8 text")),
        _ => Err(format!("{what} is not a string")),
    }
}

/// A transaction's queries: strings that share `params`, `{ query =, values = }` or `{ sql, params }`.
fn queries(all: &Value, params: &Value) -> Result<Vec<(String, Param)>, String> {
    let Value::Table(all) = all else { return Err("a transaction takes a list of queries".into()) };
    let mut room = Room::new();
    let shared = param(params, 0, &mut room)?;
    let mut out = Vec::new();
    for i in 1..=all.raw_len() {
        let get = |t: &Table, k: &str| t.raw_get::<Value>(k).unwrap_or(Value::Nil);
        let what = format!("query {i} of the transaction");
        out.push(match all.raw_get::<Value>(i).unwrap_or(Value::Nil) {
            Value::Table(q) if !get(&q, "query").is_nil() => {
                let values = Some(get(&q, "values")).filter(|v| !v.is_nil()).unwrap_or_else(|| get(&q, "parameters"));
                (text(&get(&q, "query"), &what)?, param(&values, 0, &mut room)?)
            }
            Value::Table(q) => {
                let at = |i: i64| q.raw_get::<Value>(i).unwrap_or(Value::Nil);
                (text(&at(1), &what)?, param(&at(2), 0, &mut room)?)
            }
            one => {
                room.take(shared.size())?;
                (text(&one, &what)?, shared.clone())
            }
        });
    }
    if out.is_empty() {
        return Err("the transaction has no queries".into());
    }
    Ok(out)
}

fn work(kind: &str, sql: &Value, params: &Value) -> Result<Work, String> {
    if kind == "transaction" {
        return Ok(Work::Transaction(queries(sql, params)?));
    }
    let kind = Kind::parse(kind).ok_or_else(|| format!("{kind:?} is no kind of query"))?;
    Ok(Work::One { kind, sql: text(sql, "the SQL")?, params: param(params, 0, &mut Room::new())? })
}

/// Registers the natives.
pub(crate) fn install(n: &Table, lua: &Lua, side: Weak<ServerSide>, res: &ResHandle) -> mlua::Result<()> {
    let (w, r) = (side.clone(), res.clone());
    n.set("db_submit", lua.create_function(move |_, (kind, sql, params, loud, caller): (String, Value, Value, Option<bool>, Option<String>)| {
        r.check()?;
        let side = w.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
        let work = work(&kind, &sql, &params);
        let asked = Asked { run: r.run(), loud: loud.unwrap_or(false), caller: caller.filter(|c| c != r.name()).map(|c| c.chars().filter(|c| !c.is_control()).take(64).collect()) };
        let id = side.db.borrow_mut().submit(r.name(), work, asked);
        Ok(id)
    })?)?;
    n.set("db_state", lua.create_function(move |_, ()| Ok(side.upgrade().map_or("off", |s| s.db.borrow_mut().state())))?)?;
    Ok(())
}

fn cell(c: Cell) -> ScriptValue {
    match c {
        Cell::Null => ScriptValue::Nil,
        Cell::Bool(b) => ScriptValue::Bool(b),
        Cell::Int(i) => ScriptValue::Int(i),
        Cell::Num(n) => ScriptValue::Num(n),
        Cell::Text(t) => ScriptValue::Str(t),
    }
}

fn list(all: impl Iterator<Item = ScriptValue>) -> ScriptValue {
    ScriptValue::Table(all.enumerate().map(|(i, v)| (ScriptValue::Int(i as i64 + 1), v)).collect())
}

fn rows(r: Rows) -> impl Iterator<Item = ScriptValue> {
    let names: Vec<ScriptValue> = r.columns.iter().map(|c| ScriptValue::str(c)).collect();
    r.rows.into_iter().map(move |row| ScriptValue::Table(names.iter().cloned().zip(row.into_iter().map(cell)).collect()))
}

fn value(r: Reply) -> ScriptValue {
    match r {
        Reply::Nothing => ScriptValue::Nil,
        Reply::Cell(c) => cell(c),
        Reply::Row(r) => rows(r).next().unwrap_or(ScriptValue::Nil),
        Reply::Rows(r) => list(rows(r)),
        Reply::Yes => ScriptValue::Bool(true),
        Reply::Each(all) => list(all.into_iter().map(value)),
        Reply::Done(d) => {
            let n = |n: u64| ScriptValue::Int(i64::try_from(n).unwrap_or(i64::MAX));
            ScriptValue::Table(vec![
                (ScriptValue::str("affectedRows"), n(d.affected)),
                (ScriptValue::str("changedRows"), n(d.changed)),
                (ScriptValue::str("insertId"), n(d.insert_id)),
                (ScriptValue::str("warningStatus"), n(d.warnings.into())),
                (ScriptValue::str("info"), ScriptValue::str(&d.info)),
            ])
        }
    }
}

/// Hands answers to the resources that asked, a few milliseconds' worth.
pub(crate) fn pump(side: &ServerSide, engine: &mut Engine) {
    let said = {
        let mut d = side.db.borrow_mut();
        d.refresh();
        d.said()
    };
    for (error, line) in said {
        engine.log(LOG, error, line);
    }
    let start = Instant::now();
    loop {
        // The handler may ask for more, so nothing stays borrowed while it runs.
        let Some(f) = side.db.borrow_mut().poll() else { break };
        let (alive, lines) = side.db.borrow_mut().lines(&f, engine.resource_run(&f.owner));
        for (error, line) in lines {
            engine.log(&f.owner, error, line);
        }
        let (value, error) = match f.result {
            Ok(r) => (value(r), ScriptValue::Nil),
            Err(e) => (ScriptValue::Nil, ScriptValue::str(&with_sql(&e, &f.what))),
        };
        if alive {
            engine.trigger_event_in(&f.owner, RESULT_EVENT, vec![ScriptValue::Int(f.id as i64), value, error]);
        }
        if start.elapsed() >= PUMP { break; }
    }
    let d = &mut *side.db.borrow_mut();
    let failed = &mut d.failed;
    d.old.retain_mut(|db| db.waiting() > 0 || db.poll().map(|f| failed.push_back(f)).is_some());
}

/// The server ends: see [`crate::LuaRuntime::finish_database`].
pub(crate) fn finish(side: &ServerSide, engine: &mut Engine, most: Duration) -> usize {
    let mut d = side.db.borrow_mut();
    let end = Instant::now() + most;
    let (mut done, mut left) = (Vec::new(), 0);
    done.extend(std::mem::take(&mut d.failed));
    for mut db in std::mem::take(&mut d.old).into_iter().chain(d.db.take()) {
        left += db.finish(end.saturating_duration_since(Instant::now()), |f| done.push(f));
    }
    for (error, line) in d.said() {
        engine.log(LOG, error, line);
    }
    for f in &done {
        for (error, line) in d.lines(f, None).1 {
            engine.log(&f.owner, error, line);
        }
    }
    left
}
