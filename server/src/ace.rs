//! v0.3: FiveM-style access control entries (ACEs) and principals, written from the public FiveM server
//! manual (`add_ace`, `remove_ace`, `add_principal`, `remove_principal`, `test_ace`), not from its source.
//!
//! - An **ACE** is `principal object allow|deny`: `add_ace group.admin trainer.vehicle allow`.
//! - A **principal** is who an entry is for: `group.<name>`, `builtin.everyone` (every principal, always),
//!   `system.console` (the server console), `name.<player name>` (SixM: a player by session name, see below)
//!   `player.<server ID>` (a player while they are on), `identifier.<type>:<value>` (FiveM's authenticated
//!   identifiers) and `resource.<name>` (what a resource's `ExecuteCommand` may run).
//! - A principal **inherits** every entry of its parents: `add_principal name.kim group.moderator`. Parents can
//!   have parents. A loop is refused.
//! - An **object** is a dotted name. An entry on `trainer.vehicle` covers `trainer.vehicle` and everything under
//!   it (`trainer.vehicle.spawn`), never `trainer.vehicles`.
//! - **Deny wins**: a principal is allowed an object when some entry for it, one of its ancestors or
//!   `builtin.everyone` allows the object or a dotted parent of it, and no such entry denies it. No entry at all
//!   is not allowed.
//!
//! Principals and objects are compared without case (stored lower-case). Sizes are bounded ([`MAX_TOKEN`],
//! [`MAX_ENTRIES`], [`MAX_DEPTH`]) because the server console and the config can grow the lists at runtime.
//!
//! **Identity** (SixM v0.3): a player holds `name.<their name, lower-case>` and, once its key is proven on join,
//! `identifier.sixm:<40 hex>` and `identifier.ip:<address>` (see `Perms::bind`). Bind roles to `identifier.sixm:`:
//! a name is whatever the player typed (the server only keeps it unique while that player is on), an `ip:` is
//! shared behind one router. ACE commands run from the server console, the config and resources the operator lets, not
//! from chat ([`crate::config::perms::Perms::command`]).

use std::collections::{HashSet, VecDeque};
use std::fmt::Write as _;

/// Longest principal or object, in bytes.
pub const MAX_TOKEN: usize = 96;
/// Most ACEs, and separately most inheritance links, one list may hold.
pub const MAX_ENTRIES: usize = 4096;
/// Deepest inheritance chain followed (a chain this long is refused when it is made).
pub const MAX_DEPTH: usize = 32;

pub const EVERYONE: &str = "builtin.everyone";
pub const CONSOLE: &str = "system.console";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Access {
    Allow,
    Deny,
}

impl Access {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "allow" => Some(Access::Allow),
            "deny" => Some(Access::Deny),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Access::Allow => "allow",
            Access::Deny => "deny",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ace {
    pub principal: String,
    pub object: String,
    pub access: Access,
}

/// A dotted name made of non-empty segments of letters, digits, `_`, `-` and `:` (identifiers), lower-cased.
fn token(what: &str, s: &str) -> Result<String, String> {
    let ok_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':');
    if s.is_empty() || s.len() > MAX_TOKEN {
        return Err(format!("{what} must be 1 to {MAX_TOKEN} characters"));
    }
    if s.split('.').any(|seg| seg.is_empty() || !seg.chars().all(ok_char)) {
        return Err(format!("{what} {s:?} must be dotted words of letters, digits, _, - or :"));
    }
    Ok(s.to_ascii_lowercase())
}

/// SixM v0.3: `s` can be a principal (a player's `identifier.ip:...` of an odd address might not be).
pub fn valid_principal(s: &str) -> bool {
    token("principal", s).is_ok()
}

/// The principal for a player called `name`: `name.` and the name lower-cased, with every byte other than
/// `a-z`, `0-9`, `_` and `-` written as `:` and two hex digits, so every name has exactly one principal
/// (`Joe Bloggs` is `name.joe:20bloggs`).
pub fn name_principal(name: &str) -> String {
    let mut s = String::from("name.");
    for b in name.to_ascii_lowercase().bytes() {
        if b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-' {
            s.push(b as char);
        } else {
            let _ = write!(s, ":{b:02x}");
        }
    }
    s
}

/// The principal for resource `name`: `resource.` and the name lower-cased, as FiveM's, with every byte a principal
/// can't hold written as [`name_principal`] writes it.
pub fn resource_principal(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let dots = !lower.split('.').any(str::is_empty);
    let mut s = String::from("resource.");
    for b in lower.bytes() {
        if b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-') || (b == b'.' && dots) {
            s.push(b as char);
        } else {
            let _ = write!(s, ":{b:02x}");
        }
    }
    s
}

/// The principal for the player with server ID `id`, for as long as they are on: FiveM's `player.<id>`.
pub fn player_principal(id: u8) -> String {
    format!("player.{id}")
}

/// `entry` covers `object`: equal, or a dotted parent of it.
pub fn covers(entry: &str, object: &str) -> bool {
    object.strip_prefix(entry).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The access control list: entries and inheritance links, in the order they were added.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Acl {
    aces: Vec<Ace>,
    /// (child, parent).
    links: Vec<(String, String)>,
}

impl Acl {
    pub fn add_ace(&mut self, principal: &str, object: &str, access: Access) -> Result<bool, String> {
        let ace = Ace { principal: token("principal", principal)?, object: token("object", object)?, access };
        if self.aces.contains(&ace) {
            return Ok(false);
        }
        if self.aces.len() >= MAX_ENTRIES {
            return Err(format!("the list already holds {MAX_ENTRIES} entries"));
        }
        self.aces.push(ace);
        Ok(true)
    }

    /// `Ok(false)`: there was no such entry.
    pub fn remove_ace(&mut self, principal: &str, object: &str, access: Access) -> Result<bool, String> {
        let ace = Ace { principal: token("principal", principal)?, object: token("object", object)?, access };
        let before = self.aces.len();
        self.aces.retain(|a| *a != ace);
        Ok(self.aces.len() != before)
    }

    pub fn add_principal(&mut self, child: &str, parent: &str) -> Result<bool, String> {
        let (c, p) = (token("principal", child)?, token("principal", parent)?);
        if c == EVERYONE {
            return Err(format!("{EVERYONE} can't inherit: everyone would get the parent's entries"));
        }
        if self.links.iter().any(|(a, b)| *a == c && *b == p) {
            return Ok(false);
        }
        if c == p || self.ancestors(&p).contains(&c) {
            return Err(format!("{c} can't inherit from {p}: {p} already inherits from {c}"));
        }
        if self.links.len() >= MAX_ENTRIES {
            return Err(format!("the list already holds {MAX_ENTRIES} inheritance links"));
        }
        if self.chain(&c, false) + 1 + self.chain(&p, true) >= MAX_DEPTH {
            return Err(format!("inheritance chains are limited to {MAX_DEPTH} principals"));
        }
        self.links.push((c, p));
        Ok(true)
    }

    pub fn remove_principal(&mut self, child: &str, parent: &str) -> Result<bool, String> {
        let (c, p) = (token("principal", child)?, token("principal", parent)?);
        let before = self.links.len();
        self.links.retain(|(a, b)| !(*a == c && *b == p));
        Ok(self.links.len() != before)
    }

    /// Drops every entry and link of `principal` itself: who it stood for is gone.
    pub fn forget(&mut self, principal: &str) {
        self.aces.retain(|a| a.principal != principal);
        self.links.retain(|(child, parent)| child != principal && parent != principal);
    }

    /// Longest chain of links above (`up`) or below `p`, counted up to [`MAX_DEPTH`]. Walks one level at a time
    /// with each level de-duplicated, so shared ancestors cost one visit per level.
    fn chain(&self, p: &str, up: bool) -> usize {
        let mut level: HashSet<&str> = HashSet::from([p]);
        for n in 0..MAX_DEPTH {
            let next: HashSet<&str> = self
                .links
                .iter()
                .filter(|(c, q)| level.contains(if up { c.as_str() } else { q.as_str() }))
                .map(|(c, q)| if up { q.as_str() } else { c.as_str() })
                .collect();
            if next.is_empty() {
                return n;
            }
            level = next;
        }
        MAX_DEPTH
    }

    /// `p` (lower-case) and every principal it inherits from, nearest first, without `builtin.everyone`.
    pub fn ancestors(&self, p: &str) -> Vec<String> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        let mut q = VecDeque::from([(p.to_ascii_lowercase(), 0usize)]);
        while let Some((p, d)) = q.pop_front() {
            if !seen.insert(p.clone()) {
                continue;
            }
            if d < MAX_DEPTH {
                q.extend(self.links.iter().filter(|(c, _)| *c == p).map(|(_, parent)| (parent.clone(), d + 1)));
            }
            out.push(p);
        }
        out
    }

    /// The direct parents of `p`.
    pub fn parents(&self, p: &str) -> impl Iterator<Item = &str> {
        let p = p.to_ascii_lowercase();
        self.links.iter().filter(move |(c, _)| *c == p).map(|(_, q)| q.as_str())
    }

    /// What the entries say about `object` for someone holding every principal in `held` (each with its
    /// ancestors, plus `builtin.everyone`). `None`: no entry matches.
    pub fn test(&self, held: &[&str], object: &str) -> Option<Access> {
        let object = object.to_ascii_lowercase();
        let mut all: HashSet<String> = HashSet::from([EVERYONE.to_string()]);
        for h in held {
            all.extend(self.ancestors(h));
        }
        let mut found = None;
        for a in self.aces.iter().filter(|a| all.contains(&a.principal) && covers(&a.object, &object)) {
            if a.access == Access::Deny {
                return Some(Access::Deny);
            }
            found = Some(Access::Allow);
        }
        found
    }

    pub fn allowed(&self, held: &[&str], object: &str) -> bool {
        self.test(held, object) == Some(Access::Allow)
    }

    pub fn aces(&self) -> &[Ace] {
        &self.aces
    }

    pub fn links(&self) -> &[(String, String)] {
        &self.links
    }

    /// One console or config line. `Ok(None)`: not an ACE command. `Ok(Some)`: what to print.
    pub fn command(&mut self, line: &str) -> Result<Option<String>, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(cmd) = words.first() else { return Ok(None) };
        let args = &words[1..];
        let access = |s: &str| Access::parse(s).ok_or_else(|| format!("{s:?}: expected allow or deny"));
        let usage = |u: &str| Err(format!("usage: {u}"));
        let out = match (cmd.to_ascii_lowercase().as_str(), args) {
            ("add_ace", [p, o, a]) => {
                let a = access(a)?;
                if self.add_ace(p, o, a)? { format!("Added {p} {o} {}.", a.name()) } else { format!("{p} {o} {} was already there.", a.name()) }
            }
            ("add_ace", _) => return usage("add_ace <principal> <object> <allow|deny>"),
            ("remove_ace", [p, o, a]) => {
                let a = access(a)?;
                if self.remove_ace(p, o, a)? { format!("Removed {p} {o} {}.", a.name()) } else { format!("There was no {p} {o} {} entry.", a.name()) }
            }
            ("remove_ace", _) => return usage("remove_ace <principal> <object> <allow|deny>"),
            ("add_principal", [c, p]) => {
                if self.add_principal(c, p)? { format!("{c} now inherits from {p}.") } else { format!("{c} already inherits from {p}.") }
            }
            ("add_principal", _) => return usage("add_principal <child> <parent>"),
            ("remove_principal", [c, p]) => {
                if self.remove_principal(c, p)? { format!("{c} no longer inherits from {p}.") } else { format!("{c} didn't inherit from {p}.") }
            }
            ("remove_principal", _) => return usage("remove_principal <child> <parent>"),
            ("test_ace", [p, o]) => {
                token("principal", p)?;
                token("object", o)?;
                match self.test(&[p], o) {
                    Some(Access::Allow) => format!("{p} is allowed {o}."),
                    Some(Access::Deny) => format!("{p} is denied {o}."),
                    None => format!("{p} is not allowed {o} (no entry)."),
                }
            }
            ("test_ace", _) => return usage("test_ace <principal> <object>"),
            ("list_aces", []) => {
                let mut s = format!("{} entries:", self.aces.len());
                for a in &self.aces {
                    let _ = write!(s, "\n  {} {} {}", a.principal, a.object, a.access.name());
                }
                s
            }
            ("list_principals", []) => {
                let mut s = format!("{} inheritance links:", self.links.len());
                for (c, p) in &self.links {
                    let _ = write!(s, "\n  {c} <- {p}");
                }
                s
            }
            ("list_aces" | "list_principals", _) => return usage(cmd),
            _ => return Ok(None),
        };
        Ok(Some(out))
    }

    /// `true`: `line` starts with a command [`Acl::command`] answers.
    pub fn is_command(line: &str) -> bool {
        let w = line.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        matches!(w.as_str(), "add_ace" | "remove_ace" | "add_principal" | "remove_principal" | "test_ace" | "list_aces" | "list_principals")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acl(lines: &[&str]) -> Acl {
        let mut a = Acl::default();
        for l in lines {
            a.command(l).unwrap().unwrap();
        }
        a
    }

    #[test]
    fn dotted_objects_cover_their_children_only() {
        assert!(covers("trainer", "trainer.self.god"));
        assert!(covers("trainer.self", "trainer.self"));
        assert!(!covers("trainer.self", "trainer.selfish"));
        assert!(!covers("trainer.self.god", "trainer.self"));
        let a = acl(&["add_ace group.admin command allow"]);
        assert!(a.allowed(&["group.admin"], "command.kick"));
        assert!(a.allowed(&["group.admin"], "command"));
        assert!(!a.allowed(&["group.admin"], "commands"));
    }

    #[test]
    fn inheritance_reaches_grandparents_and_everyone() {
        let a = acl(&[
            "add_ace group.mod players.kick allow",
            "add_ace group.admin world allow",
            "add_principal group.admin group.mod",
            "add_principal name.sam group.admin",
            "add_ace builtin.everyone trainer.self.heal allow",
        ]);
        assert!(a.allowed(&["name.sam"], "players.kick"));
        assert!(a.allowed(&["name.sam"], "world.weather"));
        assert!(!a.allowed(&["group.mod"], "world.weather"));
        assert!(a.allowed(&["name.nobody"], "trainer.self.heal"));
        assert!(!a.allowed(&["name.nobody"], "players.kick"));
        assert_eq!(a.ancestors("NAME.Sam"), vec!["name.sam", "group.admin", "group.mod"]);
    }

    #[test]
    fn deny_wins_wherever_it_is() {
        let a = acl(&[
            "add_ace group.admin trainer allow",
            "add_ace group.admin trainer.vehicle.spawn deny",
            "add_principal name.sam group.admin",
            "add_ace name.sam trainer.vehicle.spawn allow", // a nearer allow doesn't beat an inherited deny
            "add_ace builtin.everyone world deny",
            "add_ace name.sam world.weather allow",
        ]);
        assert!(!a.allowed(&["name.sam"], "trainer.vehicle.spawn"));
        assert_eq!(a.test(&["name.sam"], "trainer.vehicle.spawn"), Some(Access::Deny));
        assert!(a.allowed(&["name.sam"], "trainer.vehicle.repair"));
        // A deny on a parent object covers the child even with an allow on the child.
        assert!(!a.allowed(&["name.sam"], "world.weather"));
        assert_eq!(a.test(&["name.kim"], "players.kick"), None);
    }

    #[test]
    fn runtime_add_and_remove() {
        let mut a = acl(&["add_principal name.kim group.mod", "add_ace group.mod players.kick allow"]);
        assert!(a.allowed(&["name.kim"], "players.kick"));
        assert_eq!(a.command("remove_principal name.kim group.mod").unwrap().unwrap(), "name.kim no longer inherits from group.mod.");
        assert!(!a.allowed(&["name.kim"], "players.kick"));
        a.command("add_ace name.kim players.kick deny").unwrap();
        a.command("add_principal name.kim group.mod").unwrap();
        assert!(!a.allowed(&["name.kim"], "players.kick"));
        a.command("remove_ace name.kim players.kick deny").unwrap();
        assert!(a.allowed(&["name.kim"], "players.kick"));
        assert!(a.command("remove_ace name.kim players.kick deny").unwrap().unwrap().starts_with("There was no"));
        assert!(a.command("add_ace group.mod players.kick allow").unwrap().unwrap().contains("already"));
        assert_eq!(a.aces().len(), 1);
    }

    #[test]
    fn every_name_has_one_valid_principal() {
        assert_eq!(name_principal("Joe Bloggs"), "name.joe:20bloggs");
        assert_eq!(name_principal("a.b"), "name.a:2eb");
        assert_ne!(name_principal("a b"), name_principal("a_b"));
        assert_ne!(name_principal("a:20b"), name_principal("a b"));
        assert_eq!(name_principal("KIM"), name_principal("kim"));
        let long = "\u{e9}".repeat(12); // 24 bytes, the longest name
        assert!(token("principal", &name_principal(&long)).is_ok());
        assert!(token("principal", &name_principal("x y.z!")).is_ok());
    }

    #[test]
    fn case_is_ignored() {
        let a = acl(&["add_ace Group.Admin Trainer ALLOW", "add_principal NAME.Sam group.admin"]);
        assert!(a.allowed(&["name.SAM"], "trainer.Self.god"));
    }

    #[test]
    fn bad_lines_are_refused() {
        let mut a = Acl::default();
        assert_eq!(a.command("say hi"), Ok(None));
        assert_eq!(a.command(""), Ok(None));
        assert!(a.command("add_ace group.admin trainer").is_err());
        assert!(a.command("add_ace group.admin trainer maybe").is_err());
        assert!(a.command("add_ace group..admin trainer allow").is_err());
        assert!(a.command("add_ace group.admin trainer. allow").is_err());
        assert!(a.command("add_ace group.admin tr@iner allow").is_err());
        assert!(a.command(&format!("add_ace group.a {} allow", "x".repeat(MAX_TOKEN + 1))).is_err());
        assert!(a.command("add_principal builtin.everyone group.admin").is_err());
        assert!(a.command("list_aces now").is_err());
        // Identifiers parse (and match nobody until players hold them).
        assert!(a.command("add_principal identifier.license:abc123 group.admin").is_ok());
    }

    #[test]
    fn loops_and_long_chains_are_refused() {
        let mut a = acl(&["add_principal a.b c.d", "add_principal c.d e.f"]);
        assert!(a.add_principal("e.f", "a.b").is_err());
        assert!(a.add_principal("a.b", "a.b").is_err());
        let mut a = Acl::default();
        let made = (0..MAX_DEPTH + 5).take_while(|i| a.add_principal(&format!("p.{i}"), &format!("p.{}", i + 1)).is_ok()).count();
        assert_eq!(made, MAX_DEPTH - 1);
        assert_eq!(a.ancestors("p.0").len(), MAX_DEPTH);
        // Joining two chains that are short alone but too long together is refused as well.
        assert!(a.add_principal("q.0", "p.0").is_err());
    }

    #[test]
    fn lists_are_bounded() {
        let mut a = Acl::default();
        for i in 0..MAX_ENTRIES {
            a.add_ace("group.x", &format!("o.{i}"), Access::Allow).unwrap();
        }
        assert!(a.add_ace("group.x", "o.more", Access::Allow).is_err());
        assert!(a.add_ace("group.x", "o.0", Access::Allow).is_ok()); // a duplicate is still a no-op
    }

    #[test]
    fn test_and_list_commands() {
        let mut a = acl(&["add_ace group.admin world allow", "add_ace group.admin world.time deny", "add_principal name.sam group.admin"]);
        assert_eq!(a.command("test_ace name.sam world.weather").unwrap().unwrap(), "name.sam is allowed world.weather.");
        assert_eq!(a.command("test_ace name.sam world.time").unwrap().unwrap(), "name.sam is denied world.time.");
        assert!(a.command("test_ace name.bob world").unwrap().unwrap().contains("no entry"));
        assert!(a.command("list_aces").unwrap().unwrap().starts_with("2 entries:\n  group.admin world allow"));
        assert!(a.command("list_principals").unwrap().unwrap().contains("name.sam <- group.admin"));
    }
}
