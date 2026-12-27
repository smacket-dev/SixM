// SixM's `events`, from nodejs.org/api/events.html.
function EventEmitter() {
    prepare(this);
}

// Also for objects whose constructor never called this one (util.inherits).
function prepare(e) {
    if (!Object.hasOwn(e, '_events') || !e._events) {
        e._events = Object.create(null);
        e._eventsCount = 0;
    }
    return e._events;
}

const need = (fn) => {
    if (typeof fn !== 'function') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', `The "listener" argument must be of type function. Received ${fn === null ? 'null' : typeof fn}`);
};

function add(e, name, fn, first) {
    need(fn);
    const events = prepare(e);
    if (events.newListener) e.emit('newListener', name, fn.listener || fn);
    const list = events[name];
    if (!list) {
        events[name] = [fn];
        e._eventsCount++;
    } else if (first) list.unshift(fn);
    else list.push(fn);
    const max = e.getMaxListeners();
    if (list && max > 0 && list.length > max && !list.warned) {
        list.warned = true;
        N.log(`possible leak: ${list.length} listeners for "${String(name)}" (setMaxListeners raises the limit)`, false);
    }
    return e;
}

function onlyOnce(e, name, fn) {
    need(fn);
    const wrapped = function (...args) {
        e.removeListener(name, wrapped);
        return fn.apply(this, args);
    };
    wrapped.listener = fn;
    return wrapped;
}

Object.assign(EventEmitter.prototype, {
    on(name, fn) { return add(this, name, fn, false); },
    prependListener(name, fn) { return add(this, name, fn, true); },
    once(name, fn) { return add(this, name, onlyOnce(this, name, fn), false); },
    prependOnceListener(name, fn) { return add(this, name, onlyOnce(this, name, fn), true); },
    removeListener(name, fn) {
        need(fn);
        const events = prepare(this);
        const list = events[name];
        if (!list) return this;
        const at = list.findLastIndex((f) => f === fn || f.listener === fn);
        if (at < 0) return this;
        if (list.length === 1) {
            delete events[name];
            this._eventsCount--;
        } else list.splice(at, 1);
        if (events.removeListener) this.emit('removeListener', name, fn);
        return this;
    },
    removeAllListeners(name) {
        const events = prepare(this);
        const names = name === undefined ? Reflect.ownKeys(events).filter((k) => k !== 'removeListener') : [name];
        for (const k of names) {
            if (events.removeListener) for (const f of [...events[k] || []].reverse()) this.removeListener(k, f.listener || f);
            else if (events[k]) {
                delete events[k];
                this._eventsCount--;
            }
        }
        if (name === undefined && events.removeListener) this.removeAllListeners('removeListener');
        return this;
    },
    emit(name, ...args) {
        const events = prepare(this);
        if (name === 'error') {
            if (events[EventEmitter.errorMonitor]) this.emit(EventEmitter.errorMonitor, ...args);
            if (!events.error) {
                const [error] = args;
                if (error instanceof Error) throw error;
                const e = H.error(Error, 'ERR_UNHANDLED_ERROR', `Unhandled error. (${H.builtIn('util').inspect(error)})`);
                e.context = error;
                throw e;
            }
        }
        const list = events[name];
        if (!list) return false;
        for (const fn of [...list]) Reflect.apply(fn, this, args);
        return true;
    },
    listeners(name) { return (prepare(this)[name] || []).map((f) => f.listener || f); },
    rawListeners(name) { return [...prepare(this)[name] || []]; },
    listenerCount(name, fn) {
        const list = prepare(this)[name] || [];
        return fn ? list.filter((f) => f === fn || f.listener === fn).length : list.length;
    },
    eventNames() { return Reflect.ownKeys(prepare(this)); },
    setMaxListeners(n) {
        if (typeof n !== 'number' || !(n >= 0)) throw H.error(RangeError, 'ERR_OUT_OF_RANGE', 'The value of "n" is out of range');
        this._maxListeners = n;
        return this;
    },
    getMaxListeners() { return this._maxListeners === undefined ? EventEmitter.defaultMaxListeners : this._maxListeners; },
});
EventEmitter.prototype.addListener = EventEmitter.prototype.on;
EventEmitter.prototype.off = EventEmitter.prototype.removeListener;
for (const k of Object.keys(EventEmitter.prototype)) Object.defineProperty(EventEmitter.prototype, k, { enumerable: false });

EventEmitter.defaultMaxListeners = 10;
EventEmitter.errorMonitor = Symbol('events.errorMonitor');
EventEmitter.captureRejectionSymbol = Symbol.for('nodejs.rejection');
EventEmitter.listenerCount = (e, name) => e.listenerCount(name);
EventEmitter.setMaxListeners = (n, ...emitters) => {
    if (emitters.length === 0) EventEmitter.defaultMaxListeners = n;
    for (const e of emitters) e.setMaxListeners(n);
};
// A promise of the next event's arguments. An `error` event rejects it.
EventEmitter.once = (e, name) => new Promise((resolve, reject) => {
    const failed = (error) => {
        e.removeListener(name, came);
        reject(error);
    };
    const came = (...args) => {
        e.removeListener('error', failed);
        resolve(args);
    };
    e.once(name, came);
    if (name !== 'error') e.once('error', failed);
});
// Every event from now on, for `for await`.
EventEmitter.on = (e, name) => {
    const ready = [], waiting = [];
    let failure = null, done = false;
    const came = (...args) => (waiting.length > 0 ? waiting.shift().resolve({ value: args, done: false }) : ready.push(args));
    const failed = (error) => (waiting.length > 0 ? waiting.shift().reject(error) : (failure = error));
    const stop = () => {
        done = true;
        e.removeListener(name, came);
        e.removeListener('error', failed);
        for (const w of waiting.splice(0)) w.resolve({ value: undefined, done: true });
        return Promise.resolve({ value: undefined, done: true });
    };
    e.on(name, came);
    if (name !== 'error') e.on('error', failed);
    return {
        next() {
            if (ready.length > 0) return Promise.resolve({ value: ready.shift(), done: false });
            if (failure) {
                const error = failure;
                failure = null;
                stop();
                return Promise.reject(error);
            }
            if (done) return Promise.resolve({ value: undefined, done: true });
            return new Promise((resolve, reject) => waiting.push({ resolve, reject }));
        },
        return: stop,
        throw(error) {
            stop();
            return Promise.reject(error);
        },
        [Symbol.asyncIterator]() { return this; },
    };
};
EventEmitter.EventEmitter = EventEmitter;
module.exports = EventEmitter;
