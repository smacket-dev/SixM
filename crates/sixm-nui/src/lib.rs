//! SixM v0.5: browser UI for client scripts, the way FiveM's NUI works (written from FiveM's public
//! documentation only):
//!
//! - every resource may have one page (`ui_page` in its manifest), opened when the resource starts on the
//!   player's game and closed when it stops, and one resource may have a loading screen (`loadscreen`);
//! - client scripts send pages JSON messages (`SendNUIMessage`), which arrive as `message` events on `window`;
//! - pages call back with `fetch('https://<resource>/<name>', { method: 'POST', body })`, answered by the
//!   handler a client script registered with `RegisterNUICallback`;
//! - `SetNuiFocus(hasFocus, hasCursor)` gives a page the keyboard and the mouse cursor (`SetNuiFocusKeepInput`
//!   lets the game keep its input too);
//! - each page runs in its own browser view and origin (`https://sixm-nui-<resource>/`), reads only its own
//!   resource's delivered files and calls only its own resource's callbacks (see [`route`]);
//! - scripts may open more pages that show on surfaces in the world instead of over the game (`CreateDui`, see
//!   [`dui`]), drawn from their pictures ([`surface`]) by the overlay ([`raster`]).
//!
//! [`Nui`] is the state the game thread keeps: no I/O and no clock. The game client feeds it the server's
//! pages and files, resource starts and stops, script calls and the browser's [`Event`]s, and carries out the
//! [`Command`]s it returns on a real browser (WebView2 on Windows, `client/src/sixm/nui/`). Focus is given back
//! to the game whenever the page holding it closes, fails to load, crashes or its resource stops, and when the
//! browser itself goes away.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

pub mod card;
pub mod dui;
pub mod raster;
pub mod route;
pub mod shim;
pub mod surface;

pub use dui::{Button, Mouse};
pub use route::{Route, Snapshot};

/// Largest message to a page, as JSON text.
pub const MAX_MESSAGE: usize = 1024 * 1024;
/// Messages kept for a page that hasn't finished loading.
pub const MAX_QUEUED: usize = 256;
/// Bytes of messages kept for a page that hasn't finished loading.
pub const MAX_QUEUED_BYTES: usize = 4 * 1024 * 1024;
/// Callback requests a resource may have unanswered at once.
pub const MAX_PENDING: usize = 64;
/// How long a callback may stay unanswered before the page gets HTTP 504.
pub const CALLBACK_TIMEOUT_MS: u64 = 10_000;
/// The longest a loading screen stays up, even with `loadscreen_manual_shutdown`, so nobody is stuck on it.
pub const LOADSCREEN_CAP_MS: u64 = 5 * 60_000;
/// How long a loading screen waits for the server's handover data after joining. A server from before SixM had it
/// sends none, and its loading screen opens without.
pub const HANDOVER_WAIT_MS: u64 = 1_500;

/// How long nothing loads until the session's loading is over. What starts or restarts later brings no loading screen.
pub const LOADED_AFTER_MS: u64 = 3_000;

/// What the server says about loading screens as a player joins.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Handover {
    /// What scripts gave `deferrals.handover`: `window.nuiHandoverData` without its `serverAddress`.
    pub data: serde_json::Map<String, serde_json::Value>,
    /// Resources with `loadscreen_cursor 'yes'`.
    pub cursor: Vec<String>,
}

/// One browser view: a resource's page, its loading screen or an in-world page.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ViewId {
    pub resource: String,
    pub loadscreen: bool,
    /// An in-world page's surface number ([`surface::Surfaces`]). Never used twice.
    pub surface: Option<u32>,
}

impl ViewId {
    pub fn page(resource: &str) -> Self {
        Self { resource: resource.to_string(), loadscreen: false, surface: None }
    }
    pub fn loadscreen(resource: &str) -> Self {
        Self { resource: resource.to_string(), loadscreen: true, surface: None }
    }
    pub fn surface(resource: &str, surface: u32) -> Self {
        Self { resource: resource.to_string(), loadscreen: false, surface: Some(surface) }
    }
}

impl std::fmt::Display for ViewId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.loadscreen {
            write!(f, "{} (loading screen)", self.resource)
        } else if let Some(n) = self.surface {
            write!(f, "{} (in-world page {n})", self.resource)
        } else {
            f.write_str(&self.resource)
        }
    }
}

/// Who has the keyboard and cursor. The browser shows the cursor and takes input over `view`; with nothing
/// in it, the game has everything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusState {
    pub view: Option<ViewId>,
    /// The page gets key presses.
    pub keyboard: bool,
    /// The mouse cursor shows and clicks go to the page.
    pub cursor: bool,
    /// The game keeps its own input as well (`SetNuiFocusKeepInput`).
    pub keep_input: bool,
}

impl FocusState {
    /// The game's own controls are turned off.
    pub fn blocks_game_input(&self) -> bool {
        self.view.is_some() && (self.keyboard || self.cursor) && !self.keep_input
    }

    /// The page has the keyboard, so nothing else can take text.
    pub fn has_keyboard(&self) -> bool {
        self.view.is_some() && self.keyboard && !self.keep_input
    }
}

/// An answer to a page's request. The browser adds the CORS headers for the page's own origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json(body: Vec<u8>) -> Self {
        Self { status: 200, content_type: "application/json; charset=utf-8", body }
    }
    pub fn error(status: u16, why: &str) -> Self {
        Self { status, content_type: "text/plain; charset=utf-8", body: why.as_bytes().to_vec() }
    }
}

/// What the browser must do, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Use these files and pages for routing from now on.
    Snapshot(Arc<Snapshot>),
    /// Open a transparent full-screen view at `url`, running `init_script` before the page's own scripts.
    /// An in-world page has a `size` in pixels and is never shown as a window: its pictures go to
    /// [`surface::Surfaces`].
    Open { view: ViewId, url: String, init_script: String, size: Option<(u32, u32)> },
    Close { view: ViewId },
    /// Deliver a JSON message to the page (a `message` event on its `window`).
    Post { view: ViewId, json: String },
    Focus(FocusState),
    /// Mouse input for an in-world page.
    Mouse { view: ViewId, input: Mouse },
    /// Answer request `request` (a callback).
    Respond { request: u64, response: Response },
    /// Close everything: the session is over.
    Shutdown,
}

/// What the browser reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The view's page finished loading; queued messages can go.
    Loaded(ViewId),
    /// The view's page failed to load or its renderer crashed. The view is gone.
    Failed { view: ViewId, why: String },
    /// An in-world page's picture was lost through no fault of its own (the graphics driver restarted): it
    /// opens again.
    Lost { view: ViewId, why: String },
    /// The browser can't run at all (no runtime, or it went away). Every view is gone.
    Gone(String),
    /// The page asked for its resource's callback `name` (request id from the browser).
    Callback { request: u64, view: ViewId, name: String, body: Vec<u8> },
}

/// A callback for a resource's scripts to answer with [`Nui::reply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub request: u64,
    pub resource: String,
    pub name: String,
    pub body: Vec<u8>,
}

#[derive(Debug)]
enum ViewState {
    Loading { queue: VecDeque<String>, bytes: usize },
    Ready,
}

#[derive(Debug)]
struct View {
    url: String,
    state: ViewState,
    opened_ms: u64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Want {
    focus: bool,
    cursor: bool,
    keep_input: bool,
}

#[derive(Debug)]
struct Pending {
    resource: String,
    deadline: u64,
}

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NuiStats {
    pub posted: u64,
    pub dropped: u64,
    pub calls: u64,
    pub replies: u64,
    pub timeouts: u64,
    pub refused_calls: u64,
}

/// The game thread's browser UI state. See the crate docs.
#[derive(Default)]
pub struct Nui {
    snap: Arc<Snapshot>,
    running: BTreeSet<String>,
    views: BTreeMap<ViewId, View>,
    wants: BTreeMap<String, Want>,
    /// Resources in the order they last asked for focus or a cursor (newest last).
    order: Vec<String>,
    callbacks: BTreeMap<String, BTreeSet<String>>,
    pending: BTreeMap<u64, Pending>,
    calls: Vec<Call>,
    focus: FocusState,
    out: Vec<Command>,
    log: Vec<String>,
    once: BTreeSet<String>,
    now: u64,
    gone: Option<String>,
    /// Views that failed at this URL: not opened again until their resource restarts or the URL changes.
    failed: BTreeMap<ViewId, String>,
    /// In-world pages and the textures made from them.
    duis: dui::Duis,
    /// The player is still joining: loading screens may show.
    loading: bool,
    /// `ShutdownLoadingScreenNui` was called, or the cap passed.
    loadscreen_done: bool,
    /// The session is over: no loading screen until the next one.
    ended: bool,
    /// Joined. A loading screen opens from here on, as in FiveM: before, the player reads the queue's messages.
    joined: bool,
    /// The player is in the world, so the game needs no keys to get there and a loading screen may take them.
    in_world: bool,
    handover: Option<Handover>,
    server_address: Option<String>,
    /// Since when nothing loads.
    loaded_since: Option<u64>,
    /// When a loading screen opens without the handover data.
    handover_late_ms: Option<u64>,
    /// The newest download progress, and scripts' messages, for a loading screen that opens later.
    progress: Option<f64>,
    early: Vec<String>,
    /// SixM (protocol 38): the server's form for a player who is still joining.
    card: card::Card,
    pub stats: NuiStats,
}

impl Nui {
    pub fn new() -> Self {
        Self { loading: true, ..Self::default() }
    }

    /// Commands for the browser since the last call, in order.
    pub fn take_commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.out)
    }

    /// Log lines since the last call.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// Callbacks for scripts since the last call.
    pub fn take_calls(&mut self) -> Vec<Call> {
        std::mem::take(&mut self.calls)
    }

    /// The focus the browser has now.
    pub fn focus(&self) -> &FocusState {
        &self.focus
    }

    /// Open views and whether each finished loading.
    pub fn views(&self) -> Vec<(ViewId, bool)> {
        self.views.iter().map(|(k, v)| (k.clone(), matches!(v.state, ViewState::Ready))).collect()
    }

    /// Why the browser can't run, if it can't.
    pub fn gone(&self) -> Option<&str> {
        self.gone.as_deref()
    }

    fn note(&mut self, resource: &str, text: impl Into<String>) {
        self.log.push(format!("[{resource}] nui: {}", text.into()));
    }

    fn note_once(&mut self, key: String, resource: &str, text: impl Into<String>) {
        if self.once.insert(key) {
            self.note(resource, text);
        }
    }

    /// The files and pages again, for a browser that starts late.
    pub fn snapshot_command(&self) -> Command {
        Command::Snapshot(self.snap.clone())
    }

    /// Whether `key` wasn't said before (for lines that are logged once).
    pub fn first_time(&mut self, key: String) -> bool {
        self.once.insert(key)
    }

    /// New files and pages from the server (after each asset sync).
    pub fn set_snapshot(&mut self, snap: Snapshot) {
        self.snap = Arc::new(snap);
        self.out.push(Command::Snapshot(self.snap.clone()));
        self.reconcile();
    }

    /// A resource started on this client.
    pub fn resource_started(&mut self, resource: &str) {
        self.running.insert(resource.to_string());
        self.failed.retain(|k, _| k.resource != resource);
        self.reconcile();
    }

    /// A resource stopped: its page closes, its callbacks go, its unanswered requests get 503 and any focus it
    /// held goes back to the game.
    pub fn resource_stopped(&mut self, resource: &str) {
        self.running.remove(resource);
        self.failed.retain(|k, _| k.resource != resource);
        self.callbacks.remove(resource);
        self.duis.resource_stopped(resource);
        let stale: Vec<u64> = self.pending.iter().filter(|(_, p)| p.resource == resource).map(|(id, _)| *id).collect();
        for id in stale {
            self.pending.remove(&id);
            self.out.push(Command::Respond { request: id, response: Response::error(503, "the resource stopped") });
        }
        self.calls.retain(|c| c.resource != resource);
        self.drop_focus(resource);
        self.reconcile();
    }

    /// SixM (protocol 38): the server (`server` names it) shows the joining player this card, in place of the one before.
    /// `over`: over the game's world, which stays visible.
    pub fn show_card(&mut self, id: u32, json: &str, server: &str, over: bool) {
        self.failed.remove(&ViewId::page(card::VIEW));
        match card::message(id, json, server, over) {
            Ok(m) => {
                self.card.shown = Some((id, m));
                (self.card.fresh, self.card.open, self.card.noted) = (true, true, false);
            }
            Err(why) => {
                self.hide_card();
                self.card.asks.push(card::Ask::CantShow(why));
            }
        }
        self.reconcile();
        self.draw_card();
        if self.card.shown.is_some() {
            if let Some(why) = self.gone.clone() {
                self.card.asks.push(card::Ask::CantShow(why));
            }
        }
    }

    /// The server took the card away.
    pub fn hide_card(&mut self) {
        self.card.fresh = false;
        if self.card.shown.take().is_some() {
            self.card.drawn_ms = None;
            self.post_to(ViewId::page(card::VIEW), r#"{"type":"hide"}"#.into());
            self.apply_focus();
        }
    }

    /// The join is over, one way or the other: no card, and no page for one.
    pub fn end_card(&mut self) {
        if self.card.open {
            self.card = card::Card { asks: std::mem::take(&mut self.card.asks), ..Default::default() };
            self.reconcile();
        }
    }

    /// What the player did with the card since the last call.
    pub fn take_card_asks(&mut self) -> Vec<card::Ask> {
        std::mem::take(&mut self.card.asks)
    }

    /// Gives the page the newest card, at most one every [`card::EVERY_MS`].
    fn draw_card(&mut self) {
        if !self.card.fresh || self.card.drawn_ms.is_some_and(|t| self.now.saturating_sub(t) < card::EVERY_MS) {
            return;
        }
        let Some((_, message)) = &self.card.shown else { return };
        let message = message.clone();
        if self.post_to(ViewId::page(card::VIEW), message) {
            (self.card.fresh, self.card.drawn_ms) = (false, Some(self.now));
        }
    }

    fn card_request(&mut self, request: u64, name: &str, body: &[u8]) {
        let response = match card::read(name, body, self.card.shown.as_ref().map(|(id, _)| *id)) {
            Ok(read) => {
                match read {
                    card::Read::Ask(ask) => {
                        if matches!(ask, card::Ask::Submit { .. }) {
                            self.post_to(ViewId::page(card::VIEW), r#"{"type":"sent"}"#.into());
                        }
                        if self.card.asks.len() < 16 {
                            self.card.asks.push(ask);
                        }
                    }
                    card::Read::Odd(what) => {
                        if !what.is_empty() && !std::mem::replace(&mut self.card.noted, true) {
                            self.log.push(format!("the server's card has parts SixM doesn't draw: {what}"));
                        }
                    }
                }
                Response::json(b"{}".to_vec())
            }
            Err(status) => Response::error(status, "refused"),
        };
        self.out.push(Command::Respond { request, response });
    }

    /// The player finished joining (every announced resource started). Loading screens without
    /// `loadscreen_manual_shutdown` close.
    pub fn set_loading(&mut self, loading: bool) {
        self.loading = loading;
        self.reconcile();
    }

    /// SixM: joined. After an earlier session this one gets its own loading screen.
    pub fn session_started(&mut self) {
        self.joined = true;
        if std::mem::take(&mut self.ended) {
            self.loadscreen_done = false;
        }
        self.reconcile();
    }

    /// The server's handover data came: the loading screen can open.
    pub fn set_handover(&mut self, handover: Handover) {
        if !self.joined {
            return;
        }
        // A page that opened without it opens again: it reads the data once, as it starts.
        if self.handover.is_none() && !handover.data.is_empty() {
            if let Some(id) = self.views.keys().find(|v| v.loadscreen).cloned() {
                self.views.remove(&id);
                self.out.push(Command::Close { view: id });
            }
        }
        self.handover = Some(handover);
        self.reconcile();
    }

    /// The address this client reaches the server at, for `window.nuiHandoverData.serverAddress`.
    pub fn set_server_address(&mut self, addr: Option<String>) {
        self.server_address = addr;
    }

    /// A part of the handover data came and the rest is on its way: a slow connection gets the time it needs.
    pub fn handover_coming(&mut self) {
        if self.joined {
            self.handover_late_ms = Some(self.now.saturating_add(HANDOVER_WAIT_MS));
        }
    }

    /// Whether the player is in the world: only then do loading screens take the keyboard and mouse, so the game's own
    /// menus keep working while it starts.
    pub fn set_in_world(&mut self, in_world: bool) {
        if self.in_world != in_world {
            self.in_world = in_world;
            self.apply_focus();
        }
    }

    /// `ShutdownLoadingScreenNui`.
    pub fn shutdown_loadscreen(&mut self) {
        self.loadscreen_done = true;
        self.reconcile();
    }

    /// Download progress for the loading screen, 0..1, sent as FiveM's `loadProgress` message.
    pub fn loading_progress(&mut self, fraction: f64) {
        let f = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
        self.progress = Some(f);
        let json = progress_message(f);
        let ids: Vec<ViewId> = self.views.keys().filter(|v| v.loadscreen).cloned().collect();
        for v in ids {
            self.post_to(v, json.clone());
        }
    }

    /// The loading screen to show in this session, whether or not its handover data came: the first resource's, as in
    /// FiveM.
    fn loadscreen(&self) -> Option<(ViewId, String)> {
        let e = self.snap.ui.loadscreens().next()?;
        let show = self.gone.is_none() && self.joined && !self.loadscreen_done && (self.loading || e.manual_shutdown);
        let url = self.snap.page_url(&e.resource, true).filter(|_| show)?;
        let id = ViewId::loadscreen(&e.resource);
        (self.failed.get(&id) != Some(&url)).then_some((id, url))
    }

    /// A loading screen opens as soon as its handover data comes.
    fn loadscreen_waits(&self) -> bool {
        self.loadscreen().is_some_and(|(id, _)| !self.views.contains_key(&id))
    }

    /// Whether `resource`'s loading screen has loaded; `None` when it has none open and none about to open.
    pub fn loadscreen_ready(&self, resource: &str) -> Option<bool> {
        let (id, _) = self.loadscreen()?;
        (id.resource == resource).then(|| self.views.get(&id).is_some_and(|v| matches!(v.state, ViewState::Ready)))
    }

    /// `SendLoadingScreenMessage`: a JSON message to the loading screen, if one shows.
    pub fn post_loadscreen(&mut self, resource: &str, json: String) -> bool {
        let Some(v) = self.views.keys().find(|v| v.loadscreen).cloned() else {
            if json.len() <= MAX_MESSAGE && self.early.len() < MAX_QUEUED && self.loadscreen_waits() {
                let bytes: usize = self.early.iter().map(String::len).sum();
                if bytes + json.len() <= MAX_QUEUED_BYTES {
                    self.early.push(json);
                    return true;
                }
            }
            self.note_once(format!("noload:{resource}"), resource, "SendLoadingScreenMessage: no loading screen shows; the message was dropped");
            return false;
        };
        self.post_to(v, json)
    }

    /// `SendNUIMessage`: a JSON message to `resource`'s own page. Kept until the page loads (up to
    /// [`MAX_QUEUED`]); dropped if the resource has no page.
    pub fn post(&mut self, resource: &str, json: String) -> bool {
        let id = ViewId::page(resource);
        if !self.views.contains_key(&id) {
            self.stats.dropped += 1;
            let why = match &self.gone {
                Some(g) => format!("the browser UI is off ({g}); messages are dropped"),
                None => "has no open page (no ui_page, or it failed to load); SendNUIMessage messages are dropped".into(),
            };
            self.note_once(format!("nopage:{resource}"), resource, why);
            return false;
        }
        self.post_to(id, json)
    }

    fn post_to(&mut self, id: ViewId, json: String) -> bool {
        if json.len() > MAX_MESSAGE {
            self.stats.dropped += 1;
            self.note(&id.resource.clone(), format!("a message of {} bytes was dropped (at most {MAX_MESSAGE})", json.len()));
            return false;
        }
        let Some(view) = self.views.get_mut(&id) else { return false };
        match &mut view.state {
            ViewState::Ready => {
                self.stats.posted += 1;
                self.out.push(Command::Post { view: id, json });
                true
            }
            ViewState::Loading { queue, bytes } => {
                if queue.len() >= MAX_QUEUED || *bytes + json.len() > MAX_QUEUED_BYTES {
                    self.stats.dropped += 1;
                    let r = id.resource.clone();
                    self.note_once(format!("queue:{id}"), &r, "the page is still loading and its message queue is full; messages are dropped");
                    return false;
                }
                *bytes += json.len();
                queue.push_back(json);
                true
            }
        }
    }

    /// `RegisterNuiCallbackType` (and `RegisterNUICallback`).
    pub fn register_callback(&mut self, resource: &str, name: &str) {
        self.callbacks.entry(resource.to_string()).or_default().insert(name.to_string());
    }

    /// Answers callback request `request` with JSON. Only the resource the request went to may answer, once.
    pub fn reply(&mut self, resource: &str, request: u64, json: Vec<u8>) -> bool {
        match self.pending.get(&request) {
            Some(p) if p.resource == resource => {
                self.pending.remove(&request);
                self.stats.replies += 1;
                self.out.push(Command::Respond { request, response: Response::json(json) });
                true
            }
            _ => false,
        }
    }

    /// `SetNuiFocus(hasFocus, hasCursor)` for `resource`.
    pub fn set_focus(&mut self, resource: &str, focus: bool, cursor: bool) {
        let w = self.wants.entry(resource.to_string()).or_default();
        w.focus = focus;
        w.cursor = cursor;
        self.order.retain(|r| r != resource);
        if focus || cursor {
            self.order.push(resource.to_string());
            if !self.views.contains_key(&ViewId::page(resource)) {
                self.note_once(format!("focus:{resource}"), resource, "SetNuiFocus: the resource has no open page, so the game keeps focus");
            }
        }
        self.apply_focus();
    }

    /// `SetNuiFocusKeepInput`.
    pub fn set_keep_input(&mut self, resource: &str, keep: bool) {
        self.wants.entry(resource.to_string()).or_default().keep_input = keep;
        self.apply_focus();
    }

    /// `IsNuiFocused`: does any page have the keyboard or cursor from `SetNuiFocus`? A loading screen doesn't count.
    pub fn is_focused(&self) -> bool {
        self.focus.view.as_ref().is_some_and(|v| !v.loadscreen) && (self.focus.keyboard || self.focus.cursor)
    }

    fn drop_focus(&mut self, resource: &str) {
        self.wants.remove(resource);
        self.order.retain(|r| r != resource);
        self.apply_focus();
    }

    fn apply_focus(&mut self) {
        let mut next = FocusState::default();
        // The join card comes before any page: there is nothing to do but answer it or leave.
        let form = ViewId::page(card::VIEW);
        if self.card.shown.is_some() && self.views.get(&form).is_some_and(|v| matches!(v.state, ViewState::Ready)) {
            next = FocusState { view: Some(form), keyboard: true, cursor: true, keep_input: false };
        }
        for r in self.order.iter().rev().filter(|_| !self.card.open || self.card.shown.is_none()) {
            let id = ViewId::page(r);
            let ready = self.views.get(&id).is_some_and(|v| matches!(v.state, ViewState::Ready));
            let w = self.wants.get(r).copied().unwrap_or_default();
            if ready && (w.focus || w.cursor) {
                next = FocusState { view: Some(id), keyboard: w.focus, cursor: w.cursor, keep_input: w.keep_input };
                break;
            }
        }
        // As in FiveM, a loading screen always has the keyboard and mouse, and shows a cursor only when it asks for one.
        if next.view.is_none() && self.in_world {
            let shown = self.views.iter().find(|(id, v)| id.loadscreen && matches!(v.state, ViewState::Ready));
            if let Some((id, _)) = shown {
                let cursor = self.handover.as_ref().is_some_and(|h| h.cursor.contains(&id.resource));
                next = FocusState { view: Some(id.clone()), keyboard: true, cursor, keep_input: false };
            }
        }
        if next != self.focus {
            self.focus = next.clone();
            self.out.push(Command::Focus(next));
        }
    }

    /// Feed every browser event here.
    pub fn on_event(&mut self, ev: Event) {
        match ev {
            Event::Loaded(id) => {
                let Some(view) = self.views.get_mut(&id) else { return };
                if let ViewState::Loading { queue, .. } = std::mem::replace(&mut view.state, ViewState::Ready) {
                    for json in queue {
                        self.stats.posted += 1;
                        self.out.push(Command::Post { view: id.clone(), json });
                    }
                }
                self.apply_focus();
            }
            Event::Failed { view, why } => {
                if let Some(old) = self.views.remove(&view) {
                    self.failed.insert(view.clone(), old.url);
                    self.out.push(Command::Close { view: view.clone() });
                    let r = view.resource.clone();
                    self.note(&r, format!("page {view} closed: {why}{}", if view.surface.is_none() { "; focus goes back to the game" } else { "" }));
                    if r == card::VIEW {
                        self.apply_focus();
                        if self.card.shown.is_some() {
                            self.card.asks.push(card::Ask::CantShow(why));
                        }
                    } else if !view.loadscreen && view.surface.is_none() {
                        self.drop_focus(&r);
                    } else if view.loadscreen {
                        self.apply_focus();
                    }
                }
            }
            Event::Lost { view, why } => {
                if self.views.remove(&view).is_some() {
                    self.out.push(Command::Close { view: view.clone() });
                    if self.duis.reopen(&view) {
                        self.note_once(format!("lost:{}", view.resource), &view.resource, format!("page {view} opens again: {why}"));
                    }
                    self.reconcile();
                }
            }
            Event::Gone(why) => {
                if self.gone.is_none() {
                    self.log.push(format!("nui: the browser UI is off: {why}"));
                }
                if self.card.shown.is_some() {
                    self.card.asks.push(card::Ask::CantShow(why.clone()));
                }
                self.gone = Some(why);
                self.views.clear();
                self.wants.clear();
                self.order.clear();
                self.apply_focus();
                let ids: Vec<u64> = self.pending.keys().copied().collect();
                self.pending.clear();
                for id in ids {
                    self.out.push(Command::Respond { request: id, response: Response::error(503, "the browser UI stopped") });
                }
            }
            Event::Callback { request, view, name, body } if view.resource == card::VIEW => {
                if self.views.contains_key(&view) {
                    self.card_request(request, &name, &body);
                } else {
                    self.out.push(Command::Respond { request, response: Response::error(503, "closed") });
                }
            }
            Event::Callback { request, view, name, body } => {
                let r = view.resource.clone();
                let registered = self.running.contains(&r) && self.callbacks.get(&r).is_some_and(|c| c.contains(&name));
                let busy = self.pending.values().filter(|p| p.resource == r).count() >= MAX_PENDING;
                if view.loadscreen || !registered || busy || !self.views.contains_key(&view) {
                    self.stats.refused_calls += 1;
                    let (status, why) = if busy {
                        (429, format!("{r} has {MAX_PENDING} callbacks unanswered"))
                    } else {
                        (404, format!("{r} registered no NUI callback `{name}`"))
                    };
                    self.note_once(format!("cb:{r}:{name}:{status}"), &r, why.clone());
                    self.out.push(Command::Respond { request, response: Response::error(status, &why) });
                    return;
                }
                self.stats.calls += 1;
                self.pending.insert(request, Pending { resource: r.clone(), deadline: self.now + CALLBACK_TIMEOUT_MS });
                self.calls.push(Call { request, resource: r, name, body });
            }
        }
    }

    /// Once a frame: unanswered callbacks time out, and a loading screen past its cap closes.
    pub fn tick(&mut self, now_ms: u64) {
        self.now = now_ms;
        self.draw_card();
        let waits = self.joined && self.handover.is_none();
        let late_before = self.handover_late_ms;
        if waits && late_before.is_none() {
            self.handover_late_ms = Some(now_ms.saturating_add(HANDOVER_WAIT_MS));
        }
        if self.duis.any_waiting() || (waits && late_before.is_some_and(|t| t <= now_ms)) {
            self.reconcile();
        }
        if self.joined && !self.loading {
            let since = *self.loaded_since.get_or_insert(now_ms);
            let shows = self.views.keys().any(|v| v.loadscreen);
            if now_ms.saturating_sub(since) >= LOADED_AFTER_MS && !shows && !self.loadscreen_waits() {
                self.loadscreen_done = true;
            }
        } else {
            self.loaded_since = None;
        }
        let late: Vec<(u64, String)> = self.pending.iter().filter(|(_, p)| p.deadline <= now_ms).map(|(id, p)| (*id, p.resource.clone())).collect();
        for (id, r) in late {
            self.pending.remove(&id);
            self.stats.timeouts += 1;
            self.note_once(format!("timeout:{r}"), &r, format!("a NUI callback wasn't answered within {} s; the page got HTTP 504", CALLBACK_TIMEOUT_MS / 1000));
            self.out.push(Command::Respond { request: id, response: Response::error(504, "the callback wasn't answered in time") });
        }
        let over = self.views.iter().any(|(k, v)| k.loadscreen && now_ms.saturating_sub(v.opened_ms) >= LOADSCREEN_CAP_MS);
        if over && !self.loadscreen_done {
            self.log.push(format!("nui: the loading screen was closed after {} minutes", LOADSCREEN_CAP_MS / 60_000));
            self.loadscreen_done = true;
            self.reconcile();
        }
    }

    /// The session is over: every view closes and the game gets its input back.
    pub fn shutdown(&mut self) {
        let ids: Vec<u64> = self.pending.keys().copied().collect();
        for id in ids {
            self.out.push(Command::Respond { request: id, response: Response::error(503, "the session ended") });
        }
        self.pending.clear();
        self.calls.clear();
        self.views.clear();
        self.wants.clear();
        self.order.clear();
        self.running.clear();
        self.callbacks.clear();
        self.duis.clear();
        self.card = card::Card { asks: std::mem::take(&mut self.card.asks), ..Default::default() };
        self.ended = true;
        self.joined = false;
        self.handover = None;
        self.handover_late_ms = None;
        self.loaded_since = None;
        self.progress = None;
        self.early.clear();
        self.apply_focus();
        self.out.push(Command::Shutdown);
    }

    /// Opens and closes views to match running resources, pages and the loading state.
    fn reconcile(&mut self) {
        let mut want: BTreeMap<ViewId, String> = BTreeMap::new();
        if self.gone.is_none() {
            if self.card.open {
                want.insert(ViewId::page(card::VIEW), card::URL.into());
            }
            for r in &self.running {
                if let Some(url) = self.snap.page_url(r, false) {
                    want.insert(ViewId::page(r), url);
                }
            }
            for (id, url) in self.duis.wanted(&self.snap, self.now) {
                want.insert(id, url);
            }
            let handed_over = self.handover.is_some() || self.handover_late_ms.is_some_and(|t| t <= self.now);
            if handed_over {
                want.extend(self.loadscreen());
            }
        }
        let close: Vec<ViewId> = self.views.iter().filter(|(k, v)| want.get(*k) != Some(&v.url)).map(|(k, _)| k.clone()).collect();
        for id in close {
            self.views.remove(&id);
            self.out.push(Command::Close { view: id });
        }
        for (id, url) in want {
            if self.views.contains_key(&id) || self.failed.get(&id) == Some(&url) {
                continue;
            }
            let mut init_script = shim::init_script(&id.resource);
            let progress = self.progress.filter(|_| id.loadscreen).map(progress_message);
            if id.loadscreen {
                let mut data = self.handover.clone().unwrap_or_default().data;
                data.extend(self.server_address.iter().map(|a| ("serverAddress".to_string(), a.as_str().into())));
                init_script.push_str(&shim::handover_script(&data));
            }
            self.out.push(Command::Open { view: id.clone(), url: url.clone(), init_script, size: self.duis.size(&id) });
            self.views.insert(id.clone(), View { url, state: ViewState::Loading { queue: VecDeque::new(), bytes: 0 }, opened_ms: self.now });
            let early = if id.loadscreen { std::mem::take(&mut self.early) } else { Vec::new() };
            for json in progress.into_iter().chain(early) {
                self.post_to(id.clone(), json);
            }
        }
        // Pages that can't open, said once.
        for (r, why) in self.duis.waiting(&self.snap) {
            self.note_once(format!("dui:{r}:{why}"), &r, why);
        }
        let names: Vec<String> = self.running.iter().filter(|r| self.snap.ui.page(r).is_some() && !route::host_safe(r)).cloned().collect();
        for r in names {
            self.note_once(format!("host:{r}"), &r, "its name can't be a web address (use letters, digits, - and _), so its ui_page doesn't open");
        }
        self.apply_focus();
    }
}

/// FiveM's download progress message for loading screens.
fn progress_message(fraction: f64) -> String {
    format!("{{\"eventName\":\"loadProgress\",\"loadFraction\":{fraction}}}")
}

#[cfg(test)]
mod tests;
