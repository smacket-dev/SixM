//! The updater bridges legacy 0.0.x-sixm.N revisions and SemVer releases.
//! Legacy revisions sort above the corresponding upstream build. For newer
//! versions, prereleases sort below stable and build metadata has no precedence.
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

/// Field order defines precedence. Only 0.0.x legacy builds carry a revision.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SixmVersion {
    pub upstream: [u16; 3],
    pub pre: semver::Prerelease,
    pub sixm: u16,
}

impl SixmVersion {
    /// Read a release tag, title or installed client filename.
    pub fn parse(s: &str) -> Option<Self> {
        let start = s.find(|c: char| c.is_ascii_digit())?;
        let token = s[start..].split_whitespace().next()?;
        // Only strip packaging suffixes from DLL names. A tag ending in
        // "-lan" is a prerelease in its own right.
        let token = if crate::brand::dll_rest(s).is_some() && token.to_ascii_lowercase().ends_with(".dll") {
            let stem = &token[..token.len() - 4];
            if stem.to_ascii_lowercase().ends_with("-lan") { &stem[..stem.len() - 4] } else { stem }
        } else {
            token
        };
        // Only a complete legacy suffix is a revision. In particular,
        // "-sixm.7-rc.1" must never be offered on the stable channel.
        if let Some((core, suffix)) = token.split_once('-') {
            if core.starts_with("0.0.") && suffix.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("sixm.")) {
                let digits = &suffix[5..];
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    let patch = core.strip_prefix("0.0.")?.parse().ok()?;
                    let sixm = digits.parse().ok()?;
                    return Some(Self { upstream: [0, 0, patch], sixm, ..Self::default() });
                }
            }
        }
        let version = semver::Version::parse(token).ok()?;
        let upstream = [version.major.try_into().ok()?, version.minor.try_into().ok()?, version.patch.try_into().ok()?];
        Some(Self { upstream, pre: version.pre, sixm: 0 })
    }

    /// The release's version: from the tag, or else the name.
    pub fn of_release(r: &Release) -> Option<Self> {
        // A malformed version tag must not become stable via its display name.
        if r.tag.trim_start_matches(['v', 'V']).starts_with(|c: char| c.is_ascii_digit()) {
            Self::parse(&r.tag)
        } else {
            Self::parse(&r.tag).or_else(|| Self::parse(&r.name))
        }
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
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre)?;
        }
        if self.sixm > 0 {
            write!(f, "-sixm.{}", self.sixm)?;
        }
        Ok(())
    }
}

/// SixM's legacy build number in a client DLL's name, 0 when it has none.
pub fn dll_sixm(name: &str) -> u16 {
    SixmVersion::parse(name).map(|v| v.sixm).unwrap_or(0)
}

/// Only upgrade installed components whose versions are known.
pub fn upgrades(r: &Release, installed: SixmVersion, launcher: &str) -> Option<(Option<String>, Option<String>)> {
    let m = SixmVersion::of_release(r).filter(|v| !installed.is_none() && *v > installed).map(|v| v.to_string());
    let l = crate::update::parse_version(launcher)
        .and_then(|current| r.launcher_version().filter(|v| *v > current))
        .map(crate::update::version_text);
    (m.is_some() || l.is_some()).then_some((m, l))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn v(s: &str) -> SixmVersion {
        SixmVersion::parse(s).unwrap()
    }

    #[test]
    fn upgrades_are_independent() {
        let r = Release { tag: "v0.2.0".into(), notes: "Launcher 3.0.8".into(), ..Default::default() };
        for installed in [v("0.2.1"), v("0.2.0"), SixmVersion::default()] {
            assert_eq!(upgrades(&r, installed, "3.0.7"), Some((None, Some("3.0.8".into()))));
        }
        assert_eq!(upgrades(&r, v("0.1.0"), "3.0.9"), Some((Some("0.2.0".into()), None)));
        assert_eq!(upgrades(&r, v("0.1.0"), "3.0.7"), Some((Some("0.2.0".into()), Some("3.0.8".into()))));
        assert_eq!(upgrades(&r, v("0.2.1"), "3.0.8"), None);
    }

    #[test]
    fn parses_tags_names_and_dlls() {
        assert_eq!(v("v0.0.91-sixm.2"), SixmVersion { upstream: [0, 0, 91], sixm: 2, ..Default::default() });
        assert_eq!(v("SixM 0.0.91-sixm.2"), SixmVersion { upstream: [0, 0, 91], sixm: 2, ..Default::default() });
        assert_eq!(v("SixM 0.0.91-SIXM.12 (test)"), SixmVersion { upstream: [0, 0, 91], sixm: 12, ..Default::default() });
        assert_eq!(v("revived-0.0.91-sixm.2-lan.dll"), SixmVersion { upstream: [0, 0, 91], sixm: 2, ..Default::default() });
        assert_eq!(v("revived-0.0.91-lan.dll"), SixmVersion { upstream: [0, 0, 91], sixm: 0, ..Default::default() });
        assert_eq!(v("v0.0.91"), SixmVersion { upstream: [0, 0, 91], sixm: 0, ..Default::default() });
        assert_eq!(SixmVersion::parse("0.0.91-sixm."), None);
        assert_eq!(SixmVersion::parse("nothing"), None);
        assert_eq!(SixmVersion::parse("0.91"), None);
    }

    #[test]
    fn bridge_order_and_metadata() {
        assert!(v("0.1.0-alpha.1") > v("0.0.92-sixm.100"));
        assert!(v("1.0.0-rc.10") > v("1.0.0-rc.2"));
        assert!(v("1.0.0") > v("1.0.0-rc.10"));
        assert_eq!(v("1.0.0+build.4"), v("1.0.0+build.9"));
        assert_eq!(v("sixm-1.0.0-rc.2-LAN.DLL").to_string(), "1.0.0-rc.2");
        assert_eq!(v("v1.0.0-lan").to_string(), "1.0.0-lan");
        assert!(!v("0.0.92-sixm.7-rc.1").pre.is_empty());
    }

    #[test]
    fn stable_channel_checks_tag_and_github_flag_independently() {
        let release = |tag: &str, prerelease| Release {
            tag: tag.into(), name: "SixM 2.0.0".into(), prerelease,
            notes: "Launcher 3.0.8".into(), ..Default::default()
        };
        let list = [
            release("v1.0.0-rc.01", false),
            release("v0.0.99-sixm.", false),
            release("v0.1.0-rc.10", false),
            release("v0.1.0-rc.2", true),
            release("v0.0.92-sixm.7", false),
        ];
        assert_eq!(crate::update::latest(&list, false).unwrap().tag, "v0.0.92-sixm.7");
        assert_eq!(crate::update::latest(&list, true).unwrap().tag, "v0.1.0-rc.10");
        let list = [release("v0.2.0", true), release("v0.1.0", false), release("v0.1.0-rc.10", false)];
        let stable = crate::update::latest(&list, false).unwrap();
        assert_eq!(stable.tag, "v0.1.0");
        assert_eq!(stable.launcher_version(), Some([3, 0, 8]));
        assert_eq!(crate::update::latest(&list, true).unwrap().tag, "v0.2.0");
    }

    #[test]
    fn mixed_folder_follows_release_precedence() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["revived-0.0.92-sixm.7-lan.dll", "sixm-0.1.0-rc.2-lan.dll",
                     "sixm-0.1.0-rc.10-lan.dll", "sixm-0.1.0-lan.dll"] {
            std::fs::write(dir.path().join(file), b"fixture").unwrap();
            assert_eq!(crate::join::find_dll(dir.path()).unwrap(), dir.path().join(file));
        }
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
        let dll = PathBuf::from("mods").join("revived-0.0.91-sixm.1-lan.dll");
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
