// SixM's `string_decoder`, from nodejs.org/api/string_decoder.html: text from bytes that come in pieces.
const { Buffer, normalizeEncoding } = require('buffer');

// How many bytes at the end belong to a character the next piece finishes.
const pending = {
    utf8(b) {
        for (let back = 1; back <= Math.min(3, b.length); back++) {
            const c = b[b.length - back];
            if ((c & 0xc0) === 0x80) continue;
            const needs = c >= 0xf0 && c < 0xf5 ? 4 : c >= 0xe0 && c < 0xf0 ? 3 : c >= 0xc2 && c < 0xe0 ? 2 : 1;
            return needs > back ? back : 0;
        }
        return 0;
    },
    utf16le(b) {
        const odd = b.length % 2;
        const high = b.length - odd >= 2 ? b[b.length - odd - 1] : 0;
        return odd + (high >= 0xd8 && high < 0xdc ? 2 : 0);
    },
    base64: (b) => b.length % 3,
    base64url: (b) => b.length % 3,
};

function StringDecoder(encoding) {
    this.encoding = normalizeEncoding(encoding);
    if (!this.encoding) throw H.error(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${encoding}`);
    this.kept = Buffer.alloc(0);
}
StringDecoder.prototype.write = function (data) {
    if (typeof data === 'string') return data;
    const all = this.kept.length > 0 ? Buffer.concat([this.kept, data]) : Buffer.from(data.buffer, data.byteOffset, data.byteLength);
    const keep = pending[this.encoding] ? pending[this.encoding](all) : 0;
    this.kept = Buffer.from(all.subarray(all.length - keep));
    return all.toString(this.encoding, 0, all.length - keep);
};
StringDecoder.prototype.end = function (data) {
    const text = (data === undefined ? '' : this.write(data)) + this.kept.toString(this.encoding);
    this.kept = Buffer.alloc(0);
    return text;
};
module.exports = { StringDecoder };
