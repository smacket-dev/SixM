//! SixM (protocol 29): what a player's game runs on (docs/sixm/hosts.md): the program that hosts the game (VODKA, larp),
//! its version, the game build and what that setup can do.
//!
//! Sent once per join in [`crate::Message::AuthProof`], so only a server that proved its key learns it. Nothing here is
//! proof: a modified client can report whatever it likes.

use crate::codec::{Error, Reader, Result, Writer};

pub const MAX_HOST_NAME: usize = 16;
pub const MAX_HOST_VERSION: usize = 24;
pub const MAX_GAME_BUILD: usize = 16;

/// Bits of [`HostInfo::features`]. A receiver ignores bits it doesn't know.
pub mod host_features {
    /// A mod loader that can load a server's add-on vehicles, maps and clothing is running (docs/sixm/addons.md).
    pub const ADDONS: u32 = 1;
}

/// What one player's game reports. An empty field is unknown. Fields hold only `a-z 0-9 . _ -`, so they can go into
/// logs, chat and pages as they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostInfo {
    /// `vodka`, `larp`, or `other`.
    pub name: String,
    /// The host program's own version.
    pub version: String,
    /// The game's version, such as `1.0.2.1`.
    pub build: String,
    pub features: u32,
}

/// Whether `c` may be in a field.
pub fn host_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
}

fn clean(s: &str, max: usize) -> String {
    s.chars().map(|c| c.to_ascii_lowercase()).filter(|c| host_char(*c)).take(max).collect()
}

impl HostInfo {
    /// Fields lower-cased, cut to size and without characters the wire doesn't allow.
    pub fn new(name: &str, version: &str, build: &str, features: u32) -> Self {
        Self { name: clean(name, MAX_HOST_NAME), version: clean(version, MAX_HOST_VERSION), build: clean(build, MAX_GAME_BUILD), features }
    }

    pub fn has(&self, feature: u32) -> bool {
        self.features & feature == feature
    }

    /// For people: `vodka 0.8.1, game 1.0.2.1, add-ons`.
    pub fn label(&self) -> String {
        let or = |s: &str| if s.is_empty() { "unknown".to_string() } else { s.to_string() };
        let version = if self.version.is_empty() { String::new() } else { format!(" {}", self.version) };
        let addons = if self.has(host_features::ADDONS) { ", add-ons" } else { "" };
        format!("{}{version}, game {}{addons}", or(&self.name), or(&self.build))
    }

    pub(crate) fn encode(&self, w: &mut Writer) {
        let h = Self::new(&self.name, &self.version, &self.build, self.features);
        w.str(&h.name, MAX_HOST_NAME);
        w.str(&h.version, MAX_HOST_VERSION);
        w.str(&h.build, MAX_GAME_BUILD);
        w.u32(h.features);
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        let mut field = |max| {
            let s = r.str(max)?;
            if s.chars().all(host_char) { Ok(s) } else { Err(Error::BadValue("host text")) }
        };
        let (name, version, build) = (field(MAX_HOST_NAME)?, field(MAX_HOST_VERSION)?, field(MAX_GAME_BUILD)?);
        Ok(Self { name, version, build, features: r.u32()? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(h: &HostInfo) -> Vec<u8> {
        let mut w = Writer { buf: Vec::new() };
        h.encode(&mut w);
        w.buf
    }

    #[test]
    fn fields_are_cleaned_and_cut() {
        let h = HostInfo::new("VODKA", "0.8.1 (beta)\n", &"9".repeat(40), 5);
        assert_eq!((h.name.as_str(), h.version.as_str(), h.build.len()), ("vodka", "0.8.1beta", MAX_GAME_BUILD));
        assert_eq!(HostInfo::decode(&mut Reader::new(&wire(&h))).unwrap(), h);
        assert_eq!(HostInfo::new("larp", "", "1.0.2.1", 1).label(), "larp, game 1.0.2.1, add-ons");
        assert_eq!(HostInfo::default().label(), "unknown, game unknown");
    }

    #[test]
    fn bad_text_and_cut_off_reports_are_refused() {
        let good = wire(&HostInfo::new("larp", "1.3.1", "1.0.2.1", 0));
        for n in 0..good.len() {
            assert!(HostInfo::decode(&mut Reader::new(&good[..n])).is_err(), "{n}");
        }
        for bad in [b'\n', b'A', b'"', b' '] {
            let mut b = good.clone();
            b[1] = bad;
            assert!(HostInfo::decode(&mut Reader::new(&b)).is_err(), "{bad}");
        }
    }
}
