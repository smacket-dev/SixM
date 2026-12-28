//! SixM: entities scripts saved (`SixM.SaveEntity`), which come back after a server restart
//! (docs/sixm/saved-entities.md).
//!
//! What is stored of each: its kind, model, place, heading and routing bucket, a vehicle's class, damage, parts, plate,
//! dents and fuel, and its whole state bag. One [`KvpStore`] file holds them all, beside the resources' own stores, so backups take it along. Its name is
//! one no resource can have. Each entity is one record of that log, so what a crash or a full disk cuts short is that
//! entity's newest save, and the one before it still counts.
//!
//! The main loop only encodes what changed: a few entities at a time, all of them within [`SAVE_EVERY_US`]. [`Writer`]'s
//! thread writes, so a slow disk never holds up the server. What couldn't be written is tried again.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use revived_net::proto::car::{valid_parts, Condition, Dents, Plate, Sheet};
use revived_net::proto::{net_kind, veh_class, BagId, NetId, Value};
use sixm_lua::kvp::KvpStore;
use sixm_lua::{KvpLimits, KvpValue, MAX_SAVED};

use crate::kvp_writer::Writer;
use crate::statebag::Entry;
use crate::Server;

/// The store's name (a resource's can't hold a `/`), and its file in the key-value stores' folder.
const STORE: &str = "sixm/entities";
pub const FILE: &str = "sixm%2Fentities.kvp";
/// A change to a saved entity is noted within this time. Each is looked at twice as often: a new one waits for the next
/// round, and then for its turn in it.
pub const SAVE_EVERY_US: u64 = 10_000_000;
const ROUND_US: u64 = SAVE_EVERY_US / 2;
/// A part of them at a time.
const PART_US: u64 = 250_000;
/// Most bytes stored for one resource's entities.
pub const MAX_RESOURCE_BYTES: usize = 4 * 1024 * 1024;
const LIMITS: KvpLimits =
    KvpLimits { key: 1024, value: 256 * 1024, total: 16 * 1024 * 1024, entries: 2 * MAX_SAVED, finds: 0, folder: None, wait_for_disk: true };
/// Of a stored entity; a later one is left alone.
const VERSION: u8 = 2;
/// Without a vehicle's damage, parts, plate, dents and fuel.
const NO_SHEET: u8 = 1;

/// (resource, key)
type Name = (String, String);

/// An entity as it is stored.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedEntity {
    pub kind: u8,
    pub model: u32,
    pub pos: [f64; 3],
    /// Degrees.
    pub heading: f32,
    pub bucket: u8,
    /// A vehicle's `veh_class`, once known.
    pub class: Option<u8>,
    /// SixM v0.2 (protocol 38): a vehicle's damage, parts, plate, dents and fuel.
    pub sheet: Sheet,
    pub state: Vec<(String, Entry)>,
}

impl SavedEntity {
    fn of(server: &Server, bucket: u8, net: NetId) -> Option<Self> {
        let e = server.entity_in(bucket, net)?;
        let mut state: Vec<(String, Entry)> = server.bag_in(bucket, BagId::Entity(net)).map(|(k, e)| (k.to_owned(), e.clone())).collect();
        // Set again in this order, they keep telling which is newer.
        state.sort_by_key(|(_, e)| e.rev);
        Some(Self { kind: e.kind, model: e.model, pos: e.pos, heading: e.heading_degrees(), bucket, class: e.vehicle.map(|v| v.class), sheet: e.sheet().cloned().unwrap_or_default(), state })
    }

    /// Version, kind, model u32, place 3 × f64, heading f32, bucket, class (255: none), a vehicle's sheet, then for each state value its
    /// key (u16 length), flags (1 replicated, 2 a player wrote it) and value (u32 length, [`Value::to_bytes`]).
    fn encode(&self) -> Vec<u8> {
        let mut b = vec![VERSION, self.kind];
        b.extend(self.model.to_le_bytes());
        self.pos.iter().for_each(|v| b.extend(v.to_le_bytes()));
        b.extend(self.heading.to_le_bytes());
        b.extend([self.bucket, self.class.unwrap_or(u8::MAX)]);
        self.encode_sheet(&mut b);
        for (key, e) in &self.state {
            let value = e.value.to_bytes();
            b.extend((key.len() as u16).to_le_bytes());
            b.extend(key.as_bytes());
            b.push(u8::from(e.replicated) | u8::from(e.by_client) << 1);
            b.extend((value.len() as u32).to_le_bytes());
            b.extend(value);
        }
        b
    }

    /// Which there are (bit n: `car::kind` n), then each: the condition, the parts' number u8 and hashes, the plate, and
    /// the dents (u16 length).
    fn encode_sheet(&self, b: &mut Vec<u8>) {
        let s = &self.sheet;
        b.push(u8::from(s.condition.is_some()) | u8::from(s.parts.is_some()) << 1 | u8::from(s.plate.is_some()) << 2 | u8::from(s.dents.is_some()) << 3);
        if let Some(c) = &s.condition {
            b.extend(c.to_bytes());
        }
        if let Some(p) = &s.parts {
            b.push(p.len() as u8);
            p.iter().for_each(|i| b.extend(i.to_le_bytes()));
        }
        b.extend(s.plate.iter().flat_map(|p| p.0));
        if let Some(d) = &s.dents {
            b.extend((d.len() as u16).to_le_bytes());
            b.extend(&**d);
        }
    }

    fn decode(b: &[u8]) -> Option<Self> {
        struct Read<'a>(&'a [u8]);
        impl<'a> Read<'a> {
            fn take(&mut self, n: usize) -> Option<&'a [u8]> {
                let (a, b) = self.0.split_at_checked(n)?;
                self.0 = b;
                Some(a)
            }
            fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
                self.take(N)?.try_into().ok()
            }
        }
        let mut r = Read(b);
        let [version, kind] = r.array()?;
        let model = u32::from_le_bytes(r.array()?);
        let mut pos = [0.0; 3];
        for v in &mut pos {
            *v = f64::from_le_bytes(r.array()?);
        }
        let heading = f32::from_le_bytes(r.array()?);
        let [bucket, class] = r.array()?;
        if !(NO_SHEET..=VERSION).contains(&version) || kind > net_kind::MAX || !heading.is_finite() || !pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let mut sheet = Sheet::default();
        let [has] = if version == NO_SHEET { [0] } else { r.array()? };
        if has & 1 != 0 {
            sheet.condition = Some(Condition::from_bytes(r.take(Condition::LEN)?)?);
        }
        if has & 2 != 0 {
            let [n] = r.array()?;
            let items = (0..n).map(|_| r.array().map(u32::from_le_bytes)).collect::<Option<Vec<_>>>()?;
            sheet.parts = Some(Some(items).filter(|i| valid_parts(i))?);
        }
        if has & 4 != 0 {
            sheet.plate = Some(Some(Plate(r.array()?)).filter(Plate::is_valid)?);
        }
        if has & 8 != 0 {
            let n = u16::from_le_bytes(r.array()?);
            sheet.dents = Some(Some(r.take(usize::from(n))?).filter(|d| Dents::unpack(d).is_ok())?.into());
        }
        let mut state = Vec::new();
        while !r.0.is_empty() {
            let n = u16::from_le_bytes(r.array()?);
            let key = std::str::from_utf8(r.take(usize::from(n))?).ok()?.to_owned();
            let [flags] = r.array()?;
            let n = u32::from_le_bytes(r.array()?);
            let value = Value::from_bytes(r.take(n as usize)?)?;
            state.push((key, Entry { value, rev: 0, replicated: flags & 1 != 0, by_client: flags & 2 != 0 }));
        }
        Some(Self { kind, model, pos, heading, bucket, class: Some(class).filter(|c| *c != veh_class::UNKNOWN), sheet, state })
    }
}

struct Record {
    bytes: Vec<u8>,
    /// Its script handle while it is in the world.
    handle: Option<u32>,
    /// The log said that it is too large.
    warned: bool,
}

/// Every saved entity, by resource and key.
#[derive(Default)]
pub struct SavedEntities {
    records: BTreeMap<Name, Record>,
    by_handle: BTreeMap<u32, Name>,
    /// Saved since [`SavedEntities::take_fresh`]: what the script said about them right after that isn't in yet.
    fresh: Vec<u32>,
    /// What a later version of the server stored, or what isn't an entity at all: it stays, and takes its room.
    foreign: BTreeMap<Vec<u8>, usize>,
    /// Still to look at in this round.
    round: VecDeque<u32>,
    per_part: usize,
    next_part_us: u64,
    next_round_us: u64,
    log: Vec<String>,
    /// `None`: nothing is stored (a server without resources).
    writer: Option<Writer>,
}

fn store_key((resource, key): &Name) -> Vec<u8> {
    [resource.as_bytes(), b"\0", key.as_bytes()].concat()
}

fn name(key: &[u8]) -> Option<Name> {
    let (resource, key) = std::str::from_utf8(key).ok()?.split_once('\0')?;
    Some((resource.to_owned(), key.to_owned()))
}

impl SavedEntities {
    /// What is stored in `dir`, and lines for the log. A file that can't be opened at all is left as it is, and nothing
    /// is saved until the server starts again.
    pub fn open(dir: &Path) -> (Self, Vec<String>) {
        let mut me = Self::default();
        let mut log = Vec::new();
        let store = match KvpStore::open_salvaged(dir, STORE, LIMITS) {
            Ok((store, damage)) => {
                log.extend(damage.map(|d| format!("saved entities: {d}")));
                store
            }
            Err(e) => {
                log.push(format!("saved entities: WARNING: can't open {}: {e}. None come back, and none are saved", dir.join(FILE).display()));
                return (me, log);
            }
        };
        let mut at: Option<Vec<u8>> = None;
        while let Some(key) = store.next_key(b"", at.as_deref()).map(<[u8]>::to_vec) {
            match (name(&key), store.get(&key)) {
                (Some(name), Some(KvpValue::Str(b))) if SavedEntity::decode(b).is_some() => {
                    me.records.insert(name, Record { bytes: b.clone(), handle: None, warned: false });
                }
                (_, v) => {
                    me.foreign.insert(key.clone(), key.len() + v.map_or(0, KvpValue::len));
                }
            }
            at = Some(key);
        }
        if !me.foreign.is_empty() {
            log.push(format!("saved entities: {} can't be read by this version of the server; they stay in the file", me.foreign.len()));
        }
        me.writer = Some(Writer::start(dir, STORE, LIMITS, "saved entities", store));
        (me, log)
    }

    /// (resource, key) of every one, for the script runtime.
    pub fn known(&self) -> Vec<(String, String)> {
        self.records.keys().cloned().collect()
    }

    pub fn entity(&self, resource: &str, key: &str) -> Option<SavedEntity> {
        SavedEntity::decode(&self.records.get(&(resource.to_owned(), key.to_owned()))?.bytes)
    }

    /// `handle` is saved as `resource`'s `key` from now on, instead of what the key named before.
    pub(crate) fn save(&mut self, handle: u32, resource: &str, key: &str, server: &Server, bucket: u8, net: NetId) -> Option<String> {
        let name = (resource.to_owned(), key.to_owned());
        if self.foreign.contains_key(&store_key(&name)) {
            return Some(format!("[{resource}] {key:?} isn't saved: a later version of the server stored something under that name. `saved_entities clear {resource}` removes it"));
        }
        let r = self.records.entry(name.clone()).or_insert(Record { bytes: Vec::new(), handle: None, warned: false });
        if let Some(old) = r.handle.replace(handle) {
            self.by_handle.remove(&old);
        }
        r.warned = false;
        self.by_handle.insert(handle, name);
        self.fresh.push(handle);
        self.update(resource, key, server, bucket, net);
        if self.records.get(&(resource.to_owned(), key.to_owned())).is_some_and(|r| r.bytes.is_empty()) {
            return self.log.pop(); // too large from the start: it is tried again on every round
        }
        None
    }

    /// What was to take `key`'s place doesn't exist: it stays stored as it was, and the entity it named is no longer it.
    pub(crate) fn not_replaced(&mut self, resource: &str, key: &str) {
        if let Some(old) = self.records.get_mut(&(resource.to_owned(), key.to_owned())).and_then(|r| r.handle.take()) {
            self.by_handle.remove(&old);
        }
    }

    /// Those saved since the last call, as (handle, resource, key).
    pub(crate) fn take_fresh(&mut self) -> Vec<(u32, String, String)> {
        std::mem::take(&mut self.fresh).into_iter().filter_map(|h| self.named(h)).collect()
    }

    fn named(&self, handle: u32) -> Option<(u32, String, String)> {
        self.by_handle.get(&handle).map(|(r, k)| (handle, r.clone(), k.clone()))
    }

    /// The entity is in the world again, as `handle`.
    pub(crate) fn restored(&mut self, handle: u32, resource: &str, key: &str) {
        let name = (resource.to_owned(), key.to_owned());
        if let Some(r) = self.records.get_mut(&name) {
            r.handle = Some(handle);
            self.by_handle.insert(handle, name);
        }
    }

    /// Notes how the entity is now, if that is news.
    pub(crate) fn update(&mut self, resource: &str, key: &str, server: &Server, bucket: u8, net: NetId) {
        let Some(bytes) = SavedEntity::of(server, bucket, net).map(|e| e.encode()) else { return };
        let name = (resource.to_owned(), key.to_owned());
        if self.records.get(&name).is_none_or(|r| r.bytes == bytes) {
            return;
        }
        let of_resource = self.records.range((resource.to_owned(), String::new())..).take_while(|((r, _), _)| r == resource);
        let others: usize = of_resource.filter(|((_, k), _)| k != key).map(|((r, k), e)| r.len() + 1 + k.len() + e.bytes.len()).sum();
        let all: usize = self.records.iter().filter(|(n, _)| **n != name).map(|((r, k), e)| r.len() + 1 + k.len() + e.bytes.len()).sum::<usize>() + self.foreign.values().sum::<usize>();
        let Some(r) = self.records.get_mut(&name) else { return };
        let size = resource.len() + 1 + key.len() + bytes.len();
        if bytes.len() > LIMITS.value || others + size > MAX_RESOURCE_BYTES || all + size > LIMITS.total {
            if !std::mem::replace(&mut r.warned, true) {
                let was = if r.bytes.is_empty() { "it isn't saved" } else { "it stays saved as it was" };
                self.log.push(format!("[{resource}] saved entity {key:?} holds too much state ({} bytes): {was}", bytes.len()));
            }
            return;
        }
        r.warned = false;
        r.bytes.clone_from(&bytes);
        self.put(&name, Some(bytes));
    }

    /// Its resource stopped: stored as it is now, until the resource starts again.
    pub(crate) fn released(&mut self, handle: u32, server: &Server, bucket: u8, net: NetId) -> Option<String> {
        let (resource, key) = self.by_handle.remove(&handle)?;
        self.update(&resource, &key, server, bucket, net);
        if let Some(r) = self.records.get_mut(&(resource, key)) {
            r.handle = None;
        }
        None
    }

    /// The entity behind `handle` is gone for good.
    pub(crate) fn deleted(&mut self, handle: u32) {
        if let Some(name) = self.by_handle.remove(&handle) {
            self.records.remove(&name);
            self.put(&name, None);
        }
    }

    /// Nothing is stored under `key` of `resource` any more, or without a key, nothing of `resource`.
    pub(crate) fn forget(&mut self, resource: &str, key: Option<&str>) {
        let names: Vec<Name> = self.records.keys().filter(|(r, k)| r == resource && key.is_none_or(|key| key == k)).cloned().collect();
        for name in names {
            if let Some(h) = self.records.remove(&name).and_then(|r| r.handle) {
                self.by_handle.remove(&h);
            }
            self.put(&name, None);
        }
        if key.is_none() {
            let of = [resource.as_bytes(), b"\0"].concat();
            let gone: Vec<Vec<u8>> = self.foreign.keys().filter(|k| k.starts_with(&of)).cloned().collect();
            for k in gone {
                self.foreign.remove(&k);
                self.put_key(k, None);
            }
        }
    }

    /// Those to note now, as (handle, resource, key).
    pub(crate) fn due(&mut self, now_us: u64) -> Vec<(u32, String, String)> {
        if now_us < self.next_part_us {
            return Vec::new();
        }
        self.next_part_us = now_us + PART_US;
        if self.round.is_empty() {
            if now_us < self.next_round_us {
                return Vec::new();
            }
            self.next_round_us = now_us + ROUND_US;
            self.round = self.by_handle.keys().copied().collect();
            self.per_part = self.round.len().div_ceil((ROUND_US / PART_US) as usize);
        }
        let n = self.per_part.min(self.round.len());
        let part: Vec<u32> = self.round.drain(..n).collect();
        part.into_iter().filter_map(|h| self.named(h)).collect()
    }

    pub(crate) fn take_log(&mut self) -> Vec<String> {
        let mut out = std::mem::take(&mut self.log);
        if let Some(w) = &self.writer {
            out.append(&mut w.take_log());
        }
        out
    }

    /// For the operator: how many each resource has.
    pub(crate) fn report(&self) -> Vec<String> {
        let mut by: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for ((resource, _), r) in &self.records {
            let n = by.entry(resource).or_default();
            n.0 += 1;
            n.1 += usize::from(r.handle.is_some());
        }
        if by.is_empty() {
            return vec!["saved entities: none".into()];
        }
        by.into_iter().map(|(r, (n, live))| format!("saved entities: {r}: {n} saved, {live} in the world")).collect()
    }

    fn put(&self, name: &Name, bytes: Option<Vec<u8>>) {
        self.put_key(store_key(name), bytes);
    }

    fn put_key(&self, key: Vec<u8>, bytes: Option<Vec<u8>>) {
        if let Some(w) = &self.writer {
            w.put(key, bytes);
        }
    }

    /// Waits until everything noted so far is on the disk (or a write failed).
    pub fn wait_written(&self) {
        if let Some(w) = &self.writer {
            w.wait_written();
        }
    }

    /// Writes what is left and stops. Returns lines for the log.
    pub fn finish(&mut self) -> Vec<String> {
        if let Some(w) = &mut self.writer {
            w.stop();
        }
        let out = self.take_log();
        self.writer = None;
        out
    }

    /// Stops without writing what is left, as a crash does.
    pub fn abandon(mut self) {
        if let Some(w) = &mut self.writer {
            w.abandon();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::proto::netevent::Arg;

    fn some() -> SavedEntity {
        let e = |value, replicated, by_client| Entry { value, rev: 0, replicated, by_client };
        SavedEntity {
            kind: net_kind::VEHICLE,
            model: 7,
            pos: [1.5, -2.0, 3e4],
            heading: 90.0,
            bucket: 255,
            class: Some(veh_class::HELI),
            sheet: Sheet {
                condition: Some(Condition { doors_broken: 3, body: 20, ..Default::default() }),
                parts: Some(vec![4, 5]),
                plate: Some(Plate::new("OLD 1")),
                dents: Some(Dents { groups: vec![1, 2], points: vec![[0.5, 1.0, -0.5]; 30] }.pack().unwrap().into()),
            },
            state: vec![
                ("b".into(), e(Value::Bool(true), true, false)),
                ("s".into(), e(Value::Str("ü".into()), false, true)),
                ("v".into(), e(Value::Vec3([1.0, 2.0, 3.0]), true, true)),
                ("t".into(), e(Value::packed(Arg::Array(vec![Arg::Str(vec![9; 6000]), Arg::Nil])).unwrap(), true, false)),
            ],
        }
    }

    #[test]
    fn an_entity_is_read_as_it_was_written_and_nothing_less() {
        let e = some();
        let b = e.encode();
        assert_eq!(SavedEntity::decode(&b), Some(e));
        // Cut anywhere but between two state values, it isn't an entity.
        let whole = (0..b.len()).filter(|n| SavedEntity::decode(&b[..*n]).is_some()).count();
        assert_eq!(whole, 4);
        assert_eq!(SavedEntity::decode(&[&[3], &b[1..]].concat()), None, "a later version's");
        // Nor one with something no vehicle has.
        assert!(SavedEntity::decode(&[&b[..36], &[1, 99], &b[38..]].concat()).is_none());
    }

    #[test]
    fn an_entity_of_the_first_version_is_read_without_damage() {
        let e = SavedEntity { sheet: Sheet::default(), ..some() };
        let b = e.encode();
        assert_eq!(b[36], 0);
        assert_eq!(SavedEntity::decode(&[&[NO_SHEET], &b[1..36], &b[37..]].concat()), Some(e));
    }

    #[test]
    fn the_file_name_is_no_resources() {
        assert_eq!(sixm_lua::kvp::file_name(STORE), FILE);
        assert!(!revived_net::proto::resource::valid_resource_name(STORE));
    }

    #[test]
    fn what_cannot_be_written_is_written_later() {
        let dir = std::env::temp_dir().join(format!("sixm-saved-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut s, _) = SavedEntities::open(&dir);
        std::fs::write(&dir, "in the way").unwrap();
        let name: Name = ("r".into(), "k".into());
        s.put(&name, Some(some().encode()));
        s.wait_written();
        let log = s.take_log();
        assert!(log.len() == 1 && log[0].contains("trying again"), "{log:?}");
        std::fs::remove_file(&dir).unwrap();
        assert_eq!(s.finish(), ["saved entities: they can be written again"]);
        assert_eq!(SavedEntities::open(&dir).0.known(), [name]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
