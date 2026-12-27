//! SixM: Lua's `io` and the rest of `os` for server scripts, on [`Disk`]. As FiveM's public
//! [sandbox page](https://docs.fivem.net/docs/developers/sandbox/) describes them, and the Lua 5.4 manual for the rest.
//! What the sandbox blocks answers `nil, "Permission denied", 13`.

use std::cell::Cell;
use std::io::SeekFrom;
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use mlua::{AnyUserData, Function, IntoLuaMulti, Lua, MetaMethod, MultiValue, Table, UserData, UserDataMethods, Value};

use super::files::{Disk, OpenFile};
use super::folder::{FsError, Kind, Mode};
use super::json::memory_left;
use super::{lua_err, Res, Shared};

/// Read from and written to the disk at once.
const PIECE: usize = 64 * 1024;
/// A console line longer than this is cut into several.
const LINE: usize = 8 * 1024;

/// What `io.open`, `io.readdir` and `io.popen` give, and `io.stdout` and `io.stderr`.
struct Stream {
    file: Option<OpenFile>,
    /// `io.stdout` (false) and `io.stderr` (true): lines go to the log.
    console: Option<bool>,
    closed: bool,
    /// Read ahead, used up to `at`.
    ahead: Vec<u8>,
    at: usize,
    /// Written, but not to the disk yet.
    behind: Vec<u8>,
}

impl Stream {
    fn new(file: Option<OpenFile>, console: Option<bool>, ahead: Vec<u8>) -> Self {
        Self { file, console, closed: false, ahead, at: 0, behind: Vec::new() }
    }

    /// Reads more. False at the end.
    fn more(&mut self, room: usize) -> mlua::Result<Result<bool, FsError>> {
        self.ahead.drain(..self.at);
        self.at = 0;
        if self.ahead.len() + PIECE > room {
            return Err(lua_err("not enough memory for the file's text"));
        }
        let Some(f) = &mut self.file else { return Ok(Ok(false)) };
        Ok(f.read(PIECE, None).map(|piece| {
            self.ahead.extend_from_slice(&piece);
            !piece.is_empty()
        }))
    }

    /// Text written so far reaches the file.
    fn flush(&mut self) -> Result<(), FsError> {
        if self.behind.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut self.behind);
        match &mut self.file {
            Some(f) => f.write(&data, None),
            None => Ok(()),
        }
    }

    /// The file's own place becomes the one the script sees, before it writes or moves.
    fn settle(&mut self) -> Result<(), FsError> {
        self.flush()?;
        let unread = (self.ahead.len() - self.at) as i64;
        if let Some(f) = self.file.as_mut().filter(|_| unread > 0) {
            f.seek(SeekFrom::Current(-unread))?;
        }
        if self.file.is_some() {
            self.ahead.clear();
            self.at = 0;
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // As C does with a file nobody closed.
        let _ = self.flush();
    }
}

enum Format {
    Line { keep: bool },
    All,
    Number,
    Bytes(usize),
}

fn formats(args: &[Value]) -> mlua::Result<Vec<Format>> {
    if args.is_empty() {
        return Ok(vec![Format::Line { keep: false }]);
    }
    args.iter()
        .map(|a| match a {
            Value::Integer(n) if *n >= 0 => Ok(Format::Bytes(*n as usize)),
            Value::Number(n) if *n >= 0.0 && n.fract() == 0.0 => Ok(Format::Bytes(*n as usize)),
            Value::String(s) => match s.to_str()?.trim_start_matches('*').chars().next() {
                Some('l') => Ok(Format::Line { keep: false }),
                Some('L') => Ok(Format::Line { keep: true }),
                Some('a') => Ok(Format::All),
                Some('n') => Ok(Format::Number),
                _ => Err(lua_err("bad argument to 'read' (invalid format)")),
            },
            _ => Err(lua_err("bad argument to 'read' (invalid format)")),
        })
        .collect()
}

type Read = mlua::Result<Result<Value, FsError>>;

impl Stream {
    fn read_one(&mut self, lua: &Lua, format: &Format, room: usize) -> Read {
        macro_rules! more {
            () => {
                match self.more(room)? {
                    Ok(more) => more,
                    Err(e) => return Ok(Err(e)),
                }
            };
        }
        let text = |b: &[u8]| Ok(Ok(Value::String(lua.create_string(b)?)));
        match *format {
            Format::Line { keep } => {
                let mut seen = 0;
                loop {
                    if let Some(i) = memchr::memchr(b'\n', &self.ahead[self.at + seen..]) {
                        let end = self.at + seen + i;
                        let line = text(&self.ahead[self.at..end + usize::from(keep)]);
                        self.at = end + 1;
                        return line;
                    }
                    seen = self.ahead.len() - self.at;
                    if !more!() {
                        break;
                    }
                }
                if self.at == self.ahead.len() {
                    return Ok(Ok(Value::Nil));
                }
                let line = text(&self.ahead[self.at..]);
                self.at = self.ahead.len();
                line
            }
            Format::All => {
                while more!() {}
                let all = text(&self.ahead[self.at..]);
                self.at = self.ahead.len();
                all
            }
            Format::Bytes(n) => {
                while self.ahead.len() - self.at < n.max(1) {
                    if !more!() {
                        break;
                    }
                }
                let have = self.ahead.len() - self.at;
                if have == 0 {
                    return Ok(Ok(Value::Nil));
                }
                let end = self.at + have.min(n);
                let bytes = text(&self.ahead[self.at..end]);
                self.at = end;
                bytes
            }
            Format::Number => {
                // Lua reads at most 200 characters of one.
                let mut digits = Vec::new();
                loop {
                    if self.at == self.ahead.len() && !more!() {
                        break;
                    }
                    let c = self.ahead[self.at];
                    if digits.is_empty() && c.is_ascii_whitespace() {
                        self.at += 1;
                        continue;
                    }
                    if digits.len() >= 200 || !(c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')) {
                        break;
                    }
                    digits.push(c);
                    self.at += 1;
                }
                // `3.5e2` is a float, though a whole one.
                let hex = digits.iter().any(|c| matches!(c, b'x' | b'X'));
                let float = digits.iter().any(|c| matches!(c, b'.' | b'p' | b'P') || (!hex && matches!(c, b'e' | b'E')));
                let s = Value::String(lua.create_string(&digits)?);
                let whole = if float { None } else { lua.coerce_integer(s.clone())? };
                Ok(Ok(match whole {
                    Some(i) => Value::Integer(i),
                    None => lua.coerce_number(s)?.map_or(Value::Nil, Value::Number),
                }))
            }
        }
    }

    fn read(&mut self, lua: &Lua, formats: &[Format], room: usize) -> mlua::Result<MultiValue> {
        if self.closed {
            return Err(lua_err("attempt to use a closed file"));
        }
        if let Err(e) = self.flush() {
            return failed(lua, "", &e);
        }
        let mut out = Vec::with_capacity(formats.len());
        for f in formats {
            match self.read_one(lua, f, room)? {
                Err(e) => return failed(lua, "", &e),
                Ok(v) => {
                    let end = v.is_nil();
                    out.push(v);
                    if end {
                        break;
                    }
                }
            }
        }
        Ok(MultiValue::from_vec(out))
    }
}

/// `nil, message, errno`.
fn failed(lua: &Lua, path: &str, e: &FsError) -> mlua::Result<MultiValue> {
    let text = if path.is_empty() { e.message.clone() } else { format!("{path}: {}", e.message) };
    (Value::Nil, text, e.errno).into_lua_multi(lua)
}

/// `true`, or `nil, message, errno`.
fn done(lua: &Lua, path: &str, r: Result<(), FsError>) -> mlua::Result<MultiValue> {
    match r {
        Ok(()) => true.into_lua_multi(lua),
        Err(e) => failed(lua, path, &e),
    }
}

struct Handle {
    stream: Stream,
    /// For `io.stdout` and `io.stderr`.
    say: Rc<dyn Fn(bool, String)>,
    disk: Disk,
}

impl Handle {
    fn open(&self) -> mlua::Result<()> {
        if self.stream.closed { Err(lua_err("attempt to use a closed file")) } else { Ok(()) }
    }

    fn print(&mut self, error: bool, bytes: &[u8]) {
        let mut text = std::mem::take(&mut self.stream.behind);
        text.extend_from_slice(bytes);
        let mut at = 0;
        // What is left once the script's time is over goes unsaid: the script ends right after.
        while !self.disk.late() {
            let next = &text[at..text.len().min(at + LINE)];
            let Some(end) = memchr::memchr(b'\n', next).or_else(|| (next.len() == LINE).then_some(LINE - 1)) else {
                self.stream.behind = next.to_vec();
                break;
            };
            (self.say)(error, String::from_utf8_lossy(&next[..=end]).trim_end_matches(['\r', '\n']).to_string());
            at += end + 1;
        }
    }

    fn close(&mut self) -> Result<(), FsError> {
        let r = self.stream.flush();
        self.stream.closed = true;
        self.stream.file = None;
        self.stream.ahead = Vec::new();
        self.stream.at = 0;
        r
    }
}

/// Lines of `file` until its end; `close` it then.
fn lines(lua: &Lua, file: AnyUserData, args: &[Value], close: bool) -> mlua::Result<Function> {
    let formats = formats(args)?;
    lua.create_function(move |lua, _: MultiValue| {
        let mut h = file.borrow_mut::<Handle>()?;
        if h.stream.closed {
            return Err(lua_err("file is already closed"));
        }
        let out = h.stream.read(lua, &formats, memory_left(lua))?;
        if out.front().is_none_or(Value::is_nil) {
            if let Some(Value::String(e)) = out.get(1) {
                return Err(lua_err(e.to_string_lossy()));
            }
            if close {
                let _ = h.close();
            }
        }
        Ok(out)
    })
}

impl UserData for Handle {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method_mut("read", |lua, me, args: MultiValue| {
            me.open()?;
            me.stream.read(lua, &formats(&args.into_vec())?, memory_left(lua))
        });
        m.add_function("lines", |lua, (file, args): (AnyUserData, MultiValue)| {
            file.borrow::<Handle>()?.open()?;
            lines(lua, file, &args.into_vec(), false)
        });
        m.add_function("write", |lua, (file, args): (AnyUserData, MultiValue)| {
            {
                let mut me = file.borrow_mut::<Handle>()?;
                me.open()?;
                if let Err(e) = if me.stream.console.is_some() { Ok(()) } else { me.stream.settle() } {
                    return failed(lua, "", &e);
                }
                for a in args {
                    let s = match lua.coerce_string(a.clone())? {
                        Some(s) => s,
                        None => return Err(lua_err(format!("bad argument to 'write' (string expected, got {})", a.type_name()))),
                    };
                    let bytes = s.as_bytes();
                    if let Some(error) = me.stream.console {
                        me.print(error, &bytes);
                        continue;
                    }
                    let r = if !me.stream.file.as_ref().is_some_and(OpenFile::can_write) {
                        Err(FsError::closed().because("not open for writing"))
                    } else if me.stream.behind.len() + bytes.len() < PIECE {
                        me.stream.behind.extend_from_slice(&bytes);
                        Ok(())
                    } else {
                        me.stream.flush().and_then(|()| me.stream.file.as_mut().map_or(Ok(()), |f| f.write(&bytes, None)))
                    };
                    if let Err(e) = r {
                        return failed(lua, "", &e);
                    }
                }
            }
            file.into_lua_multi(lua)
        });
        m.add_method_mut("seek", |lua, me, (whence, offset): (Option<String>, Option<i64>)| {
            me.open()?;
            let offset = offset.unwrap_or(0);
            let to = match whence.as_deref().unwrap_or("cur") {
                "set" => u64::try_from(offset).map(SeekFrom::Start).map_err(|_| FsError::invalid()),
                "cur" => Ok(SeekFrom::Current(offset)),
                "end" => Ok(SeekFrom::End(offset)),
                other => return Err(lua_err(format!("bad argument to 'seek' (invalid option '{other}')"))),
            };
            let s = &mut me.stream;
            let r = to.and_then(|to| {
                s.settle()?;
                s.file.as_mut().ok_or_else(|| FsError { code: "ESPIPE", errno: 29, message: "Illegal seek".into() })?.seek(to)
            });
            match r {
                Ok(at) => at.into_lua_multi(lua),
                Err(e) => failed(lua, "", &e),
            }
        });
        m.add_function("flush", |lua, file: AnyUserData| {
            let r = {
                let mut me = file.borrow_mut::<Handle>()?;
                me.open()?;
                if me.stream.console.is_some() { Ok(()) } else { me.stream.flush() }
            };
            match r {
                Ok(()) => file.into_lua_multi(lua),
                Err(e) => failed(lua, "", &e),
            }
        });
        m.add_method_mut("setvbuf", |_, me, _: MultiValue| me.open().map(|()| true));
        m.add_method_mut("close", |lua, me, ()| {
            me.open()?;
            let r = me.close();
            done(lua, "", r)
        });
        m.add_meta_method_mut(MetaMethod::Close, |_, me, _: MultiValue| {
            let _ = me.close();
            Ok(())
        });
        m.add_meta_method(MetaMethod::ToString, |_, me, ()| {
            Ok(if me.stream.closed { "file (closed)".to_string() } else { format!("file ({:p})", me) })
        });
    }
}

/// The folder an emulated `ls` or `dir` lists, and whether only folders. `None`: anything else.
fn listing(command: &str) -> Option<(String, bool)> {
    let command = ["2>nul", "2>/dev/null"].iter().fold(command.trim(), |c, end| c.strip_suffix(end).unwrap_or(c).trim_end());
    if command.contains(['|', ';', '&', '<', '>', '`', '\n', '$']) {
        return None;
    }
    let (word, rest) = command.split_once(char::is_whitespace).unwrap_or((command, ""));
    let dir = word.eq_ignore_ascii_case("dir");
    if !dir && word != "ls" {
        return None;
    }
    let (mut path, mut only, mut rest) = (None, false, rest.trim_start());
    while !rest.is_empty() {
        let (arg, after) = match rest.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            Some(q) => rest[1..].split_once(q)?,
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        // `/b`, `/ad`, `/a:-d`: a letter, then letters; a folder at the top of the disk is no resource's.
        let switch = |a: &str| a.len() <= 6 && a[1..].starts_with(|c: char| c.is_ascii_alphabetic()) && a[1..].chars().all(|c| c.is_ascii_alphabetic() || matches!(c, ':' | '-'));
        if dir && arg.starts_with('/') && switch(arg) {
            only |= matches!(arg.to_ascii_lowercase().as_str(), "/ad" | "/a:d");
        } else if !(!dir && arg.starts_with('-')) {
            if path.is_some() {
                return None;
            }
            path = Some(arg.to_string());
        }
        rest = after.trim_start();
    }
    Some((path.unwrap_or_default(), only))
}

/// Opens a file. With too many open, those the script lost sight of are closed first.
fn open(lua: &Lua, disk: &Disk, path: &str, mode: Mode) -> Result<OpenFile, FsError> {
    match disk.open(path, mode) {
        Err(e) if e.code == "EMFILE" => {
            let _ = lua.gc_collect();
            disk.open(path, mode)
        }
        r => r,
    }
}

/// `io`, and what `os` has beyond the clock.
pub(crate) fn install(lua: &Lua, sh: &Rc<Shared>, res: &Rc<Res>) -> mlua::Result<()> {
    let disk = Disk::new(sh, res);
    let say: Rc<dyn Fn(bool, String)> = {
        let (sh, name) = (Rc::downgrade(sh), res.name.clone());
        Rc::new(move |error, text| {
            if let Some(sh) = sh.upgrade() {
                sh.say(&name, error, text);
            }
        })
    };
    let handle = {
        let (say, disk) = (say.clone(), disk.clone());
        move |lua: &Lua, file: Option<OpenFile>, ahead: Vec<u8>| {
            lua.create_userdata(Handle { stream: Stream::new(file, None, ahead), say: say.clone(), disk: disk.clone() })
        }
    };
    let refused = lua.create_function(|lua, _: MultiValue| failed(lua, "", &FsError::denied()))?;

    let io = lua.create_table()?;
    let (d, h) = (disk.clone(), handle.clone());
    io.set("open", lua.create_function(move |lua, (path, mode): (String, Option<String>)| {
        let mode = Mode::parse(mode.as_deref().unwrap_or("r")).filter(|m| !m.exclusive).ok_or_else(|| lua_err("bad argument #2 to 'open' (invalid mode)"))?;
        match open(lua, &d, &path, mode) {
            Ok(f) => h(lua, Some(f), Vec::new())?.into_lua_multi(lua),
            Err(e) => failed(lua, &path, &e),
        }
    })?)?;

    let names = {
        let (d, h) = (disk.clone(), handle.clone());
        move |lua: &Lua, path: &str, only: bool| match d.list(path) {
            Ok(all) => {
                let mut text = String::new();
                for (name, kind) in all {
                    if !only || kind == Kind::Folder {
                        text.push_str(&name);
                        text.push('\n');
                    }
                }
                h(lua, None, text.into_bytes())?.into_lua_multi(lua)
            }
            Err(e) => failed(lua, path, &e),
        }
    };
    let list = names.clone();
    io.set("readdir", lua.create_function(move |lua, path: String| list(lua, &path, false))?)?;
    io.set("popen", lua.create_function(move |lua, (command, _): (String, Option<String>)| match listing(&command) {
        Some((path, only)) => names(lua, &path, only),
        None => failed(lua, "", &FsError::denied()),
    })?)?;

    let (d, h) = (disk.clone(), handle);
    io.set("lines", lua.create_function(move |lua, (path, args): (Option<String>, MultiValue)| {
        let path = path.ok_or_else(|| lua_err("io.lines needs a file name: a server script has no standard input"))?;
        let f = open(lua, &d, &path, Mode::READ).map_err(|e| lua_err(format!("{path}: {e}")))?;
        let file = h(lua, Some(f), Vec::new())?;
        (lines(lua, file.clone(), &args.into_vec(), true)?, Value::Nil, Value::Nil, file).into_lua_multi(lua)
    })?)?;
    io.set("type", lua.create_function(|_, v: Value| {
        let Value::UserData(u) = v else { return Ok(None) };
        Ok(u.borrow::<Handle>().ok().map(|h| if h.stream.closed { "closed file" } else { "file" }))
    })?)?;
    io.set("tmpfile", refused.clone())?;
    // There is no standard input. What a script writes to standard output goes to the log.
    io.set("read", lua.create_function(|_, _: MultiValue| Ok(Value::Nil))?)?;
    for (name, error) in [("stdout", false), ("stderr", true)] {
        io.set(name, lua.create_userdata(Handle { stream: Stream::new(None, Some(error), Vec::new()), say: say.clone(), disk: disk.clone() })?)?;
    }
    let out: AnyUserData = io.get("stdout")?;
    io.set("write", lua.create_function(move |_, args: MultiValue| {
        let mut all = vec![Value::UserData(out.clone())];
        all.extend(args);
        mlua::ObjectLike::get::<Function>(&out, "write")?.call::<MultiValue>(MultiValue::from_vec(all))
    })?)?;
    io.set("close", lua.create_function(|_, file: AnyUserData| {
        mlua::ObjectLike::get::<Function>(&file, "close")?.call::<MultiValue>(file)
    })?)?;
    lua.globals().raw_set("io", io)?;

    let os: Table = lua.globals().raw_get("os")?;
    let d = disk.clone();
    os.set("remove", lua.create_function(move |lua, path: String| {
        let r = match d.remove_file(&path) {
            Err(e) if e.code == "EISDIR" => d.remove_folder(&path),
            r => r,
        };
        done(lua, &path, r)
    })?)?;
    let d = disk;
    os.set("rename", lua.create_function(move |lua, (from, to): (String, String)| {
        let r = d.rename(&from, &to);
        done(lua, &from, r)
    })?)?;
    os.set("tmpname", refused.clone())?;
    // Without a command, `os.execute` asks whether there is a shell.
    os.set("execute", lua.create_function(|lua, command: Option<String>| match command {
        None => false.into_lua_multi(lua),
        Some(_) => failed(lua, "", &FsError::denied()),
    })?)?;
    os.set("getenv", lua.create_function(|_, name: String| {
        Ok(name.eq_ignore_ascii_case("os").then_some(if cfg!(windows) { "Windows" } else { "Linux" }))
    })?)?;
    os.set("setlocale", lua.create_function(|_, _: MultiValue| Ok("C"))?)?;

    let start = Instant::now();
    os.set("nanotime", lua.create_function(move |_, ()| Ok(start.elapsed().as_nanos() as i64))?)?;
    os.set("microtime", lua.create_function(|_, ()| {
        Ok(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_micros() as i64))
    })?)?;
    let last = Cell::new(start);
    os.set("deltatime", lua.create_function(move |_, ()| {
        let now = Instant::now();
        Ok(now.duration_since(last.replace(now)).as_nanos() as i64)
    })?)?;
    os.set("rdtsc", lua.create_function(move |_, ()| Ok(ticks(start)))?)?;
    // Which processor it ran on isn't told.
    os.set("rdtscp", lua.create_function(move |_, ()| Ok((ticks(start), 0)))?)?;
    Ok(())
}

/// The processor's time-stamp counter, or nanoseconds where there is none.
#[allow(unused_unsafe, unused_variables)]
fn ticks(start: Instant) -> i64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: every x86-64 processor has RDTSC, and it only reads a counter.
        unsafe { core::arch::x86_64::_rdtsc() as i64 }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        start.elapsed().as_nanos() as i64
    }
}

#[cfg(test)]
mod tests {
    use super::listing;

    #[test]
    fn only_plain_listings_are_emulated() {
        let some = |p: &str, only| Some((p.to_string(), only));
        assert_eq!(listing("ls"), some("", false));
        assert_eq!(listing("ls -a \"/srv/my res/data\" 2>/dev/null"), some("/srv/my res/data", false));
        assert_eq!(listing("dir \"C:/srv/a\" /b /ad"), some("C:/srv/a", true));
        assert_eq!(listing("DIR /b @a/data"), some("@a/data", false));
        assert_eq!(listing("dir /b /srv/a"), some("/srv/a", false));
        for bad in ["", "rm -rf x", "lsof", "ls; rm x", "ls | sh", "ls $(id)", "ls `id`", "ls a b", "ls > x", "ls \"a", "dir a && del b"] {
            assert_eq!(listing(bad), None, "{bad}");
        }
    }
}
