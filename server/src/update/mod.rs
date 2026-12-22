//! SixM v0.6: safe dedicated-server updates, off by default (`update_source = ""`). See docs/sixm/updates.md.
//!
//! The operator points `update_source` at an https address or a folder that holds a signed release list
//! ([`Manifest`], `sixm-update.txt` with its signature in `sixm-update.txt.sig`) and the archives it names, and
//! puts the public key that signs it in `update_key`. SixM runs no update service and ships no key.
//!
//! - [`feed`] reads the list, checks the Ed25519 signature before anything in it is used, and fetches an archive
//!   whose size and SHA-256 must match the signed list.
//! - [`store`] unpacks it into its own folder under `sixm-updates/builds/`, never over the running program, and
//!   keeps which build runs, which one ran before and which ones failed. The supervisor (`--supervise`) switches
//!   builds between two runs and goes back when a new build crash-loops.
//! - [`agent`] is the server's side: when to check, when to install, and the `update_server` command.
//! - [`sign`] makes a key and signs a release list, for whoever publishes the builds.
//!
//! An updated server is started by the same supervisor, so the exit codes and the `SIXM_SUPERVISED` and
//! [`BUILD_ENV`] variables are an interface between builds: keep them compatible.

pub mod agent;
pub mod feed;
pub mod sign;
pub mod store;
#[cfg(test)]
mod tests;

use std::fmt;

/// Set by a supervisor that can switch builds, to the version of the build it started.
pub const BUILD_ENV: &str = "SIXM_BUILD";
/// The signed release list and its signature.
pub const MANIFEST: &str = "sixm-update.txt";
pub const SIGNATURE: &str = "sixm-update.txt.sig";
/// What is signed is this line followed by the list's exact bytes, so the key's signatures mean nothing elsewhere.
pub const DOMAIN: &[u8] = b"SixM server update v1\n";
pub const MAX_MANIFEST: u64 = 16 * 1024;
pub const MAX_ARCHIVE: u64 = 1 << 30;
/// How far a publisher's clock may run ahead of the server's.
const CLOCK_SLACK_S: u64 = 86_400;
/// How long a signed list is good for unless `--valid-days` says otherwise.
pub const VALID_DAYS: u64 = 180;
/// Keys `update_key` accepts, so a new key can be brought in before the old one is dropped.
pub const MAX_KEYS: usize = 4;
/// The server program's name inside an archive's `server/` folder.
pub const SERVER_EXE: &str = if cfg!(windows) { "sixm-server.exe" } else { "sixm-server" };
/// This build's platform in a release list, such as `linux-x86_64`.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// A release's version, `0.0.92-sixm.3`. Without `-sixm.N` the revision is 0, older than any numbered one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Build {
    pub core: [u16; 3],
    pub revision: u16,
}

impl Build {
    pub fn parse(s: &str) -> Option<Self> {
        let num = |t: &str| (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse::<u16>().ok()).flatten();
        let (core, revision) = match s.split_once("-sixm.") {
            Some((c, r)) => (c, num(r).filter(|&r| r > 0)?),
            None => (s, 0),
        };
        let mut parts = core.split('.');
        let core = [num(parts.next()?)?, num(parts.next()?)?, num(parts.next()?)?];
        parts.next().is_none().then_some(Self { core, revision })
    }

    /// The version this program was compiled as (it does not know its release revision).
    pub fn compiled() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or_default()
    }
}

impl fmt::Display for Build {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.core;
        write!(f, "{a}.{b}.{c}")?;
        if self.revision > 0 { write!(f, "-sixm.{}", self.revision) } else { Ok(()) }
    }
}

/// One platform's archive in a release list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archive {
    pub platform: String,
    pub file: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

/// A release list:
///
/// ```text
/// sixm-update 1
/// version 0.0.92-sixm.3
/// issued 1797900000
/// expires 1805676000
/// revoked 0.0.92-sixm.2
/// archive windows-x86_64 SixM-0.0.92-sixm.3.zip 73400320 <sha256>
/// ```
///
/// Lines with other first words are ignored, so later versions can add some.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: Build,
    /// Unix seconds. A server never takes a list issued before the newest one it saw, nor an expired one, so
    /// whoever controls the address can't bring back a withdrawn build or hide a newer list for long.
    pub issued: u64,
    pub expires: u64,
    /// Builds withdrawn by the publisher.
    pub revoked: Vec<Build>,
    pub archives: Vec<Archive>,
}

/// A plain file name: no folders, no leading dot, nothing a URL or a shell reads specially.
fn plain_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.starts_with('.') && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = |what: &str| format!("the release list is not valid: {what}");
        let mut lines = text.lines();
        if lines.next().map(str::trim_end) != Some("sixm-update 1") {
            return Err(bad("it does not start with \"sixm-update 1\""));
        }
        let (mut version, mut archives) = (None, Vec::<Archive>::new());
        let (mut issued, mut expires, mut revoked) = (None, None, Vec::new());
        for line in lines {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                ["version", v] if version.is_none() => version = Some(Build::parse(v).ok_or_else(|| bad("version"))?),
                ["archive", platform, file, size, sha] => {
                    let size = size.parse().ok().filter(|n| (1..=MAX_ARCHIVE).contains(n)).ok_or_else(|| bad("archive size"))?;
                    let sha256 = revived_net::proto::parse_hex32(sha).ok_or_else(|| bad("archive SHA-256"))?;
                    if !plain_name(file) || !plain_name(platform) || archives.iter().any(|a| a.platform == *platform) {
                        return Err(bad("archive name or platform"));
                    }
                    archives.push(Archive { platform: platform.to_string(), file: file.to_string(), size, sha256 });
                }
                ["issued", t] if issued.is_none() => issued = Some(t.parse::<u64>().map_err(|_| bad("issued"))?),
                ["expires", t] if expires.is_none() => expires = Some(t.parse::<u64>().map_err(|_| bad("expires"))?),
                ["revoked", v] => revoked.push(Build::parse(v).ok_or_else(|| bad("revoked"))?),
                ["version" | "archive" | "issued" | "expires" | "revoked", ..] => return Err(bad(words[0])),
                _ => {}
            }
        }
        let version = version.ok_or_else(|| bad("no version"))?;
        let (issued, expires) = issued.zip(expires).filter(|(i, e)| i < e).ok_or_else(|| bad("no issued and expires times"))?;
        if revoked.contains(&version) {
            return Err(bad("it withdraws its own version"));
        }
        Ok(Self { version, issued, expires, revoked, archives })
    }

    pub fn to_text(&self) -> String {
        let mut s = format!("sixm-update 1\nversion {}\nissued {}\nexpires {}\n", self.version, self.issued, self.expires);
        for r in &self.revoked {
            s += &format!("revoked {r}\n");
        }
        for a in &self.archives {
            s += &format!("archive {} {} {} {}\n", a.platform, a.file, a.size, hex(&a.sha256));
        }
        s
    }

    /// Fresh enough to act on at `now`: not expired, and not older than the newest list seen here (`seen`).
    pub fn check_fresh(&self, now: u64, seen: u64) -> Result<(), String> {
        if self.issued < seen {
            return Err("the release list is older than one seen before: not used".into());
        }
        if self.issued > now.saturating_add(CLOCK_SLACK_S) {
            return Err("the release list is from the future: check this machine's clock".into());
        }
        if self.expires <= now {
            return Err("the release list has expired: its publisher has to sign it again".into());
        }
        Ok(())
    }

    pub fn archive(&self, platform: &str) -> Option<&Archive> {
        self.archives.iter().find(|a| a.platform == platform)
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != N * 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// When a verified newer build is installed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Only say that there is one; `update_server now` installs it.
    #[default]
    Notify,
    /// At the next planned restart.
    Restart,
    /// Once nobody has been on the server for a minute, or at the next planned restart.
    Empty,
}

impl Mode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "notify" => Ok(Self::Notify),
            "restart" => Ok(Self::Restart),
            "empty" => Ok(Self::Empty),
            _ => Err(format!("update_mode: expected \"notify\", \"restart\" or \"empty\", got {s:?}")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Notify => "notify",
            Self::Restart => "restart",
            Self::Empty => "empty",
        }
    }
}

/// The `update_*` settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// An https address or a folder; empty: updates are off.
    pub source: String,
    /// Ed25519 public keys; a list signed by any of them is trusted.
    pub keys: Vec<[u8; 32]>,
    pub mode: Mode,
    pub check_hours: u32,
    /// Install builds that speak another protocol without asking (players then need the matching client).
    pub protocol_changes: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { source: String::new(), keys: Vec::new(), mode: Mode::Notify, check_hours: 6, protocol_changes: false }
    }
}

impl Settings {
    pub fn is_key(k: &str) -> bool {
        matches!(k, "update_source" | "update_key" | "update_mode" | "update_check_hours" | "update_protocol_changes")
    }

    /// Sets one config key from its unquoted value.
    pub fn set(&mut self, k: &str, v: &str) -> Result<(), String> {
        match k {
            "update_source" => {
                feed::check_source(v)?;
                self.source = if v.contains("://") { v.trim_end_matches('/') } else { v }.to_string();
            }
            "update_key" => {
                let mut keys = Vec::new();
                for k in v.split(',').map(str::trim).filter(|k| !k.is_empty()) {
                    keys.push(revived_net::proto::parse_hex32(k).ok_or("update_key: expected 64 hex digits (or several keys with commas)")?);
                }
                if keys.len() > MAX_KEYS {
                    return Err(format!("update_key: at most {MAX_KEYS} keys"));
                }
                self.keys = keys;
            }
            "update_mode" => self.mode = Mode::parse(v)?,
            "update_check_hours" => {
                self.check_hours = v.parse().ok().filter(|h| (1..=168).contains(h)).ok_or("update_check_hours: expected 1 to 168")?;
            }
            "update_protocol_changes" => self.protocol_changes = v.parse().map_err(|_| "update_protocol_changes expects true or false")?,
            _ => return Err(format!("unknown key {k:?}")),
        }
        Ok(())
    }

    /// Checked once the whole config is read: an update source always needs a key.
    pub fn check(&self) -> Result<(), String> {
        if !self.source.is_empty() && self.keys.is_empty() {
            return Err("update_source needs update_key: the public key its release list is signed with (docs/sixm/updates.md)".into());
        }
        Ok(())
    }
}
