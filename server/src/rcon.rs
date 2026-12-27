//! SixM: the remote console (docs/sixm/console.md#remote-console), written from the public description of Quake's
//! `rcon`, which FiveM's `rcon_password` turns on and existing remote console tools speak.
//!
//! A request is one datagram to the game port: four `0xff` bytes and `rcon <password> <command>`. The answer is one or
//! more datagrams of four `0xff` bytes, `print ` and text. Nothing is encrypted, so this module is strict:
//!
//! - Off until [`PASSWORD`] is set, and [`check_password`] refuses weak ones.
//! - Only this machine is answered, and addresses in [`ALLOWED`]. Others hear nothing, not even that it is on.
//! - Wrong passwords lock their address out for longer and longer, all addresses together have a budget, and commands
//!   have a rate limit. Passwords are compared as hashes, in constant time.
//! - Every command and lockout goes to the log and the audit log, without values of convars and without passwords.
//!
//! It holds no socket and no clock: the caller passes datagrams and the time, and runs what [`Rcon::request`] returns.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv6Addr};

use sha2::{Digest, Sha256};

use crate::limiters::Rate;

/// The password's convar, under FiveM's name. Empty: the remote console is off.
pub const PASSWORD: &str = "rcon_password";
/// Addresses and networks that may use it besides this machine.
pub const ALLOWED: &str = "sixm_rconallowed";
/// [`ALLOWED`] as the docs write it.
pub const ALLOWED_NAME: &str = "sixm_rconAllowed";

/// Shortest password.
pub const MIN_PASSWORD: usize = 12;
/// A password has at least this many different characters.
const MIN_DIFFERENT: usize = 6;
/// Wrong passwords from one address before it is locked out.
pub const MAX_WRONG: u32 = 5;
/// The first lockout. Each one after it is twice as long, up to [`MAX_LOCKOUT_S`].
pub const LOCKOUT_S: u64 = 60;
pub const MAX_LOCKOUT_S: u64 = 3600;
/// Wrong passwords a minute from all other machines together. Past it none is heard until the minute is over.
pub const MAX_WRONG_ALL: u32 = 60;
/// Commands a second, and at once after a pause.
pub const RATE: f64 = 5.0;
pub const BURST: f64 = 20.0;
/// Addresses remembered. Past it, new ones are not heard until old ones are forgotten.
const MAX_ADDRESSES: usize = 4096;
/// Wrong passwords are forgotten after this long without one.
const FORGET_S: u64 = 2 * MAX_LOCKOUT_S;
/// Longest command, in bytes.
pub const MAX_COMMAND: usize = 1024;
/// Longest answer, in bytes. The rest is cut, and says so.
pub const MAX_ANSWER: usize = 16 * 1024;
/// Text in one datagram.
const CHUNK: usize = 1100;

const HEAD: &[u8] = &revived_net::RCON_HEAD;
/// What people and tools use first. A password that is one of these with digits or signs around it is refused.
const COMMON: &[&str] = &["password", "passwort", "changeme", "administrator", "rconpassword", "rconpasswort", "qwertyuiop", "letmein", "fivemserver", "sixmserver", "yourpassword", "supersecret"];

/// Whether `v` may be the password. The error never holds it.
pub fn check_password(v: &str) -> Result<(), String> {
    let refuse = |why: &str| Err(format!("{PASSWORD} is refused, and the remote console stays as it was: {why}"));
    if v.is_empty() {
        return Ok(()); // off
    }
    if !v.bytes().all(|b| b.is_ascii_graphic() && b != b'"') {
        return refuse("use letters, digits and signs, without spaces, quotes or accents");
    }
    if v.len() < MIN_PASSWORD {
        return refuse(&format!("it needs at least {MIN_PASSWORD} characters"));
    }
    let different: std::collections::BTreeSet<u8> = v.bytes().map(|b| b.to_ascii_lowercase()).collect();
    if different.len() < MIN_DIFFERENT || v.bytes().all(|b| b.is_ascii_digit()) {
        return refuse(&format!("it needs at least {MIN_DIFFERENT} different characters, and not only digits"));
    }
    let steps = v.as_bytes().windows(2).filter(|w| w[1].wrapping_sub(w[0]) <= 1).count();
    let core: String = v.to_ascii_lowercase().chars().filter(char::is_ascii_alphabetic).collect();
    if steps * 4 >= (v.len() - 1) * 3 || COMMON.contains(&core.as_str()) {
        return refuse("it is too easy to guess");
    }
    Ok(())
}

/// Who may use the remote console: this machine always, and these networks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allowed(Vec<(IpAddr, u8)>);

impl Allowed {
    /// Addresses and networks (`25.1.2.3`, `10.0.0.0/8`) between commas or spaces.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut out = Vec::new();
        for word in text.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
            let (ip, bits) = word.split_once('/').map_or((word, None), |(ip, b)| (ip, Some(b)));
            let parsed = ip.parse::<IpAddr>().ok().and_then(|ip| {
                let max = if ip.is_ipv4() { 32 } else { 128 };
                let bits = bits.map_or(Some(max), |b| b.parse().ok().filter(|b| *b <= max))?;
                Some((ip, bits))
            });
            let Some(net) = parsed else {
                return Err(format!("{ALLOWED_NAME}: {word:?} is not an address or a network such as 10.0.0.0/8"));
            };
            if net.1 == 0 {
                return Err(format!("{ALLOWED_NAME}: {word} would let every address try; name the ones you use"));
            }
            out.push(net);
        }
        if out.len() > 64 {
            return Err(format!("{ALLOWED_NAME}: at most 64 addresses"));
        }
        Ok(Self(out))
    }

    pub fn has(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        ip.is_loopback() || self.0.iter().any(|(net, bits)| within(ip, *net, *bits))
    }
}

fn within(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => (u32::from(a) ^ u32::from(b)).checked_shr(32 - u32::from(bits)).unwrap_or(0) == 0,
        (IpAddr::V6(a), IpAddr::V6(b)) => (u128::from(a) ^ u128::from(b)).checked_shr(128 - u32::from(bits)).unwrap_or(0) == 0,
        _ => false,
    }
}

/// Whose wrong passwords count together: an IPv4 address, or an IPv6 /64, which one person has all of.
fn who(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(a) => Ipv6Addr::from(u128::from(a) & !u128::from(u64::MAX)).into(),
        v4 => v4,
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Tries {
    wrong: u32,
    lockouts: u32,
    until: u64,
    last: u64,
}

/// What to do with a datagram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Say nothing: off, not allowed, locked out or not a request.
    Silent,
    /// The password was wrong. `locked`: for how many seconds the address is locked out now, if it is.
    Wrong { locked: Option<u64> },
    /// The password was right, but the command can't run: tell them why.
    Refused(&'static str),
    /// Run this line and answer with what it printed.
    Run(String),
}

/// The guard in front of the console.
#[derive(Debug, Default)]
pub struct Rcon {
    tries: BTreeMap<IpAddr, Tries>,
    /// The minute, and wrong passwords from other machines in it.
    minute: (u64, u32),
    /// Commands that may run now, and when that was counted (µs).
    tokens: Option<(f64, u64)>,
    /// `rateLimiter_rcon_*`; `None`: [`RATE`] and [`BURST`].
    pub limit: Option<Rate>,
}

impl Rcon {
    /// One datagram from `ip` at `now_us`. `password` and `allowed` are the convars' values.
    pub fn request(&mut self, datagram: &[u8], ip: IpAddr, password: &str, allowed: &str, now_us: u64) -> Request {
        // An IPv4 address that reached an IPv6 socket.
        let ip = ip.to_canonical();
        // Checked when set, but never trust an empty or weak one here either.
        if password.is_empty() || check_password(password).is_err() || !Allowed::parse(allowed).unwrap_or_default().has(ip) {
            return Request::Silent;
        }
        let Some((given, command)) = parse(datagram) else { return Request::Silent };
        let now = now_us / 1_000_000;
        self.tries.retain(|_, t| now < t.until || now.saturating_sub(t.last) < FORGET_S);
        let key = who(ip);
        if self.tries.get(&key).is_some_and(|t| now < t.until) {
            return Request::Silent;
        }
        if self.minute.0 != now / 60 {
            self.minute = (now / 60, 0);
        }
        // Neither stops this machine: nobody else can use it up.
        let full = self.tries.len() >= MAX_ADDRESSES && !self.tries.contains_key(&key);
        if !ip.is_loopback() && (full || self.minute.1 >= MAX_WRONG_ALL) {
            return Request::Silent;
        }
        if !same(given, password) {
            self.minute.1 += u32::from(!ip.is_loopback());
            let t = self.tries.entry(key).or_default();
            t.last = now;
            t.wrong += 1;
            if t.wrong < MAX_WRONG {
                return Request::Wrong { locked: None };
            }
            let secs = LOCKOUT_S.saturating_mul(1 << t.lockouts.min(16)).min(MAX_LOCKOUT_S);
            (t.wrong, t.lockouts, t.until) = (0, t.lockouts + 1, now + secs);
            return Request::Wrong { locked: Some(secs) };
        }
        self.tries.remove(&key);
        let limit = self.limit.unwrap_or(Rate { rate: RATE, burst: BURST });
        let (had, at) = self.tokens.unwrap_or((limit.burst, now_us));
        let have = (had + now_us.saturating_sub(at) as f64 / 1e6 * limit.rate).min(limit.burst);
        if have < 1.0 {
            self.tokens = Some((have, now_us));
            return Request::Refused("Error: too many commands at once; wait a moment.");
        }
        self.tokens = Some((have - 1.0, now_us));
        let command = command.trim();
        if command.is_empty() {
            return Request::Refused("Error: no command.");
        }
        if command.len() > MAX_COMMAND || command.chars().any(char::is_control) {
            return Request::Refused("Error: a command is one line of at most 1024 bytes.");
        }
        Request::Run(command.to_string())
    }
}

/// The password and the command in a request.
fn parse(datagram: &[u8]) -> Option<(&str, &str)> {
    let text = std::str::from_utf8(datagram.strip_prefix(HEAD)?).ok()?.trim_end_matches(['\0', '\r', '\n']);
    let (word, rest) = text.split_once(' ')?;
    if !word.eq_ignore_ascii_case("rcon") {
        return None;
    }
    let rest = rest.trim_start();
    // Some tools quote the password.
    if let Some((password, command)) = rest.strip_prefix('"').and_then(|r| r.split_once('"')) {
        return Some((password, command));
    }
    Some(rest.split_once(' ').unwrap_or((rest, "")))
}

/// Whether both are the same, in a time that says nothing about where they differ or how long they are.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (Sha256::digest(a.as_bytes()), Sha256::digest(b.as_bytes()));
    std::hint::black_box(a.iter().zip(b.iter()).fold(0u8, |d, (x, y)| d | (x ^ y))) == 0
}

/// The datagrams that carry `lines` back.
pub fn answer(lines: &[String]) -> Vec<Vec<u8>> {
    let mut text = lines.join("\n");
    text.push('\n');
    if text.len() > MAX_ANSWER {
        text.truncate(text.floor_char_boundary(MAX_ANSWER));
        text.push_str("\n(cut: the rest is in the server's own console)\n");
    }
    let (mut out, mut rest) = (Vec::new(), text.as_str());
    while !rest.is_empty() {
        let (now, later) = rest.split_at(rest.floor_char_boundary(CHUNK));
        out.push([HEAD, b"print ", now.as_bytes()].concat());
        rest = later;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "Blue-Heron7-crate";
    const HERE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    const S: u64 = 1_000_000;

    fn ask(password: &str, command: &str) -> Vec<u8> {
        [HEAD, format!("rcon {password} {command}").as_bytes()].concat()
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn weak_passwords_are_refused_without_being_repeated() {
        for good in [GOOD, "correct_horse_battery", "x7#kQ!mz92pL", "9f86d081884c7d65"] {
            check_password(good).unwrap();
        }
        for bad in ["short1!", "aaaaaaaaaaaa", "abababababab", "123456789012", "918273645546", "abcdefghijkl", "Password123!", "changeme2026", "11223344556677a", "has a space in", "quote\"quote\"q", "pässwörter-1234"] {
            let e = check_password(bad).unwrap_err();
            assert!(!e.contains(bad), "{e}");
        }
        check_password("").unwrap();
    }

    #[test]
    fn it_is_off_without_a_password_and_for_other_machines() {
        let mut r = Rcon::default();
        assert_eq!(r.request(&ask("", "status"), HERE, "", "", 0), Request::Silent);
        assert_eq!(r.request(&ask("short", "status"), HERE, "short", "", 0), Request::Silent);
        assert_eq!(r.request(&ask(GOOD, "status"), HERE, GOOD, "", 0), Request::Run("status".into()));
        assert_eq!(r.request(&ask(GOOD, "status"), ip("::ffff:127.0.0.1"), GOOD, "", 0), Request::Run("status".into()));
        assert_eq!(r.request(&ask(GOOD, "status"), ip("25.1.2.3"), GOOD, "", 0), Request::Silent);
        assert_eq!(r.request(&ask(GOOD, "status"), ip("25.1.2.3"), GOOD, "10.0.0.0/8, 25.1.2.3", 0), Request::Run("status".into()));
        assert_eq!(r.request(&ask(GOOD, "status"), ip("10.200.0.1"), GOOD, "10.0.0.0/8 25.1.2.3", 0), Request::Run("status".into()));
        assert_eq!(r.request(&ask(GOOD, "status"), ip("11.0.0.1"), GOOD, "10.0.0.0/8 25.1.2.3", 0), Request::Silent);
        assert_eq!(r.request(&ask(GOOD, "status"), ip("fd00::5"), GOOD, "fd00::/64", 0), Request::Run("status".into()));
        for bad in ["home", "10.0.0.0/33", "0.0.0.0/0", "::/0", "10.0.0.1/", "1.2.3"] {
            assert!(Allowed::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn guessing_locks_the_address_out_for_longer_each_time() {
        let mut r = Rcon::default();
        let mut now = 0;
        for expected in [60, 120, 240, 480, 960, 1920, 3600, 3600] {
            for n in 1..=MAX_WRONG {
                let locked = (n == MAX_WRONG).then_some(expected);
                assert_eq!(r.request(&ask("guess", "status"), HERE, GOOD, "", now), Request::Wrong { locked });
            }
            // Locked out: nothing is heard, the right password included.
            assert_eq!(r.request(&ask(GOOD, "status"), HERE, GOOD, "", now + (expected - 1) * S), Request::Silent);
            now += expected * S;
        }
        // The right password starts over.
        assert_eq!(r.request(&ask(GOOD, "status"), HERE, GOOD, "", now), Request::Run("status".into()));
        assert_eq!(r.request(&ask("guess", "status"), HERE, GOOD, "", now), Request::Wrong { locked: None });
    }

    #[test]
    fn many_addresses_together_get_a_few_guesses_a_minute_and_this_machine_still_works() {
        let mut r = Rcon::default();
        let (net, mut heard) = ("10.0.0.0/8, fd00::/16", 0);
        // 80 minutes of guesses, twenty a second, each from another address.
        for n in 0..4_800_000u32 / 50 {
            let from = IpAddr::from((0x0a00_0000 + n).to_be_bytes());
            if r.request(&ask(&format!("guess{n}"), "status"), from, GOOD, net, u64::from(n) * 50_000) != Request::Silent {
                heard += 1;
            }
        }
        assert!(heard <= 80 * MAX_WRONG_ALL && heard >= MAX_WRONG_ALL, "{heard}");

        assert_eq!(r.tries.len(), MAX_ADDRESSES, "full");
        assert_eq!(r.request(&ask(GOOD, "status"), HERE, GOOD, net, 4800 * S), Request::Run("status".into()), "for others only");
        // One IPv6 network is one guesser.
        let mut r = Rcon::default();
        let heard = (0..100u32).filter(|n| r.request(&ask("guess", "x"), ip(&format!("fd00::{n:x}")), GOOD, net, 0) != Request::Silent).count();
        assert_eq!(heard, MAX_WRONG as usize);
        assert_eq!(r.request(&ask(GOOD, "status"), HERE, GOOD, net, 0), Request::Run("status".into()));
    }

    #[test]
    fn commands_have_a_rate_and_one_line() {
        let mut r = Rcon::default();
        let ran = (0..100).filter(|_| matches!(r.request(&ask(GOOD, "status"), HERE, GOOD, "", 0), Request::Run(_))).count();
        assert_eq!(ran, BURST as usize);
        assert!(matches!(r.request(&ask(GOOD, "status"), HERE, GOOD, "", 0), Request::Refused(_)));
        assert!(matches!(r.request(&ask(GOOD, "status"), HERE, GOOD, "", S), Request::Run(_)));
        for bad in ["", "status\nquit", &"x".repeat(MAX_COMMAND + 1)] {
            assert!(matches!(r.request(&ask(GOOD, bad), HERE, GOOD, "", 60 * S), Request::Refused(_)));
        }
    }

    #[test]
    fn requests_are_read_as_other_tools_write_them() {
        assert_eq!(parse(b"\xff\xff\xff\xffrcon pw say hi\n\0"), Some(("pw", "say hi")));
        assert_eq!(parse(b"\xff\xff\xff\xffrcon \"pw\" say \"hi\""), Some(("pw", " say \"hi\"")));
        assert_eq!(parse(b"\xff\xff\xff\xffrcon pw"), Some(("pw", "")));
        for bad in [&b"rcon pw x"[..], b"\xff\xff\xff\xffgetinfo xxx", b"\xff\xff\xff\xffrcon", b"\xff\xff\xff\xffrcon \xfe x", b""] {
            assert_eq!(parse(bad), None);
        }
    }

    #[test]
    fn long_answers_are_cut_into_whole_characters() {
        let got = answer(&["é".repeat(20_000)]);
        assert!(got.iter().all(|d| d.len() < 1200 && d.starts_with(b"\xff\xff\xff\xffprint ")));
        let text: String = got.iter().map(|d| std::str::from_utf8(&d[10..]).unwrap()).collect();
        assert!(text.len() < MAX_ANSWER + 100 && text.ends_with("own console)\n"));
        assert_eq!(answer(&[]), [b"\xff\xff\xff\xffprint \n".to_vec()]);
    }
}
