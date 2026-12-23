//! SixM v0.5 (protocol 19): what this game answers a server with a client mod policy (docs/sixm/client-mods.md).
//!
//! The host (VODKA, larp) loads every `.dll` and `.asi` in its mods folders with `LoadLibraryW`. When a server asks, and only then,
//! this lists the modules the process has loaded from those folders (not SixM itself), by file name and SHA-256.
//! Folder names, other programs' modules and files that aren't loaded are never sent.

use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use revived_net::proto::mods::ModEntry;
use sha2::{Digest, Sha256};

/// Makes the list on its own thread, since hashing may take a while and the net thread must keep answering.
#[derive(Default)]
pub struct Reporter {
    running: Option<JoinHandle<Option<Vec<ModEntry>>>>,
    done: bool,
}

impl Reporter {
    /// The server wants the list (it asks again until it has it). `true` if this started making it.
    pub fn wanted(&mut self) -> bool {
        if self.done || self.running.is_some() {
            return false;
        }
        self.running = std::thread::Builder::new().name("sixm-mods".into()).spawn(scan).ok();
        self.running.is_some()
    }

    /// The list, once, when it is ready. `None` too if making it failed: the server's next request starts over.
    pub fn poll(&mut self) -> Option<Vec<ModEntry>> {
        let list = self.running.take_if(|t| t.is_finished())?.join().ok()??;
        self.done = true;
        Some(list)
    }
}

/// The mods among `modules` (full paths): those in one of `dirs` or below, except `own` and the files right beside
/// `exe` (VODKA's, should a mods folder contain its folder). Sorted, each once.
fn pick(modules: &[PathBuf], dirs: &[PathBuf], own: &Path, exe: &Path) -> Vec<PathBuf> {
    let own = key(own);
    let folder = |k: &str| k.rsplit_once('\\').map(|(d, _)| d.to_string());
    let home = folder(&key(exe));
    let dirs: Vec<String> = dirs.iter().map(|d| key(d)).filter(|d| !d.is_empty()).map(|d| d + "\\").collect();
    let mut v: Vec<(String, PathBuf)> =
        modules.iter().map(|m| (key(m), m.clone())).filter(|(k, _)| *k != own && folder(k) != home && dirs.iter().any(|d| k.starts_with(d.as_str()))).collect();
    v.sort();
    v.dedup_by(|a, b| a.0 == b.0);
    v.into_iter().map(|(_, m)| m).collect()
}

/// A path as Windows compares them: no case, one kind of separator, no `\\?\` and no separator at the end.
fn key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    s.strip_prefix(r"\\?\").unwrap_or(&s).trim_end_matches('\\').to_string()
}

fn entry(path: &Path) -> ModEntry {
    let hash = || -> std::io::Result<[u8; 32]> {
        let mut h = Sha256::new();
        std::io::copy(&mut std::fs::File::open(path)?, &mut h)?;
        Ok(h.finalize().into())
    };
    // The last part by hand, so Windows paths split in tests on other systems too.
    let full = path.to_string_lossy();
    let name = full.rsplit(['\\', '/']).next().unwrap_or_default().to_string();
    ModEntry { name, sha256: hash().unwrap_or([0; 32]) }
}

/// The folders the host loads mods from: the one SixM was loaded from, the host's own (`host.rs`) and
/// `LARP_MODS_DIR`. The program's own folder never counts (it holds the host's modules).
fn mod_dirs(own: &Path, exe: &Path, env: Option<PathBuf>, local: Option<PathBuf>) -> Vec<PathBuf> {
    let home = exe.parent().unwrap_or(Path::new("")).to_path_buf();
    let mut dirs: Vec<PathBuf> = own.parent().map(Path::to_path_buf).into_iter().chain(super::host::profile(&exe.to_string_lossy()).mod_dirs(&home, local)).chain(env).collect();
    let real: Vec<PathBuf> = dirs.iter().filter_map(|d| d.canonicalize().ok()).collect(); // links and relative paths
    dirs.extend(real);
    dirs.retain(|d| key(d) != key(&home));
    dirs
}

/// The list, or `None` if Windows wouldn't say what is loaded: then nothing is reported, rather than "no mods".
#[cfg(windows)]
fn scan() -> Option<Vec<ModEntry>> {
    let own = win::own_path()?;
    let exe = std::env::current_exe().ok()?;
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dirs = mod_dirs(&own, &exe, var("LARP_MODS_DIR"), var("LOCALAPPDATA"));
    Some(pick(&win::modules()?, &dirs, &own, &exe).iter().map(|p| entry(p)).collect())
}

#[cfg(not(windows))]
fn scan() -> Option<Vec<ModEntry>> {
    Some(Vec::new())
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW};
    use windows_sys::Win32::System::ProcessStatus::EnumProcessModules;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    const FROM_ADDRESS: u32 = 4;
    const UNCHANGED_REFCOUNT: u32 = 2;

    fn path(module: HMODULE) -> PathBuf {
        let mut buf = vec![0u16; 32_768];
        // SAFETY: our buffer and its length. A module unloaded meanwhile fails with length 0.
        let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        <std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&buf[..n.min(buf.len())]).into()
    }

    /// The file this code was loaded from (SixM's DLL).
    pub fn own_path() -> Option<PathBuf> {
        let mut m: HMODULE = std::ptr::null_mut();
        // SAFETY: an address inside this module and an out pointer to our variable; the reference count is unchanged.
        let ok = unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, own_path as *const u16, &mut m) };
        (ok != 0).then(|| path(m))
    }

    /// Every module loaded in this process, by path.
    pub fn modules() -> Option<Vec<PathBuf>> {
        let size = std::mem::size_of::<*mut c_void>();
        let mut handles = vec![std::ptr::null_mut::<c_void>(); 1024];
        loop {
            let mut needed = 0u32;
            // SAFETY: our buffer and its size in bytes; `needed` is ours.
            if unsafe { EnumProcessModules(GetCurrentProcess(), handles.as_mut_ptr(), (handles.len() * size) as u32, &mut needed) } == 0 {
                return None;
            }
            let count = needed as usize / size;
            if count <= handles.len() {
                return Some(handles[..count].iter().map(|&h| path(h)).collect());
            }
            handles.resize(count + 64, std::ptr::null_mut());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(v: &[&str]) -> Vec<PathBuf> {
        v.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn only_loaded_files_in_the_mods_folders_count() {
        let own = Path::new(r"C:\Games\VODKA\mods\sixm.dll");
        let modules = paths(&[
            r"C:\Games\VODKA\vodka.exe",
            r"C:\Windows\System32\kernel32.dll",
            r"C:\Games\VODKA\mods\sixm.dll",
            r"\\?\c:\games\vodka\MODS\Trainer.asi",
            r"C:\Games\VODKA\mods\Trainer.asi",
            r"C:\Games\VODKA\mods\sub\helper.dll",
            r"C:\Games\VODKA\mods-off\old.dll",
            r"D:\more\b.dll",
        ]);
        let got = pick(&modules, &paths(&[r"C:\Games\VODKA\mods\", "D:/more"]), own, Path::new(r"C:\Games\VODKA\vodka.exe"));
        let names: Vec<String> = got.iter().map(|p| entry(p).name.to_lowercase()).collect();
        assert_eq!(names, ["helper.dll", "trainer.asi", "b.dll"]);
        let above = pick(&modules, &paths(&[r"C:\Games"]), own, Path::new(r"C:\Games\VODKA\vodka.exe"));
        assert!(!above.iter().any(|p| p.ends_with(r"C:\Games\VODKA\vodka.exe")) && above.len() == 3, "{above:?}");
        assert_eq!(entry(&got[0]).sha256, [0; 32], "a file that can't be read");
    }

    #[test]
    fn the_programs_own_folder_is_never_a_mods_folder() {
        let dirs = mod_dirs(Path::new("/g/sixm.dll"), Path::new("/g/vodka.exe"), Some("/g/".into()), None);
        assert_eq!(dirs, paths(&["/g/mods"]));
        let dirs = mod_dirs(Path::new("/g/mods/sixm.dll"), Path::new("/g/vodka.exe"), Some("/h".into()), None);
        assert_eq!(dirs, paths(&["/g/mods", "/g/mods", "/h"]));
    }

    #[test]
    fn entries_carry_the_files_checksum() {
        let f = std::env::temp_dir().join(format!("sixm-mod-{}.dll", std::process::id()));
        std::fs::write(&f, b"abc").unwrap();
        let e = entry(&f);
        std::fs::remove_file(&f).unwrap();
        assert_eq!(e.name, f.file_name().unwrap().to_string_lossy());
        assert_eq!(e.sha256, revived_net::proto::sha256(b"abc"));
    }

    #[test]
    fn the_list_is_made_once_per_request_and_handed_over() {
        let mut r = Reporter::default();
        assert!(r.wanted());
        let start = std::time::Instant::now();
        let got = loop {
            if let Some(m) = r.poll() {
                break m;
            }
            assert!(start.elapsed().as_secs() < 10);
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert!(got.len() < 100 && r.poll().is_none() && !r.wanted());
    }
}
