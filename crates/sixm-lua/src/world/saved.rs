//! SixM: `SixM.SaveEntity` and the other functions for entities that outlive the server (docs/sixm/saved-entities.md).
//!
//! The runtime knows which keys each resource saved, and the handle of the entity behind each while the resource runs.
//! What is stored, and when, is the host's part. When a resource starts, a handle for each of its saved entities is
//! there before its scripts run, so a script can see at once that it needn't make the entity again.

use std::collections::BTreeMap;
use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::ResHandle;

use super::{int, lua_err, net_kind, Ent, EntityInfo, Shared, World, WorldOp};

/// Most entities one resource keeps saved, and all together.
pub const MAX_SAVED_PER_RESOURCE: usize = 256;
pub const MAX_SAVED: usize = 1024;
/// Longest key, in bytes.
pub const MAX_SAVED_KEY: usize = 64;

/// Resource, then key, to the handle of its entity: 0 while it is only stored.
#[derive(Default)]
pub(super) struct Saved(BTreeMap<String, BTreeMap<String, u32>>);

impl Saved {
    fn handle(&self, resource: &str, key: &str) -> Option<u32> {
        self.0.get(resource)?.get(key).copied()
    }

    fn key(&self, resource: &str, handle: u32) -> Option<String> {
        self.0.get(resource)?.iter().find(|(_, h)| **h == handle).map(|(k, _)| k.clone())
    }

    /// The entity behind `handle` is gone. With `keep` it stays stored. True if it was saved.
    pub(super) fn gone(&mut self, resource: &str, handle: u32, keep: bool) -> bool {
        let Some(key) = self.key(resource, handle) else { return false };
        if keep {
            self.0.entry(resource.to_owned()).or_default().insert(key, 0);
        } else {
            self.remove(resource, &key);
        }
        true
    }

    fn remove(&mut self, resource: &str, key: &str) -> Option<u32> {
        let keys = self.0.get_mut(resource)?;
        let old = keys.remove(key);
        if keys.is_empty() {
            self.0.remove(resource);
        }
        old
    }
}

impl World {
    /// What the host has stored: (resource, key).
    pub(crate) fn set_saved(&mut self, known: Vec<(String, String)>) {
        self.saved.0.clear();
        for (resource, key) in known {
            self.saved.0.entry(resource).or_default().insert(key, 0);
        }
    }

    /// The host has nothing stored under `key` (or, without one, for `resource`) any more. Entities stay.
    pub(crate) fn unsaved(&mut self, resource: &str, key: Option<&str>) {
        match key {
            Some(key) => {
                self.saved.remove(resource, key);
            }
            None => {
                self.saved.0.remove(resource);
            }
        }
    }

    /// `resource` is about to start: its saved entities get handles, and the host is asked to make them.
    pub(crate) fn restore(&mut self, resource: &str) {
        let keys: Vec<String> = self.saved.0.get(resource).into_iter().flatten().filter(|(_, h)| **h == 0).map(|(k, _)| k.clone()).collect();
        for key in keys {
            let Some(handle) = self.handle() else { return };
            // Its kind and place are known once the host made it.
            let info = EntityInfo { kind: net_kind::OBJECT, model: 0, pos: [0.0; 3], heading: 0.0, bucket: 0, net_id: 0, owner: 0, vehicle: None };
            self.entities.insert(handle, Ent { resource: resource.to_owned(), info, pending: true });
            self.saved.0.entry(resource.to_owned()).or_default().insert(key.clone(), handle);
            self.ops.push(WorldOp::Restore { handle, resource: resource.to_owned(), key });
        }
    }
}

fn key(v: &Value, f: &str) -> mlua::Result<String> {
    let s = match v {
        Value::String(s) => s.to_str().ok().map(|s| s.to_string()),
        _ => None,
    };
    s.filter(|s| !s.is_empty() && s.len() <= MAX_SAVED_KEY && !s.chars().any(char::is_control))
        .ok_or_else(|| lua_err(format!("{f}: the key must be a name of 1 to {MAX_SAVED_KEY} bytes")))
}

pub(super) fn install(n: &Table, lua: &Lua, ctx: impl Fn() -> mlua::Result<(Rc<Shared>, String)> + Clone + 'static, handle: &ResHandle) -> mlua::Result<()> {
    let c = ctx.clone();
    let log = handle.clone();
    n.set("save_entity", lua.create_function(move |_, (e, k): (Value, Value)| {
        let (sh, res) = c()?;
        let key = key(&k, "SixM.SaveEntity")?;
        let mut w = sh.world.borrow_mut();
        let refuse = |why: String| {
            log.log(true, format!("SixM.SaveEntity {key:?}: {why}"));
            Ok(false)
        };
        let Some(h) = int(&e).and_then(|i| u32::try_from(i).ok()).filter(|h| w.entities.get(h).is_some_and(|e| e.resource == res)) else {
            return refuse("only an entity this resource created can be saved".into());
        };
        let old = w.saved.handle(&res, &key);
        if old == Some(h) {
            return Ok(true);
        }
        let was = w.saved.key(&res, h);
        if old.is_none() && was.is_none() {
            let mine = w.saved.0.get(&res).map_or(0, BTreeMap::len);
            if mine >= MAX_SAVED_PER_RESOURCE {
                return refuse(format!("this resource already saves {MAX_SAVED_PER_RESOURCE} entities, the most it may"));
            }
            if w.saved.0.values().map(BTreeMap::len).sum::<usize>() >= MAX_SAVED {
                return refuse(format!("the server already saves {MAX_SAVED} entities, the most it keeps"));
            }
        }
        if let Some(was) = was {
            w.saved.remove(&res, &was);
            w.ops.push(WorldOp::Forget { resource: res.clone(), key: was });
        }
        w.saved.0.entry(res.clone()).or_default().insert(key.clone(), h);
        w.ops.push(WorldOp::Save { handle: h, resource: res, key: key.clone() });
        // The key names one entity: the one it named goes.
        if let Some(old) = old.filter(|o| *o != 0 && w.entities.remove(o).is_some()) {
            w.ops.push(WorldOp::Delete { handle: old });
        }
        Ok(true)
    })?)?;

    let c = ctx.clone();
    n.set("saved_entity", lua.create_function(move |_, k: Value| {
        let (sh, res) = c()?;
        let key = key(&k, "SixM.GetSavedEntity")?;
        let h = sh.world.borrow().saved.handle(&res, &key);
        Ok(h.unwrap_or(0))
    })?)?;

    let c = ctx.clone();
    n.set("saved_entities", lua.create_function(move |lua, ()| {
        let (sh, res) = c()?;
        let w = sh.world.borrow();
        lua.create_table_from(w.saved.0.get(&res).into_iter().flatten().filter(|(_, h)| **h != 0).map(|(k, h)| (k.as_str(), *h)))
    })?)?;

    n.set("forget_entity", lua.create_function(move |_, e: Value| {
        let (sh, res) = ctx()?;
        let mut w = sh.world.borrow_mut();
        let key = match &e {
            Value::String(_) => Some(key(&e, "SixM.ForgetEntity")?),
            _ => int(&e).and_then(|i| u32::try_from(i).ok()).filter(|h| *h != 0).and_then(|h| w.saved.key(&res, h)),
        };
        let Some(key) = key.filter(|k| w.saved.remove(&res, k).is_some()) else { return Ok(false) };
        w.ops.push(WorldOp::Forget { resource: res, key });
        Ok(true)
    })?)
}
