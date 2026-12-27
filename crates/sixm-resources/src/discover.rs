//! Finds resources under a `resources/` folder and decides which may be activated.
//!
//! Layout rules from FiveM's introduction to resources: every folder under `resources/`
//! is a resource, except folders named in `[brackets]`, which are categories and may
//! contain resources and further categories. A resource is named after its folder and
//! needs an `fxmanifest.lua`.
//!
//! SixM additions, all decided before anything runs:
//! - Folders and files are visited in byte order of their names, so results do not depend
//!   on the file system.
//! - Folders whose names start with `.` (such as `.git`) are skipped.
//! - Symbolic links that lead outside the resources root, or outside a resource's own
//!   folder for its files, are refused. Globs do not descend into linked folders.
//! - Resource names must be unique ignoring ASCII case, since servers run on Windows.
//! - A resource is blocked if it has errors, needs a missing or blocked dependency, or is
//!   part of a dependency cycle. The rest get a start order where every dependency starts
//!   first and ties are broken by name.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::diag::Diagnostic;
use crate::glob;
use crate::manifest::{parse_manifest, parse_plain_manifest, Manifest, PathSpec, ScriptKind, UiPage};
use crate::{LEGACY_MANIFEST_FILE, MANIFEST_FILE, MAX_MANIFEST_BYTES};

const MAX_DEPTH: usize = 32;

/// A discovered resource.
#[derive(Debug, Clone, PartialEq)]
pub struct Resource {
    /// Folder name, used to refer to the resource.
    pub name: String,
    /// Category folders it sits in, outermost first, such as `["[gameplay]"]`.
    pub categories: Vec<String>,
    /// Folder relative to the resources root.
    pub path: PathBuf,
    /// The manifest, if it parsed without errors.
    pub manifest: Option<Manifest>,
    /// Files matched by `client_script(s)`, relative to the resource folder, `/`-separated.
    pub client_scripts: Vec<String>,
    pub server_scripts: Vec<String>,
    pub shared_scripts: Vec<String>,
    /// SixM v0.4: scripts of other resources among the above, as written (`@resource/file.lua`), with that resource's
    /// folder relative to the resources root.
    pub borrowed: BTreeMap<String, PathBuf>,
    /// Files matched by `file(s)`.
    pub files: Vec<String>,
    /// True if any error was found for this resource itself.
    pub has_errors: bool,
}

impl Resource {
    pub fn scripts(&self, kind: ScriptKind) -> &[String] {
        match kind {
            ScriptKind::Client => &self.client_scripts,
            ScriptKind::Server => &self.server_scripts,
            ScriptKind::Shared => &self.shared_scripts,
        }
    }

    /// The bytes of script `file`, which is one of this resource's or one it borrows (`@resource/file.lua`), from the
    /// resources folder `root`. Never from outside the folder of the resource it belongs to.
    pub fn read_script(&self, root: &Path, file: &str, limit: u64) -> Result<Vec<u8>, String> {
        let (dir, rel) = match file.strip_prefix('@') {
            None => (&self.path, file),
            Some(f) => {
                let dir = self.borrowed.get(file).ok_or_else(|| format!("{file}: no such resource"))?;
                (dir, f.split_once('/').map_or("", |(_, f)| f))
            }
        };
        match crate::files::read_file(&root.join(dir), rel, limit) {
            Ok(Some(b)) => Ok(b),
            Ok(None) => Err(format!("{file}: missing script")),
            Err(e) => Err(format!("{file}: {e}")),
        }
    }
}

/// A resource that cannot be activated, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    pub name: String,
    pub reason: String,
}

/// Which resources may start, and in what order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ActivationPlan {
    /// Resource names in start order: every dependency comes before its dependents.
    pub order: Vec<String>,
    /// Resources that must not start, sorted by name.
    pub blocked: Vec<Blocked>,
}

/// Result of [`discover`].
#[derive(Debug, Clone, PartialEq)]
pub struct Discovery {
    pub root: PathBuf,
    /// Resources in discovery order.
    pub resources: Vec<Resource>,
    /// Every problem found, in discovery order, then dependency problems.
    pub diagnostics: Vec<Diagnostic>,
    plan: ActivationPlan,
    provided: BTreeMap<String, String>,
}

impl Discovery {
    pub fn get(&self, name: &str) -> Option<&Resource> {
        self.resources.iter().find(|r| r.name == name)
    }

    /// The resource that stands in for `name` (its manifest's `provide`), if no resource has that name.
    pub fn provider(&self, name: &str) -> Option<&str> {
        self.provided.get(name).map(String::as_str)
    }

    /// Every such name with its stand-in.
    pub fn provided(&self) -> &BTreeMap<String, String> {
        &self.provided
    }

    pub fn activation_plan(&self) -> &ActivationPlan {
        &self.plan
    }

    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter().filter(|d| d.is_error())
    }
}

/// An offline layout could not be checked completely. No partial plan is returned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutScanError {
    Budget,
    Unsupported,
    Unreadable,
}

const LAYOUT_CATEGORY_DEPTH: usize = 8;
const LAYOUT_PATH_DEPTH: usize = 16;

#[derive(Default)]
struct Scan {
    // None is ordinary discovery: do not apply offline restrictions.
    remaining: Option<[usize; 4]>,
    stopped: Option<LayoutScanError>,
}

const ENTRIES: usize = 0;
const MANIFESTS: usize = 1;
const BYTES: usize = 2;
const REFERENCES: usize = 3;

impl Scan {
    fn stop(&mut self, reason: LayoutScanError) -> bool {
        self.stopped.get_or_insert(reason);
        false
    }

    fn spend(&mut self, kind: usize, amount: usize) -> bool {
        if self.stopped.is_some() { return false; }
        let Some(remaining) = &mut self.remaining else { return true };
        match remaining[kind].checked_sub(amount) {
            Some(left) => { remaining[kind] = left; true }
            None => self.stop(LayoutScanError::Budget),
        }
    }

    // Do not follow any linked leaf or linked relative component in this offline subset.
    // A missing declaration is left for the ordinary manifest diagnostics.
    fn plain(&mut self, path: &Path) -> bool {
        if self.remaining.is_none() { return true; }
        match fs::symlink_metadata(path) {
            Ok(m) => {
                if m.file_type().is_symlink() { return self.stop(LayoutScanError::Unsupported); }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if m.is_file() && m.nlink() != 1 { return self.stop(LayoutScanError::Unsupported); }
                }
                true
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => true,
            Err(_) => self.stop(LayoutScanError::Unreadable),
        }
    }

    fn literal(&mut self, dir: &Path, spec: &PathSpec) -> bool {
        if !self.spend(REFERENCES, 1) { return false; }
        if spec.pattern.starts_with('@') { return self.stop(LayoutScanError::Unsupported); }
        let pattern = spec.pattern.trim_start_matches("./");
        // Do not build an unbounded FileIndex for glob matches in the offline subset.
        if glob::is_glob(pattern) { return self.stop(LayoutScanError::Unsupported); }
        let Ok(clean) = crate::files::clean_path(pattern) else { return self.stop(LayoutScanError::Unsupported) };
        if clean != pattern { return self.stop(LayoutScanError::Unsupported); }
        let mut path = dir.to_path_buf();
        for (i, part) in Path::new(&clean).components().enumerate() {
            if i >= LAYOUT_PATH_DEPTH { return self.stop(LayoutScanError::Budget); }
            path.push(part);
            if !self.plain(&path) { return false; }
        }
        true
    }
}

/// Runs the existing manifest and dependency checks on a smaller, offline layout subset.
/// Only literal file references are supported. The caller supplies a plain, controlled root.
pub fn discover_host_layout(root: &Path) -> Result<Discovery, LayoutScanError> {
    let mut scan = Scan { remaining: Some([4096, 128, 8 * 1024 * 1024, 8192]), stopped: None };
    discover_with(root, &mut scan)
}

/// Discovers every resource under `root` and checks it. Never panics on bad input; every
/// problem is reported in [`Discovery::diagnostics`].
pub fn discover(root: &Path) -> Discovery {
    discover_with(root, &mut Scan::default()).expect("ordinary discovery does not stop on layout restrictions")
}

fn discover_with(root: &Path, scan: &mut Scan) -> Result<Discovery, LayoutScanError> {
    let mut diags = Vec::new();
    let mut resources = Vec::new();
    if !scan.plain(root) { return Err(scan.stopped.expect("offline scan stopped")); }
    match fs::canonicalize(root) {
        Ok(canon) if canon.is_dir() => {
            let mut w = Walker { root_canon: canon.clone(), diags: &mut diags, out: &mut resources, seen: HashSet::new(), scan };
            w.seen.insert(canon.clone());
            w.walk(&canon, PathBuf::new(), Vec::new(), 0);
        }
        _ if scan.remaining.is_some() => return Err(LayoutScanError::Unreadable),
        _ => diags.push(Diagnostic::error(format!("resources folder `{}` does not exist", root.display()))),
    }
    if let Some(reason) = scan.stopped { return Err(reason); }
    check_duplicates(&mut resources, &mut diags);
    let provided = stand_ins(&mut resources, &mut diags);
    find_borrowed(root, &mut resources, &provided, &mut diags);
    let plan = plan(&resources, &mut diags);
    Ok(Discovery { root: root.to_path_buf(), resources, diagnostics: diags, plan, provided })
}

struct Walker<'a> {
    root_canon: PathBuf,
    diags: &'a mut Vec<Diagnostic>,
    out: &'a mut Vec<Resource>,
    seen: HashSet<PathBuf>,
    scan: &'a mut Scan,
}

fn sorted_entries(dir: &Path, scan: &mut Scan) -> std::io::Result<Vec<(String, PathBuf)>> {
    let mut v = Vec::new();
    let mut bad = Vec::new();
    for e in fs::read_dir(dir)? {
        if !scan.spend(ENTRIES, 1) { return Err(std::io::Error::other("offline layout entry budget")); }
        let e = e?;
        match e.file_name().into_string() {
            Ok(n) => v.push((n, e.path())),
            Err(raw) => bad.push(raw),
        }
    }
    v.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    if !bad.is_empty() {
        // Names that are not valid Unicode cannot be referred to from a manifest.
        v.push((String::from("\u{fffd}"), PathBuf::new()));
    }
    Ok(v)
}

impl Walker<'_> {
    fn walk(&mut self, dir: &Path, rel: PathBuf, categories: Vec<String>, depth: usize) {
        if self.scan.stopped.is_some() { return; }
        if self.scan.remaining.is_some() && depth > LAYOUT_CATEGORY_DEPTH {
            self.scan.stop(LayoutScanError::Budget);
            return;
        }
        if depth > MAX_DEPTH {
            self.diags.push(Diagnostic::error("categories are nested too deeply").in_file(&rel));
            return;
        }
        let entries = match sorted_entries(dir, self.scan) {
            Ok(e) => e,
            Err(e) => {
                if self.scan.remaining.is_some() { self.scan.stop(LayoutScanError::Unreadable); }
                self.diags.push(Diagnostic::error(format!("cannot read folder: {e}")).in_file(&rel));
                return;
            }
        };
        for (name, path) in entries {
            if self.scan.stopped.is_some() { return; }
            if name == "\u{fffd}" && path.as_os_str().is_empty() {
                self.diags.push(Diagnostic::warning("skipped a folder whose name is not valid Unicode").in_file(&rel));
                continue;
            }
            if name.starts_with('.') {
                continue;
            }
            let child_rel = rel.join(&name);
            if !self.scan.plain(&path) { return; }
            let Ok(meta) = fs::metadata(&path) else {
                if self.scan.remaining.is_some() { self.scan.stop(LayoutScanError::Unreadable); return; }
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            let canon = match fs::canonicalize(&path) {
                Ok(c) => c,
                Err(e) => {
                    if self.scan.remaining.is_some() { self.scan.stop(LayoutScanError::Unreadable); return; }
                    self.diags.push(Diagnostic::error(format!("cannot resolve folder: {e}")).in_file(&child_rel));
                    continue;
                }
            };
            if !canon.starts_with(&self.root_canon) {
                if self.scan.remaining.is_some() { self.scan.stop(LayoutScanError::Unsupported); return; }
                self.diags.push(
                    Diagnostic::error("links outside the resources folder; it was not loaded").in_file(&child_rel),
                );
                continue;
            }
            if !self.seen.insert(canon.clone()) {
                self.diags.push(
                    Diagnostic::error("is a link to a folder that was already loaded; it was not loaded again")
                        .in_file(&child_rel),
                );
                continue;
            }
            if name.len() >= 2 && name.starts_with('[') && name.ends_with(']') {
                let mut cats = categories.clone();
                cats.push(name);
                self.walk(&canon, child_rel, cats, depth + 1);
            } else if let Some(r) = load_resource(&canon, &name, child_rel, categories.clone(), self.diags, self.scan) {
                self.out.push(r);
            }
        }
    }
}

fn read_manifest(path: &Path, scan: &mut Scan) -> Result<String, String> {
    let limit = scan.remaining.map_or(MAX_MANIFEST_BYTES, |left| MAX_MANIFEST_BYTES.min(left[BYTES] as u64));
    let f = fs::File::open(path).map_err(|e| format!("cannot open: {e}"))?;
    let mut buf = Vec::new();
    f.take(limit + 1).read_to_end(&mut buf).map_err(|e| format!("cannot read: {e}"))?;
    if buf.len() as u64 > limit {
        if scan.remaining.is_some() { scan.stop(LayoutScanError::Budget); }
        return Err(format!("is larger than {} bytes", MAX_MANIFEST_BYTES));
    }
    scan.spend(BYTES, buf.len());
    String::from_utf8(buf).map_err(|_| "is not valid UTF-8".to_string())
}

fn load_resource(
    dir: &Path,
    name: &str,
    rel: PathBuf,
    categories: Vec<String>,
    diags: &mut Vec<Diagnostic>,
    scan: &mut Scan,
) -> Option<Resource> {
    let manifest_path = dir.join(MANIFEST_FILE);
    let manifest_rel = rel.join(MANIFEST_FILE);
    if !scan.plain(&manifest_path) { return None; }
    if !manifest_path.is_file() {
        let legacy = dir.join(LEGACY_MANIFEST_FILE);
        if !scan.plain(&legacy) { return None; }
        if legacy.is_file() {
            diags.push(
                Diagnostic::error(format!(
                    "uses the old `{LEGACY_MANIFEST_FILE}`, which SixM does not load; rename it to `{MANIFEST_FILE}` and use fx_version and game"
                ))
                .for_resource(name)
                .in_file(rel.join(LEGACY_MANIFEST_FILE)),
            );
            return Some(Resource::empty(name, categories, rel));
        }
        diags.push(
            Diagnostic::warning(format!("folder has no `{MANIFEST_FILE}` and is not a resource"))
                .for_resource(name)
                .in_file(&rel),
        );
        return None;
    }
    let mut res = Resource::empty(name, categories, rel);
    let attach = |d: Diagnostic| d.for_resource(name).in_file(&manifest_rel);
    if !scan.spend(MANIFESTS, 1) { return None; }
    let src = match read_manifest(&manifest_path, scan) {
        Ok(s) => s,
        Err(e) => {
            diags.push(attach(Diagnostic::error(format!("manifest {e}"))));
            return Some(res);
        }
    };
    let (manifest, found) = if scan.remaining.is_some() { parse_plain_manifest(&src) } else { parse_manifest(&src) };
    res.has_errors = found.iter().any(Diagnostic::is_error);
    diags.extend(found.into_iter().map(attach));
    let Some(manifest) = manifest else { return Some(res) };

    if scan.remaining.is_some() {
        let page = match &manifest.ui_page { Some(UiPage::File(page)) => Some(page), _ => None };
        let screen = match &manifest.loadscreen { Some(UiPage::File(page)) => Some(page), _ => None };
        let references = manifest.client_scripts.iter().chain(&manifest.server_scripts)
            .chain(&manifest.shared_scripts).chain(&manifest.files).chain(page).chain(screen);
        if !scan.spend(REFERENCES, manifest.dependencies.len()) {
            return None;
        }
        for spec in references {
            if !scan.literal(dir, spec) { return None; }
        }
    }

    let mut files = FileIndex::new(dir);
    let mut errs = Vec::new();
    let mut resolve = |specs: &[PathSpec], kind: Option<ScriptKind>, errs: &mut Vec<Diagnostic>| {
        let mut out: Vec<String> = Vec::new();
        for spec in specs {
            if spec.pattern.starts_with('@') {
                // Checked once every resource is known (`find_borrowed`).
                if !out.contains(&spec.pattern) {
                    out.push(spec.pattern.clone());
                }
                continue;
            }
            for f in files.resolve(spec, errs) {
                if let Some(kind) = kind {
                    if let Some(msg) = script_type_error(&f, kind) {
                        errs.push(Diagnostic::error(msg).at_line(spec.line));
                        continue;
                    }
                }
                if !out.contains(&f) {
                    out.push(f);
                }
            }
        }
        out
    };
    res.client_scripts = resolve(&manifest.client_scripts, Some(ScriptKind::Client), &mut errs);
    res.server_scripts = resolve(&manifest.server_scripts, Some(ScriptKind::Server), &mut errs);
    res.shared_scripts = resolve(&manifest.shared_scripts, Some(ScriptKind::Shared), &mut errs);
    res.files = resolve(&manifest.files, None, &mut errs);
    for (key, page) in [("ui_page", &manifest.ui_page), ("loadscreen", &manifest.loadscreen)] {
        let Some(UiPage::File(page)) = page else { continue };
        let found = files.resolve(page, &mut errs);
        if let Some(f) = found.first() {
            if !res.files.contains(f) {
                errs.push(
                    Diagnostic::error(format!("{key} `{}` must also be listed in `files`", page.pattern))
                        .at_line(page.line),
                );
            }
        }
    }
    res.has_errors |= errs.iter().any(Diagnostic::is_error);
    diags.extend(errs.into_iter().map(attach));
    res.manifest = Some(manifest);
    Some(res)
}

/// Which resource stands in for each name that manifests `provide` and no resource has, and dependencies on such a
/// name turned into dependencies on that resource. With several, the first by name does it.
fn stand_ins(resources: &mut [Resource], diags: &mut Vec<Diagnostic>) -> BTreeMap<String, String> {
    let names: HashSet<String> = resources.iter().map(|r| r.name.clone()).collect();
    let mut provided: BTreeMap<String, String> = BTreeMap::new();
    let mut by_name: Vec<&Resource> = resources.iter().collect();
    by_name.sort_by(|a, b| a.name.cmp(&b.name));
    for r in by_name {
        for name in r.manifest.iter().filter(|_| !r.has_errors).flat_map(|m| &m.provides) {
            let why = if names.contains(name) {
                format!("provides `{name}`, but there is a resource of that name, which is used")
            } else if let Some(other) = provided.get(name) {
                format!("provides `{name}`, but {other} does already")
            } else {
                provided.insert(name.clone(), r.name.clone());
                continue;
            };
            diags.push(Diagnostic::warning(why).for_resource(&r.name).in_file(r.path.join(MANIFEST_FILE)));
        }
    }
    for r in resources {
        let Some(m) = &mut r.manifest else { continue };
        let mut needs: Vec<String> = Vec::new();
        for d in std::mem::take(&mut m.dependencies) {
            let d = provided.get(&d).cloned().unwrap_or(d);
            // A resource that needs what it provides itself has it.
            if !needs.contains(&d) && (d != r.name || !m.provides.iter().any(|p| provided.get(p) == Some(&r.name))) {
                needs.push(d);
            }
        }
        m.dependencies = needs;
    }
    provided
}

/// Finds the scripts resources take from each other (`@resource/file.lua`).
fn find_borrowed(root: &Path, resources: &mut [Resource], provided: &BTreeMap<String, String>, diags: &mut Vec<Diagnostic>) {
    let folders: HashMap<String, PathBuf> = resources.iter().map(|r| (r.name.clone(), r.path.clone())).collect();
    for r in resources {
        let Some(m) = &r.manifest else { continue };
        let mut errs = Vec::new();
        for spec in m.shared_scripts.iter().chain(&m.client_scripts).chain(&m.server_scripts) {
            let Some((other, file)) = spec.pattern.strip_prefix('@').and_then(|p| p.split_once('/')) else { continue };
            if r.borrowed.contains_key(&spec.pattern) {
                continue;
            }
            let why = match folders.get(provided.get(other).map_or(other, String::as_str)) {
                None => format!("`{}`: there is no resource `{other}`", spec.pattern),
                Some(dir) => match crate::files::resolve_existing(&root.join(dir), file) {
                    Ok(Some(at)) if at.is_file() => {
                        r.borrowed.insert(spec.pattern.clone(), dir.clone());
                        continue;
                    }
                    Ok(_) => format!("file `{}` does not exist", spec.pattern),
                    Err(e) => format!("`{}`: {e}", spec.pattern),
                },
            };
            errs.push(Diagnostic::error(why).at_line(spec.line).for_resource(&r.name).in_file(r.path.join(MANIFEST_FILE)));
        }
        r.has_errors |= !errs.is_empty();
        diags.extend(errs);
    }
}

fn script_type_error(file: &str, kind: ScriptKind) -> Option<String> {
    let lower = file.to_ascii_lowercase();
    if lower.ends_with(".lua") || lower.ends_with(".js") {
        return None;
    }
    // SixM v0.4: C# assemblies run on the server (crates/sixm-dotnet). Clients get no .NET code: a server
    // could send them anything, and SixM has no client-side sandbox for it.
    if lower.ends_with(".net.dll") && kind == ScriptKind::Server {
        return None;
    }
    let side = match kind {
        ScriptKind::Client => "client",
        ScriptKind::Server => "server",
        ScriptKind::Shared => "shared",
    };
    if lower.ends_with(".net.dll") {
        Some(format!("{side} script `{file}` is a C# assembly; SixM runs C# on the server only, so list it in server_scripts"))
    } else {
        Some(format!("{side} script `{file}` is not a .lua or .js file"))
    }
}

impl Resource {
    fn empty(name: &str, categories: Vec<String>, path: PathBuf) -> Self {
        Self {
            name: name.to_string(),
            categories,
            path,
            manifest: None,
            client_scripts: Vec::new(),
            server_scripts: Vec::new(),
            shared_scripts: Vec::new(),
            borrowed: BTreeMap::new(),
            files: Vec::new(),
            has_errors: true,
        }
    }
}

/// Lists a resource's files once, for glob matching.
struct FileIndex {
    dir: PathBuf,
    listing: Option<Vec<(String, bool)>>,
}

impl FileIndex {
    fn new(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf(), listing: None }
    }

    /// Every file under the resource folder as (relative path, stays inside the folder).
    /// Linked folders are not entered.
    fn listing(&mut self) -> &[(String, bool)] {
        if self.listing.is_none() {
            let mut out = Vec::new();
            let mut stack = vec![(self.dir.clone(), String::new(), 0usize)];
            while let Some((dir, prefix, depth)) = stack.pop() {
                let Ok(entries) = sorted_entries(&dir, &mut Scan::default()) else { continue };
                let mut subdirs = Vec::new();
                for (name, path) in entries {
                    if path.as_os_str().is_empty() {
                        continue;
                    }
                    let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
                    let Ok(lmeta) = fs::symlink_metadata(&path) else { continue };
                    if lmeta.is_dir() {
                        if depth < MAX_DEPTH {
                            subdirs.push((path, rel, depth + 1));
                        }
                    } else if lmeta.file_type().is_symlink() {
                        let inside = fs::canonicalize(&path).map(|c| c.starts_with(&self.dir)).unwrap_or(false);
                        if fs::metadata(&path).map(|m| m.is_file()).unwrap_or(false) {
                            out.push((rel, inside));
                        }
                    } else if lmeta.is_file() {
                        out.push((rel, true));
                    }
                }
                stack.extend(subdirs.into_iter().rev());
            }
            out.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            self.listing = Some(out);
        }
        self.listing.as_deref().unwrap()
    }

    fn resolve(&mut self, spec: &PathSpec, errs: &mut Vec<Diagnostic>) -> Vec<String> {
        let pattern = spec.pattern.trim_start_matches("./").to_string();
        if glob::is_glob(&pattern) {
            let mut out = Vec::new();
            for (rel, inside) in self.listing() {
                if glob::matches(&pattern, rel) {
                    if *inside {
                        out.push(rel.clone());
                    } else {
                        errs.push(
                            Diagnostic::error(format!("`{rel}` (matched by `{pattern}`) links outside the resource folder"))
                                .at_line(spec.line),
                        );
                    }
                }
            }
            if out.is_empty() {
                errs.push(Diagnostic::warning(format!("pattern `{pattern}` matches no files")).at_line(spec.line));
            }
            return out;
        }
        let full = self.dir.join(&pattern);
        match fs::canonicalize(&full) {
            Err(_) => {
                errs.push(Diagnostic::error(format!("file `{pattern}` does not exist")).at_line(spec.line));
                Vec::new()
            }
            Ok(c) if !c.starts_with(&self.dir) => {
                errs.push(
                    Diagnostic::error(format!("file `{pattern}` links outside the resource folder")).at_line(spec.line),
                );
                Vec::new()
            }
            Ok(c) if !c.is_file() => {
                errs.push(Diagnostic::error(format!("`{pattern}` is a folder, not a file")).at_line(spec.line));
                Vec::new()
            }
            Ok(_) => vec![pattern.trim_end_matches('/').to_string()],
        }
    }
}

fn check_duplicates(resources: &mut [Resource], diags: &mut Vec<Diagnostic>) {
    let mut by_key: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, r) in resources.iter().enumerate() {
        by_key.entry(r.name.to_ascii_lowercase()).or_default().push(i);
    }
    for idx in by_key.values().filter(|v| v.len() > 1) {
        let paths: Vec<String> =
            idx.iter().map(|&i| resources[i].path.display().to_string().replace('\\', "/")).collect();
        for &i in idx {
            resources[i].has_errors = true;
            diags.push(
                Diagnostic::error(format!(
                    "resource name is used more than once ({}); rename all but one",
                    paths.join(", ")
                ))
                .for_resource(&resources[i].name)
                .in_file(&resources[i].path),
            );
        }
    }
}

fn plan(resources: &[Resource], diags: &mut Vec<Diagnostic>) -> ActivationPlan {
    let names: HashSet<&str> = resources.iter().map(|r| r.name.as_str()).collect();
    let mut blocked: BTreeMap<String, String> = BTreeMap::new();
    let mut deps: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for r in resources {
        if r.has_errors {
            blocked.entry(r.name.clone()).or_insert_with(|| "it has errors".into());
            continue;
        }
        let list: Vec<&str> =
            r.manifest.as_ref().map(|m| m.dependencies.iter().map(String::as_str).collect()).unwrap_or_default();
        for d in &list {
            if !names.contains(d) {
                diags.push(
                    Diagnostic::error(format!("depends on `{d}`, which was not found"))
                        .for_resource(&r.name)
                        .in_file(r.path.join(MANIFEST_FILE)),
                );
                blocked.entry(r.name.clone()).or_insert_with(|| format!("dependency `{d}` was not found"));
            }
        }
        deps.insert(&r.name, list);
    }

    // Dependency cycles, found as strongly connected components.
    for scc in tarjan(&deps) {
        let self_loop = scc.len() == 1 && deps[scc[0]].contains(&scc[0]);
        if scc.len() < 2 && !self_loop {
            continue;
        }
        let cycle = describe_cycle(&scc, &deps);
        for &n in &scc {
            let r = resources.iter().find(|r| r.name == n).unwrap();
            diags.push(
                Diagnostic::error(format!("dependency cycle: {cycle}"))
                    .for_resource(n)
                    .in_file(r.path.join(MANIFEST_FILE)),
            );
            blocked.insert(n.to_string(), format!("dependency cycle: {cycle}"));
        }
    }

    // Anything that needs a blocked resource is blocked too.
    loop {
        let mut changed = false;
        for (&n, list) in &deps {
            if blocked.contains_key(n) {
                continue;
            }
            if let Some(d) = list.iter().find(|d| blocked.contains_key(**d)) {
                blocked.insert(n.to_string(), format!("dependency `{d}` cannot start"));
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Kahn's algorithm, always taking the smallest ready name.
    let active: Vec<&str> = deps.keys().copied().filter(|n| !blocked.contains_key(*n)).collect();
    let mut remaining: HashMap<&str, usize> = HashMap::new();
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
    for &n in &active {
        let unique: BTreeSet<&str> = deps[n].iter().copied().collect();
        remaining.insert(n, unique.len());
        for d in unique {
            dependents.entry(d).or_default().push(n);
        }
    }
    let mut ready: BTreeSet<&str> = active.iter().copied().filter(|n| remaining[n] == 0).collect();
    let mut order = Vec::new();
    while let Some(n) = ready.pop_first() {
        order.push(n.to_string());
        for &m in dependents.get(n).map(Vec::as_slice).unwrap_or(&[]) {
            let c = remaining.get_mut(m).unwrap();
            *c -= 1;
            if *c == 0 {
                ready.insert(m);
            }
        }
    }
    debug_assert_eq!(order.len(), active.len());

    ActivationPlan {
        order,
        blocked: blocked.into_iter().map(|(name, reason)| Blocked { name, reason }).collect(),
    }
}

/// Strongly connected components of the dependency graph (edges to unknown names ignored).
fn tarjan<'a>(g: &BTreeMap<&'a str, Vec<&'a str>>) -> Vec<Vec<&'a str>> {
    struct St<'a> {
        index: HashMap<&'a str, usize>,
        low: HashMap<&'a str, usize>,
        on: HashSet<&'a str>,
        stack: Vec<&'a str>,
        next: usize,
        out: Vec<Vec<&'a str>>,
    }
    fn visit<'a>(v: &'a str, g: &BTreeMap<&'a str, Vec<&'a str>>, s: &mut St<'a>) {
        s.index.insert(v, s.next);
        s.low.insert(v, s.next);
        s.next += 1;
        s.stack.push(v);
        s.on.insert(v);
        for &w in &g[v] {
            if !g.contains_key(w) {
                continue;
            }
            if !s.index.contains_key(w) {
                visit(w, g, s);
                let lw = s.low[w];
                let lv = s.low.get_mut(v).unwrap();
                *lv = (*lv).min(lw);
            } else if s.on.contains(w) {
                let iw = s.index[w];
                let lv = s.low.get_mut(v).unwrap();
                *lv = (*lv).min(iw);
            }
        }
        if s.low[v] == s.index[v] {
            let mut comp = Vec::new();
            loop {
                let w = s.stack.pop().unwrap();
                s.on.remove(w);
                comp.push(w);
                if w == v {
                    break;
                }
            }
            comp.sort();
            s.out.push(comp);
        }
    }
    let mut s = St { index: HashMap::new(), low: HashMap::new(), on: HashSet::new(), stack: Vec::new(), next: 0, out: Vec::new() };
    for &v in g.keys() {
        if !s.index.contains_key(v) {
            visit(v, g, &mut s);
        }
    }
    s.out.sort();
    s.out
}

/// A shortest cycle through the smallest name in the component, like `a -> b -> a`.
fn describe_cycle(scc: &[&str], g: &BTreeMap<&str, Vec<&str>>) -> String {
    let start = scc[0];
    let inside: HashSet<&str> = scc.iter().copied().collect();
    let mut parent: HashMap<&str, &str> = HashMap::new();
    let mut queue = VecDeque::from([start]);
    let mut seen = HashSet::from([start]);
    let mut last = start;
    'bfs: while let Some(v) = queue.pop_front() {
        let mut next: Vec<&str> = g[v].iter().copied().filter(|w| inside.contains(w)).collect();
        next.sort();
        for w in next {
            if w == start {
                last = v;
                break 'bfs;
            }
            if seen.insert(w) {
                parent.insert(w, v);
                queue.push_back(w);
            }
        }
    }
    let mut path = vec![last];
    while let Some(&p) = parent.get(path.last().unwrap()) {
        path.push(p);
    }
    path.reverse();
    path.push(start);
    path.join(" -> ")
}
