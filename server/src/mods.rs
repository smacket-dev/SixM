//! SixM v0.5 (protocol 19): the client mod policy (docs/sixm/client-mods.md): which mods players' games may have
//! loaded, which get a warning and which keep a player out.
//!
//! This module holds the rules, collects a game's report and judges it. The join path asks for the report and acts
//! on the verdict (connecting.rs), before scripts see the join and before it can queue or take a slot. With no rule
//! that warns or refuses, players are never asked and nothing about their mods is sent.
//!
//! The report comes from the player's own game, so this keeps honest players to the server's rules. It is not cheat
//! detection (anticheat.rs): a modified client can leave a mod out.

use revived_net::proto::mods::{report_parts, ModEntry, MAX_MODS, MAX_MOD_NAME};
use revived_net::proto::{hex32, parse_hex32, MAX_CHAT, MAX_REFUSE_TEXT};

use crate::connecting::clean_text;

/// How long a game may take to report its mods (it hashes each file first).
pub const REPORT_TIMEOUT_US: u64 = 30_000_000;
/// Mods named in one log line; a report may hold up to [`MAX_MODS`].
const LOGGED: usize = 32;

/// What a rule does, mildest first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    #[default]
    Allow,
    /// Let in, with a chat line naming the mod.
    Warn,
    Refuse,
}

impl Level {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "allow" => Self::Allow,
            "warn" => Self::Warn,
            "refuse" => Self::Refuse,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::Allow => "allowed",
            Self::Warn => "warned",
            Self::Refuse => "refused",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pattern {
    /// `sha256:<64 hex digits>`: exactly this file, whatever it is called.
    Hash([u8; 32]),
    /// A file name, lower case; `*` stands for any run of characters.
    Name(String),
}

impl Pattern {
    fn parse(s: &str) -> Result<Self, String> {
        if let Some(hex) = s.strip_prefix("sha256:") {
            return parse_hex32(hex).map(Self::Hash).ok_or_else(|| format!("{s:?}: expected 64 hex digits after sha256:"));
        }
        if s.contains(['/', '\\', ':']) {
            return Err(format!("{s:?}: use the file's name without a folder, or sha256:<64 hex digits>"));
        }
        if s.len() > MAX_MOD_NAME {
            return Err(format!("{s:?}: longer than {MAX_MOD_NAME} bytes"));
        }
        Ok(Self::Name(s.to_lowercase()))
    }
}

/// Whether `name` matches `pattern` (`*` = any run of characters). Linear passes, no recursion.
fn wild(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = name.strip_prefix(first) else { return false };
    let Some(last) = parts.next_back() else { return rest.is_empty() };
    for part in parts {
        let Some(at) = rest.find(part) else { return false };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

/// `mods_default`, `mods_allow`, `mods_warn` and `mods_refuse`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Policy {
    /// For mods no rule names.
    pub default: Level,
    allow: Vec<Pattern>,
    warn: Vec<Pattern>,
    refuse: Vec<Pattern>,
}

impl Policy {
    /// Sets one list from its comma-separated config value. The same entry in two lists is an error.
    pub fn set(&mut self, level: Level, list: &str) -> Result<(), String> {
        let rules = list.split(',').map(str::trim).filter(|p| !p.is_empty()).map(Pattern::parse).collect::<Result<Vec<_>, _>>()?;
        for (other, theirs) in self.lists() {
            if other != level {
                if let Some(both) = rules.iter().find(|r| theirs.contains(r)) {
                    let both = match both {
                        Pattern::Hash(h) => format!("sha256:{}", hex32(h)),
                        Pattern::Name(n) => n.clone(),
                    };
                    return Err(format!("{both} is in two lists (mods_allow, mods_warn, mods_refuse)"));
                }
            }
        }
        *match level {
            Level::Allow => &mut self.allow,
            Level::Warn => &mut self.warn,
            Level::Refuse => &mut self.refuse,
        } = rules;
        Ok(())
    }

    fn lists(&self) -> [(Level, &Vec<Pattern>); 3] {
        [(Level::Refuse, &self.refuse), (Level::Warn, &self.warn), (Level::Allow, &self.allow)]
    }

    /// Whether any mod could be warned about or refused. If not, players aren't asked.
    pub fn active(&self) -> bool {
        self.default != Level::Allow || !self.warn.is_empty() || !self.refuse.is_empty()
    }

    /// A rule for the exact file beats one for a name; among rules of a kind the strictest wins.
    pub fn level(&self, m: &ModEntry) -> Level {
        let name = m.name.to_lowercase();
        let known = m.sha256 != [0; 32]; // all zeros: the game couldn't read the file
        let find = |hit: &dyn Fn(&Pattern) -> bool| self.lists().into_iter().find(|(_, l)| l.iter().any(hit)).map(|(level, _)| level);
        find(&|p| known && matches!(p, Pattern::Hash(h) if *h == m.sha256))
            .or_else(|| find(&|p| matches!(p, Pattern::Name(n) if wild(n, &name))))
            .unwrap_or(self.default)
    }

    pub fn judge(&self, report: &Report) -> Verdict {
        let mut mods: Vec<(Level, &ModEntry)> = report.mods().map(|m| (self.level(m), m)).collect();
        mods.sort_by_key(|(level, _)| std::cmp::Reverse(*level)); // stable: strictest first, else as reported
        let names = |level| mods.iter().filter(|(l, _)| *l == level).map(|(_, m)| clean_text(&m.name)).collect::<Vec<_>>();
        let (refused, warned) = (names(Level::Refuse), names(Level::Warn));
        let total = usize::from(report.total);
        let refuse = if !refused.is_empty() {
            let (what, it) = if refused.len() == 1 { ("mod", "it") } else { ("mods", "them") };
            Some(naming(
                &format!("This server doesn't allow your {what} "),
                &refused,
                &format!(". Take {it} out of your game's mods folder and restart the game."),
                MAX_REFUSE_TEXT,
            ))
        } else if total > MAX_MODS {
            Some(format!("Your game has {total} mods and this server checks at most {MAX_MODS}. Remove some and restart the game."))
        } else {
            None
        };
        let warn = (!warned.is_empty()).then(|| {
            let what = if warned.len() == 1 { "mod" } else { "mods" };
            naming(&format!("Warning: this server advises against your {what} "), &warned, ".", MAX_CHAT)
        });
        let mut log: Vec<String> =
            mods.iter().take(LOGGED).map(|(l, m)| format!("{} {} sha256:{}", l.label(), clean_text(&m.name), hex32(&m.sha256))).collect();
        if total > log.len() {
            log.push(format!("and {} more", total - log.len()));
        }
        Verdict { refuse, warn, log: if log.is_empty() { "none".into() } else { log.join(", ") } }
    }
}

/// `before`, as many of `names` as fit in `max` bytes (always one), `after`.
pub(crate) fn naming(before: &str, names: &[String], after: &str, max: usize) -> String {
    let make = |n: usize| {
        let more = if n < names.len() { format!(" and {} more", names.len() - n) } else { String::new() };
        format!("{before}{}{more}{after}", names[..n].join(", "))
    };
    (1..=names.len()).rev().map(make).find(|s| s.len() <= max).unwrap_or_else(|| make(1))
}

/// What to do with a join after its report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Why the player can't join.
    pub refuse: Option<String>,
    /// The chat line a player who may join hears.
    pub warn: Option<String>,
    /// Every mod with its verdict and checksum, for the server log (so an owner can copy a checksum into a rule).
    pub log: String,
}

/// A game's report as its parts arrive, in any order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    total: u16,
    parts: Vec<Option<Vec<ModEntry>>>,
}

impl Report {
    /// Takes in one part (its counts were checked when it was decoded). `true` once every part is in.
    pub fn add(&mut self, total: u16, part: u8, mods: Vec<ModEntry>) -> bool {
        if self.parts.is_empty() || self.total != total {
            *self = Self { total, parts: vec![None; report_parts(usize::from(total))] };
        }
        if let Some(slot) = self.parts.get_mut(usize::from(part)) {
            *slot = Some(mods);
        }
        self.parts.iter().all(Option::is_some)
    }

    fn mods(&self) -> impl Iterator<Item = &ModEntry> {
        self.parts.iter().flatten().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, h: u8) -> ModEntry {
        ModEntry { name: name.into(), sha256: [h; 32] }
    }

    fn report(mods: &[ModEntry]) -> Report {
        let mut r = Report::default();
        let n = mods.len() as u16;
        if mods.is_empty() {
            assert!(r.add(0, 0, vec![]));
        }
        for (i, c) in mods.chunks(8).enumerate() {
            r.add(n, i as u8, c.to_vec());
        }
        r
    }

    fn policy(default: Level, allow: &str, warn: &str, refuse: &str) -> Policy {
        let mut p = Policy { default, ..Policy::default() };
        p.set(Level::Allow, allow).unwrap();
        p.set(Level::Warn, warn).unwrap();
        p.set(Level::Refuse, refuse).unwrap();
        p
    }

    #[test]
    fn wildcards() {
        for (p, n, want) in [
            ("a.dll", "a.dll", true),
            ("a.dll", "a.dll2", false),
            ("*", "", true),
            ("*.asi", "x.asi", true),
            ("*.asi", "x.dll", false),
            ("trainer*", "trainer-v2.dll", true),
            ("a*a", "a", false),
            ("a*b*c", "a-b-b-c", true),
            ("a*b*c", "acb", false),
            ("*menu*", "simple menu.dll", true),
            ("**x", "ax", true),
            ("é*", "éa", true),
        ] {
            assert_eq!(wild(p, n), want, "{p} {n}");
        }
    }

    #[test]
    fn the_exact_file_beats_a_name_and_the_strictest_of_a_kind_wins() {
        let ok = format!("sha256:{}", "07".repeat(32));
        let p = policy(Level::Warn, &format!("hud.dll, {ok}"), "t*", "Trainer*.asi");
        assert_eq!(p.level(&entry("HUD.dll", 1)), Level::Allow);
        assert_eq!(p.level(&entry("tool.dll", 1)), Level::Warn);
        assert_eq!(p.level(&entry("TRAINER9.ASI", 1)), Level::Refuse);
        assert_eq!(p.level(&entry("trainer9.asi", 7)), Level::Allow);
        assert_eq!(p.level(&entry("other.dll", 1)), Level::Warn, "the default");
        // An unreadable file never matches a checksum rule, not even one of zeros.
        let zeros = policy(Level::Refuse, &format!("sha256:{}", "00".repeat(32)), "", "");
        assert_eq!(zeros.level(&entry("a.dll", 0)), Level::Refuse);
    }

    #[test]
    fn only_a_policy_that_can_warn_or_refuse_asks() {
        assert!(!Policy::default().active());
        assert!(!policy(Level::Allow, "a.dll", "", "").active());
        assert!(policy(Level::Warn, "", "", "").active());
        assert!(policy(Level::Allow, "", "a.dll", "").active());
        assert!(policy(Level::Allow, "", "", "a.dll").active());
    }

    #[test]
    fn bad_rules_are_errors() {
        let mut p = Policy::default();
        assert!(p.set(Level::Allow, "sha256:12").unwrap_err().contains("64 hex"));
        assert!(p.set(Level::Allow, "mods/a.dll").unwrap_err().contains("folder"));
        assert!(p.set(Level::Allow, &"x".repeat(81)).is_err());
        p.set(Level::Allow, "A.dll").unwrap();
        assert!(p.set(Level::Refuse, "b.dll, a.dll").unwrap_err().contains("a.dll is in two lists"));
    }

    #[test]
    fn verdict_texts_name_the_mods_and_fit() {
        let p = policy(Level::Allow, "", "w*", "r*");
        let v = p.judge(&report(&[entry("r.asi", 1), entry("ok.dll", 2)]));
        assert_eq!(v.refuse.as_deref(), Some("This server doesn't allow your mod r.asi. Take it out of your game's mods folder and restart the game."));
        assert_eq!(v.warn, None);
        assert!(v.log.starts_with("refused r.asi sha256:0101") && v.log.contains(", allowed ok.dll sha256:0202"), "{}", v.log);
        let v = p.judge(&report(&[entry("w1.dll", 1), entry("w2.dll", 2)]));
        assert_eq!((v.refuse, v.warn.as_deref()), (None, Some("Warning: this server advises against your mods w1.dll, w2.dll.")));
        assert_eq!(p.judge(&report(&[])), Verdict { refuse: None, warn: None, log: "none".into() });
        let long: Vec<_> = (0..100).map(|i| entry(&format!("r{i:079}"), 1)).collect();
        let text = p.judge(&report(&long)).refuse.unwrap();
        assert!(text.len() <= MAX_REFUSE_TEXT && text.contains(" and 99 more. Take them out"), "{text}");
        let text = p.judge(&report(&[entry("r\n\u{7}.dll", 1)])).refuse.unwrap();
        assert!(!text.contains(char::is_control), "{text:?}");
    }

    #[test]
    fn too_many_mods_are_refused_even_if_all_listed_are_fine() {
        let p = policy(Level::Allow, "", "w*", "");
        let mut r = Report::default();
        for part in 0..16 {
            let done = r.add(129, part, (0..8).map(|i| entry(&format!("m{part}-{i}"), 1)).collect());
            assert_eq!(done, part == 15);
        }
        let v = p.judge(&r);
        assert!(v.refuse.unwrap().contains("129 mods"));
        assert!(v.log.ends_with("and 97 more"), "{}", v.log);
    }

    #[test]
    fn a_report_that_changes_its_total_starts_over() {
        let mut r = Report::default();
        assert!(!r.add(9, 1, vec![entry("late", 1)]));
        assert!(r.add(1, 0, vec![entry("only", 1)]));
        assert_eq!(r.mods().count(), 1);
    }
}
