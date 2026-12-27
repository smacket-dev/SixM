// SixM JavaScript prelude, shared by the server and the client. Runs once in every resource's own
// JavaScript context, before the resource's scripts. Written from FiveM's public JavaScript scripting
// documentation (docs.fivem.net/docs/scripting-manual/runtimes/javascript and the JavaScript function
// lists) only. `N` holds the runtime's native functions; it is not left reachable from scripts.
//
// Natives (GetPlayerName, TriggerClientEvent, SetResourceKvp, GetEntityCoords...) are the resource's
// Lua-side natives, forwarded: both languages share one native layer, so they behave the same.
(function (N) {
    'use strict';
    const g = globalThis;
    const side = N.side;

    const show = (v) => {
        if (typeof v === 'string') return v;
        if (v instanceof Error) return v.stack ? `${v}\n${v.stack}` : String(v);
        if (typeof v === 'object' && v !== null) {
            try { return JSON.stringify(v); } catch (_) { /* cycles: fall through */ }
        }
        return String(v);
    };
    const line = (args) => args.map(show).join(' ');
    const report = (e) => N.log(`unhandled error: ${show(e)}`, true);
    // What this gives back, for `require` (node/loader.js).
    const shared = { report };
    const needFn = (fn, what) => {
        if (typeof fn !== 'function') throw new TypeError(`${what} needs a function`);
    };
    // Results of natives and exports: none is undefined, one is the value, more are an array.
    const unwrap = (r) => (r.length === 0 ? undefined : r.length === 1 ? r[0] : r);

    // Vectors and quaternions from natives, events, exports and state bags: arrays of their components, as in
    // FiveM's JavaScript, with x, y, z and w to read and write them by. Passed on as they came, they stay vectors
    // for Lua and C#. map, slice and the like give plain arrays. Private to SixM: scripts get them, not the class.
    class Vector extends Array {
        static get [Symbol.species]() { return Array; }
        get x() { return this[0]; }
        set x(v) { this[0] = v; }
        get y() { return this[1]; }
        set y(v) { this[1] = v; }
        get z() { return this[2]; }
        set z(v) { this[2] = v; }
        get w() { return this[3]; }
        set w(v) { this[3] = v; }
    }
    class Quaternion extends Vector {}
    N.vector_protos(Vector.prototype, Quaternion.prototype);

    // Which other resource's function each function the runtime made calls, so passing it on passes that one on, and
    // under which id each of this resource's own was given out.
    const callers = new WeakMap();
    const noted = callers.set.bind(callers);
    N.ref_callers((fn, id, owner) => { noted(fn, [id, owner]); }, callers.get.bind(callers));

    // Functions of the other side of the network: calling one gives a promise of its answer. Nobody has to look at that
    // promise, so its own failure is not reported as unhandled. `answer` hands `done` what a function called from
    // there returned. A call into another resource whose function waits gives such a promise too, of `all` its results.
    N.remote((all) => {
        let settle;
        const p = new Promise((resolve, reject) => {
            settle = (ok, ...values) => {
                if (ok) resolve(all ? unwrap(values) : values[0]);
                else reject(new Error(values[0]));
            };
        });
        p.catch(() => {});
        return [p, settle];
    }, (p, done) => { p.then((v) => done(true, v), (e) => done(false, e)); });

    // Output goes to the host's log, prefixed with the resource name.
    g.console = {
        log: (...a) => N.log(line(a), false),
        info: (...a) => N.log(line(a), false),
        debug: (...a) => N.log(line(a), false),
        trace: (...a) => N.log(line(a), false),
        warn: (...a) => N.log(line(a), false),
        error: (...a) => N.log(line(a), true),
    };
    g.global = g;

    // Timers. Every callback runs on its own time budget. setTick runs every server or game frame;
    // a tick that returns a promise is not run again until the promise settles.
    const timer = (fn, ms, repeat, args, what) => {
        needFn(fn, what);
        return N.schedule(args.length > 0 ? () => fn(...args) : fn, Number(ms) || 0, repeat);
    };
    const clear = (id) => { if (id !== undefined && id !== null) N.unschedule(Number(id)); };
    g.setTimeout = (fn, ms, ...args) => timer(fn, ms, false, args, 'setTimeout');
    g.setInterval = (fn, ms, ...args) => timer(fn, ms, true, args, 'setInterval');
    g.setImmediate = (fn, ...args) => timer(fn, 0, false, args, 'setImmediate');
    g.clearTimeout = g.clearInterval = g.clearImmediate = g.clearTick = clear;
    g.setTick = (fn) => {
        needFn(fn, 'setTick');
        let busy = false;
        return N.schedule(() => {
            if (busy) return;
            const r = fn();
            if (r && typeof r.then === 'function') {
                busy = true;
                r.then(() => { busy = false; }, (e) => { busy = false; report(e); });
            }
        }, 0, true);
    };
    // SixM: `await Wait(ms)` (also `Delay`), the usual helper in FiveM JavaScript resources.
    g.Wait = g.Delay = (ms) => new Promise((resolve) => g.setTimeout(resolve, ms));

    // Events. `source` is set for the synchronous part of a handler.
    const listeners = [];
    // SixM v0.5: a client handler of '__cfx_nui:<name>' gets FiveM's (data, cb), as in Lua (client.lua).
    const nuiPrefix = '__cfx_nui:';
    const nuiHandler = (fn) => (body, request) => {
        let data = {};
        if (typeof body === 'string' && body.trim() !== '') {
            try { data = JSON.parse(body); } catch (_) { data = body; }
        }
        let answered = false;
        return fn(data, (result) => {
            if (answered) return;
            answered = true;
            const text = JSON.stringify(result === undefined ? {} : result);
            N.native('SixMNuiReplyJson', request, text === undefined ? '{}' : text);
        });
    };
    const on = (name, fn, ordinary = false) => {
        needFn(fn, 'on(name, fn)');
        name = String(name);
        const target = side === 'client' && name.startsWith(nuiPrefix) ? nuiHandler(fn) : fn;
        const id = !ordinary && side === 'server' && name === 'playerConnecting'
            ? N.on_connecting(fn) : N.on(name, target);
        listeners.push({ name, fn, id });
        return fn;
    };
    const off = (name, fn) => {
        name = String(name);
        const i = listeners.findIndex((l) => l.name === name && l.fn === fn);
        if (i >= 0) {
            N.off(listeners[i].id);
            listeners.splice(i, 1);
        }
    };
    g.on = g.addEventListener = g.AddEventHandler = (name, fn) => on(name, fn);
    g.removeEventListener = g.RemoveEventHandler = off;
    g.onNet = g.addNetEventListener = (name, fn) => {
        N.register_net(String(name));
        return on(name, fn, true);
    };
    g.RegisterNetEvent = g.RegisterServerEvent = (name, fn) => {
        N.register_net(String(name));
        if (fn !== undefined) on(name, fn, true);
    };
    g.emit = g.TriggerEvent = (name, ...args) => N.emit(String(name), ...args);
    g.addRawEventListener = g.addRawEventHandler = () => {
        throw new Error('raw event listeners are not in SixM yet; use on or onNet');
    };

    // Commands.
    g.RegisterCommand = (name, fn, restricted) => {
        needFn(fn, 'RegisterCommand');
        return N.register_command(String(name), fn, !!restricted);
    };
    g.UnregisterCommand = (id) => {
        if (Number.isSafeInteger(id) && id > 0) N.off(id);
    };

    // Exports: `exports('name', fn)` offers a function to other resources, Lua or JavaScript;
    // `exports.other.name(...)` (or `exports['other']['name'](...)`) calls one. Values are copied; a function
    // becomes one that calls the original (also in emit's arguments).
    const offer = function (name, fn) {
        needFn(fn, 'exports(name, fn)');
        N.export(String(name), fn);
    };
    g.exports = new Proxy(offer, {
        get(_, res) {
            if (typeof res !== 'string') return undefined;
            return new Proxy({}, {
                get(__, fname) {
                    if (typeof fname !== 'string') return undefined;
                    return (...args) => N.call_export(res, fname, ...args);
                },
            });
        },
    });

    // State bags: reads see the value this side holds; writes replicate unless
    // `.set(key, value, false)` says otherwise.
    const bag = (name) => new Proxy({}, {
        get(_, key) {
            if (key === 'set') return (k, v, replicated) => N.state_set(name, String(k), v, replicated !== false);
            if (typeof key !== 'string') return undefined;
            return N.state_get(name, key);
        },
        set(_, key, v) {
            N.state_set(name, String(key), v, true);
            return true;
        },
    });
    g.GlobalState = bag('global');
    g.Player = (id) => ({ state: bag(`player:${id}`) });
    if (side === 'server') {
        const isInteger = Number.isInteger;
        const isFinite = Number.isFinite;
        g.SixMQueueOwnedEntityStateScalar = (handle, key, value, replicated = true) => {
            if (!isInteger(handle) || handle < 1 || handle > 0xffffffff ||
                typeof key !== 'string' || key.length === 0 || key.length > 64 ||
                typeof replicated !== 'boolean') return false;
            if (value !== null && typeof value !== 'boolean' &&
                !(typeof value === 'number' && isFinite(value)) &&
                !(typeof value === 'string' && value.length <= 512)) return false;
            return typeof N.queue_owned_entity_state === 'function' &&
                N.queue_owned_entity_state(handle, key, value, replicated);
        };
        g.Entity = (handle) => {
            if (!Number.isInteger(handle) || handle < 1 || handle > 0xffffffff) {
                throw new TypeError('Entity: expected a server script handle');
            }
            return { state: bag(`entity:${handle}`) };
        };
    }
    if (side === 'client') {
        // SixM v0.2: a network entity's state, by this game's handle (docs/sixm/entity-sync.md).
        g.Entity = (handle) => {
            const id = g.NetworkGetNetworkIdFromEntity(handle);
            if (id < 256) throw new TypeError(id === 0 ? 'Entity: only a network entity has a state bag' : 'Entity: use Player(serverId).state for a player');
            return { state: bag(`entity:${id}`) };
        };
    }
    g.AddStateBagChangeHandler = (key, bagName, fn) => {
        needFn(fn, 'AddStateBagChangeHandler');
        return N.add_state_handler(key == null ? null : String(key), bagName == null ? null : String(bagName), fn);
    };
    g.RemoveStateBagChangeHandler = (id) => N.off(Number(id));
    g.AddConvarChangeListener = (filter, fn) => {
        needFn(fn, 'AddConvarChangeListener');
        return N.add_convar_handler(filter == null ? null : String(filter), fn);
    };
    g.RemoveConvarChangeListener = (id) => N.off(Number(id));

    // Natives from the resource's Lua side, for every name the JavaScript API above does not define.
    // These take callbacks or Lua coroutines and have JavaScript forms instead.
    const skip = new Set(['Citizen', 'CreateThread', 'SetTimeout', 'ClearTimeout', 'SixMCommitResourceKvpBatch']);
    for (const path of N.natives()) {
        const dot = path.indexOf('.');
        const top = dot < 0 ? path : path.slice(0, dot);
        if (skip.has(top)) continue;
        const call = (...args) => unwrap(N.native(path, ...args));
        if (dot < 0) {
            if (!(path in g)) g[path] = call;
        } else {
            const t = (g[top] = g[top] || {});
            const f = path.slice(dot + 1);
            if (!(f in t)) t[f] = call;
        }
    }

    // What only one side has.
    if (side === 'server') {
        const isArray = Array.isArray;
        const isInteger = Number.isInteger;
        const hasOwn = Object.hasOwn;
        const setPrototype = Object.setPrototypeOf;
        g.SixMCommitResourceKvpBatch = (changes) => {
            const invalid = () => new TypeError('resource KVP batch expects a dense list of [key, string or false] pairs');
            if (!isArray(changes)) throw invalid();
            const n = changes.length;
            if (!isInteger(n) || n < 1 || n > 16) throw invalid();
            // Never pass a caller-owned object or getter to the generic bridge.
            const clean = setPrototype([], null);
            let units = 0;
            for (let i = 0; i < n; i++) {
                if (!hasOwn(changes, i)) throw invalid();
                const item = changes[i];
                if (!isArray(item) || item.length !== 2 || !hasOwn(item, 0) || !hasOwn(item, 1)) throw invalid();
                const key = item[0], value = item[1];
                if (typeof key !== 'string' || (typeof value !== 'string' && value !== false)) throw invalid();
                units += key.length + (value === false ? 0 : value.length);
                if (units > 16384) throw new RangeError('resource KVP batch input exceeds 16 KiB');
                clean[i] = setPrototype([key, value], null);
            }
            // Lua then checks exact bytes (including multi-byte UTF-8) before touching storage.
            return unwrap(N.native('SixMCommitResourceKvpBatch', clean));
        };
        g.emitNet = (name, target, ...args) => g.TriggerClientEvent(name, target, ...args);
        g.getPlayers = () => {
            const p = g.GetPlayers();
            return Array.isArray(p) ? p : [];
        };

        // SixM v0.4: HTTP, on the same natives as Lua (SixM.Http*, crates/sixm-lua/src/http.rs).
        // Results come as the runtime's own events, for this resource only.
        const httpCallbacks = new Map();
        let httpListening = false;
        const httpRequest = (request, cb) => {
            if (!httpListening) {
                httpListening = true;
                N.on('__sixm_internal:httpResponse', (id, status, body, rheaders, err) => {
                    const f = httpCallbacks.get(id);
                    httpCallbacks.delete(id);
                    if (f) f(status, body, rheaders, err);
                });
            }
            const id = unwrap(N.native('SixM.HttpRequest', request));
            httpCallbacks.set(id, cb);
            return id;
        };
        shared.http = httpRequest;
        g.PerformHttpRequest = (url, cb, method, data, headers, options) => {
            if (cb != null && typeof cb !== 'function') throw new TypeError('PerformHttpRequest: the callback must be a function');
            options = options && typeof options === 'object' ? options : {};
            return httpRequest({
                url: String(url),
                method: method != null ? String(method) : 'GET',
                data: data != null ? (typeof data === 'string' ? data : JSON.stringify(data)) : null,
                headers: headers && typeof headers === 'object' ? headers : null,
                followLocation: options.followLocation !== false,
                timeout: options.timeout != null ? Number(options.timeout) : null,
            }, cb || null);
        };
        // SixM: `const [status, body, headers, err] = await PerformHttpRequestAwait(url, ...)`.
        g.PerformHttpRequestAwait = (url, method, data, headers, options) =>
            new Promise((resolve) => g.PerformHttpRequest(url, (...r) => resolve(r), method, data, headers, options));

        // SixM v0.4: the database, as in Lua (crates/sixm-lua/src/server.lua). The stock resource oxmysql uses it.
        const dbCallbacks = new Map();
        let dbListening = false;
        g.SixM.DatabaseQuery = (kind, sql, params, cb, loud, caller) => {
            if (!dbListening) {
                dbListening = true;
                N.on('__sixm_internal:dbResult', (id, value, err) => {
                    const f = dbCallbacks.get(id);
                    dbCallbacks.delete(id);
                    if (f) f(value, err);
                });
            }
            const id = unwrap(N.native('SixM.DatabaseSubmit', kind, sql, params, !!loud, caller));
            if (cb != null) dbCallbacks.set(id, cb);
            return id;
        };

        let httpHandler = null;
        let httpBound = false;
        g.SetHttpHandler = (fn) => {
            if (fn != null) needFn(fn, 'SetHttpHandler');
            if (!httpBound && fn != null) {
                httpBound = true;
                N.on('__sixm_internal:httpRequest', (id, method, path, rheaders, body, address) => {
                    const handler = httpHandler;
                    const respond = (status, h, b) => N.native('SixM.HttpRespond', id, status, h, b);
                    if (!handler) { respond(404, null, 'no handler\n'); return; }
                    let status = 200, sent = false;
                    const outHeaders = {}, parts = [];
                    const req = {
                        method, path, headers: rheaders || {}, address, body,
                        setDataHandler: (cb) => { needFn(cb, 'setDataHandler'); g.setImmediate(() => cb(body)); },
                    };
                    const res = {
                        writeHead: (code, h) => {
                            status = Number(code) || 200;
                            if (h && typeof h === 'object') Object.assign(outHeaders, h);
                        },
                        setHeader: (k, v) => { outHeaders[String(k)] = v; },
                        setStatus: (code) => { status = Number(code) || status; },
                        write: (d) => { if (d != null) parts.push(String(d)); },
                        send: (d) => {
                            if (sent) return;
                            sent = true;
                            if (d != null) parts.push(typeof d === 'string' ? d : JSON.stringify(d));
                            respond(status, outHeaders, parts.join(''));
                        },
                    };
                    res.end = res.send;
                    handler(req, res);
                });
            }
            httpHandler = fn || null;
            N.native('SixM.HttpHandler', fn != null);
        };
    } else {
        g.emitNet = (name, ...args) => g.TriggerServerEvent(name, ...args);
        g.LocalPlayer = { state: bag(`player:${g.PlayerId()}`) };
        // SixM v0.5: browser UI. Messages go as JSON text so arrays and nulls arrive as sent.
        g.SendNUIMessage = (message) => g.SendNuiMessage(JSON.stringify(message === undefined ? null : message));
        g.RegisterNuiCallback = g.RegisterNUICallback = (name, fn) => {
            needFn(fn, 'RegisterNuiCallback(name, fn)');
            g.RegisterNuiCallbackType(String(name));
            return on(nuiPrefix + String(name), fn);
        };
    }
    return shared;
})
