//! Resource KVP from Lua: isolation between resources, persistence across restarts, limits,
//! `_NoSync` flushing, prefix search, and recovery from a torn write.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use sixm_lua::{KvpLimits, Limits, LuaRuntime};
use sixm_resources::{Manager, Runtime};

/// Every test resource runs Lua sent with `/eval_<resource> <code>`.
const EVAL: &str = r#"
local cmd = 'eval_' .. GetCurrentResourceName()
RegisterCommand(cmd, function(_, _, raw)
    assert(load(raw:sub(#cmd + 2), '=eval'))()
end, false)
"#;

/// A fresh folder with resources `names` (each running EVAL) and a separate KVP folder.
fn setup(names: &[&str]) -> (PathBuf, PathBuf) {
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::temp_dir().join(format!("sixm-kvp-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&base);
    let res = base.join("resources");
    for name in names {
        let d = res.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'main.lua'\n").unwrap();
        std::fs::write(d.join("main.lua"), EVAL).unwrap();
    }
    (res, base.join("kvp"))
}

fn manager(res: &Path, kvp: Option<&Path>, limits: Limits) -> Manager<LuaRuntime> {
    let mut rt = LuaRuntime::new(res, limits);
    rt.set_kvp_dir(kvp.map(Path::to_path_buf));
    let mut m = Manager::new(res, rt);
    for name in m.discovery().resources.iter().map(|r| r.name.clone()).collect::<Vec<_>>() {
        let o = m.run_line(&format!("ensure {name}")).unwrap().unwrap();
        assert!(o.ok(), "{:?}", o.events);
    }
    m
}

/// Runs `code` in resource `res` and returns what it printed (errors as "ERROR ...").
fn eval(m: &mut Manager<LuaRuntime>, res: &str, code: &str) -> Vec<String> {
    m.runtime_mut().take_log();
    let cmd = format!("eval_{res}");
    m.runtime_mut().run_command(0, &cmd, &[], &format!("{cmd} {code}")).unwrap();
    m.runtime_mut()
        .take_log()
        .into_iter()
        .map(|l| {
            assert_eq!(l.resource, res, "{l}");
            format!("{}{}", if l.error { "ERROR " } else { "" }, l.text)
        })
        .collect()
}

#[test]
fn values_round_trip_with_fivem_defaults() {
    let (res, kvp) = setup(&["a"]);
    let mut m = manager(&res, Some(&kvp), Limits::default());
    let out = eval(
        &mut m,
        "a",
        r#"
        SetResourceKvp('name', 'Ada')
        SetResourceKvpInt('score', 42)
        SetResourceKvpFloat('speed', 1.5)
        SetResourceKvpInt('big', 2^31 + 5)
        SetResourceKvp('num', 12)
        print(GetResourceKvpString('name'), GetResourceKvpInt('score'), GetResourceKvpFloat('speed'))
        print(math.type(GetResourceKvpInt('score')), GetResourceKvpInt('big'), GetResourceKvpString('num'))
        -- Missing keys and other types read as nil, 0 and 0.0.
        print(GetResourceKvpString('nope'), GetResourceKvpInt('nope'), GetResourceKvpFloat('nope'))
        print(GetResourceKvpString('score'), GetResourceKvpInt('name'), GetResourceKvpFloat('score'))
        DeleteResourceKvp('name')
        print(GetResourceKvpString('name'))
        print(pcall(SetResourceKvp, 'x', {}))
        print(pcall(SetResourceKvpInt, 'x', 'ten'))
        "#,
    );
    assert_eq!(out[0], "Ada\t42\t1.5");
    assert_eq!(out[1], "integer\t-2147483643\t12");
    assert_eq!(out[2], "nil\t0\t0.0");
    assert_eq!(out[3], "nil\t0\t0.0");
    assert_eq!(out[4], "nil");
    assert!(out[5].starts_with("false\t") && out[5].contains("must be a string, not a table"), "{out:?}");
    assert!(out[6].starts_with("false\t") && out[6].contains("must be a number"), "{out:?}");
}

#[test]
fn resources_cannot_see_each_others_keys() {
    let (res, kvp) = setup(&["one", "two"]);
    let mut m = manager(&res, Some(&kvp), Limits::default());
    eval(&mut m, "two", "SetResourceKvp('secret', 'two') SetResourceKvp('only2', 'x')");
    let out = eval(
        &mut m,
        "one",
        "print(GetResourceKvpString('secret')) SetResourceKvp('secret', 'one') \
         local h = StartFindKvp('') print(FindKvp(h), FindKvp(h)) EndFindKvp(h)",
    );
    assert_eq!(out, ["nil", "secret\tnil"]);
    assert_eq!(eval(&mut m, "two", "print(GetResourceKvpString('secret'))"), ["two"]);
    // A find handle from another resource finds nothing.
    let h = eval(&mut m, "two", "print(StartFindKvp(''))");
    assert_eq!(eval(&mut m, "one", &format!("print(FindKvp({}))", h[0])), ["nil"]);
    // Two files, one per resource.
    let mut files: Vec<String> = std::fs::read_dir(&kvp).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    files.sort();
    assert_eq!(files, ["one.kvp", "two.kvp"]);
}

#[test]
fn values_survive_resource_and_server_restarts() {
    let (res, kvp) = setup(&["save"]);
    let mut m = manager(&res, Some(&kvp), Limits::default());
    eval(&mut m, "save", "SetResourceKvp('a', 'sync') SetResourceKvpNoSync('b', 'buffered') SetResourceKvpIntNoSync('c', 3)");
    // Stopping the resource flushes its _NoSync writes.
    m.run_line("restart save").unwrap();
    assert_eq!(eval(&mut m, "save", "print(GetResourceKvpString('a'), GetResourceKvpString('b'), GetResourceKvpInt('c'))"), ["sync\tbuffered\t3"]);
    eval(&mut m, "save", "SetResourceKvpFloatNoSync('d', 0.25) DeleteResourceKvpNoSync('a')");
    // So does shutting the server down (dropping the runtime).
    drop(m);
    let mut m = manager(&res, Some(&kvp), Limits::default());
    assert_eq!(
        eval(&mut m, "save", "print(GetResourceKvpString('a'), GetResourceKvpString('b'), GetResourceKvpInt('c'), GetResourceKvpFloat('d'))"),
        ["nil\tbuffered\t3\t0.25"]
    );
}

#[test]
fn no_sync_writes_reach_disk_on_flush_or_tick() {
    let (res, kvp) = setup(&["ns"]);
    let mut m = manager(&res, Some(&kvp), Limits::default());
    // Read what a crashed server would find: a second runtime over the same folder.
    let on_disk = |key: &str| {
        let (st, _) = sixm_lua::kvp::KvpStore::open(&kvp, "ns", KvpLimits::default()).unwrap();
        st.get(key.as_bytes()).cloned()
    };
    m.runtime_mut().tick(10);
    eval(&mut m, "ns", "SetResourceKvpNoSync('x', '1')");
    assert_eq!(on_disk("x"), None);
    eval(&mut m, "ns", "FlushResourceKvp()");
    assert!(on_disk("x").is_some());
    eval(&mut m, "ns", "SetResourceKvpNoSync('y', '2')");
    m.runtime_mut().tick(500);
    assert_eq!(on_disk("y"), None, "not yet a second since the last flush");
    m.runtime_mut().tick(1100);
    assert!(on_disk("y").is_some());
    // A plain write flushes earlier _NoSync writes first, keeping their order.
    eval(&mut m, "ns", "SetResourceKvpNoSync('z', '3') SetResourceKvp('w', '4')");
    assert!(on_disk("z").is_some() && on_disk("w").is_some());
}

#[test]
fn find_walks_a_prefix_and_handles_are_per_resource() {
    let (res, kvp) = setup(&["f"]);
    let limits = Limits { kvp: KvpLimits { finds: 2, ..KvpLimits::default() }, ..Limits::default() };
    let mut m = manager(&res, Some(&kvp), limits);
    let out = eval(
        &mut m,
        "f",
        r#"
        for _, k in ipairs({ 'car:1', 'car:2', 'bike:1', 'car:3', 'cart' }) do SetResourceKvpNoSync(k, k) end
        local h = StartFindKvp('car:')
        local seen = {}
        repeat
            local key = FindKvp(h)
            if key then
                seen[#seen + 1] = key
                if key == 'car:1' then DeleteResourceKvp('car:2') end -- deleted while walking
            end
        until not key
        EndFindKvp(h)
        print(table.concat(seen, ','), FindKvp(h))
        local a, b, c = StartFindKvp(''), StartFindKvp(''), StartFindKvp('')
        print(a > 0, b > 0, c)
        EndFindKvp(a) EndFindKvp(b)
        print(FindKvp(123456), FindKvp('x'), StartFindKvp('none') ~= -1)
        "#,
    );
    assert_eq!(out, ["car:1,car:3\tnil", "true\ttrue\t-1", "nil\tnil\ttrue"]);
}

#[test]
fn limits_are_errors_scripts_can_catch() {
    let (res, kvp) = setup(&["lim"]);
    let limits = Limits { kvp: KvpLimits { key: 8, value: 16, total: 40, entries: 3, finds: 4, ..KvpLimits::default() }, ..Limits::default() };
    let mut m = manager(&res, Some(&kvp), limits);
    let out = eval(
        &mut m,
        "lim",
        r#"
        local function try(f, ...) local ok, e = pcall(f, ...) print(ok, ok or tostring(e)) end
        try(SetResourceKvp, 'longkey123', 'v')
        try(SetResourceKvp, 'k', string.rep('x', 17))
        try(SetResourceKvp, '', 'v')
        SetResourceKvp('a', string.rep('x', 16))
        SetResourceKvp('b', string.rep('x', 16))
        try(SetResourceKvp, 'c', string.rep('x', 16))
        SetResourceKvpInt('c', 1)
        try(SetResourceKvpInt, 'd', 1)
        print(GetResourceKvpString('a') ~= nil, GetResourceKvpString('k'), GetResourceKvpInt('d'))
        "#,
    );
    assert_eq!(out.len(), 6, "{out:?}");
    assert!(out[0].contains("keys may be at most 8"), "{out:?}");
    assert!(out[1].contains("values may be at most 16"), "{out:?}");
    assert!(out[2].contains("key is empty"), "{out:?}");
    assert!(out[3].contains("at most 40 bytes"), "{out:?}");
    assert!(out[4].contains("already stores 3 keys"), "{out:?}");
    assert_eq!(out[5], "true\tnil\t0");
}

#[test]
fn torn_write_is_dropped_and_earlier_values_kept() {
    let (res, kvp) = setup(&["torn"]);
    let mut m = manager(&res, Some(&kvp), Limits::default());
    eval(&mut m, "torn", "SetResourceKvp('keep', 'yes') SetResourceKvp('last', 'whole')");
    drop(m);
    // A crash mid-append: half of a record after the whole ones.
    let path = kvp.join("torn.kvp");
    let mut bytes = std::fs::read(&path).unwrap();
    let whole = bytes.len();
    bytes.extend_from_slice(&[40, 0, 0, 0, 1, 2, 3, 4, 1, 4, 0, b'h', b'a']);
    std::fs::write(&path, &bytes).unwrap();
    let mut m = manager(&res, Some(&kvp), Limits::default());
    let out = eval(&mut m, "torn", "print(GetResourceKvpString('keep'), GetResourceKvpString('last'))");
    assert!(out[0].starts_with("ERROR KVP store") && out[0].contains("dropped 13 bytes"), "{out:?}");
    assert_eq!(out[1], "yes\twhole");
    assert_eq!(std::fs::metadata(&path).unwrap().len() as usize, whole, "the torn tail is cut off");
    eval(&mut m, "torn", "SetResourceKvp('after', 'ok')");
    drop(m);
    let mut m = manager(&res, Some(&kvp), Limits::default());
    assert_eq!(eval(&mut m, "torn", "print(GetResourceKvpString('keep'), GetResourceKvpString('after'))"), ["yes\tok"]);
}

#[test]
fn without_a_folder_kvp_is_an_error_not_a_silent_loss() {
    let (res, _) = setup(&["off"]);
    let mut m = manager(&res, None, Limits::default());
    let out = eval(&mut m, "off", "print(pcall(SetResourceKvp, 'k', 'v'))");
    assert!(out[0].starts_with("false\t") && out[0].contains("storage is off"), "{out:?}");
}

#[cfg(unix)]
#[test]
fn private_v1_batches_commit_from_lua_and_js_without_changing_other_stores() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let (res, kvp) = setup(&["batch", "other"]);
    let own = res.join("batch");
    fs::write(own.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'main.lua', 'batch.js' }\n").unwrap();
    fs::write(own.join("batch.js"), r#"
RegisterCommand('batch_js', () => {
    try {
        SixMCommitResourceKvpBatch([['points', 'should not change'], ['wide', 'é'.repeat(9000)]]);
        throw new Error('expected bounded batch refusal');
    } catch (e) {
        if (!String(e).includes('exceeds 16 KiB')) throw e;
    }
    const hole = Array(1);
    Object.setPrototypeOf(hole, { 0: ['points', 'wrong'] });
    for (const sparse of [hole, [['points', 'wrong'], ['receipt:2', ,]]]) {
        try {
            SixMCommitResourceKvpBatch(sparse);
            throw new Error('expected a sparse list refusal');
        } catch (e) {
            if (!String(e).includes('dense list')) throw e;
        }
    }
    if (GetResourceKvpString('points') !== '20') throw new Error('partial JavaScript batch');
    const changes = [['points', '40'], ['receipt:2', 'applied'], ['receipt:1', false]];
    changes.note = ['extra', 'not a numbered slot'];
    changes[0][Symbol('note')] = 'not a value';
    if (SixMCommitResourceKvpBatch(changes) !== true || GetResourceKvpString('extra') !== null) {
        throw new Error('valid JavaScript batch did not commit');
    }
    console.log('mixed batch committed');
}, false);
"#).unwrap();

    let mut m = manager(&res, Some(&kvp), Limits::default());
    let call = "local ok, why = pcall(SixMCommitResourceKvpBatch, {{'draft', false}, {'points', '20'}}) print(ok, why)";
    let out = eval(&mut m, "batch", call);
    assert!(out[0].contains("ordinary KVP call"), "{out:?}");
    assert!(!kvp.join("batch.kvp").exists());

    assert_eq!(eval(&mut m, "batch", r#"
        assert(GetResourceKvpString('draft') == nil)
        print(SixMCommitResourceKvpBatch({{'draft', 'old'}, {'points', '5'}}))
        SetResourceKvpInt('keep-int', 9)
    "#), ["true"]);
    let path = kvp.join("batch.kvp");
    let temp = kvp.join("batch.kvp.batch");
    let old = fs::read(&path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o600);
    assert!(old.starts_with(b"SIXMKVP1"));

    let out = eval(&mut m, "batch", r#"
        local function try(changes)
            local ok, why = pcall(SixMCommitResourceKvpBatch, changes)
            assert(not ok)
            print(tostring(why))
        end
        try({{'points', 'wrong'}, {'draft', {}}})
        try({{'points', 'wrong'}, {7, 'not a string key'}})
        try({{'points', 'wrong'}, {'points', false}})
        try({{'points', 'wrong'}, {'draft', string.rep('v', 16384)}})
        local too_many = {} for i = 1, 17 do too_many[i] = {tostring(i), 'v'} end
        try(too_many)
        print(GetResourceKvpString('points'), GetResourceKvpString('draft'))
    "#);
    assert!(out[0].contains("string or false") && out[1].contains("dense list") && out[2].contains("duplicate") &&
        out[3].contains("16 KiB") && out[4].contains("1 to 16"), "{out:?}");
    assert_eq!(out[5], "5\told");
    assert_eq!(fs::read(&path).unwrap(), old);

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(eval(&mut m, "batch", call)[0].contains("owned regular 0600"));
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o644);
    assert_eq!(fs::read(&path).unwrap(), old);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

    fs::write(&temp, b"owned pre-existing fixture").unwrap();
    assert!(eval(&mut m, "batch", call)[0].contains("cannot create"));
    assert_eq!(fs::read(&temp).unwrap(), b"owned pre-existing fixture");
    assert_eq!(fs::read(&path).unwrap(), old);
    fs::remove_file(&temp).unwrap();

    eval(&mut m, "batch", "SetResourceKvpNoSync('pending', 'queued')");
    assert!(eval(&mut m, "batch", call)[0].contains("flush pending"));
    assert_eq!(fs::read(&path).unwrap(), old);
    assert_eq!(eval(&mut m, "batch", "print(GetResourceKvpString('pending'))"), ["queued"]);
    assert_eq!(eval(&mut m, "batch", r#"
        FlushResourceKvp()
        print(SixMCommitResourceKvpBatch({{'draft', false}, {'points', '20'}, {'receipt:1', 'applied'}}))
        print(GetResourceKvpString('draft'), GetResourceKvpString('receipt:1'))
    "#), ["true", "nil\tapplied"]);
    assert!(!temp.exists());
    eval(&mut m, "other", "SetResourceKvp('points', 'own')");
    let decoy = fs::read(kvp.join("other.kvp")).unwrap();

    m.runtime_mut().run_command(0, "batch_js", &[], "batch_js").unwrap();
    let js = m.runtime_mut().take_log();
    assert_eq!(js.len(), 1, "{js:?}");
    assert!(!js[0].error && js[0].resource == "batch" && js[0].text == "mixed batch committed", "{js:?}");
    assert_eq!(eval(&mut m, "batch", r#"
        SetResourceKvp('ordinary', 'after')
        print(GetResourceKvpString('points'), GetResourceKvpString('receipt:1'), GetResourceKvpString('receipt:2'))
    "#), ["40\tnil\tapplied"]);
    drop(m);
    assert_eq!(fs::read(kvp.join("other.kvp")).unwrap(), decoy);
    sixm_lua::kvp::check_cold_backup(&path).unwrap();
    let mut fresh = manager(&res, Some(&kvp), Limits::default());
    assert_eq!(eval(&mut fresh, "batch", r#"
        print(GetResourceKvpString('points'), GetResourceKvpString('receipt:1'), GetResourceKvpString('receipt:2'),
            GetResourceKvpString('draft'), GetResourceKvpString('pending'), GetResourceKvpInt('keep-int'),
            GetResourceKvpString('ordinary'))
    "#), ["40\tnil\tapplied\tnil\tqueued\t9\tafter"]);
    assert_eq!(eval(&mut fresh, "other", "print(GetResourceKvpString('points'), GetResourceKvpString('receipt:2'))"), ["own\tnil"]);
}

#[cfg(not(unix))]
#[test]
fn batches_refuse_the_platform_without_creating_a_store() {
    let (res, kvp) = setup(&["batch"]);
    let mut m = manager(&res, Some(&kvp), Limits::default());
    let out = eval(&mut m, "batch",
        "local ok, why = pcall(SixMCommitResourceKvpBatch, {{'key', 'value'}}) print(ok, why)");
    assert!(out[0].contains("unavailable on this platform"), "{out:?}");
    assert!(!kvp.join("batch.kvp").exists());
}

#[cfg(unix)]
#[test]
fn batch_image_limit_does_not_change_an_ordinary_larger_store() {
    let (res, kvp) = setup(&["big"]);
    let mut m = manager(&res, Some(&kvp), Limits::default());
    assert_eq!(eval(&mut m, "big", r#"
        assert(GetResourceKvpString('value') == nil)
        assert(SixMCommitResourceKvpBatch({{'status', 'first'}}))
        SetResourceKvp('value', string.rep('v', 250 * 1024))
        print(#GetResourceKvpString('value'))
    "#), ["256000"]);
    let path = kvp.join("big.kvp");
    let before = std::fs::read(&path).unwrap();
    let out = eval(&mut m, "big", r#"
        local ok, why = pcall(SixMCommitResourceKvpBatch, {{'status', 'wrong'}, {'extra', string.rep('e', 8192)}})
        assert(not ok)
        print(why)
        print(GetResourceKvpString('status'), GetResourceKvpString('extra'))
    "#);
    assert!(out[0].contains("resulting resource KVP store exceeds"), "{out:?}");
    assert_eq!(out[1], "first\tnil");
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert!(!kvp.join("big.kvp.batch").exists());
}
