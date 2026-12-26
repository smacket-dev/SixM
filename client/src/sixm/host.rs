//! SixM (protocol 29): what this game runs on (docs/sixm/hosts.md). Every difference between host programs is here, in
//! one [`Profile`] each, so another host is one more entry in [`PROFILES`]. The game versions SixM has addresses for
//! are in [`BUILDS`].

use std::path::{Path, PathBuf};

use revived_net::proto::host::{host_features, HostInfo};

/// A program that runs the game and loads SixM.
#[derive(Debug, PartialEq, Eq)]
pub struct Profile {
    /// What servers are told, and owners write in `sixm_allowedHosts`.
    pub name: &'static str,
    /// For messages.
    pub label: &'static str,
    /// Its program, lower case. Empty: any other.
    exe: &'static str,
    /// The game code it maps is a module with this name prefix.
    pub image_prefix: &'static str,
    /// Whether SixM may hook the game's `look_pull` (frame mode, `SIXM_GAME_THREAD=1`). VODKA always hooks it itself.
    pub frame_hook: bool,
    /// Folders beside or above the program that it loads mods from, besides `LARP_MODS_DIR`.
    mods: &'static [&'static str],
}

// Most LarpMoreBetter installations use larp.exe. Zen 5 uses a separate binary.
const LMB: Profile = Profile {
    name: "larp-more-better",
    label: "LarpMoreBetter",
    exe: "larp-znver5.exe",
    image_prefix: "larp-image-",
    frame_hook: false,
    mods: &["mods", "../mods"],
};

pub const PROFILES: &[Profile] = &[
    Profile { name: "vodka", label: "VODKA", exe: "vodka.exe", image_prefix: "larp-image-", frame_hook: false, mods: &["mods"] },
    // larp's program is in `bin\`, and it loads `mods\` in both folders.
    Profile { name: "larp", label: "larp", exe: "larp.exe", image_prefix: "larp-image-", frame_hook: true, mods: &["mods", "../mods"] },
    LMB,
];

/// A program SixM doesn't know, such as a renamed one. It gets nothing that depends on the host.
pub const OTHER: Profile = Profile { name: "other", label: "an unknown program", exe: "", image_prefix: "larp-image-", frame_hook: false, mods: &["mods"] };

/// The profile for the program at `exe`.
pub fn profile(exe: &str) -> &'static Profile {
    let file = exe.rsplit(['\\', '/']).next().unwrap_or_default().to_ascii_lowercase();
    if file == "larp.exe" {
        if let Some(root) = Path::new(exe).parent().and_then(Path::parent) {
            if root.join("larp-launcher.exe").is_file() && root.join("lmb.toml").is_file() {
                return &LMB;
            }
        }
    }
    PROFILES.iter().find(|p| p.exe == file).unwrap_or(&OTHER)
}

impl Profile {
    /// Where this host loads mods from, given its program's folder and `%LOCALAPPDATA%`.
    pub fn mod_dirs(&self, home: &Path, local: Option<PathBuf>) -> Vec<PathBuf> {
        let above = |d: &str| match d.strip_prefix("../") {
            Some(d) => home.parent().map(|p| p.join(d)),
            None => Some(home.join(d)),
        };
        // larp and its forks also load `%LOCALAPPDATA%\larp\mods`.
        self.mods.iter().filter_map(|d| above(d)).chain(local.map(|l| l.join("larp").join("mods"))).collect()
    }
}

/// Code at an address (from the start of the image) in one game version.
pub type Site = (usize, &'static [u8]);

/// A game version SixM has addresses for.
pub struct Build {
    pub version: &'static str,
    /// Functions spread over the image. Another mod may have hooked one before SixM looks.
    pub sites: &'static [Site],
}

/// The build whose sites are in place, all but at most one of them. `read` fills a buffer from an address in the image.
pub fn find_build<'a>(builds: &'a [Build], read: impl Fn(usize, &mut [u8]) -> bool) -> Option<&'a Build> {
    builds.iter().find(|b| {
        let same = |(rva, code): &&Site| {
            let mut got = vec![0; code.len()];
            read(*rva, &mut got) && got == *code
        };
        b.sites.len() > 2 && b.sites.iter().filter(same).count() + 1 >= b.sites.len()
    })
}

#[cfg(windows)]
pub static BUILDS: &[Build] = &[Build {
    version: "1.0.2.1",
    sites: {
        use viper_rt::layout::game as g;
        &[
            (g::CHEAT_PROCESS_PAD_INPUT.rva as usize, g::CHEAT_PROCESS_PAD_INPUT.bytes),
            (g::VEHICLE_SET_POSITION.rva as usize, g::VEHICLE_SET_POSITION.bytes),
            (g::OUTFIT_LOOKUP.rva as usize, g::OUTFIT_LOOKUP.bytes),
            (g::WEAPON_INFO_FIND.rva as usize, g::WEAPON_INFO_FIND.bytes),
        ]
    },
}];

/// What to tell a player whose game version SixM doesn't know.
pub fn unknown_build(p: &Profile) -> String {
    format!("SixM is off: it doesn't know this version of the game (running on {}). It works with game version 1.0.2.1", p.label)
}

/// What servers hear about this game. A host without a version is told apart by its program's checksum.
pub fn report(p: &Profile, version: Option<String>, exe_sha256: Option<[u8; 32]>, build: &str, addon_loader: bool) -> HostInfo {
    let version = version.or_else(|| exe_sha256.map(|h| format!("sha-{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3])));
    HostInfo::new(p.name, &version.unwrap_or_default(), build, if addon_loader { host_features::ADDONS } else { 0 })
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// The version in a program's file, if it has one.
    pub fn file_version(path: &str) -> Option<String> {
        let path = wide(path);
        // SAFETY: a 0-ended path; no handle is wanted.
        let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut()) };
        if size == 0 {
            return None;
        }
        let mut data = vec![0u64; (size as usize).div_ceil(8)]; // aligned for the struct inside
        let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
        // SAFETY: `data` has room for `size` bytes, and `at` is only used while it lives. The size is checked before the read.
        let v = unsafe {
            if GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0
                || VerQueryValueW(data.as_ptr().cast(), wide("\\").as_ptr(), &mut at, &mut len) == 0
                || at.is_null()
                || (len as usize) < size_of::<VS_FIXEDFILEINFO>()
            {
                return None;
            }
            at.cast::<VS_FIXEDFILEINFO>().read_unaligned()
        };
        let part = |x: u32| (x >> 16, x & 0xffff);
        let ((a, b), (c, d)) = (part(v.dwFileVersionMS), part(v.dwFileVersionLS));
        ((a, b, c, d) != (0, 0, 0, 0)).then(|| if d == 0 { format!("{a}.{b}.{c}") } else { format!("{a}.{b}.{c}.{d}") })
    }

    pub fn loaded(module: &str) -> bool {
        // SAFETY: a 0-ended name; the handle is only compared.
        !unsafe { GetModuleHandleW(wide(module).as_ptr()) }.is_null()
    }
}
#[cfg(windows)]
pub use win::{file_version, loaded};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_have_their_profiles() {
        assert_eq!(profile(r"C:\Games\VODKA\Vodka.EXE").name, "vodka");
        assert_eq!(profile(r"C:\Larp\bin\larp.exe").name, "larp");
        let lmb = profile("LARP-ZNVER5.EXE");
        assert_eq!(lmb.name, "larp-more-better");
        assert!(!lmb.frame_hook);
        assert_eq!(profile(r"C:\Larp\bin\larp2.exe"), &OTHER);
        assert_eq!(profile(""), &OTHER);
        assert!(!profile("vodka.exe").frame_hook && !OTHER.frame_hook, "VODKA hooks look_pull itself");
    }

    #[test]
    fn mod_folders_follow_the_layout() {
        let local = Some(PathBuf::from("/l"));
        let v = profile("vodka.exe").mod_dirs(Path::new("/v"), local.clone());
        assert_eq!(v, [PathBuf::from("/v/mods"), PathBuf::from("/l/larp/mods")]);
        let l = profile("larp.exe").mod_dirs(Path::new("/x/bin"), None);
        assert_eq!(l, [PathBuf::from("/x/bin/mods"), PathBuf::from("/x/mods")]);
        assert_eq!(profile("larp.exe").mod_dirs(Path::new("/"), local).len(), 2);
    }

    #[test]
    fn a_build_needs_all_but_one_site() {
        let builds = [Build { version: "1", sites: &[(0, &[1, 2]), (4, &[3, 4]), (8, &[5]), (9, &[6])] }];
        let found = |mem: Vec<u8>| {
            find_build(&builds, |at, out| mem.get(at..at + out.len()).map(|m| out.copy_from_slice(m)).is_some()).map(|b| b.version)
        };
        let good = vec![1, 2, 0, 0, 3, 4, 0, 0, 5, 6];
        assert_eq!(found(good.clone()), Some("1"));
        let mut hooked = good.clone();
        hooked[0] = 0xe9;
        assert_eq!(found(hooked.clone()), Some("1"));
        hooked[8] = 0;
        assert_eq!(found(hooked), None);
        assert_eq!(found(good[..8].to_vec()), None);
        assert_eq!(found(Vec::new()), None);
    }

    #[test]
    fn reports_say_what_is_known() {
        let h = report(profile("larp.exe"), None, Some([0xab; 32]), "1.0.2.1", true);
        assert_eq!(h.label(), "larp sha-abababab, game 1.0.2.1, add-ons");
        assert_eq!(report(&OTHER, None, None, "1.0.2.1", false).label(), "other, game 1.0.2.1");
        assert_eq!(report(profile("vodka.exe"), Some("0.8.1".into()), Some([1; 32]), "1.0.2.1", false).version, "0.8.1");
    }
}
