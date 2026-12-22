//! SixM v0.3 (protocol 9): client scripts' voice natives, written from FiveM's public native reference and voice
//! documentation (`MumbleSetVoiceTarget`, `MumbleAddVoiceTargetPlayerByServerId`, `MumbleSetTalkerProximity`,
//! `MumbleSetVolumeOverrideByServerId`, `NetworkIsPlayerTalking`, ...). They change the shared
//! [`sixm_voice::Control`]; the voice engine on the net thread tells the server what it must know (range,
//! channel, listens, targets), and the server decides who hears whom. Players are server IDs, as everywhere in
//! SixM's client scripts.

use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::{script_error as lua_err, ResHandle};

use crate::{player_arg, ClientSide};

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Number(n) => Some(*n),
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse().ok()),
        _ => None,
    }
}

fn target(v: &Value) -> mlua::Result<u8> {
    num(v).filter(|t| t.fract() == 0.0 && (0.0..=30.0).contains(t)).map(|t| t as u8).ok_or_else(|| lua_err("a voice target id is 0 to 30"))
}

fn channel(v: &Value) -> Option<u32> {
    num(v).filter(|c| c.fract() == 0.0 && *c >= 0.0 && *c <= f64::from(u32::MAX)).map(|c| c as u32)
}

pub(crate) fn install(side: &Rc<ClientSide>, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let w = Rc::downgrade(side);
    let res = res.clone();
    n.set("voice", lua.create_function(move |_, (op, a, b): (String, Value, Value)| -> mlua::Result<Value> {
        res.check()?;
        let side = w.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
        let me = side.me.get();
        let player = |v: &Value| -> Option<u8> {
            match player_arg(v) {
                Some(-1) => me,
                Some(id) => u8::try_from(id).ok(),
                None => None,
            }
        };
        let control = side.voice.borrow().clone();
        let mut c = control.lock();
        Ok(match op.as_str() {
            "set_target" => {
                c.target = target(&a)?;
                Value::Nil
            }
            "get_target" => Value::Integer(i64::from(c.target)),
            "clear_target" => {
                c.targets.remove(&target(&a)?);
                Value::Nil
            }
            "add_target_player" => {
                let t = target(&a)?;
                let ok = player(&b).is_some_and(|p| c.add_target_player(t, p));
                Value::Boolean(ok)
            }
            "remove_target_player" => {
                let t = target(&a)?;
                if let (Some(p), Some(spec)) = (player(&b), c.targets.get_mut(&t)) {
                    spec.players.remove(&p);
                }
                Value::Nil
            }
            "add_target_channel" => {
                let t = target(&a)?;
                Value::Boolean(channel(&b).is_some_and(|ch| c.add_target_channel(t, ch)))
            }
            "remove_target_channel" => {
                let t = target(&a)?;
                if let (Some(ch), Some(spec)) = (channel(&b), c.targets.get_mut(&t)) {
                    spec.channels.remove(&ch);
                }
                Value::Nil
            }
            "clear_target_players" => {
                if let Some(spec) = c.targets.get_mut(&target(&a)?) {
                    spec.players.clear();
                }
                Value::Nil
            }
            "clear_target_channels" => {
                if let Some(spec) = c.targets.get_mut(&target(&a)?) {
                    spec.channels.clear();
                }
                Value::Nil
            }
            "set_channel" => {
                c.channel = channel(&a).ok_or_else(|| lua_err("a voice channel is a whole number from 0"))?;
                Value::Nil
            }
            "channel_of" => {
                // Only the player's own channel is known here; others read as -1 (unknown).
                if player(&a).is_some() && player(&a) == me { Value::Integer(i64::from(c.channel)) } else { Value::Integer(-1) }
            }
            "listen" => {
                let ch = channel(&a).ok_or_else(|| lua_err("a voice channel is a whole number from 0"))?;
                Value::Boolean(c.listen(ch, !matches!(b, Value::Boolean(false))))
            }
            "is_listening" => Value::Boolean(channel(&a).is_some_and(|ch| c.listen.contains(&ch))),
            "set_range" => {
                c.set_range(num(&a).unwrap_or(f64::NAN) as f32);
                Value::Nil
            }
            "get_range" => Value::Number(f64::from(c.range)),
            "set_output_distance" => {
                c.output_distance = num(&a).filter(|d| d.is_finite() && *d >= 0.0).unwrap_or(0.0) as f32;
                Value::Nil
            }
            "get_output_distance" => Value::Number(f64::from(c.output_distance)),
            "set_volume" => {
                if let Some(p) = player(&a) {
                    c.set_volume(p, num(&b).unwrap_or(-1.0) as f32);
                }
                Value::Nil
            }
            "talking" => Value::Boolean(player(&a).is_some_and(|p| c.talking(p))),
            "connected" => Value::Boolean(c.connected),
            "set_active" => {
                c.active = !matches!(a, Value::Boolean(false) | Value::Nil);
                Value::Nil
            }
            "active" => Value::Boolean(c.active),
            _ => return Err(lua_err(format!("unknown voice call {op}"))),
        })
    })?)?;
    Ok(())
}
