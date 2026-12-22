//! SixM v0.5: the browser UI natives (FiveM's NUI): `SendNUIMessage`, `RegisterNUICallback`, `SetNuiFocus`
//! and the loading screen's. The state is a [`sixm_nui::Nui`] the game client drives (see that crate).
//!
//! Callbacks reach scripts as the event `__cfx_nui:<name>` in the resource the page belongs to, with the
//! request's JSON text and its id; the client prelude turns those into FiveM's `(data, cb)` handler arguments
//! (client.lua, and prelude.js for JavaScript), and `cb(result)` answers through `nui_reply`.

use std::rc::Rc;

use sixm_lua_core::json::{decode_with, encode_with, JsonLimits};
use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::{script_error as lua_err, ResHandle};

use crate::ClientSide;

/// Limits of a message to or from a page.
pub const NUI_JSON: JsonLimits = JsonLimits { bytes: sixm_nui::MAX_MESSAGE, entries: 65_536 };

/// The event name a callback arrives as.
pub const CALLBACK_EVENT_PREFIX: &str = "__cfx_nui:";

fn check_json(text: &[u8], what: &str) -> mlua::Result<String> {
    if text.len() > sixm_nui::MAX_MESSAGE {
        return Err(lua_err(format!("{what}: the message takes {} bytes; at most {} can go", text.len(), sixm_nui::MAX_MESSAGE)));
    }
    serde_json::from_slice::<serde_json::Value>(text).map_err(|_| lua_err(format!("{what}: expected JSON text")))?;
    String::from_utf8(text.to_vec()).map_err(|_| lua_err(format!("{what}: expected UTF-8 JSON text")))
}

pub(crate) fn natives(side: &Rc<ClientSide>, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
    sixm_lua_core::json::install(lua)?;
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
    n.set("nui_send", lua.create_function(move |lua, msg: Value| {
        let (side, res) = c()?;
        let json = encode_with(lua, msg, NUI_JSON).map_err(|e| lua_err(format!("SendNUIMessage: {e}")))?;
        let json = String::from_utf8(json).map_err(|_| lua_err("SendNUIMessage: strings must be UTF-8"))?;
        let sent = side.nui.borrow_mut().post(res.name(), json);
        Ok(sent)
    })?)?;

    let c = ctx.clone();
    n.set("nui_send_raw", lua.create_function(move |_, (what, text): (String, mlua::LuaString)| {
        let (side, res) = c()?;
        let json = check_json(&text.as_bytes(), &what)?;
        let mut nui = side.nui.borrow_mut();
        let sent = if what == "SendLoadingScreenMessage" { nui.post_loadscreen(res.name(), json) } else { nui.post(res.name(), json) };
        Ok(sent)
    })?)?;

    let c = ctx.clone();
    n.set("nui_register", lua.create_function(move |_, name: String| {
        let (side, res) = c()?;
        if name.is_empty() || name.len() > sixm_nui::route::MAX_CALLBACK_NAME {
            return Err(lua_err(format!("RegisterNUICallback: a callback name takes 1 to {} bytes", sixm_nui::route::MAX_CALLBACK_NAME)));
        }
        side.nui.borrow_mut().register_callback(res.name(), &name);
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("nui_decode", lua.create_function(move |lua, body: mlua::LuaString| {
        c()?;
        let b = body.as_bytes();
        if b.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Table(lua.create_table()?));
        }
        // A body that isn't JSON (a form post, say) comes as its text, as a browser sent it.
        match decode_with(lua, &b, NUI_JSON) {
            Ok(v) => Ok(v),
            Err(_) => Ok(Value::String(body)),
        }
    })?)?;

    let c = ctx.clone();
    n.set("nui_reply", lua.create_function(move |lua, (request, result): (i64, Value)| {
        let (side, res) = c()?;
        let json = match result {
            Value::Nil => b"{}".to_vec(),
            v => encode_with(lua, v, NUI_JSON).map_err(|e| lua_err(format!("NUI callback answer: {e}")))?,
        };
        let done = u64::try_from(request).is_ok_and(|r| side.nui.borrow_mut().reply(res.name(), r, json));
        Ok(done)
    })?)?;

    let c = ctx.clone();
    n.set("nui_reply_raw", lua.create_function(move |_, (request, text): (i64, mlua::LuaString)| {
        let (side, res) = c()?;
        let json = check_json(&text.as_bytes(), "NUI callback answer")?;
        let done = u64::try_from(request).is_ok_and(|r| side.nui.borrow_mut().reply(res.name(), r, json.into_bytes()));
        Ok(done)
    })?)?;

    let c = ctx.clone();
    n.set("nui_focus", lua.create_function(move |_, (focus, cursor): (bool, bool)| {
        let (side, res) = c()?;
        side.nui.borrow_mut().set_focus(res.name(), focus, cursor);
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("nui_keep_input", lua.create_function(move |_, keep: bool| {
        let (side, res) = c()?;
        side.nui.borrow_mut().set_keep_input(res.name(), keep);
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("nui_focused", lua.create_function(move |_, ()| {
        let (side, _) = c()?;
        let focused = side.nui.borrow().is_focused();
        Ok(focused)
    })?)?;

    let c = ctx.clone();
    n.set("nui_keeping_input", lua.create_function(move |_, ()| {
        let (side, _) = c()?;
        let keep = side.nui.borrow().focus().keep_input;
        Ok(keep)
    })?)?;

    let c = ctx;
    n.set("nui_loadscreen_done", lua.create_function(move |_, ()| {
        let (side, _) = c()?;
        side.nui.borrow_mut().shutdown_loadscreen();
        Ok(())
    })?)?;
    Ok(())
}
