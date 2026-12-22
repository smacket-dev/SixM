//! The asset manifest: which files of which resources players get, each pinned by size and SHA-256.
//!
//! It is plain text, one entry per line, so it can be read in a log or with `curl`:
//!
//! ```text
//! sixm-assets 1
//! resource race
//! file 1234 <sha256 hex> html/index.html
//! stream 5678 <sha256 hex> stream/car.bin
//! ```
//!
//! The path is the rest of the line (it may hold spaces). The manifest's own SHA-256 names the
//! version: the server sends it as the `ETag`, and the client keeps it with the activated set.

use std::collections::BTreeSet;

use crate::{digest, from_hex, hex, refused_type, Digest, Limits, MAX_MANIFEST_BYTES};

/// The first line of every manifest.
pub const HEADER: &str = "sixm-assets 1";
/// Longest resource name.
pub const MAX_NAME: usize = 64;

/// Where a file is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AssetKind {
    /// Listed in `file(s)`: scripts and the UI page read it.
    File,
    /// Under `stream/`: game assets for the game to load.
    Stream,
}

impl AssetKind {
    fn word(self) -> &'static str {
        match self {
            AssetKind::File => "file",
            AssetKind::Stream => "stream",
        }
    }
}

/// One file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetFile {
    pub resource: String,
    pub kind: AssetKind,
    /// Relative to the resource folder, `/`-separated.
    pub path: String,
    pub size: u64,
    pub digest: Digest,
}

/// Every delivered file of every running resource, resources in start order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssetManifest {
    pub files: Vec<AssetFile>,
}

/// Why a manifest is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    TooLarge(u64),
    NotText,
    BadHeader,
    Line(usize, String),
    TooManyFiles(usize),
    FileTooLarge(String, u64),
    TotalTooLarge(u64),
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ManifestError::TooLarge(n) => write!(f, "the manifest takes {n} bytes; at most {MAX_MANIFEST_BYTES} are read"),
            ManifestError::NotText => write!(f, "the manifest isn't UTF-8 text"),
            ManifestError::BadHeader => write!(f, "the manifest doesn't start with `{HEADER}` (a newer or older server?)"),
            ManifestError::Line(n, why) => write!(f, "manifest line {n}: {why}"),
            ManifestError::TooManyFiles(n) => write!(f, "the manifest lists {n} files; the limit is lower"),
            ManifestError::FileTooLarge(p, n) => write!(f, "{p} takes {n} bytes, over the file size limit"),
            ManifestError::TotalTooLarge(n) => write!(f, "the files take {n} bytes in all, over the limit"),
        }
    }
}

impl std::error::Error for ManifestError {}

/// A resource name the manifest can carry.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.chars().any(|c| c.is_control() || c.is_whitespace() || c == '/' || c == '\\')
        && name != "."
        && name != ".."
}

impl AssetManifest {
    /// The text form.
    pub fn render(&self) -> String {
        let mut out = String::from(HEADER);
        out.push('\n');
        let mut current: Option<&str> = None;
        for f in &self.files {
            if current != Some(f.resource.as_str()) {
                out.push_str("resource ");
                out.push_str(&f.resource);
                out.push('\n');
                current = Some(&f.resource);
            }
            out.push_str(&format!("{} {} {} {}\n", f.kind.word(), f.size, hex(&f.digest), f.path));
        }
        out
    }

    /// The manifest's version: SHA-256 of its text.
    pub fn id(&self) -> Digest {
        digest(self.render().as_bytes())
    }

    /// Sum of all file sizes (a blob used twice counts once).
    pub fn unique_bytes(&self) -> u64 {
        let mut seen = BTreeSet::new();
        self.files.iter().filter(|f| seen.insert(f.digest)).map(|f| f.size).sum()
    }

    /// Every distinct blob, in first-use order.
    pub fn blobs(&self) -> Vec<(Digest, u64)> {
        let mut seen = BTreeSet::new();
        self.files.iter().filter(|f| seen.insert(f.digest)).map(|f| (f.digest, f.size)).collect()
    }

    /// Reads and checks a manifest against `limits`: paths must stay inside their resource, refused file
    /// types are refused, and no file, count or total may pass the limits.
    pub fn parse(bytes: &[u8], limits: &Limits) -> Result<Self, ManifestError> {
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge(bytes.len() as u64));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| ManifestError::NotText)?;
        let mut lines = text.split('\n').enumerate();
        match lines.next() {
            Some((_, l)) if l.trim_end_matches('\r') == HEADER => {}
            _ => return Err(ManifestError::BadHeader),
        }
        let mut files = Vec::new();
        let mut resource: Option<String> = None;
        let mut seen_res = BTreeSet::new();
        let mut seen_path = BTreeSet::new();
        let mut total = 0u64;
        for (i, line) in lines {
            let n = i + 1;
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            let bad = |why: &str| ManifestError::Line(n, why.to_string());
            let (word, rest) = line.split_once(' ').ok_or_else(|| bad("expected `resource`, `file` or `stream` and more"))?;
            match word {
                "resource" => {
                    if !valid_name(rest) {
                        return Err(bad("bad resource name"));
                    }
                    if !seen_res.insert(rest.to_string()) {
                        return Err(bad("resource listed twice"));
                    }
                    resource = Some(rest.to_string());
                }
                "file" | "stream" => {
                    let res = resource.clone().ok_or_else(|| bad("a file before any `resource` line"))?;
                    let mut parts = rest.splitn(3, ' ');
                    let size: u64 = parts.next().and_then(|s| s.parse().ok()).ok_or_else(|| bad("bad size"))?;
                    let digest = parts.next().and_then(from_hex).ok_or_else(|| bad("bad SHA-256"))?;
                    let raw = parts.next().ok_or_else(|| bad("missing path"))?;
                    let path = sixm_resources::files::clean_path(raw).map_err(|e| bad(&e.to_string()))?;
                    if path != raw {
                        return Err(bad("the path must be `/`-separated"));
                    }
                    if refused_type(&path) {
                        return Err(bad(&format!("{path}: programs and code are never delivered")));
                    }
                    let kind = if word == "file" { AssetKind::File } else { AssetKind::Stream };
                    if kind == AssetKind::Stream && !path.starts_with("stream/") {
                        return Err(bad("streamed files must be under stream/"));
                    }
                    if !seen_path.insert((res.clone(), path.to_ascii_lowercase())) {
                        return Err(bad("file listed twice"));
                    }
                    if size > limits.max_file {
                        return Err(ManifestError::FileTooLarge(format!("{res}/{path}"), size));
                    }
                    total = total.saturating_add(size);
                    if total > limits.max_total {
                        return Err(ManifestError::TotalTooLarge(total));
                    }
                    files.push(AssetFile { resource: res, kind, path, size, digest });
                    if files.len() > limits.max_files {
                        return Err(ManifestError::TooManyFiles(files.len()));
                    }
                }
                _ => return Err(bad("expected `resource`, `file` or `stream`")),
            }
        }
        Ok(Self { files })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> AssetManifest {
        let f = |res: &str, kind, path: &str, data: &[u8]| AssetFile {
            resource: res.into(),
            kind,
            path: path.into(),
            size: data.len() as u64,
            digest: digest(data),
        };
        AssetManifest {
            files: vec![
                f("race", AssetKind::File, "html/index.html", b"<p>hi</p>"),
                f("race", AssetKind::Stream, "stream/my car.bin", b"car"),
                f("hud", AssetKind::File, "data/a.json", b"{}"),
            ],
        }
    }

    #[test]
    fn round_trips() {
        let m = sample();
        let text = m.render();
        assert!(text.starts_with("sixm-assets 1\nresource race\nfile 9 "));
        assert_eq!(AssetManifest::parse(text.as_bytes(), &Limits::default()).unwrap(), m);
        assert_eq!(m.id(), digest(text.as_bytes()));
        assert_eq!(m.unique_bytes(), 9 + 3 + 2);
    }

    #[test]
    fn refuses_escapes_code_and_oversize() {
        let d = hex(&digest(b"x"));
        let bad = |body: &str| AssetManifest::parse(format!("{HEADER}\n{body}").as_bytes(), &Limits::default());
        for body in [
            format!("resource a\nfile 1 {d} ../x"),
            format!("resource a\nfile 1 {d} /etc/passwd"),
            format!("resource a\nfile 1 {d} C:/x"),
            format!("resource a\nfile 1 {d} a\\b"),
            format!("resource a\nfile 1 {d} mods/evil.dll"),
            format!("resource a\nstream 1 {d} html/x.bin"),
            format!("resource a\nfile 1 {d} a\nfile 1 {d} A"),
            format!("file 1 {d} a"),
            format!("resource ../a\nfile 1 {d} a"),
            "resource a\nresource a".to_string(),
            format!("resource a\nfile x {d} a"),
            format!("resource a\nfile 1 abc a"),
            "resource a\nrun calc".to_string(),
        ] {
            assert!(matches!(bad(&body), Err(ManifestError::Line(..))), "{body}");
        }
        let small = Limits { max_file: 10, max_total: 15, max_files: 2 };
        let p = |body: &str| AssetManifest::parse(format!("{HEADER}\nresource a\n{body}").as_bytes(), &small);
        assert!(matches!(p(&format!("file 11 {d} a")), Err(ManifestError::FileTooLarge(..))));
        assert!(matches!(p(&format!("file 10 {d} a\nfile 10 {d} b")), Err(ManifestError::TotalTooLarge(20))));
        assert!(matches!(p(&format!("file 1 {d} a\nfile 1 {d} b\nfile 1 {d} c")), Err(ManifestError::TooManyFiles(3))));
        assert_eq!(AssetManifest::parse(b"sixm-assets 2\n", &Limits::default()), Err(ManifestError::BadHeader));
        assert_eq!(AssetManifest::parse(&[0xff, 0xfe], &Limits::default()), Err(ManifestError::NotText));
        assert!(matches!(
            AssetManifest::parse(&vec![b'a'; MAX_MANIFEST_BYTES as usize + 1], &Limits::default()),
            Err(ManifestError::TooLarge(_))
        ));
    }
}
