//! SixM v0.6: dashboard operators, their passwords and their sessions.
//!
//! - **Operators** live in [`OPERATORS_FILE`], one per line: `name<TAB>role<TAB>argon2id hash`. The file is read
//!   again whenever it changes on disk, so removing a line (or changing a role or password) ends that
//!   operator's sessions at their next request. Writes are atomic (a temporary file, then a rename).
//! - **Passwords** are hashed with Argon2id ([`hash_password`]), the default the RustCrypto `argon2` crate
//!   recommends (19 MiB, 2 passes). Plain passwords are never stored, logged or audited.
//! - **Sessions** are 32 random bytes, sent to the browser once in an `HttpOnly; SameSite=Strict` cookie and
//!   kept here only as their SHA-256. Each has its own CSRF token, ends after [`IDLE_SECS`] without use or
//!   [`MAX_SESSION_SECS`] in all, and can be revoked (logout, a host revoking it, the server console's
//!   `dashboard_revoke`, or the operator's line changing).
//! - **Throttle**: [`MAX_FAILURES`] wrong passwords for a name lock it for [`LOCK_SECS`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use sha2::{Digest, Sha256};

/// Default operators file, in the server's data folder.
pub const OPERATORS_FILE: &str = "sixm-operators.txt";
/// A session ends after this long without a request.
pub const IDLE_SECS: u64 = 30 * 60;
/// A session ends this long after login, however busy.
pub const MAX_SESSION_SECS: u64 = 12 * 3600;
/// Wrong passwords for one name before it is locked.
pub const MAX_FAILURES: u32 = 5;
/// How long a locked name stays locked.
pub const LOCK_SECS: u64 = 60;
/// Shortest password accepted.
pub const MIN_PASSWORD: usize = 10;
/// Longest password accepted (Argon2 takes any length; this keeps requests small).
pub const MAX_PASSWORD: usize = 256;
/// Most operators.
pub const MAX_OPERATORS: usize = 64;
/// Most sessions at once (the oldest is dropped first).
pub const MAX_SESSIONS: usize = 256;
/// A setup PIN is good for this long.
pub const PIN_SECS: u64 = 15 * 60;

/// What an operator may do. The two never mix: a moderator has a fixed ceiling no ACE entry can lift
/// ([`super::ceiling`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Runs the server: console, resources, operators, audit, and everything a moderator does.
    Host,
    /// Looks after players: the player list, kicks, bans and performance.
    Moderator,
}

impl Role {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "host" => Some(Role::Host),
            "moderator" | "mod" => Some(Role::Moderator),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Host => "host",
            Role::Moderator => "moderator",
        }
    }

    /// The ACE group every operator of this role holds: `group.dashboard_host` or `group.dashboard_moderator`.
    pub fn group(self) -> String {
        format!("group.dashboard_{}", self.name())
    }
}

/// One operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operator {
    /// Lower case `a-z`, `0-9`, `_` and `-`, 1 to 32 bytes.
    pub name: String,
    pub role: Role,
    /// An Argon2 PHC string.
    pub hash: String,
}

impl Operator {
    /// Changes whenever the operator's line changes, so sessions made before the change stop working.
    pub fn fingerprint(&self) -> [u8; 32] {
        Sha256::new().chain_update(self.name.as_bytes()).chain_update([0]).chain_update(self.role.name()).chain_update([0]).chain_update(self.hash.as_bytes()).finalize().into()
    }

    /// The operator's own ACE principal, `operator.<name>`.
    pub fn principal(&self) -> String {
        format!("operator.{}", self.name)
    }
}

/// A valid operator name, lower-cased.
pub fn parse_name(s: &str) -> Result<String, String> {
    let n = s.trim().to_ascii_lowercase();
    if n.is_empty() || n.len() > 32 || !n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') {
        return Err("an operator name is 1 to 32 letters, digits, _ or -".into());
    }
    Ok(n)
}

/// `n` random bytes from the system.
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("the system random source");
    b
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// An Argon2id hash of `password` with a fresh salt.
pub fn hash_password(password: &str) -> Result<String, String> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(format!("a password needs at least {MIN_PASSWORD} characters"));
    }
    if password.len() > MAX_PASSWORD {
        return Err(format!("a password may have at most {MAX_PASSWORD} bytes"));
    }
    let salt = SaltString::encode_b64(&random::<16>()).map_err(|e| e.to_string())?;
    Argon2::default().hash_password(password.as_bytes(), &salt).map(|h| h.to_string()).map_err(|e| e.to_string())
}

/// `password` matches the PHC string `hash`.
pub fn verify_password(password: &str, hash: &str) -> bool {
    password.len() <= MAX_PASSWORD && PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// A hash no password matches, verified for unknown names so they take as long as known ones.
fn dummy_hash() -> &'static str {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DUMMY.get_or_init(|| hash_password(&hex(&random::<16>())).expect("a random password hashes"))
}

/// The operators file.
#[derive(Debug)]
pub struct Operators {
    path: PathBuf,
    list: Vec<Operator>,
    /// The file's modification time and length when last read, to notice edits.
    stamp: Option<(std::time::SystemTime, u64)>,
}

fn stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    std::fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())))
}

fn parse_file(text: &str) -> Result<Vec<Operator>, String> {
    let mut list: Vec<Operator> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = |why: &str| format!("{OPERATORS_FILE} line {}: {why}", i + 1);
        let mut f = line.split('\t');
        let (Some(name), Some(role), Some(hash), None) = (f.next(), f.next(), f.next(), f.next()) else {
            return Err(bad("expected name, role and hash separated by tabs"));
        };
        let name = parse_name(name).map_err(|e| bad(&e))?;
        let role = Role::parse(role).ok_or_else(|| bad("the role must be host or moderator"))?;
        PasswordHash::new(hash).map_err(|_| bad("the hash is not an Argon2 hash"))?;
        if list.iter().any(|o| o.name == name) {
            return Err(bad("this operator is listed twice"));
        }
        list.push(Operator { name, role, hash: hash.to_string() });
    }
    Ok(list)
}

impl Operators {
    /// Reads `path`; a missing file is an empty list. A bad line is an error (fail closed).
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, String> {
        let path = path.into();
        let list = match std::fs::read_to_string(&path) {
            Ok(t) => parse_file(&t)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Self { stamp: stamp(&path), path, list })
    }

    /// Reads the file again if it changed. A file that became unreadable or bad empties the list, which ends
    /// every session until it is fixed (fail closed). Returns an error to log.
    pub fn refresh(&mut self) -> Option<String> {
        let now = stamp(&self.path);
        if now == self.stamp {
            return None;
        }
        self.stamp = now;
        match Self::load(&self.path) {
            Ok(fresh) => {
                self.list = fresh.list;
                None
            }
            Err(e) => {
                self.list.clear();
                Some(format!("{e}; nobody can sign in to the dashboard until it is fixed"))
            }
        }
    }

    pub fn all(&self) -> &[Operator] {
        &self.list
    }

    pub fn get(&self, name: &str) -> Option<&Operator> {
        let name = name.to_ascii_lowercase();
        self.list.iter().find(|o| o.name == name)
    }

    pub fn has_host(&self) -> bool {
        self.list.iter().any(|o| o.role == Role::Host)
    }

    /// The operator if `password` is right. Unknown names cost the same time as known ones.
    pub fn verify(&self, name: &str, password: &str) -> Option<&Operator> {
        match self.get(name) {
            Some(o) => verify_password(password, &o.hash).then_some(o),
            None => {
                verify_password(password, dummy_hash());
                None
            }
        }
    }

    /// Adds an operator, or replaces the role and password of one with the same name.
    pub fn put(&mut self, name: &str, role: Role, password: &str) -> Result<(), String> {
        let name = parse_name(name)?;
        let hash = hash_password(password)?;
        let mut list = self.list.clone();
        match list.iter().position(|o| o.name == name) {
            Some(i) => list[i] = Operator { name, role, hash },
            None if list.len() >= MAX_OPERATORS => return Err(format!("at most {MAX_OPERATORS} operators")),
            None => list.push(Operator { name, role, hash }),
        }
        self.save(list)
    }

    /// Removes an operator. Removing the last host is refused, so the dashboard is never left without one.
    pub fn remove(&mut self, name: &str) -> Result<bool, String> {
        let name = name.to_ascii_lowercase();
        let mut list = self.list.clone();
        let before = list.len();
        list.retain(|o| o.name != name);
        if list.len() == before {
            return Ok(false);
        }
        if self.has_host() && !list.iter().any(|o| o.role == Role::Host) {
            return Err("the last host can't be removed (add another host first)".into());
        }
        self.save(list).map(|()| true)
    }

    fn save(&mut self, list: Vec<Operator>) -> Result<(), String> {
        let mut text = String::from("# SixM dashboard operators: name, role (host or moderator), Argon2 password hash. Tab-separated.\n");
        for o in &list {
            text.push_str(&format!("{}\t{}\t{}\n", o.name, o.role.name(), o.hash));
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &self.path)).map_err(|e| format!("can't save {}: {e}", self.path.display()))?;
        self.list = list;
        self.stamp = stamp(&self.path);
        Ok(())
    }
}

/// One signed-in browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// A short public id (not the token), for listing and revoking.
    pub id: String,
    pub operator: String,
    pub role: Role,
    /// Sent back in `X-CSRF-Token` on every change.
    pub csrf: String,
    pub created: u64,
    pub seen: u64,
    fingerprint: [u8; 32],
}

fn token_key(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// Compares without stopping at the first difference.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Every session, by the SHA-256 of its token.
#[derive(Debug, Default)]
pub struct Sessions {
    by_key: HashMap<[u8; 32], Session>,
}

impl Sessions {
    /// A new session for `op`. Returns the token for the cookie (shown nowhere else) and the session.
    pub fn create(&mut self, op: &Operator, now: u64) -> (String, Session) {
        if self.by_key.len() >= MAX_SESSIONS {
            if let Some(k) = self.by_key.iter().min_by_key(|(_, s)| s.seen).map(|(k, _)| *k) {
                self.by_key.remove(&k);
            }
        }
        let token = hex(&random::<32>());
        let s = Session {
            id: hex(&random::<6>()),
            operator: op.name.clone(),
            role: op.role,
            csrf: hex(&random::<32>()),
            created: now,
            seen: now,
            fingerprint: op.fingerprint(),
        };
        self.by_key.insert(token_key(&token), s.clone());
        (token, s)
    }

    /// The live session for `token`, touched. Ends it if it timed out or its operator changed or left.
    pub fn get(&mut self, token: &str, ops: &Operators, now: u64) -> Option<Session> {
        let key = token_key(token);
        let s = self.by_key.get_mut(&key)?;
        let current = ops.get(&s.operator).map(Operator::fingerprint);
        let alive = now.saturating_sub(s.seen) < IDLE_SECS
            && now.saturating_sub(s.created) < MAX_SESSION_SECS
            && current.is_some_and(|f| same(&f, &s.fingerprint));
        if !alive {
            self.by_key.remove(&key);
            return None;
        }
        s.seen = now;
        Some(s.clone())
    }

    /// Ends the session with this token. Returns whether there was one.
    pub fn end(&mut self, token: &str) -> bool {
        self.by_key.remove(&token_key(token)).is_some()
    }

    /// Ends every session of `operator` (`None`: everyone's). Returns how many ended.
    pub fn revoke_operator(&mut self, operator: Option<&str>) -> usize {
        let before = self.by_key.len();
        self.by_key.retain(|_, s| operator.is_some_and(|o| !s.operator.eq_ignore_ascii_case(o)));
        before - self.by_key.len()
    }

    /// Ends the session with this public id. Returns its operator.
    pub fn revoke_id(&mut self, id: &str) -> Option<String> {
        let key = self.by_key.iter().find(|(_, s)| s.id == id).map(|(k, _)| *k)?;
        self.by_key.remove(&key).map(|s| s.operator)
    }

    /// Live sessions, oldest first (timed-out ones are dropped).
    pub fn list(&mut self, now: u64) -> Vec<Session> {
        self.by_key.retain(|_, s| now.saturating_sub(s.seen) < IDLE_SECS && now.saturating_sub(s.created) < MAX_SESSION_SECS);
        let mut v: Vec<Session> = self.by_key.values().cloned().collect();
        v.sort_by_key(|s| (s.created, s.id.clone()));
        v
    }
}

/// Failed logins per name.
#[derive(Debug, Default)]
pub struct Throttle {
    failures: HashMap<String, (u32, u64)>,
}

impl Throttle {
    /// `Err(seconds left)` while `name` is locked.
    pub fn check(&self, name: &str, now: u64) -> Result<(), u64> {
        match self.failures.get(&name.to_ascii_lowercase()) {
            Some(&(n, until)) if n >= MAX_FAILURES && now < until => Err(until - now),
            _ => Ok(()),
        }
    }

    pub fn failed(&mut self, name: &str, now: u64) {
        if self.failures.len() > 4096 {
            self.failures.retain(|_, &mut (_, until)| now < until);
        }
        let e = self.failures.entry(name.to_ascii_lowercase()).or_insert((0, 0));
        if e.0 >= MAX_FAILURES && now >= e.1 {
            e.0 = 0; // the lock ran out: start counting again
        }
        e.0 += 1;
        e.1 = now + LOCK_SECS;
    }

    pub fn succeeded(&mut self, name: &str) {
        self.failures.remove(&name.to_ascii_lowercase());
    }
}

/// A one-time setup PIN: 8 digits, good for [`PIN_SECS`]. Creates a host operator from the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub code: String,
    pub until: u64,
}

impl Pin {
    pub fn new(now: u64) -> Self {
        let n = u64::from_le_bytes(random::<8>()) % 100_000_000;
        Self { code: format!("{n:08}"), until: now + PIN_SECS }
    }

    pub fn matches(&self, code: &str, now: u64) -> bool {
        now < self.until && same(self.code.as_bytes(), code.trim().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sixm-dash-auth-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn passwords_are_hashed_and_checked() {
        assert!(hash_password("short").is_err());
        let h = hash_password("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$"), "{h}");
        assert!(!h.contains("correct"));
        assert!(verify_password("correct horse battery", &h));
        assert!(!verify_password("correct horse batterY", &h));
        assert_ne!(h, hash_password("correct horse battery").unwrap(), "fresh salt each time");
    }

    #[test]
    fn operators_file_round_trips_and_fails_closed() {
        let d = dir("file");
        let path = d.join(OPERATORS_FILE);
        let mut ops = Operators::load(&path).unwrap();
        assert!(ops.all().is_empty() && !ops.has_host());
        ops.put("Alex", Role::Host, "a long host password").unwrap();
        ops.put("kim", Role::Moderator, "a long mod password").unwrap();
        assert!(parse_name("bad name").is_err() && ops.put("x y", Role::Host, "a long password").is_err());
        let again = Operators::load(&path).unwrap();
        assert_eq!(again.all(), ops.all());
        assert_eq!(again.verify("ALEX", "a long host password").map(|o| o.role), Some(Role::Host));
        assert!(again.verify("alex", "wrong password!").is_none() && again.verify("nobody", "a long host password").is_none());
        assert_eq!(ops.remove("alex"), Err("the last host can't be removed (add another host first)".into()));
        assert_eq!(ops.remove("kim"), Ok(true));
        assert_eq!(ops.remove("kim"), Ok(false));
        // A bad line stops the load, and a refresh that finds one empties the list.
        std::fs::write(&path, "alex\thost\tnot-a-hash\n").unwrap();
        assert!(Operators::load(&path).unwrap_err().contains("line 1"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        ops.stamp = None;
        assert!(ops.refresh().is_some() && ops.all().is_empty());
    }

    #[test]
    fn sessions_time_out_and_follow_the_operator() {
        let d = dir("sessions");
        let mut ops = Operators::load(d.join(OPERATORS_FILE)).unwrap();
        ops.put("alex", Role::Host, "a long host password").unwrap();
        ops.put("kim", Role::Moderator, "a long mod password").unwrap();
        let mut s = Sessions::default();
        let (t1, a) = s.create(ops.get("alex").unwrap(), 1000);
        let (t2, _) = s.create(ops.get("kim").unwrap(), 1000);
        assert_eq!(s.get(&t1, &ops, 1000 + IDLE_SECS - 1).map(|x| x.id), Some(a.id.clone()));
        assert!(s.get("not a token", &ops, 1000).is_none());
        // Idle too long.
        assert!(s.get(&t2, &ops, 1000 + IDLE_SECS).is_none());
        // Busy, but past the absolute limit.
        let mut t = 1000;
        while t < 1000 + MAX_SESSION_SECS - 600 {
            t += 600;
            assert!(s.get(&t1, &ops, t).is_some());
        }
        assert!(s.get(&t1, &ops, 1000 + MAX_SESSION_SECS).is_none());
        // A password change ends the operator's sessions.
        let (t3, _) = s.create(ops.get("kim").unwrap(), 5000);
        ops.put("kim", Role::Moderator, "another long password").unwrap();
        assert!(s.get(&t3, &ops, 5001).is_none());
        // Revocation by operator and by id.
        let (t4, _) = s.create(ops.get("kim").unwrap(), 6000);
        let (t5, e) = s.create(ops.get("alex").unwrap(), 6000);
        assert_eq!(s.revoke_operator(Some("KIM")), 1);
        assert!(s.get(&t4, &ops, 6001).is_none() && s.get(&t5, &ops, 6001).is_some());
        assert_eq!(s.revoke_id(&e.id).as_deref(), Some("alex"));
        assert!(s.get(&t5, &ops, 6002).is_none());
    }

    #[test]
    fn throttle_locks_a_name_after_failures() {
        let mut t = Throttle::default();
        for _ in 0..MAX_FAILURES {
            assert!(t.check("kim", 10).is_ok());
            t.failed("Kim", 10);
        }
        assert_eq!(t.check("KIM", 11), Err(LOCK_SECS - 1));
        assert!(t.check("kim", 10 + LOCK_SECS).is_ok());
        t.failed("kim", 10 + LOCK_SECS);
        assert!(t.check("kim", 11 + LOCK_SECS).is_ok(), "counting starts again after a lock");
        t.succeeded("kim");
        assert!(t.check("other", 11).is_ok());
    }

    #[test]
    fn pins_expire() {
        let p = Pin::new(100);
        assert_eq!(p.code.len(), 8);
        assert!(p.matches(&format!(" {} ", p.code), 100 + PIN_SECS - 1));
        assert!(!p.matches(&p.code, 100 + PIN_SECS) && !p.matches("00000000x", 100));
    }
}
