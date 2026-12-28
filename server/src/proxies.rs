//! SixM: download mirrors and proxies in front of the server (docs/sixm/proxies.md), with the names of FiveM's public
//! server commands: `fileserver_add`, `fileserver_remove`, `fileserver_list`, `sv_proxyIPRanges` and
//! `sv_httpFileServerProxyOnly`.
//!
//! A proxy is believed about whom it speaks for only when its own address is in `sv_proxyIPRanges`. FiveM trusts every
//! private range by default; SixM trusts this machine only, so that nobody on a home or hosting network can pass for
//! another player.

use std::net::IpAddr;
use std::sync::Arc;

use regex::{Regex, RegexBuilder};
use sixm_assets::mirrors::{Rule, MAX_MIRRORS};
use sixm_assets::{Access, IpRanges, Url};

use crate::convar::Convars;

/// Convars, in lower case.
pub const RANGES: &str = "sv_proxyipranges";
pub const PROXY_ONLY: &str = "sv_httpfileserverproxyonly";
pub const COMMANDS: &[&str] = &["fileserver_add", "fileserver_remove", "fileserver_list"];

/// A pattern may be this long, and what it compiles to this large.
const MAX_PATTERN: usize = 256;
const MAX_COMPILED: usize = 1 << 20;

struct Entry {
    pattern: String,
    matches: Regex,
    url: Url,
}

/// The mirrors in the order they were added: players try them in that order.
#[derive(Default)]
pub struct FileServers {
    entries: Vec<Entry>,
    revision: u64,
}

impl FileServers {
    /// `fileserver_add <resources> <address>`: the resources are a regular expression that must fit the whole name.
    pub fn add(&mut self, pattern: &str, url: &str) -> Result<(), String> {
        if pattern.len() > MAX_PATTERN {
            return Err(format!("a pattern has at most {MAX_PATTERN} characters"));
        }
        let compile = |p: &str| RegexBuilder::new(p).size_limit(MAX_COMPILED).build();
        // On its own first: one like `)|(` would only fit inside the brackets, and mean something else there.
        let matches = compile(pattern)
            .and_then(|_| compile(&format!("^(?:{pattern})$")))
            .map_err(|_| format!("{pattern:?} is no regular expression for resource names (\".*\" means all)"))?;
        let url = Url::parse(url)?;
        // The same again only replaces it, so running server.cfg twice changes nothing.
        if self.entries.iter().any(|e| e.pattern == pattern && e.url == url) {
            return Ok(());
        }
        if self.entries.len() >= MAX_MIRRORS {
            return Err(format!("at most {MAX_MIRRORS} file servers"));
        }
        self.entries.push(Entry { pattern: pattern.into(), matches, url });
        self.revision += 1;
        Ok(())
    }

    /// `fileserver_remove <resources> [address]`: those added with this very pattern. Returns how many.
    pub fn remove(&mut self, pattern: &str, url: Option<&str>) -> Result<usize, String> {
        let url = url.map(Url::parse).transpose()?;
        let before = self.entries.len();
        self.entries.retain(|e| e.pattern != pattern || url.as_ref().is_some_and(|u| *u != e.url));
        let gone = before - self.entries.len();
        self.revision += u64::from(gone > 0);
        Ok(gone)
    }

    pub fn list(&self) -> Vec<String> {
        if self.entries.is_empty() {
            return vec!["file servers: none; players download from this server".into()];
        }
        self.entries.iter().map(|e| format!("file server for {}: {}", e.pattern, e.url)).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Goes up with every change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn rules(&self) -> Vec<Rule> {
        self.entries
            .iter()
            .map(|e| {
                let matches = e.matches.clone();
                Rule { url: e.url.clone(), has: Arc::new(move |resource| matches.is_match(resource)) }
            })
            .collect()
    }

    /// Runs one of [`COMMANDS`].
    pub fn command(&mut self, word: &str, args: &[String]) -> Vec<String> {
        let said = match (word, args) {
            ("fileserver_add", [pattern, url]) => self.add(pattern, url).map(|()| Vec::new()),
            ("fileserver_remove", [pattern, url @ ..]) if url.len() <= 1 => match self.remove(pattern, url.first().map(String::as_str)) {
                Ok(0) => Err(format!("there is no file server for {pattern:?} (fileserver_list shows them)")),
                other => other.map(|_| Vec::new()),
            },
            ("fileserver_list", []) => Ok(self.list()),
            _ => Err("usage: fileserver_add <resources> <address>, fileserver_remove <resources> [address] or fileserver_list, for example fileserver_add \".*\" \"https://files.example.com\"".into()),
        };
        said.unwrap_or_else(|e| vec![format!("Error: {e}")])
    }
}

pub fn check_ranges(v: &str) -> Result<(), String> {
    IpRanges::parse(v).map(drop).map_err(|e| format!("sv_proxyIPRanges: {e}"))
}

pub fn check_proxy_only(v: &str) -> Result<(), String> {
    is_on(v).map(drop).ok_or_else(|| format!("sv_httpFileServerProxyOnly is true or false, not {v:?}"))
}

fn is_on(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" | "" => Some(false),
        _ => None,
    }
}

/// Which proxies to believe, and whether files go only through them.
pub fn access(vars: &Convars) -> Access {
    Access {
        proxies: vars.value(RANGES).map_or_else(IpRanges::local, |v| IpRanges::parse(v).unwrap_or_default()),
        files_through_proxy_only: vars.value(PROXY_ONLY).and_then(is_on).unwrap_or(false),
    }
}

/// Whose forwarded game packets to believe: nobody's until the owner says so. A web proxy sets its headers; what a plain
/// UDP tunnel on this machine passes on is all the player's own words.
pub fn game_proxies(vars: &Convars) -> IpRanges {
    vars.value(RANGES).map_or_else(IpRanges::default, |v| IpRanges::parse(v).unwrap_or_default())
}

/// Whether `proxy` may pass on game packets, and for `player` ([`revived_net::udp::Socket::proxies`]).
pub fn may_speak(trusted: &IpRanges, proxy: IpAddr, player: Option<IpAddr>) -> bool {
    trusted.contains(proxy) && player.is_none_or(|p| sixm_assets::proxies::believable(p, proxy))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_are_added_listed_and_removed() {
        let mut f = FileServers::default();
        let mut run = |line: &str| {
            let words: Vec<String> = line.split(' ').map(str::to_string).collect();
            f.command(&words[0], &words[1..])
        };
        assert!(run("fileserver_list")[0].contains("none"));
        for ok in ["fileserver_add .* https://a.example/files", "fileserver_add .* https://a.example/files", "fileserver_add map-.*|cars https://b.example", "fileserver_add map-.*|cars https://c.example"] {
            assert_eq!(run(ok), Vec::<String>::new(), "{ok}");
        }
        assert_eq!(run("fileserver_list"), ["file server for .*: https://a.example/files", "file server for map-.*|cars: https://b.example", "file server for map-.*|cars: https://c.example"]);
        for bad in [
            "fileserver_add",
            "fileserver_add .*",
            "fileserver_add ( https://a.example",
            "fileserver_add )|( https://a.example",
            "fileserver_add a{1000}{1000}{1000} https://a.example",
            "fileserver_add .* ftp://a.example",
            "fileserver_add .* https://name:word@a.example",
            "fileserver_remove cars",
            "fileserver_remove .* https://b.example",
        ] {
            assert!(run(bad)[0].starts_with("Error:"), "{bad}");
        }
        assert_eq!(run("fileserver_remove map-.*|cars https://b.example"), Vec::<String>::new());
        assert_eq!(run("fileserver_list").len(), 2);
        // The whole name has to fit, whatever the pattern has in it.
        let rules = f.rules();
        let has = |i: usize, name: &str| (rules[i].has)(name);
        assert!(has(0, "anything") && has(1, "map-1") && has(1, "cars"));
        assert!(!has(1, "my-map-1") && !has(1, "cars2") && !has(1, "mycars"));
        for i in 0..MAX_MIRRORS - 2 {
            f.add(".*", &format!("https://m{i}.example")).unwrap();
        }
        assert!(f.add(".*", "https://one-more.example").is_err());
    }

    #[test]
    fn only_this_machine_is_trusted_until_told_otherwise() {
        use crate::convar::Kind;
        let mut vars = Convars::default();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let a = access(&vars);
        assert!(!a.files_through_proxy_only && a.proxies.contains(ip("127.0.0.1")) && !a.proxies.contains(ip("192.168.1.1")));
        assert!(may_speak(&a.proxies, ip("127.0.0.1"), Some(ip("25.1.2.3"))));
        assert!(!may_speak(&a.proxies, ip("192.168.1.1"), Some(ip("25.1.2.3"))));
        assert!(game_proxies(&vars).is_empty(), "what a tunnel here passes on is the player's own words");
        assert!(vars.set(Kind::Server, "sv_proxyIPRanges", "10.0.0.0/40").is_err());
        assert!(vars.set(Kind::Server, "sv_httpFileServerProxyOnly", "maybe").is_err());
        vars.set(Kind::Server, "sv_proxyIPRanges", "10.0.0.7/32").unwrap();
        vars.set(Kind::Server, "sv_httpFileServerProxyOnly", "true").unwrap();
        let a = access(&vars);
        assert_eq!(game_proxies(&vars), a.proxies);
        assert!(a.files_through_proxy_only && !a.proxies.contains(ip("127.0.0.1")));
        // Nobody far away is this machine: rcon and the like trust it.
        assert!(may_speak(&a.proxies, ip("10.0.0.7"), None) && !may_speak(&a.proxies, ip("10.0.0.7"), Some(ip("127.0.0.1"))));
        // Empty: nobody.
        vars.set(Kind::Server, "sv_proxyIPRanges", "").unwrap();
        assert!(!may_speak(&access(&vars).proxies, ip("127.0.0.1"), None));
    }
}
