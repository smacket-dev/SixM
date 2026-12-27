//! SixM v0.4: outfits in scripts, for the client's and the server's functions (docs/sixm/clothing.md).
//!
//! A script reads and writes an outfit as plain data: a list of `{ item = , variant = }`. FiveM's clothing functions name
//! clothes by component, drawable and texture, numbers that only mean something in GTA V's files. GTA VI has none, so
//! a server's owner says what each stands for ([`Clothing`], `SixM.RegisterClothing`), and a number nobody described
//! changes nothing and is logged once.

use std::collections::{BTreeMap, BTreeSet};

use mlua::{Lua, Table, Value};
use revived_proto::outfit::{self, Item, DEFAULT_VARIANT};
use revived_proto::MAX_OUTFIT;

use crate::dialect::joaat;
use crate::script_error;

/// Most entries one resource may register, and items in one of them.
pub const MAX_ENTRIES: usize = 50_000;
pub const MAX_ENTRY_ITEMS: usize = 16;
/// FiveM's components are 0-11 and its props 0-13.
pub const COMPONENTS: u8 = 12;
pub const PROPS: u8 = 14;
/// Numbers without an entry that are logged, at most.
const MAX_SAID: usize = 256;

/// A place clothes go in FiveM: a component, or a prop's anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    Component(u8),
    Prop(u8),
}

impl Slot {
    pub fn new(prop: bool, id: i64) -> Option<Self> {
        let id = u8::try_from(id).ok()?;
        match prop {
            true => (id < PROPS).then_some(Slot::Prop(id)),
            false => (id < COMPONENTS).then_some(Slot::Component(id)),
        }
    }
}

impl std::fmt::Display for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Slot::Component(id) => write!(f, "component {id}"),
            Slot::Prop(id) => write!(f, "prop {id}"),
        }
    }
}

/// What one of FiveM's numbers stands for in GTA VI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub drawable: u32,
    /// `None`: every texture without an entry of its own.
    pub texture: Option<u32>,
    /// The low half of the ped model it is for; `None`: every model without an entry of its own.
    pub model: Option<u32>,
    /// Empty: nothing is worn there.
    pub items: Vec<Item>,
}

impl Entry {
    fn fits(&self, model: u32) -> bool {
        self.model.is_none_or(|m| m == model)
    }
}

/// Every resource's entries. Where two describe the same number, the first resource by name counts.
#[derive(Default)]
pub struct Clothing {
    tables: BTreeMap<String, BTreeMap<Slot, Vec<Entry>>>,
    said: BTreeSet<(Slot, i64, i64)>,
    said_empty: bool,
}

impl Clothing {
    /// `resource`'s entries, in place of those it had.
    pub fn register(&mut self, resource: &str, entries: Vec<(Slot, Entry)>) {
        let mut table: BTreeMap<Slot, Vec<Entry>> = BTreeMap::new();
        for (slot, e) in entries {
            table.entry(slot).or_default().push(e);
        }
        self.tables.insert(resource.to_owned(), table);
        self.said.clear();
        self.said_empty = false;
    }

    /// `resource` stopped.
    pub fn forget(&mut self, resource: &str) {
        self.tables.remove(resource);
    }

    fn of(&self, slot: Slot, model: u32) -> impl Iterator<Item = &Entry> {
        self.tables.values().filter_map(move |t| t.get(&slot)).flatten().filter(move |e| e.fits(model))
    }

    fn find(&self, slot: Slot, drawable: i64, texture: i64, model: u32) -> Option<&Entry> {
        self.of(slot, model)
            .filter(|e| i64::from(e.drawable) == drawable && e.texture.is_none_or(|t| i64::from(t) == texture))
            // The most precise one, and of those the first.
            .min_by_key(|e| (e.model.is_none(), e.texture.is_none()))
    }

    pub fn has(&self, slot: Slot, drawable: i64, texture: i64, model: u32) -> bool {
        self.find(slot, drawable, texture, model).is_some()
    }

    /// `worn` with `drawable` and `texture` in `slot` in place of what was there. `Err`: what to log, if it wasn't yet.
    pub fn wear(&mut self, worn: &[Item], slot: Slot, drawable: i64, texture: i64, model: u32) -> Result<Vec<Item>, Option<String>> {
        let Some(new) = self.find(slot, drawable, texture, model).map(|e| e.items.clone()) else {
            return Err(self.missing(slot, drawable, texture));
        };
        let mut out = self.clear(worn, slot, model);
        for item in new {
            put(&mut out, item);
        }
        Ok(out)
    }

    /// `worn` without anything an entry of `slot` puts on.
    pub fn clear(&self, worn: &[Item], slot: Slot, model: u32) -> Vec<Item> {
        let known: BTreeSet<u32> = self.of(slot, model).flat_map(|e| &e.items).map(|[h, _]| *h).collect();
        worn.iter().filter(|[h, _]| !known.contains(h)).copied().collect()
    }

    /// The drawable and texture `worn` shows in `slot`: the entry with the most items, all of them worn. `None` where no
    /// entry fits.
    pub fn read(&self, worn: &[Item], slot: Slot, model: u32) -> Option<(u32, u32)> {
        let mut best: Option<&Entry> = None;
        for e in self.of(slot, model) {
            if best.is_none_or(|b| e.items.len() > b.items.len()) && e.items.iter().all(|i| worn.contains(i)) {
                best = Some(e);
            }
        }
        best.map(|e| (e.drawable, e.texture.unwrap_or(0)))
    }

    /// FiveM counts: one more than the highest drawable of `slot`, or the highest texture of one `drawable`.
    pub fn count(&self, slot: Slot, drawable: Option<i64>, model: u32) -> i64 {
        let all = self.of(slot, model);
        match drawable {
            None => all.map(|e| i64::from(e.drawable) + 1).max(),
            Some(d) => all.filter(|e| i64::from(e.drawable) == d).map(|e| i64::from(e.texture.unwrap_or(0)) + 1).max(),
        }
        .unwrap_or(0)
    }

    fn missing(&mut self, slot: Slot, drawable: i64, texture: i64) -> Option<String> {
        if self.tables.values().all(BTreeMap::is_empty) {
            return (!std::mem::replace(&mut self.said_empty, true)).then(|| {
                "GTA VI has no component and drawable numbers, and no resource says what they stand for; nothing was changed. \
                 See SixM.RegisterClothing in docs/sixm/clothing.md (logged once)"
                    .into()
            });
        }
        (self.said.len() < MAX_SAID && self.said.insert((slot, drawable, texture)))
            .then(|| format!("no clothing entry for {slot}, drawable {drawable}, texture {texture}; nothing was changed (logged once)"))
    }
}

/// Puts one item on: it takes the place of the same item in another variant.
pub fn put(worn: &mut Vec<Item>, item: Item) {
    match worn.iter_mut().find(|[h, _]| *h == item[0]) {
        Some(w) => *w = item,
        None => worn.push(item),
    }
}

fn whole(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Some(*n as i64),
        _ => None,
    }
}

fn word(v: &Value) -> Option<u32> {
    match v {
        Value::String(s) => {
            let s = s.as_bytes();
            // JSON has no way to write 0x1A2B but in quotes.
            match std::str::from_utf8(&s).ok().and_then(|s| s.strip_prefix("0x").or(s.strip_prefix("0X"))) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => Some(joaat(&s) as u32),
            }
        }
        v => whole(v).filter(|i| (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(i)).map(|i| i as u32),
    }
}

/// An item and its variant as a script names them: numbers, or names to hash. No variant: the usual one.
pub fn item(item: &Value, variant: &Value) -> Result<Item, String> {
    let hash = word(item).filter(|h| *h != 0 && *h != outfit::EXT).ok_or("the item must be a name or a 32-bit number other than 0")?;
    let variant = match variant {
        Value::Nil => DEFAULT_VARIANT,
        v => word(v).ok_or("the variant must be a name or a 32-bit number")?,
    };
    Ok([hash, variant])
}

fn list(t: &Table, max: usize) -> Result<Vec<Item>, String> {
    let n = t.raw_len();
    if n > max {
        return Err(format!("{n} items, at most {max} fit"));
    }
    let mut out = Vec::with_capacity(n);
    for i in 1..=n {
        let get = || -> mlua::Result<(Value, Value)> {
            let e: Table = t.raw_get(i)?;
            Ok((e.raw_get("item")?, e.raw_get("variant")?))
        };
        let (hash, variant) = get().map_err(|_| format!("item {i} must be a table {{ item = , variant = }}"))?;
        let one = item(&hash, &variant).map_err(|e| format!("item {i}: {e}"))?;
        if !out.contains(&one) {
            out.push(one);
        }
    }
    Ok(out)
}

/// An outfit as a script wrote it, or as it comes back from a file or a database.
pub fn from_script(function: &str, v: &Value) -> mlua::Result<Vec<Item>> {
    let items = match v {
        Value::Table(t) => list(t, MAX_OUTFIT),
        v => Err(format!("an outfit is a list of {{ item = , variant = }}, not {}", v.type_name())),
    };
    match items {
        Ok(items) if items.is_empty() => Err(script_error(format!("{function}: the outfit has no items"))),
        Ok(items) => Ok(items),
        Err(e) => Err(script_error(format!("{function}: {e}"))),
    }
}

/// An outfit as scripts read it.
pub fn to_script(lua: &Lua, items: &[Item]) -> mlua::Result<Table> {
    let out = lua.create_table_with_capacity(items.len(), 0)?;
    for (i, [hash, variant]) in items.iter().enumerate() {
        let e = lua.create_table_with_capacity(0, 2)?;
        e.raw_set("item", *hash)?;
        e.raw_set("variant", *variant)?;
        out.raw_set(i + 1, e)?;
    }
    Ok(out)
}

/// `SixM.RegisterClothing`'s argument.
pub fn entries(v: &Value) -> mlua::Result<Vec<(Slot, Entry)>> {
    let fail = |e: String| script_error(format!("SixM.RegisterClothing: {e}"));
    let Value::Table(t) = v else { return Err(fail(format!("expected a list of entries, not {}", v.type_name()))) };
    let n = t.raw_len();
    if n > MAX_ENTRIES {
        return Err(fail(format!("{n} entries, at most {MAX_ENTRIES} fit")));
    }
    let mut out = Vec::with_capacity(n);
    for i in 1..=n {
        let e: Table = t.raw_get(i).map_err(|_| fail(format!("entry {i} must be a table")))?;
        out.push(entry(&e).map_err(|why| fail(format!("entry {i}: {why}")))?);
    }
    Ok(out)
}

fn entry(e: &Table) -> Result<(Slot, Entry), String> {
    let get = |k: &str| e.raw_get::<Value>(k).unwrap_or(Value::Nil);
    let number = |k: &str| match get(k) {
        Value::Nil => Ok(None),
        v => match whole(&v).and_then(|i| u32::try_from(i).ok()).filter(|i| *i <= 0xffff) {
            Some(i) => Ok(Some(i)),
            None => Err(format!("{k} must be a number from 0 to 65535")),
        },
    };
    let slot = match (number("component")?, number("prop")?) {
        (Some(c), None) => Slot::new(false, c.into()).ok_or("component must be 0 to 11")?,
        (None, Some(p)) => Slot::new(true, p.into()).ok_or("prop must be 0 to 13")?,
        _ => return Err("name either a component or a prop".into()),
    };
    let model = match get("model") {
        Value::Nil => None,
        // A model is a 64-bit number in GTA VI; its low half names it everywhere else too.
        Value::Integer(i) => Some(i as u32),
        v => Some(word(&v).ok_or("model must be a name or a number")?),
    };
    let items = match get("items") {
        Value::Table(t) => list(&t, MAX_ENTRY_ITEMS)?,
        _ => return Err("items must be a list (empty: nothing is worn there)".into()),
    };
    Ok((slot, Entry { drawable: number("drawable")?.ok_or("drawable is missing")?, texture: number("texture")?, model, items }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: Slot = Slot::Component(11);
    const HAT: Slot = Slot::Prop(0);

    fn e(drawable: u32, texture: Option<u32>, model: Option<u32>, items: &[Item]) -> Entry {
        Entry { drawable, texture, model, items: items.to_vec() }
    }

    fn table() -> Clothing {
        let mut c = Clothing::default();
        c.register(
            "wardrobe",
            vec![
                (TOP, e(0, None, None, &[])),
                (TOP, e(5, None, None, &[[50, 1]])),
                (TOP, e(5, Some(2), None, &[[50, 2], [51, 2]])),
                (TOP, e(5, None, Some(7), &[[57, 1]])),
                (HAT, e(3, Some(0), None, &[[90, 1]])),
            ],
        );
        c
    }

    #[test]
    fn the_most_precise_entry_counts() {
        let mut c = table();
        let worn = [[1, 1], [50, 9]];
        assert_eq!(c.wear(&worn, TOP, 5, 0, 0).unwrap(), [[1, 1], [50, 1]]);
        assert_eq!(c.wear(&worn, TOP, 5, 2, 0).unwrap(), [[1, 1], [50, 2], [51, 2]]);
        assert_eq!(c.wear(&[[1, 1]], TOP, 5, 2, 7).unwrap(), [[1, 1], [57, 1]], "a model's own entry before a texture's");
        assert_eq!(c.wear(&[[1, 1], [50, 2], [51, 2]], TOP, 0, 0, 0).unwrap(), [[1, 1]], "nothing is worn there");
    }

    #[test]
    fn what_is_worn_reads_back_as_numbers() {
        let c = table();
        assert_eq!(c.read(&[[1, 1], [50, 2], [51, 2]], TOP, 0), Some((5, 2)));
        assert_eq!(c.read(&[[1, 1]], TOP, 0), Some((0, 0)));
        assert_eq!(c.read(&[[1, 1]], HAT, 0), None);
        assert_eq!(c.clear(&[[1, 1], [90, 1]], HAT, 0), [[1, 1]]);
        assert_eq!((c.count(TOP, None, 0), c.count(TOP, Some(5), 0), c.count(TOP, Some(4), 0)), (6, 3, 0));
        assert!(c.has(TOP, 5, 9, 0) && !c.has(HAT, 3, 1, 0));
    }

    #[test]
    fn a_number_nobody_described_is_logged_once() {
        let mut c = Clothing::default();
        assert!(c.wear(&[], TOP, 1, 0, 0).unwrap_err().unwrap().contains("SixM.RegisterClothing"));
        assert_eq!(c.wear(&[], TOP, 2, 0, 0), Err(None), "without any entries one line says it all");
        let mut c = table();
        assert!(c.wear(&[], TOP, 1, 4, 0).unwrap_err().unwrap().contains("component 11, drawable 1, texture 4"));
        assert_eq!(c.wear(&[], TOP, 1, 4, 0), Err(None));
        assert!((0..1000).filter(|d| matches!(c.wear(&[], HAT, 10 + d, 0, 0), Err(Some(_)))).count() < MAX_SAID);
        c.forget("wardrobe");
        assert!(!c.has(TOP, 5, 0, 0));
    }

    #[test]
    fn the_first_resource_by_name_wins_and_a_new_table_replaces_the_old() {
        let mut c = table();
        c.register("addon", vec![(TOP, e(5, None, None, &[[60, 1]])), (TOP, e(6, None, None, &[[61, 1]]))]);
        assert_eq!(c.wear(&[], TOP, 5, 0, 0).unwrap(), [[60, 1]]);
        c.register("addon", vec![(TOP, e(6, None, None, &[[61, 1]]))]);
        assert_eq!(c.wear(&[[60, 1]], TOP, 5, 0, 0).unwrap(), [[60, 1], [50, 1]]);
    }

    #[test]
    fn outfits_are_plain_data() {
        let lua = Lua::new();
        let read = |src: &str| from_script("F", &lua.load(src).eval::<Value>().unwrap());
        let name = joaat(b"hat") as u32;
        let items = read("{ { item = 'HAT' }, { item = 5.0, variant = 6 }, { item = -1, variant = 0 }, { item = 5, variant = 6 } }").unwrap();
        assert_eq!(items, [[name, DEFAULT_VARIANT], [5, 6], [u32::MAX, 0]]);
        assert_eq!(read("{ { item = '0x1A2b', variant = '0x0' } }").unwrap(), [[0x1A2B, 0]]);
        let back = to_script(&lua, &items).unwrap();
        assert_eq!(from_script("F", &Value::Table(back)).unwrap(), items);
        for bad in ["{}", "nil", "'x'", "{ 5 }", "{ { item = 0 } }", "{ { item = 0x52564F31 } }", "{ { item = 1 << 33 } }", "{ { item = 1, variant = {} } }", "{ { item = 1.5 } }", "{ { item = '0xZZ' } }"] {
            assert!(read(bad).is_err(), "{bad}");
        }
        let long = "(function() local t = {} for i = 1, 65 do t[i] = { item = i } end return t end)()";
        assert!(read(long).unwrap_err().to_string().contains("at most 64"));
    }

    #[test]
    fn entries_say_what_is_wrong_with_them() {
        let lua = Lua::new();
        let read = |src: &str| entries(&lua.load(src).eval::<Value>().unwrap());
        let ok = read("{ { component = 11, drawable = 5, texture = 2, model = 0x100000007, items = { { item = 50 } } }, { prop = 0, drawable = 1, items = {} } }").unwrap();
        assert_eq!(ok[0], (TOP, e(5, Some(2), Some(7), &[[50, DEFAULT_VARIANT]])));
        assert_eq!(ok[1], (HAT, e(1, None, None, &[])));
        for (bad, why) in [
            ("5", "expected a list"),
            ("{ 5 }", "entry 1 must be a table"),
            ("{ { drawable = 1, items = {} } }", "either a component or a prop"),
            ("{ { component = 12, drawable = 1, items = {} } }", "0 to 11"),
            ("{ { prop = 0, items = {} } }", "drawable is missing"),
            ("{ { prop = 0, drawable = -1, items = {} } }", "drawable must be"),
            ("{ { prop = 0, drawable = 1 } }", "items must be"),
        ] {
            let e = read(bad).unwrap_err().to_string();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }
}
