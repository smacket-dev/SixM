//! `LoadResourceFile` and `SaveResourceFile` from server Lua: reads from any started resource, writes into
//! the calling resource only, and every way out of the resource folder refused.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::{Manager, Runtime};

const EVAL: &str = r#"
local cmd = 'eval_' .. GetCurrentResourceName()
RegisterCommand(cmd, function(_, _, raw)
    assert(load(raw:sub(#cmd + 2), '=eval'))()
end, false)
"#;

fn setup(names: &[&str]) -> (PathBuf, Manager<LuaRuntime>) {
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::temp_dir().join(format!("sixm-files-lua-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&base);
    let res = base.join("resources");
    for name in names {
        let d = res.join(name);
        std::fs::create_dir_all(d.join("data")).unwrap();
        std::fs::write(d.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'main.lua'\n").unwrap();
        std::fs::write(d.join("main.lua"), EVAL).unwrap();
        std::fs::write(d.join("data/config.json"), format!("{{\"name\":\"{name}\"}}")).unwrap();
    }
    std::fs::write(base.join("secret.txt"), "outside").unwrap();
    let mut m = Manager::new(&res, LuaRuntime::new(&res, Limits { call: std::time::Duration::from_secs(20), ..Limits::default() }));
    for name in names {
        assert!(m.run_line(&format!("ensure {name}")).unwrap().unwrap().ok());
    }
    (base, m)
}

fn eval(m: &mut Manager<LuaRuntime>, res: &str, code: &str) -> Vec<String> {
    m.runtime_mut().take_log();
    let cmd = format!("eval_{res}");
    m.runtime_mut().run_command(0, &cmd, &[], &format!("{cmd} {code}")).unwrap();
    m.runtime_mut().take_log().into_iter().map(|l| format!("{}{}", if l.error { "ERROR " } else { "" }, l.text)).collect()
}

#[test]
fn load_reads_any_started_resource_and_nil_for_missing() {
    let (_base, mut m) = setup(&["a", "b"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        print(LoadResourceFile(GetCurrentResourceName(), 'data/config.json'))
        print(LoadResourceFile('b', 'data\\config.json'))
        print(LoadResourceFile('a', 'nope.txt'), LoadResourceFile('nobody', 'data/config.json'))
        "#,
    );
    assert_eq!(out, vec![r#"{"name":"a"}"#, r#"{"name":"b"}"#, "nil\tnil"]);
}

#[test]
fn save_writes_into_its_own_folder_only() {
    let (base, mut m) = setup(&["a", "b"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        print(SaveResourceFile('a', 'saves/state.json', '{"x":1}', -1))
        print(LoadResourceFile('a', 'saves/state.json'))
        print(SaveResourceFile('a', 'part.txt', 'abcdef', 3), LoadResourceFile('a', 'part.txt'))
        print(SaveResourceFile('b', 'evil.txt', 'x', -1))
        "#,
    );
    assert_eq!(out[0], "true");
    assert_eq!(out[1], r#"{"x":1}"#);
    assert_eq!(out[2], "true\tabc");
    assert!(out[3].starts_with("ERROR SaveResourceFile(b, evil.txt): a resource may only save into its own folder"), "{out:?}");
    assert_eq!(out[4], "false");
    assert!(!base.join("resources/b/evil.txt").exists());
    assert_eq!(std::fs::read_to_string(base.join("resources/a/saves/state.json")).unwrap(), r#"{"x":1}"#);
}

#[test]
fn path_escapes_are_refused_both_ways() {
    let (base, mut m) = setup(&["a"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        print(LoadResourceFile('a', '../../secret.txt'))
        print(LoadResourceFile('a', '/etc/passwd'))
        print(SaveResourceFile('a', '../../pwned.txt', 'x', -1))
        print(SaveResourceFile('a', 'C:\\Windows\\x.txt', 'x', -1))
        print(SaveResourceFile('a', 'data/config.json:stream', 'x', -1))
        "#,
    );
    let refused: Vec<_> = out.iter().filter(|l| l.starts_with("ERROR ")).collect();
    assert_eq!(refused.len(), 5, "{out:?}");
    let results: Vec<_> = out.iter().filter(|l| !l.starts_with("ERROR ")).cloned().collect();
    assert_eq!(results, vec!["nil", "nil", "false", "false", "false"]);
    assert!(!base.join("pwned.txt").exists());
    assert_eq!(std::fs::read_to_string(base.join("secret.txt")).unwrap(), "outside");
}

#[cfg(unix)]
#[test]
fn links_out_of_the_resource_are_refused() {
    let (base, mut m) = setup(&["a"]);
    std::os::unix::fs::symlink(&base, base.join("resources/a/up")).unwrap();
    let out = eval(&mut m, "a", "print(LoadResourceFile('a', 'up/secret.txt')) print(SaveResourceFile('a', 'up/x.txt', 'x', -1))");
    assert!(out[0].contains("Permission denied"), "{out:?}");
    assert_eq!(out[1], "nil");
    assert!(out[2].contains("Permission denied"), "{out:?}");
    assert_eq!(out[3], "false");
    assert!(!base.join("x.txt").exists());
}

/// A link to a folder, as an attacker without special rights can make one: a junction on Windows.
fn link_folder(to: &std::path::Path, at: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    {
        let ok = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).args([at, to].map(|p| p.to_string_lossy().replace('/', "\\"))).output().unwrap();
        assert!(ok.status.success(), "{ok:?}");
    }
}

#[test]
fn io_reads_and_writes_the_resources_own_files() {
    let (base, mut m) = setup(&["a", "b"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        local root = GetResourcePath('a')
        for _, path in ipairs({ '@a/notes.txt', root .. '/notes.txt', 'notes.txt' }) do
            local f <close> = assert(io.open(path, 'w'))
            assert(f:write('one\n', 2, '\n', 3.5, '\nrest\r\nof it'))
        end
        local f = assert(io.open('notes.txt'))
        print(io.type(f), type(f), f:read('l', 'n', 'n', 'L', 'a'))
        print(f:read('a'), f:read('l'), f:read(0))
        print(f:seek('set', 2), f:read(1), f:seek(), f:seek('end'))
        print(f:close(), io.type(f), io.type(5), (tostring(select(2, pcall(f.read, f))):match('attempt[%a ]*')))
        local n = 0
        for line in io.lines('@a/notes.txt') do n = n + #line end
        print(n)
        local a = assert(io.open('notes.txt', 'a+')) a:write('!') a:seek('set') print(#a:read('a')) a:close()
        local r = assert(io.open('notes.txt', 'r+')) r:read('l') r:write('II') r:seek('set') print((r:read('a'):gsub('\r?\n', '|'))) r:close()
        print(GetResourcePath('nobody'), GetResourcePath('b') ~= root, root:find('\\', 1, true))
        "#,
    );
    assert_eq!(out[0], "file\tuserdata\tone\t2\t3.5\t\n\trest\r\nof it", "{out:?}");
    assert_eq!(out[1..], ["\tnil\tnil", "2\te\t3\t21", "true\tclosed file\tnil\tattempt to use a closed file", "17", "22", "one|II3.5|rest|of it!", "nil\ttrue\tnil"], "{out:?}");
    assert!(base.join("resources/a/notes.txt").exists());
}

#[test]
fn folders_are_listed_and_files_moved_and_removed() {
    let (_base, mut m) = setup(&["a"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        local function names(h) local t = {} for n in h:lines() do t[#t + 1] = n end h:close() return table.concat(t, ',') end
        print(names(io.readdir('@a/')), names(io.readdir(GetResourcePath('a') .. '/data')))
        print(names(io.popen('ls "@a/data"')), names(io.popen(('dir "%s" /b /ad'):format(GetResourcePath('a')))))
        print(os.rename('data/config.json', 'data/moved.json'), names(io.readdir('data')))
        print(os.remove('data'))
        print(os.remove('data/moved.json'), os.remove('data'), (io.readdir('data')))
        print(os.remove('nope'))
        print(io.open('data/x', 'w'))
        "#,
    );
    let not_empty = out[3].starts_with("nil\tdata: Directory not empty\t39");
    assert_eq!(out[..3], ["data,fxmanifest.lua,main.lua\tconfig.json", "config.json\tdata", "true\tmoved.json"], "{out:?}");
    assert!(not_empty, "{out:?}");
    assert_eq!(out[4..], ["true\ttrue\tnil", "nil\tnope: No such file or directory\t2", "nil\tdata/x: No such file or directory\t2"], "{out:?}");
}

const WAYS_OUT: &str = r#"
    local base = GetResourcePath('a'):match('^(.*)/resources/a$')
    for _, p in ipairs({
        '../../secret.txt', '..\\..\\secret.txt', '@a/../../secret.txt', '@a/data/../../../secret.txt', '@../secret.txt',
        base .. '/secret.txt', base .. '/resources/a/../../secret.txt', '/etc/passwd', 'C:/Windows/win.ini', 'C:\\Windows\\win.ini',
        '\\\\?\\C:\\Windows\\win.ini', '//?/C:/Windows/win.ini', '//localhost/C$/Windows/win.ini', '\\\\.\\PhysicalDrive0', 'C:secret.txt',
        'data/config.json:stream', '.. /secret.txt', '.../secret.txt', '@a', '@b/data/config.json', '@nobody/x', 'a\0b', '', '.', 'data',
        'up/secret.txt', '@a/up/secret.txt', 'up',
    }) do
        for _, mode in ipairs({ 'r', 'r+', 'w', 'a' }) do
            local f, e, n = io.open(p, mode)
            if f or not (n == 13 or n == 2 or n == 21) then print('OPENED', p, mode, e, n) end
        end
        if p ~= 'data' and p ~= 'up' and p ~= '' and p ~= '.' then
            if os.remove(p) or os.rename(p, 'got') or os.rename('data/config.json', p) then print('MOVED', p) end
        end
    end
    for _, p in ipairs({ '..', base, '/', '/etc', 'C:/', '@b', 'up' }) do
        if io.readdir(p) or io.popen('ls "' .. p .. '"') then print('LISTED', p) end
    end
    for _, r in ipairs({ { os.execute('id') }, { io.popen('id') }, { io.tmpfile() }, { os.tmpname() } }) do
        if r[1] ~= nil or r[2] ~= 'Permission denied' or r[3] ~= 13 then print('RAN') end
    end
    print('done', os.execute(), os.getenv('PATH'), os.getenv('os') == 'Windows' or os.getenv('os') == 'Linux')
"#;

#[test]
fn no_path_leads_out_of_the_resource() {
    let (base, mut m) = setup(&["a", "b"]);
    link_folder(&base, &base.join("resources/a/up"));
    let out = eval(&mut m, "a", WAYS_OUT);
    assert_eq!(out, ["done\tfalse\tnil\ttrue"]);
    assert_eq!(std::fs::read_to_string(base.join("secret.txt")).unwrap(), "outside");
    assert_eq!(std::fs::read_to_string(base.join("resources/b/data/config.json")).unwrap(), r#"{"name":"b"}"#);
    assert_eq!(std::fs::read_dir(&base).unwrap().count(), 2);
    // The link itself can go; what it leads to stays.
    eval(&mut m, "a", "os.remove('up')");
    assert!(base.join("secret.txt").exists());
}

/// Another program swaps a folder for a link while the script reads and writes through it.
#[test]
fn a_link_swapped_in_half_way_leads_nowhere() {
    use std::sync::{atomic::AtomicBool, Arc};
    let (base, mut m) = setup(&["a"]);
    let out_dir = base.join("out");
    std::fs::create_dir(&out_dir).unwrap();
    std::fs::write(out_dir.join("config.json"), "outside").unwrap();
    let a = base.join("resources/a");
    link_folder(&out_dir, &a.join("link"));
    let stop = Arc::new(AtomicBool::new(false));
    let swap = {
        let (stop, a) = (stop.clone(), a.clone());
        std::thread::spawn(move || {
            let mut swaps = 0;
            while !stop.load(Ordering::Relaxed) {
                // Windows refuses while the folder is in use.
                if std::fs::rename(a.join("data"), a.join("real")).is_ok() {
                    let linked = std::fs::rename(a.join("link"), a.join("data")).is_ok();
                    while linked && std::fs::rename(a.join("data"), a.join("link")).is_err() {}
                    while std::fs::rename(a.join("real"), a.join("data")).is_err() {}
                    swaps += 1;
                }
            }
            swaps
        })
    };
    let log = eval(
        &mut m,
        "a",
        r#"
        local good = 0
        for i = 1, 4000 do
            local f = io.open('data/config.json')
            if f then
                local text = f:read('a')
                f:close()
                if text == 'outside' then print('READ OUTSIDE') break end
                good = good + 1
            end
            local w = io.open('data/new.txt', 'w')
            if w then w:close() end
        end
        print(good > 0)
        "#,
    );
    stop.store(true, Ordering::Relaxed);
    let swaps = swap.join().unwrap();
    assert_eq!(log, ["true"], "{swaps} swaps");
    assert!(swaps > 0);
    assert!(!out_dir.join("new.txt").exists());
}

#[test]
fn the_owner_can_open_one_resources_files_to_another() {
    let (base, mut m) = setup(&["a", "b"]);
    let out = eval(&mut m, "a", "print(io.open('@b/data/config.json'))");
    assert_eq!(out, ["nil\t@b/data/config.json: Permission denied (the owner can allow it: add_filesystem_permission a read b)\t13"]);
    m.runtime_mut().permit_files("a", false, "b");
    let read = "print(io.open('@b/data/config.json'):read('a'), (io.open('@b/x', 'w')), SaveResourceFile('b', 'saved.txt', 'x', -1))";
    let out = eval(&mut m, "a", read);
    assert!(out[0].starts_with("ERROR SaveResourceFile(b, saved.txt): a resource may only save into its own folder"), "{out:?}");
    assert_eq!(out[1], "{\"name\":\"b\"}\tnil\tfalse");
    m.runtime_mut().permit_files("a", true, "b");
    // A later, weaker line takes nothing away.
    m.runtime_mut().permit_files("a", false, "b");
    let out = eval(&mut m, "a", "io.open('@b/x', 'w'):close() print(SaveResourceFile('b', 'saved.txt', 'x', -1), os.rename('@b/x', 'mine'))");
    assert_eq!(out, ["true\ttrue"]);
    assert!(base.join("resources/b/saved.txt").exists() && base.join("resources/a/mine").exists());
    // One way only, and it outlasts a restart.
    assert_eq!(eval(&mut m, "b", "print((io.open('@a/data/config.json')))"), ["nil"]);
    assert!(m.run_line("restart a").unwrap().unwrap().ok());
    assert_eq!(eval(&mut m, "a", "print(io.open('@b/data/config.json') ~= nil)"), ["true"]);
}

/// Someone who keeps the server's folder inside a resource still has its files out of reach.
#[test]
fn the_servers_own_files_stay_closed() {
    let (base, mut m) = setup(&["a"]);
    let a = base.join("resources/a");
    std::fs::create_dir_all(a.join("server/sixm-kvp")).unwrap();
    std::fs::write(a.join("server/sixm-server.key"), "key").unwrap();
    std::fs::write(a.join("server.cfg"), "rcon_password x").unwrap();
    m.runtime_mut().engine().protect_files(vec![a.join("server"), a.join("server.cfg")]);
    let out = eval(
        &mut m,
        "a",
        r#"
        print((io.open('server/sixm-server.key')), (io.open('server.cfg')), (io.open('server/new', 'w')), (io.readdir('server')))
        print((io.open('SERVER.CFG')), (os.rename('server', 's')), (os.remove('server.cfg')), LoadResourceFile('a', 'server.cfg'))
        print(io.open('data/config.json') ~= nil, io.readdir('') ~= nil)
        "#,
    );
    let shown: Vec<_> = out.iter().filter(|l| !l.starts_with("ERROR ")).collect();
    assert_eq!(shown, ["nil\tnil\tnil\tnil", "nil\tnil\tnil\tnil", "true\ttrue"], "{out:?}");
    assert_eq!(std::fs::read_to_string(a.join("server.cfg")).unwrap(), "rcon_password x");
}

#[test]
fn floods_end_with_errors_and_a_restart_gives_nothing_back() {
    let (base, mut m) = setup(&["a", "b"]);
    // Files left open: 64, and closing one makes room.
    let out = eval(
        &mut m,
        "a",
        r#"
        open = {}
        while true do
            local f, e, n = io.open('data/config.json')
            if not f then print(#open, e, n) break end
            open[#open + 1] = f
        end
        open[1]:close()
        print(io.open('data/config.json') ~= nil)
        "#,
    );
    assert_eq!(out, ["64\tdata/config.json: Too many open files (at most 64 for one resource)\t24", "true"]);
    assert!(m.run_line("restart a").unwrap().unwrap().ok());
    // Stopping closed them. A file has a largest size, and a second has only so many bytes.
    let out = eval(
        &mut m,
        "a",
        r#"
        local f = io.open('big', 'w')
        f:seek('set', 64 * 1024 * 1024)
        f:write('x')
        print(f:flush())
        f:close()
        local piece, wrote, why = ('x'):rep(1024 * 1024), 0
        for i = 1, 200 do
            local g = io.open('big' .. i % 8, 'w')
            local ok, e, n = g:write(piece)
            g:close()
            if not ok then why = n break end
            wrote = wrote + 1
        end
        print(wrote >= 64 and wrote < 200, why)
        "#,
    );
    assert_eq!(out, ["nil\tFile too large (at most 64 MiB)\t27", "true\t11"]);
    assert!(m.run_line("restart a").unwrap().unwrap().ok());
    let out = eval(&mut m, "a", "local g = io.open('more', 'w') g:write(('x'):rep(8 * 1024 * 1024)) print(select(3, g:write(('x'):rep(8 * 1024 * 1024))))");
    assert_eq!(out, ["11"]);
    let out = eval(&mut m, "a", "for i = 1, 100000 do local r = { io.open('nope') } if r[3] ~= 2 then print(r[2], r[3]) break end end");
    assert_eq!(out, ["nope: Too many file operations\t11"]);
    // The others don't notice.
    assert_eq!(eval(&mut m, "b", "print(io.open('data/config.json') ~= nil)"), ["true"]);
    let size: u64 = std::fs::read_dir(base.join("resources/a")).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum();
    assert!(size < 32 << 20, "{size}");
}

#[test]
fn a_file_larger_than_the_memory_limit_is_an_error_not_a_crash() {
    let (base, mut m) = setup(&["a"]);
    std::fs::write(base.join("resources/a/huge"), vec![b'x'; 80 << 20]).unwrap();
    let out = eval(&mut m, "a", "local f = io.open('huge') print(pcall(f.read, f, 'a')) f:close() local g = io.open('huge') print(#g:read(1000))");
    assert!(out[0].starts_with("false\t") && out[0].contains("not enough memory"), "{out:?}");
    assert_eq!(out[1], "1000");
}

#[test]
fn output_and_clocks() {
    let (_base, mut m) = setup(&["a"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        io.write('half ') io.write('a line\nnext\n') io.stderr:write('oops\n')
        local a, b = os.nanotime(), os.nanotime()
        print(b >= a, math.type(os.rdtsc()), os.microtime() > 1700000000000000, os.deltatime() >= 0, os.setlocale(), select('#', os.rdtscp()))
        "#,
    );
    assert_eq!(out, ["half a line", "next", "ERROR oops", "true\tinteger\ttrue\ttrue\tC\t2"]);
}

#[test]
fn javascript_scripts_reach_resource_files_too() {
    let base = std::env::temp_dir().join(format!("sixm-files-js-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let d = base.join("resources/j");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'main.js'\n").unwrap();
    std::fs::write(d.join("data.txt"), "from js").unwrap();
    std::fs::write(
        d.join("main.js"),
        "console.log(LoadResourceFile('j', 'data.txt'));\nconsole.log(SaveResourceFile('j', 'out.txt', 'written', -1));\nconsole.log(LoadResourceFile('j', '../../x') === null || LoadResourceFile('j', '../../x') === undefined);\n",
    )
    .unwrap();
    let root = base.join("resources");
    let mut m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let o = m.run_line("ensure j").unwrap().unwrap();
    assert!(o.ok(), "{:?}", o.events);
    let log: Vec<String> = m.runtime_mut().take_log().into_iter().filter(|l| !l.error).map(|l| l.text).collect();
    assert_eq!(log, vec!["from js", "true", "true"], "{log:?}");
    assert_eq!(std::fs::read_to_string(d.join("out.txt")).unwrap(), "written");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn scripts_cannot_write_programs_the_server_would_run() {
    let (base, mut m) = setup(&["a"]);
    std::fs::write(base.join("resources/a/Lib.net.dll"), "theirs").unwrap();
    let out = eval(
        &mut m,
        "a",
        r#"
        local function code(ok, why, n) return ok and 'ESCAPED' or n end
        print(code(io.open('Lib.net.dll', 'a')), code(io.open('new.NET.DLL', 'w')), io.open('Lib.net.dll'):read('a'))
        io.open('x', 'w'):close()
        print(code(os.rename('x', 'x.net.dll')), code(os.rename('x', 'data/y.dll')))
        print(SaveResourceFile('a', 'z.net.dll', 'MZ', -1))
        "#,
    );
    assert_eq!(out[..2], ["13\t13\ttheirs", "13\t13"], "{out:?}");
    assert_eq!(out.last().unwrap(), "false");
    assert!(!base.join("resources/a/z.net.dll").exists());
}

#[test]
fn a_flood_of_lines_ends_with_the_time_budget() {
    let (_base, mut m) = setup(&["a"]);
    let out = eval(&mut m, "a", "io.write(('\\n'):rep(200000)) io.write(('x'):rep(20000), '\\n') print('after')");
    assert_eq!(out.len(), 200_004);
    assert_eq!(out[200_000..].iter().map(String::len).collect::<Vec<_>>(), [8192, 8192, 3616, 5]);
}

#[test]
fn files_out_of_sight_are_closed_and_numbers_keep_their_kind() {
    let (_base, mut m) = setup(&["a"]);
    let out = eval(
        &mut m,
        "a",
        r#"
        for i = 1, 500 do assert(io.open('data/config.json')) end
        local f = io.open('n', 'w') f:write('3.5e2 7 0x1F 0x1p4 -2 1e1') f:close()
        print(io.open('n'):read('n', 'n', 'n', 'n', 'n', 'n'))
        "#,
    );
    assert_eq!(out, ["350.0\t7\t31\t16.0\t-2\t10.0"]);
}
