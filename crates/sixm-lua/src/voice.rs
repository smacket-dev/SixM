//! SixM v0.3 (protocol 9): server scripts' voice natives, written from FiveM's public voice documentation
//! (docs.fivem.net "Voice": `CreateVoiceChannel`, `AddPlayerToVoiceChannel`, muted and deaf members) and the
//! native reference (`MumbleSetPlayerMuted`, `MumbleIsPlayerMuted`, `MumbleCreateChannel`). The server owns the
//! channels; scripts reach them through [`VoiceHost`], which the host sets with
//! [`crate::LuaRuntime::set_voice_host`]. Without one, every call fails softly (65535, false, nil).

use std::rc::Weak;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::{script_error as lua_err, ResHandle};

use crate::ServerSide;

/// What the server does for voice natives.
pub trait VoiceHost {
    /// `CreateVoiceChannel(mode, maxDistance)`: the channel id, or 65535.
    fn create(&self, mode: i64, max_distance: f32) -> u16;
    fn delete(&self, channel: u16) -> bool;
    fn add(&self, channel: u16, player: u8) -> bool;
    fn remove(&self, channel: u16, player: u8) -> bool;
    fn set_member(&self, channel: u16, player: u8, muted: Option<bool>, deaf: Option<bool>) -> bool;
    fn set_player_muted(&self, player: u8, muted: bool) -> bool;
    fn player_muted(&self, player: u8) -> Option<bool>;
}

fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        Value::Number(n) if n.fract() == 0.0 => Some(*n as i64),
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse().ok()),
        _ => None,
    }
}

fn channel(v: &Value) -> Option<u16> {
    int(v).and_then(|i| u16::try_from(i).ok())
}

fn player(v: &Value) -> Option<u8> {
    int(v).and_then(|i| u8::try_from(i).ok()).filter(|p| *p != 0)
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Boolean(false))
}

pub(crate) fn install(n: &Table, lua: &Lua, side: Weak<ServerSide>, res: &ResHandle) -> mlua::Result<()> {
    let me = res.clone();
    let host = move || -> mlua::Result<Option<std::rc::Rc<dyn VoiceHost>>> {
        me.check()?;
        let side = side.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
        let h = side.voice.borrow().clone();
        Ok(h)
    };
    let h = host.clone();
    n.set("voice_create", lua.create_function(move |_, (mode, dist): (Value, Option<f64>)| {
        let Some(host) = h()? else { return Ok(65535i64) };
        let Some(mode) = int(&mode).filter(|m| (0..=3).contains(m)) else { return Err(lua_err("CreateVoiceChannel: mode must be 0 (non-spatial), 1 (spatial), 2 (custom) or 3 (temporary)")) };
        Ok(i64::from(host.create(mode, dist.unwrap_or(0.0) as f32)))
    })?)?;
    let h = host.clone();
    n.set("voice_delete", lua.create_function(move |_, ch: Value| {
        Ok(match (h()?, channel(&ch)) {
            (Some(host), Some(ch)) => host.delete(ch),
            _ => false,
        })
    })?)?;
    let h = host.clone();
    n.set("voice_add", lua.create_function(move |_, (ch, p): (Value, Value)| {
        Ok(match (h()?, channel(&ch), player(&p)) {
            (Some(host), Some(ch), Some(p)) => host.add(ch, p),
            _ => false,
        })
    })?)?;
    let h = host.clone();
    n.set("voice_remove", lua.create_function(move |_, (ch, p): (Value, Value)| {
        Ok(match (h()?, channel(&ch), player(&p)) {
            (Some(host), Some(ch), Some(p)) => host.remove(ch, p),
            _ => false,
        })
    })?)?;
    let h = host.clone();
    n.set("voice_member", lua.create_function(move |_, (ch, p, what, on): (Value, Value, String, Value)| {
        let on = truthy(&on);
        let (muted, deaf) = if what == "deaf" { (None, Some(on)) } else { (Some(on), None) };
        Ok(match (h()?, channel(&ch), player(&p)) {
            (Some(host), Some(ch), Some(p)) => host.set_member(ch, p, muted, deaf),
            _ => false,
        })
    })?)?;
    let h = host.clone();
    n.set("voice_mute", lua.create_function(move |_, (p, on): (Value, Value)| {
        Ok(match (h()?, player(&p)) {
            (Some(host), Some(p)) => host.set_player_muted(p, truthy(&on)),
            _ => false,
        })
    })?)?;
    let h = host;
    n.set("voice_muted", lua.create_function(move |_, p: Value| {
        Ok(match (h()?, player(&p)) {
            (Some(host), Some(p)) => host.player_muted(p).unwrap_or(false),
            _ => false,
        })
    })?)?;
    Ok(())
}
