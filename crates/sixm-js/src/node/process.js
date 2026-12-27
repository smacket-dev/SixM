// SixM's `process`, from nodejs.org/api/process.html. It never shows the server's environment, arguments or folder.
const EventEmitter = require('events');
const started = Date.now();
const now = () => globalThis.performance.now();
const start = now();

const process = Object.create(EventEmitter.prototype);
const output = (error) => ({
    isTTY: false,
    fd: error ? 2 : 1,
    write(text, encoding, cb) {
        N.log(String(text).replace(/\r?\n$/, ''), error);
        const done = typeof encoding === 'function' ? encoding : cb;
        if (typeof done === 'function') process.nextTick(done);
        return true;
    },
    on() { return this; },
    once() { return this; },
    end() {},
});
const hrtime = (before) => {
    const ns = Math.floor((now() - start) * 1e6);
    let [s, n] = [Math.floor(ns / 1e9), ns % 1e9];
    if (before) {
        [s, n] = [s - before[0], n - before[1]];
        if (n < 0) [s, n] = [s - 1, n + 1e9];
    }
    return [s, n];
};
hrtime.bigint = () => BigInt(Math.floor((now() - start) * 1e6));
const refuse = (what) => () => { throw H.error(Error, 'ERR_SIXM_UNSUPPORTED', `process.${what} isn't available to scripts in SixM`); };

Object.assign(process, {
    title: 'sixm',
    // FiveM's servers run Node.js 16 unless a manifest asks for another; packages choose what to use by this.
    version: 'v16.0.0',
    versions: { node: '16.0.0' },
    release: { name: 'node' },
    platform: N.node.windows ? 'win32' : 'linux',
    arch: N.node.arch,
    pid: 1,
    ppid: 0,
    argv: ['node', H.root],
    argv0: 'node',
    execArgv: [],
    execPath: 'node',
    env: {},
    config: {},
    features: {},
    exitCode: undefined,
    stdout: output(false),
    stderr: output(true),
    cwd: () => H.root,
    chdir: refuse('chdir'),
    exit: refuse('exit'),
    abort: refuse('abort'),
    kill: refuse('kill'),
    dlopen: refuse('dlopen'),
    binding: refuse('binding'),
    umask: () => 0o22,
    report: { getReport: () => ({ header: {} }), excludeNetwork: true },
    uptime: () => (Date.now() - started) / 1000,
    hrtime,
    memoryUsage: () => ({ rss: 0, heapTotal: 0, heapUsed: 0, external: 0, arrayBuffers: 0 }),
    emitWarning(warning) { N.log(`warning: ${warning && warning.message ? warning.message : warning}`, false); },
    nextTick(fn, ...args) {
        if (typeof fn !== 'function') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "callback" argument must be of type function');
        globalThis.queueMicrotask(() => fn(...args));
    },
});
// Packages tell Node.js from a browser by this.
Object.defineProperty(process, Symbol.toStringTag, { value: 'process', configurable: true });
module.exports = process;
