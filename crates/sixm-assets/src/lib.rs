//! SixM v0.4: delivering resources' files and streamed assets to players.
//!
//! FiveM sends a resource's `files` and everything in its `stream/` folder to players over HTTP
//! beside the game port, before they run the resource's client scripts. SixM does the same, with no
//! change to the game protocol (client scripts themselves still travel over the game connection,
//! protocol 6):
//!
//! - [`build`] (server) lists the files of the running resources in an [`AssetManifest`] that pins
//!   each file's size and SHA-256. Files leaving their resource folder, over the size limits, or of a
//!   refused type (programs and code, see `docs/sixm/assets-policy.md`) are left out and reported.
//! - [`serve`] (server) answers `GET /sixm/assets/v1/manifest` and `GET /sixm/assets/v1/blob/<sha256>`
//!   over TCP on the game's port number, with byte ranges for resuming, a cap on connections overall and
//!   per address, optional pacing, and short timeouts. Only blobs of the current manifest are served.
//! - [`Cache`] (client) fetches the manifest, downloads what it lacks with resume, checks every size and
//!   digest, and only then activates the new set atomically. The set before it is kept for
//!   [`Cache::rollback`], and least-recently-used blobs that no kept set needs are evicted to stay under
//!   the cache's size limit.
//!
//! Written from FiveM's public documentation of resource manifests and streaming only.

pub mod addons; // SixM v0.5: add-on vehicles, maps and clothing
pub mod build;
pub mod cache;
pub mod http;
pub mod manifest;
pub mod mirrors; // SixM: download mirrors
pub mod pages; // SixM: /info.json, /players.json and /dynamic.json
pub mod proxies; // SixM: callers behind a reverse proxy
pub mod serve;
pub mod ui; // SixM v0.5: ui_page and loadscreen index for the browser UI
pub mod upload; // SixM v0.6: players' screenshots and crash reports for one-time tickets
pub mod url; // SixM: other addresses files are at

pub use build::{build, DigestMemo, Problem, Published};
pub use cache::{ActiveSet, Cache, EvictReport, Fetch, HttpFetch, Progress, SyncError, SyncOptions, SyncReport};
pub use manifest::{AssetFile, AssetKind, AssetManifest, ManifestError};
pub use mirrors::Mirrors;
pub use proxies::IpRanges;
pub use serve::{serve, Access, AssetServer, ServeConfig, ServeStats};
pub use ui::{PageSource, UiEntry, UiIndex};
pub use upload::{post, Received, Ticket, Uploads, UPLOAD_PREFIX};
pub use url::Url;

/// A SHA-256 digest.
pub type Digest = [u8; 32];

/// SHA-256 of `data`.
pub fn digest(data: &[u8]) -> Digest {
    use sha2::{Digest as _, Sha256};
    Sha256::digest(data).into()
}

/// SHA-256 of a file, read in pieces.
pub fn digest_file(path: &std::path::Path) -> std::io::Result<(Digest, u64)> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf)?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    Ok((h.finalize().into(), n))
}

/// Lowercase hex of a digest.
pub fn hex(d: &Digest) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// A digest from 64 hex digits.
pub fn from_hex(s: &str) -> Option<Digest> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut d = [0u8; 32];
    for (i, out) in d.iter_mut().enumerate() {
        *out = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(d)
}

/// SixM v0.5: a server's public key and its signature of a manifest.
pub type Signed = ([u8; 32], [u8; 64]);
/// SixM v0.5: signs (the client's nonce, the manifest's SHA-256) with the server's key.
pub type Signer = Box<dyn Fn(&[u8; 32], &Digest) -> Signed + Send + Sync>;

pub use revived_proto::fingerprint;

/// Size limits, the same on both sides (the client refuses a manifest past them too).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Largest single file.
    pub max_file: u64,
    /// Largest sum of all files of all resources.
    pub max_total: u64,
    /// Most files in a manifest.
    pub max_files: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_file: 256 * 1024 * 1024, max_total: 4 * 1024 * 1024 * 1024, max_files: 16_384 }
    }
}

/// Largest manifest accepted, in bytes.
pub const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;

/// Deepest folder under `stream/` that is listed.
pub const MAX_STREAM_DEPTH: usize = 16;

/// The URL path of the manifest.
pub const MANIFEST_PATH: &str = "/sixm/assets/v1/manifest";
/// The URL path prefix of blobs; the SHA-256 in hex follows.
pub const BLOB_PREFIX: &str = "/sixm/assets/v1/blob/";

/// File types never delivered: programs, libraries, scripts the operating system runs, and shortcuts.
/// SixM never sends code that runs outside its script sandbox (see `docs/sixm/assets-policy.md`).
pub const REFUSED_EXTENSIONS: &[&str] = &[
    "exe", "dll", "asi", "sys", "drv", "ocx", "cpl", "scr", "com", "msi", "msp", "bat", "cmd", "ps1", "psm1", "vbs", "vbe",
    "wsf", "wsh", "hta", "lnk", "url", "reg", "jar", "so", "dylib", "sh", "appx", "msix",
    // Compiled game scripts run inside the game, outside SixM's sandbox.
    "zscript", "zsc", "ysc",
];

/// Whether a path's extension is refused ([`REFUSED_EXTENSIONS`], ignoring case).
pub fn refused_type(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((_, ext)) => REFUSED_EXTENSIONS.iter().any(|r| r.eq_ignore_ascii_case(ext)),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_refuses_junk() {
        let d = digest(b"abc");
        assert_eq!(hex(&d), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(from_hex(&hex(&d)), Some(d));
        assert_eq!(from_hex("zz"), None);
        assert_eq!(from_hex(&"g".repeat(64)), None);
    }

    #[test]
    fn code_types_are_refused() {
        assert!(refused_type("stream/x.DLL"));
        assert!(refused_type("a/b/run.asi"));
        assert!(!refused_type("html/index.html"));
        assert!(!refused_type("stream/car.bin"));
        assert!(!refused_type("README"));
    }
}
