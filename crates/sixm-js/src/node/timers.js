// SixM's `timers`, from nodejs.org/api/timers.html, on the script API's own timers. A timer is an object here with `ref`,
// `unref` and `hasRef`, which packages call; the global functions of a manifest's scripts give plain numbers.
const g = { setTimeout: globalThis.setTimeout, setInterval: globalThis.setInterval, setImmediate: globalThis.setImmediate, clear: globalThis.clearTimeout };

class Timeout {
    #start;
    #ref = true;
    constructor(start) {
        this.#start = start;
        this.id = start();
    }
    // Nothing waits for a server's timers to end, so these change nothing.
    ref() { this.#ref = true; return this; }
    unref() { this.#ref = false; return this; }
    hasRef() { return this.#ref; }
    refresh() {
        g.clear(this.id);
        this.id = this.#start();
        return this;
    }
    close() { g.clear(this.id); return this; }
    [Symbol.toPrimitive]() { return this.id; }
}
const setTimeout = (fn, ms, ...args) => new Timeout(() => g.setTimeout(fn, ms, ...args));
const setInterval = (fn, ms, ...args) => new Timeout(() => g.setInterval(fn, ms, ...args));
const setImmediate = (fn, ...args) => new Timeout(() => g.setImmediate(fn, ...args));
const clear = (t) => g.clear(t);

const promises = {
    setTimeout: (ms, value) => new Promise((resolve) => g.setTimeout(resolve, ms, value)),
    setImmediate: (value) => new Promise((resolve) => g.setImmediate(resolve, value)),
    async *setInterval(ms, value) {
        for (;;) {
            await promises.setTimeout(ms);
            yield value;
        }
    },
};
promises.scheduler = { wait: (ms) => promises.setTimeout(ms), yield: () => promises.setImmediate() };
const custom = Symbol.for('nodejs.util.promisify.custom');
setTimeout[custom] = promises.setTimeout;
setImmediate[custom] = promises.setImmediate;
globalThis.setTimeout[custom] = promises.setTimeout;
globalThis.setImmediate[custom] = promises.setImmediate;

module.exports = { setTimeout, setInterval, setImmediate, clearTimeout: clear, clearInterval: clear, clearImmediate: clear, promises };
