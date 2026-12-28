//! SixM v0.2 (protocol 38): cars' damage, parts, plates and fuel in scripts, for the client's and the server's functions
//! (docs/sixm/vehicles.md "Damage, parts, plates and fuel"). `cars.lua` holds the functions both have:
//! `N.car(native, vehicle)` gives [`table`]'s or nil, `N.car_dents` the dents as text, and `N.car_edit(native, vehicle,
//! what, a, b)` does what [`edits`] makes of it.
//!
//! Scripts see FiveM's units: healths up to 1000, dirt up to 15, fuel in litres.

use mlua::{Lua, Table, Value};
use revived_proto::car::{car_bits, field, valid_parts, Change, Condition, Dents, Edit, Plate, Sheet, DIRT_UNKNOWN, FUEL_UNKNOWN, FULL, MAX_DIRT, MAX_LOCK, PARTS};

use crate::script_error;

/// What a tank counts as holding until a game has said, in decilitres (FiveM's usual `fPetrolTankVolume` is 65.0).
const USUAL_TANK: u16 = 650;

fn tank(c: &Condition) -> f64 {
    f64::from(if c.capacity == 0 { USUAL_TANK } else { c.capacity }) / 10.0
}

fn numbers(mask: u8) -> Vec<u8> {
    (0..PARTS).filter(|i| mask >> i & 1 != 0).collect()
}

/// A car as scripts see it: `SixM.GetVehicleProperties` without its dents.
pub fn table(lua: &Lua, s: &Sheet) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    if let Some(c) = &s.condition {
        t.set("lockStatus", c.lock)?;
        t.set("doorsOpen", numbers(c.doors_open))?;
        t.set("doorsBroken", numbers(c.doors_broken))?;
        t.set("windowsBroken", numbers(c.windows_gone))?;
        t.set("windowsDown", numbers(c.windows_down))?;
        t.set("tyresBurst", numbers(c.tyres))?;
        t.set("tyresCanBurst", c.bits & car_bits::TYRES_PROOF == 0)?;
        t.set("bodyHealth", f64::from(c.body))?;
        t.set("engineHealth", f64::from(c.engine))?;
        t.set("tankHealth", f64::from(c.tank))?;
        if c.dirt != DIRT_UNKNOWN {
            t.set("dirtLevel", f64::from(c.dirt) / 10.0)?;
        }
        if c.fuel != FUEL_UNKNOWN {
            // Its last decimals are only the thousandths it is counted in.
            if c.capacity != 0 {
                t.set("fuelCapacity", tank(c))?;
            }
            t.set("fuelLevel", (f64::from(c.fuel) / f64::from(FULL) * tank(c) * 100.0).round() / 100.0)?;
        }
    }
    if let Some(p) = &s.parts {
        t.set("parts", p.clone())?;
    }
    if let Some(p) = &s.plate {
        t.set("plate", p.text())?;
    }
    Ok(t)
}

fn number(native: &str, v: &Value) -> mlua::Result<f64> {
    let n = match v {
        Value::Integer(i) => *i as f64,
        Value::Number(n) => *n,
        _ => f64::NAN,
    };
    if n.is_finite() { Ok(n) } else { Err(script_error(format!("{native}: expected a number"))) }
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Boolean(false) | Value::Integer(0))
}

/// FiveM's healths go below 0; here a part is broken at 0.
fn health(native: &str, v: &Value) -> mlua::Result<u16> {
    Ok(number(native, v)?.clamp(0.0, f64::from(FULL)).round() as u16)
}

fn dirt(native: &str, v: &Value) -> mlua::Result<u8> {
    Ok((number(native, v)? * 10.0).clamp(0.0, f64::from(MAX_DIRT)).round() as u8)
}

fn fuel(native: &str, v: &Value, c: &Condition) -> mlua::Result<u16> {
    Ok((number(native, v)? / tank(c) * f64::from(FULL)).clamp(0.0, f64::from(FULL)).round() as u16)
}

fn lock(native: &str, v: &Value) -> mlua::Result<u8> {
    let n = number(native, v)?;
    if n.fract() == 0.0 && (0.0..=f64::from(MAX_LOCK)).contains(&n) {
        return Ok(n as u8);
    }
    Err(script_error(format!("{native}: a door lock status is a whole number from 0 to {MAX_LOCK}")))
}

fn mask(native: &str, v: &Value) -> mlua::Result<u8> {
    let Value::Table(t) = v else { return Err(script_error(format!("{native}: expected a list of numbers"))) };
    let mut m = 0;
    for i in t.sequence_values::<Value>() {
        // Another car's door that this one doesn't have.
        m |= part(native, &i?)?.map_or(0, |i| 1 << i);
    }
    Ok(m)
}

/// A door, window or tyre by number; `None`: no car has it.
fn part(native: &str, v: &Value) -> mlua::Result<Option<u8>> {
    let n = number(native, v)?;
    Ok((n.fract() == 0.0 && (0.0..f64::from(PARTS)).contains(&n)).then_some(n as u8))
}

fn plate(native: &str, v: &Value) -> mlua::Result<Plate> {
    match v {
        Value::String(s) => Ok(Plate::new(&s.to_string_lossy())),
        Value::Integer(i) => Ok(Plate::new(&i.to_string())),
        _ => Err(script_error(format!("{native}: expected the plate's text"))),
    }
}

fn parts(native: &str, v: &Value) -> mlua::Result<Vec<u32>> {
    let Value::Table(t) = v else { return Err(script_error(format!("{native}: expected a list of parts"))) };
    let mut out = Vec::new();
    for i in t.sequence_values::<Value>().take(revived_proto::MAX_LOOK + 1) {
        // A hash may come signed, as GetHashKey gives them.
        out.push(match i? {
            Value::Integer(i) => u32::try_from(i).or_else(|_| i32::try_from(i).map(|i| i as u32)).unwrap_or(0),
            _ => 0,
        });
    }
    out.sort_unstable();
    out.dedup();
    if valid_parts(&out) { Ok(out) } else { Err(script_error(format!("{native}: parts are the hashes SixM.GetVehicleParts gives, at most {}", revived_proto::MAX_LOOK))) }
}

fn dents(native: &str, v: &Value) -> mlua::Result<Vec<u8>> {
    let Value::String(s) = v else { return Err(script_error(format!("{native}: dents are text, as SixM.GetVehicleProperties gives them"))) };
    from_text(&s.as_bytes()).filter(|d| Dents::unpack(d).is_ok()).ok_or_else(|| script_error(format!("{native}: these are no vehicle's dents")))
}

/// Everything [`table`] names that `t` has, and `dents`; the rest stays as `now` says.
fn properties(native: &str, t: &Table, now: &Sheet) -> mlua::Result<Vec<Edit>> {
    let mut out = Vec::new();
    let mut c = now.condition.unwrap_or_default();
    let mut fields = 0;
    let mut each = |key: &str, field: u16, f: &mut dyn FnMut(&Value) -> mlua::Result<()>| -> mlua::Result<()> {
        let v: Value = t.raw_get(key)?;
        if !v.is_nil() {
            fields |= field;
            f(&v)?;
        }
        Ok(())
    };
    let name = |key: &str| format!("{native}: {key}");
    each("lockStatus", field::LOCK, &mut |v| Ok(c.lock = lock(&name("lockStatus"), v)?))?;
    each("doorsOpen", field::DOORS_OPEN, &mut |v| Ok(c.doors_open = mask(&name("doorsOpen"), v)?))?;
    each("doorsBroken", field::DOORS_BROKEN, &mut |v| Ok(c.doors_broken = mask(&name("doorsBroken"), v)?))?;
    each("windowsBroken", field::WINDOWS_GONE, &mut |v| Ok(c.windows_gone = mask(&name("windowsBroken"), v)?))?;
    each("windowsDown", field::WINDOWS_DOWN, &mut |v| Ok(c.windows_down = mask(&name("windowsDown"), v)?))?;
    each("tyresBurst", field::TYRES, &mut |v| Ok(c.tyres = mask(&name("tyresBurst"), v)?))?;
    each("tyresCanBurst", field::BITS, &mut |v| Ok(c.bits = c.bits & !car_bits::TYRES_PROOF | if truthy(v) { 0 } else { car_bits::TYRES_PROOF }))?;
    each("bodyHealth", field::BODY, &mut |v| Ok(c.body = health(&name("bodyHealth"), v)?))?;
    each("engineHealth", field::ENGINE, &mut |v| Ok(c.engine = health(&name("engineHealth"), v)?))?;
    each("tankHealth", field::TANK, &mut |v| Ok(c.tank = health(&name("tankHealth"), v)?))?;
    each("dirtLevel", field::DIRT, &mut |v| Ok(c.dirt = dirt(&name("dirtLevel"), v)?))?;
    // Nobody measured this car yet, but one like it.
    each("fuelCapacity", field::CAPACITY, &mut |v| {
        if c.capacity == 0 {
            c.capacity = (number(&name("fuelCapacity"), v)? * 10.0).clamp(0.0, f64::from(u16::MAX)).round() as u16;
        }
        Ok(())
    })?;
    each("fuelLevel", field::FUEL, &mut |v| Ok(c.fuel = fuel(&name("fuelLevel"), v, &c)?))?;
    if fields != 0 {
        out.push(Edit::Change(Change::All(c, fields)));
    }
    let given = |key: &str| t.raw_get::<Value>(key).map(|v| Some(v).filter(|v| !v.is_nil()));
    if let Some(v) = given("parts")? {
        out.push(Edit::Parts(parts(&name("parts"), &v)?));
    }
    if let Some(v) = given("plate")? {
        out.push(Edit::Plate(plate(&name("plate"), &v)?));
    }
    if let Some(v) = given("dents")? {
        out.push(Edit::Dents(dents(&name("dents"), &v)?));
    }
    Ok(out)
}

/// What a script's call does to a car that is as `now` says.
pub fn edits(native: &str, what: &str, a: &Value, b: &Value, now: &Sheet) -> mlua::Result<Vec<Edit>> {
    // A number no car has does nothing, as in FiveM.
    let nth = |f: &dyn Fn(u8) -> Change| Ok(part(native, a)?.map(|i| Edit::Change(f(i))).into_iter().collect());
    let one = |c| Ok(vec![Edit::Change(c)]);
    match what {
        "lock" => one(Change::Lock(lock(native, a)?)),
        "door" => nth(&|i| Change::DoorOpen(i, truthy(b))),
        "door_broken" => nth(&Change::DoorBroken),
        "window" => nth(&|i| Change::WindowDown(i, truthy(b))),
        "window_gone" => nth(&Change::WindowGone),
        "tyre" => nth(&|i| Change::Tyre(i, truthy(b))),
        "tyres_proof" => one(Change::TyresProof(truthy(a))),
        "body" => one(Change::Body(health(native, a)?)),
        "engine" => one(Change::Engine(health(native, a)?)),
        "tank" => one(Change::Tank(health(native, a)?)),
        "dirt" => one(Change::Dirt(dirt(native, a)?)),
        "fuel" => one(Change::Fuel(fuel(native, a, &now.condition.unwrap_or_default())?)),
        "fix" => one(Change::Fix),
        "smooth" => Ok(vec![Edit::Dents(Vec::new())]),
        "plate" => Ok(vec![Edit::Plate(plate(native, a)?)]),
        "parts" => Ok(vec![Edit::Parts(parts(native, a)?)]),
        "all" => match a {
            Value::Table(t) => properties(native, t, now),
            _ => Err(script_error(format!("{native}: expected a table, as SixM.GetVehicleProperties gives"))),
        },
        _ => Err(script_error(format!("{native}: unknown change {what:?}"))),
    }
}

/// The litres a car's tank holds, if known, and 0 for one without.
pub fn capacity(s: &Sheet) -> f64 {
    s.condition.filter(|c| c.fuel != FUEL_UNKNOWN).map_or(0.0, |c| tank(&c))
}

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Dents as text a script can store anywhere (base64).
pub fn to_text(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        (0..4).for_each(|i| out.push(if i <= c.len() { DIGITS[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }));
    }
    out
}

fn from_text(text: &[u8]) -> Option<Vec<u8>> {
    let text = text.strip_suffix(b"==").or_else(|| text.strip_suffix(b"=")).unwrap_or(text);
    if text.len() > revived_proto::car::MAX_DENTS.div_ceil(3) * 4 || text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for c in text.chunks(4) {
        let mut n = 0u32;
        for (i, d) in c.iter().enumerate() {
            n |= (DIGITS.iter().position(|x| x == d)? as u32) << (18 - 6 * i);
        }
        out.extend_from_slice(&n.to_be_bytes()[1..c.len()]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dents_survive_as_text() {
        for n in 0..20u8 {
            let d: Vec<u8> = (0..n).map(|i| i.wrapping_mul(77)).collect();
            assert_eq!(from_text(to_text(&d).as_bytes()), Some(d));
        }
        assert_eq!(to_text(b"SixM!"), "U2l4TSE=");
        for bad in ["a", "ab!d", "ü"] {
            assert_eq!(from_text(bad.as_bytes()), None);
        }
        assert_eq!(from_text(&[b'A'; 100_000]), None);
    }
}
