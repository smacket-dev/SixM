//! Describe the declared bytes of one offline server-resource handoff.
use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: resource_handoff <resources-root> <exact-target> [--expect <sha256> | --copy <new-absolute-root> --expect <sha256>]";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let Some(root) = args.next().map(PathBuf::from) else { return usage(); };
    let Some(target) = args.next().and_then(|s| s.into_string().ok()) else { return usage(); };
    if !sixm_assets::manifest::valid_name(&target) {
        return usage();
    }
    let expected = match args.next().as_deref() {
        None => None,
        Some(flag) if flag == OsStr::new("--copy") => {
            let Some(dest) = args.next().map(PathBuf::from) else { return usage(); };
            if args.next().as_deref() != Some(OsStr::new("--expect")) { return usage(); }
            let Some(raw) = args.next().and_then(|s| s.into_string().ok()) else { return usage(); };
            let Some(expected) = sixm_assets::from_hex(&raw).filter(|digest| sixm_assets::hex(digest) == raw) else { return usage(); };
            if args.next().is_some() { return usage(); }
            return match copy_declared(&root, &target, &dest, expected) {
                Ok(fp) => {
                    println!("declared server copy v1: {} resources, {} files, sha256 {}",
                        fp.resources, fp.files, sixm_assets::hex(&fp.digest));
                    ExitCode::SUCCESS
                }
                Err(reason) => refuse(reason),
            };
        }
        Some(flag) if flag == OsStr::new("--expect") => {
            let Some(d) = args.next().and_then(|s| s.into_string().ok()).and_then(|s| sixm_assets::from_hex(&s)) else {
                return usage();
            };
            if args.next().is_some() { return usage(); }
            Some(d)
        }
        _ => return usage(),
    };
    match fingerprint(&root, &target) {
        Ok(fp) if expected.is_none_or(|d| d == fp.digest) => {
            println!("declared server handoff v1: {} resources, {} files, sha256 {}",
                fp.resources, fp.files, sixm_assets::hex(&fp.digest));
            ExitCode::SUCCESS
        }
        Ok(_) => refuse("declared handoff fingerprint differs"),
        Err(reason) => refuse(reason),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn refuse(reason: &'static str) -> ExitCode {
    eprintln!("resource handoff refused: {reason}");
    ExitCode::FAILURE
}

struct Fingerprint {
    resources: usize,
    files: usize,
    digest: sixm_assets::Digest,
}

#[cfg(not(unix))]
fn fingerprint(_: &std::path::Path, _: &str) -> Result<Fingerprint, &'static str> {
    Err("no verified plain-file handoff support on this platform")
}

#[cfg(unix)]
fn fingerprint(root: &std::path::Path, target: &str) -> Result<Fingerprint, &'static str> {
    fingerprint_impl(root, target, None)
}

#[cfg(unix)]
struct CapturedFile {
    relative: PathBuf,
    bytes: Vec<u8>,
}

#[cfg(unix)]
// Reject links or up-level path components; callers must control their roots and exclude concurrent edits.
fn plain_dirs(path: &std::path::Path) -> Result<(), &'static str> {
    use std::path::Component;

    let mut prefix = PathBuf::new();
    for component in path.components() {
        if matches!(component, Component::ParentDir | Component::Prefix(_)) {
            return Err(PLAIN);
        }
        prefix.push(component.as_os_str());
        if !std::fs::symlink_metadata(&prefix).is_ok_and(|m| m.is_dir()) {
            return Err(PLAIN);
        }
    }
    Ok(())
}

#[cfg(unix)]
const PLAIN: &str = "an input is not a plain regular file or directory";

#[cfg(unix)]
fn fingerprint_impl(
    root: &std::path::Path,
    target: &str,
    mut capture: Option<&mut Vec<CapturedFile>>,
) -> Result<Fingerprint, &'static str> {
    use sha2::{Digest as _, Sha256};
    use sixm_resources::{discover_host_layout, MANIFEST_FILE, MAX_MANIFEST_BYTES};
    use std::collections::BTreeSet;
    use std::fs;
    use std::io::{self, Read};
    use std::os::unix::fs::MetadataExt;
    use std::path::{Component, Path};

    const SCOPE: &[u8] = b"SixM declared server resource handoff v1\0";
    const RESOURCES: usize = 16;
    const FILES: usize = 128;
    const EDGES: usize = 256;
    const BYTES: u64 = 16 << 20;
    const FILE_BYTES: u64 = 4 << 20;
    const PATH_BYTES: usize = 512;
    const PATH_DEPTH: usize = 24;
    const BUDGET: &str = "selected handoff exceeds its limits";
    const UNSUPPORTED: &str = "selected handoff contains unsupported declarations";
    const BLOCKED: &str = "selected resource or dependency is missing or blocked";
    const READ: &str = "a selected file could not be read";

    fn frame(hash: &mut Sha256, s: &str) {
        hash.update((s.len() as u32).to_be_bytes());
        hash.update(s.as_bytes());
    }

    if root.as_os_str().is_empty() {
        return Err(PLAIN);
    }
    plain_dirs(root)?;
    let found = discover_host_layout(root)
        .map_err(|_| "the bounded literal resource layout could not be inspected")?;
    let plan = &found.activation_plan().order;
    let eligible: BTreeSet<&str> = plan.iter().map(String::as_str).collect();
    let mut selected: BTreeSet<&str> = BTreeSet::new();
    let mut todo = vec![target];
    let mut edges = 0;
    while let Some(name) = todo.pop() {
        if !eligible.contains(name) {
            return Err(BLOCKED);
        }
        if !selected.insert(name) {
            continue;
        }
        if selected.len() > RESOURCES {
            return Err(BUDGET);
        }
        let m = found.get(name).and_then(|r| r.manifest.as_ref()).ok_or(BLOCKED)?;
        edges += m.dependencies.len();
        if edges > EDGES {
            return Err(BUDGET);
        }
        todo.extend(m.dependencies.iter().map(String::as_str));
    }

    // Plan all selected names and sizes before reading any script/data bytes.
    let mut pending = Vec::new();
    let mut total = 0;
    for name in plan.iter().filter(|name| selected.contains(name.as_str())) {
        let r = found.get(name).ok_or(BLOCKED)?;
        let m = r.manifest.as_ref().ok_or(BLOCKED)?;
        if !sixm_assets::manifest::valid_name(name) || !r.client_scripts.is_empty() ||
            !r.shared_scripts.is_empty() || m.ui_page.is_some() || !m.client_scripts.is_empty() ||
            !m.shared_scripts.is_empty() {
            return Err(UNSUPPORTED);
        }
        let location = r.path.to_str().ok_or(UNSUPPORTED)?;
        if location.len() > PATH_BYTES || r.path.components().count() > PATH_DEPTH {
            return Err(BUDGET);
        }
        if r.path.components().any(|c| !matches!(c, Component::Normal(_))) ||
            location.contains('\\') || location.chars().any(char::is_control) {
            return Err(UNSUPPORTED);
        }
        let folder = root.join(&r.path);
        plain_dirs(&folder)?;
        if !matches!(fs::symlink_metadata(folder.join("stream")), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return Err(UNSUPPORTED);
        }

        let script = r.server_scripts.iter().map(|s| ("server", s.as_str()));
        let data = r.files.iter().map(|s| ("data", s.as_str()));
        let mut seen = BTreeSet::new();
        let mut files = Vec::new();
        for (role, path) in std::iter::once(("manifest", MANIFEST_FILE)).chain(script).chain(data) {
            let clean = sixm_resources::files::clean_path(path).map_err(|_| UNSUPPORTED)?;
            let rel = Path::new(path);
            if path.len() > PATH_BYTES || rel.components().count() > PATH_DEPTH {
                return Err(BUDGET);
            }
            let valid_data = rel.extension().and_then(|v| v.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "json" | "toml" | "csv" | "txt"));
            let valid_script = rel.extension().and_then(|v| v.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "lua" | "js"));
            if clean != path || !seen.insert(path.to_ascii_lowercase()) ||
                rel.components().any(|c| !matches!(c, Component::Normal(_))) ||
                (role == "server" && !valid_script) ||
                (role == "data" && (!valid_data || sixm_assets::refused_type(path))) {
                return Err(UNSUPPORTED);
            }
            let input = folder.join(rel);
            plain_dirs(input.parent().ok_or(PLAIN)?)?;
            let meta = fs::symlink_metadata(&input).map_err(|_| READ)?;
            if !meta.is_file() || meta.nlink() != 1 {
                return Err(PLAIN);
            }
            let file_limit = if role == "manifest" { MAX_MANIFEST_BYTES } else { FILE_BYTES };
            total += 1;
            if meta.len() > file_limit || total > FILES {
                return Err(BUDGET);
            }
            files.push((role, path, input, meta));
        }
        pending.push((name, location, files));
    }

    let mut remaining = BYTES;
    for (_, _, files) in &pending {
        for (_, _, _, m) in files {
            remaining = remaining.checked_sub(m.len()).ok_or(BUDGET)?;
        }
    }

    let mut handoff = Sha256::new();
    handoff.update(SCOPE);
    frame(&mut handoff, target);
    handoff.update((pending.len() as u32).to_be_bytes());
    let mut buffer = [0u8; 64 << 10];
    for (name, location, files) in pending {
        frame(&mut handoff, name);
        frame(&mut handoff, location);
        handoff.update((files.len() as u32).to_be_bytes());
        for (role, path, input, before) in files {
            let f = fs::File::open(input).map_err(|_| READ)?;
            let m = f.metadata().map_err(|_| READ)?;
            if !m.is_file() || m.nlink() != 1 || m.dev() != before.dev() ||
                m.ino() != before.ino() || m.len() != before.len() {
                return Err(PLAIN);
            }
            let mut stream = f.take(m.len() + 1);
            let mut hash = Sha256::new();
            let mut retained = capture.as_ref().map(|_| Vec::with_capacity(m.len() as usize));
            let mut bytes = 0;
            loop {
                let n = stream.read(&mut buffer).map_err(|_| READ)?;
                if n == 0 { break; }
                bytes += n as u64;
                hash.update(&buffer[..n]);
                if let Some(file) = &mut retained { file.extend_from_slice(&buffer[..n]); }
            }
            if bytes != m.len() {
                return Err(READ);
            }
            frame(&mut handoff, role);
            frame(&mut handoff, path);
            handoff.update(bytes.to_be_bytes());
            handoff.update(hash.finalize());
            if let (Some(files), Some(bytes)) = (capture.as_deref_mut(), retained) {
                files.push(CapturedFile { relative: Path::new(location).join(path), bytes });
            }
        }
    }
    Ok(Fingerprint { resources: selected.len(), files: total, digest: handoff.finalize().into() })
}

#[cfg(not(target_os = "linux"))]
fn copy_declared(
    _: &std::path::Path, _: &str, _: &std::path::Path, _: sixm_assets::Digest,
) -> Result<Fingerprint, &'static str> {
    Err("no verified private resource copy support on this platform")
}

#[cfg(target_os = "linux")]
fn copy_declared(
    root: &std::path::Path, target: &str, dest: &std::path::Path, expected: sixm_assets::Digest,
) -> Result<Fingerprint, &'static str> {
    use std::collections::BTreeSet;
    use std::fs::{self, DirBuilder, Metadata, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};

    const DEST: &str = "destination must be a new absolute directory in a plain existing parent outside the source";
    const INCOMPLETE: &str = "private destination incomplete; do not use";

    // A stable, trusted parent is required. No canonicalization is used to authorize a linked
    // destination; checking its plain spelling and using exclusive creation are both mandatory.
    let parent = dest.parent().filter(|_| dest.is_absolute()).ok_or(DEST)?;
    let name = dest.file_name().ok_or(DEST)?;
    plain_dirs(parent).map_err(|_| DEST)?;
    let parent = parent.canonicalize().map_err(|_| DEST)?;
    if parent.join(name).as_os_str() != dest.as_os_str() {
        return Err(DEST);
    }

    let mut selected = Vec::new();
    let approved = fingerprint_impl(root, target, Some(&mut selected))?;
    if approved.digest != expected {
        return Err("declared handoff fingerprint differs");
    }
    let source = root.canonicalize().map_err(|_| DEST)?;
    if parent.starts_with(source) {
        return Err(DEST);
    }
    DirBuilder::new().mode(0o700).create(dest).map_err(|_| DEST)?;

    fn private(m: &Metadata, mode: u32) -> bool { m.mode() & 0o7777 == mode }

    let top = fs::symlink_metadata(dest).map_err(|_| INCOMPLETE)?;
    if !top.is_dir() || !private(&top, 0o700) {
        return Err(INCOMPLETE);
    }
    let mut created = BTreeSet::new();
    for file in selected {
        let rel_parent = file.relative.parent().ok_or(INCOMPLETE)?;
        let mut rel_dir = PathBuf::new();
        for component in rel_parent.components() {
            rel_dir.push(component.as_os_str());
            if created.insert(rel_dir.clone()) {
                let dir = dest.join(&rel_dir);
                DirBuilder::new().mode(0o700).create(&dir).map_err(|_| INCOMPLETE)?;
                let m = fs::symlink_metadata(dir).map_err(|_| INCOMPLETE)?;
                if !m.is_dir() || !private(&m, 0o700) || m.uid() != top.uid() {
                    return Err(INCOMPLETE);
                }
            }
        }
        let mut out = OpenOptions::new().write(true).create_new(true).mode(0o600)
            .open(dest.join(file.relative)).map_err(|_| INCOMPLETE)?;
        let m = out.metadata().map_err(|_| INCOMPLETE)?;
        if !m.is_file() || !private(&m, 0o600) || m.nlink() != 1 || m.uid() != top.uid() {
            return Err(INCOMPLETE);
        }
        out.write_all(&file.bytes).map_err(|_| INCOMPLETE)?;
    }

    let copied = fingerprint(dest, target).map_err(|_| INCOMPLETE)?;
    if copied.digest != expected {
        return Err(INCOMPLETE);
    }
    Ok(copied)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    const HEAD: &str = "fx_version 'cerulean'\ngame 'gta6'\n";

    fn scratch() -> Scratch {
        static N: AtomicUsize = AtomicUsize::new(0);
        let tmp = fs::canonicalize(std::env::temp_dir()).unwrap();
        loop {
            let n = N.fetch_add(1, Ordering::Relaxed);
            let root = tmp.join(format!("sixm-fingerprint-{}-{n}", std::process::id()));
            match fs::create_dir(&root) {
                Ok(()) => return Scratch(root),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("scratch: {e}"),
            }
        }
    }

    fn package(root: &Path) {
        for name in ["helper", "target"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        fs::write(root.join("helper/fxmanifest.lua"), format!("{HEAD}server_script 'server.lua'\n")).unwrap();
        fs::write(root.join("helper/server.lua"), "exports('tag', function() return 'fixture' end)\n").unwrap();
        fs::write(root.join("target/fxmanifest.lua"),
            format!("{HEAD}dependency 'helper'\nserver_script 'server.js'\nfiles {{ 'data.json' }}\n")).unwrap();
        fs::write(root.join("target/server.js"), "console.log(exports['helper'].tag());\n").unwrap();
        fs::write(root.join("target/data.json"), "{\"fixture\":1}\n").unwrap();
    }

    #[test]
    fn exact_declared_handoff_is_independent_of_root_and_unrelated_source() {
        let a = scratch();
        let b = scratch();
        package(&a.0);
        package(&b.0);
        fs::create_dir(a.0.join("unrelated")).unwrap();
        fs::write(a.0.join("unrelated/fxmanifest.lua"), format!("{HEAD}server_script 'other.lua'\n")).unwrap();
        fs::write(a.0.join("unrelated/other.lua"), "error('not run')\n").unwrap();
        let author = fingerprint(&a.0, "target").unwrap();
        let host = fingerprint(&b.0, "target").unwrap();
        assert_eq!((author.resources, author.files), (2, 5));
        assert_eq!(author.digest, host.digest);
        fs::write(a.0.join("unrelated/other.lua"), "error('edited')\n").unwrap();
        assert_eq!(fingerprint(&a.0, "target").unwrap().digest, author.digest);
        fs::write(b.0.join("helper/server.lua"), "exports('tag', function() return 'edited' end)\n").unwrap();
        assert_ne!(fingerprint(&b.0, "target").unwrap().digest, author.digest);
        fs::remove_file(b.0.join("helper/server.lua")).unwrap();
        assert!(fingerprint(&b.0, "target").is_err());
        assert!(fingerprint(&a.0, "missing").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn private_copy_preserves_only_declared_bytes_and_topology() {
        use std::os::unix::fs::MetadataExt;

        let workspace = scratch();
        let base = workspace.0.canonicalize().unwrap();
        let source = base.join("authors");
        let dest = base.join("restored");
        package(&source);
        for (category, resource) in [("[libraries]", "helper"), ("[tracks]", "target")] {
            fs::create_dir(source.join(category)).unwrap();
            fs::rename(source.join(resource), source.join(category).join(resource)).unwrap();
        }
        let track = source.join("[tracks]/target");
        fs::create_dir(track.join("data")).unwrap();
        fs::rename(track.join("data.json"), track.join("data/route.json")).unwrap();
        let manifest = track.join("fxmanifest.lua");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(&manifest, text.replace("data.json", "data/route.json")).unwrap();
        fs::write(track.join("undeclared.txt"), "outside declared bytes\n").unwrap();
        fs::create_dir(source.join("unrelated")).unwrap();
        fs::write(source.join("unrelated/fxmanifest.lua"), format!("{HEAD}server_script 'other.lua'\n")).unwrap();
        fs::write(source.join("unrelated/other.lua"), "error('never run by this tool')\n").unwrap();

        let expected = fingerprint(&source, "target").unwrap();
        assert_eq!((expected.resources, expected.files), (2, 5));
        let mut wrong = expected.digest;
        wrong[0] ^= 1;
        assert!(matches!(copy_declared(&source, "target", &dest, wrong), Err("declared handoff fingerprint differs")));
        assert!(!dest.exists());

        let occupied = base.join("occupied");
        fs::create_dir(&occupied).unwrap();
        fs::write(occupied.join("untouched.txt"), "owned fixture sentinel").unwrap();
        assert!(copy_declared(&source, "target", &occupied, expected.digest).is_err());
        assert_eq!(fs::read_to_string(occupied.join("untouched.txt")).unwrap(), "owned fixture sentinel");
        assert_eq!(fs::read_dir(&occupied).unwrap().count(), 1);
        let nested = source.join("never-created");
        assert!(copy_declared(&source, "target", &nested, expected.digest).is_err());
        assert!(!nested.exists());

        let copied = copy_declared(&source, "target", &dest, expected.digest).unwrap();
        assert_eq!(copied.digest, expected.digest);
        assert_eq!(fingerprint(&dest, "target").unwrap().digest, expected.digest);
        assert!(!dest.join("unrelated").exists());
        assert!(!dest.join("[tracks]/target/undeclared.txt").exists());

        for rel in ["", "[libraries]", "[libraries]/helper", "[tracks]", "[tracks]/target", "[tracks]/target/data"] {
            let m = fs::symlink_metadata(dest.join(rel)).unwrap();
            assert!(m.is_dir());
            assert_eq!(m.mode() & 0o7777, 0o700);
        }
        for rel in ["[libraries]/helper/fxmanifest.lua", "[libraries]/helper/server.lua",
            "[tracks]/target/fxmanifest.lua", "[tracks]/target/server.js", "[tracks]/target/data/route.json"] {
            let read = dest.join(rel);
            let m = fs::symlink_metadata(&read).unwrap();
            assert!(m.is_file());
            assert_eq!((m.mode() & 0o7777, m.nlink()), (0o600, 1));
            assert_eq!(fs::read(&read).unwrap(), fs::read(source.join(rel)).unwrap());
        }
        fs::write(track.join("server.js"), "// changed author source\n").unwrap();
        assert_eq!(fingerprint(&dest, "target").unwrap().digest, expected.digest);
        fs::write(dest.join("[tracks]/target/server.js"), "// changed restored copy\n").unwrap();
        assert_eq!(fs::read_to_string(track.join("server.js")).unwrap(), "// changed author source\n");

        let blocked = base.join("blocked");
        let before = fs::read(&manifest).unwrap();
        fs::write(&manifest, [before.as_slice(), b"shared_script 'server.js'\n"].concat()).unwrap();
        assert!(copy_declared(&source, "target", &blocked, expected.digest).is_err());
        assert!(!blocked.exists());
        assert_eq!(fs::read_to_string(track.join("server.js")).unwrap(), "// changed author source\n");
    }

    #[test]
    fn selected_unsupported_or_oversized_declarations_are_refused() {
        let a = scratch();
        package(&a.0);
        let base = fs::read_to_string(a.0.join("target/fxmanifest.lua")).unwrap();
        for extra in ["shared_script 'server.js'\n", "client_script 'server.js'\n", "ui_page 'https://example.invalid/'\n",
            "server_script '*.js'\n", "dependency 'missing'\n"] {
            fs::write(a.0.join("target/fxmanifest.lua"), format!("{base}{extra}")).unwrap();
            assert!(fingerprint(&a.0, "target").is_err());
        }
        fs::write(a.0.join("target/fxmanifest.lua"), &base).unwrap();
        fs::create_dir(a.0.join("target/stream")).unwrap();
        assert!(fingerprint(&a.0, "target").is_err());
        fs::remove_dir(a.0.join("target/stream")).unwrap();
        fs::File::create(a.0.join("target/data.json")).unwrap().set_len((4 << 20) + 1).unwrap();
        assert!(fingerprint(&a.0, "target").is_err());
    }
}
