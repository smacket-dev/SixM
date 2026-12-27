//! SixM v0.4 (protocol 35): reading and changing what a ped wears (`SixM.GetPedOutfit` and the others,
//! docs/sixm/clothing.md), and FiveM's clothing functions through the entries a server's owner registers
//! (`SixM.RegisterClothing`). What becomes of it is outfit.rs.

use std::rc::Rc;

use revived_net::proto::outfit::Item;
use revived_net::proto::MAX_OUTFIT;
use sixm_lua_core::clothing::{self, Slot};
use sixm_lua_core::mlua::{self, Lua, Table, Value};

use super::{entity, Ctx};
use crate::host::{Entity, HostError};

impl Ctx {
    /// What a ped wears or is about to, for a change to it.
    fn worn(&self, native: &str, e: Entity) -> mlua::Result<Option<Vec<Item>>> {
        let side = self.get()?;
        let worn = side.clothes.borrow().worn(&**side.host.borrow(), e);
        Ok(match worn {
            Ok(Some(w)) => Some(w),
            Ok(None) => {
                self.note(native, &HostError::failed("what the ped wears hasn't been read yet"));
                None
            }
            Err(e) => {
                self.note(native, &e);
                None
            }
        })
    }

    fn dress(&self, native: &str, e: Entity, items: Option<Vec<Item>>) -> mlua::Result<bool> {
        let side = self.get()?;
        let end = side.clothes.borrow_mut().set(&**side.host.borrow(), e, items, self.res.name());
        if let Err(why) = &end {
            self.note(native, why);
        }
        Ok(end.is_ok())
    }

    /// The same with a list that was changed: it may have become too long, or empty.
    fn change(&self, native: &str, e: Entity, items: Vec<Item>) -> mlua::Result<bool> {
        let why = match items.len() {
            0 => "nothing would be left to wear",
            n if n > MAX_OUTFIT => "a ped wears at most 64 items",
            _ => return self.dress(native, e, Some(items)),
        };
        self.note(native, &HostError::failed(why));
        Ok(false)
    }

    /// The low half of a ped's model, as entries name it. 0: no such ped.
    fn model_of(&self, e: Entity) -> mlua::Result<u32> {
        Ok(self.ent(e)?.map_or(0, |i| i.model as u32))
    }
}

fn whole(v: &Value) -> i64 {
    match v {
        Value::Integer(i) => *i,
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => *n as i64,
        _ => -1,
    }
}

pub(super) fn install(lua: &Lua, n: &Table, cx: &Rc<Ctx>) -> mlua::Result<()> {
    let c = cx.clone();
    n.set("outfit", lua.create_function(move |lua, e: Value| {
        let side = c.get()?;
        let worn = side.clothes.borrow().worn(&**side.host.borrow(), entity(&e));
        match worn {
            Ok(w) => w.map(|w| clothing::to_script(lua, &w)).transpose(),
            Err(e) => {
                c.note("SixM.GetPedOutfit", &e);
                Ok(None)
            }
        }
    })?)?;
    let c = cx.clone();
    n.set("outfit_held", lua.create_function(move |_, e: Value| Ok(c.get()?.clothes.borrow().held(entity(&e))))?)?;
    let c = cx.clone();
    n.set("set_outfit", lua.create_function(move |_, (e, items): (Value, Value)| {
        let items = clothing::from_script("SixM.SetPedOutfit", &items)?;
        c.dress("SixM.SetPedOutfit", entity(&e), Some(items))
    })?)?;
    let c = cx.clone();
    n.set("reset_outfit", lua.create_function(move |_, (native, e): (String, Value)| c.dress(&native, entity(&e), None))?)?;
    let c = cx.clone();
    // N.outfit_item(ped, item, variant, on)
    n.set("outfit_item", lua.create_function(move |_, (e, item, variant, on): (Value, Value, Value, bool)| {
        let native = if on { "SixM.AddPedOutfitItem" } else { "SixM.RemovePedOutfitItem" };
        let item = clothing::item(&item, &variant).map_err(|why| super::lua_err(format!("{native}: {why}")))?;
        let e = entity(&e);
        let Some(mut worn) = c.worn(native, e)? else { return Ok(false) };
        let before = worn.clone();
        if on {
            clothing::put(&mut worn, item);
        } else {
            worn.retain(|[h, _]| *h != item[0]);
        }
        if worn == before {
            return Ok(on); // worn already, or nothing to take off
        }
        c.change(native, e, worn)
    })?)?;

    let c = cx.clone();
    n.set("register_clothing", lua.create_function(move |_, entries: Value| {
        let side = c.get()?;
        let entries = clothing::entries(&entries)?;
        side.clothing.borrow_mut().register(c.res.name(), entries);
        Ok(())
    })?)?;
    let c = cx.clone();
    // N.wear(function, ped, prop, slot, drawable, texture): drawable -1 takes a prop off.
    n.set("wear", lua.create_function(move |_, (native, e, prop, slot, drawable, texture): (String, Value, bool, Value, Value, Value)| {
        let (e, drawable, texture) = (entity(&e), whole(&drawable), if texture.is_nil() { 0 } else { whole(&texture) });
        let Some(slot) = Slot::new(prop, whole(&slot)) else {
            c.note(&native, &HostError::failed("there is no such component or prop"));
            return Ok(());
        };
        let (side, model) = (c.get()?, c.model_of(e)?);
        let Some(worn) = c.worn(&native, e)? else { return Ok(()) };
        let new = if prop && drawable < 0 {
            Ok(side.clothing.borrow().clear(&worn, slot, model))
        } else {
            side.clothing.borrow_mut().wear(&worn, slot, drawable, texture, model)
        };
        match new {
            Ok(new) if new == worn => {}
            Ok(new) => {
                c.change(&native, e, new)?;
            }
            Err(Some(line)) => c.res.log(false, format!("{native}: {line}")),
            Err(None) => {}
        }
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("clear_props", lua.create_function(move |_, (native, e): (String, Value)| {
        let e = entity(&e);
        let (side, model) = (c.get()?, c.model_of(e)?);
        let Some(worn) = c.worn(&native, e)? else { return Ok(()) };
        let new = (0..clothing::PROPS).fold(worn.clone(), |w, p| side.clothing.borrow().clear(&w, Slot::Prop(p), model));
        if new != worn {
            c.change(&native, e, new)?;
        }
        Ok(())
    })?)?;
    let c = cx.clone();
    // N.wears(ped, prop, slot) -> drawable, texture; nothing where no entry fits.
    n.set("wears", lua.create_function(move |_, (e, prop, slot): (Value, bool, Value)| {
        let e = entity(&e);
        let (side, model) = (c.get()?, c.model_of(e)?);
        let worn = side.clothes.borrow().worn(&**side.host.borrow(), e).ok().flatten();
        let found = worn.zip(Slot::new(prop, whole(&slot))).and_then(|(w, s)| side.clothing.borrow().read(&w, s, model));
        Ok((found.map(|(d, _)| d), found.map(|(_, t)| t)))
    })?)?;
    let c = cx.clone();
    // N.clothing_count(ped, prop, slot, drawable or nil)
    n.set("clothing_count", lua.create_function(move |_, (e, prop, slot, drawable): (Value, bool, Value, Value)| {
        let (side, model) = (c.get()?, c.model_of(entity(&e))?);
        let drawable = (!drawable.is_nil()).then(|| whole(&drawable));
        Ok(Slot::new(prop, whole(&slot)).map_or(0, |s| side.clothing.borrow().count(s, drawable, model)))
    })?)?;
    let c = cx.clone();
    n.set("clothing_valid", lua.create_function(move |_, (e, slot, drawable, texture): (Value, Value, Value, Value)| {
        let (side, model) = (c.get()?, c.model_of(entity(&e))?);
        Ok(Slot::new(false, whole(&slot)).is_some_and(|s| side.clothing.borrow().has(s, whole(&drawable), whole(&texture), model)))
    })?)
}
