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

    let c = ctx.clone();
    n.set("nui_cursor", lua.create_function(move |_, ()| {
        let (side, _) = c()?;
        let at = side.host.borrow().cursor_position();
        Ok(at.unwrap_or((0, 0)))
    })?)?;

    dui_natives(&ctx, lua, n)?;

    let c = ctx.clone();
    n.set("nui_loadscreen_ready", lua.create_function(move |_, ()| {
        let (side, res) = c()?;
        let state = side.nui.borrow().loadscreen_ready(res.name());
        Ok(state)
    })?)?;

    let c = ctx;
    n.set("nui_loadscreen_done", lua.create_function(move |_, ()| {
        let (side, _) = c()?;
        side.nui.borrow_mut().shutdown_loadscreen();
        Ok(())
    })?)?;
    Ok(())
}

/// In-world pages (FiveM's DUI): `dui_*`, wrapped in FiveM's names by client.lua. A page a script can't have is
/// logged and gives 0, so a script made for FiveM goes on without its screen.
fn dui_natives(ctx: &(impl Fn() -> mlua::Result<(Rc<ClientSide>, ResHandle)> + Clone + 'static), lua: &Lua, n: &Table) -> mlua::Result<()> {
    use sixm_nui::{Button, Mouse};
    fn id(v: i64) -> u32 {
        u32::try_from(v).unwrap_or(0)
    }
    /// A pixel position or wheel step from a script's number.
    fn px(v: f64) -> i32 {
        if v.is_finite() { v as i32 } else { 0 }
    }

    let c = ctx.clone();
    n.set("dui_create", lua.create_function(move |_, (url, width, height): (String, f64, f64)| {
        let (side, res) = c()?;
        let made = side.nui.borrow_mut().dui_create(res.name(), &url, px(width).max(0) as u32, px(height).max(0) as u32);
        Ok(made.unwrap_or_else(|why| {
            res.log(false, format!("CreateDui: {why}"));
            0
        }))
    })?)?;

    let c = ctx.clone();
    n.set("dui_set_url", lua.create_function(move |_, (dui, url): (i64, String)| {
        let (side, res) = c()?;
        let set = side.nui.borrow_mut().dui_set_url(res.name(), id(dui), &url);
        if let Err(why) = set {
            res.log(false, format!("SetDuiUrl: {why}"));
        }
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("dui_destroy", lua.create_function(move |_, dui: i64| {
        let (side, res) = c()?;
        side.nui.borrow_mut().dui_destroy(res.name(), id(dui));
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("dui_available", lua.create_function(move |_, dui: i64| {
        let (side, res) = c()?;
        let ready = side.nui.borrow().dui_available(res.name(), id(dui));
        Ok(ready)
    })?)?;

    let c = ctx.clone();
    n.set("dui_handle", lua.create_function(move |_, dui: i64| {
        let (side, res) = c()?;
        let handle = side.nui.borrow().dui_handle(res.name(), id(dui));
        Ok(handle.unwrap_or_default())
    })?)?;

    let c = ctx.clone();
    n.set("dui_send", lua.create_function(move |_, (dui, text): (i64, mlua::LuaString)| {
        let (side, res) = c()?;
        let json = check_json(&text.as_bytes(), "SendDuiMessage")?;
        side.nui.borrow_mut().dui_post(res.name(), id(dui), json);
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("dui_mouse", lua.create_function(move |_, (dui, what, a, b): (i64, String, Value, Value)| {
        let (side, res) = c()?;
        let num = |v: &Value| px(v.as_f64().or(v.as_i64().map(|i| i as f64)).unwrap_or(0.0));
        let button = || match &a {
            Value::String(s) => match s.to_string_lossy().to_ascii_lowercase().as_str() {
                "left" => Ok(Button::Left),
                "middle" => Ok(Button::Middle),
                "right" => Ok(Button::Right),
                other => Err(lua_err(format!("SendDuiMouse: expected 'left', 'middle' or 'right', got '{other}'"))),
            },
            _ => Err(lua_err("SendDuiMouse: expected 'left', 'middle' or 'right'")),
        };
        let input = match what.as_str() {
            "move" => Mouse::Move { x: num(&a), y: num(&b) },
            "down" => Mouse::Down(button()?),
            "up" => Mouse::Up(button()?),
            _ => Mouse::Wheel { dy: num(&a).clamp(-32_768, 32_767), dx: num(&b).clamp(-32_768, 32_767) },
        };
        side.nui.borrow_mut().dui_mouse(res.name(), id(dui), input);
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("txd_create", lua.create_function(move |_, name: String| {
        let (side, res) = c()?;
        let made = side.nui.borrow_mut().create_txd(res.name(), &name);
        Ok(made.unwrap_or_else(|why| {
            res.log(false, format!("CreateRuntimeTxd: {why}"));
            0
        }))
    })?)?;

    let c = ctx.clone();
    n.set("txd_has", lua.create_function(move |_, name: String| {
        let (side, _) = c()?;
        let has = side.nui.borrow().has_txd(&name);
        Ok(has)
    })?)?;

    let c = ctx.clone();
    n.set("dui_texture", lua.create_function(move |_, (txd, name, handle): (i64, String, String)| {
        let (side, res) = c()?;
        let made = side.nui.borrow_mut().create_dui_texture(res.name(), id(txd), &name, &handle);
        Ok(match made {
            Ok(()) => txd,
            Err(why) => {
                res.log(false, format!("CreateRuntimeTextureFromDuiHandle: {why}"));
                0
            }
        })
    })?)?;

    let c = ctx.clone();
    n.set("texture_replace_note", lua.create_function(move |_, native: String| {
        let (side, res) = c()?;
        if side.nui.borrow_mut().first_time(format!("replace:{}", res.name())) {
            res.log(false, format!("{native}: the game's own textures can't be replaced in GTA VI yet; draw the page with DrawSpritePoly instead"));
        }
        Ok(())
    })?)?;
    Ok(())
}
