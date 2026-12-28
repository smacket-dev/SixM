//! The server's public pages for tools and server lists, under FiveM's paths: `/info.json`, `/players.json` and
//! `/dynamic.json`, on the asset server's port (docs/sixm/server-info.md).
//!
//! The game loop writes the bodies ([`Pages::set`]) and connections only copy them out, so a flood of requests costs the
//! loop nothing. Each address has a budget for each page ([`Rate`]). [`Paranoia`] is FiveM's `sv_requestParanoia`.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::http::Head;
use crate::proxies::Caller;

/// The paths, in the order of [`Content::bodies`] and [`Content::rates`].
pub const PATHS: [&str; 3] = ["/info.json", "/players.json", "/dynamic.json"];
/// How long `sv_requestParanoia` keeps an address out.
pub const BLOCK_FOR: Duration = Duration::from_secs(600);
/// Addresses followed at once. Past it, the ones with the fullest budgets make room, or new ones wait.
const MAX_ADDRESSES: usize = 4096;

/// `rate` requests a second on average, `burst` at once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rate {
    pub rate: f64,
    pub burst: f64,
}

/// FiveM's default for these pages.
pub const DEFAULT_RATE: Rate = Rate { rate: 4.0, burst: 10.0 };

/// FiveM's `sv_requestParanoia`, 0 to 3.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Paranoia(pub u8);

impl Paranoia {
    /// Whether a request with these headers gets its address blocked. A trusted proxy may say that it is one.
    fn blocks(self, head: &Head, from: Caller) -> bool {
        (self.0 >= 1 && matches!(from, Caller::Direct(_)) && head.header("via").is_some()) || (self.0 >= 2 && head.header("upgrade-insecure-requests").is_some())
    }
}

/// What is served now.
#[derive(Clone, Debug, PartialEq)]
pub struct Content {
    /// JSON for each of [`PATHS`]; `None`: the pages are off.
    pub bodies: Option<[Arc<str>; 3]>,
    pub rates: [Rate; 3],
    pub paranoia: Paranoia,
}

impl Default for Content {
    fn default() -> Self {
        Self { bodies: None, rates: [DEFAULT_RATE; 3], paranoia: Paranoia::default() }
    }
}

#[derive(Debug, Default)]
struct Guard {
    /// Tokens left and when that was, for each address and page.
    budgets: HashMap<(IpAddr, usize), (f64, Instant)>,
    blocked: HashMap<IpAddr, Instant>,
}

/// The pages and who may ask for them.
#[derive(Debug, Default)]
pub struct Pages {
    content: RwLock<Content>,
    guard: Mutex<Guard>,
}

/// An answer to a request.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Body(Arc<str>),
    TooMany,
    Nope,
    /// Close the connection without a word.
    Close,
}

/// One caller: an IPv4 address, or the /64 network one IPv6 customer has.
fn caller(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6(Ipv6Addr::from_bits(v6.to_bits() & !u128::from(u64::MAX))),
        v4 => v4,
    }
}

impl Pages {
    /// Serves `content` from now on.
    pub fn set(&self, content: Content) {
        let mut now = self.content.write().unwrap_or_else(|e| e.into_inner());
        if content.paranoia < now.paranoia {
            self.guard.lock().unwrap_or_else(|e| e.into_inner()).blocked.clear();
        }
        *now = content;
    }

    /// Whether `sv_requestParanoia` keeps this address out of the whole port now.
    pub fn blocked(&self, ip: IpAddr, now: Instant) -> bool {
        let mut g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        if g.blocked.is_empty() {
            return false;
        }
        let ip = caller(ip);
        let out = g.blocked.get(&ip).is_some_and(|until| *until > now);
        if !out {
            g.blocked.remove(&ip);
        }
        out
    }

    /// The answer to a GET of `path`; `None`: this isn't about these pages.
    pub fn answer(&self, from: Caller, path: &str, head: &Head, now: Instant) -> Option<Answer> {
        let content = self.content.read().unwrap_or_else(|e| e.into_inner()).clone();
        let path = path.split('?').next().unwrap_or_default();
        let page = PATHS.iter().position(|p| *p == path);
        let paranoia = content.paranoia;
        let ip = from.ip();
        if paranoia.blocks(head, from) {
            // A proxy speaks for everyone behind it, so neither a trusted one nor this machine is ever locked out.
            if !matches!(from, Caller::Proxy(_)) && !ip.to_canonical().is_loopback() {
                self.guard.lock().unwrap_or_else(|e| e.into_inner()).block(caller(ip), now);
            }
            return Some(if paranoia.0 >= 3 { Answer::Close } else { Answer::Nope });
        }
        let (page, bodies) = (page?, content.bodies?);
        if !matches!(from, Caller::Proxy(_)) && !self.guard.lock().unwrap_or_else(|e| e.into_inner()).take(caller(ip), page, content.rates[page], now) {
            return Some(Answer::TooMany);
        }
        Some(if paranoia.0 >= 2 { Answer::Nope } else { Answer::Body(bodies[page].clone()) })
    }
}

impl Guard {
    fn block(&mut self, ip: IpAddr, now: Instant) {
        if self.blocked.len() >= MAX_ADDRESSES {
            self.blocked.retain(|_, until| *until > now);
        }
        if self.blocked.len() < MAX_ADDRESSES || self.blocked.contains_key(&ip) {
            self.blocked.insert(ip, now + BLOCK_FOR);
        }
    }

    fn take(&mut self, ip: IpAddr, page: usize, r: Rate, now: Instant) -> bool {
        let full = |tokens: f64, at: Instant| (tokens + now.saturating_duration_since(at).as_secs_f64() * r.rate).min(r.burst);
        if self.budgets.len() >= MAX_ADDRESSES && !self.budgets.contains_key(&(ip, page)) {
            // A full budget needs no entry. The others stay: forgetting one would give it a new budget.
            self.budgets.retain(|_, (tokens, at)| full(*tokens, *at) < r.burst);
            if self.budgets.len() >= MAX_ADDRESSES {
                return false;
            }
        }
        let e = self.budgets.entry((ip, page)).or_insert((r.burst, now));
        *e = (full(e.0, e.1), now);
        let ok = e.0 >= 1.0;
        e.0 -= f64::from(u8::from(ok));
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(paranoia: u8) -> Pages {
        let p = Pages::default();
        p.set(Content { bodies: Some(["info".into(), "players".into(), "dynamic".into()]), paranoia: Paranoia(paranoia), ..Content::default() });
        p
    }

    fn head(extra: &str) -> Head {
        Head::parse(format!("GET / HTTP/1.1\r\nHost: x\r\n{extra}\r\n").as_bytes()).unwrap()
    }

    const IP: &str = "25.1.2.3";

    #[test]
    fn each_address_has_a_budget_for_each_page() {
        let (p, h, t) = (pages(0), head(""), Instant::now());
        let get = |ip: &str, path: &str, at: Instant| p.answer(Caller::Direct(ip.parse().unwrap()), path, &h, at);
        let ok = (0..1000).filter(|_| get(IP, "/info.json", t) == Some(Answer::Body("info".into()))).count();
        assert_eq!(ok, 10);
        assert_eq!(get(IP, "/info.json?now", t), Some(Answer::TooMany));
        assert_eq!(get(IP, "/players.json?x=1", t), Some(Answer::Body("players".into())));
        assert_eq!(get("25.1.2.4", "/info.json", t), Some(Answer::Body("info".into())));
        // Four more a second. An address written as IPv6 is the same one.
        let later = t + Duration::from_secs(1);
        assert_eq!((0..100).filter(|_| get("::ffff:25.1.2.3", "/info.json", later) != Some(Answer::TooMany)).count(), 4);
        // One IPv6 network is one caller.
        let ok = (0..100).filter(|i| get(&format!("2001:db8::{i:x}"), "/info.json", t) != Some(Answer::TooMany)).count();
        assert_eq!(ok, 10);
        assert_eq!(get(IP, "/other.json", t), None);
        assert_eq!(get(IP, "/info.json/", t), None);
    }

    #[test]
    fn a_flood_from_many_addresses_stays_small() {
        let (p, h, t) = (pages(0), head(""), Instant::now());
        for i in 0..20_000u32 {
            p.answer(Caller::Direct(IpAddr::V4(i.into())), "/info.json", &h, t);
        }
        assert_eq!(p.guard.lock().unwrap().budgets.len(), MAX_ADDRESSES);
        assert_eq!(p.answer(Caller::Direct(IP.parse().unwrap()), "/info.json", &h, t), Some(Answer::TooMany));
        // Their budgets fill up, and there is room again.
        assert_eq!(p.answer(Caller::Direct(IP.parse().unwrap()), "/info.json", &h, t + Duration::from_secs(1)), Some(Answer::Body("info".into())));
        assert_eq!(p.guard.lock().unwrap().budgets.len(), 1);
    }

    #[test]
    fn paranoia_blocks_proxies_then_browsers_then_says_nothing() {
        let (ip, t): (IpAddr, _) = (IP.parse().unwrap(), Instant::now());
        let (plain, via, browser) = (head(""), head("Via: 1.1 proxy\r\n"), head("Upgrade-Insecure-Requests: 1\r\n"));
        let ask = |p: &Pages, h: &Head| p.answer(Caller::Direct(ip), "/info.json", h, t);
        let body = Some(Answer::Body("info".into()));
        let p = pages(0);
        assert!([&plain, &via, &browser].iter().all(|h| ask(&p, h) == body) && !p.blocked(ip, t));
        let p = pages(1);
        assert_eq!((ask(&p, &browser), ask(&p, &via)), (body, Some(Answer::Nope)));
        assert!(p.blocked(ip, t) && p.blocked(ip, t + BLOCK_FOR / 2) && !p.blocked(ip, t + BLOCK_FOR));
        let p = pages(2);
        assert_eq!(ask(&p, &plain), Some(Answer::Nope));
        assert!(!p.blocked(ip, t));
        assert_eq!((ask(&p, &browser), p.blocked(ip, t)), (Some(Answer::Nope), true));
        // Turning it down lets everyone back in.
        p.set(Content::default());
        assert!(!p.blocked(ip, t));
        let p = pages(3);
        assert_eq!((ask(&p, &plain), ask(&p, &via)), (Some(Answer::Nope), Some(Answer::Close)));
        // Any request counts, and this machine is refused but never locked out.
        let here: IpAddr = "::1".parse().unwrap();
        assert_eq!(p.answer(Caller::Direct(here), "/sixm/assets/v1/manifest", &via, t), Some(Answer::Close));
        assert!(!p.blocked(here, t));
    }

    #[test]
    fn behind_a_trusted_proxy_each_caller_counts_for_itself() {
        let (ip, t): (IpAddr, _) = (IP.parse().unwrap(), Instant::now());
        let via = head("Via: 1.1 Caddy\r\n");
        let p = pages(1);
        let ok = |from: Caller| (0..100).filter(|_| matches!(p.answer(from, "/info.json", &via, t), Some(Answer::Body(_)))).count();
        assert_eq!(ok(Caller::Behind(ip)), 10, "a trusted proxy's Via is no reason to block");
        assert_eq!(ok(Caller::Behind("25.1.2.4".parse().unwrap())), 10);
        assert_eq!(ok(Caller::Proxy("10.0.0.1".parse().unwrap())), 100, "the proxy's own requests have no budget");
        assert!(!p.blocked(ip, t));
        // Someone who gets blocked through the proxy is, and the proxy isn't.
        let p = pages(2);
        let browser = head("Upgrade-Insecure-Requests: 1\r\n");
        p.answer(Caller::Behind(ip), "/info.json", &browser, t);
        p.answer(Caller::Proxy("10.0.0.1".parse().unwrap()), "/info.json", &browser, t);
        assert_eq!((p.blocked(ip, t), p.blocked("10.0.0.1".parse().unwrap(), t)), (true, false));
    }

    #[test]
    fn without_pages_the_paths_are_not_ours() {
        assert_eq!(Pages::default().answer(Caller::Direct(IP.parse().unwrap()), "/info.json", &head(""), Instant::now()), None);
    }
}
