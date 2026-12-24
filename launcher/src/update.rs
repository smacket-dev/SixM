//! SixM updater. Releases come from smacket-dev/SixM on GitHub.
//!
//! - **Check:** the releases list from api.github.com, read with Windows' own `curl.exe` (in Windows 10 and 11), so the
//!   launcher carries no TLS stack. Stable = releases, Test builds = pre-releases too.
//! - **Download, verify:** the release's `ReVIved-*-Multiplayer-Windows.zip`; its SHA-256 must match GitHub's digest
//!   for the asset when GitHub gives one, and every file installed must match the `SHA256SUMS.txt` inside the zip.
//! - **Back up, install:** the mod (`mods\revived-*.dll`, `server\`, `presets\`) and the launcher are separate. Before
//!   either is replaced, what is there now is copied to `%APPDATA%\ReVIved\versions\<mod|launcher>-<version>\`; the
//!   newest 3 of each are kept, and either one can be rolled back on its own.
//! - **Restart (launcher only):** the new exe is put beside the running one and a small script swaps them once the
//!   launcher has closed, then starts it again (a running exe can't be overwritten on Windows).

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const REPO: &str = crate::brand::REPO; // SixM: SixM's releases
pub const RELEASES_PAGE: &str = crate::brand::RELEASES_PAGE; // SixM
/// How many earlier versions of the mod and of the launcher are kept.
pub const KEEP: usize = 3;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub id: Option<u64>, // SixM: private release downloads
    pub size: u64,
    /// GitHub's own checksum of the file ("sha256:<hex>"), when it gives one.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Release {
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub published: String,
    pub prerelease: bool,
    pub page: String,
    pub assets: Vec<Asset>,
}

impl Release {
    /// The mod version: from the tag (`v0.0.81`) or else the name.
    pub fn mod_version(&self) -> Option<[u16; 3]> {
        parse_version(&self.tag).or_else(|| parse_version(&self.name))
    }
    /// The launcher version, if the notes say it ("Launcher 2.9.0").
    /// Only "Launcher " followed right away by a version counts, so "the Launcher (ReVIved-Launcher.exe) ... 0.0.75"
    /// never reads as launcher 0.0.75.
    pub fn launcher_version(&self) -> Option<[u16; 3]> {
        self.notes.match_indices("Launcher ").find_map(|(i, _)| {
            let rest = &self.notes[i + 9..];
            if rest.starts_with(|c: char| c.is_ascii_digit()) { parse_version(rest) } else { None }
        })
    }
    /// The Windows zip of this release. SixM: never the Linux server's (`SixM-<v>-linux-<arch>.zip`) beside it.
    pub fn zip(&self) -> Option<&Asset> {
        let zip = |a: &&Asset| a.name.ends_with(".zip") && !a.name.contains("-linux-");
        self.assets.iter().find(|a| a.name.ends_with("-Multiplayer-Windows.zip")).or_else(|| self.assets.iter().find(zip))
    }
    /// The notes as short bullet lines (markdown list markers and headings stripped), at most `n`.
    pub fn bullets(&self, n: usize) -> Vec<String> {
        self.notes
            .lines()
            .map(|l| l.trim().trim_start_matches(['-', '*', '#', ' ']).trim().replace("**", "").replace('`', ""))
            .filter(|l| !l.is_empty() && !l.starts_with("```") && !l.starts_with('|'))
            .take(n)
            .collect()
    }
}

/// The first `a.b.c` in `s`.
pub fn parse_version(s: &str) -> Option<[u16; 3]> {
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let mut parts = s[start..].split(|c: char| !c.is_ascii_digit()).take(3);
    let mut v = [0u16; 3];
    for x in &mut v {
        *x = parts.next()?.parse().ok()?;
    }
    Some(v)
}

pub fn version_text(v: [u16; 3]) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

/// The releases in GitHub's JSON (`GET /repos/{owner}/{repo}/releases`), newest first, drafts left out.
pub fn parse_releases(json: &str) -> Result<Vec<Release>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("GitHub's answer isn't JSON: {e}"))?;
    let list = v
        .as_array()
        .ok_or_else(|| v.get("message").and_then(|m| m.as_str()).map_or("GitHub's answer has no releases".to_string(), |m| format!("GitHub: {m}")))?;
    let s = |x: &serde_json::Value, k: &str| x.get(k).and_then(|y| y.as_str()).unwrap_or("").to_string();
    Ok(list
        .iter()
        .filter(|r| !r.get("draft").and_then(|d| d.as_bool()).unwrap_or(false))
        .map(|r| Release {
            tag: s(r, "tag_name"),
            name: s(r, "name"),
            notes: s(r, "body"),
            published: s(r, "published_at"),
            prerelease: r.get("prerelease").and_then(|p| p.as_bool()).unwrap_or(false),
            page: s(r, "html_url"),
            assets: r
                .get("assets")
                .and_then(|a| a.as_array())
                .map(|a| {
                    a.iter()
                        .map(|x| Asset {
                            name: s(x, "name"),
                            url: s(x, "browser_download_url"),
                            id: x.get("id").and_then(|id| id.as_u64()), // SixM: private assets
                            size: x.get("size").and_then(|n| n.as_u64()).unwrap_or(0),
                            sha256: x.get("digest").and_then(|d| d.as_str()).and_then(|d| d.strip_prefix("sha256:")).map(|h| h.to_ascii_lowercase()),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect())
}

/// The newest release for the channel (`test`: pre-releases count too).
pub fn latest(list: &[Release], test: bool) -> Option<&Release> {
    list.iter()
        .filter_map(|r| crate::sixm_version::SixmVersion::of_release(r).map(|v| (v, r)))
        .filter(|(v, r)| test || (!r.prerelease && v.pre.is_empty()))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, r)| r)
}

fn curl() -> std::process::Command {
    #[allow(unused_mut)]
    // Windows 10 and 11 ship curl.exe in System32; elsewhere (the Linux preview) it's plain curl.
    let mut c = std::process::Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// The releases list, from GitHub.
pub fn fetch_releases() -> Result<Vec<Release>, String> {
    let out = curl()
        .args(["-sSL", "--max-time", "20", "-H", "Accept: application/vnd.github+json", "-H", "User-Agent: SixM-Launcher"]) // SixM: brand::USER_AGENT
        .arg(format!("https://api.github.com/repos/{REPO}/releases?per_page=20"))
        .output()
        .map_err(|e| format!("couldn't run curl.exe: {e}"))?;
    if !out.status.success() {
        return Err(format!("couldn't reach GitHub: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    parse_releases(&String::from_utf8_lossy(&out.stdout))
}

/// Downloads `url` to `to` (following redirects).
pub fn download(url: &str, to: &Path) -> Result<(), String> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let out = curl().args(["-sSL", "--fail", "--max-time", "600", "-o"]).arg(to).arg(url).output().map_err(|e| format!("couldn't run curl.exe: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("download failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

pub fn sha256_bytes(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut f, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// The files of a release zip, by their path inside the release folder (the zip's top folder stripped), with the
/// checksums of its SHA256SUMS.txt.
pub struct Unpacked {
    pub files: Vec<(String, Vec<u8>)>,
    pub sums: Vec<(String, String)>,
}

// Bound both the container and the expanded data we keep in memory.
const MAX_ZIP: u64 = 128 << 20;
const MAX_EXPANDED: u64 = 192 << 20;
const MAX_ENTRIES: usize = 256;
const MANIFEST: &str = "SHA256SUMS.txt";

fn release_path(name: &str) -> Result<String, String> {
    let name = name.replace('\\', "/");
    // Both packagers emit ASCII paths. Avoid Windows device names, streams,
    // short-name aliases and components Win32 would silently trim.
    if name.len() > 240 || name.split('/').any(|part| {
        let base = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        part.is_empty()
            || part.trim() != part
            || part.ends_with('.')
            || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b" _-.()".contains(&b))
            || matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || matches!(base.as_bytes(), [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9'])
    }) {
        return Err("unsafe path in release".into());
    }
    Ok(name)
}

fn read_manifest(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "invalid UTF-8 in SHA256SUMS.txt")?;
    let mut seen = std::collections::HashSet::new();
    let mut sums = Vec::new();
    for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
        let (hash, path) = line.split_once("  ").ok_or("malformed SHA256SUMS.txt")?;
        let path = release_path(path)?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || path.eq_ignore_ascii_case(MANIFEST) {
            return Err("invalid checksum record in SHA256SUMS.txt".into());
        }
        if !seen.insert(path.to_ascii_lowercase()) {
            return Err("duplicate path in SHA256SUMS.txt".into());
        }
        sums.push((path, hash.to_ascii_lowercase()));
    }
    if sums.is_empty() || sums.len() >= MAX_ENTRIES {
        return Err("invalid number of checksums in SHA256SUMS.txt".into());
    }
    Ok(sums)
}

pub fn unpack(zip: &Path) -> Result<Unpacked, String> {
    let f = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() > MAX_ZIP {
        return Err("release zip is too large".into());
    }
    let mut z = zip::ZipArchive::new(f).map_err(|e| format!("not a zip: {e}"))?;
    if z.len() > MAX_ENTRIES {
        return Err("too many entries in release zip".into());
    }
    // Includes exact duplicates that ZipArchive otherwise indexes only once.
    z.validate_header_consistency().map_err(|e| format!("inconsistent zip headers: {e}"))?;
    let mut root = None;
    let mut names = std::collections::HashSet::new();
    let mut remaining = MAX_EXPANDED;
    let mut files = Vec::new();
    for i in 0..z.len() {
        let e = z.by_index(i).map_err(|e| e.to_string())?;
        let raw = e.name().map_err(|e| e.to_string())?;
        let name = release_path(raw.strip_suffix(['/', '\\']).unwrap_or(&raw))?;
        if e.is_symlink() || !names.insert(name.to_ascii_lowercase()) {
            return Err("link or duplicate path in release zip".into());
        }
        let (folder, rel) = name.split_once('/').unwrap_or((&name, ""));
        if folder != root.get_or_insert_with(|| folder.to_owned()).as_str() {
            return Err("release zip contains multiple roots".into());
        }
        if e.is_dir() {
            if e.size() != 0 {
                return Err("unexpected directory data in release zip".into());
            }
            continue;
        }
        if rel.is_empty() {
            return Err("release files must share a top-level folder".into());
        }
        let size = e.size();
        let limit = match rel {
            MANIFEST => 128 << 10,
            _ if rel.ends_with(".exe") || rel.ends_with(".dll") => 128 << 20,
            _ => 4 << 20,
        };
        if size == 0 || size > limit || size > remaining {
            return Err(format!("invalid size for {rel} in release zip"));
        }
        remaining -= size;
        let mut b = Vec::new();
        e.take(size + 1).read_to_end(&mut b).map_err(|e| e.to_string())?;
        if b.len() as u64 != size {
            return Err(format!("incorrect expanded size for {rel}"));
        }
        files.push((rel.to_owned(), b));
    }
    let (_, manifest) = files.iter().find(|(n, _)| n == MANIFEST).ok_or("missing SHA256SUMS.txt")?;
    let sums = read_manifest(manifest)?;
    Ok(Unpacked { files, sums })
}

impl Unpacked {
    /// Verify the whole release before selecting either component. A broken
    /// launcher must be detected before the GUI backs up or replaces the mod.
    pub fn verified(&self, pick: impl Fn(&str) -> bool) -> Result<Vec<(&str, &[u8])>, String> {
        use crate::brand::{LAUNCHER_EXE, OLD_LAUNCHER_EXE, OLD_SERVER_EXE, SERVER_EXE};
        let mut pending: std::collections::HashMap<_, _> = self.sums.iter().map(|(n, h)| (n, h)).collect();
        let (mut clients, mut servers, mut launchers) = (0, 0, 0);
        let mut sixm = false;
        let mut out = Vec::new();
        for (n, b) in self.files.iter().filter(|(n, _)| n != MANIFEST) {
            let want = pending.remove(n).ok_or_else(|| format!("{n} is not in SHA256SUMS.txt"))?;
            if sha256_bytes(b) != *want {
                return Err(format!("{n} doesn't match its SHA-256 in SHA256SUMS.txt"));
            }
            if let Some(name) = n.strip_prefix("mods/").filter(|s| !s.contains('/') && crate::join::is_client_dll(s)) {
                clients += 1;
                sixm |= name.to_ascii_lowercase().starts_with("sixm");
            } else if matches!(n.strip_prefix("server/"), Some(SERVER_EXE | OLD_SERVER_EXE)) {
                servers += 1;
            } else if matches!(n.as_str(), LAUNCHER_EXE | OLD_LAUNCHER_EXE) {
                launchers += 1;
            } else if n.starts_with("server/") {
                // SixM: the directory, the relay and the C# host ship beside the server.
            } else if n.to_ascii_lowercase().ends_with(".exe") || n.to_ascii_lowercase().ends_with(".dll") {
                return Err(format!("unexpected executable {n}"));
            }
            if pick(n) {
                out.push((n.as_str(), b.as_slice()));
            }
        }
        if let Some(name) = pending.keys().next() {
            return Err(format!("missing {name} listed in SHA256SUMS.txt"));
        }
        // The legacy kit could be built without a launcher.
        if clients != 1 || servers != 1 || launchers > 1 || (sixm && launchers != 1) {
            return Err("incomplete or ambiguous release payload".into());
        }
        // The manifest is the checked record of the package, so it travels with the mod.
        // An installed folder then lists what it holds, and testers can compare it.
        if pick(MANIFEST) && !out.is_empty() {
            if let Some((n, b)) = self.files.iter().find(|(n, _)| n == MANIFEST) {
                out.push((n.as_str(), b.as_slice()));
            }
        }
        if out.is_empty() {
            return Err("the zip has none of the files to install".into());
        }
        Ok(out)
    }
}

/// What makes up the mod in a release folder: everything but the launcher, including
/// the package's SHA256SUMS.txt.
pub fn is_mod_file(rel: &str) -> bool {
    // Session settings and logs belong to the operator, even on rollback.
    let lower = rel.to_ascii_lowercase();
    // SixM: the C# host's own .json files are part of the program.
    if lower.starts_with("server/dotnet/") {
        return true;
    }
    if lower.ends_with(".log") || lower.ends_with(".json")
        || (lower.ends_with(".toml") && !lower.ends_with(".example.toml"))
    {
        return false;
    }
    rel.starts_with("mods/")
        || rel.starts_with("server/")
        || rel.starts_with("presets/")
        || (!rel.contains('/') && !rel.ends_with(".exe"))
}

pub fn is_launcher_file(rel: &str) -> bool {
    !rel.contains('/') && rel.ends_with(".exe")
}

/// `%APPDATA%\ReVIved\versions`.
pub fn versions_dir() -> PathBuf {
    crate::config::dir().join("versions")
}

/// A kept version: `kind` "mod" or "launcher", its version text, the folder, when it was kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub kind: String,
    pub version: String,
    pub dir: PathBuf,
    pub when: std::time::SystemTime,
}

pub fn kept(dir: &Path, kind: &str) -> Vec<Kept> {
    let mut v: Vec<Kept> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    let version = name.strip_prefix(&format!("{kind}-"))?.to_string();
                    let when = e.metadata().and_then(|m| m.modified()).ok()?;
                    Some(Kept { kind: kind.into(), version, dir: e.path(), when })
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.when.cmp(&a.when));
    v
}

fn copy_tree(from: &Path, to: &Path, pick: &dyn Fn(&str) -> bool, rel: &str) -> std::io::Result<usize> {
    let mut n = 0;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        if crate::mod_install::is_link(&std::fs::symlink_metadata(e.path())?) {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let p = e.path();
        if p.is_dir() && (!rel.is_empty() || matches!(name.as_str(), "mods" | "server" | "presets")) {
            n += copy_tree(&p, &to.join(&name), pick, &r)?;
        } else if p.is_file() && pick(&r) {
            std::fs::create_dir_all(to)?;
            std::fs::copy(&p, to.join(&name))?;
            n += 1;
        }
    }
    Ok(n)
}

/// Copies what `pick` selects of the release folder `home` to `versions/<kind>-<version>` (replacing a copy of the same
/// version), then keeps only the newest [`KEEP`] of that kind. Returns the folder.
pub fn back_up(home: &Path, versions: &Path, kind: &str, version: &str, pick: &dyn Fn(&str) -> bool) -> std::io::Result<PathBuf> {
    if !matches!(kind, "mod" | "launcher") || version.is_empty()
        || !version.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
    {
        return Err(std::io::Error::other("Invalid backup version"));
    }
    std::fs::create_dir_all(versions)?;
    let to = versions.join(format!("{kind}-{version}"));
    let temp = tempfile::tempdir_in(versions)?;
    let staged = temp.path().join("new");
    let previous = temp.path().join("old");
    std::fs::create_dir(&staged)?;
    if copy_tree(home, &staged, pick, "")? == 0 {
        return Err(std::io::Error::other("No files to back up"));
    }
    drop_stale_manifest(&staged, pick)?;
    let replace = to.try_exists()?;
    if replace {
        std::fs::rename(&to, &previous)?;
    }
    if let Err(e) = std::fs::rename(staged, &to) {
        if replace && std::fs::rename(&previous, &to).is_err() {
            return Err(std::io::Error::other(format!("Backup retained in {}", temp.keep().display())));
        }
        return Err(e);
    }
    for old in kept(versions, kind).into_iter().skip(KEEP) {
        let _ = std::fs::remove_dir_all(&old.dir);
    }
    Ok(to)
}

/// SixM: a backup keeps `SHA256SUMS.txt` only if it describes the files backed up with it. Launchers up to
/// 3.0.4 never replaced the list, so a folder they updated can hold the previous build's list.
fn drop_stale_manifest(dir: &Path, pick: &dyn Fn(&str) -> bool) -> std::io::Result<()> {
    let path = dir.join(MANIFEST);
    let Ok(bytes) = std::fs::read(&path) else { return Ok(()) };
    let matches = read_manifest(&bytes).is_ok_and(|sums| {
        sums.iter().filter(|(rel, _)| pick(rel)).all(|(rel, hash)| {
            std::fs::read(dir.join(rel)).is_ok_and(|b| sha256_bytes(&b).eq_ignore_ascii_case(hash))
        })
    });
    if !matches {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

/// Keeps the running launcher as `versions/launcher-<version>/SixM-Launcher.exe` before it is
/// replaced by an update or a roll-back, so either can be undone. Same staging and pruning as
/// [`back_up`].
pub fn keep_launcher(exe: &Path, versions: &Path, version: &str) -> std::io::Result<PathBuf> {
    let bytes = std::fs::read(exe)?;
    std::fs::create_dir_all(versions)?;
    let stage = tempfile::tempdir_in(versions)?;
    std::fs::write(stage.path().join(crate::brand::LAUNCHER_EXE), bytes)?;
    back_up(stage.path(), versions, "launcher", version, &|r| r == crate::brand::LAUNCHER_EXE)
}

pub use crate::mod_install::install_mod;

/// Puts a kept mod back: the current mod is backed up first (so the roll-back can be undone), then the kept files
/// are written over, DLLs that aren't in it removed.
pub fn roll_back_mod(home: &Path, versions: &Path, current: &str, keep: &Kept) -> std::io::Result<()> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    fn walk(d: &Path, rel: &str, out: &mut Vec<(String, Vec<u8>)>) -> std::io::Result<()> {
        for e in std::fs::read_dir(d)? {
            let e = e?;
            if crate::mod_install::is_link(&std::fs::symlink_metadata(e.path())?) {
                return Err(std::io::Error::other("Unexpected link in saved version"));
            }
            let name = e.file_name().to_string_lossy().to_string();
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if e.path().is_dir() {
                walk(&e.path(), &r, out)?;
            } else if is_mod_file(&r) {
                out.push((r, std::fs::read(e.path())?));
            }
        }
        Ok(())
    }
    walk(&keep.dir, "", &mut files)?;
    if !current.is_empty() && current != keep.version {
        back_up(home, versions, "mod", current, &is_mod_file)?;
    }
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    install_mod(home, &refs)?;
    Ok(())
}

/// The launcher swap: writes `new` beside the running exe and a script that waits for this process to end, puts
/// the new exe in place and starts it. The caller then closes the launcher.
pub fn stage_launcher(exe: &Path, new: &[u8]) -> std::io::Result<PathBuf> {
    stage_launcher_in(exe, new, &crate::config::dir())
}

pub(crate) fn stage_launcher_in(exe: &Path, new: &[u8], config: &Path) -> std::io::Result<PathBuf> {
    use std::io::Write;
    if new.is_empty() {
        return Err(std::io::Error::other("Empty launcher update"));
    }
    let staged = staged_launcher(exe);
    let mut file = tempfile::NamedTempFile::new_in(staged.parent().unwrap_or(Path::new(".")))?;
    file.write_all(new)?;
    file.as_file().sync_all()?;
    file.persist(&staged).map_err(|e| e.error)?;
    write_swap(config)
}

/// Where [`stage_launcher`] puts the new exe: beside the running one.
fn staged_launcher(exe: &Path) -> PathBuf {
    exe.parent().unwrap_or(Path::new(".")).join("SixM-Launcher.new.exe") // SixM: name
}

fn write_swap(config: &Path) -> std::io::Result<PathBuf> {
    let script = config.join("swap-launcher.cmd");
    std::fs::create_dir_all(config)?;
    std::fs::write(&script, swap_script(std::process::id()))?;
    Ok(script)
}

/// SixM: a launcher staged by an earlier run that closed without Restart. Writes a swap script for this
/// process, so Restart can still finish it; the script of the earlier run waits for a process that is gone.
pub fn resume_staged(exe: &Path) -> Option<std::io::Result<PathBuf>> {
    resume_staged_in(exe, &crate::config::dir())
}

fn resume_staged_in(exe: &Path, config: &Path) -> Option<std::io::Result<PathBuf>> {
    let staged = staged_launcher(exe);
    staged.is_file().then(|| write_swap(config))
}

/// SixM: the swap script's text. Windows tools are named by full path, because a PATH with Git's `usr\bin`
/// first runs the Unix `find`, which skipped the wait and left the old launcher in place. The move is
/// retried for about 20 seconds in case the exe is still held, and the launcher starts either way.
fn swap_script(pid: u32) -> String {
    format!(
        "@echo off\r\n\
         set \"SYS=%SystemRoot%\\System32\"\r\n\
         :wait\r\n\
         \"%SYS%\\tasklist.exe\" /nh /fi \"PID eq {pid}\" | \"%SYS%\\find.exe\" \" {pid} \" >nul && (\"%SYS%\\ping.exe\" -n 2 127.0.0.1 >nul & goto wait)\r\n\
         set /a tries=0\r\n\
         :move\r\n\
         move /y \"%SIXM_STAGED%\" \"%SIXM_LAUNCHER%\" >nul 2>&1 && goto start\r\n\
         set /a tries+=1\r\n\
         if %tries% lss 20 (\"%SYS%\\ping.exe\" -n 2 127.0.0.1 >nul & goto move)\r\n\
         :start\r\n\
         start \"\" \"%SIXM_LAUNCHER%\"\r\n"
    )
}

/// Keep paths out of batch source so Unicode, literal percent signs and
/// shell metacharacters in the installation directory survive a restart.
#[cfg(windows)]
fn swap_command(script: &Path, exe: &Path) -> std::io::Result<std::process::Command> {
    use std::os::windows::process::CommandExt;
    if script.file_name() != Some(std::ffi::OsStr::new("swap-launcher.cmd")) {
        return Err(std::io::Error::other("Unexpected launcher update script"));
    }
    let staged = staged_launcher(exe);
    for path in [script, &staged] {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_file() || crate::mod_install::is_link(&meta) || meta.len() == 0 {
            return Err(std::io::Error::other("Missing or invalid launcher update file"));
        }
    }
    let root = std::env::var_os("SystemRoot").ok_or_else(|| std::io::Error::other("Missing SystemRoot"))?;
    let mut cmd = std::process::Command::new(PathBuf::from(root).join("System32").join("cmd.exe"));
    cmd.args(["/d", "/v:off", "/c", "swap-launcher.cmd"])
        .current_dir(script.parent().unwrap_or(Path::new(".")))
        .env("SIXM_STAGED", staged)
        .env("SIXM_LAUNCHER", exe)
        .creation_flags(0x0800_0000);
    Ok(cmd)
}

/// Only close the running launcher once Windows accepts the restart request.
pub fn run_swap(script: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        swap_command(script, &std::env::current_exe()?)?.spawn()?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = script;
        Err(std::io::Error::other("Launcher restart requires Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"[
      {"tag_name":"v0.0.82","name":"ReVIved 0.0.82 (test)","body":"- test build","published_at":"2026-12-10T01:00:00Z","prerelease":true,"draft":false,"html_url":"u2","assets":[]},
      {"tag_name":"v0.0.81","name":"ReVIved 0.0.81","body":"Launcher 2.9.0\n- trainer\n- PvP\n\n## Files\n| a | b |","published_at":"2026-12-10T00:30:00Z","prerelease":false,"draft":false,"html_url":"u1",
       "assets":[{"name":"ReVIved-0.0.81-Multiplayer-Windows.zip","browser_download_url":"https://x/z.zip","size":6315824,"digest":"sha256:ABCDEF"}]},
      {"tag_name":"v0.0.90","name":"draft","body":"","prerelease":false,"draft":true,"assets":[]}
    ]"#;

    #[test]
    fn releases_parse_and_channels_pick() {
        let l = parse_releases(JSON).unwrap();
        assert_eq!(l.len(), 2, "drafts left out");
        let stable = latest(&l, false).unwrap();
        assert_eq!(stable.mod_version(), Some([0, 0, 81]));
        assert_eq!(stable.launcher_version(), Some([2, 9, 0]));
        let loose = Release { notes: "Start the Launcher (ReVIved-Launcher.exe). New in 0.0.75: **fixes**".into(), ..stable.clone() };
        assert_eq!(loose.launcher_version(), None);
        assert_eq!(loose.bullets(1), vec!["Start the Launcher (ReVIved-Launcher.exe). New in 0.0.75: fixes"]);
        assert_eq!(stable.zip().unwrap().sha256.as_deref(), Some("abcdef"));
        assert_eq!(stable.bullets(5), vec!["Launcher 2.9.0", "trainer", "PvP", "Files"]);
        assert_eq!(latest(&l, true).unwrap().tag, "v0.0.82");
        assert!(parse_releases(r#"{"message":"API rate limit exceeded"}"#).unwrap_err().contains("rate limit"));
    }

    #[test]
    fn the_linux_server_is_not_the_windows_zip() {
        let asset = |n: &str| Asset { name: n.into(), ..Default::default() };
        for label in ["0.0.92-sixm.5", "v0.1.0", "v0.2.1"] {
            let linux = asset(&format!("SixM-{label}-linux-x86_64.zip"));
            let windows = format!("SixM-{label}.zip");
            let mut r = Release {
                assets: vec![asset("SHA256SUMS.txt"), linux.clone(), asset(&windows)],
                ..Default::default()
            };
            assert_eq!(r.zip().unwrap().name, windows);
            r.assets = vec![linux];
            assert!(r.zip().is_none());
        }
    }

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
            for (n, b) in files {
                z.start_file(format!("ReVIved-0.0.81/{n}"), o).unwrap();
                std::io::Write::write_all(&mut z, b).unwrap();
            }
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn install_back_up_keep_three_and_roll_back() {
        let t = tempfile::tempdir().unwrap();
        let (home, versions) = (t.path().join("home"), t.path().join("versions"));
        std::fs::create_dir_all(home.join("mods")).unwrap();
        std::fs::write(home.join("mods/revived-0.0.80-lan.dll"), b"old").unwrap();
        let dll: &[u8] = b"new dll";
        let sums = format!(
            "{}  mods/revived-0.0.81-lan.dll\n{}  server/revived-server.exe\n{}  ReVIved-Launcher.exe\n",
            sha256_bytes(dll),
            sha256_bytes(b"srv"),
            sha256_bytes(b"exe")
        );
        let package = [
            ("mods/revived-0.0.81-lan.dll", dll),
            ("server/revived-server.exe", b"srv".as_slice()),
            ("ReVIved-Launcher.exe", b"exe".as_slice()),
            ("SHA256SUMS.txt", sums.as_bytes()),
        ];
        let zip = t.path().join("r.zip");
        // The whole release is verified, whichever files are picked.
        std::fs::write(&zip, zip_of(&[&package[..], &[("TESTS.md", b"x".as_slice())]].concat())).unwrap();
        let err = unpack(&zip).unwrap().verified(|n| n.starts_with("mods/")).unwrap_err();
        assert!(err.contains("TESTS.md is not in SHA256SUMS"), "every file must be listed");
        std::fs::write(&zip, zip_of(&package)).unwrap();
        let u = unpack(&zip).unwrap();
        let files = u.verified(|n| n.starts_with("mods/")).unwrap();
        for v in ["0.0.77", "0.0.78", "0.0.79", "0.0.80"] {
            back_up(&home, &versions, "mod", v, &is_mod_file).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(kept(&versions, "mod").iter().map(|k| k.version.as_str()).collect::<Vec<_>>(), vec!["0.0.80", "0.0.79", "0.0.78"], "newest 3 kept");
        install_mod(&home, &files).unwrap();
        assert!(!home.join("mods/revived-0.0.80-lan.dll").exists() && home.join("mods/revived-0.0.81-lan.dll").exists());
        let k = kept(&versions, "mod").into_iter().find(|k| k.version == "0.0.80").unwrap();
        roll_back_mod(&home, &versions, "0.0.81", &k).unwrap();
        assert_eq!(std::fs::read(home.join("mods/revived-0.0.80-lan.dll")).unwrap(), b"old");
        assert!(!home.join("mods/revived-0.0.81-lan.dll").exists());
        assert!(kept(&versions, "mod").iter().any(|k| k.version == "0.0.81"), "the roll-back is undoable");
        // A tampered file is refused.
        let bad = format!("{}  mods/revived-0.0.81-lan.dll\n", sha256_bytes(b"something else"));
        std::fs::write(&zip, zip_of(&[("mods/revived-0.0.81-lan.dll", dll), ("SHA256SUMS.txt", bad.as_bytes())])).unwrap();
        assert!(unpack(&zip).unwrap().verified(is_mod_file).unwrap_err().contains("doesn't match"));
    }

    #[test]
    fn release_candidate_upgrade_and_rollback_keep_distinct_versions() {
        use crate::sixm_version::SixmVersion;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let versions = temp.path().join("versions");
        let installed = || SixmVersion::of_dll(crate::join::find_dll(&home.join("mods")).as_deref());
        let rc = "mods/sixm-1.0.0-rc.10-lan.dll";
        let stable = "mods/sixm-1.0.0-lan.dll";
        install_mod(&home, &[(rc, b"candidate")]).unwrap();
        let settings = home.join("mods/revived.toml");
        std::fs::write(&settings, b"legacy settings").unwrap();
        let before = installed();
        assert_eq!(before.to_string(), "1.0.0-rc.10");
        back_up(&home, &versions, "mod", &before.to_string(), &is_mod_file).unwrap();
        install_mod(&home, &[(stable, b"stable")]).unwrap();
        let current = installed();
        assert!(current > before);
        assert_eq!(current.to_string(), "1.0.0");
        assert!(!home.join(rc).exists());
        let saved = kept(&versions, "mod").pop().unwrap();
        assert_eq!(saved.version, before.to_string());
        roll_back_mod(&home, &versions, &current.to_string(), &saved).unwrap();
        assert_eq!(installed(), before);
        assert_eq!(std::fs::read(home.join(rc)).unwrap(), b"candidate");
        assert!(!home.join(stable).exists());
        assert_eq!(std::fs::read(settings).unwrap(), b"legacy settings");
        assert!(kept(&versions, "mod").iter().any(|k| k.version == "1.0.0"));
    }

    #[test]
    fn programs_beside_the_server_are_installed_and_others_refused() {
        let package = |extra: &str| {
            let t = tempfile::tempdir().unwrap();
            let names = [
                "mods/sixm-0.0.92-sixm.6-lan.dll",
                "server/sixm-server.exe",
                "SixM-Launcher.exe",
                "server/sixm-relay.exe",
                "server/dotnet/SixM.Core.dll",
                "server/dotnet/SixM.DotNetHost.runtimeconfig.json",
                "server/types/lua/shared.lua",
                "server/types/js/shared.d.ts",
                extra,
            ];
            let sums: String = names.iter().map(|n| format!("{}  {n}\n", sha256_bytes(b"x"))).collect();
            let mut files: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, b"x".as_slice())).collect();
            files.push((MANIFEST, sums.as_bytes()));
            let zip = t.path().join("p.zip");
            std::fs::write(&zip, zip_of(&files)).unwrap();
            unpack(&zip).unwrap().verified(is_mod_file).map(|f| f.into_iter().map(|(n, _)| n.to_string()).collect::<Vec<_>>())
        };
        let got = package("server/sixm-directory.exe").unwrap();
        for n in ["server/sixm-directory.exe", "server/sixm-relay.exe", "server/dotnet/SixM.Core.dll", "server/dotnet/SixM.DotNetHost.runtimeconfig.json", "server/types/lua/shared.lua", "server/types/js/shared.d.ts"] {
            assert!(got.iter().any(|g| g == n), "{n} is installed");
        }
        for n in ["other.exe", "mods/other.dll", "presets/other.dll"] {
            assert!(package(n).unwrap_err().contains("unexpected executable"), "{n}");
        }
    }

    /// The updater on a real archive: `SIXM_RELEASE_ZIP=<zip> cargo test release_zip_installs -- --ignored`.
    /// Build-Candidate.ps1 runs it on every archive it makes.
    #[test]
    #[ignore = "needs SIXM_RELEASE_ZIP"]
    fn release_zip_installs() {
        let u = unpack(Path::new(&std::env::var_os("SIXM_RELEASE_ZIP").expect("set SIXM_RELEASE_ZIP"))).unwrap();
        assert_eq!(u.verified(is_launcher_file).unwrap().len(), 1);
        let home = tempfile::tempdir().unwrap();
        install_mod(home.path(), &u.verified(is_mod_file).unwrap()).unwrap();
        for (n, b) in u.files.iter().filter(|(n, _)| !is_launcher_file(n)) {
            assert_eq!(std::fs::read(home.path().join(n)).ok().as_ref(), Some(b), "{n} is installed");
        }
    }

    #[test]
    fn checksums_follow_the_installed_mod() {
        let t = tempfile::tempdir().unwrap();
        let (home, versions) = (t.path().join("home"), t.path().join("versions"));
        let package = |dll: &[u8]| {
            let sums = format!(
                "{}  mods/sixm-0.0.91-sixm.2-lan.dll\n{}  server/sixm-server.exe\n{}  SixM-Launcher.exe\n",
                sha256_bytes(dll),
                sha256_bytes(b"srv"),
                sha256_bytes(b"exe")
            );
            let zip = t.path().join("p.zip");
            let files = [
                ("mods/sixm-0.0.91-sixm.2-lan.dll", dll),
                ("server/sixm-server.exe", b"srv".as_slice()),
                ("SixM-Launcher.exe", b"exe".as_slice()),
                ("SHA256SUMS.txt", sums.as_bytes()),
            ];
            std::fs::write(&zip, zip_of(&files)).unwrap();
            (unpack(&zip).unwrap(), sums)
        };
        // A folder from before checksums were part of the mod: a client and a stale list.
        std::fs::create_dir_all(home.join("mods")).unwrap();
        std::fs::write(home.join("mods/sixm-0.0.91-sixm.1-lan.dll"), b"one").unwrap();
        back_up(&home, &versions, "mod", "0.0.91-sixm.1", &is_mod_file).unwrap();
        std::fs::write(home.join("SHA256SUMS.txt"), b"stale").unwrap();

        let (u, sums) = package(b"two");
        let files = u.verified(is_mod_file).unwrap();
        assert!(files.iter().any(|(n, _)| *n == "SHA256SUMS.txt"), "the list is installed with the mod");
        assert!(u.verified(|n| n.starts_with("mods/")).unwrap().iter().all(|(n, _)| *n != "SHA256SUMS.txt"));
        install_mod(&home, &files).unwrap();
        assert_eq!(std::fs::read_to_string(home.join("SHA256SUMS.txt")).unwrap(), sums);

        let k = kept(&versions, "mod").into_iter().find(|k| k.version == "0.0.91-sixm.1").unwrap();
        roll_back_mod(&home, &versions, "0.0.91-sixm.2", &k).unwrap();
        assert!(!home.join("SHA256SUMS.txt").exists(), "an older kept version without a list drops the newer one");
        assert!(home.join("mods/sixm-0.0.91-sixm.1-lan.dll").exists());
        let undo = kept(&versions, "mod").into_iter().find(|k| k.version == "0.0.91-sixm.2").unwrap();
        assert_eq!(std::fs::read_to_string(undo.dir.join("SHA256SUMS.txt")).unwrap(), sums, "kept with its version");
        roll_back_mod(&home, &versions, "0.0.91-sixm.1", &undo).unwrap();
        assert_eq!(std::fs::read_to_string(home.join("SHA256SUMS.txt")).unwrap(), sums);
    }

    #[test]
    fn interrupted_restart_keeps_the_existing_launcher() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("SixM-Launcher.exe");
        std::fs::write(&exe, b"current").unwrap();
        let script = stage_launcher_in(&exe, b"complete", t.path()).unwrap();
        assert!(stage_launcher_in(&exe, b"", t.path()).is_err());
        assert_eq!(std::fs::read(staged_launcher(&exe)).unwrap(), b"complete");
        std::fs::remove_file(staged_launcher(&exe)).unwrap();
        #[cfg(windows)]
        assert!(swap_command(&script, &exe).is_err());
        assert!(script.is_file());
        assert_eq!(std::fs::read(&exe).unwrap(), b"current");
    }

    #[test]
    fn a_staged_launcher_is_resumed_by_the_next_run() {
        let t = tempfile::tempdir().unwrap();
        let (exe, config) = (t.path().join("SixM-Launcher.exe"), t.path().join("config"));
        std::fs::write(&exe, b"old").unwrap();
        assert!(resume_staged_in(&exe, &config).is_none(), "nothing staged, nothing to resume");
        std::fs::write(staged_launcher(&exe), b"new").unwrap();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("swap-launcher.cmd"), "waits for PID 1").unwrap();
        let script = resume_staged_in(&exe, &config).unwrap().unwrap();
        let text = std::fs::read_to_string(&script).unwrap();
        assert!(text.contains(&format!("\"PID eq {}\"", std::process::id())), "waits for this run");
        assert!(text.contains("%SIXM_STAGED%"));
    }

    #[test]
    fn backups_drop_a_list_for_other_files() {
        let t = tempfile::tempdir().unwrap();
        let (home, versions) = (t.path().join("home"), t.path().join("versions"));
        std::fs::create_dir_all(home.join("mods")).unwrap();
        // An old launcher installed sixm.3 over sixm.2 but left the sixm.2 list.
        let stale = format!("{}  mods/sixm-0.0.91-sixm.2-lan.dll\n{}  SixM-Launcher.exe\n", sha256_bytes(b"two"), sha256_bytes(b"exe"));
        std::fs::write(home.join("mods/sixm-0.0.91-sixm.3-lan.dll"), b"three").unwrap();
        std::fs::write(home.join("SHA256SUMS.txt"), &stale).unwrap();
        let dir = back_up(&home, &versions, "mod", "0.0.91-sixm.3", &is_mod_file).unwrap();
        assert!(dir.join("mods/sixm-0.0.91-sixm.3-lan.dll").exists());
        assert!(!dir.join("SHA256SUMS.txt").exists(), "a list for another build is not kept");
        assert!(home.join("SHA256SUMS.txt").exists(), "the installed folder is left alone");

        // A matching list is kept even though it names the launcher, which a mod backup leaves out.
        let good = format!("{}  mods/sixm-0.0.91-sixm.3-lan.dll\n{}  SixM-Launcher.exe\n", sha256_bytes(b"three"), sha256_bytes(b"exe"));
        std::fs::write(home.join("SHA256SUMS.txt"), &good).unwrap();
        let dir = back_up(&home, &versions, "mod", "0.0.91-sixm.3", &is_mod_file).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("SHA256SUMS.txt")).unwrap(), good);

        // A changed file makes the list stale too.
        std::fs::write(home.join("mods/sixm-0.0.91-sixm.3-lan.dll"), b"edited").unwrap();
        let dir = back_up(&home, &versions, "mod", "0.0.91-sixm.3", &is_mod_file).unwrap();
        assert!(!dir.join("SHA256SUMS.txt").exists());
    }

    #[test]
    fn launcher_is_kept_before_it_is_replaced() {
        let t = tempfile::tempdir().unwrap();
        let versions = t.path().join("versions");
        let exe = t.path().join("Renamed-Launcher.exe");
        for v in ["3.0.1", "3.0.2", "3.0.3", "3.0.4"] {
            std::fs::write(&exe, v).unwrap();
            let dir = keep_launcher(&exe, &versions, v).unwrap();
            assert_eq!(std::fs::read(dir.join(crate::brand::LAUNCHER_EXE)).unwrap(), v.as_bytes());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let names: Vec<_> = kept(&versions, "launcher").into_iter().map(|k| k.version).collect();
        assert_eq!(names, ["3.0.4", "3.0.3", "3.0.2"], "newest {KEEP} kept");
        assert!(keep_launcher(&exe, &versions, "../x").is_err(), "version names stay inside versions");
        assert_eq!(std::fs::read_dir(&versions).unwrap().count(), KEEP, "no staging left behind");
    }

    #[test]
    fn versions_from_text() {
        assert_eq!(parse_version("v0.0.81"), Some([0, 0, 81]));
        assert_eq!(parse_version("ReVIved 0.1.2 (test)"), Some([0, 1, 2]));
        assert_eq!(parse_version("nothing"), None);
    }

    /// SixM: the swap waits for the running exe even when PATH finds Git's Unix `find` first.
    #[cfg(windows)]
    #[test]
    fn swap_script_waits_with_unix_tools_first_on_path() {
        let t = tempfile::tempdir().unwrap();
        let sys = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let exe = t.path().join("Old-Launcher.exe");
        let staged = staged_launcher(&exe);
        std::fs::copy(sys.join("ping.exe"), &exe).unwrap();
        std::fs::copy(sys.join("ping.exe"), &staged).unwrap();
        std::fs::write(&staged, [std::fs::read(&staged).unwrap(), b"new".to_vec()].concat()).unwrap();
        // A decoy find and ping that always fail, first on PATH, as with Git's usr\bin.
        let decoys = t.path().join("bin");
        std::fs::create_dir_all(&decoys).unwrap();
        for tool in ["find.cmd", "tasklist.cmd", "ping.cmd", "timeout.cmd"] {
            std::fs::write(decoys.join(tool), "@exit /b 1\r\n").unwrap();
        }
        let mut running = std::process::Command::new(&exe).args(["-n", "4", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let script = t.path().join("swap-launcher.cmd");
        std::fs::write(&script, swap_script(running.id())).unwrap();
        let path = format!("{};{}", decoys.display(), std::env::var("PATH").unwrap_or_default());
        let status = swap_command(&script, &exe).unwrap().env("PATH", path).status().unwrap();
        assert!(status.success());
        assert!(running.try_wait().unwrap().is_some(), "the swap waited for the running exe to end");
        assert!(!staged.exists(), "the staged launcher was moved into place");
        assert!(std::fs::read(&exe).unwrap().ends_with(b"new"));
    }
}
