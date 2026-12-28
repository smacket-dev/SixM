//! SixM Launcher window, navigation and theme colours.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin, RichText, Sense, Stroke,
    StrokeKind, TextureHandle, Ui,
};
use revived_launcher::{config, config::Settings, host, join, larp, saves, sessions, split, trust};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

// The palette: the chosen theme's colours (A139: Settings > Themes; `theme.rs`).
macro_rules! palette {
    ($($name:ident: $field:ident),* $(,)?) => {
        $(
            #[allow(non_snake_case)]
            #[inline]
            fn $name() -> Color32 {
                let [r, g, b] = revived_launcher::theme::current().$field;
                Color32::from_rgb(r, g, b)
            }
        )*
    };
}
palette!(
    PAGE: page, CARD: card, FIELD: field, MENU: menu, RAISED: raised, LINE: line, EDGE: edge, INK: ink, SILVER: silver,
    MUTED: muted, FAINT: faint, ACCENT: accent, ACCENT_TEXT: accent_text, FILL: fill, FILL_HOVER: fill_hover,
    SELECTION: selection, HOVER: hover, NEON: neon, WARN: warn, BAD: bad, GOOD: good,
);

const LOGO_PNG: &[u8] = include_bytes!("../assets/sixm.png"); // SixM: the split six
const CONTROL_W: f32 = 430.0;

fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}
fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}
fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub fn run() {
    // SixM: SIXM_* settings (SIXM_LAUNCHER_THEME, ...) onto the REVIVED_* names read below.
    for (k, v) in std::env::vars_os().filter_map(|(k, v)| Some((k.to_str()?.strip_prefix("SIXM_")?.to_string(), v))).collect::<Vec<_>>() {
        std::env::set_var(format!("REVIVED_{k}"), v);
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(revived_launcher::brand::LAUNCHER) // SixM
        .with_inner_size([1280.0, std::env::var("REVIVED_LAUNCHER_HEIGHT").ok().and_then(|h| h.parse().ok()).unwrap_or(860.0)])
        .with_min_inner_size([940.0, 640.0]);
    if let Some(icon) = icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let _ = eframe::run_native(
        revived_launcher::brand::LAUNCHER, // SixM
        options,
        Box::new(|cc| {
            let has_icons = setup(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx, has_icons)))
        }),
    );
}

fn icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(LOGO_PNG).ok()?.to_rgba8();
    Some(egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

/// Windows' own fonts when present (Segoe UI, its semibold and bold, Cascadia Mono or Consolas, Segoe Fluent
/// Icons or MDL2), egui's built-in ones otherwise. Returns whether an icon font loaded.
fn setup(ctx: &egui::Context) -> bool {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts")).unwrap_or_default();
    let mut load = |key: &str, files: &[&str]| -> bool {
        for f in files {
            if let Ok(bytes) = std::fs::read(dir.join(f)) {
                fonts.font_data.insert(key.into(), Arc::new(FontData::from_owned(bytes)));
                return true;
            }
        }
        false
    };
    let ui_font = load("ui", &["segoeui.ttf"]);
    let semi = load("ui-semibold", &["seguisb.ttf", "segoeuib.ttf"]);
    let heavy = load("ui-bold", &["segoeuib.ttf", "seguisb.ttf"]);
    let mono = load("mono", &["CascadiaMono.ttf", "consola.ttf"]);
    let glyphs = load("glyphs", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    // Symbols (✓ ✕ ▶ …): Segoe UI Symbol on Windows; DejaVu Sans on Linux preview builds.
    let mut symbols = load("symbols", &["seguisym.ttf"]);
    if !symbols {
        for f in ["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/dejavu/DejaVuSans.ttf"] {
            if let Ok(bytes) = std::fs::read(f) {
                fonts.font_data.insert("symbols".into(), Arc::new(FontData::from_owned(bytes)));
                symbols = true;
                break;
            }
        }
    }
    let defaults_p = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let defaults_m = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let with = |first: Option<&str>, rest: &[String]| -> Vec<String> {
        let mut v: Vec<String> = first.map(String::from).into_iter().chain(rest.iter().cloned()).collect();
        if symbols && !v.iter().any(|f| f == "symbols") {
            v.push("symbols".into());
        }
        v
    };
    fonts.families.insert(FontFamily::Proportional, with(ui_font.then_some("ui"), &defaults_p));
    fonts.families.insert(FontFamily::Monospace, with(mono.then_some("mono"), &defaults_m));
    let semi_list = with(semi.then_some("ui-semibold"), &fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(semibold(), semi_list);
    let bold_list = with(heavy.then_some("ui-bold"), &fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(bold(), bold_list);
    let icon_list = with(glyphs.then_some("glyphs"), &fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(icons(), icon_list);
    ctx.set_fonts(fonts);

    apply_style(ctx);
    glyphs
}

/// The widget colours of the chosen theme (again after every theme change).
fn apply_style(ctx: &egui::Context) {
    let light = revived_launcher::theme::current().light;
    ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
    ctx.all_styles_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles.insert(Heading, FontId::new(30.0, semibold()));
        s.text_styles.insert(Body, FontId::new(15.0, FontFamily::Proportional));
        s.text_styles.insert(Button, FontId::new(15.0, FontFamily::Proportional));
        s.text_styles.insert(Small, FontId::new(12.5, FontFamily::Proportional));
        s.text_styles.insert(Monospace, FontId::new(13.5, FontFamily::Monospace));
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 34.0;
        s.spacing.combo_height = 320.0;
        let v = &mut s.visuals;
        v.dark_mode = !light;
        v.panel_fill = PAGE();
        v.window_fill = MENU();
        v.window_stroke = Stroke::new(1.0, EDGE());
        v.extreme_bg_color = FIELD();
        v.text_edit_bg_color = Some(FIELD());
        v.faint_bg_color = CARD();
        v.hyperlink_color = ACCENT_TEXT();
        v.warn_fg_color = WARN();
        v.error_fg_color = BAD();
        v.selection.bg_fill = if revived_launcher::theme::current_name() == "sixm" { FILL() } else { ACCENT() };
        v.selection.stroke = Stroke::new(1.0, INK());
        v.window_corner_radius = CornerRadius::same(6);
        v.menu_corner_radius = CornerRadius::same(4);
        v.slider_trailing_fill = true;
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = CARD();
        w.noninteractive.weak_bg_fill = CARD();
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE());
        w.noninteractive.fg_stroke = Stroke::new(1.0, SILVER());
        for (st, bg, stroke) in [
            (&mut w.inactive, RAISED(), EDGE()),
            (&mut w.hovered, HOVER(), ACCENT()),
            (&mut w.active, SELECTION(), NEON()),
            (&mut w.open, SELECTION(), ACCENT()),
        ] {
            st.weak_bg_fill = bg;
            // Checkbox boxes and slider rails: a step above the card so they show.
            st.bg_fill = LINE();
            st.bg_stroke = Stroke::new(1.0, stroke);
            st.fg_stroke = Stroke::new(1.5, INK());
            st.corner_radius = CornerRadius::same(4);
            st.expansion = 0.0;
        }
    });
}

#[path = "gui3.rs"]
mod gui3;
#[path = "gui_sixm.rs"]
mod gui_sixm; // SixM: the wordmark

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Servers,
    Play,
    Host,
    Saves,
    Sessions,
    Larp,
    Settings,
    About,
    Update,
}

impl Page {
    /// A139 (Launcher 3.0 mockups): the top bar's pages. Play (joining), Larp (now under Settings) and Update are
    /// reached from the pages themselves.
    const NAV: [Page; 6] = [Page::Servers, Page::Host, Page::Saves, Page::Sessions, Page::Settings, Page::About];
    fn label(self) -> &'static str {
        match self {
            Page::Servers => "Servers",
            Page::Settings => "Settings",
            Page::Play => "Play",
            Page::Host => "Host",
            Page::Saves => "Saves",
            Page::Sessions => "Sessions",
            Page::Larp => "Game",
            Page::About => "Info",
            Page::Update => "Update",
        }
    }
    /// Segoe Fluent Icons / MDL2 glyph, and a fallback from egui's own fonts.
    fn glyph(self, has_icons: bool) -> &'static str {
        match (self, has_icons) {
            (Page::Servers, true) => "\u{E968}",
            (Page::Settings, true) => "\u{E790}",
            (Page::Servers, false) => "☰",
            (Page::Settings, false) => "◐",
            (Page::Play, true) => "\u{E768}",
            (Page::Host, true) => "\u{E774}",
            (Page::Saves, true) => "\u{E74E}",
            (Page::Sessions, true) => "\u{E81C}",
            (Page::Larp, true) => "\u{E713}",
            (Page::About, true) => "\u{E946}",
            (Page::Play, false) => "▶",
            (Page::Host, false) => "◎",
            (Page::Saves, false) => "▣",
            (Page::Sessions, false) => "◷",
            (Page::Larp, false) => "⚙",
            (Page::About, false) => "ℹ",
            (Page::Update, true) => "\u{E896}",
            (Page::Update, false) => "↓",
        }
    }
}

/// A save the player can start from, read once.
struct SaveEntry {
    path: PathBuf,
    opened: Result<saves::SaveSource, String>,
    added: bool,
}

struct App {
    s: Settings,
    saved: Settings,
    page: Page,
    logo: TextureHandle,
    sunset: TextureHandle,
    has_icons: bool,
    release: PathBuf,
    larp: larp::LarpCheck,
    /// SixM v0.5: what the mods folder's loader can do, looked at while add-ons are on.
    addon_loader: Option<revived_launcher::addons::Loader>,
    dll: Option<PathBuf>,
    presets: Option<PathBuf>,
    server_exe: Option<PathBuf>,
    password: String,
    /// SixM: the relay and key of the server being joined (from its code or listing): (host, port, those). Used only while
    /// the Play page still names that host and port.
    via: (String, u16, revived_launcher::servers::Via),
    entries: Vec<SaveEntry>,
    current: Vec<saves::Slot>,
    notes: Vec<(Color32, String)>,
    server: Option<host::Server>,
    /// The address the running server listens on (Host's, or 127.0.0.1 for split screen's own).
    server_bind: String,
    /// The running server was started for split screen (stopped when its games close).
    split_server: bool,
    /// SixM v0.6: open the dashboard's Setup page as soon as the server says it is up.
    open_setup: bool,
    server_lines: Vec<String>,
    server_note: Option<(Color32, String)>,
    addresses: Vec<(std::net::Ipv4Addr, String, Option<&'static str>)>,
    backups: Vec<saves::Stored>,
    slots: Vec<saves::Stored>,
    slot_name: String,
    renaming: Option<(PathBuf, String)>,
    confirm: Option<PathBuf>,
    save_notes: Vec<(Color32, String)>,
    last: Instant,
    shot: Option<(PathBuf, u32)>,
    /// What the launcher started and is watching (A121).
    live: Option<Live>,
    live_at: Instant,
    sessions: Vec<sessions::Session>,
    sessions_at: Option<Instant>,
    /// The session whose details are open (by its start time).
    session_open: Option<i64>,
    /// A139: the Servers page.
    servers: gui3::ServersPage,
}

/// SixM (protocol 27): the server's key isn't the one it had. `Some(true)`: join anyway, after two clicks.
fn key_changed(ui: &mut Ui, at: &str, c: &trust::Change, sure: &mut bool) -> Option<bool> {
    let (known, before) = if c.listed { ("the server directory lists for it", "Listed key") } else { ("it had when you joined it before", "Key before") };
    status_line(ui, BAD(), &format!("{at} isn't using the key {known}. Someone may be posing as this server."));
    ui.label(text(format!("{before}: {}", trust::fingerprint(&c.before)), 14.5, INK()));
    ui.label(text(format!("Key now: {}", trust::fingerprint(&c.now)), 14.5, INK()));
    ui.label(text("The host may also have reinstalled the server or lost its key file. Ask them which key their server's log shows. Nothing about you was sent.", 14.5, MUTED()));
    let mut answer = None;
    ui.horizontal(|ui| {
        if button(ui, "Don't join").clicked() {
            answer = Some(false);
        }
        if button(ui, if *sure { "The host confirmed it: join" } else { "Accept the new key..." }).on_hover_text("Remembered for this server.").clicked() {
            if *sure {
                answer = Some(true);
            }
            *sure = true;
        }
    });
    answer
}

/// A game the launcher started and watches until it closes.
enum Live {
    /// SixM (protocol 27): asking the server for its key, before anything else of LAUNCH. `ask`: it isn't the one it had,
    /// and the player is asked. `sure`: they clicked once; the next click joins.
    Key { job: trust::Job, target: trust::Target, ask: Option<trust::Change>, sure: bool, split: bool, req: Box<join::JoinRequest>, plan: Box<join::Plan> },
    /// SixM v0.5: getting the server's add-ons, then LAUNCH.
    /// `ask`: what the server has, while the player is asked whether to load it.
    Addons { job: revived_launcher::addons::Job, ask: Option<revived_launcher::addons::Question>, req: Box<join::JoinRequest>, plan: Box<join::Plan> },
    /// LAUNCH through larp's series-s.cmd: watched with tasklist; ends the session when larp is gone.
    Join { dir: PathBuf, seen: bool, since: Instant },
    /// Split screen: both games are our children.
    Split(split::Running),
    /// Launch with no mods.
    Plain(std::process::Child),
}

impl App {
    fn new(ctx: &egui::Context, has_icons: bool) -> App {
        let img = image::load_from_memory(include_bytes!("../assets/sixm-header.png")).expect("SixM header").to_rgba8();
        let size = [img.width() as usize, img.height() as usize];
        let logo = ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR);
        let sky = image::load_from_memory(include_bytes!("../assets/sixm-nav.png")).expect("SixM skyline").to_rgba8();
        let sunset = ctx.load_texture("sunset", egui::ColorImage::from_rgba_unmultiplied(
            [sky.width() as usize, sky.height() as usize], sky.as_raw()), egui::TextureOptions::LINEAR);
        let mut s = Settings::load();
        if s.larp_root.is_none() {
            s.larp_root = larp::find();
        }
        // A release zip has mods\, server\ and presets\ beside the launcher; REVIVED_LAUNCHER_HOME points elsewhere.
        let release = std::env::var_os("REVIVED_LAUNCHER_HOME").map(PathBuf::from).unwrap_or_else(revived_launcher::exe_dir);
        let page = match std::env::var("REVIVED_LAUNCHER_PAGE").unwrap_or_default().as_str() {
            "host" => Page::Host,
            "saves" => Page::Saves,
            "sessions" => Page::Sessions,
            "larp" => Page::Larp,
            "about" | "info" => Page::About,
            "update" => Page::Update,
            "play" => Page::Play,
            "settings" => Page::Settings,
            _ => Page::Servers,
        };
        let shot = std::env::var_os("REVIVED_LAUNCHER_SHOT").map(|p| (PathBuf::from(p), 0));
        let mut app = App {
            saved: s.clone(),
            s,
            page,
            logo,
            sunset,
            has_icons,
            dll: join::find_dll(&release.join("mods")),
            presets: Some(release.join("presets").join("locations.tsv")).filter(|p| p.is_file()),
            server_exe: revived_launcher::brand::server_exe(&release), // SixM: name
            release,
            larp: larp::LarpCheck::default(),
            addon_loader: None,
            password: String::new(),
            via: Default::default(),
            entries: Vec::new(),
            current: Vec::new(),
            notes: Vec::new(),
            server: None,
            server_bind: String::new(),
            split_server: false,
            open_setup: false,
            server_lines: Vec::new(),
            server_note: None,
            addresses: host::addresses(),
            backups: Vec::new(),
            slots: Vec::new(),
            slot_name: String::new(),
            renaming: None,
            confirm: None,
            save_notes: Vec::new(),
            last: Instant::now() - Duration::from_secs(10),
            shot,
            live: None,
            live_at: Instant::now(),
            sessions: Vec::new(),
            sessions_at: None,
            // Preview builds: REVIVED_LAUNCHER_OPEN=<start seconds> opens a session's details.
            session_open: std::env::var("REVIVED_LAUNCHER_OPEN").ok().and_then(|v| v.parse().ok()),
            servers: gui3::ServersPage { quick: std::env::var("REVIVED_LAUNCHER_PAGE").is_ok_and(|p| p == "quick"), ..Default::default() },
        };
        // A139: the saved theme (preview builds: REVIVED_LAUNCHER_THEME).
        let theme = std::env::var("REVIVED_LAUNCHER_THEME").unwrap_or_else(|_| app.s.theme.clone());
        revived_launcher::theme::set(&theme);
        apply_style(ctx);
        // SixM v0.6: the password is only in the server's file. The rest too, if the form didn't write it.
        if let Some(t) = app.changed_server_file() {
            app.adopt_server_file(&t);
        } else if let Some(p) = app.server_exe.as_deref().and_then(host::read_config).and_then(|t| sixm_config::get(&t, "password")) {
            app.s.hosting.password = p;
        }
        app.take_addons_out(); // SixM v0.5: the launcher was closed before the game was
        app.reload_saves();
        if app.shot.is_none() {
            app.resume_launcher_swap(); // SixM: a staged launcher survives closing without Restart
        }
        if app.s.hosting.bind.is_empty() {
            if let Some((ip, _, Some(_))) = app.addresses.first() {
                app.s.hosting.bind = ip.to_string();
            }
        }
        app
    }

    fn reload_saves(&mut self) {
        let mut paths: Vec<(PathBuf, bool)> = self.s.library.iter().map(|p| (p.clone(), true)).collect();
        for p in saves::suggestions() {
            if !paths.iter().any(|(q, _)| *q == p) {
                paths.push((p, false));
            }
        }
        if let Some(chosen) = &self.s.save {
            if !paths.iter().any(|(q, _)| q == chosen) {
                paths.push((chosen.clone(), true));
            }
        }
        let cache = config::cache();
        self.entries = paths
            .into_iter()
            .map(|(path, added)| {
                let opened = saves::open(&path, &cache).map_err(|e| e.to_string());
                SaveEntry { path, opened, added }
            })
            .collect();
    }

    /// SixM v0.6: the Host form shows what the server's file says.
    fn adopt_server_file(&mut self, text: &str) {
        if let Some(d) = host::adopt(&mut self.s.hosting, text) {
            self.s.directory = d;
        }
        self.s.host_file = host::fingerprint(text);
    }

    /// The server's file, if somebody else changed it since the form took it in.
    fn changed_server_file(&self) -> Option<String> {
        self.server_exe.as_deref().and_then(host::read_config).filter(|t| host::fingerprint(t) != self.s.host_file)
    }

    /// The same after `server` stopped: its dashboard may have changed the file.
    fn adopt_from(&mut self, server: &host::Server) {
        if let Some(t) = std::fs::read_to_string(&server.config).ok().filter(|_| !self.split_server) {
            self.adopt_server_file(&t);
        }
    }

    /// The server ended by itself. SixM v0.6: a restart from its dashboard brings it back with its new settings.
    fn server_stopped(&mut self, code: i32) {
        let Some(server) = self.server.take() else { return };
        self.adopt_from(&server);
        if code == host::RESTART {
            match server.again() {
                Ok(s) => {
                    if !self.split_server {
                        self.server_bind = self.s.hosting.bind.clone();
                    }
                    self.server = Some(s);
                    self.server_lines.clear();
                    self.server_note = Some((GOOD(), "The server restarted with its saved settings.".into()));
                    return;
                }
                Err(e) => self.server_note = Some((BAD(), format!("Couldn't start the server again: {e}"))),
            }
        } else {
            self.server_note = Some((BAD(), format!("The server stopped (exit code {code}). Its output is below.")));
        }
        self.split_server = false;
        self.open_setup = false;
    }

    /// SixM v0.6: the address of the running server's Setup page.
    fn setup_url(&self) -> Option<String> {
        let port = self.server.as_ref()?.dashboard;
        (port != 0).then(|| format!("http://127.0.0.1:{port}/#setup"))
    }

    fn open_setup_page(&mut self) {
        if self.open_setup && self.server_lines.iter().any(|l| l.contains("dashboard: http://")) {
            if let Some(url) = self.setup_url() {
                self.open_setup = false;
                open_url(&url);
            }
        }
    }

    /// Every ~1.5 s: larp's folder, the current save, the server.
    fn tick(&mut self, ctx: &egui::Context) {
        if self.last.elapsed() >= Duration::from_millis(1500) {
            self.last = Instant::now();
            if self.uses_host_launcher() { // SixM: clear stale split profiles
                self.s.split.on = false;
                self.s.hosting.splitscreen = false;
            }
            self.addon_loader = self.s.larp_root.as_deref().filter(|_| self.s.addons).map(revived_launcher::addons::loader); // SixM v0.5
            self.larp = self.s.larp_root.as_deref().map(larp::check).unwrap_or_default();
            self.refresh_saves();
            if let Some(server) = &mut self.server {
                self.server_lines = host::tail(&server.log, 400);
                if let Some(code) = server.exited() {
                    self.server_stopped(code);
                }
            }
            self.open_setup_page();
            if self.s != self.saved {
                if self.s.save().is_ok() {
                    self.saved = self.s.clone();
                }
            }
        }
        let asking = matches!(self.live, Some(Live::Key { ask: None, .. })); // SixM: LAUNCH waits for this one
        if self.live.is_some() && (asking || self.live_at.elapsed() >= Duration::from_secs(1)) {
            self.live_at = Instant::now();
            self.poll_live();
        }
        if self.server.is_some() || self.live.is_some() {
            ctx.request_repaint_after(if asking { Duration::from_millis(50) } else { Duration::from_secs(1) });
        }
        // Preview builds: a screenshot after the window settled, then close.
        if let Some((path, frames)) = &mut self.shot {
            *frames += 1;
            let at = std::env::var("REVIVED_LAUNCHER_SHOT_AT").ok().and_then(|v| v.parse().ok()).unwrap_or(12u32);
            if *frames == at {
                let path = path.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                    if let Some(buf) = image::RgbaImage::from_raw(img.width() as u32, img.height() as u32, raw) {
                        let _ = buf.save(&path);
                    }
                })));
            }
            if *frames == at + 18 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint();
        }
    }

    fn refresh_saves(&mut self) {
        let root = self.s.larp_root.clone();
        self.current = root.as_deref().map(|r| saves::slots(&saves::larp_saves(r).join(saves::USER))).unwrap_or_default();
        self.backups = root.as_deref().map(saves::backups).unwrap_or_default();
        self.slots = saves::slots_in(&config::slots_dir());
    }

    /// What the directory said about the server being joined, if the player came by a code or its list.
    fn via(&self) -> revived_launcher::servers::Via {
        if (self.via.0.as_str(), self.via.1) == (self.s.host.as_str(), self.s.port) { self.via.2.clone() } else { Default::default() }
    }

    fn request(&self) -> join::JoinRequest {
        join::JoinRequest {
            larp_root: self.s.larp_root.clone().unwrap_or_default(),
            console: self.s.console,
            name: self.s.name.clone(),
            host: self.s.host.clone(),
            port: self.s.port,
            password: self.password.clone(),
            save: self.s.save.clone(),
            dll: self.dll.clone(),
            presets: self.presets.clone(),
            extra: self.s.extra.clone(),
            relay: self.via().relay,
            addons_ready: false,
        }
    }
}

impl eframe::App for App {
    /// SixM v0.6: the window closes, and the server with it.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(mut s) = self.server.take() {
            s.stop();
            self.adopt_from(&s);
            let _ = self.s.save();
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.tick(&ctx);
        self.servers_tick(&ctx);
        egui::Panel::top("nav")
            .resizable(false)
            .show_separator_line(true)
            .frame(egui::Frame::NONE.fill(PAGE()).inner_margin(Margin { left: 28, right: 28, top: 12, bottom: 12 }))
            .show(ui, |ui| self.top_nav(ui));
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(PAGE())).show(ui, |ui| match self.page {
            Page::Servers => self.servers_page(ui),
            Page::Settings => self.settings_page(ui),
            Page::Play => self.play(ui),
            Page::Host => self.host3_page(ui),
            Page::Saves => self.saves_page(ui),
            Page::Sessions => self.sessions_page(ui),
            Page::Larp => self.larp_page(ui),
            Page::About => self.info_page(ui),
            Page::Update => self.update_page(ui),
        });
    }
}

// ---------- building blocks ----------

fn text(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).size(size).color(color)
}
fn strong(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).size(size).color(color).family(semibold())
}

fn title(ui: &mut Ui, s: &str) {
    ui.add_space(4.0);
    ui.label(strong(s, 32.0, INK()));
    ui.add_space(6.0);
}

fn section(ui: &mut Ui, head: &str, desc: &str) {
    ui.add_space(16.0);
    ui.label(strong(head, 19.0, INK()));
    if !desc.is_empty() {
        ui.label(text(desc, 14.0, MUTED()));
    }
    ui.add_space(6.0);
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(CARD())
        .stroke(Stroke::new(1.0, LINE()))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(24, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A row: label and hint on the left, the control in a fixed column on the right (the launcher's rows).
fn row(ui: &mut Ui, label: &str, hint: &str, control: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    let cw = CONTROL_W.min(w * 0.5);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(w - cw - 16.0, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w - cw - 16.0);
            ui.label(strong(label, 15.5, INK()));
            if !hint.is_empty() {
                ui.label(text(hint, 13.5, MUTED()));
            }
        });
        ui.allocate_ui_with_layout(egui::vec2(cw, 36.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(cw);
            control(ui);
        });
    });
    ui.add_space(10.0);
}

fn field(ui: &mut Ui, value: &mut String, width: f32, hint: &str, password: bool) -> egui::Response {
    ui.add(egui::TextEdit::singleline(value).desired_width(width).margin(Margin::symmetric(10, 8)).hint_text(text(hint, 14.5, FAINT())).password(password))
}

fn button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(egui::Button::new(text(label, 14.5, INK())).min_size(egui::vec2(0.0, 34.0)))
}

/// The selected/unselected pill pair (segmented choice).
fn segment(ui: &mut Ui, on: bool, label: &str) -> egui::Response {
    let galley_w = label.len() as f32 * 8.0 + 40.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley_w.max(150.0), 40.0), Sense::click());
    let p = ui.painter();
    let (fill, stroke, color) = if on {
        (SELECTION(), ACCENT_TEXT(), INK())
    } else if resp.hovered() {
        (HOVER(), ACCENT(), SILVER())
    } else {
        (RAISED(), EDGE(), SILVER())
    };
    p.rect_filled(rect, CornerRadius::same(4), fill);
    p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, stroke), StrokeKind::Inside);
    p.text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(15.5), color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn status_line(ui: &mut Ui, color: Color32, s: &str) {
    ui.horizontal_wrapped(|ui| {
        let mark = if color == GOOD() {
            "✓"
        } else if color == BAD() {
            "✕"
        } else {
            "!"
        };
        ui.label(text(mark, 15.0, color));
        ui.label(text(s, 14.5, color));
    });
}

fn path_text(p: &Path) -> String {
    p.display().to_string()
}

#[cfg(windows)]
fn pick_folder(title: &str) -> Option<PathBuf> {
    rfd::FileDialog::new().set_title(title).pick_folder()
}
#[cfg(not(windows))]
fn pick_folder(_: &str) -> Option<PathBuf> {
    None
}
#[cfg(windows)]
fn pick_zip() -> Option<PathBuf> {
    rfd::FileDialog::new().set_title("A save in a .zip").add_filter("ZIP", &["zip"]).pick_file()
}
#[cfg(not(windows))]
fn pick_zip() -> Option<PathBuf> {
    None
}
/// Opens a web page in the default browser (eframe doesn't open links itself).
fn open_url(url: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
    }
    #[cfg(not(windows))]
    let _ = url;
}

/// A link in the accent colour, underlined on hover; shows the address as a tooltip.
fn link(ui: &mut Ui, label: &str, url: &str) {
    let resp = ui.add(egui::Label::new(text(label, 15.0, ACCENT_TEXT())).sense(Sense::click()));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(url);
    if resp.hovered() {
        let r = resp.rect;
        ui.painter().line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, ACCENT_TEXT()));
    }
    if resp.clicked() {
        open_url(url);
    }
}

const RADMIN_URL: &str = "https://www.radmin-vpn.com/";
const HAMACHI_URL: &str = "https://vpn.net/";

fn open_folder(p: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
    }
    #[cfg(not(windows))]
    let _ = p;
}

impl App {
    fn page_frame(&mut self, ui: &mut Ui, add: impl FnOnce(&mut Self, &mut Ui)) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::NONE.inner_margin(Margin { left: 44, right: 40, top: 30, bottom: 24 }).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(1160.0));
                add(self, ui);
            });
        });
    }

    // ---------- Play ----------
    fn play(&mut self, ui: &mut Ui) {
        let mut req = self.request();
        if self.s.split.on && self.s.split.local_server {
            // Split screen's own server: the one running on Host if there is one, else one on 127.0.0.1.
            // The address it really listens on (a Host server on the VPN address, or ours on 127.0.0.1).
            req.host = match &self.server {
                Some(_) if !self.server_bind.is_empty() && self.server_bind != "0.0.0.0" => self.server_bind.clone(),
                _ => "127.0.0.1".into(),
            };
            req.port = self.s.hosting.port;
            if self.server.is_some() {
                req.password = self.s.hosting.password.clone();
            }
        }
        let planned = join::plan(&req);
        egui::Panel::bottom("launch")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(PAGE()).inner_margin(Margin { left: 44, right: 40, top: 10, bottom: 20 }))
            .show(ui, |ui| self.launch_bar(ui, &req, &planned));
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(PAGE())).show(ui, |ui| {
            self.page_frame(ui, |app, ui| app.play_body(ui));
        });
    }

    fn play_body(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.link(text("Servers", 14.5, ACCENT_TEXT())).clicked() {
                self.page = Page::Servers;
            }
            ui.label(text("/  Join", 14.5, MUTED()));
        });
        title(ui, "Join");
        section(ui, "You", "How other players see you. The console profile is under Settings > Game.");
        card(ui, |ui| {
            row(ui, "Player name", "1 to 24 letters. Shown on your name tag, the player list and the kill feed.", |ui| {
                field(ui, &mut self.s.name, ui.available_width(), "Jason", false);
            });

        });

        section(ui, "Server", "Direct connect: the host's address on your shared VPN (Radmin VPN 26.x.x.x or Hamachi 25.x.x.x).");
        card(ui, |ui| {
            row(ui, "Address", "Ask the host. \"address:port\" works too.", |ui| {
                field(ui, &mut self.s.host, ui.available_width() - 110.0, "26.12.34.56", false);
                let mut port = if self.s.port == 0 { String::new() } else { self.s.port.to_string() };
                if field(ui, &mut port, 92.0, "7777", false).changed() {
                    self.s.port = port.trim().parse().unwrap_or(0);
                }
            });
            row(ui, "Password", "The session password, if the host set one. Never saved.", |ui| {
                field(ui, &mut self.password, ui.available_width(), "none", true);
            });
            if !self.s.recent.is_empty() {
                ui.label(strong("Recent servers", 15.5, INK()));
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    for r in self.s.recent.clone() {
                        let label = if r.label.is_empty() { format!("{}:{}", r.host, r.port) } else { format!("{}  {}:{}", r.label, r.host, r.port) };
                        let on = r.host == self.s.host && r.port == self.s.port;
                        if segment(ui, on, &label).clicked() {
                            self.s.host = r.host.clone();
                            self.s.port = r.port;
                        }
                    }
                });
            }
        });

        section(ui, "Save", "What you start from. A free-roam save is best: the story prologue locks you into scenes.");
        card(ui, |ui| {
            ui.horizontal(|ui| {
                if segment(ui, self.s.save.is_none(), "Keep my current save").clicked() {
                    self.s.save = None;
                }
                let chosen = self.s.save.is_some();
                if segment(ui, chosen, "Start from a save").clicked() && !chosen {
                    self.s.save = self.slots.first().map(|x| x.dir.clone()).or_else(|| self.entries.iter().find(|e| e.opened.is_ok()).map(|e| e.path.clone()));
                    if self.s.save.is_none() {
                        self.page = Page::Saves;
                    }
                }
            });
            ui.add_space(10.0);
            match &self.s.save {
                None => {
                    let what = saves::newest_story(&self.current)
                        .map(|s| format!("Plays on with the game's own saves (newest: {}, {}).", s.label(), s.slot_name()))
                        .unwrap_or_else(|| "The game has no save yet: it starts a new one.".into());
                    ui.label(text(what, 14.5, SILVER()));
                }
                Some(chosen) => {
                    let chosen = chosen.clone();
                    let label = self.slots.iter().find(|x| x.dir == chosen).map(|x| format!("Slot · {} — {}", x.name, x.title())).or_else(|| {
                        self.entries.iter().find(|e| e.path == chosen).map(|e| match &e.opened {
                            Ok(s) => s.label(),
                            Err(err) => format!("{} ({err})", path_text(&e.path)),
                        })
                    });
                    egui::ComboBox::from_id_salt("save")
                        .width(ui.available_width() - 8.0)
                        .selected_text(text(label.unwrap_or_else(|| path_text(&chosen)), 15.0, INK()))
                        .show_ui(ui, |ui| {
                            for x in &self.slots {
                                ui.selectable_value(&mut self.s.save, Some(x.dir.clone()), format!("Slot · {} — {}", x.name, x.title()));
                            }
                            for e in &self.entries {
                                if let Ok(s) = &e.opened {
                                    ui.selectable_value(&mut self.s.save, Some(e.path.clone()), s.label());
                                }
                            }
                        });
                    ui.label(text("Your current save is moved to save-backups in your game host folder first, never deleted.", 13.5, MUTED()));
                }
            }
        });

        if !self.uses_host_launcher() { self.split_section(ui); } // SixM: legacy only

        section(ui, "Advanced", "");
        egui::CollapsingHeader::new(text("Extra SixM settings", 15.0, SILVER())).show(ui, |ui| { // SixM: name
            ui.label(text("One SIXM_NAME=value per line, for tests the agents ask for. Leave empty to play.", 13.5, MUTED())); // SixM: name
            ui.add(
                egui::TextEdit::multiline(&mut self.s.extra)
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text("SIXM_OVERLAY=1"), // SixM: name
            );
        });
    }

    fn launch_bar(&mut self, ui: &mut Ui, req: &join::JoinRequest, planned: &Result<(join::Plan, Vec<join::Problem>), Vec<join::Problem>>) {
        ui.add_space(4.0);
        let ready = planned.is_ok();
        match planned {
            Ok((_, warns)) => {
                // SixM: nor beside the question about a changed key
                if self.notes.is_empty() && !matches!(self.live, Some(Live::Key { ask: Some(_), .. })) {
                    status_line(ui, GOOD(), "Ready to launch.");
                }
                for w in warns {
                    status_line(ui, WARN(), &w.text);
                }
            }
            Err(problems) => {
                let first = problems.iter().find(|p| p.blocks).map(|p| p.text.clone()).unwrap_or_default();
                let more = problems.iter().filter(|p| p.blocks).count().saturating_sub(1);
                let s = if more > 0 { format!("{first}  (+{more} more)") } else { first };
                status_line(ui, WARN(), &s);
            }
        }
        for (c, n) in &self.notes {
            status_line(ui, *c, n);
        }
        let mut key_answer = None; // SixM: Some(accept the new key)
        if let Some(Live::Key { target, ask, sure, .. }) = &mut self.live {
            let at = format!("{}:{}", target.host, target.port);
            if let Some(c) = ask {
                key_answer = key_changed(ui, &at, c, sure);
            } else {
                status_line(ui, MUTED(), &format!("Checking that {at} is the server it says it is..."));
                if button(ui, "Cancel").clicked() {
                    key_answer = Some(false);
                }
            }
        }
        if let Some(accept) = key_answer {
            self.answer_key(accept);
        }
        let mut answer = None; // SixM v0.5: Some(load the add-ons)
        if let Some(Live::Addons { job, ask, plan, .. }) = &mut self.live {
            match ask {
                Some(q) => {
                    let (at, what) = (format!("{}:{}", plan.host, plan.port), &q.what);
                    status_line(ui, WARN(), &format!("{at} has add-ons: {what}. The game reads them directly, so only load them if you trust this server."));
                    status_line(ui, MUTED(), &format!("Server key {}. The host can read the same one in the server's log.", sixm_assets::fingerprint(&q.key)));
                    ui.horizontal(|ui| {
                        if button(ui, "Load them").on_hover_text("Remembered for this server.").clicked() {
                            answer = Some(true);
                        }
                        if button(ui, "Join without add-ons").clicked() {
                            answer = Some(false);
                        }
                    });
                }
                None => {
                    status_line(ui, MUTED(), &job.line);
                    if button(ui, "Join without add-ons").clicked() {
                        answer = Some(false);
                    }
                }
            }
        }
        if let Some(load) = answer {
            self.answer_addons(load);
        }
        ui.add_space(6.0);
        let split = self.s.split.on;
        let split_problem = if split { self.s.split.problem(&self.s.name) } else { None };
        if let Some(p) = &split_problem {
            status_line(ui, WARN(), p);
        }
        let ready = ready && split_problem.is_none() && self.live.is_none();
        let steps = match planned {
            Ok((p, _)) if split => {
                let mut v: Vec<String> = p.steps.iter().take(p.steps.len().saturating_sub(1)).cloned().collect();
                if self.s.split.local_server && self.server.is_none() {
                    v.push(format!("Start a server on this PC (127.0.0.1:{})", self.s.hosting.port));
                }
                v.push(format!(
                    "Start game 1 (left, {}) as \"{}\", then game 2 (right, {}) as \"{}\" on a copy of the save, both connecting to {}:{}",
                    self.s.split.control1.label(),
                    self.s.name.trim(),
                    self.s.split.control2.label(),
                    self.s.split.name2_or(&self.s.name),
                    p.host,
                    p.port
                ));
                v.iter().enumerate().map(|(i, s)| format!("{}. {s}", i + 1)).collect::<Vec<_>>().join("\n")
            }
            Ok((p, _)) => p.steps.iter().enumerate().map(|(i, s)| format!("{}. {s}", i + 1)).collect::<Vec<_>>().join("\n"),
            Err(problems) => problems.iter().filter(|p| p.blocks).map(|p| format!("• {}", p.text)).collect::<Vec<_>>().join("\n"),
        };
        let mut clicked = false;
        let mut plain = false;
        let can_plain = !self.uses_host_launcher() && self.larp.is_larp() && self.larp.game_ok && self.live.is_none();
        ui.with_layout(Layout::right_to_left(Align::Max), |ui| {
            clicked = launch_button(ui, ready).clicked() && ready;
            ui.add_space(10.0);
            if !self.uses_host_launcher() { // SixM: no direct launch
                plain = sized_button(ui, "No mods", 120.0, can_plain, false)
                    .on_hover_text("Launch with no mods: plain larp, SixM not loaded, no server. Your normal save and settings.") // SixM: name
                    .clicked()
                    && can_plain;
            }
            ui.add_space(12.0);
            // The box takes what is left, and its text wraps.
            egui::Frame::NONE.fill(FIELD()).stroke(Stroke::new(1.0, EDGE())).corner_radius(CornerRadius::same(4)).inner_margin(Margin::symmetric(14, 10)).show(
                ui,
                |ui| {
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(64.0);
                        ui.add(egui::Label::new(RichText::new(steps).family(FontFamily::Monospace).size(13.5).color(SILVER())).wrap());
                    });
                },
            );
        });
        if plain {
            self.launch_plain();
        }
        if clicked {
            self.notes.clear();
            if let Ok((plan, _)) = planned {
                if split {
                    self.launch_split(req, plan);
                } else {
                    self.launch_join(req, plan);
                }
            }
        }
    }

    fn split_section(&mut self, ui: &mut Ui) {
        section(
            ui,
            "Split screen",
            "Two games side by side on this PC, each with its own controls: test multiplayer by yourself, or play with someone next to you.",
        );
        card(ui, |ui| {
            ui.horizontal(|ui| {
                if segment(ui, !self.s.split.on, "One game").clicked() {
                    self.s.split.on = false;
                }
                if segment(ui, self.s.split.on, "Split screen (two games)").clicked() {
                    self.s.split.on = true;
                }
            });
            if !self.s.split.on {
                return;
            }
            ui.add_space(12.0);
            let name2_hint = self.s.split.name2_or(&self.s.name);
            row(ui, "Player 2 name", "The right-hand game's player.", |ui| {
                field(ui, &mut self.s.split.name2, ui.available_width(), &name2_hint, false);
            });
            for (n, side) in [(1u8, "left"), (2, "right")] {
                let hint = if n == 1 { "Player 1 (your name above), on the left half of the screen." } else { "Player 2, on the right half." };
                row(ui, &format!("Game {n} ({side}) plays with"), hint, |ui| {
                    let c = if n == 1 { &mut self.s.split.control1 } else { &mut self.s.split.control2 };
                    egui::ComboBox::from_id_salt(("control", n)).width(ui.available_width() - 8.0).selected_text(text(c.label(), 15.0, INK())).show_ui(
                        ui,
                        |ui| {
                            for k in split::Control::ALL {
                                ui.selectable_value(c, k, k.label());
                            }
                        },
                    );
                });
            }
            row(ui, "Server", "A server on this PC needs nothing else. Or both games join the address under Server above.", |ui| {
                if segment(ui, self.s.split.local_server, "On this PC").clicked() {
                    self.s.split.local_server = true;
                }
                if segment(ui, !self.s.split.local_server, "The address above").clicked() {
                    self.s.split.local_server = false;
                }
            });
            for line in [
                "Controllers are numbered in the order Windows connected them: an Xbox controller's light shows its number (1 to 4).",
                "Mouse & keyboard goes to whichever game window you last clicked; a controller always drives its own game.",
                "Xbox-style (XInput) controllers only. A PlayStation controller works through Steam Input or DS4Windows.",
                "Game 2 plays on a fresh copy of your current save and settings (Larp\\data-p2), made at each launch. It starts once game 1 is in the world.",
            ] {
                ui.label(text(format!("•  {line}"), 13.5, MUTED()));
            }
            if let Some(Live::Split(run)) = &mut self.live {
                ui.add_space(8.0);
                let label = if run.waiting_for_second() { "Close game 1 (game 2 hasn't started)" } else { "Close both games" };
                if button(ui, label).clicked() {
                    run.stop();
                }
            }
        });
    }

    fn new_session(&self, mode: &str, host: &str, port: u16, names: Vec<String>) -> std::io::Result<PathBuf> {
        let meta = sessions::Meta {
            started: chrono::Utc::now().timestamp(),
            ended: None,
            host: host.to_string(),
            port,
            names,
            mode: mode.into(),
            console: self.s.console.label().into(),
            launcher: revived_launcher::VERSION.into(),
        };
        sessions::create(&meta, &join::stamp())
    }

    /// LAUNCH: the server's key is checked first (`crate::trust`); `poll_live` goes on from there.
    fn launch_join(&mut self, req: &join::JoinRequest, plan: &join::Plan) {
        self.start_key_check(req, plan, false);
    }

    /// Split screen, the same way. A server the launcher starts itself has nobody in between.
    fn launch_split(&mut self, req: &join::JoinRequest, plan: &join::Plan) {
        if self.s.split.local_server && !self.uses_host_launcher() {
            return self.launch_split_checked(req, plan);
        }
        self.start_key_check(req, plan, true);
    }

    fn start_key_check(&mut self, req: &join::JoinRequest, plan: &join::Plan, split: bool) {
        let target = trust::Target {
            host: plan.host.clone(),
            port: plan.port,
            relay: req.relay.clone(),
            listed: self.via().key,
            file: config::dir().join(trust::KNOWN_FILE),
        };
        match trust::Job::start(target.clone()) {
            Ok(job) => self.live = Some(Live::Key { job, target, ask: None, sure: false, split, req: Box::new(req.clone()), plan: Box::new(plan.clone()) }),
            Err(e) => self.notes.push((BAD(), format!("Couldn't check the server's key: {e}"))),
        }
    }

    /// The server's key was checked: on to the launch, or the player is asked.
    fn key_checked(&mut self, verdict: trust::Verdict, files: String) {
        use trust::Verdict;
        if let Some(Live::Key { plan, .. }) = &mut self.live {
            plan.files = files;
        }
        if let Verdict::Changed(c) = verdict {
            if let Some(Live::Key { ask, .. }) = &mut self.live {
                *ask = Some(c);
            }
            return;
        }
        let Some(Live::Key { split, req, plan, .. }) = self.live.take() else { return };
        match &verdict {
            Verdict::Unreadable(why) => return self.notes.push((BAD(), format!("Not joining: can't tell whether this is the server you joined before. {why}"))),
            Verdict::First { key, also } => {
                let also = also.as_ref().map(|a| format!(" It is the server you know as {a}.")).unwrap_or_default();
                self.notes.push((MUTED(), format!("First join. Server key {}: SixM warns you if it ever changes.{also}", trust::fingerprint(key))));
            }
            _ => {}
        }
        self.launch_with_key(&req, &plan, split, verdict.key());
    }

    fn launch_with_key(&mut self, req: &join::JoinRequest, plan: &join::Plan, split: bool, key: Option<[u8; 32]>) {
        let mut plan = plan.clone();
        if let Some(k) = key {
            plan.env.retain(|(name, _)| name != trust::KEY_SETTING);
            plan.env.push((trust::KEY_SETTING.into(), revived_proto::hex32(&k)));
        }
        if split {
            self.launch_split_checked(req, &plan);
        } else {
            self.launch_join_checked(req, &plan);
        }
    }

    /// The player accepted the server's new key, or didn't.
    fn answer_key(&mut self, accept: bool) {
        let Some(Live::Key { target, ask, split, req, plan, .. }) = self.live.take() else { return };
        let (true, Some(c)) = (accept, ask) else {
            return self.notes.push((MUTED(), "Not joined. Nothing about you was sent to the server.".into()));
        };
        match trust::accept(&target, c.now) {
            Ok(()) => self.launch_with_key(&req, &plan, split, Some(c.now)),
            Err(e) => self.notes.push((BAD(), format!("Couldn't remember the new key: {e}"))),
        }
    }

    /// One game through larp's own series-s.cmd, its log in a new session folder.
    fn launch_join_checked(&mut self, req: &join::JoinRequest, plan: &join::Plan) {
        // SixM v0.5: the server's add-ons go in place first, when the player wants them.
        if !self.s.addons {
            return self.launch_now(req, plan);
        }
        if larp::is_running() {
            return self.notes.push((BAD(), "Couldn't start: Close the game and its launcher first.".into()));
        }
        self.start_addons(req, plan, None);
    }

    /// SixM v0.5: gets the server's add-ons, or asks about them; `poll_live` goes on from there. `list`: the one the
    /// player just said yes to.
    fn start_addons(&mut self, req: &join::JoinRequest, plan: &join::Plan, list: Option<sixm_assets::Digest>) {
        use revived_launcher::addons;
        let source = addons::Source {
            root: req.larp_root.clone(),
            host: plan.host.clone(),
            port: plan.port,
            files: plan.files.clone(),
            cache_mib: plan.env.iter().find(|(k, _)| k == "REVIVED_ASSET_CACHE_MIB").and_then(|(_, v)| v.parse().ok()).filter(|m| (1..1 << 24).contains(m)),
            server_key: plan.env.iter().find(|(k, _)| k == trust::KEY_SETTING).and_then(|(_, v)| revived_proto::parse_hex32(v)),
            allowed: self.s.addon_keys.get(&addons::server_name(&plan.host, plan.port)).and_then(|k| sixm_assets::from_hex(k)),
            list,
        };
        match addons::Job::start(source) {
            Ok(job) => self.live = Some(Live::Addons { job, ask: None, req: Box::new(req.clone()), plan: Box::new(plan.clone()) }),
            Err(e) => {
                self.notes.push((WARN(), format!("Joining without add-ons: {e}")));
                self.launch_now(req, plan);
            }
        }
    }

    /// The player said whether to load this server's add-ons, or stopped waiting for them.
    fn answer_addons(&mut self, load: bool) {
        let Some(Live::Addons { job, ask, req, plan, .. }) = self.live.take() else { return };
        drop(job); // it puts nothing in place from here on
        if let (true, Some(q)) = (load, ask) {
            self.s.addon_keys.insert(revived_launcher::addons::server_name(&plan.host, plan.port), sixm_assets::hex(&q.key));
            self.start_addons(&req, &plan, Some(q.list));
        } else {
            self.launch_now(&req, &plan);
        }
    }

    fn launch_now(&mut self, req: &join::JoinRequest, plan: &join::Plan) {
        let dir = match self.new_session("join", &plan.host, plan.port, vec![req.name.trim().to_string()]) {
            Ok(d) => d,
            Err(e) => {
                self.take_addons_out();
                return self.notes.push((BAD(), format!("Couldn't make the session folder: {e}")));
            }
        };
        let mut plan = plan.clone();
        for (k, v) in plan.env.iter_mut() {
            match k.as_str() {
                "REVIVED_LOG" => *v = sessions::log_path(&dir, 1).to_string_lossy().into_owned(),
                "REVIVED_CLIENT_STATUS" => *v = sessions::status_path(&dir, 1).to_string_lossy().into_owned(),
                _ => {}
            }
        }
        match join::launch(req, &plan, &config::cache()) {
            Ok(notes) => {
                self.s.remember(&plan.host, plan.port);
                for n in notes {
                    self.notes.push((GOOD(), n));
                }
                self.live = Some(Live::Join { dir, seen: false, since: Instant::now() });
            }
            Err(e) => {
                self.take_addons_out();
                let _ = sessions::delete(&dir);
                self.notes.push((BAD(), format!("Couldn't start: {e}")));
            }
        }
    }

    /// Split screen: the server if asked for, then game 1, and game 2 once game 1 is in the world.
    fn launch_split_checked(&mut self, req: &join::JoinRequest, plan: &join::Plan) {
        if self.uses_host_launcher() { // SixM: stale host presets cannot start a second game
            self.s.split.on = false;
            return self.launch_join_checked(req, plan);
        }
        if self.s.split.local_server && self.server.is_none() {
            let Some(exe) = self.server_exe.clone() else {
                return self.notes.push((BAD(), "No server\\sixm-server.exe beside the launcher: can't start a local server.".into())); // SixM: name
            };
            let mut hs = self.s.hosting.clone();
            hs.bind = "127.0.0.1".into();
            match host::Server::start_split(&exe, &hs) { // a split-screen server stays on this PC
                Ok(srv) => {
                    self.server_lines.clear();
                    self.server = Some(srv);
                    self.server_bind = "127.0.0.1".into();
                    self.split_server = true;
                    self.server_note = Some((GOOD(), format!("Running on 127.0.0.1:{} for split screen (only this PC can join).", hs.port)));
                    self.notes.push((GOOD(), format!("Started a server on 127.0.0.1:{}", hs.port)));
                }
                Err(e) => return self.notes.push((BAD(), format!("Couldn't start the server: {e}"))),
            }
        }
        let notes = match join::prepare(req, plan, &config::cache()) {
            Ok(n) => n,
            Err(e) => return self.notes.push((BAD(), format!("Couldn't start: {e}"))),
        };
        let names = vec![req.name.trim().to_string(), self.s.split.name2_or(&req.name)];
        let dir = match self.new_session("split", &plan.host, plan.port, names) {
            Ok(d) => d,
            Err(e) => return self.notes.push((BAD(), format!("Couldn't make the session folder: {e}"))),
        };
        let games = split::games(&req.larp_root, self.s.console, &plan.env, &req.name, &self.s.split, &dir);
        match split::Running::start(&req.larp_root, &dir, games, self.s.split.layout) {
            Ok(run) => {
                for n in notes {
                    self.notes.push((GOOD(), n));
                }
                if !self.s.split.local_server {
                    self.s.remember(&plan.host, plan.port);
                }
                self.live = Some(Live::Split(run));
            }
            Err(e) => {
                let _ = sessions::delete(&dir);
                self.notes.push((BAD(), format!("Couldn't start game 1: {e}")));
            }
        }
    }

    /// "No mods": larp by itself (LARP_NO_MODS=1), the normal save and settings.
    fn launch_plain(&mut self) {
        self.notes.clear();
        let Some(root) = self.s.larp_root.clone() else {
            return;
        };
        if larp::is_running() {
            return self.notes.push((WARN(), "larp is already running: close it first.".into()));
        }
        match larp::start_plain(&root, self.s.console) {
            Ok(child) => {
                self.notes.push((GOOD(), format!("Started larp with no mods ({}). Its log: Larp\\logs\\play.log", self.s.console.label())));
                self.live = Some(Live::Plain(child));
            }
            Err(e) => self.notes.push((BAD(), format!("Couldn't start larp: {e}"))),
        }
    }

    /// SixM v0.5: the game closed: the server's add-ons don't stay for the next start.
    fn take_addons_out(&mut self) {
        // The folder may have been changed in Settings since they were put in.
        self.s.addons_in.retain(|r| revived_launcher::addons::in_place(r));
        let mut roots = self.s.addons_in.clone();
        roots.extend(self.s.larp_root.clone().filter(|r| !roots.contains(r) && revived_launcher::addons::in_place(r)));
        if roots.is_empty() || larp::is_running() {
            return;
        }
        for root in roots {
            match revived_launcher::addons::clear(&root) {
                Ok(_) => self.s.addons_in.retain(|r| *r != root),
                Err(e) => self.notes.push((WARN(), format!("Couldn't take the server's add-ons out: {e}"))),
            }
        }
    }

    /// About once a second while something runs: split screen's steps, and the end of a session.
    fn poll_live(&mut self) {
        if let Some(Live::Key { job, ask, .. }) = &mut self.live {
            let verdict = if ask.is_none() { job.poll() } else { None };
            if let Some((v, files)) = verdict {
                self.key_checked(v, files);
            }
            return;
        }
        if let Some(Live::Addons { job, ask, .. }) = &mut self.live { // SixM v0.5
            use revived_launcher::addons::Outcome;
            let outcome = if ask.is_none() { job.poll() } else { None };
            if let Some(Outcome::Ask(q)) = outcome {
                *ask = Some(q);
            } else if let Some(o) = outcome {
                if let Some(Live::Addons { mut req, plan, .. }) = self.live.take() {
                    match o {
                        Outcome::Ready(lines) => {
                            if !self.s.addons_in.contains(&req.larp_root) {
                                self.s.addons_in.push(req.larp_root.clone());
                            }
                            req.addons_ready = true;
                            self.notes.extend(lines.into_iter().enumerate().map(|(i, l)| (if i == 0 { GOOD() } else { WARN() }, l)));
                        }
                        Outcome::Without(why) => self.notes.push((MUTED(), why)),
                        Outcome::Ask(_) => {}
                    }
                    self.launch_now(&req, &plan);
                }
            }
            return;
        }
        let mut ended: Option<Option<PathBuf>> = None;
        match &mut self.live {
            Some(Live::Join { dir, seen, since }) => {
                let running = larp::is_running();
                if running {
                    *seen = true;
                } else if *seen || since.elapsed() > Duration::from_secs(600) {
                    ended = Some(Some(dir.clone()));
                }
            }
            Some(Live::Split(run)) => {
                let before = run.notes.len();
                let done = run.poll();
                for n in run.notes[before..].to_vec() {
                    self.notes.push((GOOD(), n));
                }
                if done {
                    ended = Some(Some(run.session.clone()));
                }
            }
            Some(Live::Plain(child)) => {
                if child.try_wait().ok().flatten().is_some() {
                    ended = Some(None);
                }
            }
            Some(Live::Key { .. } | Live::Addons { .. }) | None => {}
        }
        if let Some(dir) = ended {
            self.take_addons_out();
            let was_split = matches!(self.live, Some(Live::Split(_)));
            self.live = None;
            if was_split && self.split_server {
                if let Some(mut srv) = self.server.take() {
                    srv.stop();
                }
                self.split_server = false;
                self.server_note = Some((MUTED(), "Split screen's server stopped with its games.".into()));
            }
            if let Some(dir) = dir {
                if let Some(mut m) = sessions::read_meta(&dir) {
                    m.ended = Some(chrono::Utc::now().timestamp());
                    let _ = sessions::write_meta(&dir, &m);
                }
                self.notes.push((MUTED(), "The game closed. Its stats are on the Sessions page.".into()));
                self.sessions_at = None;
            } else {
                self.notes.push((MUTED(), "Game closed.".into()));
            }
        }
    }

    // ---------- Sessions ----------
    fn sessions_page(&mut self, ui: &mut Ui) {
        if self.sessions_at.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            self.sessions_at = Some(Instant::now());
            self.sessions = sessions::list();
            if let Some(o) = self.s.larp_root.as_deref().and_then(sessions::older) {
                self.sessions.push(o);
            }
        }
        self.page_frame(ui, |app, ui| app.sessions_body(ui));
    }

    fn sessions_body(&mut self, ui: &mut Ui) {
        title(ui, "Sessions");
        ui.label(text(
            "Every game you launch from here, newest first: how long it lasted, who was there, your ping, and what went out of sync. Read from the SixM logs, so a session still running shows what it has so far.", // SixM: name
            14.5,
            MUTED(),
        ));
        ui.add_space(6.0);
        if self.sessions.is_empty() {
            card(ui, |ui| {
                ui.label(text("No sessions yet. Press LAUNCH on Play; when the game closes its stats show up here.", 14.5, MUTED()));
            });
            return;
        }
        let list = self.sessions.clone();
        let mut delete = None;
        for sess in &list {
            let open = self.session_open == Some(sess.started());
            let live = matches!(&self.live, Some(Live::Join { dir, .. }) if Some(dir) == sess.dir.as_ref())
                || matches!(&self.live, Some(Live::Split(r)) if Some(&r.session) == sess.dir.as_ref());
            egui::Frame::NONE
                .fill(if open { CARD() } else { RAISED() })
                .stroke(Stroke::new(1.0, if open { ACCENT() } else { LINE() }))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let head = ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            let when_text = when(sess.started().max(0) as u64);
                            let mode = match sess.meta.mode.as_str() {
                                "split" => " · split screen",
                                _ => "",
                            };
                            let state = if live { "  · running now" } else { "" };
                            ui.label(strong(format!("{when_text}{mode}{state}"), 15.5, if live { NEON() } else { INK() }));
                            ui.label(text(session_line(sess), 13.5, MUTED()));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let r = ui.add(egui::Button::new(text(if open { "Hide" } else { "Details" }, 14.0, INK())).min_size(egui::vec2(84.0, 32.0)));
                            if r.clicked() {
                                self.session_open = if open { None } else { Some(sess.started()) };
                            }
                            if let Some(d) = &sess.dir {
                                if !live && self.delete_button(ui, d) {
                                    delete = Some(d.clone());
                                }
                            }
                        });
                    });
                    let _ = head;
                    if open {
                        ui.add_space(8.0);
                        for (i, g) in sess.games.iter().enumerate() {
                            if sess.games.len() > 1 {
                                ui.label(strong(format!("Game {} · {}", i + 1, g.name.clone().unwrap_or_default()), 15.0, ACCENT_TEXT()));
                            }
                            game_details(ui, g);
                            ui.add_space(6.0);
                        }
                        if sess.games.is_empty() {
                            ui.label(text("No SixM log for this session (the game may not have loaded the mod).", 14.0, WARN())); // SixM: name
                        }
                        if let Some(n) = &sess.note {
                            ui.label(text(n, 13.0, FAINT()));
                        }
                        if let Some(d) = &sess.dir {
                            if button(ui, "Open the session's folder").on_hover_text("Its logs, to send to the agents").clicked() {
                                open_folder(d);
                            }
                        }
                    }
                });
            ui.add_space(6.0);
        }
        if let Some(d) = delete {
            self.confirm = None;
            if let Err(e) = sessions::delete(&d) {
                self.notes.push((BAD(), format!("Couldn't delete it: {e}")));
            }
            self.sessions_at = None;
        }
    }

    // ---------- Saves ----------
    fn saves_page(&mut self, ui: &mut Ui) {
        self.page_frame(ui, |app, ui| app.saves_body(ui));
    }

    fn saves_body(&mut self, ui: &mut Ui) {
        title(ui, "Saves");
        ui.label(text(
            "The game keeps its own save slots (what its Load menu shows). Here you can back them all up, keep copies under names you choose, send them to a friend, or start from someone else's. Close the game first: it writes its saves while it runs.",
            14.5,
            MUTED(),
        ));
        for (c, n) in &self.save_notes {
            status_line(ui, *c, n);
        }
        let root = self.s.larp_root.clone();
        let has_current = !self.current.is_empty();

        // the game's own save slots
        section(
            ui,
            "In-game saves right now",
            "The save slots inside the game, as its Load menu lists them. LAUNCH plays with these unless you pick another save on Play.",
        );
        card(ui, |ui| {
            if !has_current {
                ui.label(text("No save yet (or the game host folder isn't set). The game makes one when you play.", 14.5, MUTED()));
            }
            for s in saves::story(&self.current) {
                slot_row(ui, s);
            }
            let rest: Vec<String> = self.current.iter().filter(|s| !s.is_story()).map(|s| s.slot_name()).collect();
            if !rest.is_empty() {
                ui.label(text(format!("Also part of this save: {} (not slots you load; they always come along).", rest.join(", ")), 13.0, FAINT()));
            }
            ui.add_space(10.0);
            ui.label(text("Every button below works on all of these at once, as one save.", 13.5, MUTED()));
            ui.add_space(4.0);
            action(ui, "Copies them into save-backups in your game host folder. Get them back with Restore under Backups below.", |ui| {
                if ui.add_enabled(has_current, egui::Button::new(text("Back up now", 14.5, INK())).min_size(egui::vec2(150.0, 34.0))).clicked() {
                    self.act(|app, root| {
                        saves::backup_now(root, &join::stamp()).map(|d| {
                            app.save_notes.push((GOOD(), format!("Backed up to {}", d.display())));
                        })
                    });
                }
            });
            action(ui, "Packs them into one .zip file to send a friend. They add it on their Saves page with \"Add save zip…\".", |ui| {
                if ui.add_enabled(has_current, egui::Button::new(text("Export as zip…", 14.5, INK())).min_size(egui::vec2(150.0, 34.0))).clicked() {
                    if let Some(r) = &root {
                        let title = saves::newest_story(&self.current).map(|s| s.label()).unwrap_or_else(|| "save".into());
                        self.export(&saves::larp_saves(r).join(saves::USER), &title);
                    }
                }
            });
            if let Some(r) = &root {
                action(ui, "Shows the game's save files in Explorer.", |ui| {
                    if ui.add(egui::Button::new(text("Open saves folder", 14.5, INK())).min_size(egui::vec2(150.0, 34.0))).clicked() {
                        open_folder(&saves::larp_saves(r));
                    }
                });
            }
            ui.add_space(10.0);
            ui.label(strong("Keep a copy as a SixM slot", 15.0, INK())); // SixM: name
            ui.label(text(
                "Copies all the in-game saves above under a name you choose (say, before a mission), so you can come back to exactly this point later. The copies are listed under SixM save slots.", // SixM: name
                13.5,
                MUTED(),
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                field(ui, &mut self.slot_name, 260.0, "Name, e.g. Boat free roam", false);
                let ok = has_current && !self.slot_name.trim().is_empty();
                if ui.add_enabled(ok, egui::Button::new(text("Save to slot", 14.5, INK())).min_size(egui::vec2(0.0, 34.0))).clicked() {
                    let name = self.slot_name.clone();
                    let replace = self.confirm.as_deref() == Some(Path::new(&name));
                    self.act(|app, root| match saves::store_slot(root, &config::slots_dir(), &name, replace) {
                        Ok(d) => {
                            app.save_notes.push((GOOD(), format!("Saved as slot \"{}\"", d.file_name().unwrap_or_default().to_string_lossy())));
                            app.slot_name.clear();
                            app.confirm = None;
                            Ok(())
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                            app.save_notes.push((WARN(), format!("{e}. Click Save to slot again to replace it.")));
                            app.confirm = Some(PathBuf::from(&name));
                            Ok(())
                        }
                        Err(e) => Err(e),
                    });
                }
            });
        });

        // slots
        section(ui, "SixM save slots", "Copies you named, each holding every in-game save from that moment (kept in %APPDATA%\\SixM\\slots). Load now swaps it into the game; Next launch does that when you press LAUNCH."); // SixM: name
        let slots = self.slots.clone();
        card(ui, |ui| {
            if slots.is_empty() {
                ui.label(text("None yet. Use \"Keep a copy as a SixM slot\" above.", 14.5, MUTED())); // SixM: name
            }
            for x in &slots {
                let next = self.s.save.as_ref() == Some(&x.dir);
                stored_row(
                    ui,
                    next,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.label(strong(&x.name, 15.5, INK()));
                            ui.label(text(format!("Latest: {} · kept {}", x.title(), when(x.modified)), 13.0, MUTED()));
                        });
                    },
                    |ui| {
                        if self.delete_button(ui, &x.dir) {
                            let dir = x.dir.clone();
                            self.act_any(|app| {
                                saves::delete_stored(&config::slots_dir(), &dir).map(|_| {
                                    app.save_notes.push((MUTED(), "Slot deleted.".into()));
                                })
                            });
                        }
                        match &mut self.renaming {
                            Some((dir, name)) if *dir == x.dir => {
                                if button(ui, "Cancel").clicked() {
                                    self.renaming = None;
                                } else if button(ui, "OK").clicked() {
                                    let (dir, name) = (dir.clone(), name.clone());
                                    self.renaming = None;
                                    self.act_any(|app| {
                                        saves::rename_slot(&dir, &name).map(|new| {
                                            if app.s.save.as_ref() == Some(&dir) {
                                                app.s.save = Some(new);
                                            }
                                        })
                                    });
                                } else {
                                    field(ui, name, 180.0, "New name", false);
                                }
                            }
                            _ => {
                                if button(ui, "Rename").on_hover_text("Change this slot's name").clicked() {
                                    self.renaming = Some((x.dir.clone(), x.name.clone()));
                                }
                            }
                        }
                        if button(ui, "Export…").on_hover_text("Save this slot as a .zip to send a friend").clicked() {
                            self.export(&x.user(), &x.name.clone());
                        }
                        if !next && button(ui, "Next launch").on_hover_text("Start from this slot when you press LAUNCH").clicked() {
                            self.s.save = Some(x.dir.clone());
                        }
                        if button(ui, "Load now").on_hover_text("Put it in the game now (your current save is backed up first)").clicked() {
                            let dir = x.dir.clone();
                            let name = x.name.clone();
                            self.act(|app, root| {
                                join::use_save(root, &dir, &config::cache()).map(|b| {
                                    app.save_notes.push((GOOD(), format!("Loaded slot \"{name}\"{}", backed_up(&b))));
                                })
                            });
                        }
                    },
                );
            }
        });

        // backups
        section(ui, "Backups", "Made automatically every time the launcher swaps the game's save (and with Back up now), so nothing is ever lost. In save-backups in your game host folder, newest first.");
        let backups = self.backups.clone();
        card(ui, |ui| {
            if backups.is_empty() {
                ui.label(text("No backups yet.", 14.5, MUTED()));
            }
            for b in &backups {
                stored_row(
                    ui,
                    false,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.label(strong(backup_time(&b.name), 15.0, INK()));
                            ui.label(text(format!("Latest: {}", b.title()), 13.0, MUTED()));
                        });
                    },
                    |ui| {
                        if self.delete_button(ui, &b.dir) {
                            let (dir, root) = (b.dir.clone(), root.clone());
                            self.act_any(|app| {
                                let root = root.ok_or_else(|| std::io::Error::other("no game host folder"))?;
                                saves::delete_stored(&saves::backups_dir(&root), &dir).map(|_| app.save_notes.push((MUTED(), "Backup deleted.".into())))
                            });
                        }
                        if button(ui, "Export…").on_hover_text("Save this backup as a .zip to send a friend").clicked() {
                            self.export(&b.user(), &format!("backup {}", b.name));
                        }
                        if button(ui, "Restore").on_hover_text("Put this backup in the game (your current save is backed up first)").clicked() {
                            let dir = b.dir.clone();
                            let when = backup_time(&b.name);
                            self.act(|app, root| {
                                join::use_save(root, &dir, &config::cache()).map(|nb| {
                                    app.save_notes.push((GOOD(), format!("Restored the backup from {when}{}", backed_up(&nb))));
                                })
                            });
                        }
                    },
                );
            }
            if let Some(r) = &root {
                if saves::backups_dir(r).is_dir() && button(ui, "Open backups folder").clicked() {
                    open_folder(&saves::backups_dir(r));
                }
            }
        });

        // elsewhere
        section(ui, "Saves from elsewhere", "Folders or .zip files holding 0009000000000001 (a friend's export, a free-roam save). Pick one on Play, or here.");
        let mut remove = None;
        let mut use_it = None;
        card(ui, |ui| {
            if self.entries.is_empty() {
                ui.label(text("None yet. Add a save folder or zip below.", 14.5, MUTED()));
            }
            for (i, e) in self.entries.iter().enumerate() {
                let chosen = self.s.save.as_ref() == Some(&e.path);
                stored_row(
                    ui,
                    chosen,
                    |ui| {
                        ui.vertical(|ui| match &e.opened {
                            Ok(s) => {
                                let head = saves::newest_story(&s.slots).map(|x| x.label()).unwrap_or_else(|| "Save".into());
                                ui.label(strong(head, 15.5, INK()));
                                let kind = if s.is_zip() { "zip" } else { "folder" };
                                let n = saves::story(&s.slots).len();
                                ui.label(text(format!("{n} in-game save{} · {kind} · {}", if n == 1 { "" } else { "s" }, path_text(&e.path)), 13.0, MUTED()));
                            }
                            Err(err) => {
                                ui.label(strong(path_text(&e.path), 15.0, SILVER()));
                                ui.label(text(err, 13.0, WARN()));
                            }
                        });
                    },
                    |ui| {
                        if e.added && button(ui, "Remove").clicked() {
                            remove = Some(i);
                        }
                        if e.opened.is_ok() && !chosen && button(ui, "Next launch").clicked() {
                            use_it = Some(e.path.clone());
                        }
                    },
                );
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if button(ui, "Add save folder…").clicked() {
                    if let Some(p) = pick_folder("The folder holding 0009000000000001") {
                        self.s.library.retain(|q| *q != p);
                        self.s.library.insert(0, p);
                        self.reload_saves();
                    }
                }
                if button(ui, "Add save zip…").clicked() {
                    if let Some(p) = pick_zip() {
                        self.s.library.retain(|q| *q != p);
                        self.s.library.insert(0, p);
                        self.reload_saves();
                    }
                }
            });
        });
        if let Some(i) = remove {
            let p = self.entries[i].path.clone();
            self.s.library.retain(|q| *q != p);
            if self.s.save.as_ref() == Some(&p) {
                self.s.save = None;
            }
            self.reload_saves();
        }
        if let Some(p) = use_it {
            self.s.save = Some(p);
        }
    }

    /// Runs a save action that needs the VODKA folder and larp closed; reports errors; refreshes the lists.
    fn act(&mut self, f: impl FnOnce(&mut Self, &Path) -> std::io::Result<()>) {
        self.save_notes.clear();
        let Some(root) = self.s.larp_root.clone() else {
            self.save_notes.push((WARN(), "Choose your game host folder first (Settings > Game).".into()));
            return;
        };
        if larp::is_running() {
            self.save_notes.push((WARN(), "Close the game and its launcher first (the game writes its save).".into()));
            return;
        }
        if let Err(e) = f(self, &root) {
            self.save_notes.push((BAD(), e.to_string()));
        }
        self.refresh_saves();
    }

    /// The same for actions that don't touch larp's own save (slots, deletes).
    fn act_any(&mut self, f: impl FnOnce(&mut Self) -> std::io::Result<()>) {
        self.save_notes.clear();
        if let Err(e) = f(self) {
            self.save_notes.push((BAD(), e.to_string()));
        }
        self.confirm = None;
        self.refresh_saves();
    }

    /// "Delete", then "Delete? Click again" in red: true on the second click.
    fn delete_button(&mut self, ui: &mut Ui, dir: &Path) -> bool {
        let armed = self.confirm.as_deref() == Some(dir);
        let label = if armed { text("Really delete?", 14.5, BAD()) } else { text("Delete", 14.5, SILVER()) };
        if ui.add(egui::Button::new(label).min_size(egui::vec2(0.0, 34.0))).on_hover_text("Deletes it for good (asks once more)").clicked() {
            if armed {
                return true;
            }
            self.confirm = Some(dir.to_path_buf());
        }
        false
    }

    /// Zips a save; asks where (Windows), else writes to the exports folder. Shows the file.
    fn export(&mut self, user: &Path, title: &str) {
        self.save_notes.clear();
        let base: String = saves::slot_folder_name(title).unwrap_or_else(|_| "save".into());
        let name = format!("SixM save - {base} - {}.zip", join::stamp()); // SixM: name
        #[cfg(windows)]
        let out = rfd::FileDialog::new().set_title("Export the save").set_file_name(&name).add_filter("ZIP", &["zip"]).save_file();
        #[cfg(not(windows))]
        let out = Some(config::exports_dir().join(&name));
        let Some(out) = out else { return };
        match saves::export_zip(user, &out) {
            Ok(()) => {
                self.save_notes.push((GOOD(), format!("Exported to {}. Send it to a friend: they add it with \"Add save zip…\".", out.display())));
                #[cfg(windows)]
                {
                    let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", out.display())).spawn();
                }
            }
            Err(e) => self.save_notes.push((BAD(), format!("Couldn't export: {e}"))),
        }
    }

    // ---------- Larp ----------
    fn larp_page(&mut self, ui: &mut Ui) {
        self.page_frame(ui, |app, ui| app.larp_body(ui));
    }

    // SixM: legacy direct-launch modes require larp scripts.
    fn uses_host_launcher(&self) -> bool {
        self.s.larp_root.as_deref().is_some_and(larp::uses_launcher)
    }

    /// SixM: larp has no window of its own to set these in: the console it pretends to be and the game's folder.
    fn larp_game(&mut self, ui: &mut Ui) {
        status_line(ui, GOOD(), "larp found");
        match &self.larp.game_dir {
            Some(d) if self.larp.game_ok => status_line(ui, GOOD(), &format!("Game: {}", path_text(d))),
            Some(d) => status_line(ui, WARN(), &format!("No {} in {}", larp::GAME_EXE, path_text(d))),
            None => status_line(ui, WARN(), "larp doesn't know where your game is yet."),
        }
        if button(ui, "Choose game folder").clicked() {
            if let (Some(p), Some(root)) = (pick_folder("Your game folder"), self.s.larp_root.clone()) {
                let game = larp::game_folder_of(&p);
                if !game.join(larp::GAME_EXE).is_file() {
                    self.notes.push((WARN(), format!("No {} in {}", larp::GAME_EXE, path_text(&game))));
                } else if let Err(e) = larp::write_game_dir(&root, &game) {
                    self.notes.push((BAD(), format!("Couldn't save the game folder: {e}")));
                }
                self.last = Instant::now() - Duration::from_secs(10);
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            for (c, there) in [(larp::Console::SeriesS, self.larp.has_series_s), (larp::Console::SeriesX, self.larp.has_series_x)] {
                ui.add_enabled_ui(there, |ui| {
                    if segment(ui, self.s.console == c, c.label()).on_hover_text(c.hint()).clicked() {
                        self.s.console = c;
                    }
                });
            }
        });
    }

    fn larp_body(&mut self, ui: &mut Ui) {
        title(ui, "Game");
        section(ui, "Game host folder", "Select the folder containing vodka-launcher.exe, LarpMoreBetter's larp-launcher.exe or larp's series-s.cmd.");
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let mut shown = self.s.larp_root.as_deref().map(path_text).unwrap_or_default();
                let r = ui.add(
                    egui::TextEdit::singleline(&mut shown)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(ui.available_width() - 260.0)
                        .margin(Margin::symmetric(10, 8))
                        .hint_text("game host folder"),
                );
                if r.changed() {
                    self.s.larp_root = (!shown.trim().is_empty()).then(|| larp::root_of(Path::new(shown.trim())));
                    self.last = Instant::now() - Duration::from_secs(10);
                }
                if button(ui, "Browse…").clicked() {
                    if let Some(p) = pick_folder("Your game host folder") {
                        self.s.larp_root = Some(larp::root_of(&p));
                        self.last = Instant::now() - Duration::from_secs(10);
                    }
                }
                if button(ui, "Find it").clicked() {
                    match larp::find() {
                        Some(p) => self.s.larp_root = Some(p),
                        None => self.notes.push((WARN(), "Could not find a game host. Use Browse to select its folder.".into())),
                    }
                    self.last = Instant::now() - Duration::from_secs(10);
                }
            });
            ui.add_space(8.0);

            if self.s.larp_root.as_deref().is_some_and(larp::is_lmb) {
                if self.larp.game_ok {
                    status_line(ui, GOOD(), "LarpMoreBetter found. SixM uses the console profile in lmb.toml.");
                } else {
                    status_line(ui, WARN(), "Choose the game folder in LarpMoreBetter and close its launcher before joining.");
                }
            } else if self.uses_host_launcher() {
                status_line(ui, GOOD(), "VODKA found. Set your game folder and console profile in VODKA, then close it before joining.");
            } else if self.larp.is_larp() {
                self.larp_game(ui);
            } else {
                status_line(ui, WARN(), "Select a VODKA, LarpMoreBetter or larp installation.");
            }
            if self.larp.is_larp() {
                ui.add_space(8.0);
                if button(ui, "Create diagnostic ZIP on Desktop").clicked() {
                    if let Some(root) = self.s.larp_root.as_deref() {
                        self.notes = match revived_launcher::vodka::export_logs(&self.release, root) {
                            Ok(()) => vec![(GOOD(), "Saved diagnostic counts and timings to your Desktop. Review the ZIP before sharing.".into())],
                            Err(e) => vec![(BAD(), format!("Log export failed. {e}"))],
                        };
                    }
                }
            }
        });
        // SixM v0.5: off by default; the player decides whether to load servers' content.
        section(ui, "Server add-ons", "Some servers have their own vehicles, maps and clothing. They load when the game starts and go away when it closes.");
        card(ui, |ui| {
            use revived_launcher::addons;
            ui.checkbox(&mut self.s.addons, text("Load servers' add-ons", 14.5, INK()));
            ui.label(text("The launcher asks before it loads a server's add-ons for the first time.", 13.5, MUTED()));
            if self.s.addons {
                let (c, line) = match self.addon_loader {
                    Some(addons::Loader::Ready) => (GOOD(), format!("Mod loader found: mods\\{}", addons::LOADER_DLL)),
                    Some(addons::Loader::TooOld) => (WARN(), format!("mods\\{} is too old: get 0.2.5 or newer", addons::LOADER_DLL)),
                    _ => (WARN(), format!("Add-ons need {} in {}'s mods folder. SixM doesn't include it.", addons::LOADER_DLL, larp::host_name(self.s.larp_root.as_deref()))),
                };
                status_line(ui, c, &line);
                if c != GOOD() && button(ui, "Get the mod loader").clicked() {
                    open_url(addons::LOADER_URL);
                }
                let n = self.s.addon_keys.len();
                if n > 0 && button(ui, &format!("Forget {n} allowed server{}", if n == 1 { "" } else { "s" })).clicked() {
                    self.s.addon_keys.clear();
                }
            }
        });
        // SixM (protocol 27)
        section(ui, "Known servers", "SixM remembers each server's key on your first join and warns you if it changes, so nobody can pose as it.");
        card(ui, |ui| {
            let file = config::dir().join(trust::KNOWN_FILE);
            match revived_net::known::KnownServers::load(&file) {
                Ok(k) if k.is_empty() => return drop(ui.label(text("None yet.", 14.5, INK()))),
                Ok(k) => drop(ui.label(text(format!("{} server{} remembered.", k.len(), if k.len() == 1 { "" } else { "s" }), 14.5, INK()))),
                Err(e) => status_line(ui, BAD(), &e.to_string()),
            }
            if button(ui, "Forget them all").on_hover_text("SixM can't tell you if a key changed before the next join.").clicked() {
                if let Err(e) = revived_net::known::KnownServers::forget_all(&file) {
                    self.notes.push((BAD(), format!("Couldn't forget them: {e}")));
                }
            }
        });
        section(ui, "SixM files", "From the unzipped SixM release the launcher came in."); // SixM: name
        card(ui, |ui| {
            let f = |p: &Option<PathBuf>| p.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            match f(&self.dll) {
                Some(n) => status_line(ui, GOOD(), &format!("Client: mods\\{n}")),
                None => status_line(ui, BAD(), "Client DLL missing (mods\\sixm-*.dll)"), // SixM: name
            }
            match f(&self.server_exe) {
                Some(n) => status_line(ui, GOOD(), &format!("Server: server\\{n}")),
                None => status_line(ui, WARN(), "server\\sixm-server.exe missing (only the host needs it)"), // SixM: name
            }
            status_line(
                ui,
                if self.presets.is_some() { GOOD() } else { WARN() },
                if self.presets.is_some() {
                    "Places for the F8 teleport menu: presets\\locations.tsv"
                } else {
                    "presets\\locations.tsv missing (the F8 menu's place list stays empty)"
                },
            );
            ui.label(text(format!("Release folder: {}", path_text(&self.release)), 13.0, FAINT()));
        });
        for (c, n) in &self.notes {
            status_line(ui, *c, n);
        }
    }
}

/// A stored save's row: info on the left, buttons from the right.
fn stored_row(ui: &mut Ui, highlighted: bool, info: impl FnOnce(&mut Ui), buttons: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE
        .fill(if highlighted { SELECTION() } else { RAISED() })
        .stroke(Stroke::new(1.0, if highlighted { ACCENT() } else { LINE() }))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                info(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if highlighted {
                        ui.label(text("Next launch starts here", 13.5, ACCENT_TEXT()));
                    }
                    buttons(ui);
                });
            });
        });
    ui.add_space(4.0);
}

/// A time from seconds since 1970, local: "Dec 8, 10:05".
fn when(secs: u64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(secs as i64, 0) {
        chrono::LocalResult::Single(t) if secs > 0 => t.format("%b %-d, %H:%M").to_string(),
        _ => "unknown time".into(),
    }
}

/// A backup folder's name (yyyyMMdd-HHmmss, maybe with " (2)") as "Dec 8 2026, 10:05:00".
fn backup_time(name: &str) -> String {
    let stem = name.split(' ').next().unwrap_or(name);
    chrono::NaiveDateTime::parse_from_str(stem, "%Y%m%d-%H%M%S").map(|t| t.format("%b %-d %Y, %H:%M:%S").to_string()).unwrap_or_else(|_| name.to_string())
}

fn backed_up(b: &Option<PathBuf>) -> String {
    b.as_ref().map(|d| format!(" (the save it replaced is in {})", d.display())).unwrap_or_default()
}

/// One in-game save: which slot, the mission the game named it after, when it was saved.
fn slot_row(ui: &mut Ui, s: &saves::Slot) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(120.0, 22.0), Sense::hover());
        let color = if s.kind() == saves::Kind::Autosave { ACCENT_TEXT() } else { SILVER() };
        ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, s.slot_name(), FontId::proportional(14.0), color);
        ui.label(strong(s.label(), 15.0, INK()));
        ui.label(text(format!("· saved {}", when(s.modified)), 13.5, MUTED()));
    });
}

/// "36 min · 2 players · ping 2.1 ms · 57 sync problems · no errors" for a session's row.
fn session_line(s: &sessions::Session) -> String {
    let mut parts = vec![duration(s.seconds())];
    let players = s.games.iter().map(|g| g.players_max).max().unwrap_or(0);
    if players > 0 {
        parts.push(format!("{players} player{}", if players == 1 { "" } else { "s" }));
    }
    if let Some(p) = s.games.first().and_then(|g| g.ping_avg) {
        parts.push(format!("ping {p:.1} ms"));
    }
    let sync: u64 = s.games.iter().map(|g| g.sync.iter().filter(|c| c.of.is_none()).map(|c| c.n).sum::<u64>()).sum();
    parts.push(format!("{sync} sync problem{}", if sync == 1 { "" } else { "s" }));
    let errors: u32 = s.games.iter().map(|g| g.error_count).sum();
    parts.push(if errors == 0 { "no errors".into() } else { format!("{errors} error{}", if errors == 1 { "" } else { "s" }) });
    let server = s.games.first().and_then(|g| g.server.clone()).unwrap_or_else(|| format!("{}:{}", s.meta.host, s.meta.port));
    if !server.trim_matches(':').is_empty() && server != ":0" {
        parts.push(server);
    }
    parts.join("  ·  ")
}

fn duration(secs: f64) -> String {
    let m = (secs / 60.0).round() as u64;
    match m {
        0 => format!("{:.0} s", secs.max(0.0)),
        1..=59 => format!("{m} min"),
        _ => format!("{} h {} min", m / 60, m % 60),
    }
}

/// One game's numbers in a session's details.
fn game_details(ui: &mut Ui, g: &sessions::Stats) {
    let kv = |ui: &mut Ui, k: &str, v: String| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(190.0, 20.0), Sense::hover());
            ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, k, FontId::proportional(14.0), MUTED());
            ui.label(text(v, 14.5, INK()));
        });
    };
    let lasted = match g.joined_seconds() {
        Some(j) => format!("{} (in the session {})", duration(g.seconds), duration(j)),
        None => format!("{} (never joined)", duration(g.seconds)),
    };
    kv(ui, "Lasted", lasted);
    if let Some(observed) = g.world_observed {
        kv(ui, "Game world", if observed { "Entered" } else { "No entry recorded" }.into());
    }
    if let Some(reason) = &g.bodies_disabled {
        kv(ui, "Remote bodies", format!("Disabled ({reason})"));
    }
    let others: Vec<String> = g.others.iter().cloned().collect();
    kv(
        ui,
        "Players",
        if g.players_max == 0 {
            "-".into()
        } else if others.is_empty() {
            format!("{} at most (only you)", g.players_max)
        } else {
            format!("{} at most · with {}", g.players_max, others.join(", "))
        },
    );
    kv(
        ui,
        "Ping",
        match (g.ping_min, g.ping_avg, g.ping_max) {
            (Some(lo), Some(avg), Some(hi)) => {
                format!("average {avg:.1} ms · lowest {lo:.1} ms · highest {hi:.1} ms ({} readings, one every 5 s)", g.ping_samples)
            }
            _ => "no readings (not joined long enough)".into(),
        },
    );
    if let Some(v) = &g.version {
        kv(ui, "SixM build", v.clone()); // SixM: name
    }
    if let Some(r) = &g.refused {
        kv(ui, "Refused", r.clone());
    }
    if let Some(reason) = &g.disconnect {
        kv(ui, "Last disconnect", reason.clone());
    }
    ui.add_space(4.0);
    ui.label(strong("Out of sync", 14.5, INK()));
    for c in &g.sync {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(190.0, 20.0), Sense::hover());
            ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, c.what, FontId::proportional(14.0), MUTED());
            let n = match c.of {
                Some(of) if of > 0 => {
                    format!("{} of {} ({:.1}%)", c.n, of, c.n as f64 * 100.0 / of as f64)
                }
                _ => c.n.to_string(),
            };
            ui.label(text(n, 14.5, if c.n == 0 { GOOD() } else { INK() }));
            ui.add(egui::Label::new(text(c.means, 13.0, FAINT())).wrap());
        });
    }
    ui.add_space(4.0);
    ui.label(strong(
        if g.error_count == 0 { "Errors: none".to_string() } else { format!("Errors: {}", g.error_count) },
        14.5,
        if g.error_count == 0 { GOOD() } else { WARN() },
    ));
    for e in &g.errors {
        ui.label(RichText::new(e).family(FontFamily::Monospace).size(12.5).color(SILVER()));
    }
}

/// A button with a short explanation of what it does beside it.
fn action(ui: &mut Ui, what: &str, button: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(160.0, 36.0), Layout::left_to_right(Align::Center), button);
        ui.add(egui::Label::new(text(what, 13.5, MUTED())).wrap());
    });
    ui.add_space(2.0);
}

/// The big neon LAUNCH button: filled purple with a soft glow.
fn launch_button(ui: &mut Ui, enabled: bool) -> egui::Response {
    big_button(ui, "LAUNCH", enabled, true)
}

fn big_button(ui: &mut Ui, label: &str, enabled: bool, primary: bool) -> egui::Response {
    sized_button(ui, label, 210.0, enabled, primary)
}

fn sized_button(ui: &mut Ui, label: &str, width: f32, enabled: bool, primary: bool) -> egui::Response {
    sized_button_h(ui, label, width, 58.0, enabled, primary)
}

/// `sized_button` at another height; under 50 px it has no glow and a smaller label.
fn sized_button_h(ui: &mut Ui, label: &str, width: f32, height: f32, enabled: bool, primary: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let hovered = enabled && resp.hovered();
    if primary && enabled && height >= 50.0 {
        for (grow, alpha) in [(10.0, 0.05), (6.0, 0.09), (3.0, 0.16)] {
            p.rect_filled(rect.expand(grow), CornerRadius::same(10), NEON().gamma_multiply(if hovered { alpha * 1.6 } else { alpha }));
        }
    }
    let sunset = primary && enabled && revived_launcher::theme::current_name() == "sixm";
    let fill = match (primary, enabled, hovered) {
        _ if sunset && hovered => Color32::from_rgb(255, 147, 95),
        _ if sunset => ACCENT(),
        (true, true, true) => FILL_HOVER(),
        (true, true, false) => FILL(),
        (true, false, _) => FILL().gamma_multiply(0.45),
        (false, _, true) => HOVER(),
        (false, _, false) => RAISED(),
    };
    p.rect_filled(rect, CornerRadius::same(6), fill);
    p.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0, if primary { ACCENT() } else { EDGE() }), StrokeKind::Inside);
    let color = if sunset { Color32::from_rgb(28, 16, 22) } else if enabled { Color32::WHITE } else { FAINT() };
    let size = if height < 50.0 { 15.0 } else if width < 180.0 { 16.0 } else { 19.0 };
    p.text(rect.center(), Align2::CENTER_CENTER, label, FontId::new(size, bold()), color);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}
