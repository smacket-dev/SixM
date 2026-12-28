//! SixM v0.4: console variables (convars), written from FiveM's public
//! [server commands](https://docs.fivem.net/docs/server-manual/server-commands/) and
//! [convars](https://docs.fivem.net/docs/scripting-reference/convars/) pages only.
//!
//! `set` makes a server-only convar, `setr` one that clients may read (replicated), and `sets`
//! one shown in the server's public details (server info). `seta` makes a server-only one that is
//! archived: kept in [`ARCHIVE_FILE`] and set again at the next start. Where the public pages are silent,
//! SixM chose the strict option: the last command to set a convar decides its kind and whether it is archived, names ignore
//! case, and startup-only convars refuse changes once `server.cfg` has run. `convar_sync.rs` sends them out. See
//! docs/sixm/console.md.

use std::collections::BTreeMap;
use std::fmt;

use revived_net::proto::convar;
pub use revived_net::proto::convar::valid_convar_name as valid_name;

/// At most this many convars.
pub const MAX_CONVARS: usize = convar::MAX_CONVARS;
/// A name is 1 to this many bytes.
pub const MAX_NAME: usize = convar::MAX_CONVAR_NAME;
/// A value is at most this many bytes.
pub const MAX_VALUE: usize = convar::MAX_CONVAR_VALUE;
/// SixM v0.4 (protocol 28): names and values of all replicated convars together take at most this many bytes, as every
/// joining player waits for them.
pub const MAX_REPLICATED_BYTES: usize = 32 * 1024;

/// Archived convars (`seta`), in the server's data folder: one `seta <name> "<value>"` a line.
pub const ARCHIVE_FILE: &str = "sixm-convars.cfg";

/// Who may read a convar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `set`: the server only.
    Server,
    /// `setr`: replicated, so clients may read it. Only the server changes it.
    Replicated,
    /// `sets`: shown in the server's public details.
    ServerInfo,
}

impl Kind {
    /// The command that makes this kind.
    pub fn command(self) -> &'static str {
        match self {
            Kind::Server => "set",
            Kind::Replicated => "setr",
            Kind::ServerInfo => "sets",
        }
    }

    /// `set`, `seta`, `setr` or `sets`, ignoring case.
    pub fn from_command(word: &str) -> Option<Self> {
        match word.to_ascii_lowercase().as_str() {
            "set" | "seta" => Some(Kind::Server),
            "setr" => Some(Kind::Replicated),
            "sets" => Some(Kind::ServerInfo),
            _ => None,
        }
    }
}

/// Whether a convar stays on the server although `kind` would show it to others: the server's own `sv_` settings with
/// `setr` (no client reads them), and names that say they hold a secret with either.
pub fn withheld(kind: Kind, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    match kind {
        Kind::Server => true,
        Kind::Replicated => is_secret(&name) || name.starts_with("sv_"),
        Kind::ServerInfo => is_secret(&name),
    }
}

/// Whether the convar's name says that it holds a secret. Its value is never printed, archived or sent to anyone.
pub fn is_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let own = name.starts_with("sv_") || name.starts_with("sixm_");
    matches!(name.as_str(), "rcon_password" | "steam_webapikey" | "mysql_connection_string")
        || own && ["password", "secret", "token", "licensekey", "apikey"].iter().any(|w| name.contains(w))
}

/// One convar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Convar {
    /// The name as first written (lookups ignore case).
    pub name: String,
    pub value: String,
    pub kind: Kind,
    /// The value `seta` keeps for the next start. A script's `SetConvar` or a `+set` may have set another one for now.
    pub archived: Option<String>,
}

impl fmt::Display for Convar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            Kind::Server if self.archived.as_ref() == Some(&self.value) => " (archived)",
            Kind::Server => "",
            Kind::Replicated => " (replicated)",
            Kind::ServerInfo => " (server info)",
        };
        // What the console prints also goes to the log, the dashboard and the remote console.
        if is_secret(&self.name) && !self.value.is_empty() {
            return write!(f, "{} is set (its value is hidden)", self.name);
        }
        write!(f, "{} = \"{}\"{kind}", self.name, self.value)
    }
}

/// Convars that only `server.cfg` (or a file it runs) may set, with the check for their value.
/// SixM keeps `sv_maxClients` within its own player limit (`MAX_PLAYERS`).
type Check = fn(&str) -> Result<(), String>;

const STARTUP_ONLY: &[(&str, Check)] = &[("sv_maxclients", |v| match v.parse::<u8>() {
    Ok(n) if (1..=revived_net::proto::MAX_PLAYERS).contains(&n) => Ok(()),
    _ => Err(format!("sv_maxClients must be a whole number from 1 to {} (SixM's player limit), not {v:?}", revived_net::proto::MAX_PLAYERS)),
})];

/// Convars whose value is checked whenever they are set.
const CHECKED: &[(&str, Check)] = &[
    (crate::proxies::RANGES, crate::proxies::check_ranges),
    (crate::proxies::PROXY_ONLY, crate::proxies::check_proxy_only),
    (crate::hosts::CONVAR, |v| crate::hosts::Allowed::parse(v).map(drop)),
    (crate::rcon::PASSWORD, crate::rcon::check_password),
    (crate::rcon::ALLOWED, |v| crate::rcon::Allowed::parse(v).map(drop)),
];

/// What setting a convar does to the value `seta` keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Archive {
    Keep,
    End,
    Leave,
}

/// Every convar, by lower-case name.
#[derive(Clone, Debug, Default)]
pub struct Convars {
    vars: BTreeMap<String, Convar>,
    /// Startup is over: startup-only convars refuse changes.
    sealed: bool,
    /// Lower-case names changed since the last [`Convars::take_changed`], in order, once each.
    changed: Vec<String>,
    /// Goes up with every change.
    revision: u64,
    /// Lines of the archive that can't be used, kept in it as they are.
    unread: Vec<String>,
    /// An archived convar changed since [`Convars::archive`] was last written.
    unsaved: bool,
}

impl Convars {
    /// Sets `name` to `value` with `kind`. `Ok(true)`: the value or kind changed.
    pub fn set(&mut self, kind: Kind, name: &str, value: &str) -> Result<bool, String> {
        self.put(kind, Archive::End, name, value)
    }

    /// As [`Convars::set`], but only until the next start: what `seta` keeps stays.
    pub fn set_for_now(&mut self, kind: Kind, name: &str, value: &str) -> Result<bool, String> {
        self.put(kind, Archive::Leave, name, value)
    }

    /// `seta`: as [`Convars::set`] with [`Kind::Server`], and kept for the next start.
    pub fn set_archived(&mut self, kind: Kind, name: &str, value: &str) -> Result<bool, String> {
        if is_secret(name) {
            return Err(format!("{name} holds a secret, which is not saved to {ARCHIVE_FILE}: put `set {name} ...` in server.cfg"));
        }
        // Scripts' values may hold one, and a line of the file can't.
        if value.contains('"') {
            return Err(format!("the value of {name} has a double quote, which can't be saved"));
        }
        self.put(kind, Archive::Keep, name, value)
    }

    fn put(&mut self, kind: Kind, archive: Archive, name: &str, value: &str) -> Result<bool, String> {
        if !valid_name(name) {
            return Err(format!("{name:?} is not a convar name (letters, digits, _ - . : and at most {MAX_NAME} characters)"));
        }
        if value.len() > MAX_VALUE {
            return Err(format!("the value of {name} is longer than {MAX_VALUE} bytes"));
        }
        if value.chars().any(char::is_control) {
            return Err(format!("the value of {name} has a control character"));
        }
        let key = name.to_ascii_lowercase();
        if let Some((_, check)) = STARTUP_ONLY.iter().find(|(n, _)| *n == key) {
            if self.sealed {
                return Err(format!("{name} can only be set at startup, in server.cfg"));
            }
            check(value)?;
        }
        if let Some((_, check)) = CHECKED.iter().find(|(n, _)| *n == key) {
            check(value)?;
        }
        crate::limiters::check(&key, value)?;
        if !self.vars.contains_key(&key) && self.vars.len() >= MAX_CONVARS {
            return Err(format!("there are already {MAX_CONVARS} convars"));
        }
        let new = Convar { name: name.to_string(), value: value.to_string(), kind, archived: None };
        let was = self.vars.get(&key).and_then(|c| c.archived.clone());
        let archived = match archive {
            Archive::Keep => Some(value.to_string()),
            Archive::End => None,
            Archive::Leave => was.clone(),
        };
        let saved = was != archived;
        if kind == Kind::Replicated && !withheld(kind, name) {
            let others: usize = self.replicated().filter(|c| !c.name.eq_ignore_ascii_case(name)).map(|c| c.name.len() + c.value.len()).sum();
            if others + name.len() + value.len() > MAX_REPLICATED_BYTES {
                return Err(format!("replicated convars may take {MAX_REPLICATED_BYTES} bytes together, and {name} doesn't fit"));
            }
        }
        let changed = match self.vars.get_mut(&key) {
            Some(old) if old.value == new.value && old.kind == new.kind => false,
            Some(old) => {
                // Keep the first spelling so a log reads the same way throughout.
                old.value = new.value;
                old.kind = new.kind;
                true
            }
            None => {
                self.vars.insert(key.clone(), new);
                true
            }
        };
        self.revision += u64::from(changed);
        self.unsaved |= saved;
        if let Some(c) = self.vars.get_mut(&key) {
            c.archived = archived;
        }
        if changed && !self.changed.contains(&key) {
            self.changed.push(key);
        }
        Ok(changed)
    }

    /// The convar called `name`, ignoring case.
    pub fn get(&self, name: &str) -> Option<&Convar> {
        self.vars.get(&name.to_ascii_lowercase())
    }

    /// The value of `name`, ignoring case.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.get(name).map(|c| c.value.as_str())
    }

    /// Every convar, by lower-case name.
    pub fn iter(&self) -> impl Iterator<Item = &Convar> {
        self.vars.values()
    }

    /// The convars clients are sent: `setr`, without what is [`withheld`].
    pub fn replicated(&self) -> impl Iterator<Item = &Convar> {
        self.vars.values().filter(|c| c.kind == Kind::Replicated && !withheld(c.kind, &c.name))
    }

    /// The convars for the server's public details: `sets`, without what is [`withheld`].
    pub fn server_info(&self) -> impl Iterator<Item = &Convar> {
        self.vars.values().filter(|c| c.kind == Kind::ServerInfo && !withheld(c.kind, &c.name))
    }

    /// [`ARCHIVE_FILE`]'s text, if it changed since the last call.
    pub fn take_unsaved(&mut self) -> Option<String> {
        std::mem::take(&mut self.unsaved).then(|| self.archive())
    }

    /// Keeps a line of the archive that can't be used, so that writing the file doesn't lose it.
    pub fn keep_unread(&mut self, line: &str) {
        self.unread.push(line.to_string());
    }

    /// The archive changed but could not be written: it is due again.
    pub fn not_saved(&mut self) {
        self.unsaved = true;
    }

    fn archive(&self) -> String {
        let mut text = String::from("# Convars set with seta. SixM rewrites this file: change them with seta or set, or with the server stopped.\n");
        for c in self.vars.values() {
            if let Some(value) = &c.archived {
                text.push_str(&format!("seta {} \"{value}\"\n", c.name));
            }
        }
        for line in &self.unread {
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    /// A number that is different after every change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Startup is over: startup-only convars such as `sv_maxClients` refuse changes from now on.
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// Lower-case names of the convars changed since the last call.
    pub fn take_changed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_the_last_command_and_names_ignore_case() {
        let mut c = Convars::default();
        assert!(c.set(Kind::Server, "sv_Secret", "a").unwrap());
        assert!(c.set(Kind::Replicated, "game_mode", "race").unwrap());
        assert!(c.set(Kind::ServerInfo, "tags", "drift, race").unwrap());
        assert_eq!(c.replicated().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["game_mode"]);
        assert_eq!(c.server_info().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["tags"]);
        assert_eq!(c.value("SV_SECRET"), Some("a"));
        // setr on a server convar makes it replicated (an sv_ one still stays here); set makes it server-only again.
        assert!(c.set(Kind::Replicated, "SV_SECRET", "a").unwrap());
        assert_eq!(c.replicated().count(), 1);
        assert_eq!(c.get("sv_secret").unwrap().kind, Kind::Replicated);
        assert_eq!(c.get("sv_secret").unwrap().name, "sv_Secret");
        assert!(c.set(Kind::Server, "sv_secret", "a").unwrap());
        assert_eq!(c.replicated().count(), 1);
        assert!(!c.set(Kind::Server, "sv_secret", "a").unwrap(), "same value and kind is no change");
        assert_eq!(c.take_changed(), ["sv_secret", "game_mode", "tags"]);
        assert!(c.take_changed().is_empty());
    }

    #[test]
    fn the_connection_string_is_never_printed() {
        let mut c = Convars::default();
        c.set(Kind::Server, "MySQL_connection_string", "mysql://u:s3cret@h/d").unwrap();
        assert_eq!(c.get("mysql_connection_string").unwrap().to_string(), "MySQL_connection_string is set (its value is hidden)");
    }

    #[test]
    fn secrets_and_server_settings_are_never_shown_to_others() {
        let mut c = Convars::default();
        for kind in [Kind::Server, Kind::Replicated, Kind::ServerInfo] {
            for name in ["sv_licenseKey", "SV_tebexSecret", "sixm_dashboardPassword", "rcon_password", "steam_webApiKey", "mysql_connection_string"] {
                c.set(kind, name, "Blue-Heron7-crate").unwrap();
                assert_eq!((c.replicated().count(), c.server_info().count()), (0, 0), "{name} {kind:?}");
            }
        }
        c.set(Kind::Replicated, "sv_projectName", "Drift").unwrap();
        assert_eq!(c.replicated().count(), 0, "sv_ settings are the server's");
        c.set(Kind::ServerInfo, "sv_projectName", "Drift").unwrap();
        assert_eq!(c.server_info().count(), 1, "but it may name itself in public");
        c.set(Kind::Replicated, "hud:tokenColour", "red").unwrap();
        assert_eq!(c.replicated().count(), 1);
    }

    #[test]
    fn replicated_convars_share_a_size_limit() {
        let mut c = Convars::default();
        let big = "x".repeat(MAX_VALUE - 2);
        for i in 0..MAX_REPLICATED_BYTES / MAX_VALUE {
            c.set(Kind::Replicated, &format!("r{i}"), &big).unwrap();
        }
        assert!(c.set(Kind::Replicated, "one_more", "1").unwrap_err().contains("together"));
        assert_eq!(c.get("one_more"), None);
        c.set(Kind::Server, "one_more", &big).unwrap();
        assert!(c.set(Kind::Replicated, "one_more", &big).is_err(), "nor by changing its kind");
        c.set(Kind::Replicated, "r0", "small").unwrap();
        c.set(Kind::Replicated, "one_more", "1").unwrap();
    }

    #[test]
    fn bad_names_and_values_are_refused() {
        let mut c = Convars::default();
        for n in ["", "a b", "a\"b", "é", &"x".repeat(MAX_NAME + 1)] {
            assert!(c.set(Kind::Server, n, "1").is_err(), "{n:?}");
        }
        assert!(c.set(Kind::Server, "ok", "line\nbreak").is_err());
        assert!(c.set(Kind::Server, "ok", &"v".repeat(MAX_VALUE + 1)).is_err());
        assert!(c.set(Kind::Server, "a.b-c:d_1", "").is_ok());
        for i in c.iter().count()..MAX_CONVARS {
            c.set(Kind::Server, &format!("v{i}"), "1").unwrap();
        }
        assert!(c.set(Kind::Server, "one_more", "1").unwrap_err().contains("already"));
        assert!(c.set(Kind::Server, "v5", "2").unwrap(), "an existing convar can still change");
    }

    #[test]
    fn startup_only_convars_are_checked_then_sealed() {
        let mut c = Convars::default();
        assert!(c.set(Kind::Server, "sv_maxClients", "0").is_err());
        assert!(c.set(Kind::Server, "sv_maxClients", "129").is_err());
        assert!(c.set(Kind::Server, "sv_maxClients", "300").is_err());
        assert!(c.set(Kind::Server, "sv_maxClients", "eight").is_err());
        c.set(Kind::Server, "sv_maxClients", "8").unwrap();
        c.seal();
        assert!(c.set(Kind::Server, "sv_maxclients", "4").unwrap_err().contains("startup"));
        assert_eq!(c.value("sv_maxclients"), Some("8"));
        c.set(Kind::Server, "sv_hostname", "later").unwrap();
    }
}
