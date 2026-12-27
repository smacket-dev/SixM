//! SixM v0.4 (protocol 35): dressing players from server scripts (docs/sixm/clothing.md): `SixM.SetPlayerOutfit` and
//! the others, and FiveM's `SetPedComponentVariation` family on players' peds through the entries a server's owner
//! registers (`SixM.RegisterClothing`).
//!
//! The server holds the outfit. Scripts read a new one at once, so two changes in one tick both count; the next sync
//! brings what the server holds, which is less once the player's game refused some of it.

use std::rc::Rc;

use revived_proto::outfit::Item;
use revived_proto::MAX_OUTFIT;
use sixm_lua_core::clothing::{self, Slot};
use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::ResHandle;

use super::{int, player, Shared, World, WorldOp};

/// What a player wears.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClothesInfo {
    /// Its own clothes as its game said, `None` until it has. While a script's outfit is on, that one.
    pub own: Option<Vec<Item>>,
    /// What scripts put on it.
    pub held: Option<Vec<Item>>,
}

impl ClothesInfo {
    fn worn(&self) -> Option<&Vec<Item>> {
        self.held.as_ref().or(self.own.as_ref())
    }
}

impl World {
    pub(crate) fn set_clothes(&mut self, id: u8, own: Option<&[Item]>, held: Option<&[Item]>) {
        if !self.players.contains_key(&id) {
            return;
        }
        let info = self.clothes.entry(id).or_default();
        for (now, new) in [(&mut info.own, own), (&mut info.held, held)] {
            if now.as_deref() != new {
                *now = new.map(<[Item]>::to_vec);
            }
        }
    }

    /// False: there is no such player.
    fn dress(&mut self, id: Option<u8>, resource: &str, items: Option<Vec<Item>>) -> bool {
        let Some(id) = id.filter(|id| self.players.contains_key(id)) else { return false };
        self.clothes.entry(id).or_default().held.clone_from(&items);
        self.ops.push(WorldOp::Dress { player: id, resource: resource.to_owned(), items });
        true
    }
}

/// The functions behind natives.lua's clothing section.
pub(super) fn install(n: &Table, lua: &Lua, handle: &ResHandle, ctx: impl Fn() -> mlua::Result<(Rc<Shared>, String)> + Clone + 'static) -> mlua::Result<()> {
    let c = ctx.clone();
    n.set("player_outfit", lua.create_function(move |lua, p: Value| {
        let (sh, _) = c()?;
        let w = sh.world.borrow();
        let info = player(&p).and_then(|id| w.clothes.get(&id));
        let worn = info.and_then(ClothesInfo::worn).map(|i| clothing::to_script(lua, i)).transpose()?;
        Ok((worn, info.is_some_and(|i| i.held.is_some())))
    })?)?;
    let c = ctx.clone();
    n.set("set_player_outfit", lua.create_function(move |_, (p, items): (Value, Value)| {
        let (sh, res) = c()?;
        let items = clothing::from_script("SixM.SetPlayerOutfit", &items)?;
        let done = sh.world.borrow_mut().dress(player(&p), &res, Some(items));
        Ok(done)
    })?)?;
    let c = ctx.clone();
    n.set("reset_player_outfit", lua.create_function(move |_, p: Value| {
        let (sh, res) = c()?;
        let done = sh.world.borrow_mut().dress(player(&p), &res, None);
        Ok(done)
    })?)?;
    let c = ctx.clone();
    n.set("register_clothing", lua.create_function(move |_, entries: Value| {
        let (sh, res) = c()?;
        let entries = clothing::entries(&entries)?;
        sh.world.borrow_mut().clothing.register(&res, entries);
        Ok(())
    })?)?;

    let c = ctx.clone();
    let log = handle.clone();
    // N.wear(function, ped, prop, slot, drawable, texture): on a player's ped. Drawable -1 takes a prop off, no slot
    // everything scripts put on.
    n.set("wear", lua.create_function(move |_, (function, ped, prop, slot, drawable, texture): (String, Value, bool, Value, Value, Value)| {
        let (sh, res) = c()?;
        let mut w = sh.world.borrow_mut();
        let ped = int(&ped).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
        let Some(id) = w.ped_player(ped) else {
            let known = w.has_script_entity(ped);
            drop(w);
            if known {
                log.log(true, format!("{function}: SixM's server does this to players' peds only (GetPlayerPed); nothing was changed"));
            }
            return Ok(());
        };
        if slot.is_nil() {
            w.dress(Some(id), &res, None);
            return Ok(());
        }
        let model = w.control_of(id).model;
        let worn = w.clothes.get(&id).and_then(|i| i.worn().cloned());
        let new = match (Slot::new(prop, int(&slot).unwrap_or(-1)), worn) {
            (None, _) => Err(Some("there is no such component or prop; nothing was changed".into())),
            (_, None) => Err(Some(format!("player #{id}'s game hasn't said what it wears yet; nothing was changed"))),
            (Some(slot), Some(worn)) => match int(&drawable).unwrap_or(-1) {
                d if prop && d < 0 => Ok(w.clothing.clear(&worn, slot, model)),
                d => w.clothing.wear(&worn, slot, d, int(&texture).unwrap_or(0), model),
            }
            .map(|new| (new != worn).then_some(new)),
        };
        let line = match new {
            Ok(None) | Err(None) => return Ok(()),
            Ok(Some(new)) if new.is_empty() => format!("player #{id} would have nothing left to wear; nothing was changed"),
            Ok(Some(new)) if new.len() > MAX_OUTFIT => format!("player #{id} would wear over {MAX_OUTFIT} items; nothing was changed"),
            Ok(Some(new)) => {
                w.dress(Some(id), &res, Some(new));
                return Ok(());
            }
            Err(Some(line)) => line,
        };
        drop(w);
        log.log(true, format!("{function}: {line}"));
        Ok(())
    })?)?;
    Ok(())
}
