// SixM's `buffer`, from nodejs.org/api/buffer.html. A Buffer is a Uint8Array, as in Node.js.
const F = N.node;
const MAX = 2 ** 31 - 1;

const normalizeEncoding = (e) => {
    if (e === undefined || e === null || e === '') return 'utf8';
    switch (String(e).toLowerCase()) {
        case 'utf8': case 'utf-8': return 'utf8';
        case 'latin1': case 'binary': return 'latin1';
        case 'ucs2': case 'ucs-2': case 'utf16le': case 'utf-16le': return 'utf16le';
        case 'ascii': case 'hex': case 'base64': case 'base64url': return String(e).toLowerCase();
        default: return undefined;
    }
};
const encodingOf = (e) => {
    const n = normalizeEncoding(e);
    if (!n) throw H.error(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${e}`);
    return n;
};
const badType = (name, what, v) => H.error(TypeError, 'ERR_INVALID_ARG_TYPE', `The "${name}" argument must be ${what}. Received ${v === null ? 'null' : typeof v}`);
const range = (name, v) => H.error(RangeError, 'ERR_OUT_OF_RANGE', `The value of "${name}" is out of range. Received ${String(v)}`);
const encode = (text, encoding) => F.encode(text.toWellFormed(), encoding);

class FastBuffer extends Uint8Array {}
function Buffer(value, encoding, length) {
    return typeof value === 'number' ? Buffer.alloc(value) : Buffer.from(value, encoding, length);
}
Buffer.prototype = FastBuffer.prototype;
Object.defineProperty(Buffer.prototype, 'constructor', { value: Buffer, writable: true, configurable: true });
Object.setPrototypeOf(Buffer, Uint8Array);
Object.defineProperty(Buffer, Symbol.species, { get: () => FastBuffer, configurable: true });

const wrap = (u8) => Object.setPrototypeOf(u8, Buffer.prototype);
const isBytes = (v) => v instanceof Uint8Array;
const asBytes = (v, name) => {
    if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
    if (v instanceof ArrayBuffer) return new Uint8Array(v);
    throw badType(name, 'an instance of Buffer or Uint8Array', v);
};

Buffer.poolSize = 8192;
Buffer.isBuffer = (v) => v instanceof Buffer;
Buffer.isEncoding = (e) => typeof e === 'string' && e !== '' && normalizeEncoding(e) !== undefined;
Buffer.byteLength = (v, encoding) => {
    if (typeof v !== 'string') return asBytes(v, 'string').length;
    const e = normalizeEncoding(encoding) || 'utf8';
    if (e === 'latin1' || e === 'ascii') return v.length;
    if (e === 'utf16le') return v.length * 2;
    if (e === 'hex') return v.length >>> 1;
    return encode(v, e).length;
};
const size = (n) => {
    if (typeof n !== 'number') throw badType('size', 'of type number', n);
    if (!(n >= 0 && n <= MAX)) throw range('size', n);
    return n;
};
// Functions of the old kind: some packages write `new Buffer.alloc(1)`.
Buffer.alloc = function (n, fill, encoding) {
    const b = new FastBuffer(size(n));
    return fill === undefined || fill === 0 || n === 0 ? b : b.fill(fill, encoding);
};
// Always zeroed here: a script never sees memory something else used.
Buffer.allocUnsafe = Buffer.allocUnsafeSlow = function (n) { return new FastBuffer(size(n)); };
Buffer.from = function (v, encoding, length) {
    if (typeof v === 'string') return wrap(encode(v, encodingOf(encoding)));
    if (v instanceof ArrayBuffer || (typeof SharedArrayBuffer === 'function' && v instanceof SharedArrayBuffer)) return new FastBuffer(v, encoding, length);
    if (v !== null && typeof v === 'object') {
        if (ArrayBuffer.isView(v)) return new FastBuffer(v);
        const inner = typeof v.valueOf === 'function' ? v.valueOf() : v;
        if (inner !== v && inner !== null && (typeof inner === 'string' || typeof inner === 'object')) return Buffer.from(inner, encoding, length);
        if (v.type === 'Buffer' && Array.isArray(v.data)) return new FastBuffer(v.data);
        if (Array.isArray(v) || typeof v.length === 'number') return new FastBuffer(Array.from({ length: size(v.length) }, (_, i) => v[i]));
        if (typeof v[Symbol.toPrimitive] === 'function') return Buffer.from(v[Symbol.toPrimitive]('string'), encoding);
    }
    throw badType('value', 'of type string or an instance of Buffer, ArrayBuffer or Array', v);
};
Buffer.of = (...bytes) => new FastBuffer(bytes);
Buffer.concat = (list, total) => {
    if (!Array.isArray(list)) throw badType('list', 'an Array', list);
    const all = list.map((b, i) => {
        if (!isBytes(b)) throw badType(`list[${i}]`, 'an instance of Buffer or Uint8Array', b);
        return b;
    });
    if (total === undefined) total = all.reduce((n, b) => n + b.length, 0);
    const out = Buffer.alloc(total);
    let at = 0;
    for (const b of all) {
        if (at >= total) break;
        out.set(at + b.length > total ? b.subarray(0, total - at) : b, at);
        at += b.length;
    }
    return out;
};
Buffer.compare = (a, b) => {
    [a, b] = [asBytes(a, 'buf1'), asBytes(b, 'buf2')];
    const n = Math.min(a.length, b.length);
    for (let i = 0; i < n; i++) if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1;
    return Math.sign(a.length - b.length);
};

const clamp = (v, fallback, max) => {
    v = v === undefined ? fallback : Math.trunc(Number(v)) || 0;
    return Math.min(Math.max(v, 0), max);
};
const define = (methods) => {
    for (const k of Reflect.ownKeys(methods)) Object.defineProperty(Buffer.prototype, k, { value: methods[k], writable: true, configurable: true });
};
const search = (b, v, from, encoding, last) => {
    if (typeof from === 'string') [encoding, from] = [from, undefined];
    let start = from === undefined || Number.isNaN(+from) ? (last ? b.length : 0) : Math.trunc(+from);
    if (start < 0) start += b.length;
    if (start < 0) {
        if (last) return -1;
        start = 0;
    }
    if (typeof v === 'number') return last ? Uint8Array.prototype.lastIndexOf.call(b, v & 255, start) : Uint8Array.prototype.indexOf.call(b, v & 255, start);
    const what = typeof v === 'string' ? encode(v, encodingOf(encoding)) : asBytes(v, 'value');
    if (what.length === 0) return Math.min(start, b.length);
    const step = last ? -1 : 1;
    for (let i = last ? Math.min(start, b.length - what.length) : start; i >= 0 && i <= b.length - what.length; i += step) {
        let j = 0;
        while (j < what.length && b[i + j] === what[j]) j++;
        if (j === what.length) return i;
    }
    return -1;
};
define({
    toString(encoding, start, end) {
        const from = clamp(start, 0, this.length), to = clamp(end, this.length, this.length);
        if (to <= from) return '';
        return F.decode(from === 0 && to === this.length ? this : this.subarray(from, to), encodingOf(encoding));
    },
    toJSON() { return { type: 'Buffer', data: Array.from(this) }; },
    equals(other) { return this === other || Buffer.compare(this, other) === 0; },
    compare(other, start, end, thisStart, thisEnd) {
        const b = asBytes(other, 'target');
        return Buffer.compare(this.subarray(clamp(thisStart, 0, this.length), clamp(thisEnd, this.length, this.length)), b.subarray(clamp(start, 0, b.length), clamp(end, b.length, b.length)));
    },
    slice(start, end) { return this.subarray(start, end); },
    write(text, offset, length, encoding) {
        if (typeof text !== 'string') throw badType('argument', 'of type string', text);
        if (typeof offset === 'string') [encoding, offset, length] = [offset, undefined, undefined];
        else if (typeof length === 'string') [encoding, length] = [length, undefined];
        offset = offset === undefined ? 0 : offset;
        if (!(offset >= 0 && offset <= this.length)) throw range('offset', offset);
        const e = encodingOf(encoding);
        const room = Math.min(length === undefined ? Infinity : length, this.length - offset);
        const b = encode(text, e);
        let n = Math.min(b.length, room);
        // Never half a character.
        if (e === 'utf8' && n < b.length) while (n > 0 && (b[n] & 0xc0) === 0x80) n--;
        if (e === 'utf16le') n -= n % 2;
        this.set(b.subarray(0, n), offset);
        return n;
    },
    copy(target, targetStart, start, end) {
        const from = clamp(start, 0, this.length), at = clamp(targetStart, 0, target.length);
        const n = Math.max(Math.min(clamp(end, this.length, this.length) - from, target.length - at), 0);
        asBytes(target, 'target').set(this.subarray(from, from + n), at);
        return n;
    },
    fill(v, start, end, encoding) {
        if (typeof start === 'string') [encoding, start, end] = [start, undefined, undefined];
        else if (typeof end === 'string') [encoding, end] = [end, undefined];
        const from = clamp(start, 0, this.length), to = clamp(end, this.length, this.length);
        if (typeof v === 'number' || typeof v === 'boolean') return Uint8Array.prototype.fill.call(this, Number(v) & 255, from, to);
        const b = typeof v === 'string' ? encode(v, encodingOf(encoding)) : asBytes(v, 'value');
        if (b.length === 0) {
            if (typeof v === 'string' && v !== '') throw H.error(TypeError, 'ERR_INVALID_ARG_VALUE', `The argument 'value' is invalid. Received '${v}'`);
            return Uint8Array.prototype.fill.call(this, 0, from, to);
        }
        for (let i = from; i < to; i++) this[i] = b[(i - from) % b.length];
        return this;
    },
    indexOf(v, from, encoding) { return search(this, v, from, encoding, false); },
    lastIndexOf(v, from, encoding) { return search(this, v, from, encoding, true); },
    includes(v, from, encoding) { return search(this, v, from, encoding, false) !== -1; },
    readUIntBE(at, n) { return number(this, at, n, false); },
    readUIntLE(at, n) { return number(this, at, n, true); },
    readIntBE(at, n) { return signed(number(this, at, n, false), n); },
    readIntLE(at, n) { return signed(number(this, at, n, true), n); },
    writeUIntBE(v, at, n) { return put(this, v, at, n, false, 0, 2 ** (8 * n) - 1); },
    writeUIntLE(v, at, n) { return put(this, v, at, n, true, 0, 2 ** (8 * n) - 1); },
    writeIntBE(v, at, n) { return put(this, v, at, n, false, -(2 ** (8 * n - 1)), 2 ** (8 * n - 1) - 1); },
    writeIntLE(v, at, n) { return put(this, v, at, n, true, -(2 ** (8 * n - 1)), 2 ** (8 * n - 1) - 1); },
});
Object.defineProperty(Buffer.prototype, 'parent', { get() { return this.buffer; }, configurable: true });
Object.defineProperty(Buffer.prototype, 'offset', { get() { return this.byteOffset; }, configurable: true });

const place = (b, at, n) => {
    if (typeof at !== 'number') throw badType('offset', 'of type number', at);
    if (!Number.isInteger(at) || at < 0 || at + n > b.length) {
        if (Number.isInteger(at) && b.length < n) throw H.error(RangeError, 'ERR_BUFFER_OUT_OF_BOUNDS', 'Attempt to access memory outside buffer bounds');
        throw range('offset', at);
    }
};
const width = (n) => { if (!(Number.isInteger(n) && n >= 1 && n <= 6)) throw range('byteLength', n); };
const number = (b, at, n, little) => {
    width(n);
    place(b, at, n);
    let v = 0;
    for (let i = 0; i < n; i++) v = v * 256 + b[at + (little ? n - 1 - i : i)];
    return v;
};
const signed = (v, n) => (v >= 2 ** (8 * n - 1) ? v - 2 ** (8 * n) : v);
const put = (b, v, at, n, little, min, max) => {
    width(n);
    v = +v;
    if (v < min || v > max) throw range('value', v);
    place(b, at, n);
    let left = Math.trunc(v) || 0;
    if (left < 0) left += 2 ** (8 * n);
    for (let i = 0; i < n; i++) {
        b[at + (little ? i : n - 1 - i)] = left % 256;
        left = Math.floor(left / 256);
    }
    return at + n;
};
// The fixed-size ones, on a DataView: readInt16LE, writeDoubleBE and so on, with Node.js's `Uint` spelling too.
for (const [name, view, n, min, max] of [
    ['Int8', 'Int8', 1, -128, 127], ['UInt8', 'Uint8', 1, 0, 255], ['Int16', 'Int16', 2, -32768, 32767], ['UInt16', 'Uint16', 2, 0, 65535],
    ['Int32', 'Int32', 4, -2147483648, 2147483647], ['UInt32', 'Uint32', 4, 0, 4294967295], ['Float', 'Float32', 4], ['Double', 'Float64', 8],
    ['BigInt64', 'BigInt64', 8, -(2n ** 63n), 2n ** 63n - 1n], ['BigUInt64', 'BigUint64', 8, 0n, 2n ** 64n - 1n],
]) {
    for (const end of n === 1 ? [''] : ['LE', 'BE']) {
        const little = end === 'LE';
        const read = function (at = 0) {
            place(this, at, n);
            return new DataView(this.buffer, this.byteOffset, this.length)[`get${view}`](at, little);
        };
        const write = function (v, at = 0) {
            if (typeof min !== 'bigint') v = +v;
            if (min !== undefined && (v < min || v > max)) throw range('value', v);
            place(this, at, n);
            new DataView(this.buffer, this.byteOffset, this.length)[`set${view}`](at, v, little);
            return at + n;
        };
        for (const spelled of new Set([name, name.replace('UInt', 'Uint')])) define({ [`read${spelled}${end}`]: read, [`write${spelled}${end}`]: write });
    }
}
define({ readUintBE: Buffer.prototype.readUIntBE, readUintLE: Buffer.prototype.readUIntLE, writeUintBE: Buffer.prototype.writeUIntBE, writeUintLE: Buffer.prototype.writeUIntLE });
for (const n of [2, 4, 8]) {
    define({
        [`swap${n * 8}`]() {
            if (this.length % n !== 0) throw H.error(RangeError, 'ERR_INVALID_BUFFER_SIZE', `Buffer size must be a multiple of ${n * 8}-bits`);
            for (let i = 0; i < this.length; i += n) Uint8Array.prototype.reverse.call(new Uint8Array(this.buffer, this.byteOffset + i, n));
            return this;
        },
    });
}
define({
    [Symbol.for('nodejs.util.inspect.custom')]() {
        const shown = F.decode(this.subarray(0, 50), 'hex').replace(/(..)(?=.)/g, '$1 ');
        return `<Buffer${shown ? ` ${shown}` : ''}${this.length > 50 ? ` ... ${this.length - 50} more byte${this.length > 51 ? 's' : ''}` : ''}>`;
    },
});

const atob = (text) => {
    const s = String(text).replace(/[\t\n\f\r ]/g, '').replace(/={1,2}$/, '');
    if (s.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(s)) throw H.error(Error, 'ERR_INVALID_CHARACTER', 'The string to be decoded is not correctly encoded.');
    return Buffer.from(s, 'base64').toString('latin1');
};
const btoa = (text) => {
    text = String(text);
    if (/[^\0-\xff]/.test(text)) throw H.error(Error, 'ERR_INVALID_CHARACTER', 'Invalid character');
    return Buffer.from(text, 'latin1').toString('base64');
};

module.exports = {
    Buffer, SlowBuffer: Buffer.allocUnsafe, kMaxLength: MAX, kStringMaxLength: 2 ** 29, constants: { MAX_LENGTH: MAX, MAX_STRING_LENGTH: 2 ** 29 },
    INSPECT_MAX_BYTES: 50, atob, btoa,
};
// For SixM's other modules only.
Object.defineProperty(module.exports, 'normalizeEncoding', { value: normalizeEncoding });
Object.defineProperty(module.exports, 'toBytes', { value: (v, encoding, name = 'data') => (typeof v === 'string' ? encode(v, encodingOf(encoding)) : asBytes(v, name)) });
Object.defineProperty(module.exports, 'wrap', { value: wrap });
