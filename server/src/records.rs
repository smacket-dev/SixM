//! SixM: what the server remembers of its players (docs/sixm/player-records.md): first and last visit, time played,
//! names used, and the notes, warnings, kicks and bans moderators gave them.
//!
//! A record belongs to a proven `sixm:` identifier, never to a name. It holds no address: an address is only ever kept
//! in the ban list, for a ban on it. The records are one [`KvpStore`] file beside scripts' own stores, so backups take
//! it along. Each player is one entry of it, written by [`Writer`]'s thread, so a crash in the middle of a write costs
//! at most the newest change of that player.
//!
//! With `player_records = false` nothing is read or written: a player's record lasts from their join to their leaving,
//! so that warnings and kicks work, and is then forgotten.
//!
//! A warning is shown until the player confirms it ([`Records::confirm`]), at the next visit too. The player's game is
//! asked with a runtime-owned event, one warning at a time. Only the player it was sent to can confirm it.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};

use revived_net::proto::netevent::MIN_WARNING_READ_S;
use sixm_lua::kvp::KvpStore;
use sixm_lua::{KvpLimits, KvpValue, ScriptValue};

use crate::admin::{clean_to, parse_identifier, span, Ban, Request, MAX_REASON};
use crate::health::json_str;
use crate::kvp_writer::Writer;

/// The store's name (a resource's can't hold a `/`), and its file in the key-value stores' folder.
const STORE: &str = "sixm/players";
pub const FILE: &str = "sixm%2Fplayers.kvp";
/// Most players remembered, and most bytes of them. Past either, those who weren't here the longest and have no history
/// are forgotten first.
pub const MAX_PLAYERS: usize = 100_000;
const MAX_BYTES: usize = 14 * 1024 * 1024;
const LIMITS: KvpLimits = KvpLimits { key: 64, value: 512 * 1024, total: 16 * 1024 * 1024, entries: MAX_PLAYERS + 1024, finds: 0, folder: None, wait_for_disk: true };
/// Of a stored player; another one is left alone.
const VERSION: u8 = 1;
/// Names kept of one player, the newest.
pub const MAX_NAMES: usize = 20;
/// Notes, warnings, kicks and bans kept of one player.
pub const MAX_ACTIONS: usize = 200;
/// Longest note, in bytes.
pub const MAX_NOTE: usize = 500;
/// Longest name of who did it, in bytes: as in the ban list, which [`Records::lifted`] compares it with.
const MAX_BY: usize = MAX_REASON;
/// Players a search returns at most.
pub const MAX_FOUND: usize = 200;
/// Time played is stored this often, and when the player leaves.
const PLAY_EVERY_S: u64 = 300;
/// How often records past their time are looked for.
const SWEEP_EVERY_S: u64 = 3600;
/// How long after a start or a clock change the first look for old records is.
const SETTLE_S: u64 = 600;
/// A warning that isn't confirmed is sent again this often: the player's game may have restarted.
const REMIND_S: u64 = 30;

/// The console, the dashboard and the script runtime share one.
pub type Shared = Arc<Mutex<Records>>;

/// Config keys `player_records` and `player_records_days`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub on: bool,
    /// A player's record goes this many days after their last visit; 0: never.
    pub days: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { on: true, days: 365 }
    }
}

/// The key hash in a `sixm:` identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Who([u8; 20]);

impl Who {
    /// From `sixm:` (or `license:`) and 40 hex digits.
    pub fn parse(identifier: &str) -> Option<Self> {
        let id = parse_identifier(identifier).ok()?;
        let hex = id.strip_prefix("sixm:")?;
        let mut b = [0; 20];
        for (i, v) in b.iter_mut().enumerate() {
            *v = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Self(b))
    }

    fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl std::fmt::Display for Who {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "sixm:{}", self.hex())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Note,
    Warn,
    Kick,
    Ban,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Note, Self::Warn, Self::Kick, Self::Ban];

    pub fn name(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Warn => "warn",
            Self::Kick => "kick",
            Self::Ban => "ban",
        }
    }
}

/// One entry of a player's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    /// Such as `W-7K3F9Q`.
    pub id: String,
    pub kind: Kind,
    /// Unix seconds, as all times here.
    pub at: u64,
    pub by: String,
    pub reason: String,
    /// When a ban ends; `None`: never.
    pub until: Option<u64>,
    /// The ban is on the player's address. Which one only the ban list says.
    pub address: bool,
    /// When and by whom it was undone.
    pub undone: Option<(u64, String)>,
    /// When the player confirmed a warning.
    pub seen: Option<u64>,
}

impl Action {
    fn waits(&self) -> bool {
        self.kind == Kind::Warn && self.seen.is_none() && self.undone.is_none()
    }

    /// Who did it, as the player hears it: `Mo`, not `Mo (dashboard)`; nobody for the server itself.
    fn told_by(&self) -> String {
        match self.by.as_str() {
            "console" | "remote console" | "anticheat" => String::new(),
            by if by.starts_with("resource ") => String::new(),
            by => by.rsplit_once(" (").filter(|(_, how)| how.ends_with(')')).map_or(by, |(name, _)| name).to_string(),
        }
    }

    /// A ban that keeps the player out at `now`.
    pub fn in_force(&self, now: u64) -> bool {
        self.kind == Kind::Ban && self.undone.is_none() && self.until.is_none_or(|u| now < u)
    }

    /// `ban` is the one on an address that this entry is about.
    pub fn is_address_ban(&self, ban: &Ban) -> bool {
        self.address && ban.identifier.starts_with("ip:") && (self.at, self.until, &self.by, &self.reason) == (ban.at, ban.until, &ban.by, &ban.reason)
    }

    /// `confirmed`, `not confirmed yet`, `ends in 2 d 3 h`, `undone by kim`; empty when there is nothing to say.
    pub fn state(&self, now: u64) -> String {
        match (&self.undone, self.kind) {
            (Some((_, by)), _) => format!("undone by {by}"),
            (_, Kind::Warn) if self.seen.is_some() => "confirmed".into(),
            (_, Kind::Warn) => "not confirmed yet".into(),
            (_, Kind::Ban) if !self.in_force(now) => "over".into(),
            (_, Kind::Ban) => self.until.map_or_else(|| "permanent".into(), |u| format!("ends in {}", span(u.saturating_sub(now)))),
            _ => String::new(),
        }
    }

    fn json(&self, now: u64) -> String {
        let undone = self.undone.as_ref().map_or("null".into(), |(at, by)| format!("{{\"at\":{at},\"by\":{}}}", json_str(by)));
        let num = |n: Option<u64>| n.map_or("null".into(), |n| n.to_string());
        format!(
            "{{\"id\":{},\"type\":{},\"at\":{},\"by\":{},\"reason\":{},\"until\":{},\"address\":{},\"undone\":{undone},\"confirmed\":{},\"state\":{}}}",
            json_str(&self.id),
            json_str(self.kind.name()),
            self.at,
            json_str(&self.by),
            json_str(&self.reason),
            num(self.until),
            self.address,
            num(self.seen),
            json_str(&self.state(now))
        )
    }
}

/// One player.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Player {
    pub first: u64,
    pub last: u64,
    /// Seconds.
    pub played: u64,
    pub visits: u32,
    /// The newest last.
    pub names: Vec<String>,
    /// The newest last.
    pub actions: Vec<Action>,
}

impl Player {
    pub fn name(&self) -> &str {
        self.names.last().map_or("", String::as_str)
    }

    /// How many of `kind` weren't undone.
    pub fn count(&self, kind: Kind) -> usize {
        self.actions.iter().filter(|a| a.kind == kind && a.undone.is_none()).count()
    }

    /// Version, first, last and played u64, visits u32, the names (count u8, each a u16 length and its bytes) and the
    /// actions (count u16): id, kind u8, at u64, by, reason, flags u8 (1 until, 2 undone, 4 seen, 8 address) and
    /// what the flags name.
    fn encode(&self) -> Vec<u8> {
        fn text(b: &mut Vec<u8>, s: &str) {
            b.extend((s.len() as u16).to_le_bytes());
            b.extend(s.as_bytes());
        }
        let mut b = vec![VERSION];
        [self.first, self.last, self.played].iter().for_each(|v| b.extend(v.to_le_bytes()));
        b.extend(self.visits.to_le_bytes());
        b.push(self.names.len() as u8);
        self.names.iter().for_each(|n| text(&mut b, n));
        b.extend((self.actions.len() as u16).to_le_bytes());
        for a in &self.actions {
            text(&mut b, &a.id);
            b.push(a.kind as u8);
            b.extend(a.at.to_le_bytes());
            text(&mut b, &a.by);
            text(&mut b, &a.reason);
            b.push(u8::from(a.until.is_some()) | u8::from(a.undone.is_some()) << 1 | u8::from(a.seen.is_some()) << 2 | u8::from(a.address) << 3);
            a.until.iter().for_each(|v| b.extend(v.to_le_bytes()));
            if let Some((at, by)) = &a.undone {
                b.extend(at.to_le_bytes());
                text(&mut b, by);
            }
            a.seen.iter().for_each(|v| b.extend(v.to_le_bytes()));
        }
        b
    }

    fn decode(b: &[u8]) -> Option<Self> {
        struct Read<'a>(&'a [u8]);
        impl<'a> Read<'a> {
            fn take(&mut self, n: usize) -> Option<&'a [u8]> {
                let (a, b) = self.0.split_at_checked(n)?;
                self.0 = b;
                Some(a)
            }
            fn u8(&mut self) -> Option<u8> {
                Some(self.take(1)?[0])
            }
            fn u16(&mut self) -> Option<u16> {
                Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
            }
            fn u64(&mut self) -> Option<u64> {
                Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
            }
            fn text(&mut self) -> Option<String> {
                let n = self.u16()?;
                Some(std::str::from_utf8(self.take(n.into())?).ok()?.to_owned())
            }
        }
        let mut r = Read(b);
        if r.u8()? != VERSION {
            return None;
        }
        let (first, last, played) = (r.u64()?, r.u64()?, r.u64()?);
        let visits = u32::from_le_bytes(r.take(4)?.try_into().ok()?);
        let names = (0..r.u8()?).map(|_| r.text()).collect::<Option<_>>()?;
        let mut actions = Vec::new();
        for _ in 0..r.u16()? {
            let (id, kind, at, by, reason) = (r.text()?, *Kind::ALL.get(usize::from(r.u8()?))?, r.u64()?, r.text()?, r.text()?);
            let flags = r.u8()?;
            let until = if flags & 1 != 0 { Some(r.u64()?) } else { None };
            let undone = if flags & 2 != 0 { Some((r.u64()?, r.text()?)) } else { None };
            let seen = if flags & 4 != 0 { Some(r.u64()?) } else { None };
            actions.push(Action { id, kind, at, by, reason, until, address: flags & 8 != 0, undone, seen });
        }
        r.0.is_empty().then_some(Self { first, last, played, visits, names, actions })
    }
}

struct Entry {
    player: Player,
    /// The names in lower case, for the search.
    search: String,
    /// Bytes it takes in the store.
    size: usize,
    /// The store has it.
    stored: bool,
}

struct Online {
    who: Who,
    /// The warning the player's game shows, and when it was first and last sent.
    shown: Option<(String, u64, u64)>,
    /// Seconds played that aren't stored yet.
    unsaved: u64,
}

/// What the player's game is to be told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tell {
    /// Show this warning until it is confirmed. `by` is empty when it was the server itself.
    Warning { id: u8, action: String, by: String, reason: String },
    /// Take it away: it was undone.
    Gone { id: u8, action: String },
}

/// A player as a list shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub who: Who,
    /// The server ID of one who is here.
    pub online: Option<u8>,
    pub name: String,
    pub last: u64,
    pub played: u64,
    /// Notes, warnings, kicks and bans that weren't undone.
    pub counts: [usize; 4],
    pub banned: bool,
}

/// Every player's record.
pub struct Records {
    settings: Settings,
    players: HashMap<Who, Entry>,
    /// Whose each action is.
    actions: HashMap<String, Who>,
    /// What a later version of the server stored: it stays, and takes its room.
    foreign: HashMap<Vec<u8>, usize>,
    bytes: usize,
    online: BTreeMap<u8, Online>,
    /// For scripts: event name and its one argument.
    events: Vec<(&'static str, ScriptValue)>,
    log: Vec<String>,
    next_sweep: u64,
    ticked: u64,
    told_full: bool,
    /// Something changed that a player's game may have to hear of.
    tell: bool,
    clock: Box<dyn Fn() -> u64 + Send>,
    /// `None`: nothing is stored.
    writer: Option<Writer>,
}

impl Default for Records {
    /// Stores nothing, as with `player_records = false`.
    fn default() -> Self {
        Self {
            settings: Settings { on: false, days: 0 },
            players: HashMap::new(),
            actions: HashMap::new(),
            foreign: HashMap::new(),
            bytes: 0,
            online: BTreeMap::new(),
            events: Vec::new(),
            log: Vec::new(),
            next_sweep: 0,
            ticked: 0,
            told_full: false,
            tell: false,
            clock: Box::new(crate::admin::system_clock),
            writer: None,
        }
    }
}

impl std::fmt::Debug for Records {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Records").field("settings", &self.settings).field("players", &self.players.len()).field("online", &self.online.len()).finish()
    }
}

impl Records {
    /// What is stored in `dir`, and lines for the log. A file that can't be opened at all is left as it is, and nothing
    /// is stored until the server starts again.
    pub fn open(dir: &Path, settings: Settings) -> (Self, Vec<String>) {
        let mut me = Self { settings, ..Self::default() };
        let path = dir.join(FILE);
        if !settings.on {
            let mut log = vec!["player records: off (player_records = false)".to_string()];
            if path.exists() {
                log.push(format!("player records: {} still holds earlier ones; delete it if you don't want to keep them", path.display()));
            }
            return (me, log);
        }
        let mut log = Vec::new();
        let store = match KvpStore::open_salvaged(dir, STORE, LIMITS) {
            Ok((store, damage)) => {
                log.extend(damage.map(|d| format!("player records: {d}")));
                store
            }
            Err(e) => {
                me.settings.on = false;
                log.push(format!("player records: WARNING: can't open {}: {e}. None are read or stored", path.display()));
                return (me, log);
            }
        };
        let mut at: Option<Vec<u8>> = None;
        while let Some(key) = store.next_key(b"", at.as_deref()).map(<[u8]>::to_vec) {
            let value = store.get(&key);
            let read = match (<[u8; 20]>::try_from(&key[..]), value) {
                (Ok(who), Some(KvpValue::Str(b))) => Player::decode(b).map(|p| (Who(who), p, b.len())),
                _ => None,
            };
            let size = entry_size(key.len(), value.map_or(0, KvpValue::len));
            me.bytes += size;
            match read {
                Some((who, player, _)) => {
                    me.actions.extend(player.actions.iter().map(|a| (a.id.clone(), who)));
                    me.players.insert(who, Entry { search: search_text(&player), player, size, stored: true });
                }
                None => {
                    me.foreign.insert(key.clone(), size);
                }
            }
            at = Some(key);
        }
        if !me.foreign.is_empty() {
            log.push(format!("player records: {} can't be read by this version of the server; they stay in the file", me.foreign.len()));
        }
        let kept = if settings.days == 0 { "kept until deleted".to_string() } else { format!("kept for {} days after the last visit", settings.days) };
        log.push(format!("player records: {} in {}, {kept}", me.players.len(), path.display()));
        me.writer = Some(Writer::start(dir, STORE, LIMITS, "player records", store));
        (me, log)
    }

    /// Replaces the clock (Unix seconds), for tests.
    pub fn with_clock(mut self, clock: impl Fn() -> u64 + Send + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    pub fn shared(self) -> Shared {
        Arc::new(Mutex::new(self))
    }

    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    /// Whether they outlast a player's visit.
    pub fn on(&self) -> bool {
        self.settings.on
    }

    pub fn settings(&self) -> Settings {
        self.settings
    }

    pub fn len(&self) -> usize {
        self.players.len()
    }

    pub fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    /// Player `id` is in, with these proven identifiers.
    pub fn joined(&mut self, id: u8, name: &str, identifiers: &[String]) {
        let Some(who) = identifiers.iter().find_map(|i| i.strip_prefix("sixm:").and(Who::parse(i))) else { return };
        if self.online.get(&id).is_some_and(|o| o.who != who) {
            self.left(id);
        }
        let now = self.now();
        let e = self.players.entry(who).or_insert_with(|| Entry { player: Player { first: now, ..Player::default() }, search: String::new(), size: 0, stored: false });
        let p = &mut e.player;
        p.last = now;
        p.visits = p.visits.saturating_add(1);
        if p.name() != name && !name.is_empty() {
            p.names.retain(|n| n != name);
            p.names.push(name.to_string());
            if p.names.len() > MAX_NAMES {
                p.names.remove(0);
            }
            e.search = search_text(&e.player);
        }
        self.online.insert(id, Online { who, shown: None, unsaved: 0 });
        self.tell = true;
        self.save(who);
    }

    pub fn left(&mut self, id: u8) {
        self.play(id);
        let Some(o) = self.online.remove(&id) else { return };
        if self.settings.on {
            self.save(o.who);
        } else if self.online_id(o.who).is_none() {
            self.remove(o.who);
        }
    }

    /// Adds what player `id` has played since the last time.
    fn play(&mut self, id: u8) {
        let now = self.now();
        let Some(o) = self.online.get_mut(&id) else { return };
        if let Some(e) = self.players.get_mut(&o.who) {
            e.player.played += std::mem::take(&mut o.unsaved);
            e.player.last = now;
        }
    }

    /// The server ID of a player who is here.
    pub fn online_id(&self, who: Who) -> Option<u8> {
        self.online.iter().find(|(_, o)| o.who == who).map(|(id, _)| *id)
    }

    pub fn who(&self, id: u8) -> Option<Who> {
        self.online.get(&id).map(|o| o.who)
    }

    pub fn get(&self, who: Who) -> Option<&Player> {
        self.players.get(&who).map(|e| &e.player)
    }

    /// Whose action `id` is.
    pub fn of_action(&self, id: &str) -> Option<(Who, &Action)> {
        let id = id.trim().to_ascii_uppercase();
        let who = *self.actions.get(&id)?;
        self.get(who)?.actions.iter().find(|a| a.id == id).map(|a| (who, a))
    }

    /// Players by a part of any name they used, the start of their identifier (4 digits or more), or an action's id.
    /// Those who are here come first, then the last to have been. Returns how many there are, and the first `limit`.
    pub fn find(&self, query: &str, limit: usize) -> (usize, Vec<Found>) {
        let q = query.trim().to_lowercase();
        if let Some((who, _)) = self.of_action(&q) {
            return (1, self.found(who).into_iter().collect());
        }
        let limit = limit.min(MAX_FOUND);
        // Menus ask often about those who are here: without a look at everyone else.
        if q.is_empty() && (1..=self.online.len()).contains(&limit) {
            let mut here: Vec<Found> = self.online.values().filter_map(|o| self.found(o.who)).collect();
            here.sort_by_key(|f| std::cmp::Reverse((f.last, f.who)));
            here.truncate(limit);
            return (self.players.len(), here);
        }
        let bare = q.strip_prefix("sixm:").or_else(|| q.strip_prefix("license:"));
        let hex = Some(bare.unwrap_or(&q)).filter(|h| (4..=40).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()));
        // The whole bytes of what was typed; the digits after them are compared as text.
        let start: Option<Vec<u8>> = hex.map(|h| (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).ok()).collect());
        let by_id = |who: &Who| match (&start, hex) {
            (Some(s), Some(h)) => who.0.starts_with(s) && (h.len() % 2 == 0 || who.hex().starts_with(h)),
            _ => false,
        };
        let here: std::collections::BTreeSet<Who> = self.online.values().map(|o| o.who).collect();
        let mut hits: Vec<(bool, u64, Who)> = self
            .players
            .iter()
            .filter(|(who, e)| q.is_empty() || (bare.is_none() && e.search.contains(&q)) || by_id(who))
            .map(|(who, e)| (here.contains(who), e.player.last, *who))
            .collect();
        let total = hits.len();
        let newest = |a: &(bool, u64, Who), b: &(bool, u64, Who)| b.cmp(a);
        if total > limit && limit > 0 {
            hits.select_nth_unstable_by(limit - 1, newest);
        }
        hits.truncate(limit);
        hits.sort_unstable_by(newest);
        (total, hits.into_iter().filter_map(|(_, _, who)| self.found(who)).collect())
    }

    fn found(&self, who: Who) -> Option<Found> {
        let p = self.get(who)?;
        let now = self.now();
        Some(Found {
            who,
            online: self.online_id(who),
            name: p.name().to_string(),
            last: p.last,
            played: p.played,
            counts: Kind::ALL.map(|k| p.count(k)),
            banned: p.actions.iter().any(|a| a.in_force(now)),
        })
    }

    /// Adds to a player's history. `None`: there is no record of them.
    fn add(&mut self, who: Who, kind: Kind, by: &str, reason: &str, until: Option<u64>, address: bool) -> Option<String> {
        let now = self.now();
        let id = self.fresh_id(kind);
        let e = self.players.get_mut(&who)?;
        let longest = if kind == Kind::Note { MAX_NOTE } else { MAX_REASON };
        let a = Action { id: id.clone(), kind, at: now, by: clean_to(by, MAX_BY), reason: clean_to(reason, longest), until, address, undone: None, seen: None };
        if e.player.actions.len() >= MAX_ACTIONS {
            // The oldest that isn't still to be confirmed or served.
            let i = e.player.actions.iter().position(|a| !a.waits() && !a.in_force(now)).unwrap_or(0);
            self.actions.remove(&e.player.actions.remove(i).id);
        }
        e.player.actions.push(a);
        self.actions.insert(id.clone(), who);
        self.tell = true;
        self.save(who);
        Some(id)
    }

    fn fresh_id(&self, kind: Kind) -> String {
        loop {
            let id = format!("{}-{}", &kind.name()[..1].to_uppercase(), random_code(6));
            if !self.actions.contains_key(&id) {
                return id;
            }
        }
    }

    pub fn note(&mut self, who: Who, by: &str, text: &str) -> Option<String> {
        self.add(who, Kind::Note, by, text, None, false)
    }

    pub fn warn(&mut self, who: Who, by: &str, reason: &str) -> Option<String> {
        let id = self.add(who, Kind::Warn, by, reason, None, false)?;
        let mut f = vec![("author", text(by)), ("reason", text(reason)), ("actionId", text(&id))];
        f.extend(self.target(who));
        self.event("txAdmin:events:playerWarned", f);
        Some(id)
    }

    /// Player `id` was kicked; `message` is what they are told.
    pub fn kicked(&mut self, id: u8, by: &str, reason: &str, message: &str) -> Option<String> {
        let who = self.who(id);
        self.event("txAdmin:events:playerKicked", vec![("target", ScriptValue::Int(id.into())), ("author", text(by)), ("reason", text(reason)), ("dropMessage", text(message))]);
        self.add(who?, Kind::Kick, by, reason, None, false)
    }

    /// `ban` keeps the player out, by identifier or address; `input` is its length as it was typed.
    pub fn banned(&mut self, who: Who, ban: &Ban, input: &str, message: &str) -> Option<String> {
        let id = self.add(who, Kind::Ban, &ban.by, &ban.reason, ban.until, ban.identifier.starts_with("ip:"))?;
        // The two clocks may be a second apart, and `lifted` finds it by this.
        if let Some(a) = self.players.get_mut(&who).and_then(|e| e.player.actions.last_mut()) {
            a.at = ban.at;
        }
        self.save(who);
        let mut f = vec![
            ("author", text(&ban.by)),
            ("reason", text(&ban.reason)),
            ("actionId", text(&id)),
            ("expiration", ban.until.map_or(ScriptValue::Bool(false), |u| ScriptValue::Int(u as i64))),
            ("durationInput", text(input)),
            ("durationTranslated", ban.until.map_or(ScriptValue::Nil, |u| text(&span(u.saturating_sub(ban.at))))),
            ("targetHwids", list([])),
            ("kickMessage", text(message)),
        ];
        f.extend(self.target(who));
        self.event("txAdmin:events:playerBanned", f);
        Some(id)
    }

    /// `ban` is no longer in the ban list. `tell`: scripts hear of it.
    pub fn lifted(&mut self, ban: &Ban, by: &str, tell: bool) {
        let now = self.now();
        let one = Who::parse(&ban.identifier);
        let its = |a: &&Action| a.in_force(now) && if one.is_some() { !a.address } else { a.is_address_ban(ban) };
        let of = |who: Who, p: &Player| p.actions.iter().filter(its).map(|a| (who, a.id.clone())).collect::<Vec<_>>();
        let found: Vec<(Who, String)> = match one {
            Some(who) => self.get(who).map(|p| of(who, p)).unwrap_or_default(),
            None => self.players.iter().flat_map(|(who, e)| of(*who, &e.player)).collect(),
        };
        for (who, id) in found {
            self.set_undone(who, &id, by, tell);
        }
    }

    /// Takes an action back. What a ban did to the ban list is the caller's to undo.
    pub fn undo(&mut self, action: &str, by: &str) -> Result<(Who, Action), String> {
        let (who, a) = self.of_action(action).ok_or_else(|| format!("there is no action {action}"))?;
        if let Some((_, by)) = &a.undone {
            return Err(format!("{} was already undone by {by}", a.id));
        }
        let a = a.clone();
        self.set_undone(who, &a.id, by, true);
        Ok((who, a))
    }

    fn set_undone(&mut self, who: Who, id: &str, by: &str, tell: bool) {
        let now = self.now();
        let Some(a) = self.players.get_mut(&who).and_then(|e| e.player.actions.iter_mut().find(|a| a.id == id)) else { return };
        a.undone = Some((now, clean_to(by, MAX_BY)));
        let a = a.clone();
        self.tell = true;
        self.save(who);
        if tell {
            let name = self.get(who).map_or(ScriptValue::Bool(false), |p| text(p.name()));
            self.event(
                "txAdmin:events:actionRevoked",
                vec![
                    ("actionId", text(&a.id)),
                    ("actionType", text(a.kind.name())),
                    ("actionReason", text(&a.reason)),
                    ("actionAuthor", text(&a.by)),
                    ("playerName", name),
                    ("playerIds", ids(who)),
                    ("playerHwids", list([])),
                    ("revokedBy", text(by)),
                ],
            );
        }
    }

    /// Forgets a player who asked for it or whose time is over. One who is here starts anew. False: there was no record.
    pub fn delete(&mut self, who: Who) -> bool {
        let name = self.get(who).map_or(String::new(), |p| p.name().to_string());
        let there = self.remove(who);
        if let Some(w) = self.writer.as_ref().filter(|_| there) {
            w.erase();
        }
        if let Some(id) = self.online_id(who) {
            // The game still shows a warning of the old record: `tick` takes it away.
            let shown = self.online.remove(&id).and_then(|o| o.shown);
            self.joined(id, &name, &[who.to_string()]);
            self.online.get_mut(&id).expect("joined").shown = shown;
        }
        there
    }

    fn remove(&mut self, who: Who) -> bool {
        let Some(e) = self.players.remove(&who) else { return false };
        for a in &e.player.actions {
            self.actions.remove(&a.id);
        }
        self.bytes -= e.size;
        if let Some(w) = &self.writer {
            w.put(who.0.to_vec(), None);
        }
        true
    }

    /// Everything known of a player, as a JSON object.
    pub fn json(&self, who: Who) -> Option<String> {
        let p = self.get(who)?;
        let now = self.now();
        let list = |v: Vec<String>| v.join(",");
        Some(format!(
            "{{\"identifier\":{},\"online\":{},\"name\":{},\"names\":[{}],\"first_visit\":{},\"last_visit\":{},\"visits\":{},\"played_seconds\":{},\"history\":[{}]}}",
            json_str(&who.to_string()),
            self.online_id(who).map_or("null".into(), |i| i.to_string()),
            json_str(p.name()),
            list(p.names.iter().map(|n| json_str(n)).collect()),
            p.first,
            p.last,
            p.visits,
            p.played + self.online.values().find(|o| o.who == who).map_or(0, |o| o.unsaved),
            list(p.actions.iter().map(|a| a.json(now)).collect())
        ))
    }

    /// The same for scripts, which know the names FiveM scripts would use.
    pub fn script_value(&self, who: Who) -> Option<ScriptValue> {
        let p = self.get(who)?;
        let now = self.now();
        let actions = p.actions.iter().map(|a| {
            table(vec![
                ("id", text(&a.id)),
                ("type", text(a.kind.name())),
                ("timestamp", ScriptValue::Int(a.at as i64)),
                ("author", text(&a.by)),
                ("reason", text(&a.reason)),
                ("expiration", if a.kind == Kind::Ban { a.until.map_or(ScriptValue::Bool(false), |u| ScriptValue::Int(u as i64)) } else { ScriptValue::Nil }),
                ("confirmed", if a.kind == Kind::Warn { ScriptValue::Bool(a.seen.is_some()) } else { ScriptValue::Nil }),
                ("revoked", ScriptValue::Bool(a.undone.is_some())),
                ("revokedBy", a.undone.as_ref().map_or(ScriptValue::Nil, |(_, by)| text(by))),
                ("state", text(&a.state(now))),
            ])
        });
        let ScriptValue::Table(mut t) = self.found_value(&self.found(who)?) else { return None };
        t.push((text("names"), list(p.names.iter().map(|n| text(n)))));
        t.push((text("firstVisit"), ScriptValue::Int(p.first as i64)));
        t.push((text("visits"), ScriptValue::Int(p.visits.into())));
        t.push((text("actions"), list(actions)));
        Some(ScriptValue::Table(t))
    }

    pub fn found_value(&self, f: &Found) -> ScriptValue {
        let n = |v: usize| ScriptValue::Int(v as i64);
        table(vec![
            ("identifier", text(&f.who.to_string())),
            ("name", text(&f.name)),
            ("source", f.online.map_or(ScriptValue::Nil, |i| ScriptValue::Int(i.into()))),
            ("lastVisit", ScriptValue::Int(f.last as i64)),
            ("playTime", ScriptValue::Int(f.played as i64)),
            ("notes", n(f.counts[0])),
            ("warnings", n(f.counts[1])),
            ("kicks", n(f.counts[2])),
            ("bans", n(f.counts[3])),
            ("banned", ScriptValue::Bool(f.banned)),
        ])
    }

    /// Player `id` says they read warning `action`. Refused unless it is the one their game was sent, and long enough
    /// ago for the hold that confirms it.
    pub fn confirm(&mut self, id: u8, action: &str) -> Result<(), &'static str> {
        let now = self.now();
        let o = self.online.get_mut(&id).ok_or("they aren't here")?;
        let Some((_, first, _)) = o.shown.as_ref().filter(|(a, ..)| a == action) else { return Err("it wasn't shown to them") };
        if now.saturating_sub(*first) < MIN_WARNING_READ_S {
            return Err("it came before anyone could read it");
        }
        o.shown = None;
        let who = o.who;
        if let Some(a) = self.players.get_mut(&who).and_then(|e| e.player.actions.iter_mut().find(|a| a.id == action)) {
            a.seen = Some(now);
        }
        self.tell = true;
        self.save(who);
        Ok(())
    }

    /// Once a tick: time played, records past their time, and what players' games are to be told.
    pub fn tick(&mut self) -> Vec<Tell> {
        let now = self.now();
        if now == self.ticked && !self.tell {
            return Vec::new();
        }
        // A clock that was set, or a server that was asleep, is no time played.
        let passed = now.saturating_sub(std::mem::replace(&mut self.ticked, now));
        let mut due = Vec::new();
        for (id, o) in &mut self.online {
            o.unsaved += if passed <= 60 { passed } else { 0 };
            if o.unsaved >= PLAY_EVERY_S {
                due.push((*id, o.who));
            }
        }
        for (id, who) in due {
            self.play(id);
            self.save(who);
        }
        // Not with a clock that just jumped or a server that just started: a wrong one is usually set right soon.
        if passed > 60 {
            self.next_sweep = now + SETTLE_S;
        }
        self.next_sweep = self.next_sweep.min(now + SWEEP_EVERY_S);
        if now >= self.next_sweep {
            self.next_sweep = now + SWEEP_EVERY_S;
            self.sweep(now);
        }
        self.tell = false;
        let mut out = Vec::new();
        for (&id, o) in &mut self.online {
            let next = self.players.get(&o.who).and_then(|e| e.player.actions.iter().find(|a| a.waits()));
            if let Some((shown, ..)) = &o.shown {
                if next.is_none_or(|a| a.id != *shown) {
                    out.push(Tell::Gone { id, action: shown.clone() });
                    o.shown = None;
                }
            }
            let Some(a) = next else { continue };
            match &mut o.shown {
                Some((_, _, last)) if now.saturating_sub(*last) < REMIND_S => continue,
                Some((_, _, last)) => *last = now,
                none => *none = Some((a.id.clone(), now, now)),
            }
            out.push(Tell::Warning { id, action: a.id.clone(), by: a.told_by(), reason: a.reason.clone() });
        }
        out
    }

    /// Forgets players whose last visit is too long ago. One who is still banned stays until that ends.
    fn sweep(&mut self, now: u64) {
        if self.settings.days == 0 || !self.settings.on {
            return;
        }
        let before = now.saturating_sub(u64::from(self.settings.days) * 86_400);
        let old: Vec<Who> = self.players.iter().filter(|(_, e)| e.player.last < before && !e.player.actions.iter().any(|a| a.in_force(now))).map(|(w, _)| *w).collect();
        let n = old.into_iter().filter(|w| self.online_id(*w).is_none() && self.remove(*w)).count();
        if n > 0 {
            self.log.push(format!("player records: {n} deleted, {} days after the last visit", self.settings.days));
            if let Some(w) = &self.writer {
                w.erase();
            }
        }
    }

    fn save(&mut self, who: Who) {
        if !self.settings.on {
            return;
        }
        let Some(e) = self.players.get_mut(&who) else { return };
        let bytes = e.player.encode();
        let size = entry_size(who.0.len(), bytes.len());
        self.bytes = self.bytes - std::mem::replace(&mut e.size, size) + size;
        let stored = e.stored;
        while self.bytes > MAX_BYTES || self.players.len() + self.foreign.len() > MAX_PLAYERS {
            let here = |w: &Who| self.online.values().any(|o| o.who == *w);
            let oldest = self.players.iter().filter(|(w, e)| **w != who && e.player.actions.is_empty() && !here(w)).min_by_key(|(_, e)| e.player.last).map(|(w, _)| *w);
            if !std::mem::replace(&mut self.told_full, true) {
                self.log.push(match oldest {
                    Some(_) => format!("player records: full ({}): the players without a history who weren't here the longest are forgotten", self.players.len()),
                    None => "player records: WARNING: full, and every player has a history: players who are new are lost when the server stops. Delete some, or keep them for fewer days (player_records_days)".into(),
                });
            }
            match oldest {
                Some(w) => self.remove(w),
                // Those already in the file still are kept up to date: the store takes more than MAX_BYTES.
                None if stored => break,
                None => return,
            };
        }
        if let Some(e) = self.players.get_mut(&who) {
            e.stored = true;
        }
        if let Some(w) = &self.writer {
            w.put(who.0.to_vec(), Some(bytes));
        }
    }

    /// A player asked for a place on the allowlist (`requested`), or `by` gave the answer (`approved`, `denied`).
    pub fn request_event(&mut self, what: &str, r: &Request, by: Option<&str>) {
        let by = by.map_or(ScriptValue::Nil, text);
        self.event(
            "txAdmin:events:whitelistRequest",
            vec![("action", text(what)), ("playerName", text(&r.name)), ("requestId", text(&r.code)), ("license", text(&r.identifier.replacen("sixm:", "license:", 1))), ("adminName", by.clone())],
        );
        if let (Some(who), "approved", ScriptValue::Str(b)) = (Who::parse(&r.identifier), what, by) {
            self.allowlisted_as(who, &r.name, true, &String::from_utf8_lossy(&b));
        }
    }

    /// `by` put the player on the allowlist or took them off it.
    pub fn allowlisted(&mut self, who: Who, added: bool, by: &str) {
        let name = self.get(who).map_or(String::new(), |p| p.name().to_string());
        self.allowlisted_as(who, &name, added, by);
    }

    fn allowlisted_as(&mut self, who: Who, name: &str, added: bool, by: &str) {
        let f = vec![("action", text(if added { "added" } else { "removed" })), ("license", text(&format!("license:{}", who.hex()))), ("playerName", text(name)), ("adminName", text(by))];
        self.event("txAdmin:events:whitelistPlayer", f);
    }

    fn target(&self, who: Who) -> Vec<(&'static str, ScriptValue)> {
        vec![
            ("targetNetId", self.online_id(who).map_or(ScriptValue::Nil, |i| ScriptValue::Int(i.into()))),
            ("targetIds", ids(who)),
            ("targetName", text(self.get(who).map_or("", Player::name))),
        ]
    }

    /// For scripts' handlers: `fields` as the one table an event brings.
    pub(crate) fn event(&mut self, name: &'static str, fields: Vec<(&'static str, ScriptValue)>) {
        // Without a script runtime nobody takes them.
        if self.events.len() < 1000 {
            self.events.push((name, table(fields)));
        }
    }

    pub fn take_events(&mut self) -> Vec<(&'static str, ScriptValue)> {
        std::mem::take(&mut self.events)
    }

    pub fn take_log(&mut self) -> Vec<String> {
        let mut out = std::mem::take(&mut self.log);
        if let Some(w) = &self.writer {
            out.append(&mut w.take_log());
        }
        out
    }

    /// Waits until everything so far is on the disk (or a write failed).
    pub fn wait_written(&self) {
        if let Some(w) = &self.writer {
            w.wait_written();
        }
    }

    /// Everyone leaves, what is left is written, and nothing is stored after that. Returns lines for the log.
    pub fn finish(&mut self) -> Vec<String> {
        for id in self.online.keys().copied().collect::<Vec<_>>() {
            self.left(id);
        }
        if let Some(w) = &mut self.writer {
            w.stop();
        }
        let out = self.take_log();
        self.writer = None;
        out
    }
}

fn entry_size(key: usize, value: usize) -> usize {
    12 + key + value
}

fn search_text(p: &Player) -> String {
    p.names.iter().map(|n| n.to_lowercase()).collect::<Vec<_>>().join("\n")
}

/// `n` letters and digits that can't be mistaken for each other.
pub(crate) fn random_code(n: usize) -> String {
    const LETTERS: &[u8; 31] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).expect("the system gives random bytes");
    b.iter().map(|b| char::from(LETTERS[usize::from(*b) % LETTERS.len()])).collect()
}

pub(crate) fn text(s: &str) -> ScriptValue {
    ScriptValue::Str(s.as_bytes().to_vec())
}

pub(crate) fn list(items: impl IntoIterator<Item = ScriptValue>) -> ScriptValue {
    ScriptValue::Table(items.into_iter().enumerate().map(|(i, v)| (ScriptValue::Int(i as i64 + 1), v)).collect())
}

pub(crate) fn table(fields: Vec<(&'static str, ScriptValue)>) -> ScriptValue {
    ScriptValue::Table(fields.into_iter().filter(|(_, v)| !matches!(v, ScriptValue::Nil)).map(|(k, v)| (text(k), v)).collect())
}

/// `sixm:` and the `license:` that is the same key.
fn ids(who: Who) -> ScriptValue {
    let hex = who.hex();
    list([text(&format!("sixm:{hex}")), text(&format!("license:{hex}"))])
}

#[cfg(test)]
#[path = "records_tests.rs"]
mod tests;
