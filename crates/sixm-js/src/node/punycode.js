// SixM's `punycode`, from nodejs.org/api/punycode.html and RFC 3492. Packages for addresses still ask for it.
const [base, tMin, tMax, skew, damp] = [36, 1, 26, 38, 700];
const ucs2 = {
    decode: (s) => Array.from(String(s), (c) => c.codePointAt(0)),
    encode: (points) => String.fromCodePoint(...points),
};
// RFC 3492, section 6.1.
const adapt = (delta, count, first) => {
    delta = Math.floor(delta / (first ? damp : 2));
    delta += Math.floor(delta / count);
    let k = 0;
    for (; delta > ((base - tMin) * tMax) / 2; k += base) delta = Math.floor(delta / (base - tMin));
    return k + Math.floor(((base - tMin + 1) * delta) / (delta + skew));
};
const threshold = (k, bias) => Math.min(Math.max(k - bias, tMin), tMax);
const digits = 'abcdefghijklmnopqrstuvwxyz0123456789';
const bad = () => new RangeError('Invalid input');

const encode = (text) => {
    const points = ucs2.decode(text);
    let out = points.filter((c) => c < 128).map((c) => String.fromCharCode(c)).join('');
    const basic = out.length;
    if (basic > 0) out += '-';
    let [n, delta, bias, done] = [128, 0, 72, basic];
    while (done < points.length) {
        const next = points.reduce((m, c) => (c >= n && c < m ? c : m), Infinity);
        delta += (next - n) * (done + 1);
        if (!Number.isSafeInteger(delta)) throw bad();
        n = next;
        for (const c of points) {
            if (c < n) delta++;
            if (c !== n) continue;
            let q = delta;
            for (let k = base; ; k += base) {
                const t = threshold(k, bias);
                if (q < t) break;
                out += digits[t + ((q - t) % (base - t))];
                q = Math.floor((q - t) / (base - t));
            }
            out += digits[q];
            bias = adapt(delta, done + 1, done === basic);
            delta = 0;
            done++;
        }
        delta++;
        n++;
    }
    return out;
};
const decode = (text) => {
    const at = text.lastIndexOf('-');
    const out = at > 0 ? ucs2.decode(text.slice(0, at)) : [];
    if (out.some((c) => c > 127)) throw bad();
    let [n, i, bias] = [128, 0, 72];
    for (let p = at > 0 ? at + 1 : 0; p < text.length;) {
        const before = i;
        for (let w = 1, k = base; ; k += base) {
            const d = p < text.length ? digits.indexOf(text[p++].toLowerCase()) : -1;
            i += d * w;
            if (d < 0 || i > 0x7fffffff) throw bad();
            const t = threshold(k, bias);
            if (d < t) break;
            w *= base - t;
        }
        bias = adapt(i - before, out.length + 1, before === 0);
        n += Math.floor(i / (out.length + 1));
        i %= out.length + 1;
        if (n > 0x10ffff) throw bad();
        out.splice(i++, 0, n);
    }
    return ucs2.encode(out);
};
// Each part of a name between dots; what stands before an @ stays.
const parts = (name, f) => {
    const at = name.lastIndexOf('@');
    return name.slice(0, at + 1) + name.slice(at + 1).split(/[.\u3002\uff0e\uff61]/).map(f).join('.');
};
module.exports = {
    version: '2.1.0', ucs2, encode, decode,
    // eslint-disable-next-line no-control-regex
    toASCII: (name) => parts(name, (p) => (/[^\0-\x7f]/.test(p) ? `xn--${encode(p)}` : p)),
    toUnicode: (name) => parts(name, (p) => (/^xn--/.test(p) ? decode(p.slice(4).toLowerCase()) : p)),
};
