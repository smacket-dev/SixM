//! `require`, packages and SixM's versions of Node.js's built-in modules, in server JavaScript.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

fn put(base: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let p = base.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

/// A server folder with one resource, `app`, of `files`; its script is `main.js`. Not started yet.
fn server(files: &[(&str, &str)], limits: Limits) -> (PathBuf, Manager<LuaRuntime>) {
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::temp_dir().join(format!("sixm-node-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&base);
    let res = base.join("resources");
    put(&res.join("app"), &[("fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'main.js'\n")]);
    put(&res.join("app"), files);
    std::fs::write(base.join("secret.txt"), "outside").unwrap();
    let m = Manager::new(&res, LuaRuntime::new(&res, limits));
    (base, m)
}

fn slow() -> Limits {
    Limits { call: Duration::from_secs(20), start: Duration::from_secs(20), ..Limits::default() }
}

fn log(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    m.runtime_mut().take_log().into_iter().map(|l| format!("{}{}", if l.error { "ERROR " } else { "" }, l.text)).collect()
}

/// Ticks until a line says `until`, or ten seconds.
fn wait(m: &mut Manager<LuaRuntime>, until: &str) -> Vec<String> {
    let (start, mut out) = (Instant::now(), Vec::new());
    loop {
        out.extend(log(m));
        if out.iter().any(|l| l == until) {
            return out;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no {until:?} in {out:#?}");
        m.runtime_mut().tick(start.elapsed().as_millis() as u64 + 1);
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Starts `app` and gives what it logged.
fn run(files: &[(&str, &str)]) -> Vec<String> {
    let (base, mut m) = server(files, slow());
    assert!(m.run_line("ensure app").unwrap().unwrap().ok());
    let out = log(&mut m);
    let _ = std::fs::remove_dir_all(base);
    out
}

/// Runs a script of assertions that logs `done` at the end, now or some ticks later.
fn check(script: &str) {
    let (base, mut m) = server(&[("main.js", script)], slow());
    assert!(m.run_line("ensure app").unwrap().unwrap().ok());
    let out = wait(&mut m, "done");
    assert_eq!(out, ["done"]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_resource_requires_its_own_files_and_json() {
    let out = run(&[
        ("main.js", "const a = require('./lib/a'); console.log(a.name, a.b.deep, require('./data.json').x, require('./lib').index);
            console.log(require('./lib/a') === a, require('./lib/../lib/a.js') === a, typeof module, typeof exports);"),
        ("lib/a.js", "exports.name = 'a'; exports.b = require('./b'); exports.where = __filename;"),
        ("lib/b.js", "module.exports = { deep: require('path').basename(__dirname) };"),
        ("lib/index.js", "#!/usr/bin/env node\nmodule.exports = { index: this === module.exports };"),
        ("data.json", "\u{feff}{\"x\": 5}"),
    ]);
    assert_eq!(out, ["a lib 5 true", "true true undefined function"]);
}

#[test]
fn a_script_requires_from_its_own_folder_while_it_starts() {
    let out = run(&[
        ("fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'src/main.js', 'main.js' }\n"),
        ("src/main.js", "console.log(require('./near'), require('./src/near'));"),
        ("src/near.js", "module.exports = 'near';"),
        ("main.js", "try { require('./near') } catch (e) { console.log(e.code, e.message) }"),
    ]);
    assert_eq!(out, ["near near", "MODULE_NOT_FOUND Cannot find module './near'"]);
}

#[test]
fn modules_that_need_each_other_see_what_is_there_so_far() {
    // The example of nodejs.org/api/modules.html#cycles.
    let out = run(&[
        ("main.js", "const a = require('./a'), b = require('./b'); console.log(a.done, b.done);"),
        ("a.js", "exports.done = false; const b = require('./b'); console.log('in a, b.done =', b.done); exports.done = true;"),
        ("b.js", "exports.done = false; const a = require('./a'); console.log('in b, a.done =', a.done); exports.done = true;"),
    ]);
    assert_eq!(out, ["in b, a.done = false", "in a, b.done = true", "true true"]);
}

#[test]
fn packages_follow_main_and_exports() {
    let out = run(&[
        ("main.js", r#"
            const t = (id) => { try { return JSON.stringify(require(id)); } catch (e) { return e.code; } };
            for (const id of ['old', 'old/lib/x', 'plain', '@s/new', '@s/new/feature', '@s/new/sub/one', '@s/new/sub/hidden/x', '@s/new/lib/main.js', 'nested', 'sugar', 'bad', 'gone', 'broken', 'inner'])
                console.log(id, t(id));
            console.log(require.resolve('old').endsWith('main.js'), require.resolve('fs'));
        "#),
        ("package.json", r##"{ "imports": { "#inner": "./inner.js" } }"##),
        ("inner.js", "module.exports = 'inner';"),
        ("node_modules/old/package.json", r#"{ "main": "./lib/main" }"#),
        ("node_modules/old/lib/main.js", "module.exports = 'old main';"),
        ("node_modules/old/lib/x.json", "\"x\""),
        ("node_modules/plain/index.js", "module.exports = 'index';"),
        ("node_modules/@s/new/package.json", r#"{ "exports": { ".": { "import": "./no.mjs", "require": "./lib/main.js" }, "./feature": ["./feature.js"], "./sub/*": "./lib/sub/*.js", "./sub/hidden/*": null } }"#),
        ("node_modules/@s/new/lib/main.js", "module.exports = 'new main';"),
        ("node_modules/@s/new/lib/sub/one.js", "module.exports = 'one';"),
        ("node_modules/@s/new/feature.js", "module.exports = 'feature';"),
        ("node_modules/nested/index.js", "module.exports = [require('old'), require('dep')];"),
        ("node_modules/nested/node_modules/old/index.js", "module.exports = 'its own old';"),
        ("node_modules/dep/index.js", "module.exports = 'dep';"),
        ("node_modules/sugar/package.json", r#"{ "exports": "./s.js" }"#),
        ("node_modules/sugar/s.js", "module.exports = 'sugar';"),
        ("node_modules/bad/package.json", r#"{ "exports": "./../../inner.js" }"#),
        ("node_modules/broken/package.json", "{"),
        ("node_modules/inner/index.js", "module.exports = 'package inner';"),
    ]);
    assert_eq!(out, [
        "old \"old main\"", "old/lib/x \"x\"", "plain \"index\"", "@s/new \"new main\"", "@s/new/feature \"feature\"", "@s/new/sub/one \"one\"",
        "@s/new/sub/hidden/x ERR_PACKAGE_PATH_NOT_EXPORTED", "@s/new/lib/main.js ERR_PACKAGE_PATH_NOT_EXPORTED", "nested [\"its own old\",\"dep\"]",
        "sugar \"sugar\"", "bad ERR_INVALID_PACKAGE_TARGET", "gone MODULE_NOT_FOUND", "broken ERR_INVALID_PACKAGE_CONFIG", "inner \"package inner\"", "true fs",
    ]);
}

#[test]
fn what_cannot_run_says_so() {
    let out = run(&[
        ("main.js", r#"
            for (const id of ['./esm.mjs', './typed/a.js', './looks.js', './addon.node', './bad.json', './throws', './throws', 'child_process', 'cluster', 'worker_threads', 'vm', 'node:nope'])
                try { require(id); console.log('loaded', id); } catch (e) { console.log(id, e.code || e.name, e.message.split('\n')[0]); }
        "#),
        ("esm.mjs", "export default 1;"),
        ("typed/package.json", r#"{ "type": "module" }"#),
        ("typed/a.js", "export default 1;"),
        ("looks.js", "import x from 'y';"),
        ("addon.node", "\u{7f}ELF"),
        ("bad.json", "{ nope }"),
        ("throws.js", "globalThis.n = (globalThis.n || 0) + 1; throw new Error('attempt ' + n);"),
    ]);
    for (line, parts) in out.iter().zip([
        &["./esm.mjs ERR_REQUIRE_ESM", "is an ES module"][..], &["./typed/a.js ERR_REQUIRE_ESM"], &["./looks.js SyntaxError", "looks like an ES module"],
        &["./addon.node ERR_DLOPEN_FAILED", "native add-ons"], &["./bad.json SyntaxError", "bad.json: "], &["./throws Error attempt 1"], &["./throws Error attempt 2"],
        &["child_process ERR_SIXM_UNSUPPORTED_MODULE", "can't start programs"], &["cluster ERR_SIXM_UNSUPPORTED_MODULE"],
        &["worker_threads ERR_SIXM_UNSUPPORTED_MODULE"], &["vm ERR_SIXM_UNSUPPORTED_MODULE", "doesn't have it"], &["node:nope ERR_SIXM_UNSUPPORTED_MODULE"],
    ]) {
        assert!(parts.iter().all(|p| line.contains(p)), "{line}: {parts:?}");
    }
    assert_eq!(out.len(), 12);
}

#[test]
fn modules_only_packages_load_say_what_is_missing_when_used() {
    check(r#"
        const assert = require('assert'), net = require('net'), code = 'ERR_SIXM_UNSUPPORTED';
        assert.throws(() => net.connect(80), { code, message: /no raw network connections/ }); assert.throws(() => new net.Socket(), { code });
        assert.throws(() => new (class extends net.Socket {})(), { code }); assert.throws(() => require('dns').lookup('a', () => {}), { code });
        assert.throws(() => require('zlib').gzipSync('a'), { code }); assert.throws(() => require('tls').connect({}), { code }); assert.throws(() => require('node:http2').connect(''), { code });
        assert.deepStrictEqual(['1.2.3.4', '1.2.3', '::1', '1.2.3.256', 'a:b', '01.2.3.4', '1.2.3.4.'].map(net.isIP), [4, 0, 6, 0, 0, 0, 0]);
        const p = require('punycode'); assert.strictEqual(p.encode('mañana'), 'maana-pta'); assert.strictEqual(p.decode('maana-pta'), 'mañana');
        assert.strictEqual(p.toASCII('例え.テスト'), 'xn--r8jz45g.xn--zckzah'); assert.strictEqual(p.toUnicode('xn--r8jz45g.xn--zckzah'), '例え.テスト');
        assert.throws(() => require('stubs'), { code: 'MODULE_NOT_FOUND' });
        console.log('done');
    "#);
}

#[test]
fn a_failure_somebody_catches_is_not_reported() {
    let out = run(&[("main.js", "const f = async () => { throw new Error('x') }; f().catch(() => console.log('caught')); f(); Promise.reject(new Error('y')).then(() => {});")]);
    assert_eq!(out, ["caught", "ERROR unhandled promise rejection: x", "ERROR unhandled promise rejection: y"]);
}

#[test]
fn an_error_in_a_module_names_its_file_and_line() {
    let out = run(&[("main.js", "require('./m')"), ("m.js", "\n\nthrow new Error('here');")]);
    assert!(out[0].contains("here") && out[0].contains("m.js:3"), "{out:?}");
}

#[test]
fn require_never_leaves_the_resource() {
    let (base, mut m) = server(&[
        ("main.js", r#"
            const out = require('path').resolve('..', '..');
            for (const id of ['../other/s.js', '../../secret.txt', out + '/secret.txt', '@other/s.js', './link/s.js', 'evil', '/etc/passwd', 'C:\\Windows\\win.ini', '\\\\localhost\\c$\\x'])
                try { console.log('LOADED', id, require(id)); } catch (e) { console.log(e.code); }
        "#),
        ("node_modules/evil/package.json", r#"{ "main": "../../../other/s.js" }"#),
    ], slow());
    put(&base.join("resources/other"), &[("fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\n"), ("s.js", "module.exports = 'stolen';")]);
    #[cfg(unix)]
    std::os::unix::fs::symlink(base.join("resources/other"), base.join("resources/app/link")).unwrap();
    let _ = m.run_line("refresh");
    assert!(m.run_line("ensure app").unwrap().unwrap().ok());
    let out = log(&mut m);
    assert_eq!(out, ["MODULE_NOT_FOUND"; 9]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_restart_reads_modules_again() {
    let (base, mut m) = server(&[("main.js", "console.log(require('./v'))"), ("v.js", "module.exports = 1")], slow());
    assert!(m.run_line("ensure app").unwrap().unwrap().ok());
    assert_eq!(log(&mut m), ["1"]);
    put(&base.join("resources/app"), &[("v.js", "module.exports = 2")]);
    assert!(m.run_line("restart app").unwrap().unwrap().ok());
    assert_eq!(log(&mut m).last().unwrap(), "2");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_module_that_never_ends_is_stopped() {
    let limits = Limits { start: Duration::from_millis(300), ..Limits::default() };
    let (base, mut m) = server(&[("main.js", "try { require('./loop') } catch (e) {} console.log('went on')"), ("loop.js", "for (;;) {}")], limits);
    let _ = m.run_line("ensure app");
    let out = log(&mut m);
    assert!(out.len() == 1 && out[0].contains("time budget"), "{out:?}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn paths_events_and_queries() {
    check(r#"
        const assert = require('assert'), path = require('path'), EventEmitter = require('events'), qs = require('querystring'), { StringDecoder } = require('string_decoder');
        const p = path.posix, w = path.win32;
        assert.strictEqual(p.join('/a', '..', 'b', './c//d', '..'), '/b/c');
        assert.strictEqual(p.normalize('a/../../b/'), '../b/');
        assert.strictEqual(p.resolve('/a/b', '../c', './d'), '/a/c/d');
        assert.strictEqual(p.relative('/data/a/b', '/data/c/d'), '../../c/d');
        assert.deepStrictEqual(p.parse('/home/u/file.tar.gz'), { root: '/', dir: '/home/u', base: 'file.tar.gz', ext: '.gz', name: 'file.tar' });
        assert.deepStrictEqual([p.basename('/a/b.html', '.html'), p.dirname('/a/b/c'), p.extname('.index'), p.extname('a.'), p.isAbsolute('a')], ['b', '/a/b', '', '.', false]);
        assert.strictEqual(w.join('C:\\a', '..', 'b/c'), 'C:\\b\\c');
        assert.strictEqual(w.resolve('C:\\a', '\\b'), 'C:\\b');
        assert.deepStrictEqual([w.isAbsolute('C:/x'), w.isAbsolute('C:x'), w.basename('C:\\a\\b.txt'), w.dirname('C:\\a\\b')], [true, false, 'b.txt', 'C:\\a']);
        assert.strictEqual(require('path/posix'), p);

        class E extends EventEmitter {}
        const e = new E(), seen = [];
        e.on('x', (...a) => seen.push(a)); e.once('x', () => seen.push('once')); e.prependListener('x', () => seen.push('first'));
        assert.strictEqual(e.emit('x', 1, 2), true); e.emit('x', 3);
        assert.deepStrictEqual(seen, ['first', [1, 2], 'once', 'first', [3]]);
        assert.strictEqual(e.emit('nothing'), false);
        assert.throws(() => e.emit('error', new Error('boom')), /boom/);
        assert.strictEqual(e.listenerCount('x'), 2);
        e.removeAllListeners(); assert.deepStrictEqual(e.eventNames(), []);
        assert.strictEqual(EventEmitter.EventEmitter, EventEmitter);

        assert.deepStrictEqual({ ...qs.parse('a=1&b=2&a=3&c=%20x+y&d') }, { a: ['1', '3'], b: '2', c: ' x y', d: '' });
        assert.strictEqual(qs.stringify({ a: [1, 2], b: 'x y&', c: true }), 'a=1&a=2&b=x%20y%26&c=true');

        const d = new StringDecoder('utf8'), euro = Buffer.from('€');
        assert.strictEqual(d.write(euro.subarray(0, 1)) + d.write(euro.subarray(1, 2)) + d.write(euro.subarray(2)), '€');
        EventEmitter.once(e, 'later').then(([v]) => { assert.strictEqual(v, 7); console.log('done'); });
        e.emit('later', 7);
    "#);
}

#[test]
fn buffers() {
    check(r#"
        const assert = require('assert'), b = Buffer;
        assert(b.from('x') instanceof Uint8Array && b.isBuffer(b.from('x')) && !b.isBuffer(new Uint8Array(1)));
        assert.strictEqual(b.from('héllo').toString('base64'), 'aMOpbGxv');
        assert.strictEqual(b.from('aMOpbGxv', 'base64').toString(), 'héllo');
        assert.strictEqual(b.from('ff00zz', 'hex').toString('hex'), 'ff00');
        assert.strictEqual(b.concat([b.from('a'), b.from('bc')]).toString(), 'abc');
        assert.strictEqual(b.concat([b.from('abc')], 2).toString(), 'ab');
        assert.strictEqual(b.alloc(5, 'ab').toString(), 'ababa');
        assert.strictEqual(b.byteLength('€'), 3);
        const s = b.from('hello'), t = s.slice(1, 3); t[0] = 65;
        assert.strictEqual(s.toString(), 'hAllo');
        assert(b.isBuffer(t) && b.isBuffer(s.map((x) => x)));
        assert.deepStrictEqual([s.indexOf('l'), s.lastIndexOf('l'), s.includes('lo'), s.indexOf(b.from('zz')), s.indexOf(111)], [2, 3, true, -1, 4]);
        const n = b.alloc(24);
        assert.strictEqual(n.writeUInt32BE(0xdeadbeef, 0), 4); assert.strictEqual(n.readUInt32BE(0), 0xdeadbeef); assert.strictEqual(n.readUInt32LE(), 0xefbeadde);
        n.writeInt16LE(-2, 4); assert.strictEqual(n.readInt16LE(4), -2);
        n.writeDoubleLE(1.5, 8); assert.strictEqual(n.readDoubleLE(8), 1.5);
        n.writeUIntBE(0x123456789a, 16, 5); assert.strictEqual(n.readUIntBE(16, 5), 0x123456789a);
        n.writeIntLE(-5, 16, 6); assert.strictEqual(n.readIntLE(16, 6), -5);
        n.writeBigInt64BE(-7n, 0); assert.strictEqual(n.readBigInt64BE(0), -7n);
        assert.throws(() => n.readInt8(24), { code: 'ERR_OUT_OF_RANGE' });
        assert.throws(() => n.writeUInt8(256), { code: 'ERR_OUT_OF_RANGE' });
        assert.throws(() => b.from('x', 'nope'), { code: 'ERR_UNKNOWN_ENCODING' });
        assert.throws(() => b.from(5), TypeError);
        assert.strictEqual(JSON.stringify(b.from('hi')), '{"type":"Buffer","data":[104,105]}');
        assert(b.from(JSON.parse(JSON.stringify(b.from('hi')))).equals(b.from('hi')));
        assert.strictEqual(b.compare(b.from('a'), b.from('b')), -1);
        assert.strictEqual(b.from('ab').copy(n, 1), 2);
        assert.strictEqual(b.alloc(2).write('€'), 0);
        assert.strictEqual(require('util').inspect(b.from('hi')), '<Buffer 68 69>');
        assert.strictEqual(b.from([1, 2, 3, 4]).swap16().toString('hex'), '02010403');
        assert.strictEqual(b(3).length, 3); assert.strictEqual(new b('q').toString(), 'q');
        assert.strictEqual(atob(btoa('hey')), 'hey');
        assert.strictEqual(new TextDecoder().decode(new TextEncoder().encode('é')), 'é');
        assert.strictEqual(b.from('\ud800').toString('hex'), 'efbfbd');
        // A buffer whose memory is gone.
        const gone = b.from('gone'); const u = new Uint8Array(4); u.buffer.transfer();
        for (const f of [() => require('fs').writeFileSync('x', u), () => b.from('x').equals(u), () => require('crypto').createHash('md5').update(u).digest()]) try { f(); } catch (_) {}
        Object.defineProperty(gone, 'length', { value: 'x' }); try { gone.toString(); } catch (_) {}
        console.log('done');
    "#);
}

#[test]
fn util_and_assert() {
    check(r#"
        const assert = require('assert'), util = require('util');
        const i = util.inspect;
        assert.strictEqual(i({ a: 1, b: 'x', c: [1, , 3], d: null, 'e-f': undefined }), "{ a: 1, b: 'x', c: [ 1, <1 empty item>, 3 ], d: null, 'e-f': undefined }");
        assert.strictEqual(i(new Map([[1, { a: 2 }]])), 'Map(1) { 1 => { a: 2 } }');
        assert.strictEqual(i(new Set(['a'])), "Set(1) { 'a' }");
        assert.strictEqual(i({ a: { b: { c: { d: 1 } } } }), '{ a: { b: { c: [Object] } } }');
        assert.strictEqual(i(class A {}), '[class A]'); assert.strictEqual(i(function f() {}), '[Function: f]');
        assert.strictEqual(i(Object.create(null)), '[Object: null prototype] {}');
        assert.strictEqual(i("it's"), `"it's"`);
        const c = {}; c.self = c; assert.match(i(c), /Circular/);
        assert.strictEqual(util.format('%s %d %i %j %% %o', 'a', 1.5, 2.7, { x: 1 }, 'q', 'rest'), "a 1.5 2 {\"x\":1} % 'q' rest");
        assert.strictEqual(util.format('a', { b: 1 }), 'a { b: 1 }');
        assert(util.isDeepStrictEqual({ a: [new Date(1), /x/g] }, { a: [new Date(1), /x/g] })); assert(!util.isDeepStrictEqual([1], ['1']));
        assert(util.types.isPromise(Promise.resolve())); assert(util.types.isAsyncFunction(async () => {}));
        function Old() {} function New() {} util.inherits(New, Old); assert(new New() instanceof Old); assert.strictEqual(New.super_, Old);

        assert.throws(() => assert.strictEqual(1, 2), { name: 'AssertionError', code: 'ERR_ASSERTION', actual: 1, expected: 2 });
        assert.throws(() => assert.deepStrictEqual({ a: 1 }, { a: '1' })); assert.deepEqual({ a: 1 }, { a: '1' });
        assert.throws(() => assert(false, 'why'), /why/); assert.throws(() => assert.throws(() => {}), /Missing expected exception/);
        assert.throws(() => assert.strict.equal(1, '1')); assert.equal(1, '1'); assert.doesNotThrow(() => {}); assert.ifError(null);
        assert.deepStrictEqual(new Set([{ a: 1 }]), new Set([{ a: 1 }])); assert.notDeepStrictEqual(new Map([[1, 2]]), new Map([[1, 3]]));
        const old = (x, cb) => setTimeout(() => (x ? cb(null, x) : cb(new Error('no'))), 1);
        (async () => {
            assert.strictEqual(await util.promisify(old)(5), 5);
            await assert.rejects(util.promisify(old)(0), /no/);
            await util.promisify(setTimeout)(1);
            await new Promise((r) => util.callbackify(async (x) => x + 1)(1, (e, v) => { assert.strictEqual(v, 2); r(); }));
            const t = require('timers').setTimeout(() => {}, 5); t.unref(); clearTimeout(t);
            await require('timers/promises').setTimeout(1);
            process.nextTick((x) => { assert.strictEqual(x, 1); console.log('done'); }, 1);
        })().catch((e) => console.error(e));
    "#);
}

#[test]
fn urls() {
    check(r#"
        const assert = require('assert'), url = require('url');
        const u = new URL('../x?q=1&q=2#h', 'https://user:p%40ss@Example.com:8080/a/b/c');
        assert.strictEqual(u.href, 'https://user:p%40ss@example.com:8080/a/x?q=1&q=2#h');
        assert.deepStrictEqual([u.host, u.port, u.origin, u.pathname, u.search, u.hash, u.password], ['example.com:8080', '8080', 'https://example.com:8080', '/a/x', '?q=1&q=2', '#h', 'p%40ss']);
        assert.deepStrictEqual(u.searchParams.getAll('q'), ['1', '2']);
        u.searchParams.append('z', 'a b&'); assert.strictEqual(u.search, '?q=1&q=2&z=a+b%26');
        u.search = '?only=1'; assert.strictEqual(u.searchParams.get('only'), '1'); assert.strictEqual(u.searchParams.get('q'), null);
        u.port = '443'; assert.strictEqual(u.port, ''); u.pathname = '/new path'; assert.strictEqual(u.pathname, '/new%20path');
        assert.throws(() => new URL('nope'), { code: 'ERR_INVALID_URL' }); assert(!URL.canParse('nope'));
        assert.strictEqual(new URL('https://münchen.de').hostname, 'xn--mnchen-3ya.de');
        assert.strictEqual(String(new URLSearchParams({ a: 1, b: "it's" })), 'a=1&b=it%27s');
        assert.strictEqual(JSON.stringify({ u: new URL('http://a') }), '{"u":"http://a/"}');
        const p = url.parse('http://user:pw@host.com:81/p/a?x=1&y=2#z', true);
        assert.deepStrictEqual([p.protocol, p.auth, p.host, p.port, p.hostname, p.pathname, p.path, p.query.y, p.hash], ['http:', 'user:pw', 'host.com:81', '81', 'host.com', '/p/a', '/p/a?x=1&y=2', '2', '#z']);
        assert.strictEqual(url.parse('/just/path?a=1').pathname, '/just/path');
        assert.strictEqual(url.format({ protocol: 'https', hostname: 'a.b', pathname: 'x', query: { q: 1 } }), 'https://a.b/x?q=1');
        assert.strictEqual(url.resolve('http://a.com/b/c', '../d'), 'http://a.com/d'); assert.strictEqual(url.resolve('/one/two', 'three'), '/one/three');
        assert.strictEqual(url.fileURLToPath(url.pathToFileURL(__path('a b#c.txt'))), __path('a b#c.txt'));
        function __path(n) { return require('path').resolve(n); }
        console.log('done');
    "#);
}

#[test]
fn crypto_hashes_and_random_bytes() {
    check(r#"
        const assert = require('assert'), crypto = require('node:crypto');
        assert.strictEqual(crypto.createHash('sha256').update('a').update(Buffer.from('bc')).digest('hex'), 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad');
        assert.strictEqual(crypto.createHash('md5').update('abc').digest('base64'), 'kAFQmDzST7DWlj99KOF/cg==');
        assert.strictEqual(crypto.createHmac('SHA256', 'Jefe').update('what do ya want for nothing?').digest('hex'), '5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843');
        const h = crypto.createHash('sha1').update('a'); const c = h.copy(); h.update('b'); assert.notStrictEqual(h.digest('hex'), c.digest('hex'));
        assert.throws(() => h.digest(), { code: 'ERR_CRYPTO_HASH_FINALIZED' }); assert.throws(() => crypto.createHash('nope'), /Invalid digest/);
        const r = crypto.randomBytes(16); assert.strictEqual(r.length, 16); assert(!r.equals(crypto.randomBytes(16)));
        assert.match(crypto.randomUUID(), /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
        for (let i = 0; i < 100; i++) { const n = crypto.randomInt(3, 6); assert(n >= 3 && n < 6); }
        assert(crypto.timingSafeEqual(Buffer.from('a'), Buffer.from('a'))); assert.throws(() => crypto.timingSafeEqual(Buffer.from('a'), Buffer.from('ab')));
        assert.throws(() => crypto.randomBytes(1e9), RangeError);
        assert.throws(() => crypto.createCipheriv('aes-256-cbc', '', ''), { code: 'ERR_SIXM_UNSUPPORTED' });
        globalThis.crypto.getRandomValues(new Uint32Array(4));
        crypto.randomBytes(4, (e, b) => { assert.strictEqual(e, null); assert.strictEqual(b.length, 4); console.log('done'); });
    "#);
}

#[test]
fn files_three_ways() {
    check(r#"
        const assert = require('assert'), fs = require('fs'), path = require('path'), fsp = require('fs/promises');
        fs.mkdirSync('data/deep', { recursive: true }); fs.writeFileSync('data/a.txt', 'one'); fs.appendFileSync('data/a.txt', Buffer.from(' two'));
        assert.strictEqual(fs.readFileSync('data/a.txt', 'utf8'), 'one two'); assert(Buffer.isBuffer(fs.readFileSync(path.join(process.cwd(), 'data/a.txt'))));
        assert.strictEqual(fs.readFileSync('./data/deep/../a.txt', { encoding: 'utf8' }), 'one two');
        assert.deepStrictEqual(fs.readdirSync('data'), ['a.txt', 'deep']);
        assert.deepStrictEqual(fs.readdirSync('data', { withFileTypes: true }).map((d) => [d.name, d.isDirectory()]), [['a.txt', false], ['deep', true]]);
        const s = fs.statSync('data/a.txt'); assert(s.isFile() && s.size === 7 && Math.abs(Date.now() - s.mtimeMs) < 60000 && s.mtime instanceof Date);
        assert(fs.existsSync('data') && !fs.existsSync('nope'));
        assert.throws(() => fs.readFileSync('nope'), (e) => e.code === 'ENOENT' && e.syscall === 'open' && /^ENOENT: /.test(e.message) && e instanceof Error);
        assert.throws(() => fs.mkdirSync('data'), { code: 'EEXIST' }); assert.throws(() => fs.rmdirSync('data'), { code: 'ENOTEMPTY' });
        assert.throws(() => fs.writeFileSync('data/a.txt', 'x', { flag: 'wx' }), { code: 'EEXIST' }); assert.throws(() => fs.writeFileSync('x', {}), TypeError);
        assert.strictEqual(fs.statSync('nope', { throwIfNoEntry: false }), undefined);
        fs.copyFileSync('data/a.txt', 'data/b.txt'); fs.renameSync('data/b.txt', 'data/deep/c.txt'); fs.cpSync('data', 'copy', { recursive: true });
        assert.deepStrictEqual(fs.readdirSync('copy', { recursive: true }).map((x) => x.replaceAll('\\', '/')), ['a.txt', 'deep', 'deep/c.txt']);
        fs.unlinkSync('copy/a.txt'); fs.rmSync('copy', { recursive: true }); fs.rmSync('copy', { force: true }); assert(!fs.existsSync('copy'));
        const fd = fs.openSync('data/fd', 'w+'); assert.strictEqual(fs.writeSync(fd, 'hello'), 5); const b = Buffer.alloc(3);
        assert.strictEqual(fs.readSync(fd, b, 0, 3, 1), 3); assert.strictEqual(b.toString(), 'ell'); fs.ftruncateSync(fd, 2); assert.strictEqual(fs.fstatSync(fd).size, 2); fs.closeSync(fd);
        assert.throws(() => fs.closeSync(fd), { code: 'EBADF' }); assert.throws(() => fs.symlinkSync('a', 'b'), { code: 'ERR_SIXM_UNSUPPORTED' });
        let order = [];
        fs.readFile('data/a.txt', 'utf8', (e, text) => {
            order.push('callback'); assert.deepStrictEqual([e, text], [null, 'one two']); assert.deepStrictEqual(order, ['after', 'callback']);
            fs.readFile('nope', (e2) => { assert.strictEqual(e2.code, 'ENOENT'); go().catch((x) => console.error(x)); });
        });
        order.push('after');
        async function go() {
            await fsp.writeFile('data/p.json', '{"a":1}'); assert.strictEqual(JSON.parse(await fs.promises.readFile('data/p.json')).a, 1);
            await assert.rejects(fsp.readFile('nope'), { code: 'ENOENT' }); await fsp.access('data/p.json');
            const h = await fsp.open('data/h', 'w'); await h.write('abc'); await h.close();
            // A long chain goes on over many ticks instead of using up one's time.
            for (let i = 0; i < 3000; i++) await fsp.stat('data/h');
            const big = Buffer.alloc(300000, 'xyz');
            await require('stream/promises').pipeline(require('stream').Readable.from([big, 'end']), fs.createWriteStream('data/s'));
            assert.strictEqual(fs.statSync('data/s').size, 300003);
            let n = 0; for await (const c of fs.createReadStream('data/s')) n += c.length; assert.strictEqual(n, 300003);
            const parts = []; await new Promise((r, j) => fs.createReadStream('data/s', { encoding: 'utf8', start: 299999 }).on('data', (c) => parts.push(c)).on('end', r).on('error', j)); assert.strictEqual(parts.join(''), 'zend');
            await new Promise((r) => fs.createReadStream('nope').on('error', (e) => { assert.strictEqual(e.code, 'ENOENT'); r(); }));
            const up = new (require('stream').Transform)({ transform(c, _, cb) { cb(null, c.toString().toUpperCase()); } });
            fs.createReadStream('data/a.txt').pipe(up).pipe(fs.createWriteStream('data/up')).on('finish', () => { assert.strictEqual(fs.readFileSync('data/up', 'utf8'), 'ONE TWO'); console.log('done'); });
        }
    "#);
}

#[test]
fn files_never_leave_the_resource() {
    let (base, mut m) = server(&[("main.js", r#"
        const fs = require('fs'), path = require('path'), up = path.resolve('..', '..');
        const ways = ['../../secret.txt', '../other/s.js', up + '/secret.txt', up + '\\secret.txt', '@other/s.js', '@app/../other/s.js', 'link/s.js', 'file:///etc/passwd', '/etc/passwd', '/proc/self/environ', 'C:/Windows/win.ini', 'C:secret', '\\\\?\\C:\\x', '//localhost/c$/x', new URL('file:///etc/passwd'), Buffer.from('../../secret.txt'), 'a\0b'];
        const does = {
            read: (p) => fs.readFileSync(p), write: (p) => fs.existsSync('own') && fs.writeFileSync(p, 'x', { flag: 'r+' }), open: (p) => fs.openSync(p, 'r+'), stat: (p) => fs.statSync(p), list: (p) => fs.readdirSync(path.dirname(String(p))),
            copy: (p) => fs.copyFileSync(p, 'mine'), out: (p) => fs.copyFileSync('own', p), move: (p) => fs.renameSync(p, 'mine'), rm: (p) => fs.rmSync(p, { recursive: true }), real: (p) => fs.realpathSync(p),
        };
        fs.writeFileSync('own', 'x');
        for (const p of ways) for (const [k, f] of Object.entries(does)) {
            // A name with no folder is one in the resource's own.
            if (/^(C:secret|a\0b)$/.test(p) && (k === 'list' || k === 'out')) continue;
            try { f(p); if (!(process.platform !== 'win32' && /\\/.test(p) || /^C:/.test(p) && process.platform !== 'win32' || k === 'list' && p === 'file:///etc/passwd')) console.log('ESCAPED', k, String(p)); } catch (e) { if (!e.code) console.log('ODD', k, String(p), e.message); }
        }
        console.log('done');
    "#)], slow());
    put(&base.join("resources/other"), &[("fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\n"), ("s.js", "'theirs'")]);
    #[cfg(unix)]
    std::os::unix::fs::symlink(base.join("resources/other"), base.join("resources/app/link")).unwrap();
    let _ = m.run_line("refresh");
    assert!(m.run_line("ensure app").unwrap().unwrap().ok());
    assert_eq!(log(&mut m), ["done"]);
    assert_eq!(std::fs::read_to_string(base.join("secret.txt")).unwrap(), "outside");
    assert_eq!(std::fs::read_to_string(base.join("resources/other/s.js")).unwrap(), "'theirs'");
    let mut there: Vec<_> = std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().file_name()).collect();
    there.sort();
    assert_eq!(there, ["resources", "secret.txt"]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn floods_meet_the_limits_and_a_restart_does_not_reset_them() {
    let script = r#"
        const fs = require('fs'); let code = 'none', open = 0;
        try { for (;;) { fs.openSync('main.js'); open++; } } catch (e) { console.log(open, e.code); }
        // Refused before it reaches the disk, but counted: on a slow disk real files don't outrun what a second gives back.
        for (let i = 0; i < 100000 && code !== 'EAGAIN'; i++) try { fs.statSync('/nowhere'); } catch (e) { code = e.code; }
        console.log(code);
        try { fs.writeFileSync('big', Buffer.alloc(17 << 20)); } catch (e) { console.log(e.code); }
    "#;
    let (base, mut m) = server(&[("main.js", script)], slow());
    assert!(m.run_line("ensure app").unwrap().unwrap().ok());
    let out = log(&mut m);
    assert_eq!(out[..2], ["64 EMFILE", "EAGAIN"], "{out:?}");
    // What was open is closed, the rate stays used up.
    assert!(m.run_line("restart app").unwrap().unwrap().ok());
    let out = log(&mut m);
    assert!(out.iter().any(|l| l == "EAGAIN") && !out.iter().any(|l| l == "64 none"), "{out:?}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_scripts_own_code_inside_a_native_does_no_harm() {
    // Getters and setters of the script that run while SixM makes an error or reports a promise, and come back in.
    let out = run(&[("main.js", r#"
        const fs = require('fs');
        Promise.reject({ get message() { Promise.reject(1); return 'x'; } });
        const fd = fs.openSync('a.txt', 'w');
        let ran = 0;
        Object.defineProperty(Error.prototype, 'code', { configurable: true, set() { ran++; fs.fstatSync(fd); } });
        try { fs.readSync(fd, Buffer.alloc(4)); } catch (e) {}
        delete Error.prototype.code;
        let deep = 0;
        Object.defineProperty(Array.prototype, '0', { configurable: true, set() { if (deep++ < 1) fs.fstatSync(fd); } });
        try { fs.fstatSync(fd); } catch (e) {}
        delete Array.prototype[0];
        Error.prepareStackTrace = () => { ran++; return String(fs.fstatSync(fd).size); };
        try { fs.readSync(fd, Buffer.alloc(4)); } catch (e) { e.stack; }
        console.log(ran > 0);
    "#)]);
    assert_eq!(out[0], "true", "{out:?}");
    assert!(out[1..].iter().all(|l| l.starts_with("ERROR unhandled promise rejection: ")) && out.len() == 3, "{out:?}");
}

#[test]
fn long_native_work_ends_with_the_time_budget() {
    for work in [
        "crypto.createHash('sha512').update(big).digest()",
        "big.toString('latin1')",
        "Buffer.from(text, 'base64')",
        "fs.readdirSync('.')",
        "try { crypto.createHash('md5').update(big).digest() } catch (e) {}",
    ] {
        let script = format!(
            "const fs = require('fs'), crypto = require('crypto'), big = Buffer.alloc(1 << 20), text = 'A'.repeat(1 << 20);
            setTimeout(() => {{ console.log('begin'); for (;;) {{ {work} }} }}, 0);"
        );
        let (base, mut m) = server(&[("main.js", &script)], Limits { start: Duration::from_secs(20), call: Duration::from_millis(100), ..Limits::default() });
        assert!(m.run_line("ensure app").unwrap().unwrap().ok());
        let at = Instant::now();
        let mut out = Vec::new();
        for t in 1..5 {
            m.runtime_mut().tick(t * 10);
            out.extend(log(&mut m));
        }
        assert!(at.elapsed() < Duration::from_secs(5), "{work}: {:?}", at.elapsed());
        assert!(out.len() == 2 && out[0] == "begin" && out[1].contains("time budget"), "{work}: {out:?}");
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn deleting_an_open_file_wins_no_room() {
    let (base, mut m) = server(&[("main.js", r#"
        const fs = require('fs');
        let kept = 0, why = '';
        try {
            for (; kept < 40; kept++) {
                const fd = fs.openSync('tmp', 'w');
                fs.ftruncateSync(fd, 64 << 20);
                fs.unlinkSync('tmp');
                fs.ftruncateSync(fd, 0);
                fs.closeSync(fd);
                fs.truncateSync(fs.writeFileSync(`kept${kept}`, '') || `kept${kept}`, 64 << 20);
            }
        } catch (e) { why = e.code; }
        console.log(kept, why);
        // What is deleted and closed gives its room back.
        for (let i = 0; i < kept; i++) fs.unlinkSync(`kept${i}`);
        const fd = fs.openSync('late', 'w');
        fs.ftruncateSync(fd, 64 << 20);
        fs.unlinkSync('late');
        fs.closeSync(fd);
        for (let i = 0; i < 15; i++) { fs.writeFileSync('again' + i, ''); fs.truncateSync('again' + i, 64 << 20); }
        for (let i = 0; i < 15; i++) fs.unlinkSync('again' + i);
        console.log('done');
    "#)], slow());
    assert!(m.run_line("ensure app").unwrap().unwrap().ok());
    let out = log(&mut m);
    assert_eq!(out, ["15 ENOSPC", "done"]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn streams_in_a_pipeline_with_functions_and_hashes() {
    check(r#"
        const { pipeline, Readable, Writable, Transform } = require('stream');
        const { pipeline: wait } = require('stream/promises');
        const assert = require('assert'), crypto = require('crypto'), fs = require('fs'), util = require('util');
        (async () => {
            const into = (list) => new Writable({ write(c, e, cb) { list.push(String(c)); cb(); } });
            const upper = async function* (from) { for await (const c of from) yield String(c).toUpperCase(); };
            let got = [];
            await wait(Readable.from(['a', 'b']), upper, into(got));
            assert.deepStrictEqual(got, ['A', 'B']);
            assert.strictEqual(await wait(['a', 'b'], upper, async (from) => { let t = ''; for await (const c of from) t += c; return t; }), 'AB');
            assert.strictEqual(await wait(async function* () { yield 'x'; yield 'y'; }, async (from) => { for await (const c of from) return c; }), 'x');
            got = [];
            await new Promise((ok, no) => pipeline(Readable.from(['q']), upper, new Transform({ transform(c, e, cb) { cb(null, c + '!'); } }), into(got), (e) => (e ? no(e) : ok())));
            assert.deepStrictEqual(got, ['Q!']);
            await assert.rejects(wait(Readable.from(['a']), async function* () { throw new Error('mine'); }, into([])), /mine/);
            await assert.rejects(wait(Readable.from(['a']), async () => { throw new Error('last'); }), /last/);

            const h = crypto.createHash('md5');
            h.write('a');
            h.end('bc');
            assert.strictEqual(h.read().toString('hex'), '900150983cd24fb0d6963f7d28e17f72');
            fs.writeFileSync('abc', 'abc');
            const piped = fs.createReadStream('abc').pipe(crypto.createHash('md5').setEncoding('hex'));
            assert.strictEqual(await new Promise((ok) => piped.on('data', ok)), '900150983cd24fb0d6963f7d28e17f72');
            const hashed = crypto.createHash('md5');
            await wait(fs.createReadStream('abc'), hashed);
            assert.strictEqual(hashed.read().toString('hex'), '900150983cd24fb0d6963f7d28e17f72');

            const calls = [];
            const w = new Writable({ writev(items, cb) { calls.push(items.map((i) => String(i.chunk))); cb(); } });
            w.cork(); w.write('a'); w.write('b'); w.uncork();
            await new Promise((ok) => w.end(ok));
            assert.deepStrictEqual(calls, [['a', 'b']]);

            // Opened as it is, made if missing.
            const c = fs.constants;
            fs.writeFileSync('o', '0123');
            for (const name of ['o', 'fresh']) {
                const fd = fs.openSync(name, c.O_RDWR | c.O_CREAT);
                fs.writeSync(fd, 'ab', 0);
                fs.closeSync(fd);
            }
            assert.deepStrictEqual([fs.readFileSync('o', 'utf8'), fs.readFileSync('fresh', 'utf8')], ['ab23', 'ab']);
            assert.strictEqual(util.format('%s', Object.create(null)), '[Object: null prototype] {}');
            console.log('done');
        })().catch((e) => console.error(e));
    "#);
}

#[test]
fn a_package_with_both_kinds_of_modules_gives_the_one_require_can_load() {
    let out = run(&[
        ("main.js", "console.log(require('both'));"),
        ("node_modules/both/package.json", r#"{"exports": {".": {"module-sync": "./i.mjs", "require": "./i.cjs"}}}"#),
        ("node_modules/both/i.mjs", "export default 1;"),
        ("node_modules/both/i.cjs", "module.exports = 'common';"),
    ]);
    assert_eq!(out, ["common"]);
}

/// Answers `count` requests, one after the other, and gives what each sent.
fn web(answers: Vec<Vec<u8>>) -> (u16, std::thread::JoinHandle<Vec<Vec<u8>>>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let t = std::thread::spawn(move || {
        answers.into_iter().map(|answer| {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
            let (mut got, mut b) = (Vec::new(), [0; 4096]);
            while let Ok(n @ 1..) = s.read(&mut b) {
                got.extend_from_slice(&b[..n]);
            }
            s.write_all(&answer).unwrap();
            got
        }).collect()
    });
    (port, t)
}

#[test]
fn http_requests_go_through_the_guard() {
    let mut bin = b"HTTP/1.1 200 OK\r\nContent-Type: x/y\r\nSet-Cookie: a=1; Expires=Wed, 21 Oct 2026 07:28:00 GMT\r\nSet-Cookie: b=2\r\nContent-Length: 4\r\nConnection: close\r\n\r\n".to_vec();
    bin.extend([0, 0xff, 0x80, 0x41]);
    let missing = b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\ngone".to_vec();
    let moved = b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
    let (port, t) = web(vec![bin, missing, moved]);
    let script = r#"
        const http = require('http'), https = require('https'), assert = require('assert');
        const read = async (res) => { const c = []; for await (const x of res) c.push(x); return Buffer.concat(c); };
        const send = (o, data, mod = http) => new Promise((ok, no) => { const r = mod.request(o, ok); r.on('error', no); if (data) r.write(data); r.end(); });
        (async () => {
            let r = await send({ host: '127.0.0.1', port: PORT, path: '/up?x=1', method: 'post', headers: { 'X-A': 'b' } }, Buffer.from([0xff, 0, 0xfe]));
            assert.strictEqual(r.statusCode, 200); assert.strictEqual((await read(r)).toString('hex'), '00ff8041');
            assert.strictEqual(r.headers['content-type'], 'x/y');
            r = await new Promise((ok) => http.get('http://127.0.0.1:PORT/none', ok));
            assert.deepStrictEqual([r.statusCode, r.statusMessage, (await read(r)).toString()], [404, 'Not Found', 'gone']);
            r = await send('http://127.0.0.1:PORT/moved'); assert.strictEqual(r.statusCode, 302); assert.strictEqual(r.headers.location, 'http://169.254.169.254/'); r.resume();
            assert.throws(() => http.request('https://a.b/'), { code: 'ERR_INVALID_PROTOCOL' });
            assert.throws(() => http.createServer(() => {}), /SetHttpHandler/);
            const gone = http.get('http://127.0.0.1:1/'); gone.on('error', (x) => { assert.strictEqual(x.code, 'ECONNRESET'); console.log('done'); }); gone.abort();
        })().catch((e) => console.error(e));
    "#.replace("PORT", &port.to_string());
    let (base, mut m) = server(&[("main.js", &script)], slow());
    let mut policy = m.runtime().http_policy();
    policy.allow_private = true;
    m.runtime_mut().set_http_policy(policy);
    assert!(m.run_line("ensure app").unwrap().unwrap().ok());
    assert_eq!(wait(&mut m, "done"), ["done"]);
    let sent = t.join().unwrap();
    let first = String::from_utf8_lossy(&sent[0]).to_ascii_lowercase();
    assert!(first.starts_with("post /up?x=1 http/1.1\r\n") && first.contains("x-a: b\r\n") && first.contains("content-length: 3\r\n"), "{first}");
    assert!(sent[0].ends_with(&[0xff, 0, 0xfe]));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn http_refuses_private_addresses_by_default() {
    check(r#"
        const assert = require('assert');
        require('http').get('http://169.254.169.254/latest').on('error', (e) => {
            assert.strictEqual(e.code, 'EACCES', e.message); assert.match(e.message, /refused/); console.log('done');
        });
    "#);
}

/// `declare module 'x' { ... }` blocks of the typings, by name.
fn typed_modules() -> Vec<(String, String)> {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../sixm-js/types/node.d.ts")).unwrap();
    text.split("\ndeclare module '").skip(1).map(|b| {
        let (name, rest) = b.split_once('\'').unwrap();
        (name.to_string(), rest.split("\n}").next().unwrap().to_string())
    }).collect()
}

#[test]
fn the_typings_declare_what_the_modules_offer() {
    let out = run(&[("main.js", "for (const m of require('module').builtinModules) console.log(m, typeof require(m) === 'function' ? 'default' : '', ...Object.keys(require(m)));")]);
    assert!(out.len() > 30, "{out:?}");
    let typed = typed_modules();
    let mut missing = Vec::new();
    for line in &out {
        let mut words = line.split_whitespace();
        let module = words.next().unwrap();
        // Only refusals: better an error from the compiler.
        if ["dgram", "dns", "dns/promises", "http2", "tls", "zlib"].contains(&module) {
            continue;
        }
        let Some((_, body)) = typed.iter().find(|(n, _)| n == module) else {
            missing.push(module.to_string());
            continue;
        };
        // With what it takes from another (`export * from 'x'`, `import m = require('x')`).
        let from: Vec<&str> = typed.iter().filter(|(n, _)| body.contains(&format!("export * from '{n}'")) || body.contains(&format!("import m = require('{n}')"))).map(|(_, b)| b.as_str()).collect();
        let body = format!("{body} {}", from.join(" "));
        let known: std::collections::HashSet<&str> = body.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$').collect();
        missing.extend(words.filter(|w| *w != "default" && !known.contains(w)).map(|w| format!("{module}.{w}")));
    }
    assert!(missing.is_empty(), "add these to crates/sixm-js/types/node.d.ts: {missing:?}");
}
