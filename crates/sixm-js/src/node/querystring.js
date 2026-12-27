// SixM's `querystring`, from nodejs.org/api/querystring.html.
const { Buffer } = require('buffer');

// Percent signs that start nothing stay as they are, and bytes that aren't UTF-8 are replaced.
const unescapeBuffer = (s) => {
    const from = Buffer.from(String(s)), out = [];
    for (let i = 0; i < from.length; i++) {
        const hex = from[i] === 37 ? from.toString('latin1', i + 1, i + 3) : '';
        if (/^[0-9a-fA-F]{2}$/.test(hex)) {
            out.push(parseInt(hex, 16));
            i += 2;
        } else out.push(from[i]);
    }
    return Buffer.from(out);
};
const unescape = (s) => {
    try { return decodeURIComponent(s); } catch (_) { return unescapeBuffer(s).toString(); }
};
const escape = (s) => encodeURIComponent(typeof s === 'string' ? s.toWellFormed() : String(s)).replace(/%(?:21|27|28|29|2A)/g, decodeURIComponent);
const plain = (v) => (typeof v === 'string' ? v : (typeof v === 'number' && Number.isFinite(v)) || typeof v === 'bigint' || typeof v === 'boolean' ? String(v) : '');

const stringify = (o, sep, eq, options) => {
    if (o === null || typeof o !== 'object') return '';
    const enc = (options && options.encodeURIComponent) || module.exports.escape;
    const line = (k, v) => enc(plain(k)) + (eq || '=') + enc(plain(v));
    return Object.keys(o).flatMap((k) => (Array.isArray(o[k]) ? o[k].map((v) => line(k, v)) : [line(k, o[k])])).join(sep || '&');
};
const parse = (text, sep, eq, options) => {
    const out = Object.create(null);
    if (typeof text !== 'string' || text === '') return out;
    const max = options && typeof options.maxKeys === 'number' ? options.maxKeys : 1000;
    const given = (options && options.decodeURIComponent) || module.exports.unescape;
    const dec = (s) => {
        try { return given(s.replace(/\+/g, ' ')); } catch (_) { return unescape(s); }
    };
    let parts = text.split(sep || '&');
    if (max > 0) parts = parts.slice(0, max);
    for (const part of parts) {
        if (part === '') continue;
        const at = part.indexOf(eq || '=');
        const k = dec(at < 0 ? part : part.slice(0, at));
        const v = at < 0 ? '' : dec(part.slice(at + (eq || '=').length));
        if (!(k in out)) out[k] = v;
        else if (Array.isArray(out[k])) out[k].push(v);
        else out[k] = [out[k], v];
    }
    return out;
};
module.exports = { stringify, parse, escape, unescape, unescapeBuffer, encode: stringify, decode: parse };
