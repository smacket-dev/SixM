//! SixM: what `require` and SixM's own versions of Node.js's built-in modules (`node/*.js`) need from Rust: files
//! through the resource's [`Disk`], compiling a module, encodings, hashes, random bytes and URLs. Servers only.
//! `docs/sixm/nodejs.md` lists what there is. Written from Node.js's public documentation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use md5::Md5;
use rquickjs::context::EvalOptions;
use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, Exception, Function, Object, TypedArray, Value};
use sha1::Sha1;
use sha2::digest::{Digest, KeyInit};
use sha2::{Sha224, Sha256, Sha384, Sha512, Sha512_256};
use sixm_lua_core::files::OpenFile;
use sixm_lua_core::folder::{FsError, Kind, Mode, Stat};
use url::{quirks, Url};

use super::{err_js, JsRes};

/// SixM's versions of Node.js's modules, by name. Compiled when first required.
pub const BUILT_IN: &[(&str, &str)] = &[
    ("assert", include_str!("node/assert.js")),
    ("buffer", include_str!("node/buffer.js")),
    ("crypto", include_str!("node/crypto.js")),
    ("events", include_str!("node/events.js")),
    ("fs", include_str!("node/fs.js")),
    ("http", include_str!("node/http.js")),
    ("os", include_str!("node/os.js")),
    ("path", include_str!("node/path.js")),
    ("process", include_str!("node/process.js")),
    ("punycode", include_str!("node/punycode.js")),
    ("querystring", include_str!("node/querystring.js")),
    ("stubs", include_str!("node/stubs.js")),
    ("stream", include_str!("node/stream.js")),
    ("string_decoder", include_str!("node/string_decoder.js")),
    ("timers", include_str!("node/timers.js")),
    ("url", include_str!("node/url.js")),
    ("util", include_str!("node/util.js")),
];

/// `require` itself.
pub const LOADER: &str = include_str!("node/loader.js");

/// Files a resource's JavaScript has open, by descriptor.
pub type Open = RefCell<HashMap<u32, OpenFile>>;

/// The error Node.js would throw: `code`, `errno`, `syscall` and `path`.
fn throw(ctx: &Ctx, e: FsError, call: &str, path: Option<&str>) -> rquickjs::Error {
    let mut text = format!("{}: {}, {call}", e.code, e.message);
    if let Some(p) = path {
        text.push_str(&format!(" '{p}'"));
    }
    let Ok(ex) = Exception::from_message(ctx.clone(), &text) else { return rquickjs::Error::Exception };
    let o = ex.as_object();
    let _ = o.set("code", e.code).and_then(|()| o.set("errno", -e.errno)).and_then(|()| o.set("syscall", call));
    if let Some(p) = path {
        let _ = o.set("path", p);
    }
    ex.throw()
}

/// A copy of a `Uint8Array`'s bytes, or an error if its buffer was given away (`ArrayBuffer.transfer`).
pub fn bytes(ctx: &Ctx, v: &TypedArray<u8>) -> rquickjs::Result<Vec<u8>> {
    // SAFETY: the slice is valid until JavaScript runs again or the buffer is detached or resized. The copy is made
    // before any other call into the engine, on the only thread that has it.
    unsafe { v.as_bytes() }.map(<[u8]>::to_vec).ok_or_else(|| err_js(ctx, "the array's buffer is detached"))
}

fn array<'js>(ctx: &Ctx<'js>, b: &[u8]) -> rquickjs::Result<TypedArray<'js, u8>> {
    TypedArray::new_copy(ctx.clone(), b)
}

fn kind(k: Kind) -> i32 {
    match k {
        Kind::File => 1,
        Kind::Folder => 2,
        Kind::Link => 3,
        Kind::Other => 4,
    }
}

fn stat<'js>(ctx: &Ctx<'js>, s: &Stat) -> rquickjs::Result<Array<'js>> {
    let a = Array::new(ctx.clone())?;
    for (i, v) in [f64::from(kind(s.kind)), s.size as f64, s.modified, s.accessed, s.created, f64::from(s.mode), s.inode as f64].into_iter().enumerate() {
        a.set(i, v)?;
    }
    Ok(a)
}

fn mode(ctx: &Ctx, flags: &str) -> rquickjs::Result<Mode> {
    // Node.js also writes the `x` first (`wx+` and `xw+`); `s` (synchronous) changes nothing here.
    Mode::parse(flags).ok_or_else(|| err_js(ctx, format!("The argument 'flags' is invalid. Received '{flags}'")))
}

/// A position or length from a script: a whole number, or nothing.
fn whole(ctx: &Ctx, n: f64) -> rquickjs::Result<u64> {
    if n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n < 9_007_199_254_740_992.0 { Ok(n as u64) } else { Err(err_js(ctx, "a position or length is out of range")) }
}

fn hash<D: Digest>(data: &[u8]) -> Vec<u8> {
    D::digest(data).to_vec()
}

fn mac<M: hmac::Mac + KeyInit>(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let mut m = <M as KeyInit>::new_from_slice(key).ok()?;
    m.update(data);
    Some(m.finalize().into_bytes().to_vec())
}

/// A hash, or an HMAC with a key.
fn digest(name: &str, key: Option<&[u8]>, data: &[u8]) -> Option<Vec<u8>> {
    use hmac::Hmac;
    Some(match (name, key) {
        ("md5", None) => hash::<Md5>(data),
        ("sha1", None) => hash::<Sha1>(data),
        ("sha224", None) => hash::<Sha224>(data),
        ("sha256", None) => hash::<Sha256>(data),
        ("sha384", None) => hash::<Sha384>(data),
        ("sha512", None) => hash::<Sha512>(data),
        ("sha512-256", None) => hash::<Sha512_256>(data),
        ("md5", Some(k)) => mac::<Hmac<Md5>>(k, data)?,
        ("sha1", Some(k)) => mac::<Hmac<Sha1>>(k, data)?,
        ("sha224", Some(k)) => mac::<Hmac<Sha224>>(k, data)?,
        ("sha256", Some(k)) => mac::<Hmac<Sha256>>(k, data)?,
        ("sha384", Some(k)) => mac::<Hmac<Sha384>>(k, data)?,
        ("sha512", Some(k)) => mac::<Hmac<Sha512>>(k, data)?,
        ("sha512-256", Some(k)) => mac::<Hmac<Sha512_256>>(k, data)?,
        _ => return None,
    })
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn to_base64(data: &[u8], url: bool) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        for i in 0..=c.len() {
            out.push(match BASE64[(n >> (18 - 6 * i)) as usize & 63] {
                b'+' if url => '-',
                b'/' if url => '_',
                b => b as char,
            });
        }
        if !url {
            out.extend(std::iter::repeat_n('=', 3 - c.len()));
        }
    }
    out
}

/// Either alphabet, skipping what belongs to neither, up to the first `=`, as Node.js does.
fn from_base64(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 2);
    let (mut n, mut bits) = (0u32, 0);
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        n = n << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    out
}

fn encode(text: &str, encoding: &str) -> Option<Vec<u8>> {
    Some(match encoding {
        "utf8" => text.as_bytes().to_vec(),
        "latin1" | "ascii" => text.encode_utf16().map(|u| u as u8).collect(),
        "utf16le" => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        "base64" | "base64url" => from_base64(text),
        "hex" => {
            let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
            text.as_bytes().chunks_exact(2).map_while(|p| Some(digit(p[0])? << 4 | digit(p[1])?)).collect()
        }
        _ => return None,
    })
}

fn decode(data: &[u8], encoding: &str) -> Option<String> {
    Some(match encoding {
        "utf8" => String::from_utf8_lossy(data).into_owned(),
        "latin1" => data.iter().map(|b| *b as char).collect(),
        "ascii" => data.iter().map(|b| (*b & 0x7f) as char).collect(),
        "utf16le" => String::from_utf16_lossy(&data.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect::<Vec<_>>()),
        "base64" => to_base64(data, false),
        "base64url" => to_base64(data, true),
        "hex" => data.iter().flat_map(|b| [b >> 4, b & 15]).map(|d| char::from_digit(u32::from(d), 16).unwrap_or('0')).collect(),
        _ => return None,
    })
}

/// A URL's parts, in the order `node/url.js` names them.
fn url_parts<'js>(ctx: &Ctx<'js>, u: &Url) -> rquickjs::Result<Array<'js>> {
    let origin = quirks::origin(u);
    let a = Array::new(ctx.clone())?;
    let parts = [
        quirks::href(u), &origin, quirks::protocol(u), quirks::username(u), quirks::password(u), quirks::host(u), quirks::hostname(u),
        quirks::port(u), quirks::pathname(u), quirks::search(u), quirks::hash(u),
    ];
    for (i, p) in parts.into_iter().enumerate() {
        a.set(i, p)?;
    }
    Ok(a)
}

/// The functions, as `N.node`.
pub fn natives<'js>(ctx: &Ctx<'js>, me: &Rc<JsRes>) -> rquickjs::Result<Object<'js>> {
    let n = Object::new(ctx.clone())?;
    let disk = me.host.disk(&me.name);
    let root = disk.folder_of(&me.name).unwrap_or_default();
    n.set("root", root)?;
    n.set("windows", cfg!(windows))?;
    n.set("arch", if cfg!(target_arch = "x86_64") { "x64" } else if cfg!(target_arch = "aarch64") { "arm64" } else { std::env::consts::ARCH })?;
    let names = Array::new(ctx.clone())?;
    for (i, (name, _)) in BUILT_IN.iter().enumerate() {
        names.set(i, *name)?;
    }
    n.set("names", names)?;

    let w = me.me.clone();
    // Every function here that can take long starts with this, which ends a script that is over its time.
    let get = move |ctx: &Ctx| {
        let r: Rc<JsRes> = w.upgrade().ok_or_else(|| err_js(ctx, "this resource has stopped"))?;
        r.in_time(ctx).map(|()| r)
    };

    // Compiles a module: gives a function of the three timers that gives the module's own function. The code starts on
    // the first line, so errors name the right one.
    let g = get.clone();
    n.set("compile", Function::new(ctx.clone(), move |ctx: Ctx<'js>, text: String, name: String| -> rquickjs::Result<Value<'js>> {
        g(&ctx)?;
        const HEAD: &str = "(function(setTimeout,setInterval,setImmediate){return function(exports,require,module,__filename,__dirname){";
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        // `#!/usr/bin/env node` is no JavaScript here.
        let text = if text.starts_with("#!") { &text[text.find('\n').unwrap_or(text.len())..] } else { text };
        let mut opts = EvalOptions::default();
        opts.strict = false;
        opts.filename = Some(name);
        ctx.eval_with_options(format!("{HEAD}{text}\n}}}})"), opts)
    })?)?;
    let g = get.clone();
    n.set("built_in", Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Value<'js>> {
        g(&ctx)?;
        let Some((name, text)) = BUILT_IN.iter().find(|(n, _)| *n == name) else { return Ok(Value::new_undefined(ctx)) };
        let mut opts = EvalOptions::default();
        opts.filename = Some(format!("node:{name}"));
        ctx.eval_with_options(format!("(function(exports,require,module,N,H){{{text}\n}})"), opts)
    })?)?;

    // How long the code that runs now has been running, in milliseconds.
    let g = get.clone();
    n.set("running", Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<f64> {
        Ok(g(&ctx)?.entered.get().map_or(0.0, |at| at.elapsed().as_secs_f64() * 1000.0))
    })?)?;

    // The manifest's script that is starting now, if one is.
    let g = get.clone();
    n.set("script", Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<Option<String>> { Ok(g(&ctx)?.script.borrow().clone()) })?)?;

    // Files. Bytes a script may still hold bound what is read at once.
    macro_rules! file_native {
        ($name:literal, |$c:ident, $r:ident, $d:ident $(, $a:ident: $t:ty)*| -> $out:ty $body:block) => {{
            let (g, d) = (get.clone(), disk.clone());
            n.set($name, Function::new(ctx.clone(), move |$c: Ctx<'js> $(, $a: $t)*| -> rquickjs::Result<$out> {
                let $r = g(&$c)?;
                let $d = &d;
                let _ = &$r;
                $body
            })?)?;
        }};
    }

    file_native!("read", |ctx, r, d, path: String| -> TypedArray<'js, u8> {
        let room = r.memory.get().saturating_sub(r.heap.get()) as u64;
        let b = d.read(&path, room).map_err(|e| throw(&ctx, e, "open", Some(&path)))?;
        array(&ctx, &b)
    });
    file_native!("write", |ctx, r, d, path: String, data: TypedArray<'js, u8>, flags: String| -> () {
        let (m, b) = (mode(&ctx, &flags)?, bytes(&ctx, &data)?);
        d.write(&path, &b, m).map_err(|e| throw(&ctx, e, "open", Some(&path)))
    });
    file_native!("stat", |ctx, r, d, path: String, follow: bool| -> Array<'js> {
        let s = d.stat(&path, follow).map_err(|e| throw(&ctx, e, if follow { "stat" } else { "lstat" }, Some(&path)))?;
        stat(&ctx, &s)
    });
    // 0: nothing there, or nothing this resource may see.
    file_native!("kind", |ctx, r, d, path: String| -> i32 {
        match d.stat(&path, true) {
            Ok(s) => Ok(kind(s.kind)),
            Err(e) if e.code == "EAGAIN" => Err(throw(&ctx, e, "stat", Some(&path))),
            Err(_) => Ok(0),
        }
    });
    file_native!("list", |ctx, r, d, path: String| -> Array<'js> {
        let all = d.list(&path).map_err(|e| throw(&ctx, e, "scandir", Some(&path)))?;
        let a = Array::new(ctx.clone())?;
        for (i, (name, k)) in all.into_iter().enumerate() {
            let pair = Array::new(ctx.clone())?;
            pair.set(0, name)?;
            pair.set(1, kind(k))?;
            a.set(i, pair)?;
        }
        Ok(a)
    });
    file_native!("mkdir", |ctx, r, d, path: String, all: bool| -> bool {
        d.make_folder(&path, all).map_err(|e| throw(&ctx, e, "mkdir", Some(&path)))
    });
    file_native!("unlink", |ctx, r, d, path: String| -> () {
        d.remove_file(&path).map_err(|e| throw(&ctx, e, "unlink", Some(&path)))
    });
    file_native!("rmdir", |ctx, r, d, path: String| -> () {
        d.remove_folder(&path).map_err(|e| throw(&ctx, e, "rmdir", Some(&path)))
    });
    file_native!("remove_all", |ctx, r, d, path: String| -> () {
        d.remove_all(&path).map_err(|e| throw(&ctx, e, "rm", Some(&path)))
    });
    file_native!("rename", |ctx, r, d, from: String, to: String| -> () {
        d.rename(&from, &to).map_err(|e| throw(&ctx, e, "rename", Some(&from)))
    });
    file_native!("copy", |ctx, r, d, from: String, to: String, exclusive: bool| -> () {
        d.copy(&from, &to, exclusive).map_err(|e| throw(&ctx, e, "copyfile", Some(&from)))
    });
    file_native!("real", |ctx, r, d, path: String| -> String {
        d.real(&path).map_err(|e| throw(&ctx, e, "realpath", Some(&path)))
    });

    // Open files.
    file_native!("open", |ctx, r, d, path: String, flags: String| -> u32 {
        let f = d.open(&path, mode(&ctx, &flags)?).map_err(|e| throw(&ctx, e, "open", Some(&path)))?;
        let mut open = r.open_files.borrow_mut();
        // The lowest free one, from 3 as in Node.js. There are at most `files::MAX_OPEN`.
        let fd = (3..).find(|fd| !open.contains_key(fd)).unwrap_or(u32::MAX);
        open.insert(fd, f);
        Ok(fd)
    });
    // Work on an open file. The files stay borrowed only for `$work`, which calls nothing of JavaScript: an error or an
    // array made meanwhile could run the script's own code, and that could come back here.
    macro_rules! with_file {
        ($c:ident, $r:ident, $fd:ident, $call:literal, |$f:ident| $work:expr) => {{
            let done = match $r.open_files.borrow_mut().get_mut(&($fd as u32)).filter(|_| $fd >= 0.0 && $fd.fract() == 0.0) {
                Some($f) => $work,
                None => Err(FsError::closed()),
            };
            done.map_err(|e| throw(&$c, e, $call, None))
        }};
    }
    file_native!("fd_read", |ctx, r, d, fd: f64, want: f64, at: Option<f64>| -> TypedArray<'js, u8> {
        let _ = d;
        let room = r.memory.get().saturating_sub(r.heap.get());
        let want = whole(&ctx, want)?.min(room as u64) as usize;
        let at = at.map(|at| whole(&ctx, at)).transpose()?;
        let b = with_file!(ctx, r, fd, "read", |f| f.read(want, at))?;
        array(&ctx, &b)
    });
    file_native!("fd_write", |ctx, r, d, fd: f64, data: TypedArray<'js, u8>, at: Option<f64>| -> () {
        let _ = d;
        let at = at.map(|at| whole(&ctx, at)).transpose()?;
        let b = bytes(&ctx, &data)?;
        with_file!(ctx, r, fd, "write", |f| f.write(&b, at))
    });
    file_native!("fd_truncate", |ctx, r, d, fd: f64, len: f64| -> () {
        let _ = d;
        let len = whole(&ctx, len)?;
        with_file!(ctx, r, fd, "ftruncate", |f| f.set_len(len))
    });
    file_native!("fd_stat", |ctx, r, d, fd: f64| -> Array<'js> {
        let _ = d;
        let s = with_file!(ctx, r, fd, "fstat", |f| f.stat())?;
        stat(&ctx, &s)
    });
    let g = get.clone();
    n.set("fd_close", Function::new(ctx.clone(), move |ctx: Ctx<'js>, fd: f64| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        let f = r.open_files.borrow_mut().remove(&(fd as u32));
        f.map(drop).ok_or_else(|| throw(&ctx, FsError::closed(), "close", None))
    })?)?;

    // Bytes and text.
    let g = get.clone();
    n.set("encode", Function::new(ctx.clone(), move |ctx: Ctx<'js>, text: String, encoding: String| -> rquickjs::Result<TypedArray<'js, u8>> {
        g(&ctx)?;
        let b = encode(&text, &encoding).ok_or_else(|| err_js(&ctx, format!("Unknown encoding: {encoding}")))?;
        array(&ctx, &b)
    })?)?;
    let g = get.clone();
    n.set("decode", Function::new(ctx.clone(), move |ctx: Ctx<'js>, data: TypedArray<'js, u8>, encoding: String| -> rquickjs::Result<String> {
        g(&ctx)?;
        decode(&bytes(&ctx, &data)?, &encoding).ok_or_else(|| err_js(&ctx, format!("Unknown encoding: {encoding}")))
    })?)?;

    // Hashes and random bytes.
    let g = get.clone();
    n.set("digest", Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String, key: Option<TypedArray<'js, u8>>, data: TypedArray<'js, u8>| -> rquickjs::Result<Option<TypedArray<'js, u8>>> {
        g(&ctx)?;
        let key = key.map(|k| bytes(&ctx, &k)).transpose()?;
        digest(&name, key.as_deref(), &bytes(&ctx, &data)?).map(|b| array(&ctx, &b)).transpose()
    })?)?;
    let g = get.clone();
    n.set("random", Function::new(ctx.clone(), move |ctx: Ctx<'js>, count: f64| -> rquickjs::Result<TypedArray<'js, u8>> {
        g(&ctx)?;
        let count = whole(&ctx, count)?;
        if count > 1 << 20 {
            return Err(err_js(&ctx, "at most 1 MiB of random bytes at once"));
        }
        let mut b = vec![0; count as usize];
        getrandom::getrandom(&mut b).map_err(|e| err_js(&ctx, format!("no random bytes: {e}")))?;
        array(&ctx, &b)
    })?)?;

    // URLs, by the WHATWG rules. Null if it isn't one.
    let g = get.clone();
    n.set("url", Function::new(ctx.clone(), move |ctx: Ctx<'js>, text: String, base: Opt<Option<String>>| -> rquickjs::Result<Option<Array<'js>>> {
        g(&ctx)?;
        let url = match base.0.flatten() {
            None => Url::parse(&text),
            Some(base) => Url::parse(&base).and_then(|b| b.join(&text)),
        };
        url.ok().map(|u| url_parts(&ctx, &u)).transpose()
    })?)?;
    let g = get.clone();
    n.set("url_set", Function::new(ctx.clone(), move |ctx: Ctx<'js>, href: String, part: String, value: String| -> rquickjs::Result<Option<Array<'js>>> {
        g(&ctx)?;
        let Ok(mut u) = Url::parse(&href) else { return Ok(None) };
        // A value that doesn't fit is ignored, as the standard has it.
        let _ = match part.as_str() {
            "protocol" => quirks::set_protocol(&mut u, &value),
            "username" => quirks::set_username(&mut u, &value),
            "password" => quirks::set_password(&mut u, &value),
            "host" => quirks::set_host(&mut u, &value),
            "hostname" => quirks::set_hostname(&mut u, &value),
            "port" => quirks::set_port(&mut u, &value),
            "pathname" => Ok(quirks::set_pathname(&mut u, &value)),
            "search" => Ok(quirks::set_search(&mut u, &value)),
            "hash" => Ok(quirks::set_hash(&mut u, &value)),
            _ => Err(()),
        };
        url_parts(&ctx, &u).map(Some)
    })?)?;
    let g = get.clone();
    n.set("domain", Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String, ascii: bool| -> rquickjs::Result<String> {
        g(&ctx)?;
        Ok(if ascii { quirks::domain_to_ascii(&name) } else { quirks::domain_to_unicode(&name) })
    })?)?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_go_both_ways() {
        for (text, b64) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(to_base64(text.as_bytes(), false), b64);
            assert_eq!(to_base64(text.as_bytes(), true), b64.trim_end_matches('='));
            assert_eq!(from_base64(b64), text.as_bytes());
        }
        assert_eq!(from_base64("Zm 9v\nYg"), b"foob");
        assert_eq!(from_base64("-_-_"), from_base64("+/+/"));
        assert_eq!(encode("0aFfz1", "hex").unwrap(), [0x0a, 0xff]);
        assert_eq!(decode(&[0, 0xff], "hex").unwrap(), "00ff");
        assert_eq!(encode("é€", "latin1").unwrap(), [0xe9, 0xac]);
        assert_eq!(decode(&encode("a€😀", "utf16le").unwrap(), "utf16le").unwrap(), "a€😀");
        assert_eq!(encode("", "x"), None);
    }

    #[test]
    fn hashes_match_published_ones() {
        let hex = |name: &str, key: Option<&[u8]>, data: &[u8]| decode(&digest(name, key, data).unwrap(), "hex").unwrap();
        // RFC 1321, FIPS 180, RFC 2202 and RFC 4231.
        assert_eq!(hex("md5", None, b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex("sha1", None, b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex("sha256", None, b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(hex("md5", Some(b"Jefe"), b"what do ya want for nothing?"), "750c783e6ab0b503eaa86e310a5db738");
        assert_eq!(hex("sha256", Some(b"Jefe"), b"what do ya want for nothing?"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(digest("whirlpool", None, b""), None);
    }
}
