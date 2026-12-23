//! SixM v0.5: in-world pages, the way FiveM's DUI works (from its public native reference only).
//!
//! A script opens a page of a given size (`CreateDui`), makes a runtime texture of it
//! (`CreateRuntimeTextureFromDuiHandle`) and draws the texture on triangles in the world or on the screen.
//! The page is an ordinary view of its resource: same files, callbacks and isolation as its `ui_page`, but no
//! window, no keyboard and no focus. Everything a resource opened closes when it stops.

use std::collections::{BTreeMap, BTreeSet};

use crate::route::{self, Snapshot, COMPAT_HOST_PREFIX, FILE_HOST_PREFIX};
use crate::{Command, Nui, ViewId, ViewState};

/// In-world pages one resource may have open.
pub const MAX_PER_RESOURCE: usize = 8;
/// In-world pages open at once, over all resources.
pub const MAX_OPEN: usize = 16;
/// Longest side of a page, pixels.
pub const MAX_SIDE: u32 = 2048;
/// Pixels of all open pages together (eight at 1920x1080).
pub const MAX_PIXELS: u64 = 8 * 1920 * 1080;
/// Pages a resource may open at once, and one more each [`OPEN_EVERY_MS`]: each opens a browser view, which
/// takes the browser some work. Past that they wait, and only the newest address of each counts.
pub const OPEN_BURST: u32 = MAX_PER_RESOURCE as u32 * 2;
pub const OPEN_EVERY_MS: u64 = 500;
/// Longest page address.
pub const MAX_URL: usize = 8 * 1024;
/// Runtime texture dictionaries, and textures, over all resources.
pub const MAX_TEXTURES: usize = 256;
/// Runtime texture dictionaries, and textures, one resource may have.
pub const MAX_TEXTURES_PER_RESOURCE: usize = 64;
/// Longest texture or dictionary name.
pub const MAX_NAME: usize = 128;

const HANDLE_PREFIX: &str = "sixm-dui-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// Mouse input for an in-world page, in its own pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouse {
    Move { x: i32, y: i32 },
    Down(Button),
    Up(Button),
    Wheel { dx: i32, dy: i32 },
}

#[derive(Debug)]
struct Dui {
    url: String,
    size: (u32, u32),
    view: ViewId,
    /// The browser was told to open it.
    started: bool,
}

/// Open in-world pages by the number scripts hold, and runtime textures by (dictionary, name), lowercase.
#[derive(Debug, Default)]
pub(crate) struct Duis {
    open: BTreeMap<u32, Dui>,
    /// Runtime texture dictionaries: name -> (the resources that made it, its number).
    dicts: BTreeMap<String, (BTreeSet<String>, u32)>,
    /// Opens each resource still has, and since when.
    opens: BTreeMap<String, (u32, u64)>,
    textures: BTreeMap<(String, String), (String, u32)>,
    /// The last number given to a page or a surface.
    last: u32,
}

impl Duis {
    pub(crate) fn resource_stopped(&mut self, resource: &str) {
        self.open.retain(|_, d| d.view.resource != resource);
        self.textures.retain(|_, (r, _)| r != resource);
        self.dicts.retain(|_, (users, _)| {
            users.remove(resource);
            !users.is_empty()
        });
    }

    /// The browser lost the page's picture, not the page's fault: it opens again as a new page, when the
    /// resource may open one. False if `view` isn't an open in-world page.
    pub(crate) fn reopen(&mut self, view: &ViewId) -> bool {
        let Some(n) = self.open.iter().find(|(_, d)| d.view == *view).map(|(n, _)| *n) else { return false };
        let fresh = ViewId::surface(&view.resource, self.next());
        self.open.entry(n).and_modify(|d| {
            d.view = fresh;
            d.started = false;
        });
        true
    }

    /// Takes one of `resource`'s opens, if it has any left.
    fn may_open(&mut self, resource: &str, now: u64) -> bool {
        let (left, since) = self.opens.entry(resource.to_string()).or_insert((OPEN_BURST, now));
        let more = now.saturating_sub(*since) / OPEN_EVERY_MS;
        *since += more * OPEN_EVERY_MS;
        *left = (*left + more.min(u64::from(OPEN_BURST)) as u32).min(OPEN_BURST);
        let may = *left > 0;
        *left -= u32::from(may);
        may
    }

    /// Numbers go on counting: a surface number is never used again, also by the next session.
    pub(crate) fn clear(&mut self) {
        *self = Self { last: self.last, ..Self::default() };
    }

    /// Views to have open now: a page from a resource's own file waits until that file was delivered.
    pub(crate) fn wanted(&mut self, snap: &Snapshot, now: u64) -> Vec<(ViewId, String)> {
        let ready: Vec<u32> = self.open.iter().filter(|(_, d)| !d.started && missing(snap, d).is_none()).map(|(n, _)| *n).collect();
        for n in ready {
            let resource = self.open[&n].view.resource.clone();
            if self.may_open(&resource, now) {
                self.open.entry(n).and_modify(|d| d.started = true);
            }
        }
        self.open.values().filter(|d| d.started && missing(snap, d).is_none()).map(|d| (d.view.clone(), d.url.clone())).collect()
    }

    /// Whether some page waits for its turn (or its file).
    pub(crate) fn any_waiting(&self) -> bool {
        self.open.values().any(|d| !d.started)
    }

    pub(crate) fn waiting(&self, snap: &Snapshot) -> Vec<(String, String)> {
        let text = |p| format!("CreateDui: {p} isn't one of the resource's delivered files (`files` in its manifest) yet; the page waits for it");
        self.open.values().filter_map(|d| Some((d.view.resource.clone(), text(missing(snap, d)?)))).collect()
    }

    pub(crate) fn size(&self, view: &ViewId) -> Option<(u32, u32)> {
        view.surface?;
        self.open.values().find(|d| d.view == *view).map(|d| d.size)
    }

    fn next(&mut self) -> u32 {
        self.last += 1;
        self.last
    }

    fn of(&self, resource: &str, dui: u32) -> Option<&Dui> {
        self.open.get(&dui).filter(|d| d.view.resource == resource)
    }
}

/// The own file a page needs and doesn't have.
fn missing(snap: &Snapshot, d: &Dui) -> Option<String> {
    let path = d.url.strip_prefix(&route::origin(&d.view.resource)?)?;
    let path = route::decode_path(path.split(['?', '#']).next().unwrap_or(""))?;
    snap.file(&d.view.resource, &path).is_none().then_some(path)
}

/// The address a page opens at: `nui://<own resource>/file` and `https://cfx-nui-<own resource>/file` become
/// SixM's own form; web addresses stay as they are.
fn page_url(resource: &str, url: &str) -> Result<String, String> {
    if url.len() > MAX_URL || url.chars().any(char::is_control) {
        return Err(format!("the address must be one line of at most {MAX_URL} bytes"));
    }
    if url == "about:blank" {
        return Ok(url.into());
    }
    let own = |rest: &str| {
        let origin = route::origin(resource).ok_or("the resource's name can't be a web address (use letters, digits, - and _)")?;
        let (path, tail) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
        let clean = route::decode_path(path.trim_start_matches('/')).and_then(|p| sixm_resources::files::clean_path(&p).ok());
        let clean = clean.ok_or_else(|| format!("{path}: not a resource path"))?;
        Ok(format!("{origin}{}{tail}", route::encode_path(&clean)))
    };
    let other = |r: &str| Err(format!("a page can't open files of another resource ({r}); ship them in the resource that uses them"));
    if url.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("nui://")) {
        let (host, path) = url[6..].split_once('/').unwrap_or((&url[6..], ""));
        return if host.eq_ignore_ascii_case(resource) { own(path) } else { other(host) };
    }
    let Some((https, host, port, _)) = route::split_url(url) else {
        return Err("expected an http://, https:// or nui:// address".into());
    };
    if route::private_host(&host) {
        return Err(route::PRIVATE.into());
    }
    if let Some(r) = host.strip_prefix(FILE_HOST_PREFIX).or_else(|| host.strip_prefix(COMPAT_HOST_PREFIX)).filter(|r| !r.contains('.')) {
        if !https || port {
            return Err("resource files are served at https://cfx-nui-<resource>/ only".into());
        }
        let after = &url["https://".len()..];
        return if r.eq_ignore_ascii_case(resource) { own(&after[after.find(['/', '?', '#']).unwrap_or(after.len())..]) } else { other(r) };
    }
    Ok(url.into())
}

fn name(what: &str, s: &str) -> Result<String, String> {
    if s.is_empty() || s.len() > MAX_NAME {
        return Err(format!("a {what} name takes 1 to {MAX_NAME} bytes"));
    }
    Ok(s.to_ascii_lowercase())
}

impl Nui {
    /// `CreateDui`: opens a page of `width` x `height` pixels. `Err` says why not.
    pub fn dui_create(&mut self, resource: &str, url: &str, width: u32, height: u32) -> Result<u32, String> {
        if let Some(why) = &self.gone {
            return Err(format!("the browser UI is off ({why})"));
        }
        if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
            return Err(format!("a page is 1 to {MAX_SIDE} pixels wide and high"));
        }
        let url = page_url(resource, url)?;
        if self.duis.open.values().filter(|d| d.view.resource == resource).count() >= MAX_PER_RESOURCE {
            return Err(format!("the resource already has {MAX_PER_RESOURCE} pages open (DestroyDui closes one)"));
        }
        let used: u64 = self.duis.open.values().map(|d| u64::from(d.size.0) * u64::from(d.size.1)).sum();
        if self.duis.open.len() >= MAX_OPEN || used + u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(format!("too many in-world pages are open (at most {MAX_OPEN}, and {} full HD pages' worth of pixels)", MAX_PIXELS / (1920 * 1080)));
        }
        let dui = self.duis.next();
        let view = ViewId::surface(resource, self.duis.next());
        self.duis.open.insert(dui, Dui { url, size: (width, height), view, started: false });
        self.reconcile();
        Ok(dui)
    }

    /// `DestroyDui`. Textures made from it draw nothing from now on.
    pub fn dui_destroy(&mut self, resource: &str, dui: u32) -> bool {
        let Some(d) = self.duis.of(resource, dui) else { return false };
        self.failed.remove(&d.view.clone());
        self.duis.open.remove(&dui);
        self.duis.textures.retain(|_, (_, d)| *d != dui);
        self.reconcile();
        true
    }

    /// `SetDuiUrl`: a fresh page at `url`; its textures show it once it draws.
    pub fn dui_set_url(&mut self, resource: &str, dui: u32, url: &str) -> Result<bool, String> {
        let url = page_url(resource, url)?;
        if self.duis.of(resource, dui).is_none() {
            return Ok(false);
        }
        let view = ViewId::surface(resource, self.duis.next());
        if let Some(d) = self.duis.open.get_mut(&dui) {
            self.failed.remove(&d.view);
            d.url = url;
            d.view = view;
            d.started = false;
        }
        self.reconcile();
        Ok(true)
    }

    /// `IsDuiAvailable`: the page is open and finished loading.
    pub fn dui_available(&self, resource: &str, dui: u32) -> bool {
        self.duis.of(resource, dui).and_then(|d| self.views.get(&d.view)).is_some_and(|v| matches!(v.state, ViewState::Ready))
    }

    /// `GetDuiHandle`: the text `CreateRuntimeTextureFromDuiHandle` takes.
    pub fn dui_handle(&self, resource: &str, dui: u32) -> Option<String> {
        self.duis.of(resource, dui).map(|_| format!("{HANDLE_PREFIX}{dui}"))
    }

    /// `SendDuiMessage`: a JSON message to the page, kept until it loads.
    pub fn dui_post(&mut self, resource: &str, dui: u32, json: String) -> bool {
        let Some(view) = self.duis.of(resource, dui).map(|d| d.view.clone()) else { return false };
        if !self.views.contains_key(&view) {
            self.stats.dropped += 1;
            self.note_once(format!("dui-closed:{view}"), resource, "SendDuiMessage: the page isn't open (it waits for its file, or failed to load); messages are dropped");
            return false;
        }
        self.post_to(view, json)
    }

    /// `SendDuiMouse*`. Dropped until the page has loaded.
    pub fn dui_mouse(&mut self, resource: &str, dui: u32, input: Mouse) -> bool {
        if !self.dui_available(resource, dui) {
            return false;
        }
        let Some(d) = self.duis.of(resource, dui) else { return false };
        let input = match input {
            Mouse::Move { x, y } => Mouse::Move { x: x.clamp(0, d.size.0 as i32 - 1), y: y.clamp(0, d.size.1 as i32 - 1) },
            i => i,
        };
        let view = d.view.clone();
        // Scripts move the mouse every frame: only the last of moves in a row matters.
        if let (Some(Command::Mouse { view: v, input: last @ Mouse::Move { .. } }), Mouse::Move { .. }) = (self.out.last_mut(), input) {
            if *v == view {
                *last = input;
                return true;
            }
        }
        self.out.push(Command::Mouse { view, input });
        true
    }

    /// `CreateRuntimeTxd`: the dictionary's number (the same for the same name). It stays while a
    /// resource that made it runs.
    pub fn create_txd(&mut self, resource: &str, dict: &str) -> Result<u32, String> {
        let dict = name("texture dictionary", dict)?;
        let mine = self.duis.dicts.values().filter(|(users, _)| users.contains(resource)).count();
        let known = self.duis.dicts.get(&dict);
        if mine >= MAX_TEXTURES_PER_RESOURCE && !known.is_some_and(|(users, _)| users.contains(resource)) {
            return Err(format!("the resource already made {MAX_TEXTURES_PER_RESOURCE} texture dictionaries"));
        }
        if let Some((users, n)) = self.duis.dicts.get_mut(&dict) {
            users.insert(resource.to_string());
            return Ok(*n);
        }
        if self.duis.dicts.len() >= MAX_TEXTURES {
            return Err(format!("scripts already made {MAX_TEXTURES} texture dictionaries"));
        }
        let n = self.duis.next();
        self.duis.dicts.insert(dict, (BTreeSet::from([resource.to_string()]), n));
        Ok(n)
    }

    /// Whether `dict` is a runtime texture dictionary.
    pub fn has_txd(&self, dict: &str) -> bool {
        self.duis.dicts.contains_key(&dict.to_ascii_lowercase())
    }

    /// `CreateRuntimeTextureFromDuiHandle`: names a page's picture for draws. `Err` says why not.
    pub fn create_dui_texture(&mut self, resource: &str, txd: u32, texture: &str, handle: &str) -> Result<(), String> {
        let texture = name("texture", texture)?;
        let dict = self.duis.dicts.iter().find(|(_, (_, n))| *n == txd).ok_or("no such texture dictionary (CreateRuntimeTxd makes one)")?.0.clone();
        let dui = handle.strip_prefix(HANDLE_PREFIX).and_then(|n| n.parse::<u32>().ok()).filter(|n| self.duis.of(resource, *n).is_some());
        let dui = dui.ok_or("no such page (GetDuiHandle gives the handle of one this resource opened)")?;
        let key = (dict, texture);
        if self.duis.textures.get(&key).is_some_and(|(r, _)| r != resource) {
            return Err(format!("another resource already has the texture {}/{}", key.0, key.1));
        }
        if !self.duis.textures.contains_key(&key) {
            if self.duis.textures.values().filter(|(r, _)| r == resource).count() >= MAX_TEXTURES_PER_RESOURCE {
                return Err(format!("the resource already made {MAX_TEXTURES_PER_RESOURCE} textures"));
            }
            if self.duis.textures.len() >= MAX_TEXTURES {
                return Err(format!("scripts already made {MAX_TEXTURES} textures"));
            }
        }
        self.duis.textures.insert(key, (resource.to_string(), dui));
        Ok(())
    }

    /// The surface behind a texture name, if it is an open page's. Any resource may draw it, as in FiveM.
    pub fn texture_surface(&self, dict: &str, texture: &str) -> Option<u32> {
        let (_, dui) = self.duis.textures.get(&(dict.to_ascii_lowercase(), texture.to_ascii_lowercase()))?;
        self.duis.open.get(dui)?.view.surface
    }

    /// In-world pages open or waiting for their file.
    pub fn dui_count(&self) -> usize {
        self.duis.open.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Event, Response};

    fn nui() -> Nui {
        let mut n = Nui::new();
        n.set_loading(false);
        let mut s = Snapshot::default();
        s.files.entry("tv".into()).or_default().insert("ui/my tv.html".into(), "/c/1".into());
        n.set_snapshot(s);
        n.resource_started("tv");
        n.resource_started("bank");
        n.take_commands();
        n
    }

    fn opened(c: &[Command]) -> Vec<(ViewId, String, Option<(u32, u32)>)> {
        c.iter().filter_map(|c| if let Command::Open { view, url, size, .. } = c { Some((view.clone(), url.clone(), *size)) } else { None }).collect()
    }

    #[test]
    fn addresses() {
        let own = Ok("https://sixm-nui-tv/ui/my%20tv.html?ch=2#x".to_string());
        for u in ["nui://tv/ui/my tv.html?ch=2#x", "NUI://TV/ui/my%20tv.html?ch=2#x", "https://cfx-nui-tv/ui/my%20tv.html?ch=2#x", "https://SIXM-NUI-TV/ui/my tv.html?ch=2#x"] {
            assert_eq!(page_url("tv", u), own, "{u}");
        }
        assert_eq!(page_url("tv", "https://example.com/a?b").as_deref(), Ok("https://example.com/a?b"));
        assert_eq!(page_url("tv", "about:blank").as_deref(), Ok("about:blank"));
        for bad in [
            "nui://bank/ui.html", "https://cfx-nui-bank/ui.html", "http://cfx-nui-tv/a.html", "https://cfx-nui-tv:1/a.html", "nui://tv/../a", "nui://tv/%2e%2e/a",
            "file:///C:/a", "javascript:alert(1)", "data:text/html,x", "", "http://localhost:30120/", "https://127.0.0.1/", "https://a.b/\n",
            "http://192.168.1.1/", "http://3232235777/", "http://[fd00::1]:80/",
        ] {
            assert!(page_url("tv", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_page_opens_gets_messages_and_mouse_and_closes_with_its_resource() {
        let mut n = nui();
        let d = n.dui_create("tv", "nui://tv/ui/my tv.html", 1280, 720).unwrap();
        let o = opened(&n.take_commands());
        assert_eq!(o.len(), 1);
        let (view, url, size) = o[0].clone();
        assert_eq!((url.as_str(), size), ("https://sixm-nui-tv/ui/my%20tv.html", Some((1280, 720))));
        assert!(!n.dui_available("tv", d) && !n.dui_mouse("tv", d, Mouse::Down(Button::Left)));
        assert!(n.dui_post("tv", d, "1".into()));
        assert!(n.take_commands().is_empty(), "waits for the page");
        n.on_event(Event::Loaded(view.clone()));
        assert_eq!(n.take_commands(), vec![Command::Post { view: view.clone(), json: "1".into() }]);
        assert!(n.dui_available("tv", d) && !n.dui_available("bank", d));
        assert!(!n.dui_post("bank", d, "1".into()) && !n.dui_destroy("bank", d) && n.dui_handle("bank", d).is_none(), "another resource's page");
        for (x, y) in [(1, 1), (5, 6), (-4, 9999)] {
            assert!(n.dui_mouse("tv", d, Mouse::Move { x, y }));
        }
        n.dui_mouse("tv", d, Mouse::Down(Button::Left));
        let m = |input| Command::Mouse { view: view.clone(), input };
        assert_eq!(n.take_commands(), vec![m(Mouse::Move { x: 0, y: 719 }), m(Mouse::Down(Button::Left))], "moves in a row become one");

        // Its fetches reach the resource's callbacks.
        n.register_callback("tv", "hi");
        n.on_event(Event::Callback { request: 1, view: view.clone(), name: "hi".into(), body: vec![] });
        assert_eq!(n.take_calls().len(), 1);
        assert!(n.reply("tv", 1, b"1".to_vec()));
        assert_eq!(n.take_commands(), vec![Command::Respond { request: 1, response: Response::json(b"1".to_vec()) }]);

        let txd = n.create_txd("tv", "Screens").unwrap();
        assert_eq!((txd, n.has_txd("SCREENS")), (n.create_txd("bank", "screens").unwrap(), true));
        let h = n.dui_handle("tv", d).unwrap();
        assert!(n.create_dui_texture("bank", txd, "a", &h).is_err() && n.create_dui_texture("tv", 999, "a", &h).is_err() && n.create_dui_texture("tv", 0, "a", &h).is_err());
        n.create_dui_texture("tv", txd, "Wall", &h).unwrap();
        assert_eq!(n.texture_surface("screens", "wall"), view.surface);
        n.resource_stopped("tv");
        assert_eq!(n.take_commands(), vec![Command::Close { view }]);
        assert_eq!((n.texture_surface("screens", "wall"), n.dui_count()), (None, 0));
        assert!(n.has_txd("screens"), "another resource made it too");
        n.resource_stopped("bank");
        assert!(!n.has_txd("screens"), "dictionaries go with the last resource that made them");
    }

    #[test]
    fn a_resource_cant_take_every_texture_name() {
        let mut n = nui();
        let d = n.dui_create("tv", "about:blank", 64, 64).unwrap();
        let h = n.dui_handle("tv", d).unwrap();
        for i in 0..MAX_TEXTURES_PER_RESOURCE {
            let txd = n.create_txd("tv", &format!("d{i}")).unwrap();
            n.create_dui_texture("tv", txd, "t", &h).unwrap();
        }
        assert!(n.create_txd("tv", "more").is_err());
        let shared = n.create_txd("bank", "more").unwrap();
        assert!(n.create_txd("tv", "more").is_err() && n.create_dui_texture("tv", shared, "t", &h).is_err());
        assert!(n.create_txd("tv", "d0").is_ok(), "one it has already");
    }

    #[test]
    fn a_page_whose_picture_was_lost_opens_again() {
        let mut n = nui();
        n.tick(1_000);
        let d = n.dui_create("tv", "https://example.com/", 100, 100).unwrap();
        let txd = n.create_txd("tv", "s").unwrap();
        n.create_dui_texture("tv", txd, "t", &n.dui_handle("tv", d).unwrap()).unwrap();
        let first = opened(&n.take_commands())[0].0.clone();
        n.on_event(Event::Loaded(first.clone()));
        n.on_event(Event::Lost { view: first.clone(), why: "x".into() });
        let c = n.take_commands();
        assert_eq!(c[0], Command::Close { view: first.clone() });
        let mut now = opened(&c)[0].0.clone();
        assert!(now != first && n.failed.is_empty());
        assert_eq!(n.texture_surface("s", "t"), now.surface);
        // Again and again: as slowly as new addresses.
        let mut opens = 0;
        for t in 0..1_000u64 {
            n.on_event(Event::Lost { view: now.clone(), why: "x".into() });
            n.tick(1_000 + t * 10);
            if let Some(o) = opened(&n.take_commands()).pop() {
                (now, opens) = (o.0, opens + 1);
            }
        }
        assert!((25..=40).contains(&opens), "{opens} in ten seconds");
        n.dui_destroy("tv", d);
        n.take_commands();
        n.on_event(Event::Lost { view: now, why: "x".into() });
        assert!(n.take_commands().is_empty(), "a closed page stays closed");
    }

    #[test]
    fn a_new_address_is_a_new_page_and_destroying_frees_the_texture() {
        let mut n = nui();
        let d = n.dui_create("tv", "https://example.com/1", 100, 100).unwrap();
        let txd = n.create_txd("tv", "s").unwrap();
        n.create_dui_texture("tv", txd, "t", &n.dui_handle("tv", d).unwrap()).unwrap();
        let first = opened(&n.take_commands())[0].0.clone();
        assert_eq!(n.dui_set_url("tv", d, "https://example.com/2"), Ok(true));
        let c = n.take_commands();
        assert_eq!(c[0], Command::Close { view: first.clone() });
        let second = opened(&c)[0].0.clone();
        assert_ne!(first, second);
        n.on_event(Event::Loaded(first));
        assert!(!n.dui_available("tv", d), "news of the old page isn't the new one's");
        assert_eq!(n.texture_surface("s", "t"), second.surface);
        // A failed page stays closed until it gets a new address.
        n.on_event(Event::Failed { view: second, why: "x".into() });
        n.set_snapshot(Snapshot::default());
        assert!(opened(&n.take_commands()).is_empty() && !n.dui_post("tv", d, "1".into()));
        n.dui_set_url("tv", d, "https://example.com/2").unwrap();
        assert_eq!(opened(&n.take_commands()).len(), 1);
        assert!(n.dui_destroy("tv", d) && !n.dui_destroy("tv", d));
        assert_eq!(n.texture_surface("s", "t"), None);
        assert!(n.failed.is_empty());
    }

    #[test]
    fn new_addresses_all_the_time_dont_flood_the_browser() {
        let mut n = nui();
        n.tick(1_000);
        let d = n.dui_create("tv", "https://example.com/", 100, 100).unwrap();
        let mut opens = 0;
        for t in 0..1_000u64 {
            n.dui_set_url("tv", d, &format!("https://example.com/{t}")).unwrap();
            n.tick(1_000 + t * 10);
            opens += opened(&n.take_commands()).len();
        }
        assert!((30..=40).contains(&opens), "{opens} in ten seconds");
        assert!(n.dui_create("bank", "https://example.com/", 100, 100).is_ok());
        assert_eq!(opened(&n.take_commands()).len(), 1, "another resource isn't held up");
        n.tick(12_000);
        let last = opened(&n.take_commands());
        assert_eq!(last.last().map(|o| o.1.as_str()), Some("https://example.com/999"), "the newest address opens in the end");
    }

    #[test]
    fn a_page_waits_for_its_file() {
        let mut n = nui();
        n.dui_create("tv", "nui://tv/late.html", 64, 64).unwrap();
        assert!(opened(&n.take_commands()).is_empty());
        assert!(n.take_log()[0].contains("late.html isn't one of the resource's delivered files"));
        let mut s = Snapshot::default();
        s.files.entry("tv".into()).or_default().insert("late.html".into(), "/c/2".into());
        n.set_snapshot(s);
        assert_eq!(opened(&n.take_commands()).len(), 1);
    }

    #[test]
    fn limits_and_a_missing_browser() {
        let mut n = nui();
        for (w, h) in [(0, 10), (10, 0), (MAX_SIDE + 1, 10)] {
            assert!(n.dui_create("tv", "about:blank", w, h).is_err());
        }
        for _ in 0..MAX_PER_RESOURCE {
            n.dui_create("tv", "about:blank", 64, 64).unwrap();
        }
        assert!(n.dui_create("tv", "about:blank", 64, 64).unwrap_err().contains("already has"));
        for _ in 0..MAX_PER_RESOURCE - 1 {
            n.dui_create("bank", "about:blank", 1920, 1080).unwrap();
        }
        assert!(n.dui_create("bank", "about:blank", 1920, 1080).unwrap_err().contains("too many"));
        n.shutdown();
        assert_eq!(n.dui_count(), 0);
        let before = n.duis.last;
        n.on_event(Event::Gone("no runtime".into()));
        assert!(n.dui_create("tv", "about:blank", 64, 64).unwrap_err().contains("no runtime"));
        assert_eq!(n.duis.last, before);
    }
}
