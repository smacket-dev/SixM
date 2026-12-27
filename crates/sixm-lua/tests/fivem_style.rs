//! Scripts in common FiveM style: vectors, quaternions, tables in state bags and function callbacks, in Lua and
//! between Lua and JavaScript (`dotnet.rs` has the same for C#). Written from FiveM's public documentation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use sixm_lua::{Limits, LuaRuntime, WorldOp};
use sixm_resources::Manager;

/// A fresh resources folder. Each resource is (name, [(file, text)]); `fxmanifest.lua` is
/// written from `manifest_extra`, listing every other file as a server script.
/// (name, extra manifest lines, [(file, text)]).
type Spec<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

fn folder(resources: &[Spec]) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("sixm-lua-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, extra, files) in resources {
        let rdir = dir.join(name);
        std::fs::create_dir_all(&rdir).unwrap();
        let mut manifest = String::from("fx_version 'cerulean'\ngame 'gta6'\n");
        manifest.push_str(extra);
        manifest.push('\n');
        if !files.is_empty() && !extra.contains("server_script") {
            let list: Vec<String> = files.iter().map(|(f, _)| format!("'{f}'")).collect();
            manifest.push_str(&format!("server_scripts {{ {} }}\n", list.join(", ")));
        }
        std::fs::write(rdir.join("fxmanifest.lua"), manifest).unwrap();
        for (f, text) in *files {
            let p = rdir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
    }
    dir
}

fn manager(dir: &Path, limits: Limits) -> Manager<LuaRuntime> {
    let m = Manager::new(dir, LuaRuntime::new(dir, limits));
    assert!(m.discovery().errors().next().is_none(), "{:?}", m.discovery().diagnostics);
    m
}

fn ensure(m: &mut Manager<LuaRuntime>, name: &str) {
    let o = m.run_line(&format!("ensure {name}")).unwrap().unwrap();
    assert!(o.ok(), "{:?}", o.events);
}

/// Log lines as "resource: text" (errors as "resource: ERROR text").
fn log(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    m.runtime_mut()
        .take_log()
        .into_iter()
        .map(|l| format!("{}: {}{}", l.resource, if l.error { "ERROR " } else { "" }, l.text))
        .collect()
}

fn fast() -> Limits {
    Limits { call: Duration::from_millis(50), start: Duration::from_millis(100), ..Limits::default() }
}

/// For scripts that do thousands of calls at once, on a slow machine too.
fn patient() -> Limits {
    Limits { call: Duration::from_secs(20), start: Duration::from_secs(20), ..Limits::default() }
}

/// Runs one Lua resource and returns what it printed.
fn lua(code: &str) -> Vec<String> {
    let dir = folder(&[("t", "", &[("main.lua", code)])]);
    let mut m = manager(&dir, fast());
    ensure(&mut m, "t");
    m.runtime_mut().take_log().into_iter().map(|l| l.text).collect()
}

#[test]
fn the_length_of_a_vector_difference_is_the_distance() {
    assert_eq!(
        lua(r#"
            local a, b = vector3(1.0, 2.0, 3.0), vector3(4.0, 6.0, 3.0)
            print(#(a - b), #(a - b) < 5.1, #(a.xy - b.xy), #vector2(3, 4), #vector4(2, 2, 2, 2))
            print(vector_length(a - b), #vector3(0, 0, 0))
        "#),
        ["5.0\ttrue\t5.0\t5.0\t4.0", "5.0\t0.0"]
    );
}

#[test]
fn vectors_unpack_and_name_their_type() {
    assert_eq!(
        lua(r#"
            local v = vector4(1, 2, 3, 90)
            print(table.unpack(v))
            print(table.unpack(vector3(7, 8, 9)))
            print(table.unpack(v, 2, 3))
            print(table.unpack({ 1, 2 }), select('#', table.unpack({ 1, nil, 3 }, 1, 3)))
            print(type(vector2(1, 2)), type(vector3(1, 2, 3)), type(v), type(quat(1, 0, 0, 0)), type({}), type(1), type(nil))
            for i, c in ipairs(vector3(4, 5, 6)) do print(i, c) end
        "#),
        ["1.0\t2.0\t3.0\t90.0", "7.0\t8.0\t9.0", "2.0\t3.0", "1\t3", "vector2\tvector3\tvector4\tquat\ttable\tnumber\tnil", "1\t4.0", "2\t5.0", "3\t6.0"]
    );
}

#[test]
fn vectors_swizzle_and_build_from_other_vectors() {
    assert_eq!(
        lua(r#"
            local v = vector4(1, 2, 3, 4)
            print(v.xyz, v.yx, v.wzyx, v.xx)
            print(vector4(v.xyz, 90.0), vector3(vector2(1, 2), 3), vec(1, 2), vec(1, 2, 3), vec(v.xyz, 5))
            print(v.q, v.xyzwx, vector2(1, 2).z, vector2(1, 2).xyz, v[1], v[4], v[5])
            print(pcall(vector3, 1, 2))
            print(pcall(vector3, 1, 2, 3, 4))
            print(pcall(vector3, 1, 2, 'north'))
        "#),
        [
            "vector3(1.0, 2.0, 3.0)\tvector2(2.0, 1.0)\tvector4(4.0, 3.0, 2.0, 1.0)\tvector2(1.0, 1.0)",
            "vector4(1.0, 2.0, 3.0, 90.0)\tvector3(1.0, 2.0, 3.0)\tvector2(1.0, 2.0)\tvector3(1.0, 2.0, 3.0)\tvector4(1.0, 2.0, 3.0, 5.0)",
            "nil\tnil\tnil\tnil\t1.0\t4.0\tnil",
            "false\tvector3 needs 3 numbers",
            "false\tvector3 needs 3 numbers",
            "false\tvector3 needs 3 numbers",
        ]
    );
}

#[test]
fn vector_arithmetic_and_products() {
    assert_eq!(
        lua(r#"
            local a, b = vector3(1, 2, 3), vector3(4, 5, 6)
            print(a + b, b - a, a * b, a * 2, 2 * a, b / 2, -a, a + 1)
            print(a == vector3(1, 2, 3), a == b, a ~= b, a == vector2(1, 2))
            print(dot(a, b), cross(vector3(1, 0, 0), vector3(0, 1, 0)), norm(vector3(0, 3, 4)), cross(vector2(1, 0), vector2(0, 1)))
            print(b // 4, b % 4, norm(vector3(0, 0, 0)))
            local ok, err = pcall(function() return a - vector2(1, 2) end)
            print(ok, (tostring(err):gsub('^.-:%d+: ', '')))
        "#),
        [
            "vector3(5.0, 7.0, 9.0)\tvector3(3.0, 3.0, 3.0)\tvector3(4.0, 10.0, 18.0)\tvector3(2.0, 4.0, 6.0)\tvector3(2.0, 4.0, 6.0)\tvector3(2.0, 2.5, 3.0)\tvector3(-1.0, -2.0, -3.0)\tvector3(2.0, 3.0, 4.0)",
            "true\tfalse\ttrue\tfalse",
            "32.0\tvector3(0.0, 0.0, 1.0)\tvector3(0.0, 0.6, 0.8)\t1.0",
            "vector3(1.0, 1.0, 1.0)\tvector3(0.0, 1.0, 2.0)\tvector3(0.0, 0.0, 0.0)",
            "false\tarithmetic between vector3 and vector2",
        ]
    );
}

#[test]
fn quaternions_rotate_vectors_and_combine() {
    assert_eq!(
        lua(r#"
            local function r(v) return ('%.3f %.3f %.3f'):format(v.x + 0.0, v.y + 0.0, v.z + 0.0) end
            local q = quat(90.0, vector3(0, 0, 1))
            print(math.abs(q.w - q.z) < 1e-12, q.x, q.y, ('%.3f'):format(#q))
            print(r(q * vector3(1, 0, 0) + vector3(1e-9, 0, 0)))
            print(r(q * q * vector3(1, 0, 0) + vector3(0, 1e-9, 0)))
            local p = quat(1, 2, 3, 4)
            print(p.w, p.x, p.y, p.z, p == quat(table.unpack(p)), p == q, norm(quat(2, 0, 0, 0)))
            print(p, dot(p, p))
        "#),
        [
            "true\t0.0\t0.0\t1.000",
            "0.000 1.000 0.000",
            "-1.000 0.000 0.000",
            "1.0\t2.0\t3.0\t4.0\ttrue\tfalse\tquat(1.0, 0.0, 0.0, 0.0)",
            "quat(1.0, 2.0, 3.0, 4.0)\t30.0",
        ]
    );
}

#[test]
fn a_vector_stands_for_coordinates_in_natives() {
    let dir = folder(&[("t", "", &[("main.lua", r#"
        local spawn = vector4(1.0, 2.0, 3.0, 90.0)
        CreateVehicle(0xB779A091, spawn.xyz, spawn.w, true, false)
        CreateVehicle(0xB779A091, spawn, true, false)
        CreateVehicle(0xB779A091, spawn.x, spawn.y, spawn.z, spawn.w, true, false)
        CreatePed(4, 0xB779A091, { x = 1.0, y = 2.0, z = 3.0 }, 90.0, true, false)
    "#)])]);
    let mut m = manager(&dir, fast());
    ensure(&mut m, "t");
    assert_eq!(log(&mut m), Vec::<String>::new());
    let made: Vec<_> = m.runtime_mut().take_world_ops().into_iter().map(|op| match op {
        WorldOp::Create { pos, heading, .. } => (pos, heading),
        other => panic!("{other:?}"),
    }).collect();
    assert_eq!(made, [([1.0, 2.0, 3.0], 90.0); 4]);
}

/// Starts these resources in order: (name, file, code).
fn started(resources: &[(&str, &str, &str)]) -> Manager<LuaRuntime> {
    started_with(fast(), resources)
}

fn started_with(limits: Limits, resources: &[(&str, &str, &str)]) -> Manager<LuaRuntime> {
    let files: Vec<[(&str, &str); 1]> = resources.iter().map(|(_, file, code)| [(*file, *code)]).collect();
    let specs: Vec<Spec> = resources.iter().zip(&files).map(|((name, ..), f)| (*name, "", &f[..])).collect();
    let dir = folder(&specs);
    let mut m = manager(&dir, limits);
    for (name, ..) in resources {
        ensure(&mut m, name);
    }
    m
}

#[test]
fn vectors_stay_vectors_between_resources_and_languages() {
    let mut m = started(&[
        ("lua", "a.lua", r#"
            exports('spot', function() return vector3(1.5, 2, 3), { at = vector4(1, 2, 3, 90), turn = quat(1, 0, 0, 0) } end)
            exports('kind', function(v) return type(v), tostring(v) end)
            AddEventHandler('spot', function(v, t) print('event', type(v), #(v - vector3(1.5, 2, 0)), type(t.at)) end)
        "#),
        ("other", "b.lua", r#"
            local v, t = exports.lua:spot()
            print(type(v), v, type(t.at), type(t.turn), t.turn == quat(1, 0, 0, 0))
            TriggerEvent('spot', v, t)
        "#),
        ("js", "c.js", r#"
            const [v, t] = exports.lua.spot();
            const [x, y, z] = v;
            console.log(Array.isArray(v), x, y, z, v.x, v[2], v.length, JSON.stringify(v), t.at.w, t.turn.w);
            console.log(exports.lua.kind(v), exports.lua.kind(t.at), exports.lua.kind(t.turn));
            console.log(exports.lua.kind([1, 2, 3])[0], exports.lua.kind(v.map((c) => c * 2))[0]);
            v.x = 9;
            console.log(exports.lua.kind(v)[1]);
            emit('spot', t.at.slice(0, 3).length === 3 ? v : null, t);
        "#),
    ]);
    assert_eq!(
        log(&mut m),
        [
            "other: vector3\tvector3(1.5, 2.0, 3.0)\tvector4\tquat\ttrue",
            "lua: event\tvector3\t3.0\tvector4",
            "js: true 1.5 2 3 1.5 3 3 [1.5,2,3] 90 1",
            r#"js: ["vector3","vector3(1.5, 2.0, 3.0)"] ["vector4","vector4(1.0, 2.0, 3.0, 90.0)"] ["quat","quat(1.0, 0.0, 0.0, 0.0)"]"#,
            "js: table table",
            "js: vector3(9.0, 2.0, 3.0)",
            "lua: event\tvector3\t8.0777472107018\tvector4",
        ]
    );
}

#[test]
fn state_bags_hold_tables_and_vectors_in_lua_and_javascript() {
    let mut m = started(&[
        ("lua", "a.lua", r#"
            GlobalState.shop = { name = 'Ammo', at = vector3(1, 2, 3), items = { 'a', 'b' }, open = true }
            local s = GlobalState.shop
            print(s.name, type(s.at), s.items[2], s.open)
            s.name = 'changed'
            print(GlobalState.shop.name)
            GlobalState.long = ('x'):rep(3000)
            print(#GlobalState.long)
            print(pcall(function() GlobalState.fn = { cb = function() end } end))
            print(pcall(function() GlobalState.big = ('x'):rep(9000) end))
            print(pcall(function() GlobalState.nan = { 0 / 0 } end))
            local deep = {}
            local t = deep
            for _ = 1, 40 do t.t = {} t = t.t end
            print(pcall(function() GlobalState.deep = deep end))
            print(GlobalState.fn, GlobalState.big, GlobalState.nan, GlobalState.deep)
        "#),
        ("js", "b.js", r#"
            const s = GlobalState.shop;
            console.log(s.name, s.at.x, s.items.join('+'), s.open);
            GlobalState.garage = { cars: [{ plate: 'AB', pos: s.at }], count: 1 };
            for (const v of [{ f: () => 1 }, 'x'.repeat(9000), { n: NaN }]) {
                try { GlobalState.bad = v; } catch (e) { console.log(e.message); }
            }
            console.log(GlobalState.bad, GlobalState.garage.cars[0].plate);
        "#),
        ("back", "c.lua", "local g = GlobalState.garage print(g.cars[1].plate, type(g.cars[1].pos), g.count)"),
    ]);
    let out: Vec<String> = log(&mut m).into_iter().map(|l| l.split("main chunk").next().unwrap().replace('\n', " ")).collect();
    assert_eq!(out[..3], ["lua: Ammo\tvector3\tb\ttrue", "lua: Ammo", "lua: 3000"]);
    assert!(out[3].contains("false") && out[3].contains("can't hold functions"), "{out:?}");
    assert!(out[4].contains("false") && out[4].contains("a state bag value may take 8192"), "{out:?}");
    assert!(out[5].contains("false") && out[5].contains("NaN"), "{out:?}");
    assert!(out[6].contains("false") && out[6].contains("nest deeper than 32"), "{out:?}");
    assert_eq!(out[7..9], ["lua: nil\tnil\tnil\tnil", "js: Ammo 1 a+b true"]);
    assert!(out[9].contains("function can't be passed") && out[10].contains("8192") && out[11].contains("NaN"), "{out:?}");
    assert_eq!(out[12..], ["js: undefined AB", "back: AB\tvector3\t1"]);
}

#[test]
fn functions_cross_exports_and_local_events_in_lua_and_javascript() {
    let mut m = started(&[
        ("core", "a.lua", r#"
            local Core = { money = 10 }
            function Core.add(n) Core.money = Core.money + n return Core.money end
            AddEventHandler('core:getObject', function(cb) cb(Core) end)
            exports('getObject', function() return Core end)
            exports('later', function(cb) SetTimeout(100, function() cb('done', vector2(1, 2)) end) end)
            exports('same', function(f) return f end)
        "#),
        ("lua", "b.lua", r#"
            local C
            TriggerEvent('core:getObject', function(obj) C = obj end)
            print('lua', C.money, C.add(5), exports.core:getObject().add(1))
            local function mine() end
            print('same', exports.core:same(mine) == mine)
        "#),
        ("js", "c.js", r#"
            let C;
            emit('core:getObject', (obj) => { C = obj; });
            console.log('js', C.money, C.add(4), exports.core.getObject().add(1));
            exports.core.later((what, v) => console.log('later', what, v.y));
            const mine = () => 1;
            console.log('same', exports.core.same(mine) === mine);
            exports('each', (list, cb) => list.map((x) => cb(x)));
            exports('maker', (n) => (m) => n * m);
            on('js:getObject', (cb) => cb({ hello: (who) => `hi ${who}` }));
        "#),
        ("user", "d.lua", r#"
            local r = exports.js:each({ 1, 2, 3 }, function(x) return x * 2 end)
            print('each', r[1], r[2], r[3])
            print('maker', exports.js:maker(6)(7))
            TriggerEvent('js:getObject', function(o) print(o.hello('there')) end)
            print('err', tostring(select(2, pcall(function() exports.js:each({ 1 }, function() error('boom') end) end))):match('boom'))
        "#),
    ]);
    assert_eq!(
        log(&mut m),
        ["lua: lua\t10\t15\t16", "lua: same\ttrue", "js: js 16 20 21", "js: same true", "user: each\t2\t4\t6", "user: maker\t42", "user: hi there", "user: err\tboom"]
    );
    m.runtime_mut().tick(100);
    assert_eq!(log(&mut m), ["js: later done 2"]);
}

#[test]
fn a_callback_may_wait_and_still_do_its_work() {
    let mut m = started(&[
        ("svc", "a.lua", "exports('run', function(cb) return cb(1) end)"),
        ("lua", "b.lua", "print('got', exports.svc:run(function(n) Wait(50) print('lua waited', n) return n end))"),
        ("js", "c.js", "console.log('got', exports.svc.run(async (n) => { await Wait(50); console.log('js waited', n); return n; }));"),
    ]);
    let got = log(&mut m);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[0].starts_with("lua: got") && got[1].starts_with("js: got"), "{got:?}");
    m.runtime_mut().tick(50);
    let mut out = log(&mut m);
    out.sort();
    assert_eq!(out, ["js: js waited 1", "lua: lua waited\t1"]);
}

#[test]
fn functions_nobody_holds_are_let_go_and_kept_ones_survive_many_calls() {
    let mut m = started_with(patient(), &[
        ("svc", "a.lua", r#"
            local kept
            exports('keep', function(cb) kept = cb end)
            exports('use', function(cb) return cb() end)
            exports('kept', function() return kept() end)
        "#),
        ("lua", "b.lua", r#"
            exports.svc:keep(function() return 'lua kept' end)
            CreateThread(function()
                for i = 1, 20 do
                    for j = 1, 500 do assert(exports.svc:use(function() return j end) == j) end
                    Wait(0)
                end
                print(exports.svc:kept())
            end)
        "#),
        ("js", "c.js", r#"
            let n = 0;
            const t = setTick(() => {
                for (let j = 0; j < 500; j++) if (exports.svc.use(() => j) !== j) throw new Error('wrong');
                if (++n === 20) { clearTick(t); console.log('js done'); }
            });
        "#),
    ]);
    for t in 1..40 {
        m.runtime_mut().tick(t * 20);
    }
    let out = log(&mut m);
    assert!(out.contains(&"js: js done".to_string()), "{out:?}");
    assert!(out.contains(&"lua: lua kept".to_string()), "{out:?}");
    assert_eq!(out.len(), 2, "{out:?}");
}

#[test]
fn held_functions_below_the_limit_survive_short_lived_ones() {
    let mut m = started_with(patient(), &[
        ("svc", "a.lua", r#"
            local kept = {}
            exports('keep', function(cb) kept[#kept + 1] = cb end)
            exports('use', function(cb) return cb() end)
            exports('check', function()
                local lost = 0
                for i = 1, #kept do if not pcall(kept[i]) then lost = lost + 1 end end
                return #kept, lost
            end)
        "#),
        ("lua", "b.lua", r#"
            for i = 1, 3500 do exports.svc:keep(function() return i end) end
            for i = 1, 1500 do exports.svc:use(function() return i end) end
            print(exports.svc:check())
        "#),
    ]);
    assert_eq!(log(&mut m), ["lua: 3500\t0"]);
}

#[test]
fn a_javascript_function_passed_many_times_is_one_reference() {
    let mut m = started_with(patient(), &[
        ("svc", "a.lua", r#"
            local kept = {}
            exports('keep', function(cb) kept[#kept + 1] = cb end)
            exports('check', function() return kept[1](), #kept end)
        "#),
        ("js", "b.js", r#"
            const f = () => 'still here';
            for (let i = 0; i < 5000; i++) exports.svc.keep(f);
            console.log(exports.svc.check().join(' '));
        "#),
    ]);
    assert_eq!(log(&mut m), ["js: still here 5000"]);
}

#[test]
fn functions_still_cannot_go_over_the_network() {
    let mut m = started(&[
        ("lua", "a.lua", "print(pcall(TriggerClientEvent, 'x', 1, function() end))"),
        ("js", "b.js", "try { emitNet('x', 1, { cb: () => 1 }); } catch (e) { console.log(e.message); }"),
    ]);
    let out = log(&mut m);
    assert!(out[0].contains("false") && out[0].contains("function can't be passed"), "{out:?}");
    assert!(out[1].contains("function can't be passed"), "{out:?}");
    assert!(m.runtime_mut().take_client_events().is_empty());
}
