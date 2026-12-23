//! Where a request from a resource's page goes: one of its own files, one of its own callbacks, refused, or
//! out to the network as any browser request would.
//!
//! The router runs on the browser's thread for every request a page makes (so files never wait for the game
//! thread) and decides only from a [`Snapshot`] the game thread publishes. The page that made a request is
//! known from the browser view it came from, never from the URL, so a page can't pose as another resource:
//!
//! | URL | from resource `R`'s page |
//! |---|---|
//! | `https://sixm-nui-R/path` (or `https://cfx-nui-R/path`, for pages written for FiveM) | `R`'s delivered file, `GET`/`HEAD` |
//! | `https://R/name` (one label, no port) | `R`'s callback `name` (`POST`, also `GET`; `OPTIONS` preflight answered) |
//! | the same for another resource `S` | refused, 403: pages are kept apart |
//! | any other one-label host | 404 (never sent to the network) |
//! | anything else | not ours: the browser fetches it as usual |

use std::collections::BTreeMap;
use std::path::PathBuf;

use sixm_assets::{ActiveSet, AssetKind, PageSource, UiIndex};

/// The host prefix of a resource's own files.
pub const FILE_HOST_PREFIX: &str = "sixm-nui-";
/// Accepted too, so pages written for FiveM's file URLs load unchanged.
pub const COMPAT_HOST_PREFIX: &str = "cfx-nui-";
/// Longest callback name.
pub const MAX_CALLBACK_NAME: usize = 128;
/// Largest callback request body.
pub const MAX_CALLBACK_BODY: usize = 1024 * 1024;

/// What the router knows: each resource's delivered files and pages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Resource -> path -> file on disk.
    pub files: BTreeMap<String, BTreeMap<String, PathBuf>>,
    pub ui: UiIndex,
}

impl Snapshot {
    /// From an activated asset set (its `file`s only; streamed game assets are never served to pages).
    pub fn from_set(set: &ActiveSet, ui: UiIndex) -> Self {
        let mut files: BTreeMap<String, BTreeMap<String, PathBuf>> = BTreeMap::new();
        for r in set.resources() {
            let mut on_disk = set.files_of(&r);
            let mine = set.manifest.files.iter().filter(|f| f.kind == AssetKind::File && f.resource == r);
            let kept: BTreeMap<String, PathBuf> = mine.filter_map(|f| on_disk.remove(&f.path).map(|p| (f.path.clone(), p))).collect();
            if !kept.is_empty() {
                files.insert(r, kept);
            }
        }
        Self { files, ui }
    }

    /// The file behind `path` in `resource`. An exact match first, then one that differs only in case
    /// (resource files come from Windows and Linux folders alike).
    pub fn file(&self, resource: &str, path: &str) -> Option<&PathBuf> {
        let files = self.files.get(resource)?;
        files.get(path).or_else(|| files.iter().find(|(p, _)| p.eq_ignore_ascii_case(path)).map(|(_, f)| f))
    }

    /// Where `resource`'s page (or loading screen) opens, if it has one that can open.
    pub fn page_url(&self, resource: &str, loadscreen: bool) -> Option<String> {
        let e = self.ui.entries.iter().find(|e| e.resource == resource && e.loadscreen == loadscreen)?;
        match &e.source {
            PageSource::File(p) => {
                self.file(resource, p)?;
                Some(format!("{}{}", origin(resource)?, encode_path(p)))
            }
            PageSource::Url(u) => Some(u.clone()),
        }
    }
}

/// A resource name that can be a URL host: ASCII letters, digits, `-` and `_`, not starting or ending with
/// `-`. Pages of other resources can't open (logged), as their callbacks couldn't be reached either.
pub fn host_safe(resource: &str) -> bool {
    !resource.is_empty()
        && resource.len() <= 63 - FILE_HOST_PREFIX.len()
        && resource.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !resource.starts_with('-')
        && !resource.ends_with('-')
}

/// `https://sixm-nui-<resource>/`: the origin a resource's page runs in.
pub fn origin(resource: &str) -> Option<String> {
    host_safe(resource).then(|| format!("https://{FILE_HOST_PREFIX}{}/", resource.to_ascii_lowercase()))
}

pub(crate) fn encode_path(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/!$&'()+,;=@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn decode_path(p: &str) -> Option<String> {
    let b = p.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A request as the browser saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub url: String,
}

/// What to do with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// Not ours: let the browser fetch it.
    Pass,
    /// Answer with this file of the page's own resource.
    File { path: PathBuf, mime: &'static str, head: bool },
    /// Answer a CORS preflight for a callback.
    Preflight,
    /// Hand to the resource's scripts as callback `name`.
    Callback { name: String },
    /// Answer with this status and a short reason.
    Refuse { status: u16, why: String },
}

/// Splits `http(s)://host[:port]/path?query#frag` into (https, host, port given, path without query).
pub(crate) fn split_url(url: &str) -> Option<(bool, String, bool, String)> {
    let (https, rest) = if url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) {
        (true, &url[8..])
    } else if url.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://")) {
        (false, &url[7..])
    } else {
        return None;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    // Userinfo is dropped, as browsers send it as a header rather than part of the host.
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    // An IPv6 address has colons of its own, inside brackets.
    let split = if authority.starts_with('[') { authority.find("]:").map(|i| i + 1) } else { authority.rfind(':') };
    let (host, port) = split.map_or((authority, false), |i| (&authority[..i], true));
    let tail = &rest[end..];
    let path = tail.split(['?', '#']).next().unwrap_or("");
    Some((https, host.to_ascii_lowercase(), port, path.to_string()))
}

/// This computer: pages never reach it (the local dashboard and other local services live there).
pub(crate) fn loopback(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        // Unreadable ones are refused too: no page needs them.
        return v6.parse::<std::net::Ipv6Addr>().map_or(true, |ip| {
            ip.is_loopback() || ip.is_unspecified() || ip.to_ipv4().is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
        });
    }
    host == "localhost" || host.ends_with(".localhost") || host.starts_with("127.") || host == "0.0.0.0"
}

/// Routes a request made by `view_resource`'s page.
pub fn route(snap: &Snapshot, view_resource: &str, req: &Request) -> Route {
    let Some((https, host, port, path)) = split_url(&req.url) else { return Route::Pass };
    if loopback(&host) {
        return Route::Refuse { status: 403, why: "pages may not reach this computer's own services".into() };
    }
    let own = view_resource.to_ascii_lowercase();
    let method = req.method.to_ascii_uppercase();
    let ours = host.strip_prefix(FILE_HOST_PREFIX).or_else(|| host.strip_prefix(COMPAT_HOST_PREFIX)).filter(|t| !t.contains('.'));
    if let Some(target) = ours {
        if !https {
            return Route::Refuse { status: 404, why: "resource files are served over https:// only".into() };
        }
        if port {
            return Route::Refuse { status: 404, why: "resource file URLs have no port".into() };
        }
        if target != own {
            return Route::Refuse { status: 403, why: format!("{view_resource}'s page may not read the files of resource {target}") };
        }
        if method != "GET" && method != "HEAD" {
            return Route::Refuse { status: 405, why: "resource files are read-only".into() };
        }
        let Some(raw) = decode_path(path.trim_start_matches('/')) else {
            return Route::Refuse { status: 400, why: "bad path".into() };
        };
        let Ok(clean) = sixm_resources::files::clean_path(&raw) else {
            return Route::Refuse { status: 404, why: format!("{raw}: not a resource path") };
        };
        return match snap.file(view_resource, &clean) {
            Some(p) => Route::File { path: p.clone(), mime: mime(&clean), head: method == "HEAD" },
            None => Route::Refuse { status: 404, why: format!("{clean} is not one of {view_resource}'s delivered files") },
        };
    }
    if host.contains('.') || host.is_empty() || host.starts_with('[') {
        return Route::Pass;
    }
    // One label: a resource's callbacks, never the network.
    if !https || port {
        return Route::Refuse { status: 404, why: format!("callbacks are https://{own}/<name>") };
    }
    if host != own {
        return Route::Refuse { status: 403, why: format!("{view_resource}'s page may not call the callbacks of {host}") };
    }
    if method == "OPTIONS" {
        return Route::Preflight;
    }
    if method != "POST" && method != "GET" {
        return Route::Refuse { status: 405, why: "callbacks take POST".into() };
    }
    let name = decode_path(path.trim_start_matches('/')).unwrap_or_default();
    if name.is_empty() || name.len() > MAX_CALLBACK_NAME || name.chars().any(|c| c.is_control()) {
        return Route::Refuse { status: 404, why: "bad callback name".into() };
    }
    Route::Callback { name }
}

/// The content type for a file, by its extension.
pub fn mime(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sixm_assets::UiEntry;

    fn snap() -> Snapshot {
        let mut s = Snapshot::default();
        s.files.entry("hud".into()).or_default().insert("html/index.html".into(), "/c/1".into());
        s.files.entry("hud".into()).or_default().insert("html/my img.png".into(), "/c/2".into());
        s.files.entry("bank".into()).or_default().insert("ui.html".into(), "/c/3".into());
        s.ui.entries.push(UiEntry { resource: "hud".into(), source: PageSource::File("html/index.html".into()), loadscreen: false, manual_shutdown: false });
        s
    }

    fn r(method: &str, url: &str) -> Request {
        Request { method: method.into(), url: url.into() }
    }

    #[test]
    fn own_files_and_compat_host() {
        let s = snap();
        assert_eq!(s.page_url("hud", false).as_deref(), Some("https://sixm-nui-hud/html/index.html"));
        assert!(matches!(route(&s, "hud", &r("GET", "https://sixm-nui-hud/html/index.html?v=2")), Route::File { mime: "text/html; charset=utf-8", head: false, .. }));
        assert!(matches!(route(&s, "hud", &r("GET", "https://cfx-nui-hud/html/my%20img.png")), Route::File { mime: "image/png", .. }));
        assert!(matches!(route(&s, "hud", &r("GET", "https://SIXM-NUI-HUD/HTML/index.html")), Route::File { .. }));
        assert!(matches!(route(&s, "hud", &r("GET", "https://sixm-nui-hud/html/../secret")), Route::Refuse { status: 404, .. }));
        assert!(matches!(route(&s, "hud", &r("GET", "https://sixm-nui-hud/html/%2e%2e/x")), Route::Refuse { status: 404, .. }));
        assert!(matches!(route(&s, "hud", &r("POST", "https://sixm-nui-hud/html/index.html")), Route::Refuse { status: 405, .. }));
        assert!(matches!(route(&s, "hud", &r("GET", "https://sixm-nui-hud:444/html/index.html")), Route::Refuse { status: 404, .. }));
    }

    #[test]
    fn resources_are_kept_apart() {
        let s = snap();
        assert!(matches!(route(&s, "hud", &r("GET", "https://sixm-nui-bank/ui.html")), Route::Refuse { status: 403, .. }));
        assert!(matches!(route(&s, "hud", &r("POST", "https://bank/withdraw")), Route::Refuse { status: 403, .. }));
        assert!(matches!(route(&s, "bank", &r("POST", "https://hud/close")), Route::Refuse { status: 403, .. }));
    }

    #[test]
    fn callbacks_and_passing() {
        let s = snap();
        assert_eq!(route(&s, "hud", &r("POST", "https://hud/close")), Route::Callback { name: "close".into() });
        assert_eq!(route(&s, "hud", &r("POST", "https://HUD/set%20volume?x")), Route::Callback { name: "set volume".into() });
        assert_eq!(route(&s, "hud", &r("OPTIONS", "https://hud/close")), Route::Preflight);
        assert!(matches!(route(&s, "hud", &r("PUT", "https://hud/close")), Route::Refuse { status: 405, .. }));
        assert!(matches!(route(&s, "hud", &r("POST", "https://hud/")), Route::Refuse { status: 404, .. }));
        assert_eq!(route(&s, "hud", &r("GET", "https://fonts.example.com/a.css")), Route::Pass);
        assert!(matches!(route(&s, "hud", &r("GET", "http://hud/close")), Route::Refuse { status: 404, .. }));
        assert!(matches!(route(&s, "hud", &r("GET", "http://router/admin")), Route::Refuse { status: 404, .. }));
        for local in ["http://localhost:30120/x", "https://127.0.0.1/", "http://[::1]:80/", "http://app.localhost/", "http://localhost.:30120/", "http://127.0.0.1./", "http://[::1]/", "http://[::ffff:127.0.0.1]/", "http://[::]/x"] {
            assert!(matches!(route(&s, "hud", &r("GET", local)), Route::Refuse { status: 403, .. }), "{local}");
        }
        assert_eq!(route(&s, "hud", &r("GET", "https://[2606:4700::1111]:443/x")), Route::Pass);
        assert_eq!(route(&s, "hud", &r("GET", "https://user@hud/x")), Route::Callback { name: "x".into() });
        assert!(matches!(route(&s, "hud", &r("GET", "https://x@bank/y")), Route::Refuse { status: 403, .. }));
        assert_eq!(route(&s, "hud", &r("GET", "data:text/plain,hi")), Route::Pass);
    }

    #[test]
    fn hosts_and_pages() {
        assert!(host_safe("my_hud-2"));
        assert!(!host_safe("my hud") && !host_safe("[x]") && !host_safe("-a") && !host_safe("é"));
        let mut s = snap();
        s.ui.entries.push(UiEntry { resource: "bank".into(), source: PageSource::File("missing.html".into()), loadscreen: false, manual_shutdown: false });
        assert_eq!(s.page_url("bank", false), None, "a page whose file wasn't delivered can't open");
        assert_eq!(s.page_url("hud", true), None);
    }
}
