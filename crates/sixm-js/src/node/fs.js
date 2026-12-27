// SixM's `fs`, from nodejs.org/api/fs.html. Node.rs does the work, inside the resource's own folder and those its owner
// opened to it; a path is a full one, `@resource/path`, or one in the resource's folder. The functions with a callback and
// the promises do the same work at once and answer soon after.
const F = N.node;
const path = require('path');
const { Buffer, toBytes, wrap } = require('buffer');
const { Readable, Writable } = require('stream');

const constants = {
    F_OK: 0, R_OK: 4, W_OK: 2, X_OK: 1, COPYFILE_EXCL: 1, COPYFILE_FICLONE: 2, COPYFILE_FICLONE_FORCE: 4,
    O_RDONLY: 0, O_WRONLY: 1, O_RDWR: 2, O_CREAT: 64, O_EXCL: 128, O_TRUNC: 512, O_APPEND: 1024, O_SYNC: 1052672,
    S_IFMT: 0o170000, S_IFREG: 0o100000, S_IFDIR: 0o040000, S_IFLNK: 0o120000,
};
const where = (p, name = 'path') => {
    if (p instanceof Uint8Array) p = Buffer.from(p).toString();
    else if (p !== null && typeof p === 'object' && p.protocol === 'file:') p = require('url').fileURLToPath(p);
    if (typeof p !== 'string') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', `The "${name}" argument must be of type string or an instance of Buffer or URL. Received ${p === null ? 'null' : typeof p}`);
    if (p.includes('\0')) throw H.error(TypeError, 'ERR_INVALID_ARG_VALUE', `The argument '${name}' must be a string without null bytes`);
    // Worked out here, so `folder/../file` is fine as long as it stays inside.
    return p.startsWith('@') ? p : path.resolve(H.root, p);
};
const encodingOf = (o) => (typeof o === 'string' ? o : (o && o.encoding) || null);
const flagsOf = (f) => {
    if (typeof f !== 'number') return f;
    const c = constants, way = f & 3, plus = way === c.O_RDWR ? '+' : '';
    const x = f & c.O_EXCL ? 'x' : '';
    if (f & c.O_APPEND) return `a${x}${plus}`;
    if (f & c.O_TRUNC || (f & c.O_CREAT && x)) return `w${x}${plus}`;
    return way === c.O_RDONLY ? 'r' : f & c.O_CREAT ? `a${plus}` : 'r+';
};
const notHere = (name) => () => { throw H.error(Error, 'ERR_SIXM_UNSUPPORTED', `fs.${name} isn't in SixM (docs/sixm/nodejs.md)`); };

class Stats {
    constructor([kind, size, mtimeMs, atimeMs, birthtimeMs, mode, ino]) {
        Object.assign(this, { dev: 0, mode, nlink: 1, uid: 0, gid: 0, rdev: 0, blksize: 4096, ino, size, blocks: Math.ceil(size / 512), atimeMs, mtimeMs, ctimeMs: mtimeMs, birthtimeMs });
        for (const t of ['atime', 'mtime', 'ctime', 'birthtime']) this[t] = new Date(this[`${t}Ms`]);
        Object.defineProperty(this, 'kind', { value: kind });
    }
}
class Dirent {
    constructor(name, kind, parent) {
        this.name = name;
        this.parentPath = this.path = parent;
        Object.defineProperty(this, 'kind', { value: kind });
    }
}
class Dir {
    #left;
    constructor(p) {
        this.path = p;
        this.#left = F.list(p).map(([name, kind]) => new Dirent(name, kind, p));
    }
    readSync() { return this.#left.shift() || null; }
    closeSync() { this.#left = []; }
    read(cb) { return cb ? soon(() => cb(null, this.readSync())) : Promise.resolve(this.readSync()); }
    close(cb) {
        this.closeSync();
        return cb ? soon(() => cb(null)) : Promise.resolve();
    }
    async *[Symbol.asyncIterator]() { for (let d = this.readSync(); d; d = this.readSync()) yield d; }
}
for (const C of [Stats, Dirent]) {
    Object.assign(C.prototype, {
        isFile() { return this.kind === 1; },
        isDirectory() { return this.kind === 2; },
        isSymbolicLink() { return this.kind === 3; },
        isFIFO: () => false, isSocket: () => false, isBlockDevice: () => false, isCharacterDevice: () => false,
    });
}

const readAll = (fd) => {
    const parts = [];
    for (;;) {
        const b = F.fd_read(fd, 1048576, null);
        if (b.length === 0) return Buffer.concat(parts);
        parts.push(b);
    }
};
const writeData = (file, data, options, flag) => {
    if (typeof data !== 'string' && !ArrayBuffer.isView(data)) throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', `The "data" argument must be of type string or an instance of Buffer, TypedArray, or DataView. Received ${data === null ? 'null' : typeof data}`);
    const bytes = toBytes(data, encodingOf(options) || 'utf8');
    if (typeof file === 'number') F.fd_write(file, bytes, null);
    else F.write(where(file, 'file'), bytes, flagsOf((options && options.flag) || flag));
};
const list = (p, options, inside, out) => {
    for (const [name, kind] of F.list(p)) {
        const shown = inside ? path.join(inside, name) : name;
        out.push(options.withFileTypes ? new Dirent(name, kind, p) : encodingOf(options) === 'buffer' ? Buffer.from(shown) : shown);
        if (options.recursive && kind === 2) list(path.join(p, name), options, shown, out);
    }
    return out;
};
const copyTree = (from, to, options) => {
    const s = sync.statSync(from);
    if (options.filter && !options.filter(from, to)) return;
    if (!s.isDirectory()) {
        if (options.force === false && sync.existsSync(to)) {
            if (options.errorOnExist) throw H.error(Error, 'ERR_FS_CP_EEXIST', `Target already exists: ${to}`);
            return;
        }
        F.copy(where(from), where(to), false);
        return;
    }
    if (!options.recursive) throw H.error(Error, 'ERR_FS_EISDIR', `Recursive option not enabled, cannot copy a directory: ${from}`);
    const [a, b] = [where(from), where(to)];
    if (`${b}${path.sep}`.startsWith(`${a}${path.sep}`)) throw H.error(Error, 'ERR_FS_CP_EINVAL', `Cannot copy ${from} to a subdirectory of itself ${to}`);
    F.mkdir(b, true);
    for (const [name] of F.list(a)) copyTree(path.join(a, name), path.join(b, name), options);
};

// The work itself, named as Node.js names the synchronous functions.
const sync = {
    readFileSync(file, options) {
        const flag = options && options.flag;
        const b = typeof file === 'number' ? readAll(file) : flag && flag !== 'r' ? withFile(file, flag, readAll) : wrap(F.read(where(file)));
        const e = encodingOf(options);
        return e && e !== 'buffer' ? b.toString(e) : b;
    },
    writeFileSync(file, data, options) { writeData(file, data, options, 'w'); },
    appendFileSync(file, data, options) { writeData(file, data, options, 'a'); },
    existsSync(p) {
        try { return F.kind(where(p)) !== 0; } catch (_) { return false; }
    },
    accessSync(p, mode = 0) {
        F.stat(where(p), true);
        // Whether it may be written shows when it is opened for that.
        if (mode & constants.W_OK && F.kind(where(p)) === 1) F.fd_close(F.open(where(p), 'r+'));
    },
    statSync(p, options) {
        try {
            return new Stats(F.stat(where(p), true));
        } catch (e) {
            if (options && options.throwIfNoEntry === false && e.code === 'ENOENT') return undefined;
            throw e;
        }
    },
    lstatSync(p, options) {
        try {
            return new Stats(F.stat(where(p), false));
        } catch (e) {
            if (options && options.throwIfNoEntry === false && e.code === 'ENOENT') return undefined;
            throw e;
        }
    },
    readdirSync(p, options) { return list(where(p), typeof options === 'string' ? { encoding: options } : options || {}, '', []); },
    opendirSync(p) { return new Dir(where(p)); },
    mkdirSync(p, options) {
        const all = !!(options && options.recursive);
        const full = where(p);
        return F.mkdir(full, all) && all ? full : undefined;
    },
    mkdtempSync(prefix) {
        for (let i = 0; ; i++) {
            const p = where(prefix + Buffer.from(F.random(6)).toString('base64').replace(/[^a-zA-Z0-9]/g, 'x').slice(0, 6));
            try {
                F.mkdir(p, false);
                return p;
            } catch (e) {
                if (e.code !== 'EEXIST' || i > 10) throw e;
            }
        }
    },
    unlinkSync(p) { F.unlink(where(p)); },
    rmdirSync(p, options) {
        if (options && options.recursive) F.remove_all(where(p));
        else F.rmdir(where(p));
    },
    rmSync(p, options = {}) {
        const full = where(p);
        try {
            if (options && options.recursive) F.remove_all(full);
            else if (F.stat(full, false)[0] === 2) throw H.error(Error, 'ERR_FS_EISDIR', `Path is a directory: rm returned EISDIR (is a directory) ${full}`);
            else F.unlink(full);
        } catch (e) {
            if (!(options && options.force && e.code === 'ENOENT')) throw e;
        }
    },
    renameSync(from, to) { F.rename(where(from, 'oldPath'), where(to, 'newPath')); },
    copyFileSync(from, to, mode = 0) { F.copy(where(from, 'src'), where(to, 'dest'), (mode & constants.COPYFILE_EXCL) !== 0); },
    cpSync(from, to, options = {}) { copyTree(from, to, options); },
    realpathSync(p) { return path.normalize(F.real(where(p))); },
    truncateSync(file, len = 0) {
        if (typeof file === 'number') F.fd_truncate(file, len);
        else withFile(file, 'r+', (fd) => F.fd_truncate(fd, len));
    },
    openSync(p, flags = 'r') { return F.open(where(p), flagsOf(flags)); },
    closeSync(fd) { F.fd_close(fd); },
    fstatSync(fd) { return new Stats(F.fd_stat(fd)); },
    ftruncateSync(fd, len = 0) { F.fd_truncate(fd, len); },
    fsyncSync(fd) { F.fd_stat(fd); },
    fdatasyncSync(fd) { F.fd_stat(fd); },
    readSync(fd, buffer, offset, length, position) {
        if (offset !== null && typeof offset === 'object') ({ offset, length, position } = offset);
        const into = new Uint8Array(buffer.buffer, buffer.byteOffset, buffer.byteLength);
        offset = offset === undefined || offset === null ? 0 : offset;
        length = length === undefined || length === null ? into.length - offset : length;
        if (!(offset >= 0 && length >= 0 && offset + length <= into.length)) throw H.error(RangeError, 'ERR_OUT_OF_RANGE', `The value of "length" is out of range. Received ${length}`);
        const b = F.fd_read(fd, length, typeof position === 'bigint' ? Number(position) : typeof position === 'number' && position >= 0 ? position : null);
        into.set(b, offset);
        return b.length;
    },
    writeSync(fd, data, offset, length, position) {
        let bytes, at;
        if (typeof data === 'string') [bytes, at] = [toBytes(data, length || 'utf8'), offset];
        else {
            if (offset !== null && typeof offset === 'object') ({ offset, length, position } = offset);
            offset = offset || 0;
            bytes = toBytes(data);
            if (!(offset >= 0 && offset <= bytes.length) || (length !== undefined && length !== null && !(length >= 0 && offset + length <= bytes.length))) throw H.error(RangeError, 'ERR_OUT_OF_RANGE', 'The value of "offset" or "length" is out of range');
            bytes = bytes.subarray(offset, length === undefined || length === null ? undefined : offset + length);
            at = position;
        }
        F.fd_write(fd, bytes, typeof at === 'number' && at >= 0 ? at : null);
        return bytes.length;
    },
    // Changing owners, rights and times does nothing useful for a script; packages that try go on.
    chmodSync(p) { F.stat(where(p), true); },
    utimesSync(p) { F.stat(where(p), true); },
    futimesSync(fd) { F.fd_stat(fd); },
};
const withFile = (file, flag, f) => {
    const fd = F.open(where(file), flagsOf(flag));
    try { return f(fd); } finally { F.fd_close(fd); }
};

// Answers after the code that asked, in the same tick while that has time left, or else in the next.
const soon = (fn) => {
    if (N.node.running() > 20) globalThis.setImmediate(fn);
    else queueMicrotask(fn);
};
const promised = (f) => (...args) => new Promise((resolve, reject) => {
    let done;
    try {
        const value = f(...args);
        done = () => resolve(value);
    } catch (e) {
        done = () => reject(e);
    }
    soon(done);
});
const fs = { ...sync, constants, ...constants, Stats, Dirent, Dir };
const promises = { constants };
const custom = Symbol.for('nodejs.util.promisify.custom');
for (const name of Object.keys(sync)) {
    const short = name.slice(0, -4);
    if (short === 'exists') continue;
    promises[short] = promised(sync[name]);
    fs[short] = (...args) => {
        const cb = args.pop();
        if (typeof cb !== 'function') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "cb" argument must be of type function');
        // The buffer comes back too.
        const also = short === 'read' || short === 'write' ? [args[1]] : [];
        promises[short](...args).then((v) => soonThrow(cb, null, v, ...also), (e) => soonThrow(cb, e));
    };
}
// What a callback throws is an error of its own, not a rejected promise.
const soonThrow = (cb, ...args) => {
    try { cb(...args); } catch (e) { H.report(e); }
};
fs.exists = (p, cb) => { soon(() => cb(sync.existsSync(p))); };
fs.exists[custom] = (p) => Promise.resolve(sync.existsSync(p));
fs.read[custom] = (fd, buffer, ...rest) => promises.read(fd, buffer, ...rest).then((bytesRead) => ({ bytesRead, buffer }));
fs.write[custom] = (fd, buffer, ...rest) => promises.write(fd, buffer, ...rest).then((bytesWritten) => ({ bytesWritten, buffer }));
fs.realpathSync.native = sync.realpathSync;
fs.realpath.native = fs.realpath;

class FileHandle {
    constructor(fd) { this.fd = fd; }
    async read(buffer, ...rest) {
        if (!ArrayBuffer.isView(buffer)) {
            const o = buffer || {};
            buffer = o.buffer || Buffer.alloc(16384);
            rest = [o];
        }
        return { bytesRead: await promises.read(this.fd, buffer, ...rest), buffer };
    }
    async write(buffer, ...rest) { return { bytesWritten: await promises.write(this.fd, buffer, ...rest), buffer }; }
    readFile(options) { return promises.readFile(this.fd, options); }
    writeFile(data, options) { return promises.writeFile(this.fd, data, options); }
    appendFile(data, options) { return promises.appendFile(this.fd, data, options); }
    stat() { return promises.fstat(this.fd); }
    truncate(len) { return promises.ftruncate(this.fd, len); }
    async sync() {}
    async datasync() {}
    async close() {
        const { fd } = this;
        this.fd = -1;
        if (fd >= 0) F.fd_close(fd);
    }
}
const byNumber = ['open', 'close', 'fstat', 'ftruncate', 'fsync', 'fdatasync', 'read', 'write', 'futimes'];
fs.promises = Object.fromEntries(Object.entries(promises).filter(([k]) => !byNumber.includes(k)));
fs.promises.open = async (p, flags) => new FileHandle(await promises.open(p, flags));

fs.createReadStream = (file, options) => {
    const o = typeof options === 'string' ? { encoding: options } : options || {};
    let fd = typeof o.fd === 'number' ? o.fd : null, at = o.start === undefined ? null : o.start;
    let left = o.end === undefined ? Infinity : o.end - (o.start || 0) + 1;
    const s = new Readable({
        highWaterMark: o.highWaterMark || 65536,
        encoding: o.encoding,
        read(n) {
            try {
                open();
                const b = left > 0 ? F.fd_read(fd, Math.min(n, left), at) : [];
                if (at !== null) at += b.length;
                left -= b.length;
                s.bytesRead += b.length;
                s.push(b.length > 0 ? wrap(b) : null);
            } catch (e) {
                s.destroy(e);
            }
        },
        destroy(e, cb) {
            if (fd !== null && o.autoClose !== false) F.fd_close(fd);
            fd = null;
            cb(e);
        },
    });
    const open = () => {
        if (fd !== null) return;
        fd = s.fd = sync.openSync(file, o.flags || 'r');
        s.pending = false;
        s.emit('open', fd);
        s.emit('ready');
    };
    Object.assign(s, { path: file, bytesRead: 0, pending: true, fd });
    s.close = (cb) => { s.destroy(null, cb); };
    // Not before the caller can listen for the error.
    soon(() => { if (!s.destroyed) try { open(); } catch (e) { s.destroy(e); } });
    return s;
};
fs.createWriteStream = (file, options) => {
    const o = typeof options === 'string' ? { encoding: options } : options || {};
    let fd = typeof o.fd === 'number' ? o.fd : null, at = o.start === undefined ? null : o.start;
    const open = () => {
        if (fd !== null) return;
        fd = s.fd = sync.openSync(file, o.flags || 'w');
        s.pending = false;
        s.emit('open', fd);
        s.emit('ready');
    };
    const s = new Writable({
        highWaterMark: o.highWaterMark || 16384,
        defaultEncoding: o.encoding,
        write(chunk, encoding, cb) {
            open();
            F.fd_write(fd, chunk, at);
            if (at !== null) at += chunk.length;
            s.bytesWritten += chunk.length;
            cb();
        },
        final(cb) {
            open();
            cb();
        },
        destroy(e, cb) {
            if (fd !== null && o.autoClose !== false) F.fd_close(fd);
            fd = null;
            cb(e);
        },
    });
    Object.assign(s, { path: file, bytesWritten: 0, pending: true, fd });
    s.close = (cb) => {
        if (cb) s.once('close', cb);
        s.end();
    };
    soon(() => { if (!s.destroyed) try { open(); } catch (e) { s.destroy(e); } });
    return s;
};
for (const name of ['watch', 'watchFile', 'unwatchFile', 'link', 'linkSync', 'symlink', 'symlinkSync', 'readlink', 'readlinkSync', 'chown', 'chownSync', 'readv', 'readvSync', 'writev', 'writevSync']) fs[name] = notHere(name);
module.exports = fs;
