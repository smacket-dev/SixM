// SixM's `stream`, from nodejs.org/api/stream.html: readable, writable, duplex and transform streams for `fs`, `http` and
// packages. Old constructors work too (`Readable.call(this)` with util.inherits).
const EventEmitter = require('events');
const { Buffer } = require('buffer');
const { inherits } = require('util');
const { StringDecoder } = require('string_decoder');
const soon = (fn) => queueMicrotask(fn);

function Stream(options) {
    EventEmitter.call(this, options);
}
inherits(Stream, EventEmitter);

// What every stream has. `destroy` ends it, with an error or without; `close` comes after.
const base = {
    destroy(error, cb) {
        if (this.destroyed) {
            if (cb) soon(() => cb(null));
            return this;
        }
        this.destroyed = true;
        const done = (e) => {
            e = e || error || null;
            if (cb) cb(e);
            soon(() => {
                if (e && !cb) this.emit('error', e);
                this.closed = true;
                if (this.emitClose !== false) this.emit('close');
            });
        };
        try { this._destroy(error || null, done); } catch (e) { done(e); }
        return this;
    },
    _destroy(error, cb) { cb(error); },
};
const start = (s, options) => {
    s.destroyed = false;
    s.closed = false;
    if (options && options.emitClose === false) s.emitClose = false;
    if (options && typeof options.destroy === 'function') s._destroy = options.destroy;
    if (options && typeof options.construct === 'function') soon(() => options.construct.call(s, (e) => { if (e) s.destroy(e); }));
};
const auto = (s) => {
    const r = s._readableState, w = s._writableState;
    if (s.autoDestroy !== false && (!r || r.endEmitted || r.dropped) && (!w || w.finished)) s.destroy();
};

function Readable(options) {
    if (!(this instanceof Readable)) return new Readable(options);
    Stream.call(this, options);
    start(this, options);
    readableState(this, options);
}
inherits(Readable, Stream);
function readableState(s, options = {}) {
    const objects = !!(options.objectMode || options.readableObjectMode);
    s._readableState = {
        objectMode: objects,
        highWaterMark: options.readableHighWaterMark ?? options.highWaterMark ?? (objects ? 16 : 65536),
        buffer: [], length: 0, flowing: null, ended: false, endEmitted: false, reading: false, scheduled: false, waiting: false, decoder: null, dropped: false,
    };
    s.readable = true;
    if (options.encoding) s.setEncoding(options.encoding);
    if (options.autoDestroy === false) s.autoDestroy = false;
    if (typeof options.read === 'function') s._read = options.read;
}
const readable = {
    _read() { throw H.error(Error, 'ERR_METHOD_NOT_IMPLEMENTED', 'The _read() method is not implemented'); },
    push(chunk, encoding) { return give(this, chunk, encoding, false); },
    unshift(chunk, encoding) { return give(this, chunk, encoding, true); },
    read(n) {
        const r = this._readableState;
        if (n === 0) {
            if (!r.ended) fill(this);
            else if (r.length === 0) finishRead(this);
            return null;
        }
        if (n !== undefined && !r.objectMode && n > r.length && !r.ended) {
            r.waiting = true;
            fill(this);
            if (n > r.length && !r.ended) return null;
        }
        let out = null;
        if (r.length > 0) {
            if (r.objectMode) {
                out = r.buffer.shift();
                r.length--;
            } else {
                const all = r.buffer.length === 1 ? r.buffer[0] : r.decoder ? r.buffer.join('') : Buffer.concat(r.buffer);
                const take = n === undefined ? (r.flowing ? r.buffer[0].length : all.length) : Math.min(n, all.length);
                out = all.slice(0, take);
                r.buffer = take < all.length ? [all.slice(take)] : [];
                r.length -= take;
            }
        }
        if (!r.ended && r.length < r.highWaterMark) fill(this);
        if (out === null) r.waiting = true;
        if (r.ended && r.length === 0) finishRead(this);
        if (out !== null && r.flowing !== true) this.emit('data', out);
        return out;
    },
    on(name, fn) {
        Stream.prototype.on.call(this, name, fn);
        const r = this._readableState;
        if (name === 'data' && r.flowing !== false) this.resume();
        else if (name === 'readable') {
            r.flowing = false;
            r.waiting = true;
            if (r.length > 0 || r.ended) announce(this);
            else fill(this);
        }
        return this;
    },
    resume() {
        const r = this._readableState;
        r.flowing = true;
        flow(this);
        return this;
    },
    pause() {
        if (this._readableState.flowing !== false) {
            this._readableState.flowing = false;
            this.emit('pause');
        }
        return this;
    },
    isPaused() { return this._readableState.flowing === false; },
    setEncoding(encoding) {
        const r = this._readableState;
        r.decoder = new StringDecoder(encoding);
        r.buffer = r.buffer.map((b) => r.decoder.write(b)).filter((b) => b !== '');
        r.length = r.buffer.reduce((n, b) => n + b.length, 0);
        this.readableEncoding = r.decoder.encoding;
        return this;
    },
    pipe(to, options) {
        const data = (chunk) => { if (to.write(chunk) === false) this.pause(); };
        const drain = () => this.resume();
        const end = () => { if (!options || options.end !== false) to.end(); };
        const stop = () => {
            this.removeListener('data', data);
            this.removeListener('end', end);
            to.removeListener('drain', drain);
            to.removeListener('close', stop);
            to.removeListener('unpipe', unpiped);
            this._pipes = this._pipes.filter((p) => p.to !== to);
        };
        const unpiped = (from) => { if (from === this) stop(); };
        this._pipes = [...(this._pipes || []), { to, stop }];
        this.on('end', end);
        to.on('drain', drain);
        to.on('close', stop);
        to.on('unpipe', unpiped);
        to.emit('pipe', this);
        this.on('data', data);
        return to;
    },
    unpipe(to) {
        for (const p of (this._pipes || []).filter((x) => !to || x.to === to)) {
            p.stop();
            p.to.emit('unpipe', this);
        }
        if (!this._pipes || this._pipes.length === 0) this._readableState.flowing = false;
        return this;
    },
    [Symbol.asyncIterator]() {
        const items = [], waiting = [];
        let over = false, failure = null;
        const settle = () => {
            while (waiting.length > 0 && (items.length > 0 || over)) {
                const w = waiting.shift();
                if (items.length > 0) w.resolve({ value: items.shift(), done: false });
                else if (failure) {
                    w.reject(failure);
                    failure = null;
                } else w.resolve({ value: undefined, done: true });
            }
            // One piece ahead at most.
            if (items.length > 0) this.pause();
            else if (!over && waiting.length > 0) this.resume();
        };
        const finish = (e) => {
            if (!over) failure = e || null;
            over = true;
            settle();
        };
        this.on('data', (chunk) => {
            items.push(chunk);
            settle();
        });
        this.on('end', () => finish());
        this.on('error', finish);
        this.on('close', () => finish(this._readableState.endEmitted ? null : H.error(Error, 'ERR_STREAM_PREMATURE_CLOSE', 'Premature close')));
        return {
            next: () => new Promise((resolve, reject) => {
                waiting.push({ resolve, reject });
                settle();
            }),
            return: () => {
                over = true;
                this.destroy();
                return Promise.resolve({ value: undefined, done: true });
            },
            [Symbol.asyncIterator]() { return this; },
        };
    },
};
function give(s, chunk, encoding, first) {
    const r = s._readableState;
    r.reading = false;
    if (chunk === null) {
        if (!r.ended) {
            r.ended = true;
            const rest = r.decoder ? r.decoder.end() : '';
            if (rest !== '') {
                r.buffer.push(rest);
                r.length += rest.length;
            }
            announce(s);
            flow(s);
        }
        return false;
    }
    if (r.ended && !first) {
        s.destroy(H.error(Error, 'ERR_STREAM_PUSH_AFTER_EOF', 'stream.push() after EOF'));
        return false;
    }
    if (!r.objectMode) {
        if (typeof chunk === 'string') chunk = r.decoder && r.decoder.encoding === (encoding || 'utf8') ? chunk : Buffer.from(chunk, encoding);
        else if (chunk instanceof Uint8Array) chunk = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
        else if (chunk !== undefined) {
            s.destroy(H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "chunk" argument must be of type string or an instance of Buffer or Uint8Array'));
            return false;
        }
        if (r.decoder && chunk && typeof chunk !== 'string') chunk = r.decoder.write(chunk);
        if (chunk === undefined || chunk.length === 0) return r.length < r.highWaterMark;
    }
    if (first) r.buffer.unshift(chunk);
    else r.buffer.push(chunk);
    r.length += r.objectMode ? 1 : chunk.length;
    announce(s);
    flow(s);
    return r.length < r.highWaterMark;
}
// Asks the source for more, one request at a time.
function fill(s) {
    const r = s._readableState;
    if (r.reading || r.ended || s.destroyed) return;
    r.reading = true;
    try { s._read(r.highWaterMark); } catch (e) { s.destroy(e); }
}
function announce(s) {
    const r = s._readableState;
    if (!r.waiting || r.flowing) return;
    r.waiting = false;
    soon(() => {
        if (s.destroyed) return;
        if (r.length > 0 || r.ended) s.emit('readable');
        if (r.ended && r.length === 0) finishRead(s);
    });
}
function flow(s) {
    const r = s._readableState;
    if (!r.flowing || r.scheduled) return;
    r.scheduled = true;
    const step = () => {
        r.scheduled = false;
        const from = N.node.running();
        while (r.flowing && !s.destroyed && r.length > 0) {
            const chunk = s.read();
            if (chunk === null) break;
            s.emit('data', chunk);
            // A long stream goes on in the next tick, on a time budget of its own.
            if (N.node.running() - from > 20) {
                r.scheduled = true;
                globalThis.setImmediate(step);
                return;
            }
        }
        if (!r.flowing || s.destroyed) return;
        if (r.ended && r.length === 0) finishRead(s);
        else fill(s);
    };
    if (N.node.running() > 20) globalThis.setImmediate(step);
    else soon(step);
}
function finishRead(s) {
    const r = s._readableState;
    if (r.endEmitted || r.ending) return;
    r.ending = true;
    soon(() => {
        if (s.destroyed) return;
        r.endEmitted = true;
        s.readable = false;
        s.emit('end');
        if (s._writableState && s.allowHalfOpen === false) s.end();
        auto(s);
    });
}
Readable.from = (items, options) => {
    const from = typeof items === 'string' || items instanceof Uint8Array ? [items] : items;
    const it = from[Symbol.asyncIterator] ? from[Symbol.asyncIterator]() : from[Symbol.iterator]();
    return new Readable({
        objectMode: true,
        ...options,
        read() {
            Promise.resolve(it.next()).then(async ({ value, done }) => this.push(done ? null : await value)).catch((e) => this.destroy(e));
        },
        destroy(e, cb) {
            if (it.return) Promise.resolve(it.return()).then(() => cb(e), cb);
            else cb(e);
        },
    });
};

function Writable(options) {
    if (!(this instanceof Writable)) return new Writable(options);
    Stream.call(this, options);
    start(this, options);
    writableState(this, options);
}
inherits(Writable, Stream);
function writableState(s, options = {}) {
    const objects = !!(options.objectMode || options.writableObjectMode);
    s._writableState = {
        objectMode: objects,
        highWaterMark: options.writableHighWaterMark ?? options.highWaterMark ?? (objects ? 16 : 65536),
        queue: [], length: 0, busy: false, ending: false, ended: false, finished: false, needDrain: false, corked: 0,
        encoding: options.defaultEncoding || 'utf8', decode: options.decodeStrings !== false,
    };
    s.writable = true;
    if (options.autoDestroy === false) s.autoDestroy = false;
    for (const k of ['write', 'writev', 'final']) if (typeof options[k] === 'function') s[`_${k}`] = options[k];
}
const writable = {
    write(chunk, encoding, cb) {
        if (typeof encoding === 'function') [cb, encoding] = [encoding, undefined];
        const w = this._writableState;
        const fail = (e) => {
            soon(() => { if (cb) cb(e); });
            this.destroy(e);
            return false;
        };
        if (w.ending) return fail(H.error(Error, 'ERR_STREAM_WRITE_AFTER_END', 'write after end'));
        if (this.destroyed) {
            if (cb) soon(() => cb(H.error(Error, 'ERR_STREAM_DESTROYED', 'Cannot call write after a stream was destroyed')));
            return false;
        }
        if (chunk === null) throw H.error(TypeError, 'ERR_STREAM_NULL_VALUES', 'May not write null values to stream');
        if (!w.objectMode) {
            if (typeof chunk === 'string') {
                encoding = encoding || w.encoding;
                if (w.decode) [chunk, encoding] = [Buffer.from(chunk, encoding), 'buffer'];
            } else if (chunk instanceof Uint8Array) {
                chunk = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
                encoding = 'buffer';
            } else throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "chunk" argument must be of type string or an instance of Buffer or Uint8Array');
        }
        w.length += w.objectMode ? 1 : chunk.length;
        w.queue.push({ chunk, encoding: encoding || w.encoding, cb });
        const more = w.length < w.highWaterMark;
        if (!more) w.needDrain = true;
        drain(this);
        return more;
    },
    end(chunk, encoding, cb) {
        if (typeof chunk === 'function') [cb, chunk] = [chunk, undefined];
        else if (typeof encoding === 'function') [cb, encoding] = [encoding, undefined];
        const w = this._writableState;
        if (chunk !== undefined && chunk !== null) this.write(chunk, encoding);
        if (cb) {
            if (w.finished) soon(cb);
            else this.once('finish', cb);
        }
        w.corked = 0;
        w.ending = true;
        this.writable = false;
        drain(this);
        return this;
    },
    cork() { this._writableState.corked++; },
    uncork() {
        const w = this._writableState;
        if (w.corked > 0) w.corked--;
        drain(this);
    },
    setDefaultEncoding(e) {
        this._writableState.encoding = e;
        return this;
    },
    _write(chunk, encoding, cb) {
        if (this._writev) this._writev([{ chunk, encoding }], cb);
        else cb(H.error(Error, 'ERR_METHOD_NOT_IMPLEMENTED', 'The _write() method is not implemented'));
    },
};
// Writes what waits, one piece after the other, then ends.
function drain(s) {
    const w = s._writableState;
    while (!w.busy && !s.destroyed && w.corked === 0) {
        if (w.queue.length === 0) break;
        // With `_writev`, all that waits goes at once.
        const items = w.queue.splice(0, typeof s._writev === 'function' ? w.queue.length : 1);
        w.busy = true;
        let sync = true;
        const done = (e) => {
            const finish = () => {
                w.busy = false;
                for (const { chunk, cb } of items) {
                    w.length -= w.objectMode ? 1 : chunk.length;
                    if (cb) cb(e || null);
                }
                if (e) {
                    s.destroy(e);
                    return;
                }
                if (w.needDrain && w.length === 0 && !w.ending) {
                    w.needDrain = false;
                    s.emit('drain');
                }
                drain(s);
            };
            if (sync) soon(finish);
            else finish();
        };
        try {
            if (items.length > 1) s._writev(items.map(({ chunk, encoding }) => ({ chunk, encoding })), done);
            else s._write(items[0].chunk, items[0].encoding, done);
        } catch (e) { done(e); }
        sync = false;
    }
    if (w.ending && !w.ended && !w.busy && w.queue.length === 0 && !s.destroyed) {
        w.ended = true;
        const over = (e) => {
            if (e) {
                s.destroy(e);
                return;
            }
            soon(() => {
                if (s.destroyed) return;
                w.finished = true;
                s.emit('finish');
                auto(s);
            });
        };
        if (typeof s._final === 'function') {
            try { s._final(over); } catch (e) { over(e); }
        } else over();
    }
}

const add = (proto, methods) => {
    for (const k of Reflect.ownKeys(methods)) Object.defineProperty(proto, k, { value: methods[k], writable: true, configurable: true });
};
const getters = (proto, state, names) => {
    for (const [name, get] of Object.entries(names)) Object.defineProperty(proto, name, { get() { return this[state] ? get(this[state], this) : undefined; }, configurable: true });
};
const readableGetters = {
    readableObjectMode: (r) => r.objectMode, readableHighWaterMark: (r) => r.highWaterMark, readableLength: (r) => r.length, readableFlowing: (r) => r.flowing,
    readableEnded: (r) => r.endEmitted, readableAborted: (r, s) => s.destroyed && !r.endEmitted,
};
const writableGetters = {
    writableObjectMode: (w) => w.objectMode, writableHighWaterMark: (w) => w.highWaterMark, writableLength: (w) => w.length, writableEnded: (w) => w.ending,
    writableFinished: (w) => w.finished, writableNeedDrain: (w) => w.needDrain, writableCorked: (w) => w.corked,
};
readable.addListener = readable.on;
add(Readable.prototype, { ...base, ...readable });
getters(Readable.prototype, '_readableState', readableGetters);
add(Writable.prototype, { ...base, ...writable });
getters(Writable.prototype, '_writableState', writableGetters);

function Duplex(options) {
    if (!(this instanceof Duplex)) return new Duplex(options);
    Readable.call(this, options);
    writableState(this, options);
    if (options && options.allowHalfOpen === false) this.allowHalfOpen = false;
}
inherits(Duplex, Readable);
add(Duplex.prototype, writable);
getters(Duplex.prototype, '_writableState', writableGetters);
// A duplex stream is an instance of Writable too.
Object.defineProperty(Writable, Symbol.hasInstance, {
    value(v) { return Function.prototype[Symbol.hasInstance].call(this, v) || (this === Writable && !!v && v._writableState !== undefined && v instanceof Duplex); },
});

function Transform(options) {
    if (!(this instanceof Transform)) return new Transform(options);
    Duplex.call(this, options);
    if (options && typeof options.transform === 'function') this._transform = options.transform;
    if (options && typeof options.flush === 'function') this._flush = options.flush;
    this._held = null;
}
inherits(Transform, Duplex);
add(Transform.prototype, {
    _transform() { throw H.error(Error, 'ERR_METHOD_NOT_IMPLEMENTED', 'The _transform() method is not implemented'); },
    _write(chunk, encoding, cb) {
        this._transform(chunk, encoding, (e, out) => {
            if (e) {
                cb(e);
                return;
            }
            if (out !== undefined && out !== null) this.push(out);
            const r = this._readableState;
            // Waits for a reader once enough is ready.
            if (r.length < r.highWaterMark || r.ended) cb();
            else this._held = cb;
        });
    },
    _read() {
        this._readableState.reading = false;
        const cb = this._held;
        this._held = null;
        if (cb) cb();
    },
    _final(cb) {
        const end = (e, out) => {
            if (e) {
                cb(e);
                return;
            }
            if (out !== undefined && out !== null) this.push(out);
            this.push(null);
            cb();
        };
        if (typeof this._flush === 'function') this._flush(end);
        else end();
    },
});
function PassThrough(options) {
    if (!(this instanceof PassThrough)) return new PassThrough(options);
    Transform.call(this, options);
}
inherits(PassThrough, Transform);
PassThrough.prototype._transform = function (chunk, encoding, cb) { cb(null, chunk); };

// Calls `cb` once, when the stream is over or broken.
const finished = (s, options, cb) => {
    if (typeof options === 'function') [cb, options] = [options, {}];
    let reads = !!s._readableState && options.readable !== false, writes = !!s._writableState && options.writable !== false, over = false;
    const done = (e) => {
        if (over) return;
        over = true;
        stop();
        cb.call(s, e);
    };
    const check = () => { if (!reads && !writes) done(); };
    const on = {
        end() { reads = false; check(); },
        finish() { writes = false; check(); },
        error: done,
        close() { done(reads || writes ? H.error(Error, 'ERR_STREAM_PREMATURE_CLOSE', 'Premature close') : undefined); },
    };
    const stop = () => { for (const k of Object.keys(on)) s.removeListener(k, on[k]); };
    if (s._readableState && s._readableState.endEmitted) reads = false;
    if (s._writableState && s._writableState.finished) writes = false;
    for (const k of Object.keys(on)) s.on(k, on[k]);
    if ((!reads && !writes) || s.closed) soon(on.close);
    return stop;
};
// Streams, or functions: the first gives something to iterate, those after it take what the one before gives and give
// more (async generators), and the last may give a promise, whose value goes to `cb`.
const pipeline = (...streams) => {
    const cb = typeof streams[streams.length - 1] === 'function' ? streams.pop() : () => {};
    const steps = streams.length === 1 && Array.isArray(streams[0]) ? streams[0] : streams;
    if (steps.length < 2) throw H.error(TypeError, 'ERR_MISSING_ARGS', 'The "streams" argument must be specified');
    const all = [], pipes = [];
    let result = null, value, failure = null;
    steps.forEach((step, i) => {
        const before = all[all.length - 1];
        if (typeof step === 'function') {
            const made = before ? step(before.s) : step({});
            if (before) before.eaten = true;
            if (i === steps.length - 1 && made && typeof made.then === 'function') result = made;
            else all.push({ s: made && made.pipe ? made : Readable.from(made), reads: true });
            return;
        }
        const s = i === 0 && !step.pipe ? Readable.from(step) : step;
        if (before) pipes.push([before.s, s]);
        all.push({ s, reads: i < steps.length - 1 });
    });
    let left = all.length + (result ? 1 : 0);
    const over = (e, from) => {
        if (e && !failure) {
            failure = e;
            for (const { s } of all) if (s !== from) s.destroy();
        }
        if (--left === 0) cb(failure || undefined, value);
    };
    all.forEach(({ s, reads, eaten }, i) => {
        // A function may stop reading before the end.
        finished(s, { readable: reads, writable: i > 0 }, (e) => over(eaten && e && e.code === 'ERR_STREAM_PREMATURE_CLOSE' ? undefined : e, s));
        // Streams broken by a neighbour have nobody else to tell.
        s.on('error', () => {});
    });
    if (result) {
        result.then((v) => {
            value = v;
            all[all.length - 1].s.destroy();
            over();
        }, over);
    }
    for (const [from, to] of pipes) from.pipe(to);
    return all[all.length - 1].s;
};
const promises = {
    finished: (s, options = {}) => new Promise((resolve, reject) => finished(s, options, (e) => (e ? reject(e) : resolve()))),
    pipeline: (...streams) => new Promise((resolve, reject) => pipeline(...streams, (e, value) => (e ? reject(e) : resolve(value)))),
};
const custom = Symbol.for('nodejs.util.promisify.custom');
finished[custom] = promises.finished;
pipeline[custom] = promises.pipeline;

module.exports = Object.assign(Stream, { Stream, Readable, Writable, Duplex, Transform, PassThrough, finished, pipeline, promises });
// The old Stream's own pipe.
Stream.prototype.pipe = readable.pipe;
Stream.prototype.pause = function () { this.emit('pause'); };
Stream.prototype.resume = function () { this.emit('resume'); };
