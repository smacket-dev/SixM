// SixM's `path`, from nodejs.org/api/path.html. Paths are worked out as text; the disk is never asked.
const { windows, root } = N.node;

function make(win) {
    const sep = win ? '\\' : '/';
    const splitter = win ? /[\\/]+/ : /\/+/;
    const isSep = (c) => c === '/' || (win && c === '\\');
    const str = (p, name = 'path') => {
        if (typeof p !== 'string') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', `The "${name}" argument must be of type string. Received ${p === null ? 'null' : typeof p}`);
        return p;
    };
    // What a path starts with: its drive or share, and whether it is absolute. `length` is how much text that takes.
    const start = (p) => {
        if (!win) return { device: '', absolute: p.startsWith('/'), length: /^\/*/.exec(p)[0].length };
        let m = /^[\\/]{2}([^\\/]+)[\\/]+([^\\/]+)([\\/]*)/.exec(p);
        if (m) return { device: `\\\\${m[1]}\\${m[2]}`, absolute: true, length: m[0].length };
        m = /^([a-zA-Z]:)?([\\/]*)/.exec(p);
        return { device: m[1] || '', absolute: m[2] !== '', length: m[0].length };
    };
    const reduce = (text, absolute) => {
        const out = [];
        for (const part of text.split(splitter)) {
            if (part === '' || part === '.') continue;
            if (part !== '..') out.push(part);
            else if (out.length > 0 && out[out.length - 1] !== '..') out.pop();
            else if (!absolute) out.push('..');
        }
        return out.join(sep);
    };

    const p = {
        sep,
        delimiter: win ? ';' : ':',
        isAbsolute: (path) => start(str(path)).absolute,
        normalize(path) {
            if (str(path) === '') return '.';
            const s = start(path);
            let rest = reduce(path.slice(s.length), s.absolute);
            if (rest === '' && !s.absolute) rest = '.';
            if (rest !== '' && isSep(path[path.length - 1]) && path.length > s.length) rest += sep;
            return s.device + (s.absolute ? sep : '') + rest;
        },
        join(...paths) {
            const joined = paths.filter((x) => str(x) !== '').join(sep);
            // Two parts must not become a share's name.
            return joined === '' ? '.' : p.normalize(win && /^[\\/]{2}/.test(joined) && !/^[\\/]{2}[^\\/]/.test(paths.find((x) => x !== '')) ? joined.replace(/^[\\/]+/, sep) : joined);
        },
        resolve(...paths) {
            let device = '', rest = '', absolute = false;
            for (const x of [root || sep, ...paths].reverse()) {
                if (str(x) === '') continue;
                const s = start(x);
                if (s.device !== '' && device !== '' && s.device.toLowerCase() !== device.toLowerCase()) continue;
                if (device === '') device = s.device;
                if (!absolute) {
                    rest = `${x.slice(s.length)}${sep}${rest}`;
                    absolute = s.absolute;
                }
                if (absolute && (!win || device !== '')) break;
            }
            return device + (absolute ? sep : '') + reduce(rest, absolute) || '.';
        },
        relative(from, to) {
            from = p.resolve(str(from, 'from'));
            to = p.resolve(str(to, 'to'));
            const same = win ? (a, b) => a.toLowerCase() === b.toLowerCase() : (a, b) => a === b;
            if (same(from, to)) return '';
            if (!same(start(from).device, start(to).device)) return to;
            const [a, b] = [from, to].map((x) => x.slice(start(x).length).split(sep).filter(Boolean));
            let i = 0;
            while (i < a.length && i < b.length && same(a[i], b[i])) i++;
            return [...a.slice(i).map(() => '..'), ...b.slice(i)].join(sep);
        },
        toNamespacedPath: (path) => path,
        dirname(path) {
            const s = start(str(path));
            const head = path.slice(0, s.length);
            let end = path.length;
            while (end > s.length && isSep(path[end - 1])) end--;
            while (end > s.length && !isSep(path[end - 1])) end--;
            while (end > s.length && isSep(path[end - 1])) end--;
            return end > s.length ? path.slice(0, end) : (s.absolute && !win ? '/' : head) || '.';
        },
        basename(path, suffix) {
            const s = win ? start(str(path)).length : 0;
            let end = str(path).length;
            while (end > s && isSep(path[end - 1])) end--;
            let at = end;
            while (at > s && !isSep(path[at - 1])) at--;
            const base = path.slice(at, end);
            if (suffix !== undefined && base !== str(suffix, 'suffix') && base.endsWith(suffix)) return base.slice(0, base.length - suffix.length);
            return base;
        },
        extname(path) {
            const base = p.basename(path);
            const at = base.lastIndexOf('.');
            return at <= 0 || base === '..' ? '' : base.slice(at);
        },
        parse(path) {
            const s = start(str(path));
            const top = s.device + (s.absolute ? path.slice(s.device.length, s.length).slice(0, 1) || sep : '');
            const base = p.basename(path);
            const ext = p.extname(path);
            const dir = p.dirname(path);
            return { root: top, dir: dir === '.' && !path.startsWith('.') ? '' : dir, base, ext, name: ext ? base.slice(0, -ext.length) : base };
        },
        format(o) {
            const dir = o.dir || o.root || '';
            const ext = o.ext ? (o.ext.startsWith('.') ? o.ext : `.${o.ext}`) : '';
            const base = o.base || `${o.name || ''}${ext}`;
            return dir === '' ? base : dir === o.root ? dir + base : dir + sep + base;
        },
    };
    return p;
}

const posix = make(false);
const win32 = make(true);
posix.posix = win32.posix = posix;
posix.win32 = win32.win32 = win32;
module.exports = windows ? win32 : posix;
