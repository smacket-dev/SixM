//! SixM v0.4: convars as scripts see them: `GetConvar`, `SetConvar` (servers) and `AddConvarChangeListener`, from
//! FiveM's public native reference. Names ignore case, as in the server's console.

use std::collections::{BTreeMap, BTreeSet};

use mlua::{Function, Lua, MultiValue, Table, Value};
use revived_proto::convar::{MAX_CONVAR_NAME, MAX_CONVAR_VALUE};

use super::{describe, lua_err, Callee, Engine, Res, ScriptValue, Shared, Side, Source};
use std::rc::Rc;

/// `SetConvar` calls that may wait for the console at once.
pub const MAX_PENDING_WRITES: usize = 1024;

/// Which command a script's convar write stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvarKind {
    /// `SetConvar`: `set`.
    Server,
    /// `SetConvarReplicated`: `setr`.
    Replicated,
    /// `SetConvarServerInfo`: `sets`.
    ServerInfo,
}

/// What a script asks of the server's console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsoleCall {
    /// `ExecuteCommand` of `resource`. The console refuses what the operator doesn't let it run.
    Line { resource: String, line: String },
    /// `StartResource` and `StopResource`: `verb` is `start` or `stop`.
    Resource { resource: String, verb: &'static str, name: String },
    /// `SetConvar`, `SetConvarReplicated`, `SetConvarServerInfo`. The console may refuse it.
    SetConvar { resource: String, kind: ConvarKind, name: String, value: String },
}

/// What scripts read. By lower-case name.
#[derive(Default)]
pub(crate) struct Convars {
    values: BTreeMap<String, String>,
    /// Scripts' writes the console hasn't seen yet: a script reads back what it wrote.
    pending: BTreeMap<String, String>,
    writes: usize,
    /// FiveM's `add_convar_permission`: who may read a convar, by its lower-case name. One that isn't here is for all.
    readers: BTreeMap<String, BTreeSet<String>>,
    /// Refused reads the log was told of: (resource, convar).
    refused: BTreeSet<(String, String)>,
}

impl Convars {
    pub fn get(&self, name: &str) -> Option<&str> {
        let key = name.to_ascii_lowercase();
        self.pending.get(&key).or_else(|| self.values.get(&key)).map(String::as_str)
    }

    /// Whether `resource` may read `key` (lower case).
    fn readable(&self, resource: &str, key: &str) -> bool {
        self.readers.get(key).is_none_or(|r| r.contains(resource))
    }

    /// What `resource` reads: nothing where it isn't permitted. `Err`: that, for the first time.
    pub fn read(&mut self, resource: &str, name: &str) -> Result<Option<String>, ()> {
        let key = name.to_ascii_lowercase();
        if self.readable(resource, &key) {
            return Ok(self.get(name).map(str::to_string));
        }
        if self.refused.insert((resource.to_string(), key)) { Err(()) } else { Ok(None) }
    }
}

/// The names a listener hears of: one, a pattern with `*`, or all.
#[derive(Clone, Debug)]
pub(crate) struct Filter(Option<Vec<String>>);

impl Filter {
    pub fn new(filter: Option<String>) -> Result<Self, String> {
        let filter = filter.filter(|f| !f.is_empty());
        // Kept outside the script's own memory, and no longer one can match a name.
        if filter.as_ref().is_some_and(|f| f.len() > MAX_CONVAR_NAME) {
            return Err(format!("AddConvarChangeListener: a filter takes at most {MAX_CONVAR_NAME} bytes"));
        }
        Ok(Self(filter.map(|f| f.to_ascii_lowercase().split('*').map(str::to_string).collect())))
    }

    /// Whether `key` (lower case) matches.
    fn matches(&self, key: &str) -> bool {
        let Some(parts) = &self.0 else { return true };
        let [first, middle @ .., last] = &parts[..] else { return parts.iter().all(|p| p == key) };
        let Some(mut rest) = key.strip_prefix(first.as_str()) else { return false };
        for m in middle {
            let Some(i) = rest.find(m.as_str()) else { return false };
            rest = &rest[i + m.len()..];
        }
        rest.ends_with(last.as_str())
    }
}

/// The natives: change listeners everywhere, writes on the server.
pub(crate) fn install(
    n: &Table,
    lua: &Lua,
    ctx: &(impl Fn() -> mlua::Result<(Rc<Shared>, Rc<Res>)> + Clone + 'static),
    side: Side,
) -> mlua::Result<()> {
    let c = ctx.clone();
    n.set("add_convar_handler", lua.create_function(move |_, (filter, f): (Option<String>, Function)| {
        let (sh, res) = c()?;
        let filter = Filter::new(filter).map_err(lua_err)?;
        let id = sh.next_id();
        res.funcs.borrow_mut().insert(id, f);
        sh.reg.borrow_mut().convar_handlers.push((id, res.name.clone(), filter));
        Ok(id)
    })?)?;

    let c = ctx.clone();
    n.set("remove_convar_handler", lua.create_function(move |_, id: u64| {
        let (sh, res) = c()?;
        let mut reg = sh.reg.borrow_mut();
        let before = reg.convar_handlers.len();
        reg.convar_handlers.retain(|(i, r, _)| !(*i == id && *r == res.name));
        if reg.convar_handlers.len() < before {
            res.funcs.borrow_mut().remove(&id);
        }
        Ok(())
    })?)?;

    if side == Side::Server {
        let c = ctx.clone();
        n.set("set_convar", lua.create_function(move |_, (kind, name, value): (String, String, String)| {
            let (sh, res) = c()?;
            let kind = match kind.as_str() {
                "setr" => ConvarKind::Replicated,
                "sets" => ConvarKind::ServerInfo,
                _ => ConvarKind::Server,
            };
            // Checked here so scripts can't park large strings outside their own memory.
            if name.len() > MAX_CONVAR_NAME || value.len() > MAX_CONVAR_VALUE {
                let name: String = name.chars().take(MAX_CONVAR_NAME).collect();
                return Err(lua_err(format!("SetConvar {name}: names take at most {MAX_CONVAR_NAME} bytes and values {MAX_CONVAR_VALUE}")));
            }
            let mut vars = sh.convars.borrow_mut();
            if vars.writes >= MAX_PENDING_WRITES {
                return Err(lua_err(format!("SetConvar {name}: {MAX_PENDING_WRITES} convar writes are already waiting")));
            }
            vars.writes += 1;
            vars.pending.insert(name.to_ascii_lowercase(), value.clone());
            sh.commands_out.borrow_mut().push(ConsoleCall::SetConvar { resource: res.name.clone(), kind, name, value });
            Ok(())
        })?)?;
    }
    Ok(())
}

impl Engine {
    /// What `ExecuteCommand` and `SetConvar` ask of the console since the last call, in order. While the console works
    /// through them, listeners read what it holds, not what a later call may make of it.
    pub fn take_console_calls(&mut self) -> Vec<ConsoleCall> {
        let mut vars = self.sh.convars.borrow_mut();
        vars.pending.clear();
        vars.writes = 0;
        std::mem::take(&mut self.sh.commands_out.borrow_mut())
    }

    /// Forgets every convar without telling listeners (a client's session ended).
    pub fn clear_convars(&mut self) {
        *self.sh.convars.borrow_mut() = Convars::default();
    }

    /// Whether `add_convar_permission` keeps convar `name` to some resources.
    pub fn convar_is_kept(&self, name: &str) -> bool {
        self.sh.convars.borrow().readers.contains_key(&name.to_ascii_lowercase())
    }

    /// `add_convar_permission`: only resources named this way read convar `name` from now on.
    pub fn permit_convar(&mut self, resource: &str, name: &str) {
        self.sh.convars.borrow_mut().readers.entry(name.to_ascii_lowercase()).or_default().insert(resource.to_string());
    }

    /// Convar `name` now has `value`, or none scripts may read. Runs `AddConvarChangeListener` listeners when that is
    /// news.
    pub fn convar_changed(&mut self, name: &str, value: Option<&str>) {
        let key = name.to_ascii_lowercase();
        {
            let mut vars = self.sh.convars.borrow_mut();
            let old = match value {
                Some(v) => vars.values.insert(key.clone(), v.to_string()),
                None => vars.values.remove(&key),
            };
            if old.as_deref() == value {
                return;
            }
        }
        let list: Vec<(String, u64)> =
            self.sh.reg.borrow().convar_handlers.iter().filter(|(_, r, f)| f.matches(&key) && self.sh.convars.borrow().readable(r, &key)).map(|(id, r, _)| (r.clone(), *id)).collect();
        let what = "convar change listener";
        for (rname, id) in list {
            let Some(res) = self.sh.get(&rname) else { continue };
            match self.sh.callee(&res, id) {
                Some(Callee::Lua(f)) => match res.lua.create_string(name) {
                    Ok(n) => self.sh.spawn(&res, f, MultiValue::from_iter([Value::String(n), Value::Nil]), None, self.sh.limits.call, what),
                    Err(e) => self.sh.say(&rname, true, format!("{what}: {}", describe(&e))),
                },
                Some(Callee::Foreign(rt)) => self.sh.named(what, || rt.call(&rname, id, vec![ScriptValue::str(name), ScriptValue::Nil], Source::None, what)),
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Filter, MAX_CONVAR_NAME};

    #[test]
    fn filters_match_one_name_a_pattern_or_everything() {
        let m = |f: &str, k: &str| Filter::new(Some(f.into())).unwrap().matches(k);
        assert!(m("Game_Mode", "game_mode") && !m("game_mode", "game_mode2"));
        assert!(m("test:*", "test:a") && m("test:*", "test:") && !m("test:*", "tes"));
        assert!(m("*:max", "hud:max") && m("a*b*c", "a1b2c") && !m("a*b*c", "a1c") && !m("ab*b", "ab"));
        assert!(m("*", "x") && m("", "x") && Filter::new(None).unwrap().matches("x"));
        assert!(Filter::new(Some("*".repeat(MAX_CONVAR_NAME + 1))).is_err());
    }
}
