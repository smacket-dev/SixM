//! The server side: listing running resources' files in a manifest, with each blob's place on disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sixm_resources::files::{list_tree, resolve_existing};
use sixm_resources::{Resource, UiPage};

use crate::manifest::{valid_name, AssetFile, AssetKind, AssetManifest};
use crate::ui::{PageSource, UiEntry, UiIndex};
use crate::{digest_file, refused_type, Digest, Limits, MAX_STREAM_DEPTH};

/// A blob as the server read it; it is served only while the file still has this size and time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobRef {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// What the asset server serves now.
#[derive(Clone, Debug, Default)]
pub struct Published {
    pub manifest: AssetManifest,
    /// The manifest's text and its SHA-256.
    pub text: Vec<u8>,
    pub id: Digest,
    pub blobs: HashMap<Digest, BlobRef>,
    /// SixM v0.5: the pages of the running resources, and the text served at `/sixm/assets/v1/ui`.
    pub ui: UiIndex,
    pub ui_text: Vec<u8>,
}

impl Published {
    pub fn new(manifest: AssetManifest, blobs: HashMap<Digest, BlobRef>) -> Self {
        let text = manifest.render().into_bytes();
        let id = crate::digest(&text);
        let ui = UiIndex::default();
        let ui_text = ui.render().into_bytes();
        Self { manifest, text, id, blobs, ui, ui_text }
    }

    /// With these pages. Only pages whose file is delivered (or that are URLs) are kept.
    pub fn with_ui(mut self, ui: UiIndex) -> Self {
        let files = &self.manifest.files;
        let entries = ui
            .entries
            .into_iter()
            .filter(|e| match &e.source {
                PageSource::Url(_) => true,
                PageSource::File(p) => files.iter().any(|f| f.kind == AssetKind::File && f.resource == e.resource && f.path == *p),
            })
            .collect();
        self.ui = UiIndex { entries };
        self.ui_text = self.ui.render().into_bytes();
        self
    }
}

/// A file left out, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub resource: String,
    pub path: String,
    pub why: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}: {}", self.resource, self.path, self.why)
    }
}

/// Digests already computed, by file, so a restart of one resource doesn't hash every other file again.
#[derive(Default)]
pub struct DigestMemo(HashMap<PathBuf, (u64, Option<SystemTime>, Digest)>);

impl DigestMemo {
    fn digest(&mut self, path: &Path) -> std::io::Result<(Digest, u64, Option<SystemTime>)> {
        let meta = std::fs::metadata(path)?;
        let modified = meta.modified().ok();
        if let Some((size, m, d)) = self.0.get(path) {
            if *size == meta.len() && *m == modified && modified.is_some() {
                return Ok((*d, *size, modified));
            }
        }
        let (d, size) = digest_file(path)?;
        self.0.insert(path.to_path_buf(), (size, modified, d));
        Ok((d, size, modified))
    }
}

/// Lists the delivered files of `resources` (running, in start order) under the resources folder `root`:
/// each one's `files` entries, then everything under its `stream/` folder. Files that leave the resource
/// folder, can't be read, are of a refused type, or pass `limits` are left out and returned as problems.
pub fn build(root: &Path, resources: &[&Resource], limits: &Limits, memo: &mut DigestMemo) -> (Published, Vec<Problem>) {
    let mut files = Vec::new();
    let mut blobs = HashMap::new();
    let mut problems = Vec::new();
    let mut total = 0u64;
    // SixM v0.5: each add-on's file name, with the digest and place of the file that has it.
    let mut names: HashMap<String, (Digest, String)> = HashMap::new();
    for r in resources {
        let dir = root.join(&r.path);
        let mut wanted: Vec<(AssetKind, String)> = r
            .files
            .iter()
            .map(|p| {
                // SixM v0.5: game content in stream/ is an add-on even if `files` names it too, as FiveM resources often do.
                let game = p.get(..7).is_some_and(|d| d.eq_ignore_ascii_case("stream/")) && crate::addons::file_type(p) != crate::addons::FileType::Data;
                (if game { AssetKind::Stream } else { AssetKind::File }, p.clone())
            })
            .collect();
        let (stream, refused) = list_tree(&dir, "stream", MAX_STREAM_DEPTH);
        for (path, e) in refused {
            problems.push(Problem { resource: r.name.clone(), path, why: e.to_string() });
        }
        wanted.extend(stream.into_iter().map(|p| (AssetKind::Stream, p)));
        if wanted.is_empty() {
            continue;
        }
        if !valid_name(&r.name) {
            problems.push(Problem { resource: r.name.clone(), path: String::new(), why: "its name can't be sent (spaces or over 64 bytes): no files delivered".into() });
            continue;
        }
        let mut seen = std::collections::BTreeSet::new();
        for (kind, path) in wanted {
            let mut problem = |why: String| problems.push(Problem { resource: r.name.clone(), path: path.clone(), why });
            if !seen.insert(path.to_ascii_lowercase()) {
                continue; // listed in `files` and found under stream/: sent once
            }
            if refused_type(&path) {
                problem("programs and code are never delivered (see docs/sixm/assets-policy.md)".into());
                continue;
            }
            let real = match resolve_existing(&dir, &path) {
                Ok(Some(p)) => p,
                Ok(None) => {
                    problem("missing".into());
                    continue;
                }
                Err(e) => {
                    problem(e.to_string());
                    continue;
                }
            };
            let addon = match kind {
                AssetKind::File => None,
                AssetKind::Stream => match crate::addons::check(&path, &real) {
                    Ok(name) => name,
                    Err(why) => {
                        problem(why);
                        continue;
                    }
                },
            };
            let (digest, size, modified) = match memo.digest(&real) {
                Ok(x) => x,
                Err(e) => {
                    problem(format!("can't read it: {e}"));
                    continue;
                }
            };
            if size > limits.max_file {
                problem(format!("takes {size} bytes; a delivered file may take {}", limits.max_file));
                continue;
            }
            if files.len() >= limits.max_files {
                problem(format!("over {} delivered files in all", limits.max_files));
                continue;
            }
            if let Some((d, first)) = addon.as_ref().and_then(|n| names.get(n)) {
                if *d != digest {
                    problem(format!("conflict: {first} has the same name and came first"));
                    continue;
                }
            }
            let new_blob = !blobs.contains_key(&digest);
            if new_blob && total + size > limits.max_total {
                problem(format!("delivered files would take over {} bytes in all", limits.max_total));
                continue;
            }
            if new_blob {
                total += size;
                blobs.insert(digest, BlobRef { path: real, size, modified });
            }
            if let Some(n) = addon {
                names.entry(n).or_insert_with(|| (digest, format!("{}/{path}", r.name)));
            }
            files.push(AssetFile { resource: r.name.clone(), kind, path, size, digest });
        }
    }
    // Keep the manifest's resource lines unique: files of one resource are already contiguous.
    let mut ui = UiIndex::default();
    for r in resources {
        let Some(m) = &r.manifest else { continue };
        if !valid_name(&r.name) {
            continue;
        }
        for (page, loadscreen) in [(&m.ui_page, false), (&m.loadscreen, true)] {
            let source = match page {
                Some(UiPage::File(p)) => match sixm_resources::files::clean_path(&p.pattern) {
                    Ok(p) => PageSource::File(p),
                    Err(e) => {
                        problems.push(Problem { resource: r.name.clone(), path: p.pattern.clone(), why: format!("page left out: {e}") });
                        continue;
                    }
                },
                Some(UiPage::Url(u)) => PageSource::Url(u.clone()),
                None => continue,
            };
            ui.entries.push(UiEntry { resource: r.name.clone(), source, loadscreen, manual_shutdown: loadscreen && m.loadscreen_manual_shutdown });
        }
    }
    let published = Published::new(AssetManifest { files }, blobs);
    let kept = ui.entries.len();
    let published = published.with_ui(ui.clone());
    if published.ui.entries.len() != kept {
        for e in ui.entries.iter().filter(|e| !published.ui.entries.contains(e)) {
            if let PageSource::File(p) = &e.source {
                problems.push(Problem { resource: e.resource.clone(), path: p.clone(), why: "page left out: its file isn't delivered".into() });
            }
        }
    }
    (published, problems)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lists_files_and_stream_and_leaves_out_what_it_must() {
        let base = std::env::temp_dir().join(format!("sixm-assets-build-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("resources");
        let d = root.join("race");
        fs::create_dir_all(d.join("html")).unwrap();
        fs::create_dir_all(d.join("stream/cars")).unwrap();
        fs::write(d.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nfiles { 'html/*', 'stream/car.zft' }\nui_page 'html/index.html'\n").unwrap();
        fs::write(d.join("html/index.html"), "<p>race</p>").unwrap();
        fs::write(d.join("html/copy.html"), "<p>race</p>").unwrap();
        fs::write(d.join("stream/cars/a.bin"), "car").unwrap();
        let mut car = b"RSC8\x03\0\0\0\x10\0\0\0\0\0\0\0".to_vec();
        car.extend([0; 16]);
        fs::write(d.join("stream/car.zft"), &car).unwrap();
        fs::write(d.join("stream/evil.dll"), "MZ").unwrap();
        fs::write(d.join("stream/huge.bin"), vec![0u8; 100]).unwrap();
        let found = sixm_resources::discover(&root);
        let r: Vec<&Resource> = found.resources.iter().collect();
        let limits = Limits { max_file: 50, ..Limits::default() };
        let mut memo = DigestMemo::default();
        let (p, problems) = build(&root, &r, &limits, &mut memo);
        let paths: Vec<_> = p.manifest.files.iter().map(|f| (f.kind, f.path.as_str())).collect();
        assert_eq!(paths, vec![(AssetKind::File, "html/copy.html"), (AssetKind::File, "html/index.html"), (AssetKind::Stream, "stream/car.zft"), (AssetKind::Stream, "stream/cars/a.bin")]);
        assert_eq!(p.blobs.len(), 3, "two identical html files share one blob");
        let why: Vec<_> = problems.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(why, vec!["stream/evil.dll", "stream/huge.bin"]);
        assert_eq!(crate::AssetManifest::parse(&p.text, &Limits::default()).unwrap(), p.manifest);
        assert_eq!(p.ui.page("race").map(|e| &e.source), Some(&PageSource::File("html/index.html".into())));
        assert_eq!(UiIndex::parse(&p.ui_text).unwrap(), p.ui);
        let _ = fs::remove_dir_all(&base);
    }
}
