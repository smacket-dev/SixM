//! SixM v0.3 (protocol 9): client scripts' voice natives, written from FiveM's public native reference and voice
//! documentation (`MumbleSetVoiceTarget`, `MumbleAddVoiceTargetPlayerByServerId`, `MumbleSetTalkerProximity`,
//! `MumbleSetVolumeOverrideByServerId`, `NetworkIsPlayerTalking`, ...). They change the shared
//! [`sixm_voice::Control`]; the voice engine on the net thread tells the server what it must know (range,
//! channel, listens, targets), and the server decides who hears whom. Players are server IDs, as everywhere in
//! SixM's client scripts.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::{script_error as lua_err, ResHandle};

use sixm_voice::submix::Param;

use crate::game::hash_key;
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
    submixes(side, res, lua, n)?;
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

/// The effect parameters by the hash of the names FiveM's voice documentation gives them.
fn param(hash: &Value) -> Option<Param> {
    const NAMES: [(&str, Param); 9] = [
        ("enabled", Param::Enabled),
        ("default", Param::Default),
        ("freq_low", Param::Low),
        ("freq_hi", Param::High),
        ("fudge", Param::Fudge),
        ("rm_mod_freq", Param::ModFreq),
        ("rm_mix", Param::ModMix),
        ("o_freq_lo", Param::OutLow),
        ("o_freq_hi", Param::OutHigh),
    ];
    let hash = num(hash).filter(|h| h.fract() == 0.0)? as i64 as u32;
    NAMES.iter().find(|(name, _)| hash_key(name.as_bytes()) as u32 == hash).map(|(_, p)| *p)
}

/// SixM v0.4: audio submixes ([`sixm_voice::submix`]), for the voices of players.
fn submixes(side: &Rc<ClientSide>, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let w = Rc::downgrade(side);
    let res = res.clone();
    let said = RefCell::new(BTreeSet::new());
    n.set("submix", lua.create_function(move |_, (op, native, id, a, b, v): (String, String, Value, Value, Value, Value)| -> mlua::Result<i32> {
        res.check()?;
        let side = w.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
        let whole = |v: &Value| num(v).filter(|x| x.fract() == 0.0 && (-1.0..=f64::from(i32::MAX)).contains(x)).map(|x| x as i32);
        let slot = |v: &Value| whole(v).and_then(|x| usize::try_from(x).ok()).unwrap_or(usize::MAX);
        let control = side.voice.borrow().clone();
        let mut c = control.lock();
        let s = &mut c.submixes;
        let sm = whole(&id).unwrap_or(i32::MAX);
        let done = match op.as_str() {
            "create" => {
                let name = match &id {
                    Value::String(s) => s.to_string_lossy().chars().take(64).collect::<String>(),
                    _ => return Err(lua_err("CreateAudioSubmix: the name must be a string")),
                };
                match s.create(&name, res.name()) {
                    Some(id) => return Ok(id),
                    None => Err("there are too many submixes (16 a resource, 64 in all)"),
                }
            }
            "radio" => s.radio(sm, slot(&a)),
            "param" => match param(&b) {
                Some(p) => s.param(sm, slot(&a), p, num(&v).unwrap_or(f64::NAN) as f32),
                None => Err("the radio effect has no such parameter"),
            },
            "connect" => s.connect(sm, whole(&a).unwrap_or(i32::MAX)),
            "volumes" => {
                let ear = |v: &Value| num(v).unwrap_or(1.0) as f32;
                s.volumes(sm, slot(&a), [ear(&b), ear(&v)])
            }
            "player" | "everyone" => {
                let known = if op == "everyone" {
                    s.set_everyone(sm, res.name())
                } else {
                    // -1 is no player here: it would be the local one, whose voice this game never plays.
                    match player_arg(&a).and_then(|p| u8::try_from(p).ok()) {
                        Some(p) => s.set_player(p, sm, res.name()),
                        None => return Ok(-1),
                    }
                };
                match s.get(sm) {
                    _ if !known => Err("there is no such submix"),
                    Some(x) if x.outputs.is_empty() => Err("the submix has no output, so nobody will hear it: AddAudioSubmixOutput(submix, 0) connects it to the speakers"),
                    _ => Ok(()),
                }
            }
            _ => return Err(lua_err(format!("unknown submix call {op}"))),
        };
        drop(c);
        if let Err(why) = done {
            if said.borrow_mut().insert((native.clone(), why)) {
                res.log(false, format!("{native}: {why} (logged once)"));
            }
            return Ok(-1);
        }
        Ok(0)
    })?)?;
    Ok(())
}
