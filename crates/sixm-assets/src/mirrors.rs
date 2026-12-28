//! SixM: download mirrors, FiveM's `fileserver_add` (docs/sixm/proxies.md).
//!
//! A mirror hands out copies of a server's files: a caching proxy, a file host or another machine. It is never trusted.
//! The server lists each file's size and SHA-256 in its signed manifest, so what a mirror sends is either exactly that
//! file or thrown away, and the server itself serves whatever its mirrors don't. A mirror is asked for a file by its
//! SHA-256 and learns nothing else: no name, key, password or list.
//!
//! The server says which mirrors have which resources in a text it signs like its manifest:
//!
//! ```text
//! sixm-mirrors 1
//! mirror https://files.example.com/cars
//! resource cars
//! resource maps
//! mirror https://other.example.com
//! all
//! ```
//!
//! A file is at `<mirror>/<sha256>`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::url::Url;
use crate::{AssetManifest, Digest, Limits};

/// The URL path of the list.
pub const MIRRORS_PATH: &str = "/sixm/assets/v1/mirrors";
/// Its first line.
pub const HEADER: &str = "sixm-mirrors 1";
/// Most mirrors a server has.
pub const MAX_MIRRORS: usize = 16;
/// The largest list.
pub const MAX_LIST: usize = 1024 * 1024;

/// A mirror slower than this over [`SLOW_AFTER`] is left for the server.
pub const SLOWEST: u64 = 16 * 1024;
pub const SLOW_AFTER: Duration = Duration::from_secs(10);
/// How long a mirror that failed isn't asked again. One that sent wrong bytes isn't until the player joins anew.
pub const REST: Duration = Duration::from_secs(300);

/// A file is slow when it takes this much longer than it would at [`SLOWEST`]: many small ones never fill [`SLOW_AFTER`].
pub const LATE: Duration = Duration::from_secs(2);
/// A mirror slow with this many files rests.
pub const MOST_LATE: usize = 3;

/// A mirror without this many files rests.
pub const MOST_LACKING: usize = 8;

/// A mirror as the server has it.
#[derive(Clone)]
pub struct Rule {
    pub url: Url,
    /// Whether it has this resource's files.
    pub has: Arc<dyn Fn(&str) -> bool + Send + Sync>,
}

/// What a server tells players: each mirror, and the resources it has (`None`: all).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MirrorList(pub Vec<(Url, Option<BTreeSet<String>>)>);

impl MirrorList {
    pub fn of(rules: &[Rule], manifest: &AssetManifest) -> Self {
        let resources: BTreeSet<&str> = manifest.files.iter().map(|f| f.resource.as_str()).collect();
        let mut out = Vec::new();
        for r in rules.iter().take(MAX_MIRRORS) {
            let has: BTreeSet<String> = resources.iter().filter(|n| (r.has)(n)).map(|n| n.to_string()).collect();
            if !has.is_empty() {
                out.push((r.url.clone(), (has.len() != resources.len()).then_some(has)));
            }
        }
        Self(out)
    }

    pub fn render(&self) -> String {
        let mut out = format!("{HEADER}\n");
        for (url, has) in &self.0 {
            out.push_str(&format!("mirror {url}\n"));
            match has {
                None => out.push_str("all\n"),
                Some(names) => names.iter().for_each(|n| out.push_str(&format!("resource {n}\n"))),
            }
        }
        out
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "the mirror list isn't text")?;
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return Err(format!("the mirror list doesn't start with `{HEADER}`"));
        }
        let mut out: Vec<(Url, Option<BTreeSet<String>>)> = Vec::new();
        for l in lines.filter(|l| !l.is_empty()) {
            if let Some(url) = l.strip_prefix("mirror ") {
                if out.len() == MAX_MIRRORS {
                    return Err(format!("more than {MAX_MIRRORS} mirrors"));
                }
                out.push((Url::parse(url)?, Some(BTreeSet::new())));
                continue;
            }
            let (_, has) = out.last_mut().ok_or("a resource before the first mirror")?;
            match (l, l.strip_prefix("resource ")) {
                ("all", _) => *has = None,
                (_, Some(name)) if crate::manifest::valid_name(name) => {
                    if let Some(has) = has {
                        has.insert(name.to_string());
                    }
                }
                _ => return Err(format!("the mirror list has a line it shouldn't: {:?}", l.chars().take(40).collect::<String>())),
            }
        }
        Ok(Self(out))
    }
}

/// Which mirrors to ask for which file of one manifest.
#[derive(Debug, Default)]
struct Plan {
    urls: Vec<Url>,
    of: HashMap<Digest, Vec<usize>>,
}

#[derive(Debug, Default)]
struct Part {
    /// It was begun in this session, so nothing older is in it.
    fresh: bool,
    by: BTreeSet<Url>,
}

#[derive(Debug, Default)]
struct State {
    /// The newest manifest. A new one, or the same again, means the mirrors may have changed too.
    manifest: Vec<u8>,
    plan: Option<Arc<Plan>>,
    /// Mirrors not to ask until then; `None`: not again.
    resting: HashMap<Url, Option<Instant>>,
    /// Files a mirror doesn't have, and how many each lacked.
    lacking: HashSet<(Digest, Url)>,
    lacked: HashMap<Url, usize>,
    /// Who sent bytes of a file that isn't finished.
    parts: HashMap<Digest, Part>,
    /// How many files each mirror was slow with ([`LATE`]).
    late: HashMap<Url, usize>,
    /// Files only the server is asked for, because a mirror had them wrong.
    direct: HashSet<Digest>,
    notes: Vec<String>,
    bytes: u64,
}

/// What a player's downloads know about the server's mirrors. Clones share it.
#[derive(Clone, Debug, Default)]
pub struct Mirrors(Arc<Mutex<State>>);

impl Mirrors {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The server's manifest was fetched.
    pub(crate) fn manifest(&self, text: &[u8]) {
        let mut s = self.state();
        s.manifest = text.to_vec();
        s.plan = None;
    }

    /// The mirrors to ask for `d`, best first. `ask` fetches the server's list, once for each manifest.
    pub(crate) fn candidates(&self, d: &Digest, ask: impl FnOnce() -> Result<Option<Vec<u8>>, String>) -> Vec<Url> {
        let mut s = self.state();
        let plan = match &s.plan {
            Some(p) => p.clone(),
            None => {
                let manifest = s.manifest.clone();
                drop(s);
                let made = ask().and_then(|list| match list {
                    Some(list) => plan(&manifest, &MirrorList::parse(&list)?),
                    None => Ok(Plan::default()),
                });
                s = self.state();
                let made = Arc::new(made.unwrap_or_else(|why| {
                    s.notes.push(format!("no mirrors: {why}"));
                    Plan::default()
                }));
                s.plan = Some(made.clone());
                made
            }
        };
        if s.direct.contains(d) {
            return Vec::new();
        }
        let now = Instant::now();
        s.resting.retain(|_, until| until.is_none_or(|t| t > now));
        plan.of.get(d).into_iter().flatten().map(|i| plan.urls[*i].clone()).filter(|u| !s.resting.contains_key(u) && !s.lacking.contains(&(*d, u.clone()))).collect()
    }

    /// A download of `d` begins anew: who sent parts of it before doesn't matter.
    pub(crate) fn afresh(&self, d: &Digest) {
        self.state().parts.insert(*d, Part { fresh: true, by: BTreeSet::new() });
    }

    /// `url` sent a file's last `bytes` in `took`.
    pub(crate) fn finished(&self, url: &Url, bytes: u64, took: Duration) {
        if took < LATE + Duration::from_secs(bytes / SLOWEST) {
            return;
        }
        let n = {
            let mut s = self.state();
            let n = s.late.entry(url.clone()).or_default();
            *n += 1;
            *n
        };
        if n >= MOST_LATE {
            self.state().late.remove(url);
            self.rest(url, "it is too slow");
        }
    }

    /// `url` sent `bytes` of `d`.
    pub(crate) fn sends(&self, d: &Digest, url: &Url, bytes: u64) {
        let mut s = self.state();
        s.bytes += bytes;
        let by = &mut s.parts.entry(*d).or_default().by;
        if !by.contains(url) {
            by.insert(url.clone());
        }
    }

    /// `url` doesn't have `d`. One that lacks many is still being filled, or wrong: it rests.
    pub(crate) fn lacks(&self, d: &Digest, url: &Url) {
        let n = {
            let mut s = self.state();
            s.lacking.insert((*d, url.clone()));
            let n = s.lacked.entry(url.clone()).or_default();
            *n += 1;
            *n
        };
        if n >= MOST_LACKING {
            self.state().lacked.remove(url);
            self.rest(url, "it lacks files the server lists");
        }
    }

    /// `url` failed: others are asked for a while.
    pub(crate) fn rest(&self, url: &Url, why: &str) {
        let mut s = self.state();
        s.resting.insert(url.clone(), Some(Instant::now() + REST));
        s.notes.push(format!("the mirror {url} isn't used for {} minutes: {why}", REST.as_secs() / 60));
    }

    /// `d` came out wrong. Whether mirrors had a part in it: then the server is asked for the file. A mirror that sent all of
    /// it isn't asked for anything again. With several, or a part from before, nothing says whose fault it was.
    pub(crate) fn refused(&self, d: &Digest) -> bool {
        let mut s = self.state();
        let Some(part) = s.parts.remove(d).filter(|p| !p.by.is_empty()) else { return false };
        let sure = part.fresh && part.by.len() == 1;
        for url in part.by.into_iter().filter(|_| sure) {
            s.notes.push(format!("the mirror {url} isn't used any more: a file from it isn't the one the server listed"));
            s.resting.insert(url, None);
        }
        s.direct.insert(*d);
        true
    }

    /// Lines for the log since the last call.
    pub fn take_notes(&self) -> Vec<String> {
        std::mem::take(&mut self.state().notes)
    }

    /// Bytes that came from mirrors.
    pub fn bytes(&self) -> u64 {
        self.state().bytes
    }
}

fn plan(manifest: &[u8], list: &MirrorList) -> Result<Plan, String> {
    let mut out = Plan { urls: list.0.iter().map(|(u, _)| u.clone()).collect(), ..Default::default() };
    if out.urls.is_empty() {
        return Ok(out);
    }
    let limits = Limits { max_file: u64::MAX, max_total: u64::MAX, max_files: usize::MAX };
    for f in &AssetManifest::parse(manifest, &limits).map_err(|e| e.to_string())?.files {
        let have = list.0.iter().enumerate().filter(|(_, (_, has))| has.as_ref().is_none_or(|h| h.contains(&f.resource))).map(|(i, _)| i);
        let of = out.of.entry(f.digest).or_default();
        for i in have {
            if !of.contains(&i) {
                of.push(i);
            }
        }
    }
    Ok(out)
}

/// Whether a mirror keeps up. [`Pace::add`] says no once it is too slow.
pub(crate) struct Pace {
    since: Instant,
    bytes: u64,
}

impl Pace {
    pub fn new() -> Self {
        Self { since: Instant::now(), bytes: 0 }
    }

    pub fn add(&mut self, bytes: usize, now: Instant) -> bool {
        self.bytes += bytes as u64;
        let took = now.saturating_duration_since(self.since);
        if took < SLOW_AFTER {
            return true;
        }
        let fine = self.bytes as f64 / took.as_secs_f64() >= SLOWEST as f64;
        (self.since, self.bytes) = (now, 0);
        fine
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetFile, AssetKind};

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn manifest(of: &[(&str, u8)]) -> AssetManifest {
        AssetManifest { files: of.iter().map(|(r, d)| AssetFile { resource: r.to_string(), kind: AssetKind::File, path: format!("{d}.txt"), size: 1, digest: [*d; 32] }).collect() }
    }

    #[test]
    fn the_list_says_which_mirror_has_which_resource() {
        let rule = |u: &str, name: &'static str| Rule { url: url(u), has: Arc::new(move |r| name == "*" || r == name) };
        let m = manifest(&[("cars", 1), ("cars", 2), ("maps", 2)]);
        let list = MirrorList::of(&[rule("https://a.example", "cars"), rule("https://b.example", "*"), rule("https://c.example", "gone")], &m);
        assert_eq!(list.render(), "sixm-mirrors 1\nmirror https://a.example\nresource cars\nmirror https://b.example\nall\n");
        assert_eq!(MirrorList::parse(list.render().as_bytes()).unwrap(), list);
        let mirrors = Mirrors::default();
        mirrors.manifest(m.render().as_bytes());
        let ask = || Ok(Some(list.render().into_bytes()));
        assert_eq!(mirrors.candidates(&[1; 32], ask), [url("https://a.example"), url("https://b.example")]);
        assert_eq!(mirrors.candidates(&[2; 32], || panic!("asked once")).len(), 2);
        assert!(mirrors.candidates(&[9; 32], || panic!()).is_empty(), "a file the manifest doesn't have");
        mirrors.rest(&url("https://a.example"), "slow");
        assert_eq!(mirrors.candidates(&[1; 32], || panic!()), [url("https://b.example")]);
        assert!(!mirrors.refused(&[1; 32]), "no mirror sent any of it");
        mirrors.sends(&[1; 32], &url("https://b.example"), 1);
        assert!(mirrors.refused(&[1; 32]) && !mirrors.refused(&[1; 32]), "a part from before may be what was wrong");
        assert_eq!(mirrors.candidates(&[2; 32], || panic!()), [url("https://b.example")]);
        mirrors.afresh(&[2; 32]);
        mirrors.sends(&[2; 32], &url("https://a.example"), 1);
        mirrors.sends(&[2; 32], &url("https://b.example"), 1);
        assert!(mirrors.refused(&[2; 32]));
        mirrors.afresh(&[1; 32]);
        mirrors.sends(&[1; 32], &url("https://b.example"), 1);
        assert_eq!(mirrors.take_notes().len(), 1, "neither of two is blamed");
        assert!(mirrors.refused(&[1; 32]));
        assert!(mirrors.candidates(&[2; 32], || panic!()).is_empty());
        assert!(mirrors.take_notes().len() == 1 && mirrors.state().resting[&url("https://b.example")].is_none());
    }

    #[test]
    fn a_mirror_slow_with_every_small_file_rests() {
        let (mirrors, u) = (Mirrors::default(), url("https://a.example"));
        for _ in 0..100 {
            mirrors.finished(&u, 100, Duration::from_millis(300));
            mirrors.finished(&u, 4 << 20, Duration::from_secs(60));
        }
        assert!(mirrors.take_notes().is_empty());
        (0..MOST_LATE).for_each(|_| mirrors.finished(&u, 100, Duration::from_secs(4)));
        assert!(mirrors.take_notes()[0].contains("too slow"));
    }

    #[test]
    fn odd_lists_are_refused_whole() {
        for bad in ["", "sixm-mirrors 2\n", "sixm-mirrors 1\nresource a\n", "sixm-mirrors 1\nmirror ftp://a\n", "sixm-mirrors 1\nmirror https://a\nresource ../x\n", "sixm-mirrors 1\nmirror https://a\nwhat\n"] {
            assert!(MirrorList::parse(bad.as_bytes()).is_err(), "{bad:?}");
        }
        let many = format!("{HEADER}\n{}", "mirror https://a.example\nall\n".repeat(MAX_MIRRORS + 1));
        assert!(MirrorList::parse(many.as_bytes()).is_err());
    }

    #[test]
    fn a_trickle_is_too_slow() {
        let mut p = Pace::new();
        let start = p.since;
        assert!(p.add(10, start + Duration::from_secs(9)));
        assert!(!p.add(10, start + Duration::from_secs(10)));
        assert!(p.add(400 * 1024, start + Duration::from_secs(20)));
    }
}
