//! Scripts in common FiveM style: vectors, quaternions, tables in state bags and function callbacks, in Lua and
//! between Lua and JavaScript (`dotnet.rs` has the same for C#). Written from FiveM's public documentation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use revived_proto::netevent::{pack, unpack_event, Arg, FUNC_CALL_EVENT, FUNC_REPLY_EVENT};
use sixm_lua::{ClientEvent, ClientEventTarget, Limits, LuaRuntime, WorldOp};
use sixm_resources::{Manager, Runtime};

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
        ("js", "c.js", "exports.svc.run(async (n) => { await Wait(50); console.log('js waited', n); return n; }).then((n) => console.log('got', n));"),
    ]);
    assert_eq!(log(&mut m), Vec::<String>::new(), "everyone up to the first caller waits");
    m.runtime_mut().tick(50);
    let mut out = log(&mut m);
    out.sort();
    assert_eq!(out, ["js: got 1", "js: js waited 1", "lua: got\t1", "lua: lua waited\t1"]);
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
fn an_event_takes_functions_up_to_its_limit() {
    let mut m = started(&[
        ("lua", "a.lua", "local function f() end print(pcall(TriggerClientEvent, 'x', 1, f, { cb = f }))\n\
            local many = {} for i = 1, 257 do many[i] = function() return i end end print(pcall(TriggerClientEvent, 'x', 1, many))"),
        ("js", "b.js", "emitNet('x', 1, { cb: () => 1 });\n\
            try { emitNet('x', 1, Array.from({ length: 257 }, () => () => 1)); } catch (e) { console.log(e.message); }"),
    ]);
    let out = log(&mut m);
    assert_eq!(out[0], "lua: true");
    assert!(out[1].contains("false") && out[1].contains("256"), "{out:?}");
    assert!(out[2].contains("256"), "{out:?}");
    assert_eq!(m.runtime_mut().take_client_events().len(), 2);
}

#[test]
fn threads_await_promises_and_timeouts_are_cleared() {
    let mut m = started(&[
        ("lua", "a.lua", r#"
            local kept = SetTimeout(50, function() print('kept') end)
            local gone = Citizen.SetTimeout(50, function() print('never') end)
            ClearTimeout(gone)
            ClearTimeout(gone)
            ClearTimeout(123456)
            Citizen.ClearTimeout(nil)
            assert(kept ~= gone and type(kept) == 'number')
            CreateThread(function()
                local p = promise.new()
                SetTimeout(20, function() p:resolve({ cash = 5 }) p:resolve('twice') p:reject('no') end)
                print('cash', Citizen.Await(p).cash, 'again', Citizen.Await(p).cash)
                local bad = promise.new()
                SetTimeout(10, function() bad:reject('no money') end)
                print('failed', pcall(Citizen.Await, bad))
                local chain = promise.new()
                chain:resolve(2)
                print('chain', Citizen.Await(chain:next(function(n) return n * 2 end):next(function(n) error('x' .. n, 0) end):next(nil, function(e) return e end)))
                local function later(ms, v) local q = promise.new() SetTimeout(ms, function() q:resolve(v) end) return q end
                local all = Citizen.Await(promise.all({ later(20, 'a'), later(5, 'b') }))
                print('all', all[1], all[2], 'first', Citizen.Await(promise.first({ later(20, 'a'), later(5, 'b') })))
                local mapped = Citizen.Await(promise.map({ 1, 2 }, function(n) return later(5, n * 10) end))
                print('map', mapped[1], mapped[2])
            end)
            -- A thread that waits for good costs nothing, and others go on.
            CreateThread(function() Citizen.Await(promise.new()) print('never') end)
            print('not a promise', pcall(Citizen.Await, 5))
        "#),
        ("js", "b.js", r#"
            const t = setTimeout(() => console.log('never'), 10);
            clearTimeout(t);
        "#),
    ]);
    let mut out = log(&mut m);
    for t in 1..=300 {
        m.runtime_mut().tick(t);
        out.extend(log(&mut m));
    }
    assert!(out[0].starts_with("lua: not a promise\tfalse") && out[0].contains("Await needs a promise"), "{out:?}");
    assert_eq!(
        out[1..],
        [
            "lua: cash\t5\tagain\t5",
            "lua: failed\tfalse\tno money",
            "lua: chain\tx4",
            "lua: kept",
            "lua: all\ta\tb\tfirst\tb",
            "lua: map\t10\t20"
        ]
    );
}

#[test]
fn manifest_lines_export_global_functions() {
    let dir = folder(&[
        ("lua", "server_exports { 'add', 'mine', 'late', 'none' }\nexport 'clientOnly'", &[("a.lua", r#"
            function add(a, b) return a + b, GetInvokingResource and 'x' end
            function clientOnly() end
            function mine() return 'global' end
            exports('mine', function() return 'by script' end)
            CreateThread(function() Wait(50) function late() return 'late' end end)
            AddEventHandler('swap', function() function add(a, b) return a * b end end)
        "#)]),
        ("js", "server_export 'greet'", &[("b.js", "function greet(who, cb) { return cb(`hi ${who}`); }")]),
        ("mixed", "server_exports { 'fromLua', 'fromJs' }", &[("a.lua", "function fromLua() return 1 end"), ("b.js", "function fromJs() { return 2; }")]),
        ("user", "", &[("c.lua", r#"
            local function try(f, ...) local r = table.pack(pcall(f, ...)) print(r[1], (tostring(r[2]):gsub('\n.*', ''))) end
            AddEventHandler('go', function()
                try(function() return exports.lua:add(2, 3) end)
                try(function() return exports.lua:mine() end)
                try(function() return exports.lua:late() end)
                try(function() return exports.lua:clientOnly() end)
                try(function() return exports.js:greet('Ari', function(s) return s .. '!' end) end)
                try(function() return exports.mixed:fromLua() + exports.mixed:fromJs() end)
            end)
        "#)]),
    ]);
    let mut m = manager(&dir, fast());
    for r in ["lua", "js", "mixed", "user"] {
        ensure(&mut m, r);
    }
    assert_eq!(
        log(&mut m),
        ["late", "none"].map(|n| format!("lua: the manifest exports {n}, but no script has a global function {n} yet"))
    );
    m.runtime_mut().trigger_event("go", vec![]);
    let out = log(&mut m);
    assert_eq!(out[..2], ["user: true\t5", "user: true\tby script"]);
    assert!(out[2].contains("there is no global function late"), "{out:?}");
    assert!(out[3].contains("No such export clientOnly"), "{out:?}");
    assert_eq!(out[4..], ["user: true\thi Ari!", "user: true\t3"]);
    m.runtime_mut().tick(1);
    m.runtime_mut().tick(60);
    m.runtime_mut().trigger_event("swap", vec![]);
    m.runtime_mut().trigger_event("go", vec![]);
    let out = log(&mut m);
    assert_eq!(out[..3], ["user: true\t6", "user: true\tby script", "user: true\tlate"]);
    // They go with their resource.
    m.run_line("stop lua").unwrap().unwrap();
    m.runtime_mut().trigger_event("go", vec![]);
    assert!(log(&mut m)[0].contains("No such export add"));
}

#[test]
fn a_library_is_loaded_from_another_resource() {
    let dir = folder(&[
        ("lib", "server_script 'own.lua'", &[
            ("own.lua", "exports('version', function() return 3 end)"),
            ("imports.lua", "Lib = { v = exports.lib:version(), who = GetCurrentResourceName() }\nfunction Lib.fail() error('from lib') end"),
            ("more.js", "globalThis.fromLib = GetCurrentResourceName();"),
        ]),
        ("user", "server_scripts { '@lib/imports.lua', '@lib/more.js', 'main.lua', 'main.js' }", &[
            ("main.lua", "print(Lib.v, Lib.who) print(pcall(Lib.fail))"),
            ("main.js", "console.log(fromLib);"),
        ]),
    ]);
    let mut m = manager(&dir, fast());
    ensure(&mut m, "lib");
    ensure(&mut m, "user");
    let out = log(&mut m);
    assert!(out[0] == "user: 3\tuser" && out[1].contains("\tlib/imports.lua:2: from lib") && out[2] == "user: user", "{out:?}");
    // A restart reads the library again.
    std::fs::write(dir.join("lib/imports.lua"), "Lib = { v = 'new', who = 'x', fail = function() end }").unwrap();
    let o = m.run_line("restart user").unwrap().unwrap();
    assert!(o.ok(), "{:?}", o.events);
    assert_eq!(log(&mut m)[0], "user: new\tx");
}

/// A function of another resource that waits holds up the thread that called it, as in FiveM: the caller gets what it
/// returned in the end, or its error.
#[test]
fn calls_into_other_resources_wait_for_the_answer() {
    let bank = r#"
        exports('load', function(id)
            Wait(20)
            return 'account ' .. id, { save = function(v) Wait(20) return 'saved ' .. v, 2 end, broken = function() Wait(5) error('no ink') end }
        end)
        exports('never', function() while true do Wait(1000) end end)
    "#;
    let script = r#"
        exports('js', async (n) => { await Wait(10); return n * 2; });
        exports('jsFails', async () => { await Wait(10); throw new Error('js trouble'); });
        RegisterCommand('fromjs', async () => {
            const [name, account] = await exports.bank.load(9);
            console.log(name, await account.save('js'));
            try { await account.broken(); } catch (e) { console.log('caught', e.message.includes('no ink')); }
        });
    "#;
    let shop = r#"
        exports('mine', function() Wait(5) return 'my own' end)
        RegisterCommand('go', function()
            local name, account = exports.bank:load(7)
            print(name, account.save('it'))
            local ok, err = pcall(account.broken)
            print(ok, err:find('no ink', 1, true) ~= nil)
            print(exports.shop:mine(), select('#', exports.shop:mine()))
            print(exports.script:js(21), pcall(function() exports.script:jsFails() end))
        end, false)
        RegisterCommand('hang', function() print(pcall(function() return exports.bank:never() end)) end, false)
    "#;
    let dir = folder(&[("bank", "", &[("server.lua", bank)]), ("script", "", &[("server.js", script)]), ("shop", "", &[("server.lua", shop)])]);
    let mut m = manager(&dir, Limits::default());
    for r in ["bank", "script", "shop"] {
        ensure(&mut m, r);
    }
    log(&mut m);
    m.runtime_mut().run_command(0, "go", &[], "go").unwrap();
    assert_eq!(log(&mut m), Vec::<String>::new());
    ticks(&mut m, 0, 200);
    let l = log(&mut m);
    assert_eq!(l[..3], ["shop: account 7\tsaved it\t2", "shop: false\ttrue", "shop: my own\t1"], "{l:?}");
    assert!(l[3].starts_with("shop: 42\tfalse\t") && l[3].contains("js trouble"), "{l:?}");
    assert_eq!(l.len(), 4, "a caller that hears about an error decides what to log: {l:?}");

    m.runtime_mut().run_command(0, "fromjs", &[], "fromjs").unwrap();
    ticks(&mut m, 200, 400);
    assert_eq!(log(&mut m), ["script: account 9 [\"saved js\",2]", "script: caught true"]);

    // The resource it waits for stops: the caller goes on with an error.
    m.runtime_mut().run_command(0, "hang", &[], "hang").unwrap();
    ticks(&mut m, 400, 450);
    assert_eq!(log(&mut m), Vec::<String>::new());
    m.run_line("stop bank").unwrap().unwrap();
    ticks(&mut m, 450, 460);
    let l = log(&mut m);
    assert!(l.iter().any(|l| l.starts_with("shop: false\t") && l.contains("export bank.never failed")), "{l:?}");
}

fn ticks(m: &mut Manager<LuaRuntime>, from: u64, to: u64) {
    for t in (from..to).step_by(5) {
        m.runtime_mut().tick(t);
    }
}

#[test]
fn packed_arguments_travel_as_the_event_itself_would() {
    let mut m = started(&[("lib", "server.lua", "exports('add', function(a, b) return a, b end)"), ("t", "server.lua", r#"
        local data = msgpack.pack_args(1, nil, { x = vector3(1.0, 2.0, 3.0), list = { 'a', 'b' } }, nil)
        AddEventHandler('here', function(...)
            local a, b, c = ...
            print(select('#', ...), a, b, c.x.y, #c.list)
        end)
        TriggerEventInternal('here', data .. 'junk', #data)
        TriggerClientEventInternal('there', -1, data, #data)
        TriggerClientEvent('there', -1, 1, nil, { x = vector3(1.0, 2.0, 3.0), list = { 'a', 'b' } }, nil)
        print(msgpack.unpack(msgpack.pack({ 5 }))[1], msgpack.unpack(msgpack.pack('x')), #msgpack.pack(7))
        print(pcall(msgpack.pack, print) == false, pcall(msgpack.unpack, '\xc1') == false, pcall(msgpack.unpack, '') == false)
        print(exports.lib['add'](nil, 1, 2), exports.lib:add(3, 4), (exports.lib.add(5, 6)))
    "#)]);
    let l = log(&mut m);
    assert_eq!(l[l.len() - 4..], ["t: 4\t1\tnil\t2.0\t2", "t: 5\tx\t1", "t: true\ttrue\ttrue", "t: 1\t3\t5"]);
    let sent = m.runtime_mut().take_client_events();
    assert_eq!(sent.len(), 2);
    // The order of a table's names is up to Lua.
    let args = |i: usize| revived_proto::netevent::unpack(&sent[i].payload).unwrap();
    assert_eq!((args(0).len(), args(0)[0].clone()), (4, args(1)[0].clone()));
    assert_eq!(sent[0].payload.len(), sent[1].payload.len());
}

#[test]
fn objects_that_hold_themselves_cross_without_that_part() {
    let mut m = started(&[("lib", "server.lua", r#"
        local Point = {}
        Point.__index = Point
        function Point.new(x) local p = setmetatable({ x = x }, Point) p.me, p.kids = p, { { parent = p, name = 'kid' } } return p end
        local shared = { 1, 2 }
        exports('get', function() return { Point = Point, first = Point.new(4), a = shared, b = shared, none = json.null } end)
    "#), ("t", "server.lua", r#"
        local o = exports.lib:get()
        print(o.Point.__index, o.first.x, o.first.me, o.first.kids[1].name, o.first.kids[1].parent, #o.a, #o.b, o.none)
        print(o.Point.new(5).x)
    "#)]);
    assert_eq!(log(&mut m), ["t: nil\t4\tnil\tkid\tnil\t2\t2\tnil", "t: 5"]);
}

/// Hands every event that waits to `sent`, which says who got it. Returns the function calls, answers and drops among them.
fn send(m: &mut Manager<LuaRuntime>, sent: impl Fn(&ClientEvent) -> Vec<u8>) -> Vec<(String, Vec<Arg>)> {
    let mut out = Vec::new();
    for e in m.runtime_mut().take_client_events() {
        let to = sent(&e);
        if e.out.is_internal() {
            out.push((e.name.clone(), unpack_event(&e.payload).unwrap()));
        }
        m.runtime_mut().net_sent(e.out, &to);
    }
    out
}

#[test]
fn a_player_who_takes_no_events_costs_no_more_with_time() {
    let mut m = started(&[("svc", "a.lua", "RegisterNetEvent('ask', function(f) f(function() return 'here' end) end)")]);
    let mut number = 0;
    for second in 1..=60 {
        for _ in 0..4 {
            let args: Vec<Arg> = (0..256).map(|i| Arg::Func(number + i)).collect();
            number += 256;
            m.runtime_mut().net_args(1, &pack(&args)).unwrap();
        }
        m.runtime_mut().tick(second * 1001);
        let tried = send(&mut m, |_| Vec::new());
        assert!(tried.len() <= if second == 1 { 2 } else { 1 }, "second {second}: {} events", tried.len());
    }
    // Once there is room it hears about the newest: it can't have kept more itself.
    let mut told = Vec::new();
    for second in 61..=64 {
        m.runtime_mut().tick(second * 1001);
        for (_, list) in send(&mut m, |_| vec![1]) {
            told.extend(list.chunks(2).map(|c| c[0].clone()));
        }
    }
    let newest: Vec<Arg> = (number as i64 - 4096..number as i64).map(Arg::Int).collect();
    told.sort_by_key(|a| if let Arg::Int(i) = a { *i } else { -1 });
    assert_eq!(told, newest);
}

#[test]
fn an_answer_that_couldnt_be_sent_fails_later_instead_of_never() {
    let mut m = started(&[("svc", "a.lua", "RegisterNetEvent('ask', function() TriggerClientEvent('f', source, function() return 'secret' end) end)")]);
    m.runtime_mut().trigger_net_event(1, "ask", Vec::new());
    let events = m.runtime_mut().take_client_events();
    let [e] = &events[..] else { panic!("{events:?}") };
    let Some([Arg::Func(f)]) = unpack_event(&e.payload).ok().as_deref().map(|a| <&[Arg; 1]>::try_from(a).unwrap().clone()) else { panic!() };
    m.runtime_mut().net_sent(e.out.clone(), &[1]);
    let call = pack(&[Arg::Int(f as i64), Arg::Int(7), Arg::Array(Vec::new())]);
    m.runtime_mut().net_function(1, FUNC_CALL_EVENT, &call).unwrap();
    m.runtime_mut().tick(1);
    assert_eq!(send(&mut m, |_| Vec::new()).len(), 1, "the answer, refused");
    let failed = |m: &mut Manager<LuaRuntime>, to: &[u8]| {
        let sent = send(m, |_| to.to_vec());
        sent.iter().any(|(n, a)| n == FUNC_REPLY_EVENT && a[..2] == [Arg::Int(7), Arg::Bool(false)])
    };
    m.runtime_mut().tick(2000);
    assert!(failed(&mut m, &[]), "tried and refused again");
    m.runtime_mut().tick(4000);
    assert!(failed(&mut m, &[1]));
    m.runtime_mut().tick(6000);
    assert!(!failed(&mut m, &[1]), "once is enough");
}

#[test]
fn players_cant_push_out_what_resources_hold() {
    let mut m = started_with(patient(), &[
        ("t", "a.lua", r#"
            exports('get', function() return function() return 'still here' end end)
            RegisterNetEvent('ask', function() for i = 1, 100 do TriggerClientEvent('f', source, function() return i end) end end)
        "#),
        ("u", "b.lua", "local f = exports.t:get() AddEventHandler('check', function() print(f()) end)"),
    ]);
    for round in 0..10 {
        for player in 1..=20 {
            // Player 20 asks twice as often as it should.
            for _ in 0..if player == 20 { 2 } else { 1 } {
                m.runtime_mut().trigger_net_event(player, "ask", Vec::new());
                send(&mut m, |e| if let ClientEventTarget::Player(p) = e.target { vec![p] } else { Vec::new() });
            }
        }
        m.runtime_mut().tick(round * 10);
    }
    let kept = m.runtime().net_counts().0;
    assert!((16_000..=16_384 + 256).contains(&kept), "{kept}");
    m.runtime_mut().trigger_event("check", Vec::new());
    assert_eq!(log(&mut m), ["u: still here"]);
}

#[test]
fn a_long_list_is_mapped_without_calling_itself_deeper() {
    let mut m = started(&[("lua", "a.lua", r#"
        local list = {} for i = 1, 5000 do list[i] = i end
        promise.map(list, function(v) return v * 2 end):next(function(r) print(#r, r[5000]) end)
        promise.map({ 1, 2, 3 }, function(v)
            local p = promise.new() SetTimeout(5, function() p:resolve(v + 1) end) return p
        end):next(function(r) print(r[1], r[2], r[3]) end)
        promise.map({ 1, 2 }, function(v) if v == 2 then error('two', 0) end return v end):next(nil, print)
    "#)]);
    ticks(&mut m, 0, 100);
    assert_eq!(log(&mut m), ["lua: 5000\t10000", "lua: two", "lua: 2\t3\t4"]);
}

#[test]
fn quaternions_have_fivems_other_forms_and_functions() {
    assert_eq!(
        lua(r#"
            local function near(a, b) return #(a - b) < 1e-9 end
            local x, y, z = vector3(1, 0, 0), vector3(0, 1, 0), vector3(0, 0, 1)
            -- The rotation from one vector to another, whatever their lengths, also for opposite ones.
            print(near(quat(y, z) * y, z), near(quat(y * 5, z * 2) * y, z), near(quat(x, x * -1) * x, x * -1), quat(x, x))
            print(pcall(quat, x, vector3(0, 0, 0)))
            local q = quat(90, vector3(2, 0, 0))
            print(near(q.axis, x), math.abs(q.angle - 90) < 1e-9, quat(1, 0, 0, 0).angle, quat(1, 0, 0, 0).axis, x.axis)
            print(inv(quat(35, y)) == quat(-35, y), near(q * inv(q), quat(1, 0, 0, 0)), pcall(inv, x))
            -- A quaternion turns the vector after it, and turns the one before it back.
            print(near(cross(quat(90, z), x), y), near(cross(y, quat(90, z)), x))
        "#),
        [
            "true\ttrue\ttrue\tquat(1.0, 0.0, 0.0, 0.0)",
            "false\tquat needs two vectors with a length",
            "true\ttrue\t0.0\tvector3(0.0, 0.0, 1.0)\tnil",
            "true\ttrue\tfalse\tinv needs a quat",
            "true\ttrue",
        ]
    );
}

#[test]
fn slerp_follows_the_curve_between_vectors_and_rotations() {
    assert_eq!(
        lua(r#"
            local x, y, z = vector3(1, 0, 0), vector3(0, 1, 0), vector3(0, 0, 1)
            print(slerp(x, y, 0.0), slerp(x, y, 1.0), #(slerp(x, y, 0.5) - norm(vector3(1, 1, 0))) < 1e-9)
            local a, b = quat(0, z), quat(90, z)
            print(#(slerp(a, b, 0.5) - quat(45, z)) < 1e-9, #(slerp(a, b * -1, 0.5) - quat(45, z)) < 1e-9, type(slerp(a, b, 0.1)))
            print(slerp(vector2(1, 0), vector2(1, 0), 0.5), #(slerp(vector4(1, 0, 0, 0), vector4(0, 0, 0, 1), 0.5)) - 1 < 1e-9)
            print(pcall(slerp, x, a, 0.5))
        "#),
        [
            "vector3(1.0, 0.0, 0.0)\tvector3(0.0, 1.0, 0.0)\ttrue",
            "true\ttrue\tquat",
            "vector2(1.0, 0.0)\ttrue",
            "false\tslerp needs two vectors of one size, or two quats, and a number",
        ]
    );
}

#[test]
fn vector_makes_what_its_argument_count_says() {
    assert_eq!(
        lua(r#"
            print(vector(1) == 1, vec(2.5), vector(1, 2) == vector2(1, 2), vector(1, 2, 3, 4), vector1(3) == 3, vec1(4), type(vector1(1)))
            print(pcall(vector))
        "#),
        ["true\t2.5\ttrue\tvector4(1.0, 2.0, 3.0, 4.0)\ttrue\t4.0\tnumber", "false\tvec needs 1 to 4 numbers"]
    );
}

#[test]
fn unregister_command_takes_the_id_register_command_gave() {
    let dir = folder(&[
        ("a", "", &[("main.lua", r#"
            local id = RegisterCommand('gone', function() print('ran') end)
            RegisterCommand('drop', function() UnregisterCommand(id) UnregisterCommand(id) UnregisterCommand('x') end)
            exports('id', function() return id end)
        "#)]),
        ("b", "", &[("main.js", "const id = RegisterCommand('jsgone', () => {}); RegisterCommand('jsdrop', () => UnregisterCommand(id));"),
            ("main.lua", "RegisterCommand('steal', function() UnregisterCommand(exports.a:id()) end)")]),
    ]);
    let mut m = manager(&dir, patient());
    ensure(&mut m, "a");
    ensure(&mut m, "b");
    let run = |m: &mut Manager<LuaRuntime>, c: &str| m.runtime_mut().run_command(0, c, &[], c).unwrap();
    assert!(m.runtime().commands().contains(&"gone".to_string()));
    run(&mut m, "steal");
    assert!(m.runtime().commands().contains(&"gone".to_string()), "only its own resource takes a command back");
    run(&mut m, "drop");
    run(&mut m, "jsdrop");
    let left = m.runtime().commands();
    assert!(!left.iter().any(|c| c.ends_with("gone")), "{left:?}");
}

#[test]
fn on_resource_starting_can_stop_a_start() {
    let dir = folder(&[
        ("guard", "", &[("main.lua", r#"
            AddEventHandler('onResourceStarting', function(name)
                print('starting', name, GetResourceState(name))
                if name == 'pineapple' then CancelEvent() end
            end)
        "#)]),
        ("pineapple", "", &[("main.lua", "print('never')")]),
        ("apple", "", &[("main.lua", "print('apple runs')")]),
    ]);
    let mut m = manager(&dir, fast());
    ensure(&mut m, "guard");
    let out = m.run_line("start pineapple").unwrap().unwrap();
    assert!(!out.ok() && out.events[0].to_string().contains("onResourceStarting"), "{:?}", out.events);
    assert!(!m.is_running("pineapple"));
    ensure(&mut m, "apple");
    let l: Vec<String> = m.runtime_mut().take_log().into_iter().map(|l| l.text).collect();
    assert_eq!(l, ["starting\tpineapple\tstopped", "starting\tapple\tstopped", "apple runs"]);
}
