//! SixM v0.5: the UI index: which resources have a `ui_page` or `loadscreen`, so the game's browser UI
//! (crates/sixm-nui) knows which page to open for each.
//!
//! It is served beside the asset manifest at `GET /sixm/assets/v1/ui` and is plain text:
//!
//! ```text
//! sixm-ui 1
//! ui hud file html/index.html
//! ui shop url https://example.com/shop
//! loadscreen welcome manual file index.html
//! ```
//!
//! A `file` page is always one of its resource's delivered files (the server leaves out a page it doesn't
//! deliver). It is a separate request, not lines in the manifest, so clients from before v0.5 still read the
//! manifest; a server from before v0.5 answers 404 and the client opens no pages.

use crate::manifest::valid_name;

/// The first line.
pub const HEADER: &str = "sixm-ui 1";
/// The request path.
pub const UI_PATH: &str = "/sixm/assets/v1/ui";
/// Largest index read.
pub const MAX_UI_BYTES: usize = 256 * 1024;
/// Longest page path or URL.
pub const MAX_PAGE: usize = 2048;

/// Where a page comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageSource {
    /// A delivered file of the resource, `/`-separated.
    File(String),
    /// An absolute `http://` or `https://` URL.
    Url(String),
}

/// One page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiEntry {
    pub resource: String,
    pub source: PageSource,
    /// A loading screen rather than a `ui_page`.
    pub loadscreen: bool,
    /// Loading screens: wait for `ShutdownLoadingScreenNui`.
    pub manual_shutdown: bool,
}

/// Every page of the running resources, in start order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiIndex {
    pub entries: Vec<UiEntry>,
}

fn url_ok(u: &str) -> bool {
    let l = u.to_ascii_lowercase();
    (l.starts_with("http://") || l.starts_with("https://")) && !u.chars().any(|c| c.is_control() || c.is_whitespace())
}

impl UiIndex {
    /// The text form.
    pub fn render(&self) -> String {
        let mut out = String::from(HEADER);
        out.push('\n');
        for e in &self.entries {
            let (kind, value) = match &e.source {
                PageSource::File(p) => ("file", p.as_str()),
                PageSource::Url(u) => ("url", u.as_str()),
            };
            if e.loadscreen {
                let mode = if e.manual_shutdown { "manual" } else { "auto" };
                out.push_str(&format!("loadscreen {} {mode} {kind} {value}\n", e.resource));
            } else {
                out.push_str(&format!("ui {} {kind} {value}\n", e.resource));
            }
        }
        out
    }

    /// Reads an index. Bad lines are refused as a whole, so a page is never opened from half a line.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_UI_BYTES {
            return Err(format!("the UI index takes {} bytes; at most {MAX_UI_BYTES} are read", bytes.len()));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| "the UI index isn't UTF-8 text".to_string())?;
        let mut lines = text.split('\n').enumerate();
        match lines.next() {
            Some((_, l)) if l.trim_end_matches('\r') == HEADER => {}
            _ => return Err(format!("the UI index doesn't start with `{HEADER}`")),
        }
        let mut entries: Vec<UiEntry> = Vec::new();
        for (i, line) in lines {
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            let bad = |why: &str| format!("UI index line {}: {why}", i + 1);
            let mut parts = line.splitn(2, ' ');
            let word = parts.next().unwrap_or_default();
            let rest = parts.next().ok_or_else(|| bad("too short"))?;
            let (loadscreen, rest) = match word {
                "ui" => (false, rest),
                "loadscreen" => (true, rest),
                _ => return Err(bad("expected `ui` or `loadscreen`")),
            };
            let mut p = rest.splitn(if loadscreen { 4 } else { 3 }, ' ');
            let resource = p.next().filter(|r| valid_name(r)).ok_or_else(|| bad("bad resource name"))?.to_string();
            let manual_shutdown = if loadscreen {
                match p.next() {
                    Some("manual") => true,
                    Some("auto") => false,
                    _ => return Err(bad("expected `manual` or `auto`")),
                }
            } else {
                false
            };
            let kind = p.next().ok_or_else(|| bad("missing `file` or `url`"))?;
            let value = p.next().filter(|v| !v.is_empty() && v.len() <= MAX_PAGE).ok_or_else(|| bad("missing or too long page"))?;
            let source = match kind {
                "file" => {
                    let clean = sixm_resources::files::clean_path(value).map_err(|e| bad(&e.to_string()))?;
                    if clean != value {
                        return Err(bad("the path must be `/`-separated"));
                    }
                    PageSource::File(clean)
                }
                "url" if url_ok(value) => PageSource::Url(value.to_string()),
                "url" => return Err(bad("a page URL must be http:// or https://")),
                _ => return Err(bad("expected `file` or `url`")),
            };
            if entries.iter().any(|e| e.resource == resource && e.loadscreen == loadscreen) {
                return Err(bad("resource listed twice"));
            }
            entries.push(UiEntry { resource, source, loadscreen, manual_shutdown });
        }
        Ok(Self { entries })
    }

    /// The `ui_page` of `resource`.
    pub fn page(&self, resource: &str) -> Option<&UiEntry> {
        self.entries.iter().find(|e| !e.loadscreen && e.resource == resource)
    }

    /// Loading screens, in start order.
    pub fn loadscreens(&self) -> impl Iterator<Item = &UiEntry> {
        self.entries.iter().filter(|e| e.loadscreen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_refusals() {
        let idx = UiIndex {
            entries: vec![
                UiEntry { resource: "hud".into(), source: PageSource::File("html/my page.html".into()), loadscreen: false, manual_shutdown: false },
                UiEntry { resource: "shop".into(), source: PageSource::Url("https://example.com/s?a=1".into()), loadscreen: false, manual_shutdown: false },
                UiEntry { resource: "welcome".into(), source: PageSource::File("index.html".into()), loadscreen: true, manual_shutdown: true },
            ],
        };
        let text = idx.render();
        assert_eq!(UiIndex::parse(text.as_bytes()).unwrap(), idx);
        assert_eq!(idx.page("hud").unwrap().source, PageSource::File("html/my page.html".into()));
        assert!(idx.page("welcome").is_none());
        assert_eq!(idx.loadscreens().count(), 1);
        for bad in [
            "sixm-ui 2\n",
            "sixm-ui 1\nui hud file ../x.html\n",
            "sixm-ui 1\nui hud url javascript:alert(1)\n",
            "sixm-ui 1\nui hud url https://a b\n",
            "sixm-ui 1\nui hud file a.html\nui hud file b.html\n",
            "sixm-ui 1\nloadscreen w later file a.html\n",
            "sixm-ui 1\npage hud file a.html\n",
        ] {
            assert!(UiIndex::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
