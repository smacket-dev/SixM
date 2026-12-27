// SixM's `crypto`, from nodejs.org/api/crypto.html: hashes, HMAC and random bytes, by RustCrypto and the system.
const F = N.node;
const { Buffer, toBytes, wrap } = require('buffer');
const { Transform } = require('stream');
const { inherits } = require('util');

const hashes = ['md5', 'sha1', 'sha224', 'sha256', 'sha384', 'sha512', 'sha512-256'];
const known = (name) => {
    if (typeof name !== 'string') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "algorithm" argument must be of type string');
    const n = name.toLowerCase().replace(/^rsa-/, '').replace(/^sha-/, 'sha').replace('sha512/256', 'sha512-256');
    if (!hashes.includes(n)) throw H.error(Error, 'ERR_CRYPTO_INVALID_DIGEST', `Invalid digest: ${name} (SixM has ${hashes.join(', ')})`);
    return n;
};
const out = (bytes, encoding) => {
    const b = wrap(bytes);
    return encoding && encoding !== 'buffer' ? b.toString(encoding) : b;
};

// Only secret keys: SixM has no public-key cryptography.
class KeyObject {
    #bytes;
    constructor(bytes) { this.#bytes = bytes; }
    get type() { return 'secret'; }
    get symmetricKeySize() { return this.#bytes.length; }
    export(options) {
        const b = Buffer.from(this.#bytes);
        return options && options.format === 'jwk' ? { kty: 'oct', k: b.toString('base64url') } : b;
    }
    equals(other) { return other instanceof KeyObject && other.export().equals(this.#bytes); }
}
const createSecretKey = (key, encoding) => new KeyObject(Buffer.from(toBytes(key, encoding, 'key')));

// Keeps what it is given until the end: one call then does all of it.
function Hash(name, key) {
    Transform.call(this);
    this.name = known(name);
    this.key = key === undefined ? null : toBytes(key instanceof KeyObject ? key.export() : key, 'utf8', 'key').slice();
    this.parts = [];
    this.over = false;
}
inherits(Hash, Transform);
const finished = () => H.error(Error, 'ERR_CRYPTO_HASH_FINALIZED', 'Digest already called');
Hash.prototype.update = function (data, encoding) {
    if (this.over) throw finished();
    // A copy, as the caller may change it before the end.
    this.parts.push(typeof data === 'string' ? toBytes(data, encoding) : toBytes(data).slice());
    return this;
};
Hash.prototype.digest = function (encoding) {
    if (this.over) throw finished();
    this.over = true;
    const data = this.parts.length === 1 ? this.parts[0] : Buffer.concat(this.parts);
    this.parts = [];
    return out(F.digest(this.name, this.key, data), encoding);
};
Hash.prototype.copy = function () {
    if (this.over) throw finished();
    const h = new Hash(this.name);
    h.key = this.key;
    h.parts = [...this.parts];
    return h;
};
// As a stream, all at once: the digest is there when `end` returns, as in Node.js (`h.end(); h.read()`).
Hash.prototype.write = function (chunk, encoding, cb) {
    if (typeof encoding === 'function') [cb, encoding] = [encoding, undefined];
    if (this._writableState.ending || this.destroyed || this.over) return Transform.prototype.write.call(this, chunk, encoding, cb);
    this.update(chunk, encoding);
    if (cb) queueMicrotask(() => cb(null));
    return true;
};
Hash.prototype.end = function (chunk, encoding, cb) {
    if (typeof chunk === 'function') [cb, chunk] = [chunk, undefined];
    else if (typeof encoding === 'function') [cb, encoding] = [encoding, undefined];
    if (!this._writableState.ending && !this.destroyed) {
        if (chunk !== undefined && chunk !== null) this.write(chunk, encoding);
        if (this.over) return this.destroy(finished());
        this.push(this.digest());
        this.push(null);
    }
    return Transform.prototype.end.call(this, cb);
};
Hash.prototype._transform = function (data, encoding, done) { done(finished()); };

const later = (cb, make) => {
    if (typeof cb !== 'function') return make();
    let value, error = null;
    try { value = make(); } catch (e) { error = e; }
    queueMicrotask(() => (error ? cb(error) : cb(null, value)));
    return undefined;
};
const bytes = (n) => {
    if (typeof n !== 'number') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "size" argument must be of type number');
    if (!(Number.isInteger(n) && n >= 0 && n <= 1048576)) throw H.error(RangeError, 'ERR_OUT_OF_RANGE', `The value of "size" is out of range. It must be >= 0 && <= 1048576. Received ${n}`);
    return wrap(F.random(n));
};
const fill = (target, offset = 0, length = undefined) => {
    const view = ArrayBuffer.isView(target) ? new Uint8Array(target.buffer, target.byteOffset, target.byteLength) : new Uint8Array(target);
    const end = length === undefined ? view.length : offset + length;
    if (!(offset >= 0 && end >= offset && end <= view.length)) throw H.error(RangeError, 'ERR_OUT_OF_RANGE', 'The value of "offset" or "size" is out of range');
    for (let at = offset; at < end; at += 1048576) view.set(F.random(Math.min(1048576, end - at)), at);
    return target;
};
const randomInt = (min, max, cb) => {
    if (max === undefined || typeof max === 'function') [min, max, cb] = [0, min, max];
    if (!Number.isSafeInteger(min) || !Number.isSafeInteger(max)) throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "min" and "max" arguments must be safe integers');
    const range = max - min;
    if (!(range > 0 && range <= 2 ** 48 - 1)) throw H.error(RangeError, 'ERR_OUT_OF_RANGE', 'The value of "max" is out of range');
    return later(cb, () => {
        // Numbers past the last whole multiple would make small results likelier.
        const limit = 2 ** 48 - (2 ** 48 % range);
        for (;;) {
            const x = bytes(6).readUIntBE(0, 6);
            if (x < limit) return min + (x % range);
        }
    });
};
const randomUUID = () => {
    const b = bytes(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    return b.toString('hex').replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/, '$1-$2-$3-$4-$5');
};
const timingSafeEqual = (a, b) => {
    [a, b] = [toBytes(a), toBytes(b)];
    if (a.length !== b.length) throw H.error(RangeError, 'ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH', 'Input buffers must have the same byte length');
    let d = 0;
    for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i];
    return d === 0;
};
const getRandomValues = (array) => {
    if (!ArrayBuffer.isView(array) || array instanceof DataView || array instanceof Float32Array || array instanceof Float64Array) throw new TypeError('The data argument must be an integer-type TypedArray');
    if (array.byteLength > 65536) throw H.error(Error, 'QuotaExceededError', `The requested length exceeds 65,536 bytes`);
    return fill(array);
};

module.exports = {
    Hash, Hmac: Hash, KeyObject, createSecretKey,
    createHash: (name) => new Hash(name),
    createHmac: (name, key) => {
        if (key === undefined || key === null) throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "key" argument must be of type string or an instance of Buffer');
        return new Hash(name, key);
    },
    hash: (name, data, encoding = 'hex') => new Hash(name).update(data).digest(encoding),
    getHashes: () => [...hashes],
    randomBytes: (n, cb) => later(cb, () => bytes(n)),
    pseudoRandomBytes: (n, cb) => later(cb, () => bytes(n)),
    randomFillSync: fill,
    randomFill: (target, offset, size, cb) => {
        if (typeof offset === 'function') [cb, offset, size] = [offset, undefined, undefined];
        else if (typeof size === 'function') [cb, size] = [size, undefined];
        later(cb, () => fill(target, offset, size));
    },
    randomInt, randomUUID, timingSafeEqual, getRandomValues,
    webcrypto: { getRandomValues, randomUUID },
};
// What Node.js has besides says so when it is called, not as "undefined is not a function".
for (const name of [
    'createCipheriv', 'createDecipheriv', 'createSign', 'createVerify', 'createDiffieHellman', 'createECDH', 'createPrivateKey', 'createPublicKey',
    'generateKeyPair', 'generateKeyPairSync', 'hkdf', 'hkdfSync', 'pbkdf2', 'pbkdf2Sync', 'privateDecrypt', 'privateEncrypt',
    'publicDecrypt', 'publicEncrypt', 'scrypt', 'scryptSync', 'sign', 'verify',
]) {
    module.exports[name] = () => { throw H.error(Error, 'ERR_SIXM_UNSUPPORTED', `crypto.${name} isn't in SixM, which has hashes, HMAC and random bytes (docs/sixm/nodejs.md)`); };
}
