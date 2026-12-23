//! The launcher's saved choices: `%APPDATA%\ReVIved\launcher.toml`. Passwords are never saved.

use crate::host::HostSettings;
use crate::larp::Console;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Recent {
    pub host: String,
    pub port: u16,
    /// Optional name for it ("Peyton's").
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub larp_root: Option<PathBuf>,
    pub console: Console,
    pub name: String,
    pub host: String,
    pub port: u16,
    /// Newest first, at most 8.
    pub recent: Vec<Recent>,
    /// The save to start from; None keeps larp's current save.
    pub save: Option<PathBuf>,
    /// Saves the player added (folders or zips).
    pub library: Vec<PathBuf>,
    pub extra: String,
    pub hosting: HostSettings,
    /// SixM v0.6: the SHA-256 of the hosted server's file as the launcher knows it. Another one: somebody else (the
    /// setup page of a server started by hand) changed it.
    pub host_file: String,
    /// A121: two games side by side on this PC.
    pub split: crate::split::SplitSettings,
    /// A139: Settings > Themes ("original", "slate", "daylight", "leonida-dusk", "warming").
    pub theme: String,
    /// A139: starred servers, shown first on Servers.
    pub favourites: Vec<Recent>,
    /// A139: Quick Join's filters.
    pub quick: crate::servers::QuickFilter,
    /// A139: the Host form's saved presets (no passwords).
    pub host_presets: Vec<crate::host::Preset>,
    /// A139 Settings > Themes: Daylight while Windows is in light mode, the chosen theme when it's dark.
    pub follow_windows: bool,
    /// P2.8 (Update page): check GitHub for a new release when the launcher starts; install it without asking;
    /// include test builds (pre-releases).
    pub update_check: bool,
    pub update_private: bool, // SixM: opt in to the signed-in GitHub CLI
    pub update_auto: bool,
    pub update_test: bool,
    /// SixM v0.3: the server directory (`host:port`) for the list, join codes and hosting public or private
    /// servers; empty = none (docs/sixm/directory.md).
    pub directory: String,
    /// SixM v0.5: load servers' add-on vehicles, maps and clothing (docs/sixm/addons.md).
    pub addons: bool,
    /// The servers (`host:port`) the player said yes to, with the key each had then (64 hex digits).
    pub addon_keys: std::collections::BTreeMap<String, String>,
    /// The VODKA folders add-ons were put in, until they are taken out.
    #[serde(deserialize_with = "one_or_many")]
    pub addons_in: Vec<PathBuf>,
}

/// A list, or the single value an earlier build saved: a type that doesn't fit would lose every setting.
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Either {
        One(PathBuf),
        Many(Vec<PathBuf>),
    }
    Ok(match <Either as serde::Deserialize>::deserialize(d)? {
        Either::One(p) => vec![p],
        Either::Many(v) => v,
    })
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            larp_root: None,
            console: Console::SeriesS,
            name: String::new(),
            host: String::new(),
            port: crate::join::DEFAULT_PORT,
            recent: Vec::new(),
            save: None,
            library: Vec::new(),
            extra: String::new(),
            hosting: HostSettings::default(),
            host_file: String::new(),
            split: crate::split::SplitSettings::default(),
            theme: "sixm".into(), // SixM: SixM's theme by default
            favourites: Vec::new(),
            quick: crate::servers::QuickFilter::default(),
            host_presets: Vec::new(),
            follow_windows: false,
            update_check: true,
            update_private: false, // SixM: anonymous by default
            update_auto: false,
            update_test: false,
            directory: String::new(),
            addons: false,
            addon_keys: Default::default(),
            addons_in: Vec::new(),
        }
    }
}

/// `%APPDATA%\SixM`, moved once from `%APPDATA%\ReVIved` (Windows), or `~/.config/revived-launcher`. // SixM: name
pub fn dir() -> PathBuf {
    if let Some(a) = std::env::var_os("APPDATA") {
        return crate::brand::appdata(&PathBuf::from(a)); // SixM: name
    }
    crate::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".config").join("revived-launcher")
}

pub fn path() -> PathBuf {
    dir().join("launcher.toml")
}

/// Named save slots: `%APPDATA%\ReVIved\slots\<name>\0009000000000001`.
pub fn slots_dir() -> PathBuf {
    dir().join("slots")
}

/// Where exports go when there is no file dialog (preview builds).
pub fn exports_dir() -> PathBuf {
    dir().join("exports")
}

/// Where unpacked save zips go.
pub fn cache() -> PathBuf {
    dir().join("save-cache")
}

impl Settings {
    pub fn load() -> Settings {
        std::fs::read_to_string(path()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(dir())?;
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path().with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path())
    }

    /// Remembers a server it joined, newest first.
    pub fn remember(&mut self, host: &str, port: u16) {
        let label = self.recent.iter().find(|r| r.host == host && r.port == port).map(|r| r.label.clone()).unwrap_or_default();
        self.recent.retain(|r| !(r.host == host && r.port == port));
        self.recent.insert(0, Recent { host: host.to_string(), port, label });
        self.recent.truncate(8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_without_passwords() {
        let mut s = Settings { name: "Jason".into(), console: Console::SeriesX, ..Default::default() };
        s.hosting.password = "secret".into();
        s.remember("26.1.1.1", 7777);
        s.remember("25.2.2.2", 7777);
        s.remember("26.1.1.1", 7777);
        assert_eq!(s.recent.len(), 2);
        assert_eq!(s.recent[0].host, "26.1.1.1");
        let t = toml::to_string_pretty(&s).unwrap();
        assert!(!t.contains("secret"));
        let back: Settings = toml::from_str(&t).unwrap();
        assert_eq!(back.name, "Jason");
        assert_eq!(back.console, Console::SeriesX);
        assert_eq!(back.hosting.password, "");
        // An older or partial file still reads.
        let partial: Settings = toml::from_str("name = \"Lucia\"").unwrap();
        assert_eq!((partial.name.as_str(), partial.port), ("Lucia", 7777));
        // Builds before add-on folders became a list saved one, and allowed servers without their keys.
        for (saved, want) in [("'a'", vec!["a"]), ("['a', 'b']", vec!["a", "b"]), ("[]", vec![])] {
            let old: Settings = toml::from_str(&format!("name = \"Lucia\"\naddon_servers = [\"x:1\"]\naddons_in = {saved}\n")).unwrap();
            assert_eq!((old.name.as_str(), old.addons_in), ("Lucia", want.into_iter().map(PathBuf::from).collect()));
        }
    }
}
