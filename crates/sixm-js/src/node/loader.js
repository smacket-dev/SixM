// SixM: `require` for server scripts, from Node.js's public documentation of CommonJS modules and packages
// (nodejs.org/api/modules.html, packages.html). Runs once per resource, after prelude.js. `N` holds the runtime's
// native functions, `N.node` those for modules (node.rs); `H` is what prelude.js shares. docs/sixm/nodejs.md.
(function (N, H) {
    'use strict';
    const g = globalThis;
    const F = N.node;
    const own = Object.hasOwn;

    // An error with Node.js's `code`.
    H.error = (Type, code, message) => {
        const e = new Type(message);
        e.code = code;
        return e;
    };

    // Built-in modules. The files under node/ are compiled when first asked for.
    const files = new Set(F.names);
    files.delete('stubs');
    const made = new Map();
    const parts = {
        'assert/strict': () => builtIn('assert').strict,
        'constants': () => builtIn('fs').constants,
        'fs/promises': () => builtIn('fs').promises,
        'https': () => builtIn('http').https,
        'module': () => Module,
        'path/posix': () => builtIn('path').posix,
        'path/win32': () => builtIn('path').win32,
        'perf_hooks': () => ({ performance: g.performance }),
        'stream/promises': () => builtIn('stream').promises,
        'net': () => builtInFile('stubs').net,
        'tls': () => builtInFile('stubs').tls,
        'dns': () => builtInFile('stubs').dns,
        'dns/promises': () => builtInFile('stubs').dns.promises,
        'dgram': () => builtInFile('stubs').dgram,
        'http2': () => builtInFile('stubs').http2,
        'zlib': () => builtInFile('stubs').zlib,
        'sys': () => builtIn('util'),
        'timers/promises': () => builtIn('timers').promises,
        'tty': () => ({ isatty: () => false }),
        'util/types': () => builtIn('util').types,
    };
    const process = 'scripts can\'t start programs or workers in SixM';
    const refused = { child_process: process, cluster: process, worker_threads: process };
    // Node.js has these and SixM doesn't. A package of the same name in node_modules does instead.
    const absent = new Set([
        'async_hooks', 'diagnostics_channel', 'domain', 'inspector', 'readline', 'readline/promises', 'repl', 'sqlite',
        'stream/consumers', 'stream/web', 'test', 'trace_events', 'v8', 'vm', 'wasi',
    ]);
    const unsupported = (name, why) => H.error(Error, 'ERR_SIXM_UNSUPPORTED_MODULE', `Node.js's module '${name}' isn't available: ${why} (docs/sixm/nodejs.md)`);

    function builtIn(name) {
        if (files.has(name)) return builtInFile(name);
        const known = made.get(name);
        if (known) return known.exports;
        const module = { exports: {} };
        module.exports = parts[name]();
        made.set(name, module);
        return module.exports;
    }
    function builtInFile(name) {
        const known = made.get(name);
        if (known) return known.exports;
        const module = { exports: {} };
        // Known before it runs: two of them may need each other.
        made.set(name, module);
        F.built_in(name)(module.exports, builtIn, module, N, H);
        return module.exports;
    }
    H.builtIn = builtIn;
    const isBuiltIn = (name) => files.has(name) || own(parts, name);

    const path = builtIn('path');

    // Packages.
    const packages = new Map();
    const readPackage = (dir) => {
        let p = packages.get(dir);
        if (p !== undefined) return p;
        const file = path.join(dir, 'package.json');
        p = null;
        if (F.kind(file) === 1) {
            try {
                p = JSON.parse(text(file));
            } catch (e) {
                throw H.error(Error, 'ERR_INVALID_PACKAGE_CONFIG', `Invalid package config ${file}: ${e.message}`);
            }
            if (p === null || typeof p !== 'object') p = {};
        }
        packages.set(dir, p);
        return p;
    };
    const text = (file) => F.decode(F.read(file), 'utf8').replace(/^\ufeff/, '');
    // `dir` and the folders above it, up to the resource's own.
    const upwards = (dir) => {
        const out = [];
        for (let at = dir; ; at = path.dirname(at)) {
            out.push(at);
            if (at === root || at === path.dirname(at)) return out;
        }
    };
    const scopeOf = (dir) => {
        for (const at of upwards(dir)) {
            if (path.basename(at) === 'node_modules') return null;
            const pkg = readPackage(at);
            if (pkg) return { dir: at, pkg };
        }
        return null;
    };

    const extensions = ['.js', '.json', '.node'];
    const asFile = (p) => {
        if (F.kind(p) === 1) return p;
        for (const e of extensions) if (F.kind(p + e) === 1) return p + e;
        return null;
    };
    const asIndex = (p) => {
        for (const e of extensions) if (F.kind(path.join(p, 'index' + e)) === 1) return path.join(p, 'index' + e);
        return null;
    };
    const asFolder = (p) => {
        if (F.kind(p) !== 2) return null;
        const pkg = readPackage(p);
        if (pkg && typeof pkg.main === 'string' && pkg.main !== '') {
            const main = path.resolve(p, pkg.main);
            const found = asFile(main) || asIndex(main);
            if (found) return found;
        }
        return asIndex(p);
    };

    // `exports` and `imports` in package.json. Undefined: nothing matches; null: kept private.
    const conditions = new Set(['node', 'require', 'module-sync', 'default']);
    const badTarget = (dir, target) => H.error(Error, 'ERR_INVALID_PACKAGE_TARGET', `Invalid target ${JSON.stringify(target)} in ${path.join(dir, 'package.json')}`);
    const pick = (dir, target, star, imports) => {
        if (typeof target === 'string') {
            const filled = star === null ? target : target.replaceAll('*', () => star);
            if (!target.startsWith('./')) {
                if (!imports || target.startsWith('../') || target.startsWith('/')) throw badTarget(dir, target);
                return find(filled, dir);
            }
            const inside = (s) => s.split(/[\\/]/).every((p) => p !== '' && p !== '.' && p !== '..' && p.toLowerCase() !== 'node_modules');
            if (!inside(target.slice(2)) || (star !== null && !inside(star))) throw badTarget(dir, target);
            return path.join(dir, filled);
        }
        if (Array.isArray(target)) {
            let last;
            for (const t of target) {
                try {
                    const r = pick(dir, t, star, imports);
                    if (r) return r;
                    last = r;
                } catch (e) {
                    if (e.code !== 'ERR_INVALID_PACKAGE_TARGET') throw e;
                    last = null;
                }
            }
            return last;
        }
        if (target === null) return null;
        if (typeof target !== 'object') throw badTarget(dir, target);
        for (const key of Object.keys(target)) {
            if (!conditions.has(key)) continue;
            const r = pick(dir, target[key], star, imports);
            if (r !== undefined) return r;
        }
        return undefined;
    };
    const match = (dir, table, key, imports) => {
        if (own(table, key) && !key.includes('*')) return pick(dir, table[key], null, imports);
        // The longest text before the star wins.
        let best = null;
        for (const k of Object.keys(table)) {
            const at = k.indexOf('*');
            if (at < 0 || at !== k.lastIndexOf('*')) continue;
            const [head, tail] = [k.slice(0, at), k.slice(at + 1)];
            if (key.length < k.length || !key.startsWith(head) || !key.endsWith(tail)) continue;
            if (!best || head.length > best.head.length || (head.length === best.head.length && k.length > best.key.length)) {
                best = { key: k, head, star: key.slice(at, key.length - tail.length) };
            }
        }
        return best ? pick(dir, table[best.key], best.star, imports) : undefined;
    };
    const byExports = (dir, pkg, subpath) => {
        let table = pkg.exports;
        const keyed = table !== null && typeof table === 'object' && !Array.isArray(table) && Object.keys(table).some((k) => k.startsWith('.'));
        if (!keyed) table = { '.': table };
        const r = match(dir, table, subpath, false);
        if (r) return r;
        const what = subpath === '.' ? 'No "exports" main defined' : `Package subpath '${subpath}' is not defined by "exports"`;
        const esm = JSON.stringify(pkg.exports).includes('"import"') ? ': the package is for import only, and SixM runs CommonJS' : '';
        throw H.error(Error, 'ERR_PACKAGE_PATH_NOT_EXPORTED', `${what} in ${path.join(dir, 'package.json')}${esm}`);
    };

    const splitName = (id) => {
        const m = /^((?:@[^/\\%]+\/)?[^./\\%@][^/\\%]*)(\/.*)?$/.exec(id);
        return m && { name: m[1], rest: m[2] || '' };
    };
    const modulePaths = (dir) => upwards(dir).filter((d) => path.basename(d) !== 'node_modules').map((d) => path.join(d, 'node_modules'));

    // The file `id` means in `dir`: a full path, the name of a built-in module, or null.
    function find(id, dir) {
        if (id.startsWith('node:')) {
            const name = id.slice(5);
            if (isBuiltIn(name)) return id;
            throw unsupported(name, own(refused, name) ? refused[name] : 'SixM doesn\'t have it');
        }
        if (isBuiltIn(id)) return `node:${id}`;
        if (own(refused, id)) throw unsupported(id, refused[id]);
        if (/^\.{1,2}(?:[\\/]|$)/.test(id) || path.isAbsolute(id)) {
            const p = path.resolve(dir, id);
            return (/[\\/]$|(?:^|[\\/])\.{1,2}$/.test(id) ? null : asFile(p)) || asFolder(p);
        }
        if (id.startsWith('#')) {
            const scope = scopeOf(dir);
            const r = scope && scope.pkg.imports && typeof scope.pkg.imports === 'object' ? match(scope.dir, scope.pkg.imports, id, true) : null;
            if (r) return r;
            throw H.error(TypeError, 'ERR_PACKAGE_IMPORT_NOT_DEFINED', `Package import specifier "${id}" is not defined`);
        }
        const { name, rest } = splitName(id) || {};
        if (name) {
            // A package may ask for itself by name.
            const scope = scopeOf(dir);
            if (scope && scope.pkg.name === name && scope.pkg.exports != null) return byExports(scope.dir, scope.pkg, `.${rest}`);
            for (const folder of modulePaths(dir)) {
                const at = path.join(folder, name);
                if (F.kind(at) === 2) {
                    const pkg = readPackage(at);
                    if (pkg && pkg.exports != null) return byExports(at, pkg, `.${rest}`);
                }
                const p = path.join(folder, id);
                const found = (rest.endsWith('/') ? null : asFile(p)) || asFolder(p);
                if (found) return found;
            }
        }
        if (absent.has(id)) throw unsupported(id, 'SixM doesn\'t have it');
        return null;
    }

    const resolveIn = (id, dirs, stack) => {
        if (typeof id !== 'string') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "id" argument must be of type string');
        if (id === '') throw H.error(TypeError, 'ERR_INVALID_ARG_VALUE', 'The argument \'id\' must be a non-empty string');
        for (const dir of dirs) {
            const found = find(id, dir);
            // Links are followed, so a module is loaded once whatever leads to it.
            if (found) return found.startsWith('node:') ? found : F.kind(found) === 1 ? path.normalize(F.real(found)) : found;
        }
        const e = H.error(Error, 'MODULE_NOT_FOUND', `Cannot find module '${id}'${stack.length > 0 ? `\nRequire stack:\n- ${stack.join('\n- ')}` : ''}`);
        e.requireStack = stack;
        throw e;
    };

    // Modules.
    const cache = Object.create(null);
    function Module(id, parent) {
        this.id = id;
        this.path = path.dirname(id);
        this.exports = {};
        this.filename = null;
        this.loaded = false;
        this.children = [];
        this.paths = [];
        Object.defineProperty(this, 'parent', { value: parent || undefined, writable: true, configurable: true });
        if (parent) parent.children.push(this);
    }
    Module.prototype.require = function (id) { return load(id, [this.path], this); };
    Module.Module = Module;
    Module._cache = cache;
    Module.builtinModules = [...files, ...Object.keys(parts)].sort();
    Module.isBuiltin = (name) => isBuiltIn(String(name).replace(/^node:/, ''));
    Module.createRequire = (file) => {
        file = String(file && file.href ? file.href : file);
        if (file.startsWith('file:')) file = builtIn('url').fileURLToPath(file);
        if (!path.isAbsolute(file)) throw H.error(TypeError, 'ERR_INVALID_ARG_VALUE', 'createRequire needs a full path');
        return requireOf(() => [/[\\/]$/.test(file) ? file : path.dirname(file)], null);
    };

    const stackOf = (module) => {
        const out = [];
        for (let m = module; m; m = m.parent) out.push(m.filename || m.id);
        return out;
    };

    const run = (module, file) => {
        const ext = path.extname(file);
        if (ext === '.json') {
            try {
                module.exports = JSON.parse(text(file));
            } catch (e) {
                e.message = `${file}: ${e.message}`;
                throw e;
            }
            return;
        }
        if (ext === '.node') {
            throw H.error(Error, 'ERR_DLOPEN_FAILED', `${file}: SixM can't load native add-ons (.node files); use a package in plain JavaScript`);
        }
        const scope = ext === '.js' ? scopeOf(module.path) : null;
        if (ext === '.mjs' || (scope && scope.pkg.type === 'module')) {
            throw H.error(Error, 'ERR_REQUIRE_ESM', `${file} is an ES module, and SixM's require runs CommonJS. Use the package's CommonJS version, or bundle it (esbuild --format=cjs)`);
        }
        const source = text(file);
        const t = builtIn('timers');
        let start;
        try {
            start = F.compile(source, file);
        } catch (e) {
            if (e instanceof SyntaxError && /^\s*(?:import|export)\b/m.test(source)) e.message += ' (this looks like an ES module, and SixM\'s require runs CommonJS)';
            throw e;
        }
        start(t.setTimeout, t.setInterval, t.setImmediate)
            .call(module.exports, module.exports, requireOf(() => [module.path], module), module, file, module.path);
    };

    function load(id, dirs, parent) {
        const file = resolveIn(id, dirs, stackOf(parent));
        if (file.startsWith('node:')) return builtIn(file.slice(5));
        const known = cache[file];
        if (known) return known.exports;
        const module = new Module(file, parent);
        module.filename = file;
        module.paths = modulePaths(module.path);
        cache[file] = module;
        let ok = false;
        try {
            run(module, file);
            ok = true;
        } finally {
            if (!ok) delete cache[file];
        }
        module.loaded = true;
        return module.exports;
    }

    function requireOf(dirs, module) {
        const require = (id) => load(id, dirs(), module);
        require.resolve = (id, options) => {
            const from = options && options.paths ? [].concat(options.paths).map((p) => path.resolve(root, String(p))) : dirs();
            return resolveIn(id, from, stackOf(module)).replace(/^node:/, '');
        };
        require.resolve.paths = (id) => (isBuiltIn(id) ? null : /^\.{1,2}[\\/]/.test(id) ? dirs() : dirs().flatMap(modulePaths));
        require.cache = cache;
        require.main = undefined;
        require.extensions = Object.create(null);
        return require;
    }

    // Globals, made when first used. A script may have its own of the same name.
    const root = path.normalize(F.root || '/');
    H.root = root;
    const global = (name, make) => Object.defineProperty(g, name, {
        configurable: true,
        enumerable: false,
        get() {
            const value = make();
            Object.defineProperty(g, name, { value, configurable: true, enumerable: false, writable: true });
            return value;
        },
        set(value) { Object.defineProperty(g, name, { value, configurable: true, enumerable: true, writable: true }); },
    });
    // A path in a manifest's script is the resource's own folder's, or while that script starts, its folder's.
    global('require', () => requireOf(() => {
        const script = F.script();
        return script ? [root, path.join(root, path.dirname(script))] : [root];
    }, null));
    global('process', () => builtIn('process'));
    global('Buffer', () => builtIn('buffer').Buffer);
    global('URL', () => builtIn('url').URL);
    global('URLSearchParams', () => builtIn('url').URLSearchParams);
    global('TextEncoder', () => builtIn('util').TextEncoder);
    global('TextDecoder', () => builtIn('util').TextDecoder);
    global('crypto', () => builtIn('crypto').webcrypto);
    for (const name of ['atob', 'btoa']) if (!(name in g)) global(name, () => builtIn('buffer')[name]);
    if (!('queueMicrotask' in g)) g.queueMicrotask = (fn) => { Promise.resolve().then(() => fn()); };
})
