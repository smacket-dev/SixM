//! SixM (protocol 29): `sixm_allowedHosts`: which game hosts players may join with (docs/sixm/hosts.md).
//!
//! What a player's game runs on is reported by that game, so this keeps honest players to the server's rules. It is no
//! cheat protection.

use revived_net::proto::host::{host_char, HostInfo, MAX_GAME_BUILD, MAX_HOST_NAME};
use revived_net::proto::MAX_REFUSE_TEXT;

pub const CONVAR: &str = "sixm_allowedhosts";
const MAX_RULES: usize = 16;

/// `vodka` or `vodka@1.0.2.1`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    name: String,
    build: Option<String>,
}

impl std::fmt::Display for Rule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.build {
            Some(b) => write!(f, "{}@{b}", self.name),
            None => f.write_str(&self.name),
        }
    }
}

/// The hosts that may join. With no rules, every host may.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allowed(Vec<Rule>);

impl Allowed {
    /// A comma-separated list of host names, each with an optional `@` and game version. Empty: everyone.
    pub fn parse(list: &str) -> Result<Self, String> {
        let mut rules = Vec::new();
        for entry in list.split(',').map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty()) {
            let (name, build) = match entry.split_once('@') {
                Some((n, b)) => (n.trim(), Some(b.trim())),
                None => (entry.as_str(), None),
            };
            let good = |s: &str, max| !s.is_empty() && s.len() <= max && s.chars().all(host_char);
            if !good(name, MAX_HOST_NAME) || !build.is_none_or(|b| good(b, MAX_GAME_BUILD)) {
                return Err(format!("{CONVAR_NAME}: {entry:?} isn't a host: use names such as vodka or larp, or vodka@1.0.2.1 for one game version"));
            }
            rules.push(Rule { name: name.into(), build: build.map(Into::into) });
        }
        if rules.len() > MAX_RULES {
            return Err(format!("{CONVAR_NAME}: at most {MAX_RULES} hosts"));
        }
        // Only separators: a typo, not "everyone".
        if rules.is_empty() && !list.trim().is_empty() {
            return Err(format!("{CONVAR_NAME}: no host in {list:?}"));
        }
        Ok(Self(rules))
    }

    /// Why a game on `host` may not join.
    pub fn check(&self, host: &HostInfo) -> Result<(), String> {
        let fits = |r: &Rule| r.name == host.name && r.build.as_ref().is_none_or(|b| *b == host.build);
        if self.0.is_empty() || self.0.iter().any(fits) {
            return Ok(());
        }
        let yours = HostInfo { features: 0, ..host.clone() }.label();
        let names: Vec<String> = self.0.iter().map(Rule::to_string).collect();
        Err(crate::mods::naming("This server only allows games running on ", &names, &format!(". Yours runs on {yours}."), MAX_REFUSE_TEXT))
    }
}

/// As owners write it.
pub const CONVAR_NAME: &str = "sixm_allowedHosts";

#[cfg(test)]
mod tests {
    use super::*;

    fn host(name: &str, build: &str) -> HostInfo {
        HostInfo::new(name, "1.2", build, 1)
    }

    #[test]
    fn names_and_builds_decide() {
        let any = Allowed::parse(" ").unwrap();
        assert!(any.check(&HostInfo::default()).is_ok());
        let a = Allowed::parse("VODKA, larp@1.0.2.1,").unwrap();
        assert!(a.check(&host("vodka", "9")).is_ok() && a.check(&host("larp", "1.0.2.1")).is_ok());
        assert_eq!(
            a.check(&host("larp", "1.0.3")).unwrap_err(),
            "This server only allows games running on vodka, larp@1.0.2.1. Yours runs on larp 1.2, game 1.0.3."
        );
        assert!(a.check(&HostInfo::default()).unwrap_err().ends_with("Yours runs on unknown, game unknown."));
    }

    #[test]
    fn mistakes_are_errors_and_a_long_list_still_fits_a_refusal() {
        for bad in ["vodka larp", "@1.0", "vodka@", "a/b", ",", &"x".repeat(17), &["h"; 17].join(",")] {
            assert!(Allowed::parse(bad).is_err(), "{bad}");
        }
        let list: Vec<String> = (0..16).map(|i| format!("host-number-{i:03}@1.2.3.4.5.6.7.8")).collect();
        let why = Allowed::parse(&list.join(",")).unwrap().check(&HostInfo::new(&"n".repeat(16), &"v".repeat(24), &"b".repeat(16), 0)).unwrap_err();
        assert!(why.len() <= MAX_REFUSE_TEXT && why.contains("more") && why.ends_with('.'), "{why}");
    }
}
