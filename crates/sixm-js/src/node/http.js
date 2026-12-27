// SixM's `http` and `https`, from nodejs.org/api/http.html: requests a script makes. They go the way PerformHttpRequest
// does, so the owner's list of allowed hosts, the guard for private addresses and the limits hold (docs/sixm/http.md).
const EventEmitter = require('events');
const { Buffer } = require('buffer');
const { Readable, Writable } = require('stream');
const { inherits } = require('util');
const { URL, urlToHttpOptions } = require('url');

const STATUS_CODES = {
    100: 'Continue', 101: 'Switching Protocols', 103: 'Early Hints', 200: 'OK', 201: 'Created', 202: 'Accepted', 203: 'Non-Authoritative Information',
    204: 'No Content', 205: 'Reset Content', 206: 'Partial Content', 300: 'Multiple Choices', 301: 'Moved Permanently', 302: 'Found', 303: 'See Other',
    304: 'Not Modified', 307: 'Temporary Redirect', 308: 'Permanent Redirect', 400: 'Bad Request', 401: 'Unauthorized', 402: 'Payment Required',
    403: 'Forbidden', 404: 'Not Found', 405: 'Method Not Allowed', 406: 'Not Acceptable', 408: 'Request Timeout', 409: 'Conflict', 410: 'Gone',
    411: 'Length Required', 412: 'Precondition Failed', 413: 'Payload Too Large', 414: 'URI Too Long', 415: 'Unsupported Media Type',
    416: 'Range Not Satisfiable', 417: 'Expectation Failed', 418: 'I\'m a Teapot', 422: 'Unprocessable Entity', 425: 'Too Early', 426: 'Upgrade Required',
    428: 'Precondition Required', 429: 'Too Many Requests', 431: 'Request Header Fields Too Large', 451: 'Unavailable For Legal Reasons',
    500: 'Internal Server Error', 501: 'Not Implemented', 502: 'Bad Gateway', 503: 'Service Unavailable', 504: 'Gateway Timeout',
    505: 'HTTP Version Not Supported', 507: 'Insufficient Storage', 511: 'Network Authentication Required',
};
const METHODS = ['DELETE', 'GET', 'HEAD', 'OPTIONS', 'PATCH', 'POST', 'PUT'];

// Headers come joined; only Set-Cookie can't be read that way. A comma starts a new cookie if a name and `=` follow it.
const splitCookies = (text) => text.split(/,\s*(?=[^;,=\s]+=)/);
function IncomingMessage(status, headers, body) {
    Readable.call(this, { read() {} });
    this.statusCode = status;
    this.statusMessage = STATUS_CODES[status] || '';
    this.httpVersion = '1.1';
    this.headers = {};
    this.rawHeaders = [];
    for (const [k, v] of Object.entries(headers || {})) {
        this.headers[k] = k === 'set-cookie' ? splitCookies(v) : v;
        for (const x of [].concat(this.headers[k])) this.rawHeaders.push(k, x);
    }
    this.trailers = {};
    this.complete = true;
    this.aborted = false;
    this.socket = this.connection = new EventEmitter();
    if (body.length > 0) this.push(body);
    this.push(null);
}
inherits(IncomingMessage, Readable);
IncomingMessage.prototype.setTimeout = function () { return this; };

function ClientRequest(secure, options, cb) {
    Writable.call(this, { emitClose: false, autoDestroy: false });
    const { protocol = secure ? 'https:' : 'http:' } = options;
    if (protocol !== (secure ? 'https:' : 'http:')) throw H.error(TypeError, 'ERR_INVALID_PROTOCOL', `Protocol "${protocol}" not supported. Expected "${secure ? 'https:' : 'http:'}"`);
    let host = options.hostname || String(options.host || 'localhost').replace(/:\d+$/, '');
    if (host.includes(':') && !host.startsWith('[')) host = `[${host}]`;
    const port = options.port || options.defaultPort || (/:(\d+)$/.exec(options.host || '') || [])[1];
    this.method = String(options.method || 'GET').toUpperCase();
    this.path = options.path || '/';
    if (/[^\x21-\xff]/.test(this.path)) throw H.error(TypeError, 'ERR_UNESCAPED_CHARACTERS', 'Request path contains unescaped characters');
    this.protocol = protocol;
    this.host = host;
    this.address = `${protocol}//${host}${port ? `:${port}` : ''}${this.path.startsWith('/') ? '' : '/'}${this.path}`;
    this.names = new Map();
    this.parts = [];
    this.wait = options.timeout;
    this.aborted = false;
    this.headersSent = false;
    this.reusedSocket = false;
    this.res = null;
    const headers = options.headers || {};
    for (const [k, v] of Array.isArray(headers) ? headers : Object.entries(headers)) if (v !== undefined) this.setHeader(k, v);
    if (options.auth && !this.hasHeader('authorization')) this.setHeader('Authorization', `Basic ${Buffer.from(options.auth).toString('base64')}`);
    if (cb) this.once('response', cb);
    // Some packages wait for a socket before they write.
    this.socket = this.connection = Object.assign(new EventEmitter(), { setTimeout() { return this; }, setKeepAlive() {}, setNoDelay() {}, ref() {}, unref() {}, destroy: () => this.destroy(), encrypted: secure, connecting: false });
    queueMicrotask(() => { if (!this.destroyed) this.emit('socket', this.socket); });
}
inherits(ClientRequest, Writable);
Object.assign(ClientRequest.prototype, {
    setHeader(name, value) {
        if (this.headersSent) throw H.error(Error, 'ERR_HTTP_HEADERS_SENT', 'Cannot set headers after they are sent to the client');
        this.names.set(String(name).toLowerCase(), [String(name), value]);
        return this;
    },
    getHeader(name) { return (this.names.get(String(name).toLowerCase()) || [])[1]; },
    getHeaders() { return Object.fromEntries([...this.names].map(([k, [, v]]) => [k, v])); },
    getHeaderNames() { return [...this.names.keys()]; },
    hasHeader(name) { return this.names.has(String(name).toLowerCase()); },
    removeHeader(name) { this.names.delete(String(name).toLowerCase()); },
    flushHeaders() {},
    setNoDelay() {},
    setSocketKeepAlive() {},
    setTimeout(ms, cb) {
        this.wait = ms;
        if (cb) this.once('timeout', cb);
        return this;
    },
    abort() {
        if (this.aborted) return;
        this.aborted = true;
        queueMicrotask(() => this.emit('abort'));
        this.destroy();
    },
    _write(chunk, encoding, done) {
        this.parts.push(chunk);
        done();
    },
    _final(done) {
        done();
        if (this.destroyed) return;
        this.headersSent = true;
        const headers = {};
        for (const [k, [name, v]] of this.names) {
            // The connection is the server's business, and answers come as they are: SixM can't unpack them.
            if (['connection', 'content-length', 'transfer-encoding', 'accept-encoding', 'keep-alive', 'expect', 'upgrade'].includes(k)) continue;
            headers[name] = Array.isArray(v) ? v.join(k === 'cookie' ? '; ' : ', ') : String(v);
        }
        if (this.wait > 0) this.timer = globalThis.setTimeout(() => { if (!this.res && !this.destroyed) this.emit('timeout'); }, this.wait);
        const data = Buffer.concat(this.parts);
        this.parts = [];
        H.http({ url: this.address, method: this.method, headers, data: data.length > 0 ? data.toString('latin1') : null, followLocation: false, raw: true }, (status, body, rheaders, error) => {
            globalThis.clearTimeout(this.timer);
            if (this.destroyed) return;
            if (status === 0) {
                this.destroy(H.error(Error, /timed out|timeout/i.test(error) ? 'ETIMEDOUT' : /resolve|dns|lookup/i.test(error) ? 'ENOTFOUND' : /sixm_http|address|allowed/i.test(error) ? 'EACCES' : 'ECONNREFUSED', `request to ${this.protocol}//${this.host} failed: ${error}`));
                return;
            }
            const res = new IncomingMessage(status, rheaders, Buffer.from(body || '', 'latin1'));
            res.req = this;
            this.res = res;
            // Nobody listens: the answer is dropped, as in Node.js.
            if (!this.emit('response', res)) res.resume();
            res.once('close', () => this.emit('close'));
        });
    },
    _destroy(error, done) {
        globalThis.clearTimeout(this.timer);
        if (this.res) this.res.destroy();
        else if (!error) error = H.error(Error, 'ECONNRESET', 'socket hang up');
        done(error);
        if (!this.res) queueMicrotask(() => queueMicrotask(() => this.emit('close')));
    },
});

class Agent extends EventEmitter {
    constructor(options) {
        super();
        Object.assign(this, { options: { ...options }, maxSockets: Infinity, maxFreeSockets: 256, sockets: {}, freeSockets: {}, requests: {} });
    }
    destroy() {}
}
const noServer = () => { throw H.error(Error, 'ERR_SIXM_UNSUPPORTED', 'a script can\'t open a port of its own in SixM; SetHttpHandler answers requests on the server\'s (docs/sixm/http.md)'); };
const make = (secure) => {
    const request = (address, options, cb) => {
        if (typeof address === 'string') address = urlToHttpOptions(new URL(address));
        else if (address instanceof URL) address = urlToHttpOptions(address);
        else [address, options, cb] = [{}, address, options];
        if (typeof options === 'function') [cb, options] = [options, {}];
        return new ClientRequest(secure, { ...address, ...options }, cb);
    };
    const get = (...args) => {
        const r = request(...args);
        r.end();
        return r;
    };
    return { request, get, Agent, globalAgent: new Agent(), createServer: noServer, Server: noServer };
};
module.exports = { ...make(false), STATUS_CODES, METHODS, ClientRequest, IncomingMessage, maxHeaderSize: 16384 };
// For the module `https` (loader.js).
Object.defineProperty(module.exports, 'https', { value: make(true) });
