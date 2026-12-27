// SixM's `util`, from nodejs.org/api/util.html.
const { Buffer, normalizeEncoding } = require('buffer');
const custom = Symbol.for('nodejs.util.inspect.custom');
const promisified = Symbol.for('nodejs.util.promisify.custom');
const tag = (v) => Object.prototype.toString.call(v).slice(8, -1);
const typed = Object.getPrototypeOf(Uint8Array);

const types = {
    isDate: (v) => v instanceof Date,
    isRegExp: (v) => v instanceof RegExp,
    isNativeError: (v) => v instanceof Error,
    isPromise: (v) => v instanceof Promise,
    isMap: (v) => v instanceof Map,
    isSet: (v) => v instanceof Set,
    isWeakMap: (v) => v instanceof WeakMap,
    isWeakSet: (v) => v instanceof WeakSet,
    isArrayBuffer: (v) => v instanceof ArrayBuffer,
    isAnyArrayBuffer: (v) => v instanceof ArrayBuffer || tag(v) === 'SharedArrayBuffer',
    isSharedArrayBuffer: (v) => tag(v) === 'SharedArrayBuffer',
    isArrayBufferView: (v) => ArrayBuffer.isView(v),
    isTypedArray: (v) => v instanceof typed,
    isUint8Array: (v) => v instanceof Uint8Array,
    isDataView: (v) => v instanceof DataView,
    isAsyncFunction: (v) => typeof v === 'function' && tag(v).startsWith('Async'),
    isGeneratorFunction: (v) => typeof v === 'function' && tag(v).endsWith('GeneratorFunction'),
    isGeneratorObject: (v) => tag(v) === 'Generator',
    isBoxedPrimitive: (v) => v instanceof Number || v instanceof String || v instanceof Boolean || (typeof v === 'object' && (v instanceof Symbol || v instanceof BigInt)),
    isNumberObject: (v) => v instanceof Number,
    isStringObject: (v) => v instanceof String,
    isBooleanObject: (v) => v instanceof Boolean,
    isMapIterator: (v) => tag(v) === 'Map Iterator',
    isSetIterator: (v) => tag(v) === 'Set Iterator',
    isProxy: () => false,
};

const quote = (s) => {
    const q = !s.includes('\'') ? '\'' : !s.includes('"') ? '"' : !s.includes('`') ? '`' : '\'';
    // eslint-disable-next-line no-control-regex
    return q + s.replace(/[\0-\x1f\x7f\\]/g, (c) => ({ '\n': '\\n', '\t': '\\t', '\r': '\\r', '\b': '\\b', '\f': '\\f', '\v': '\\v', '\\': '\\\\' })[c]
        || `\\x${c.charCodeAt(0).toString(16).toUpperCase().padStart(2, '0')}`).replaceAll(q, q === '\'' && s.includes('\'') ? '\\\'' : q) + q;
};
const primitive = (v) => {
    if (typeof v === 'string') return quote(v);
    if (typeof v === 'number') return Object.is(v, -0) ? '-0' : String(v);
    if (typeof v === 'bigint') return `${v}n`;
    return String(v);
};
const constructorOf = (o) => {
    for (let p = o; p; p = Object.getPrototypeOf(p)) {
        const c = Object.getOwnPropertyDescriptor(p, 'constructor');
        if (c && typeof c.value === 'function' && c.value.name) return c.value.name;
    }
    return null;
};
const keyText = (k) => (typeof k === 'symbol' ? `[${String(k)}]` : /^[a-zA-Z_$][\w$]*$/.test(k) ? k : quote(k));

function inspect(value, options, ...old) {
    if (typeof options === 'boolean') options = { showHidden: options, depth: old[0], colors: old[1] };
    const o = { depth: 2, showHidden: false, maxArrayLength: 100, maxStringLength: 10000, breakLength: 80, compact: 3, sorted: false, getters: false, colors: false, customInspect: true, ...options };
    o.stylize = (text) => text;
    const seen = [];
    // Stops a value of any shape from giving more text than a log can take.
    let left = 100000;

    const show = (v, depth) => {
        if (v === null || (typeof v !== 'object' && typeof v !== 'function')) {
            if (typeof v === 'string' && v.length > o.maxStringLength) return `${quote(v.slice(0, o.maxStringLength))}... ${v.length - o.maxStringLength} more characters`;
            return primitive(v);
        }
        if (o.customInspect && typeof v[custom] === 'function' && v[custom] !== inspect) {
            const r = v[custom](o.depth === null ? null : o.depth - depth, { ...o }, inspect);
            if (r !== v) return typeof r === 'string' ? r : show(r, depth);
        }
        if (seen.includes(v)) return '[Circular *1]';
        if (--left < 0) return '...';
        seen.push(v);
        try {
            return object(v, depth);
        } finally {
            seen.pop();
        }
    };
    const list = (items, max, line) => {
        const out = [];
        let n = 0;
        for (const item of items) {
            if (n++ >= max) continue;
            out.push(line(item));
        }
        if (n > max) out.push(`... ${n - max} more item${n - max > 1 ? 's' : ''}`);
        return out;
    };
    const object = (v, depth) => {
        const name = constructorOf(v);
        const max = o.maxArrayLength === null ? Infinity : o.maxArrayLength;
        const deep = o.depth !== null && depth > o.depth;
        let head = name === null ? '[Object: null prototype] ' : name === 'Object' ? '' : `${name} `;
        let [open, close, parts] = ['{', '}', []];
        let keys = Object.keys(v);
        const next = (x) => show(x, depth + 1);
        if (Array.isArray(v) || types.isTypedArray(v)) {
            keys = keys.filter((k) => !/^(?:0|[1-9]\d*)$/.test(k));
            head = Array.isArray(v) && name === 'Array' ? '' : `${name}(${v.length}) `;
            [open, close] = ['[', ']'];
            if (deep) return `[${name || 'Array'}]`;
            for (let i = 0; i < v.length && parts.length < max; i++) {
                if (i in v) {
                    parts.push(next(v[i]));
                    continue;
                }
                const from = i;
                while (i + 1 < v.length && !(i + 1 in v)) i++;
                parts.push(`<${i - from + 1} empty item${i > from ? 's' : ''}>`);
            }
            if (v.length > max) parts.push(`... ${v.length - max} more item${v.length - max > 1 ? 's' : ''}`);
        } else if (typeof v === 'function') {
            const kind = /^class\b/.test(Function.prototype.toString.call(v)) ? 'class' : tag(v);
            head = kind === 'class' ? `[class ${v.name || '(anonymous)'}]` : `[${kind}${v.name ? `: ${v.name}` : ' (anonymous)'}]`;
            if (keys.length === 0 || deep) return head;
            head += ' ';
        } else if (v instanceof Error) {
            const stack = typeof v.stack === 'string' ? v.stack.trimEnd() : '';
            const title = Error.prototype.toString.call(v);
            head = stack === '' ? `[${title}]` : stack.startsWith(title) ? stack : `${title}\n${stack}`;
            keys = keys.filter((k) => k !== 'stack' && k !== 'message');
            if (Object.hasOwn(v, 'cause') && !keys.includes('cause')) keys.push('cause');
            if (keys.length === 0 || deep) return head;
            head += ' ';
        } else if (v instanceof Date || v instanceof RegExp) {
            head = v instanceof RegExp ? String(v) : Number.isNaN(v.getTime()) ? 'Invalid Date' : v.toISOString();
            if (keys.length === 0 || deep) return head;
            head += ' ';
        } else if (types.isBoxedPrimitive(v)) {
            const inner = v.valueOf();
            head = `[${name}: ${primitive(inner)}]`;
            keys = keys.filter((k) => !(v instanceof String && /^\d+$/.test(k)));
            if (keys.length === 0 || deep) return head;
            head += ' ';
        } else if (deep) {
            return keys.length === 0 && !(v instanceof Map && v.size) && !(v instanceof Set && v.size) ? `${head}{}` : `[${name === null ? 'Object: null prototype' : name}]`;
        } else if (v instanceof Map) {
            head = `${name}(${v.size}) `;
            parts = list(v, max, ([k, x]) => `${next(k)} => ${next(x)}`);
        } else if (v instanceof Set) {
            head = `${name}(${v.size}) `;
            parts = list(v, max, next);
        } else if (v instanceof Promise) {
            parts = ['<state not shown>'];
        } else if (v instanceof ArrayBuffer) {
            parts = [`byteLength: ${v.byteLength}`];
        } else if (v instanceof WeakMap || v instanceof WeakSet) {
            parts = ['<items unknown>'];
        }
        if (o.showHidden) keys = Object.getOwnPropertyNames(v).filter((k) => keys.includes(k) || !(Array.isArray(v) && /^\d+$/.test(k)));
        keys = [...keys, ...Object.getOwnPropertySymbols(v).filter((s) => o.showHidden || Object.prototype.propertyIsEnumerable.call(v, s))];
        if (o.sorted) keys.sort(typeof o.sorted === 'function' ? o.sorted : undefined);
        for (const k of keys) {
            const d = Object.getOwnPropertyDescriptor(v, k);
            if (!d) continue;
            const text = 'value' in d ? next(d.value) : d.get && d.set ? '[Getter/Setter]' : d.get ? '[Getter]' : '[Setter]';
            parts.push(`${d.enumerable ? keyText(k) : `[${String(k)}]`}: ${text}`);
        }
        if (parts.length === 0) return `${head}${open}${close}`;
        const width = parts.reduce((n, p) => n + p.length + 2, head.length + 2);
        const flat = o.breakLength === Infinity || (width + depth * 2 <= Math.min(o.breakLength, 76) && !parts.some((p) => p.includes('\n')));
        if (o.compact !== false && flat) return `${head}${open} ${parts.join(', ')} ${close}`;
        return `${head}${open}\n${parts.map((p) => `  ${p.replaceAll('\n', '\n  ')}`).join(',\n')}\n${close}`;
    };
    return show(value, 0);
}
inspect.custom = custom;
inspect.defaultOptions = {};
inspect.colors = Object.create(null);
inspect.styles = Object.create(null);

const formatWithOptions = (options, ...args) => {
    let out = '', at = 0;
    const text = typeof args[0] === 'string';
    if (text) {
        at = 1;
        out = args.length === 1 ? args[0] : args[0].replace(/%[sdifjoOc%]/g, (m) => {
            if (m === '%%') return '%';
            if (at >= args.length) return m;
            const v = args[at++];
            switch (m) {
                case '%s': return typeof v === 'string' ? v : typeof v === 'bigint' || Object.is(v, -0) ? primitive(v)
                    : v !== null && typeof v === 'object' && !(v instanceof Error) && v.toString === Object.prototype.toString ? inspect(v, { ...options, depth: 0 })
                        : v !== null && typeof v === 'object' && Array.isArray(v) ? inspect(v, { ...options, depth: 0 }) : typeof v === 'object' && v !== null && typeof v.toString !== 'function' ? inspect(v, { ...options, depth: 0 }) : String(v);
                case '%d': return typeof v === 'bigint' ? `${v}n` : typeof v === 'symbol' || (v !== null && typeof v === 'object') ? 'NaN' : primitive(Number(v));
                case '%i': return typeof v === 'bigint' ? `${v}n` : typeof v === 'symbol' || (v !== null && typeof v === 'object') ? 'NaN' : primitive(parseInt(v, 10));
                case '%f': return typeof v === 'symbol' ? 'NaN' : primitive(parseFloat(v));
                case '%j':
                    try { return JSON.stringify(v); } catch (_) { return '[Circular]'; }
                case '%o': return inspect(v, { ...options, showHidden: true, depth: 4 });
                case '%O': return inspect(v, options);
                default: return '';
            }
        });
    }
    const rest = args.slice(at).map((v) => (typeof v === 'string' ? v : inspect(v, options)));
    return (text ? [out, ...rest] : rest).join(' ');
};
const format = (...args) => formatWithOptions({}, ...args);

// Whether two values are the same all the way down. `strict`: with `===` (`Object.is`) and the same prototypes.
const equal = (a, b, strict, seen = []) => {
    if (strict ? Object.is(a, b) : a == b || (a !== a && b !== b)) return true; // eslint-disable-line eqeqeq
    if (a === null || b === null || typeof a !== 'object' || typeof b !== 'object') return false;
    if (strict && Object.getPrototypeOf(a) !== Object.getPrototypeOf(b)) return false;
    if (tag(a) !== tag(b) || Array.isArray(a) !== Array.isArray(b)) return false;
    if (seen.some(([x, y]) => x === a && y === b)) return true;
    seen = [...seen, [a, b]];
    const same = (x, y) => equal(x, y, strict, seen);
    if (a instanceof Date && !Object.is(a.getTime(), b.getTime())) return false;
    if (a instanceof RegExp && (String(a) !== String(b) || a.lastIndex !== b.lastIndex)) return false;
    if (a instanceof Error && (a.message !== b.message || a.name !== b.name)) return false;
    if (types.isBoxedPrimitive(a) && !Object.is(a.valueOf(), b.valueOf())) return false;
    if (ArrayBuffer.isView(a) || a instanceof ArrayBuffer) {
        const bytes = (v) => (ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : new Uint8Array(v));
        const [x, y] = [bytes(a), bytes(b)];
        if (Buffer.compare(x, y) !== 0) return false;
        if (a instanceof ArrayBuffer || types.isTypedArray(a)) return true;
    }
    if (Array.isArray(a) && a.length !== b.length) return false;
    if (a instanceof Set || a instanceof Map) {
        if (a.size !== b.size) return false;
        const left = [...b];
        for (const item of a) {
            const at = left.findIndex((x) => same(item, x));
            if (at < 0) return false;
            left.splice(at, 1);
        }
    }
    const keys = (o) => [...Object.keys(o), ...(strict ? Object.getOwnPropertySymbols(o).filter((s) => Object.prototype.propertyIsEnumerable.call(o, s)) : [])];
    const [ka, kb] = [keys(a), keys(b)];
    return ka.length === kb.length && ka.every((k) => Object.prototype.propertyIsEnumerable.call(b, k) && same(a[k], b[k]));
};

const needFn = (fn, name) => {
    if (typeof fn !== 'function') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', `The "${name}" argument must be of type function. Received ${fn === null ? 'null' : typeof fn}`);
};
const promisify = (fn) => {
    needFn(fn, 'original');
    // Gives the global setTimeout its promise form.
    require('timers');
    if (fn[promisified]) {
        needFn(fn[promisified], 'util.promisify.custom');
        return fn[promisified];
    }
    const out = function (...args) {
        return new Promise((resolve, reject) => {
            Reflect.apply(fn, this, [...args, (error, ...values) => (error ? reject(error) : resolve(values[0]))]);
        });
    };
    Object.setPrototypeOf(out, Object.getPrototypeOf(fn));
    Object.defineProperty(out, promisified, { value: out, configurable: true });
    return Object.defineProperties(out, Object.getOwnPropertyDescriptors(fn));
};
promisify.custom = promisified;
const callbackify = (fn) => {
    needFn(fn, 'original');
    return function (...args) {
        const cb = args.pop();
        needFn(cb, 'last argument');
        Reflect.apply(fn, this, args).then((v) => queueMicrotask(() => cb(null, v)), (e) => queueMicrotask(() => cb(e || H.error(Error, 'ERR_FALSY_VALUE_REJECTION', 'Promise was rejected with falsy value'))));
    };
};
const warned = new Set();
const deprecate = (fn, message, code) => function (...args) {
    if (!warned.has(code || message)) {
        warned.add(code || message);
        N.log(`warning: ${code ? `[${code}] ` : ''}${message}`, false);
    }
    return new.target ? Reflect.construct(fn, args, new.target === this ? fn : new.target) : Reflect.apply(fn, this, args);
};
const debuglog = () => Object.assign(() => {}, { enabled: false });
const inherits = (sub, base) => {
    Object.defineProperty(sub, 'super_', { value: base, writable: true, configurable: true });
    Object.setPrototypeOf(sub.prototype, base.prototype);
};

class TextEncoder {
    get encoding() { return 'utf-8'; }
    encode(text = '') { return N.node.encode(String(text).toWellFormed(), 'utf8'); }
    encodeInto(text, into) {
        const b = this.encode(text);
        let n = Math.min(b.length, into.length);
        while (n > 0 && n < b.length && (b[n] & 0xc0) === 0x80) n--;
        into.set(b.subarray(0, n));
        return { read: N.node.decode(b.subarray(0, n), 'utf8').length, written: n };
    }
}
class TextDecoder {
    #decoder;
    #fresh = true;
    constructor(label = 'utf-8', { fatal = false, ignoreBOM = false } = {}) {
        const name = String(label).trim().toLowerCase();
        const e = name === 'windows-1252' || name === 'iso-8859-1' ? 'latin1' : name === 'utf-16' ? 'utf16le' : normalizeEncoding(name);
        if (!['utf8', 'utf16le', 'latin1', 'ascii'].includes(e)) throw H.error(RangeError, 'ERR_ENCODING_NOT_SUPPORTED', `The "${label}" encoding is not supported`);
        this.encoding = { utf8: 'utf-8', utf16le: 'utf-16le', latin1: 'windows-1252', ascii: 'windows-1252' }[e];
        this.fatal = !!fatal;
        this.ignoreBOM = !!ignoreBOM;
        this.kind = e;
    }
    decode(data = new Uint8Array(0), { stream = false } = {}) {
        if (!this.#decoder) this.#decoder = new (require('string_decoder').StringDecoder)(this.kind);
        const b = data instanceof ArrayBuffer ? new Uint8Array(data) : data;
        let text = stream ? this.#decoder.write(b) : this.#decoder.end(b);
        if (this.fatal && text.includes('\ufffd') && Buffer.from(text).compare(Buffer.from(b.buffer, b.byteOffset, b.byteLength)) !== 0) {
            throw H.error(TypeError, 'ERR_ENCODING_INVALID_ENCODED_DATA', `The encoded data was not valid for encoding ${this.encoding}`);
        }
        if (this.#fresh && !this.ignoreBOM && text.startsWith('\ufeff')) text = text.slice(1);
        this.#fresh = !stream && true;
        return text;
    }
}

module.exports = {
    inspect, format, formatWithOptions, promisify, callbackify, deprecate, debuglog, debug: debuglog, inherits, types, TextEncoder, TextDecoder,
    isDeepStrictEqual: (a, b) => equal(a, b, true),
    // eslint-disable-next-line no-control-regex
    stripVTControlCharacters: (s) => String(s).replace(/[\u001b\u009b][[\]()#;?]*(?:\d{1,4}(?:;\d{0,4})*)?[\dA-PR-TZcf-nq-uy=><~]/g, ''),
    toUSVString: (s) => String(s).toWellFormed(),
    isArray: Array.isArray,
    isBoolean: (v) => typeof v === 'boolean',
    isNull: (v) => v === null,
    isNullOrUndefined: (v) => v === null || v === undefined,
    isNumber: (v) => typeof v === 'number',
    isString: (v) => typeof v === 'string',
    isSymbol: (v) => typeof v === 'symbol',
    isUndefined: (v) => v === undefined,
    isRegExp: types.isRegExp,
    isObject: (v) => v !== null && typeof v === 'object',
    isDate: types.isDate,
    isError: (v) => v instanceof Error,
    isFunction: (v) => typeof v === 'function',
    isPrimitive: (v) => v === null || (typeof v !== 'object' && typeof v !== 'function'),
    isBuffer: Buffer.isBuffer,
};
Object.defineProperty(module.exports, 'equal', { value: equal });
