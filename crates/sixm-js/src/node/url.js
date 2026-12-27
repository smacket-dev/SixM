// SixM's `url`, from nodejs.org/api/url.html. Addresses are read by the WHATWG rules in Rust (the `url` crate).
const F = N.node;
const names = ['href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash'];
const custom = Symbol.for('nodejs.util.inspect.custom');

// application/x-www-form-urlencoded, which is not quite what encodeURIComponent makes.
const encode = (s) => encodeURIComponent(String(s).toWellFormed()).replace(/%20|[!'()~]/g, (c) => (c === '%20' ? '+' : `%${c.charCodeAt(0).toString(16).toUpperCase()}`));
const decode = (s) => require('querystring').unescape(s.replaceAll('+', ' '));

class URLSearchParams {
    #list = [];
    #changed = null;
    constructor(init = '') {
        if (init !== null && typeof init === 'object') {
            if (typeof init[Symbol.iterator] === 'function') {
                for (const pair of init) {
                    const p = [...pair];
                    if (p.length !== 2) throw H.error(TypeError, 'ERR_INVALID_TUPLE', 'Each query pair must be an iterable [name, value] tuple');
                    this.#list.push([String(p[0]), String(p[1])]);
                }
            } else for (const k of Object.keys(init)) this.#list.push([k, String(init[k])]);
        } else this.#read(String(init).replace(/^\?/, ''));
    }
    #read(text) {
        this.#list = text.split('&').filter(Boolean).map((p) => {
            const at = p.indexOf('=');
            return at < 0 ? [decode(p), ''] : [decode(p.slice(0, at)), decode(p.slice(at + 1))];
        });
    }
    #done() { if (this.#changed) this.#changed(this.toString()); }
    // For URL: hears of changes here, and brings those made there.
    static bind(params, changed) { params.#changed = changed; }
    static update(params, text) { params.#read(text); }
    get size() { return this.#list.length; }
    append(k, v) {
        this.#list.push([String(k), String(v)]);
        this.#done();
    }
    delete(k, v) {
        this.#list = this.#list.filter((p) => p[0] !== String(k) || (v !== undefined && p[1] !== String(v)));
        this.#done();
    }
    get(k) {
        const p = this.#list.find((x) => x[0] === String(k));
        return p ? p[1] : null;
    }
    getAll(k) { return this.#list.filter((p) => p[0] === String(k)).map((p) => p[1]); }
    has(k, v) { return this.#list.some((p) => p[0] === String(k) && (v === undefined || p[1] === String(v))); }
    set(k, v) {
        const first = this.#list.find((p) => p[0] === String(k));
        if (first) {
            first[1] = String(v);
            this.#list = this.#list.filter((p) => p === first || p[0] !== String(k));
        } else this.#list.push([String(k), String(v)]);
        this.#done();
    }
    sort() {
        this.#list.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
        this.#done();
    }
    forEach(fn, self) { for (const [k, v] of this.#list) fn.call(self, v, k, this); }
    *entries() { for (const p of this.#list) yield [...p]; }
    *keys() { for (const p of this.#list) yield p[0]; }
    *values() { for (const p of this.#list) yield p[1]; }
    [Symbol.iterator]() { return this.entries(); }
    toString() { return this.#list.map(([k, v]) => `${encode(k)}=${encode(v)}`).join('&'); }
    get [Symbol.toStringTag]() { return 'URLSearchParams'; }
    [custom](depth, options, inspect) { return `URLSearchParams { ${this.#list.map(([k, v]) => `${inspect(k)} => ${inspect(v)}`).join(', ')} }`; }
}
const { bind, update } = URLSearchParams;
delete URLSearchParams.bind;
delete URLSearchParams.update;

const parts = (text, base) => {
    const p = F.url(String(text).toWellFormed(), base === undefined ? null : String(base).toWellFormed());
    if (p) return p;
    const e = H.error(TypeError, 'ERR_INVALID_URL', 'Invalid URL');
    e.input = String(text);
    if (base !== undefined) e.base = String(base);
    throw e;
};
class URL {
    #parts;
    #params = null;
    constructor(text, base) {
        if (arguments.length === 0) throw H.error(TypeError, 'ERR_MISSING_ARGS', 'The "url" argument must be specified');
        this.#parts = parts(text, base);
    }
    static canParse(text, base) { return !!F.url(String(text).toWellFormed(), base === undefined ? null : String(base).toWellFormed()); }
    static part(url, i) { return url.#parts[i]; }
    static change(url, name, value) {
        url.#parts = name === 'href' ? parts(value) : F.url_set(url.#parts[0], name, String(value).toWellFormed());
        if (url.#params && (name === 'href' || name === 'search')) update(url.#params, url.search.slice(1));
    }
    get searchParams() {
        if (!this.#params) {
            this.#params = new URLSearchParams(this.search);
            bind(this.#params, (text) => { this.#parts = F.url_set(this.#parts[0], 'search', text); });
        }
        return this.#params;
    }
    toString() { return this.href; }
    toJSON() { return this.href; }
    get [Symbol.toStringTag]() { return 'URL'; }
    [custom](depth, options, inspect) {
        const o = {};
        for (const n of names) o[n] = this[n];
        return `URL ${inspect(o, options)}`;
    }
}
const { part, change } = URL;
delete URL.part;
delete URL.change;
names.forEach((name, i) => {
    Object.defineProperty(URL.prototype, name, {
        enumerable: true,
        configurable: true,
        get() { return part(this, i); },
        set: name === 'origin' ? undefined : function (value) { change(this, name, value); },
    });
});

// The older functions: `parse`, `format` and `resolve`.
function Url() {
    for (const k of ['protocol', 'slashes', 'auth', 'host', 'port', 'hostname', 'hash', 'search', 'query', 'pathname', 'path', 'href']) this[k] = null;
}
const slashed = new Set(['http:', 'https:', 'ftp:', 'file:', 'ws:', 'wss:']);
const parse = (text, query, slashes) => {
    if (text instanceof Url) return text;
    if (typeof text !== 'string') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "url" argument must be of type string');
    const u = new Url();
    let rest = text.trim();
    const cut = (at, name) => {
        const i = rest.indexOf(at);
        if (i < 0) return;
        u[name] = rest.slice(i);
        rest = rest.slice(0, i);
    };
    cut('#', 'hash');
    cut('?', 'search');
    u.query = u.search === null ? null : u.search.slice(1);
    if (query) u.query = require('querystring').parse(u.query || '');
    if (query && u.search === null) u.search = '';
    const scheme = /^([a-z][a-z0-9.+-]*:)/i.exec(rest);
    if (scheme) {
        u.protocol = scheme[1].toLowerCase();
        rest = rest.slice(scheme[1].length);
    }
    if (rest.startsWith('//') && (scheme || slashes) && u.protocol !== 'javascript:') {
        u.slashes = true;
        rest = rest.slice(2);
        const end = /[/\\]/.exec(rest);
        let host = end ? rest.slice(0, end.index) : rest;
        rest = end ? rest.slice(end.index) : '';
        const at = host.lastIndexOf('@');
        if (at >= 0) {
            u.auth = require('querystring').unescape(host.slice(0, at));
            host = host.slice(at + 1);
        }
        const port = /:(\d*)$/.exec(host);
        if (port) {
            if (port[1] !== '') u.port = port[1];
            host = host.slice(0, port.index);
        }
        u.hostname = host.replace(/^\[(.*)\]$/, '$1').toLowerCase();
        // eslint-disable-next-line no-control-regex
        if (/[^\0-\x7f]/.test(u.hostname)) u.hostname = F.domain(u.hostname, true);
        u.host = (/^\[/.test(host) ? `[${u.hostname}]` : u.hostname) + (u.port ? `:${u.port}` : '');
        if (rest === '' && slashed.has(u.protocol)) rest = '/';
    }
    if (rest !== '') u.pathname = rest.replace(/[\s"<>\\^`{|}']/g, (c) => (c === '\\' && slashed.has(u.protocol) ? '/' : encodeURIComponent(c)));
    if (u.pathname !== null || u.search) u.path = (u.pathname || '') + (u.search || '');
    u.href = format(u);
    return u;
};
const format = (u, options) => {
    if (typeof u === 'string') u = parse(u);
    if (u instanceof URL) {
        const o = { auth: true, fragment: true, search: true, unicode: false, ...options };
        const host = o.unicode ? F.domain(u.hostname, false) + (u.port ? `:${u.port}` : '') : u.host;
        const auth = o.auth && (u.username || u.password) ? `${u.username}${u.password ? `:${u.password}` : ''}@` : '';
        return `${u.protocol}${u.host || u.protocol === 'file:' ? '//' : ''}${auth}${host}${u.pathname}${o.search ? u.search : ''}${o.fragment ? u.hash : ''}`;
    }
    const auth = u.auth ? `${encodeURIComponent(u.auth).replace('%3A', ':')}@` : '';
    let protocol = u.protocol || '';
    if (protocol && !protocol.endsWith(':')) protocol += ':';
    let host = u.host ? auth + u.host : u.hostname ? auth + (u.hostname.includes(':') && !u.hostname.startsWith('[') ? `[${u.hostname}]` : u.hostname) + (u.port ? `:${u.port}` : '') : '';
    let pathname = (u.pathname || '').replace(/[#?]/g, encodeURIComponent);
    const query = u.query !== null && typeof u.query === 'object' ? require('querystring').stringify(u.query) : '';
    let search = u.search || (query && `?${query}`) || '';
    if (search && !search.startsWith('?')) search = `?${search}`;
    let hash = u.hash || '';
    if (hash && !hash.startsWith('#')) hash = `#${hash}`;
    if (u.slashes || ((!protocol || slashed.has(protocol)) && host !== '')) {
        host = `//${host}`;
        if (pathname && !pathname.startsWith('/')) pathname = `/${pathname}`;
    }
    return protocol + host + pathname + search.replaceAll('#', '%23') + hash;
};
Url.prototype.format = function () { return format(this); };
const resolve = (from, to) => {
    // A made-up address stands in where `from` has no host, and goes again after.
    const base = F.url(from, null) ? null : 'sixm://none';
    const p = F.url(to, base ? new URL(from, `${base}/`).href : from);
    if (!p) return to;
    const absolute = p[0];
    if (!base || !absolute.startsWith(base)) return absolute;
    const path = absolute.slice(base.length);
    return from.startsWith('/') || to.startsWith('/') ? path : path.replace(/^\//, '');
};

const fileURLToPath = (u) => {
    u = typeof u === 'string' ? new URL(u) : u;
    if (u.protocol !== 'file:') throw H.error(TypeError, 'ERR_INVALID_URL_SCHEME', 'The URL must be of scheme file');
    if (/%2f|%5c/i.test(u.pathname)) throw H.error(TypeError, 'ERR_INVALID_FILE_URL_PATH', 'File URL path must not include encoded / or \\ characters');
    const path = decodeURIComponent(u.pathname);
    return F.windows ? path.replace(/^\/(?=[a-zA-Z]:)/, '').replaceAll('/', '\\') : path;
};
const pathToFileURL = (path) => {
    const full = require('path').resolve(path) + (/[\\/]$/.test(path) ? '/' : '');
    const text = (F.windows ? `/${full.replaceAll('\\', '/')}` : full).replace(/[%\\\n\r\t?#]/g, encodeURIComponent);
    return new URL(`file://${text}`);
};
const urlToHttpOptions = (u) => ({
    protocol: u.protocol,
    hostname: u.hostname.replace(/^\[(.*)\]$/, '$1'),
    hash: u.hash,
    search: u.search,
    pathname: u.pathname,
    path: `${u.pathname}${u.search}`,
    href: u.href,
    ...(u.port !== '' && { port: Number(u.port) }),
    ...((u.username || u.password) && { auth: `${decodeURIComponent(u.username)}:${decodeURIComponent(u.password)}` }),
});

module.exports = {
    URL, URLSearchParams, Url, parse, format, resolve, fileURLToPath, pathToFileURL, urlToHttpOptions,
    domainToASCII: (d) => F.domain(String(d), true),
    domainToUnicode: (d) => F.domain(String(d), false),
};
