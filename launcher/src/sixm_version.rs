//! SixM: SixM's release versions, `<upstream a.b.c>-sixm.<n>`. A SixM-only release built on the same upstream version
//! only differs in `n`, so the updater compares these instead of the bare triple that `update::parse_version` reads.
//!
//! Where `n` is read from:
//! - a release: its tag (`v0.0.91-sixm.2`) or else its name (`SixM 0.0.91-sixm.2`);
//! - the installed mod: the client DLL's name, `mods\revived-0.0.91-sixm.2-lan.dll` (tools/sixm/Build-Release.ps1
//!   names it so). `join::is_client_dll` and `update::install_mod` go by the `revived-` prefix, so they accept it.
//!
//! No `-sixm.<n>` reads as n = 0: a plain upstream build, older than any SixM build of the same upstream version.

use crate::update::Release;
use std::fmt;
use std::path::Path;

/// An upstream version plus SixM's build number on top of it. Orders by upstream first, then `sixm`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SixmVersion {
    pub upstream: [u16; 3],
    pub sixm: u16,
}

impl SixmVersion {
    /// The first `a.b.c[-sixm.n]` in `s`.
    pub fn parse(s: &str) -> Option<Self> {
        let start = s.find(|c: char| c.is_ascii_digit())?;
        let mut rest = &s[start..];
        let mut upstream = [0u16; 3];
        for (i, x) in upstream.iter_mut().enumerate() {
            if i > 0 {
                rest = rest.strip_prefix('.')?;
            }
            let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            *x = rest[..end].parse().ok()?;
            rest = &rest[end..];
        }
        Some(Self { upstream, sixm: sixm_suffix(rest) })
    }

    /// The release's version: from the tag, or else the name.
    pub fn of_release(r: &Release) -> Option<Self> {
        Self::parse(&r.tag).or_else(|| Self::parse(&r.name))
    }

    /// The installed mod's version, from its DLL's name (`revived-0.0.91-sixm.2-lan.dll`). Default (0.0.0) when none.
    pub fn of_dll(dll: Option<&Path>) -> Self {
        dll.and_then(|d| d.file_name()).and_then(|n| Self::parse(&n.to_string_lossy())).unwrap_or_default()
    }

    pub fn is_none(&self) -> bool {
        self.upstream == [0, 0, 0]
    }
}

/// `0.0.91-sixm.2`, or `0.0.91` for a plain upstream build.
impl fmt::Display for SixmVersion {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [a, b, c] = self.upstream;
        write!(f, "{a}.{b}.{c}")?;
        if self.sixm > 0 {
            write!(f, "-sixm.{}", self.sixm)?;
        }
        Ok(())
    }
}

/// `n` from text that starts right after the upstream version: `-sixm.2...` -> 2, anything else -> 0.
fn sixm_suffix(rest: &str) -> u16 {
    let Some(tail) = rest.get(..6).filter(|p| p.eq_ignore_ascii_case("-sixm.")).map(|_| &rest[6..]) else {
        return 0;
    };
    let end = tail.find(|c: char| !c.is_ascii_digit()).unwrap_or(tail.len());
    tail[..end].parse().unwrap_or(0)
}

/// SixM's build number in a client DLL's name, 0 when it has none: the tie-break after `join::dll_version`.
pub fn dll_sixm(name: &str) -> u16 {
    SixmVersion::parse(name).map(|v| v.sixm).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn v(s: &str) -> SixmVersion {
        SixmVersion::parse(s).unwrap()
    }

    #[test]
    fn parses_tags_names_and_dlls() {
        assert_eq!(v("v0.0.91-sixm.2"), SixmVersion { upstream: [0, 0, 91], sixm: 2 });
        assert_eq!(v("SixM 0.0.91-sixm.2"), SixmVersion { upstream: [0, 0, 91], sixm: 2 });
        assert_eq!(v("SixM 0.0.91-SIXM.12 (test)"), SixmVersion { upstream: [0, 0, 91], sixm: 12 });
        assert_eq!(v("revived-0.0.91-sixm.2-lan.dll"), SixmVersion { upstream: [0, 0, 91], sixm: 2 });
        assert_eq!(v("revived-0.0.91-lan.dll"), SixmVersion { upstream: [0, 0, 91], sixm: 0 });
        assert_eq!(v("v0.0.91"), SixmVersion { upstream: [0, 0, 91], sixm: 0 });
        assert_eq!(v("0.0.91-sixm."), SixmVersion { upstream: [0, 0, 91], sixm: 0 });
        assert_eq!(SixmVersion::parse("nothing"), None);
        assert_eq!(SixmVersion::parse("0.91"), None);
    }

    #[test]
    fn sixm_builds_order_above_plain_upstream() {
        assert!(v("0.0.91-sixm.2") > v("0.0.91-sixm.1"));
        assert!(v("0.0.91-sixm.1") > v("0.0.91"));
        assert!(v("0.0.92") > v("0.0.91-sixm.9"));
        assert!(v("0.0.91-sixm.10") > v("0.0.91-sixm.9"));
        assert_eq!(v("v0.0.91-sixm.1"), v("SixM 0.0.91-sixm.1"));
    }

    #[test]
    fn text() {
        assert_eq!(v("v0.0.91-sixm.2").to_string(), "0.0.91-sixm.2");
        assert_eq!(v("v0.0.91").to_string(), "0.0.91");
    }

    #[test]
    fn release_and_dll() {
        let r = Release { tag: "v0.0.91-sixm.2".into(), name: "SixM 0.0.91-sixm.2".into(), ..Default::default() };
        assert_eq!(SixmVersion::of_release(&r), Some(v("0.0.91-sixm.2")));
        let r = Release { tag: "latest".into(), name: "SixM 0.0.91-sixm.3".into(), ..Default::default() };
        assert_eq!(SixmVersion::of_release(&r), Some(v("0.0.91-sixm.3")));
        let dll = PathBuf::from(r"C:\x\mods\revived-0.0.91-sixm.1-lan.dll");
        assert_eq!(SixmVersion::of_dll(Some(&dll)), v("0.0.91-sixm.1"));
        assert!(SixmVersion::of_dll(None).is_none());
        assert_eq!(dll_sixm("revived-0.0.91-sixm.4-lan.dll"), 4);
        assert_eq!(dll_sixm("revived.dll"), 0);
    }

    /// What the updater does: sixm.2 is offered over an installed sixm.1 (and over a plain 0.0.91), not over sixm.2.
    #[test]
    fn sixm_2_is_offered_over_installed_sixm_1() {
        let release = |tag: &str| Release { tag: tag.into(), ..Default::default() };
        let list = [release("v0.0.91-sixm.1"), release("v0.0.91-sixm.2"), release("v0.0.91")];
        let latest = crate::update::latest(&list, false).unwrap();
        assert_eq!(latest.tag, "v0.0.91-sixm.2");
        let got = SixmVersion::of_release(latest).unwrap();
        for (installed, offered) in [("revived-0.0.91-sixm.1-lan.dll", true), ("revived-0.0.91-lan.dll", true), ("revived-0.0.91-sixm.2-lan.dll", false)] {
            let ours = SixmVersion::of_dll(Some(Path::new(installed)));
            assert_eq!(!ours.is_none() && got > ours, offered, "{installed}");
        }
    }
}

#[cfg(test)]
mod find_dll_tests {
    /// A folder holding both builds (a hand copy): the launcher runs the newer sixm.
    #[test]
    fn find_dll_picks_the_newest_sixm_build() {
        let t = tempfile::tempdir().unwrap();
        for n in ["revived-0.0.91-sixm.2-lan.dll", "revived-0.0.91-lan.dll", "revived-0.0.91-sixm.1-lan.dll", "revived-0.0.90-sixm.9-lan.dll"] {
            std::fs::write(t.path().join(n), b"x").unwrap();
        }
        assert_eq!(crate::join::find_dll(t.path()).unwrap().file_name().unwrap(), "revived-0.0.91-sixm.2-lan.dll");
    }
}

/// The real thing, on zips from tools/sixm/Build-Release.ps1 (`-Sixm 1` and `-Sixm 2` into one folder): install
/// sixm.1 the way the updater does, then the sixm.2 release must be offered over it. Opt-in:
/// `SIXM_RELEASES=<that folder> cargo test --release -- --ignored sixm_zips`.
#[cfg(test)]
mod zip_tests {
    use super::*;
    use crate::update;

    #[test]
    #[ignore]
    fn sixm_zips() {
        let dir = std::path::PathBuf::from(std::env::var("SIXM_RELEASES").expect("SIXM_RELEASES"));
        let zip = |n: u16| std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().ends_with(&format!("-sixm.{n}.zip"))).unwrap();
        let home = tempfile::tempdir().unwrap();
        let u = update::unpack(&zip(1)).unwrap();
        update::install_mod(home.path(), &u.verified(update::is_mod_file).unwrap()).unwrap();
        let ours = SixmVersion::of_dll(crate::join::find_dll(&home.path().join("mods")).as_deref());
        assert_eq!(ours.sixm, 1, "installed {ours}");

        let z2 = zip(2);
        let stem = z2.file_stem().unwrap().to_string_lossy().to_string(); // SixM-0.0.91-sixm.2
        let notes = std::fs::read_to_string(dir.join(format!("{stem}-release-notes.md"))).unwrap();
        let name = notes.trim_start_matches('\u{feff}').lines().next().unwrap().split(" - ").next().unwrap().to_string();
        let ver = stem.trim_start_matches("SixM-");
        let list = [
            Release { tag: format!("v{}", ver.replace("sixm.2", "sixm.1")), name: name.replace("sixm.2", "sixm.1"), ..Default::default() },
            Release { tag: format!("v{ver}"), name, notes, ..Default::default() },
        ];
        let latest = update::latest(&list, false).unwrap();
        let got = SixmVersion::of_release(latest).unwrap();
        assert_eq!(got.sixm, 2);
        assert!(!ours.is_none() && got > ours, "{got} not offered over {ours}");
    }
}
