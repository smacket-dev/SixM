//! SixM v0.4 (protocol 5): script network events (docs/protocol.md "Network events").
//!
//! Behaviour follows FiveM's public documentation of network events (`TriggerClientEvent` to one player or
//! `-1` for everyone, `TriggerServerEvent`, `RegisterNetEvent`, the `source` global), not its source.
//!
//! One script event is a name and a payload: its arguments packed as one MessagePack array ([`pack`],
//! [`unpack`]; MessagePack is a public format, <https://msgpack.org>). A payload larger than one chunk is split
//! into consecutive reliable events ([`split`]): the first chunk names the event and its total size, the rest
//! carry only bytes. Reliable delivery is in order and script events never jump the queue, so the receiver
//! ([`Reassembly`]) appends chunks until it holds `total` bytes.

use crate::codec::{Error, Reader, Result, Writer};
use crate::Event;

/// Longest event name, in bytes. Names are non-empty UTF-8 without control characters.
pub const MAX_EVENT_NAME: usize = 128;
/// Largest payload of one event (its packed arguments). Bigger data needs a latent event.
pub const MAX_EVENT_PAYLOAD: usize = 16 * 1024;
/// Most payload bytes one chunk carries. Small enough to ride beside a full snapshot batch.
pub const EVENT_CHUNK: usize = 480;
/// Most payload bytes one later part of a latent event carries, and its first part, which also names the event.
pub const LATENT_CHUNK: usize = crate::bulk::BULK_CHUNK;
pub const LATENT_FIRST_CHUNK: usize = LATENT_CHUNK - MAX_EVENT_NAME;
/// Deepest nesting of arrays and maps in one argument.
pub const MAX_ARG_DEPTH: usize = 32;
/// Most values one payload may hold (every array element, map key and map value counts). Twice the entries
/// script runtimes copy for one event, so what a sender may send always unpacks.
pub const MAX_ARG_VALUES: usize = 131_072;
/// Largest payload of one latent event.
pub const MAX_LATENT_PAYLOAD: usize = 4 * 1024 * 1024;
/// Latent events one side may have part-sent to a peer at once. The sender starts no more, the receiver
/// refuses more.
pub const MAX_LATENT_OPEN: usize = 16;
/// Latent events up to this size are small. Small and large ones each have half of [`MAX_LATENT_OPEN`] and their own
/// byte limit at the sender, so large ones that take minutes never hold up small ones.
pub const SMALL_LATENT: usize = 64 * 1024;
/// Whole payload bytes of the part-sent large events together, from the server to a client...
pub const MAX_LATENT_OPEN_BYTES: usize = 2 * MAX_LATENT_PAYLOAD;
/// ...and from a client to the server, which holds them for every player. The receiver allows the small ones'
/// share (`MAX_LATENT_OPEN / 2` of [`SMALL_LATENT`]) on top.
pub const MAX_CLIENT_LATENT_OPEN_BYTES: usize = MAX_LATENT_PAYLOAD;
/// Event names starting so belong to SixM's runtime. They never travel as latent events.
pub const INTERNAL_NAME_PREFIX: &str = "__sixm_internal:";
/// Server to client after a join: a part of what the loading screen gets, `(number from 0, how many, JSON text)`. Together
/// they are `{ "data": {window.nuiHandoverData}, "cursor": [resources with loadscreen_cursor 'yes'] }`. Clients from
/// before it ignore it.
pub const HANDOVER_EVENT: &str = "__sixm_internal:handover";
/// Bytes of JSON text in one part, and in all of them.
pub const HANDOVER_PART: usize = 8 * 1024;
pub const MAX_HANDOVER_JSON: usize = 256 * 1024;
/// SixM v0.4 (protocol 33): most functions the arguments of one event, call or answer may hold.
pub const MAX_EVENT_FUNCS: usize = 256;
/// Protocol 33: calls a function the other side sent: `(function, call, [arguments])`. `call` names the answer, 0: none wanted.
pub const FUNC_CALL_EVENT: &str = "__sixm_internal:funcCall";
/// Protocol 33: answers one: `(call, true, [results])` or `(call, false, reason)`.
pub const FUNC_REPLY_EVENT: &str = "__sixm_internal:funcReply";
/// Protocol 33: lets go of functions the other side sent: `(function, times received, function, times received...)`.
pub const FUNC_DROP_EVENT: &str = "__sixm_internal:funcDrop";
/// The server's own mark among a player's events, never on the wire: the player's session started over here.
pub const FUNC_RESET_EVENT: &str = "__sixm_internal:funcReset";

/// One chunk of a script event, as it travels in [`Event::ScriptEvent`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChunkHead {
    /// The first chunk: the event's name and its whole payload size.
    First { name: String, total: u32 },
    /// A later chunk of the event whose first chunk came last.
    More,
}

/// One part of a latent event, as it travels in [`Event::Latent`]. Parts of different latent events, and
/// ordinary events, may sit between two parts of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LatentPart {
    /// The first part: the event's name and its whole payload size.
    First { name: String, total: u32 },
    /// The next bytes.
    More,
    /// The sender gave up: the receiver forgets what came so far.
    Cancel,
}

pub(crate) fn encode_latent(w: &mut Writer, id: u32, part: &LatentPart, data: &[u8]) {
    w.u32(id);
    match part {
        LatentPart::First { name, total } => {
            w.u8(0);
            w.str(name, MAX_EVENT_NAME);
            w.u32(*total);
        }
        LatentPart::More => w.u8(1),
        LatentPart::Cancel => {
            w.u8(2);
            return;
        }
    }
    let n = data.len().min(LATENT_CHUNK);
    w.u16(n as u16);
    w.bytes(&data[..n]);
}

pub(crate) fn decode_latent(r: &mut Reader) -> Result<Event> {
    let id = r.u32()?;
    let part = match r.u8()? {
        0 => {
            let name = r.str(MAX_EVENT_NAME)?;
            if !valid_event_name(&name) || name.starts_with(INTERNAL_NAME_PREFIX) {
                return Err(Error::BadValue("latent event name"));
            }
            let total = r.u32()?;
            if total == 0 || total as usize > MAX_LATENT_PAYLOAD {
                return Err(Error::BadValue("latent event size"));
            }
            LatentPart::First { name, total }
        }
        1 => LatentPart::More,
        2 => return Ok(Event::Latent { id, part: LatentPart::Cancel, data: Vec::new() }),
        _ => return Err(Error::BadValue("latent event part")),
    };
    let n = r.u16()? as usize;
    // Every part moves the event forward, so empty ones can't keep it open.
    if n == 0 || n > LATENT_CHUNK {
        return Err(Error::BadValue("latent event part size"));
    }
    Ok(Event::Latent { id, part, data: r.take(n)?.to_vec() })
}

/// SixM v0.4 (protocol 36), client to server: `(line)`: what the player typed into the game's console and the game has
/// no command for. The server runs or refuses it and answers the player alone; it is never shown to others as chat is.
pub const COMMAND_EVENT: &str = "__sixm_internal:command";
/// SixM v0.4 (protocol 36), client to server: `(reason)`: why the player leaves, just before the Bye.
pub const QUIT_EVENT: &str = "__sixm_internal:quit";
/// The most bytes of a [`COMMAND_EVENT`]'s line.
pub const MAX_COMMAND_LINE: usize = 1000;
/// The most bytes of a [`QUIT_EVENT`]'s reason.
pub const MAX_QUIT_REASON: usize = 128;

/// SixM v0.6 (protocol 37), server to client: `(id, by, reason)`: a moderator's warning, shown until the player confirms
/// it. Sent again now and then until then; the same id is the same warning.
pub const WARNING_EVENT: &str = "__sixm_internal:warning";
/// SixM v0.6 (protocol 37), server to client: `(id)`: the warning was undone and goes away.
pub const WARNING_GONE_EVENT: &str = "__sixm_internal:warning_gone";
/// SixM v0.6 (protocol 37), client to server: `(id)`: the player read the warning and confirmed it.
pub const WARNING_READ_EVENT: &str = "__sixm_internal:warning_read";
/// Seconds the player holds the key that confirms a warning.
pub const WARNING_HOLD_S: u64 = 3;
/// The server takes no confirmation sooner after it sent the warning than this, in whole seconds of its clock.
pub const MIN_WARNING_READ_S: u64 = WARNING_HOLD_S - 1;

/// A name scripts may use for a network event.
pub fn valid_event_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_EVENT_NAME && !name.chars().any(char::is_control)
}

pub(crate) fn encode_chunk(w: &mut Writer, head: &ChunkHead, data: &[u8]) {
    match head {
        ChunkHead::First { name, total } => {
            w.u8(0);
            w.str(name, MAX_EVENT_NAME);
            w.u32(*total);
        }
        ChunkHead::More => w.u8(1),
    }
    let n = data.len().min(EVENT_CHUNK);
    w.u16(n as u16);
    w.bytes(&data[..n]);
}

pub(crate) fn decode_chunk(r: &mut Reader) -> Result<Event> {
    let head = match r.u8()? {
        0 => {
            let name = r.str(MAX_EVENT_NAME)?;
            if !valid_event_name(&name) {
                return Err(Error::BadValue("event name"));
            }
            let total = r.u32()?;
            if total as usize > MAX_EVENT_PAYLOAD {
                return Err(Error::BadValue("event payload too large"));
            }
            ChunkHead::First { name, total }
        }
        1 => ChunkHead::More,
        _ => return Err(Error::BadValue("event chunk kind")),
    };
    let n = r.u16()? as usize;
    if n > EVENT_CHUNK {
        return Err(Error::BadValue("event chunk too long"));
    }
    let data = r.take(n)?.to_vec();
    if let ChunkHead::First { total, .. } = &head {
        if n > *total as usize {
            return Err(Error::BadValue("event chunk past its total"));
        }
    }
    Ok(Event::ScriptEvent { head, data })
}

/// Why an event can't be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// Empty, longer than [`MAX_EVENT_NAME`] bytes or with control characters.
    BadName,
    /// The payload is larger than [`MAX_EVENT_PAYLOAD`] (holds its size).
    TooLarge(usize),
    /// A latent event's payload is empty or larger than [`MAX_LATENT_PAYLOAD`] (holds its size).
    LatentSize(usize),
    /// Too much is already waiting to go to that peer; the event was not queued.
    Backlog,
    /// Nobody to send it to (not joined, or no such player).
    NoTarget,
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SendError::BadName => write!(f, "event names are 1 to {MAX_EVENT_NAME} bytes without control characters"),
            SendError::TooLarge(n) => write!(f, "the arguments take {n} bytes; a network event carries at most {MAX_EVENT_PAYLOAD}"),
            SendError::LatentSize(n) => write!(f, "the arguments take {n} bytes; a latent event carries at most {MAX_LATENT_PAYLOAD}"),
            SendError::Backlog => f.write_str("too many events are still waiting to be delivered"),
            SendError::NoTarget => f.write_str("no such player"),
        }
    }
}

/// The reliable events that carry `payload` as event `name`, in order. An empty payload is one chunk.
pub fn split(name: &str, payload: &[u8]) -> std::result::Result<Vec<Event>, SendError> {
    if !valid_event_name(name) {
        return Err(SendError::BadName);
    }
    if payload.len() > MAX_EVENT_PAYLOAD {
        return Err(SendError::TooLarge(payload.len()));
    }
    let mut out = Vec::with_capacity(payload.len() / EVENT_CHUNK + 1);
    let mut chunks = payload.chunks(EVENT_CHUNK);
    let first = chunks.next().unwrap_or(&[]);
    out.push(Event::ScriptEvent { head: ChunkHead::First { name: name.to_string(), total: payload.len() as u32 }, data: first.to_vec() });
    out.extend(chunks.map(|c| Event::ScriptEvent { head: ChunkHead::More, data: c.to_vec() }));
    Ok(out)
}

/// Puts one sender's chunks back together. Feed it every [`Event::ScriptEvent`] from that sender, in the
/// order the connection delivers them.
#[derive(Debug, Default)]
pub struct Reassembly {
    partial: Option<(String, usize, Vec<u8>)>,
    /// Chunks that made no sense (a `More` with no event open, a chunk past the total, a new event before
    /// the last one ended). The event they belong to is dropped.
    pub broken: u64,
}

impl Reassembly {
    /// Takes in one chunk. Returns the whole event (name, payload) once its last chunk is in.
    pub fn push(&mut self, head: ChunkHead, data: Vec<u8>) -> Option<(String, Vec<u8>)> {
        match head {
            ChunkHead::First { name, total } => {
                if self.partial.take().is_some() {
                    self.broken += 1;
                }
                let total = total as usize;
                if data.len() > total || total > MAX_EVENT_PAYLOAD {
                    self.broken += 1;
                    return None;
                }
                let mut buf = Vec::with_capacity(total);
                buf.extend_from_slice(&data);
                self.partial = Some((name, total, buf));
            }
            ChunkHead::More => {
                let Some((_, total, buf)) = &mut self.partial else {
                    self.broken += 1;
                    return None;
                };
                if buf.len() + data.len() > *total {
                    self.partial = None;
                    self.broken += 1;
                    return None;
                }
                buf.extend_from_slice(&data);
            }
        }
        match &self.partial {
            Some((_, total, buf)) if buf.len() == *total => self.partial.take().map(|(n, _, b)| (n, b)),
            _ => None,
        }
    }

    /// Forgets a half-received event (the sender's session restarted).
    pub fn reset(&mut self) {
        self.partial = None;
    }

    /// Bytes held for an event still arriving.
    pub fn pending(&self) -> usize {
        self.partial.as_ref().map_or(0, |(_, _, b)| b.len())
    }
}

/// One event argument. Script runtimes convert their own values to and from it.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// Strings are bytes (Lua strings need not be UTF-8). MessagePack `bin` decodes to this too.
    Str(Vec<u8>),
    Array(Vec<Arg>),
    Map(Vec<(Arg, Arg)>),
    /// SixM v0.4 (protocol 32): a script vector or quaternion.
    Vec(Vector),
    /// SixM v0.4 (protocol 33): a function of the sender, by the number the sender gave it. On the wire a MessagePack
    /// extension (`ext 8`) of type [`FUNC_EXT`] with the number as a big-endian u64.
    Func(u64),
}

/// The MessagePack extension type of [`Arg::Func`].
pub const FUNC_EXT: u8 = 6;

/// SixM v0.4 (protocol 32): a vector as scripts have it, which stays one on the way to another runtime. On the wire
/// it is a MessagePack extension (`ext 8`) whose type is [`Vector::kind`] and whose data is the components,
/// big-endian: single precision if that is exact, as for everything the game gives, else double.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Vector {
    V2([f64; 2]),
    V3([f64; 3]),
    V4([f64; 4]),
    /// x, y, z, w.
    Quat([f64; 4]),
}

impl Vector {
    /// 2, 3 and 4 for the vectors, 5 for a quaternion.
    pub fn kind(&self) -> u8 {
        match self {
            Vector::V2(_) => 2,
            Vector::V3(_) => 3,
            Vector::V4(_) => 4,
            Vector::Quat(_) => 5,
        }
    }

    /// The components: x, y, z, w.
    pub fn parts(&self) -> &[f64] {
        match self {
            Vector::V2(v) => v,
            Vector::V3(v) => v,
            Vector::V4(v) | Vector::Quat(v) => v,
        }
    }

    /// The vector of `kind` with these components, if there are as many as it takes.
    pub fn new(kind: u8, parts: &[f64]) -> Option<Self> {
        Some(match kind {
            2 => Vector::V2(parts.try_into().ok()?),
            3 => Vector::V3(parts.try_into().ok()?),
            4 => Vector::V4(parts.try_into().ok()?),
            5 => Vector::Quat(parts.try_into().ok()?),
            _ => return None,
        })
    }

    pub fn is_finite(&self) -> bool {
        self.parts().iter().all(|c| c.is_finite())
    }

    /// Whether single precision holds every component exactly.
    pub(crate) fn is_single(&self) -> bool {
        self.parts().iter().all(|&c| f64::from(c as f32).to_bits() == c.to_bits())
    }

    fn pack(&self, out: &mut Vec<u8>) {
        let single = self.is_single();
        let parts = self.parts();
        out.extend([0xc7, (parts.len() * if single { 4 } else { 8 }) as u8, self.kind()]);
        for &c in parts {
            if single {
                out.extend_from_slice(&(c as f32).to_be_bytes());
            } else {
                out.extend_from_slice(&c.to_be_bytes());
            }
        }
    }

    fn unpack(kind: u8, data: &[u8]) -> Option<Self> {
        let n = match kind {
            2 | 3 => usize::from(kind),
            4 | 5 => 4,
            _ => return None,
        };
        let mut parts = [0f64; 4];
        for (i, c) in parts[..n].iter_mut().enumerate() {
            *c = if data.len() == n * 4 {
                f64::from(f32::from_be_bytes(data[i * 4..i * 4 + 4].try_into().ok()?))
            } else if data.len() == n * 8 {
                f64::from_be_bytes(data[i * 8..i * 8 + 8].try_into().ok()?)
            } else {
                return None;
            };
        }
        Self::new(kind, &parts[..n])
    }
}

/// SixM v0.2: the event the server sends an ambient host when server scripts canceled one of its new NPCs or cars
/// (`entityCreating`): arguments `(kind, key)` as the host reported the entity (kind 0 vehicle, 1 ped). Clients
/// act on it before scripts see events (no resource may register a `__sixm_internal:` name) and delete their own
/// entity under that key. An older client drops it as unregistered: the entity is still never relayed.
pub const AMBIENT_REMOVE_EVENT: &str = "__sixm_internal:ambientRemove";

/// Packs `args` as one MessagePack array.
pub fn pack(args: &[Arg]) -> Vec<u8> {
    let mut out = Vec::new();
    pack_len(&mut out, args.len(), 0x90, 0xdc);
    for a in args {
        pack_one(&mut out, a);
    }
    out
}

fn pack_len(out: &mut Vec<u8>, n: usize, fix: u8, wide: u8) {
    if n < 16 {
        out.push(fix | n as u8);
    } else if n <= 0xffff {
        out.push(wide);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        out.push(wide + 1);
        out.extend_from_slice(&(n as u32).to_be_bytes());
    }
}

fn pack_one(out: &mut Vec<u8>, a: &Arg) {
    match a {
        Arg::Nil => out.push(0xc0),
        Arg::Bool(b) => out.push(if *b { 0xc3 } else { 0xc2 }),
        Arg::Int(i) => {
            let i = *i;
            if (0..=0x7f).contains(&i) {
                out.push(i as u8);
            } else if (-32..0).contains(&i) {
                out.push(i as i8 as u8);
            } else if i >= 0 && i <= u32::MAX as i64 {
                out.push(0xce);
                out.extend_from_slice(&(i as u32).to_be_bytes());
            } else if i >= i32::MIN as i64 && i < 0 {
                out.push(0xd2);
                out.extend_from_slice(&(i as i32).to_be_bytes());
            } else {
                out.push(0xd3);
                out.extend_from_slice(&i.to_be_bytes());
            }
        }
        Arg::Float(f) => {
            out.push(0xcb);
            out.extend_from_slice(&f.to_be_bytes());
        }
        Arg::Str(s) => {
            let n = s.len();
            if n < 32 {
                out.push(0xa0 | n as u8);
            } else if n <= 0xff {
                out.push(0xd9);
                out.push(n as u8);
            } else if n <= 0xffff {
                out.push(0xda);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            } else {
                out.push(0xdb);
                out.extend_from_slice(&(n as u32).to_be_bytes());
            }
            out.extend_from_slice(s);
        }
        Arg::Array(v) => {
            pack_len(out, v.len(), 0x90, 0xdc);
            v.iter().for_each(|x| pack_one(out, x));
        }
        Arg::Map(v) => {
            pack_len(out, v.len(), 0x80, 0xde);
            for (k, x) in v {
                pack_one(out, k);
                pack_one(out, x);
            }
        }
        Arg::Vec(v) => v.pack(out),
        Arg::Func(id) => {
            out.extend([0xc7, 8, FUNC_EXT]);
            out.extend_from_slice(&id.to_be_bytes());
        }
    }
}

/// Why a payload couldn't be unpacked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnpackError(pub &'static str);

impl std::fmt::Display for UnpackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

/// Unpacks a payload made by [`pack`] (or any MessagePack array of the types [`Arg`] holds). Refuses
/// other extension types than [`Vector`]'s, map keys that are nil or NaN, nesting past [`MAX_ARG_DEPTH`], more than
/// [`MAX_ARG_VALUES`] values, trailing bytes, and functions: only script events carry those ([`unpack_event`]).
pub fn unpack(buf: &[u8]) -> std::result::Result<Vec<Arg>, UnpackError> {
    unpack_with(buf, 0)
}

/// SixM v0.4 (protocol 33): [`unpack`] for script events, whose arguments may hold up to [`MAX_EVENT_FUNCS`] functions.
pub fn unpack_event(buf: &[u8]) -> std::result::Result<Vec<Arg>, UnpackError> {
    unpack_with(buf, MAX_EVENT_FUNCS)
}

fn unpack_with(buf: &[u8], funcs: usize) -> std::result::Result<Vec<Arg>, UnpackError> {
    let mut u = Unpacker { buf, at: 0, budget: MAX_ARG_VALUES, funcs };
    let Arg::Array(args) = u.one(0)? else { return Err(UnpackError("the payload is not an array")) };
    if u.at != buf.len() {
        return Err(UnpackError("bytes after the arguments"));
    }
    Ok(args)
}

struct Unpacker<'a> {
    buf: &'a [u8],
    at: usize,
    budget: usize,
    /// Functions it may still hold.
    funcs: usize,
}

impl Unpacker<'_> {
    fn take(&mut self, n: usize) -> std::result::Result<&[u8], UnpackError> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.buf.len()).ok_or(UnpackError("payload ends early"))?;
        let s = &self.buf[self.at..end];
        self.at = end;
        Ok(s)
    }

    fn be(&mut self, n: usize) -> std::result::Result<u64, UnpackError> {
        Ok(self.take(n)?.iter().fold(0u64, |acc, b| acc << 8 | u64::from(*b)))
    }

    fn count(&mut self, n: usize) -> std::result::Result<(), UnpackError> {
        // Each value takes at least one byte, so a count past the bytes left is a lie.
        if n > self.budget || n > self.buf.len() - self.at {
            return Err(UnpackError("too many values"));
        }
        self.budget -= n;
        Ok(())
    }

    fn one(&mut self, depth: usize) -> std::result::Result<Arg, UnpackError> {
        let t = self.take(1)?[0];
        Ok(match t {
            0x00..=0x7f => Arg::Int(i64::from(t)),
            0xe0..=0xff => Arg::Int(i64::from(t as i8)),
            0xc0 => Arg::Nil,
            0xc2 => Arg::Bool(false),
            0xc3 => Arg::Bool(true),
            0xcc => Arg::Int(self.be(1)? as i64),
            0xcd => Arg::Int(self.be(2)? as i64),
            0xce => Arg::Int(self.be(4)? as i64),
            0xcf => {
                let v = self.be(8)?;
                // Lua integers are signed 64-bit; a larger unsigned becomes a float, as Lua's own would.
                if v > i64::MAX as u64 { Arg::Float(v as f64) } else { Arg::Int(v as i64) }
            }
            0xd0 => Arg::Int(i64::from(self.be(1)? as u8 as i8)),
            0xd1 => Arg::Int(i64::from(self.be(2)? as u16 as i16)),
            0xd2 => Arg::Int(i64::from(self.be(4)? as u32 as i32)),
            0xd3 => Arg::Int(self.be(8)? as i64),
            0xca => Arg::Float(f64::from(f32::from_bits(self.be(4)? as u32))),
            0xcb => Arg::Float(f64::from_bits(self.be(8)?)),
            0xa0..=0xbf => self.bytes((t & 0x1f) as usize)?,
            0xd9 | 0xc4 => {
                let n = self.be(1)? as usize;
                self.bytes(n)?
            }
            0xda | 0xc5 => {
                let n = self.be(2)? as usize;
                self.bytes(n)?
            }
            0xdb | 0xc6 => {
                let n = self.be(4)? as usize;
                self.bytes(n)?
            }
            0x90..=0x9f => self.array((t & 0x0f) as usize, depth)?,
            0xdc => {
                let n = self.be(2)? as usize;
                self.array(n, depth)?
            }
            0xdd => {
                let n = self.be(4)? as usize;
                self.array(n, depth)?
            }
            0x80..=0x8f => self.map((t & 0x0f) as usize, depth)?,
            0xde => {
                let n = self.be(2)? as usize;
                self.map(n, depth)?
            }
            0xdf => {
                let n = self.be(4)? as usize;
                self.map(n, depth)?
            }
            0xc7 => {
                let n = self.be(1)? as usize;
                let kind = self.be(1)? as u8;
                if kind == FUNC_EXT {
                    self.funcs = self.funcs.checked_sub(1).ok_or(UnpackError("a function where none may be, or too many"))?;
                    if n != 8 {
                        return Err(UnpackError("not a function"));
                    }
                    return Ok(Arg::Func(self.be(8)?));
                }
                Arg::Vec(Vector::unpack(kind, self.take(n)?).ok_or(UnpackError("not a vector"))?)
            }
            _ => return Err(UnpackError("unsupported MessagePack type")),
        })
    }

    fn bytes(&mut self, n: usize) -> std::result::Result<Arg, UnpackError> {
        Ok(Arg::Str(self.take(n)?.to_vec()))
    }

    fn array(&mut self, n: usize, depth: usize) -> std::result::Result<Arg, UnpackError> {
        if depth > MAX_ARG_DEPTH {
            return Err(UnpackError("arguments nest too deep"));
        }
        self.count(n)?;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.one(depth + 1)?);
        }
        Ok(Arg::Array(v))
    }

    fn map(&mut self, n: usize, depth: usize) -> std::result::Result<Arg, UnpackError> {
        if depth > MAX_ARG_DEPTH {
            return Err(UnpackError("arguments nest too deep"));
        }
        self.count(n.saturating_mul(2))?;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            let k = self.one(depth + 1)?;
            if matches!(k, Arg::Nil) || matches!(k, Arg::Float(f) if f.is_nan()) {
                return Err(UnpackError("a map key is nil or NaN"));
            }
            v.push((k, self.one(depth + 1)?));
        }
        Ok(Arg::Map(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Arg> {
        vec![
            Arg::Nil,
            Arg::Bool(true),
            Arg::Int(0),
            Arg::Int(127),
            Arg::Int(128),
            Arg::Int(-1),
            Arg::Int(-33),
            Arg::Int(i64::MIN),
            Arg::Int(i64::MAX),
            Arg::Int(u32::MAX as i64 + 1),
            Arg::Float(2.5),
            Arg::Str(b"hello".to_vec()),
            Arg::Str(vec![b'x'; 300]),
            Arg::Str(vec![0xff, 0xfe]),
            Arg::Array((0..20).map(Arg::Int).collect()),
            Arg::Map(vec![(Arg::Str(b"cash".to_vec()), Arg::Int(500)), (Arg::Int(1), Arg::Map(Vec::new()))]),
            Arg::Vec(Vector::V2([1.5, -2.0])),
            Arg::Vec(Vector::V3([0.1, 2.0, 3.0])),
            Arg::Vec(Vector::V4([1.0, 2.0, 3.0, 90.0])),
            Arg::Vec(Vector::Quat([0.0, 0.0, 0.1, 1.0])),
            Arg::Func(77),
        ]
    }

    #[test]
    fn game_coordinates_travel_as_singles() {
        // Three single-precision numbers in a MessagePack extension of type 3; anything finer keeps its doubles.
        let v = Arg::Vec(Vector::V3([f64::from(1234.56f32), -7.0, 30.25]));
        let bytes = pack(std::slice::from_ref(&v));
        assert_eq!((bytes.len(), &bytes[..4]), (1 + 3 + 12, &[0x91, 0xc7, 12, 3][..]));
        assert_eq!(unpack(&bytes).unwrap(), [v]);
        assert_eq!(pack(&[Arg::Vec(Vector::V3([0.1, 0.0, 0.0]))]).len(), 1 + 3 + 24);
    }

    #[test]
    fn vectors_of_the_wrong_size_or_kind_are_refused() {
        for bad in [vec![0x91, 0xc7, 12, 2], vec![0x91, 0xc7, 8, 3], vec![0x91, 0xc7, 12, 9], vec![0x91, 0xc7, 0, 3], vec![0x91, 0xc7, 16, 1]] {
            let mut b = bad.clone();
            b.extend(std::iter::repeat_n(0, bad[2] as usize));
            assert!(unpack(&b).is_err(), "{bad:?}");
        }
        assert!(unpack(&[0x91, 0xc7, 12, 3, 0, 0]).is_err(), "cut short");
    }

    #[test]
    fn functions_travel_only_in_script_events() {
        let f = Arg::Map(vec![(Arg::Str(b"cb".to_vec()), Arg::Func(0x0102_0304_0506_0708))]);
        let bytes = pack(std::slice::from_ref(&f));
        assert_eq!(&bytes[bytes.len() - 11..], [0xc7, 8, FUNC_EXT, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(unpack_event(&bytes).unwrap(), [f]);
        assert!(unpack(&bytes).is_err(), "a state value or an answer to a screenshot has no functions");
        assert!(unpack_event(&pack(&vec![Arg::Func(1); MAX_EVENT_FUNCS])).is_ok());
        assert!(unpack_event(&pack(&vec![Arg::Func(1); MAX_EVENT_FUNCS + 1])).is_err());
        for bad in [vec![0x91, 0xc7, 7, FUNC_EXT, 0, 0, 0, 0, 0, 0, 0], vec![0x91, 0xc7, 8, FUNC_EXT, 0, 0]] {
            assert!(unpack_event(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn args_round_trip() {
        let a = sample();
        assert_eq!(unpack_event(&pack(&a)).unwrap(), a);
        assert_eq!(unpack(&pack(&[])).unwrap(), Vec::<Arg>::new());
    }

    #[test]
    fn other_msgpack_encodings_decode() {
        // u8 200, i8 -100, f32 1.5, str8 "ab", bin8 [1], fixmap {1: true}
        let buf = [0x96, 0xcc, 200, 0xd0, 0x9c, 0xca, 0x3f, 0xc0, 0, 0, 0xd9, 2, b'a', b'b', 0xc4, 1, 1, 0x81, 1, 0xc3];
        assert_eq!(
            unpack(&buf).unwrap(),
            vec![
                Arg::Int(200),
                Arg::Int(-100),
                Arg::Float(1.5),
                Arg::Str(b"ab".to_vec()),
                Arg::Str(vec![1]),
                Arg::Map(vec![(Arg::Int(1), Arg::Bool(true))])
            ]
        );
    }

    #[test]
    fn hostile_payloads_are_refused() {
        // Not an array, trailing bytes, ext type, nil key, NaN key, truncated, lying counts.
        let nan = f64::NAN.to_bits().to_be_bytes();
        let mut nan_key = vec![0x91, 0x81, 0xcb];
        nan_key.extend_from_slice(&nan);
        nan_key.push(1);
        for bad in [
            vec![0x01],
            vec![0x90, 0x00],
            vec![0x91, 0xd4, 0, 0],
            vec![0x91, 0x81, 0xc0, 1],
            nan_key,
            vec![0x91, 0xda, 0, 10, b'a'],
            vec![0xdd, 0xff, 0xff, 0xff, 0xff],
            vec![0xdf, 0x7f, 0xff, 0xff, 0xff],
        ] {
            assert!(unpack(&bad).is_err(), "{bad:?}");
        }
        // Deep nesting stops at the limit without recursing further.
        // The arguments' own array is one level more.
        let mut deep = vec![0x91; MAX_ARG_DEPTH + 2];
        deep.push(0xc0);
        assert!(unpack(&deep).is_err());
        let mut ok = vec![0x91; MAX_ARG_DEPTH + 1];
        ok.push(0xc0);
        assert!(unpack(&ok).is_ok());
        // A million-deep payload fails fast too.
        assert!(unpack(&vec![0x91; 1_000_000]).is_err());
    }

    #[test]
    fn unpack_never_panics_on_truncations_flips_and_noise() {
        let good = pack(&sample());
        for cut in 0..good.len() {
            let _ = unpack_event(&good[..cut]);
        }
        let mut rng = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        for _ in 0..20_000 {
            let mut b = good.clone();
            for _ in 0..1 + next() % 4 {
                let i = (next() % b.len() as u64) as usize;
                b[i] = next() as u8;
            }
            let _ = unpack_event(&b);
            let noise: Vec<u8> = (0..next() % 64).map(|_| next() as u8).collect();
            let _ = unpack_event(&noise);
        }
    }

    #[test]
    fn split_and_reassemble() {
        let payload: Vec<u8> = (0..(EVENT_CHUNK * 3 + 7)).map(|i| i as u8).collect();
        let chunks = split("bank:deposit", &payload).unwrap();
        assert_eq!(chunks.len(), 4);
        let mut r = Reassembly::default();
        let mut done = None;
        for (i, c) in chunks.into_iter().enumerate() {
            let Event::ScriptEvent { head, data } = c else { unreachable!() };
            let got = r.push(head, data);
            if i < 3 {
                assert!(got.is_none());
            } else {
                done = got;
            }
        }
        assert_eq!(done, Some(("bank:deposit".to_string(), payload)));
        // Empty payloads are one chunk.
        let one = split("ping", &[]).unwrap();
        let Event::ScriptEvent { head, data } = one[0].clone() else { unreachable!() };
        assert_eq!(r.push(head, data), Some(("ping".into(), Vec::new())));
        assert_eq!(r.broken, 0);
    }

    #[test]
    fn split_refuses_and_reassembly_survives_nonsense() {
        assert_eq!(split("", b""), Err(SendError::BadName));
        assert_eq!(split("a\nb", b""), Err(SendError::BadName));
        assert_eq!(split(&"n".repeat(MAX_EVENT_NAME + 1), b""), Err(SendError::BadName));
        assert_eq!(split("big", &vec![0; MAX_EVENT_PAYLOAD + 1]), Err(SendError::TooLarge(MAX_EVENT_PAYLOAD + 1)));
        assert!(split("max", &vec![0; MAX_EVENT_PAYLOAD]).is_ok());

        let mut r = Reassembly::default();
        assert!(r.push(ChunkHead::More, vec![1]).is_none(), "nothing open");
        assert!(r.push(ChunkHead::First { name: "a".into(), total: 4 }, vec![1, 2]).is_none());
        assert!(r.push(ChunkHead::More, vec![3, 4, 5]).is_none(), "past the total");
        assert_eq!(r.pending(), 0);
        assert!(r.push(ChunkHead::First { name: "b".into(), total: 4 }, vec![1, 2]).is_none());
        assert_eq!(r.push(ChunkHead::First { name: "c".into(), total: 1 }, vec![9]), Some(("c".into(), vec![9])), "the open one is dropped");
        assert_eq!(r.broken, 3);
    }

    #[test]
    fn chunks_round_trip_on_the_wire_and_bad_ones_are_refused() {
        for ev in split("x", &[7; EVENT_CHUNK + 1]).unwrap() {
            let mut w = Writer::default();
            ev.encode(&mut w);
            assert_eq!(Event::decode(&mut Reader::new(&w.buf)).unwrap(), ev);
            assert!(ev.wire_len() < 700);
        }
        let first = |name: &[u8], total: u32, data: &[u8]| {
            let mut w = Writer::default();
            w.u8(33);
            w.u8(0);
            w.u8(name.len() as u8);
            w.bytes(name);
            w.u32(total);
            w.u16(data.len() as u16);
            w.bytes(data);
            w.buf
        };
        assert!(Event::decode(&mut Reader::new(&first(b"ok", 1, &[1]))).is_ok());
        for bad in [first(b"", 0, &[]), first(b"a\0", 0, &[]), first(b"a", MAX_EVENT_PAYLOAD as u32 + 1, &[]), first(b"a", 1, &[1, 2])] {
            assert!(Event::decode(&mut Reader::new(&bad)).is_err(), "{bad:?}");
        }
        let mut long = vec![33, 1];
        long.extend_from_slice(&(EVENT_CHUNK as u16 + 1).to_le_bytes());
        long.extend(vec![0; EVENT_CHUNK + 1]);
        assert!(Event::decode(&mut Reader::new(&long)).is_err());
        assert!(Event::decode(&mut Reader::new(&[33, 2, 0, 0])).is_err());
    }

    #[test]
    fn bad_latent_parts_are_refused() {
        let encode = |name: &str, total: u32, data: &[u8]| {
            let mut w = Writer::default();
            encode_latent(&mut w, 1, &LatentPart::First { name: name.into(), total }, data);
            w.buf
        };
        let ok = |b: &[u8]| decode_latent(&mut Reader::new(b)).is_ok();
        assert!(ok(&encode("a", 5, b"x")));
        assert!(!ok(&encode("", 5, b"x")));
        assert!(!ok(&encode("__sixm_internal:ambientRemove", 5, b"x")));
        assert!(!ok(&encode("a", 0, b"x")));
        assert!(!ok(&encode("a", MAX_LATENT_PAYLOAD as u32 + 1, b"x")));
        assert!(!ok(&encode("a", 5, b"")), "an empty part would hold the event open for nothing");
        let good = encode("a", 5, b"x");
        assert!((0..good.len()).all(|n| !ok(&good[..n])));
    }
}
