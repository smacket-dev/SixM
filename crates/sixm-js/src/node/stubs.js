// Node.js modules many packages load whether they use them or not, which SixM doesn't have: they load, and their
// functions say what is missing. Connections, for `net` and the like; compression, for `zlib`.
const EventEmitter = require('events');
const { inherits } = require('util');

const refuse = (module, why) => (name) => {
    // A function of the old kind, so packages can make classes from it.
    function missing() {
        throw H.error(Error, 'ERR_SIXM_UNSUPPORTED', `${module}.${name} isn't available: ${why} (docs/sixm/nodejs.md)`);
    }
    inherits(missing, EventEmitter);
    return missing;
};
const all = (module, why, names) => Object.fromEntries(names.map((n) => [n, refuse(module, why)(n)]));
const sockets = 'scripts have no raw network connections in SixM; use http, https or PerformHttpRequest';
const packed = 'SixM can\'t pack or unpack data';

const isIPv4 = (s) => /^(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?!$)|$)){4}$/.test(String(s)) && !/(?:^|\.)0\d/.test(String(s));
const isIPv6 = (s) => {
    const [address, zone] = String(s).split('%');
    if (zone === '' || !address.includes(':') || /[[\]]/.test(address)) return false;
    return !!N.node.url(`http://[${address}]/`, null);
};
const lookups = ['lookup', 'lookupService', 'resolve', 'resolve4', 'resolve6', 'resolveAny', 'resolveCname', 'resolveMx', 'resolveNs', 'resolveSrv', 'resolveTxt', 'reverse', 'Resolver', 'setServers', 'getServers'];

exports.net = {
    ...all('net', sockets, ['Socket', 'Stream', 'Server', 'connect', 'createConnection', 'createServer']),
    isIPv4, isIPv6, isIP: (s) => (isIPv4(s) ? 4 : isIPv6(s) ? 6 : 0),
};
exports.tls = {
    ...all('tls', sockets, ['TLSSocket', 'Server', 'connect', 'createServer', 'createSecureContext', 'checkServerIdentity']),
    rootCertificates: [], DEFAULT_MIN_VERSION: 'TLSv1.2', DEFAULT_MAX_VERSION: 'TLSv1.3',
};
exports.dns = { ...all('dns', sockets, lookups), promises: all('dns.promises', sockets, lookups) };
exports.dgram = all('dgram', sockets, ['Socket', 'createSocket']);
exports.http2 = { ...all('http2', sockets, ['connect', 'createServer', 'createSecureServer']), constants: {} };

const constants = {
    Z_NO_FLUSH: 0, Z_PARTIAL_FLUSH: 1, Z_SYNC_FLUSH: 2, Z_FULL_FLUSH: 3, Z_FINISH: 4, Z_BLOCK: 5, Z_OK: 0, Z_STREAM_END: 1, Z_NEED_DICT: 2,
    Z_ERRNO: -1, Z_STREAM_ERROR: -2, Z_DATA_ERROR: -3, Z_MEM_ERROR: -4, Z_BUF_ERROR: -5, Z_VERSION_ERROR: -6,
    Z_NO_COMPRESSION: 0, Z_BEST_SPEED: 1, Z_BEST_COMPRESSION: 9, Z_DEFAULT_COMPRESSION: -1, Z_DEFAULT_STRATEGY: 0,
    Z_DEFAULT_WINDOWBITS: 15, Z_DEFAULT_CHUNK: 16384, Z_DEFAULT_MEMLEVEL: 8, Z_DEFAULT_LEVEL: -1,
};
// No Brotli functions at all: packages look for them before they ask a server for it.
const kinds = ['Deflate', 'Inflate', 'Gzip', 'Gunzip', 'DeflateRaw', 'InflateRaw', 'Unzip'];
const calls = kinds.map((k) => k[0].toLowerCase() + k.slice(1));
exports.zlib = { ...all('zlib', packed, [...kinds, ...kinds.map((k) => `create${k}`), ...calls, ...calls.map((k) => `${k}Sync`)]), ...constants, constants };
