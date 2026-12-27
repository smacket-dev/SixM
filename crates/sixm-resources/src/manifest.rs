//! Turns parsed directives into a checked [`Manifest`].

use crate::diag::Diagnostic;
use crate::parser::{parse_directives, Directive, Value};

/// `fx_version` values from FiveM's manifest reference. Each one includes the previous.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FxVersion {
    Adamant,
    Bodacious,
    Cerulean,
}

impl FxVersion {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "adamant" => Some(Self::Adamant),
            "bodacious" => Some(Self::Bodacious),
            "cerulean" => Some(Self::Cerulean),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Adamant => "adamant",
            Self::Bodacious => "bodacious",
            Self::Cerulean => "cerulean",
        }
    }
}

/// `game` values SixM accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Game {
    /// Runs on any game and uses only shared framework APIs, as in FiveM.
    Common,
    /// GTA VI, the game SixM runs on.
    Gta6,
}

impl Game {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Common => "common",
            Self::Gta6 => "gta6",
        }
    }
}

/// Which side a script runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScriptKind {
    Client,
    Server,
    Shared,
}

/// A file or glob pattern from a manifest, with the line that declared it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSpec {
    /// Pattern with `\` normalised to `/`.
    pub pattern: String,
    pub line: u32,
}

/// The `ui_page` directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiPage {
    /// A file in the resource. It must also be listed by `file` or `files`.
    File(PathSpec),
    /// An absolute `http://` or `https://` URL.
    Url(String),
}

/// One metadata value, readable later the way FiveM's `GET_RESOURCE_METADATA` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataEntry {
    pub key: String,
    pub value: String,
}

/// A parsed and checked `fxmanifest.lua`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Manifest {
    pub fx_version: Option<FxVersion>,
    pub games: Vec<Game>,
    pub author: Option<String>,
    pub description: Option<String>,
    pub version: Option<String>,
    pub client_scripts: Vec<PathSpec>,
    pub server_scripts: Vec<PathSpec>,
    pub shared_scripts: Vec<PathSpec>,
    pub files: Vec<PathSpec>,
    pub ui_page: Option<UiPage>,
    /// SixM v0.5: the `loadscreen` page, shown while the player joins (the same forms as `ui_page`).
    pub loadscreen: Option<UiPage>,
    /// SixM v0.5: `loadscreen_manual_shutdown 'yes'`: the loading screen stays until a client script calls
    /// `ShutdownLoadingScreenNui`.
    pub loadscreen_manual_shutdown: bool,
    pub dependencies: Vec<String>,
    /// Every directive's values in source order, with plural keys stored under their
    /// singular name (`client_scripts` becomes `client_script`). Table arguments of custom
    /// keys are stored as JSON under `<key>_extra`.
    pub metadata: std::sync::Arc<[MetadataEntry]>,
}

impl Manifest {
    /// SixM v0.4: the global functions of this side's scripts that other resources may call: `export` lines for client
    /// scripts, `server_export` lines for server ones.
    pub fn exports(&self, kind: ScriptKind) -> Vec<&str> {
        let key = match kind {
            ScriptKind::Client => "export",
            ScriptKind::Server => "server_export",
            ScriptKind::Shared => return Vec::new(),
        };
        self.metadata(key).collect()
    }

    /// Metadata values for `key`, in order.
    pub fn metadata<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.metadata.iter().filter(move |e| e.key == key).map(|e| e.value.as_str())
    }

    pub fn scripts(&self, kind: ScriptKind) -> &[PathSpec] {
        match kind {
            ScriptKind::Client => &self.client_scripts,
            ScriptKind::Server => &self.server_scripts,
            ScriptKind::Shared => &self.shared_scripts,
        }
    }
}

/// Most names one resource's `export` or `server_export` lines may list, and the longest one in bytes. The client's
/// list travels to players (`revived_proto::resource::FileList`), which has the same limits.
pub const MAX_EXPORTS: usize = 256;
pub const MAX_EXPORT_NAME: usize = 128;

/// FiveM directives SixM recognises but does not support yet, with the reason given to
/// resource authors. They are refused rather than stored as custom metadata so that a
/// resource never starts with behaviour silently missing.
const UNSUPPORTED: &[(&str, &str)] = &[
    ("provide", "resource aliasing is not supported yet"),
    ("data_file", "the game can't add data files (docs/sixm/addons.md); files in stream/ need no data_file"),
    ("data_files", "the game can't add data files (docs/sixm/addons.md); files in stream/ need no data_file"),
    ("replace_level_meta", "level metadata replacement is not supported"),
    ("before_level_meta", "level metadata is not supported (deprecated in FiveM)"),
    ("after_level_meta", "level metadata is not supported (deprecated in FiveM)"),
    ("server_only", "server-only resources are not supported yet; nothing is sent to clients yet anyway"),
    ("escrow_ignore", "asset escrow does not exist in SixM"),
    ("node_version", "the JavaScript runtime has no selectable versions yet"),
    ("clr_disable_task_scheduler", "SixM's C# runtime always runs continuations on its own script thread"),
    ("convar_category", "convar categories are not supported yet"),
    ("resource_manifest_version", "use fxmanifest.lua with fx_version instead (deprecated in FiveM)"),
];

/// Whether `pattern` names one script of another resource, `@resource/file.lua`.
fn borrowed_script(pattern: &str) -> bool {
    let Some((resource, file)) = pattern.strip_prefix('@').and_then(|p| p.split_once('/')) else { return false };
    let lower = file.to_ascii_lowercase();
    !resource.is_empty() && crate::files::clean_path(file).is_ok_and(|c| c == file) && (lower.ends_with(".lua") || lower.ends_with(".js"))
}

fn singular(name: &str) -> &str {
    match name {
        "games" => "game",
        "client_scripts" => "client_script",
        "server_scripts" => "server_script",
        "shared_scripts" => "shared_script",
        "files" => "file",
        "dependencies" => "dependency",
        "exports" => "export",
        "server_exports" => "server_export",
        other => other,
    }
}

/// Parses manifest source. Returns the manifest when there are no errors, and every
/// problem found either way (warnings included).
pub fn parse_manifest(src: &str) -> (Option<Manifest>, Vec<Diagnostic>) {
    let directives = match parse_directives(src) {
        Ok(d) => d,
        Err(e) => return (None, vec![e]),
    };
    let mut b = Builder::default();
    for d in &directives {
        b.directive(d);
    }
    b.finish()
}

#[derive(Default)]
struct Builder {
    m: Manifest,
    metadata: Vec<MetadataEntry>,
    diags: Vec<Diagnostic>,
    fx_line: Option<u32>,
}

impl Builder {
    fn err(&mut self, line: u32, msg: impl Into<String>) {
        self.diags.push(Diagnostic::error(msg).at_line(line));
    }

    fn meta(&mut self, key: &str, value: impl Into<String>) {
        self.metadata.push(MetadataEntry { key: key.into(), value: value.into() });
    }

    /// Flattens string arguments and list tables into strings.
    fn strings(&mut self, d: &Directive) -> Vec<String> {
        let mut out = Vec::new();
        for a in &d.args {
            match a {
                Value::Str(s) => out.push(s.clone()),
                Value::Table(t) if t.fields.is_empty() => {
                    for v in &t.items {
                        match v {
                            Value::Str(s) => out.push(s.clone()),
                            _ => self.err(d.line, format!("`{}` expects strings only", d.name)),
                        }
                    }
                }
                _ => self.err(d.line, format!("`{}` expects a string or a list of strings", d.name)),
            }
        }
        if out.is_empty() && !d.args.is_empty() && self.diags.iter().all(|e| e.line != Some(d.line)) {
            self.err(d.line, format!("`{}` has an empty list", d.name));
        }
        out
    }

    fn single(&mut self, d: &Directive) -> Option<String> {
        let v = self.strings(d);
        if v.len() != 1 {
            if !v.is_empty() {
                self.err(d.line, format!("`{}` takes exactly one value", d.name));
            }
            return None;
        }
        v.into_iter().next()
    }

    fn path(&mut self, d: &Directive, raw: &str) -> Option<PathSpec> {
        let pattern = raw.replace('\\', "/");
        let script = matches!(singular(&d.name), "client_script" | "server_script" | "shared_script");
        let bad = |why: &str| format!("path `{raw}` in `{}` {why}", d.name);
        let msg = if pattern.is_empty() {
            Some(bad("is empty"))
        } else if pattern.contains('\0') {
            Some(bad("contains a NUL character"))
        } else if pattern.starts_with('@') && !script {
            Some(bad("refers to another resource with `@`, which only script lines may do"))
        } else if pattern.starts_with('@') && !borrowed_script(&pattern) {
            Some(bad("must be `@resource/file.lua` or `@resource/file.js`: one script, without a pattern"))
        } else if pattern.starts_with('/') || pattern.as_bytes().get(1) == Some(&b':') {
            Some(bad("is absolute; paths must be relative to the resource folder"))
        } else if pattern.split('/').any(|c| c == "..") {
            Some(bad("uses `..` and would leave the resource folder"))
        } else if pattern.len() > 512 {
            Some(bad("is longer than 512 characters"))
        } else {
            None
        };
        match msg {
            Some(m) => {
                self.err(d.line, m);
                None
            }
            None => Some(PathSpec { pattern, line: d.line }),
        }
    }

    fn directive(&mut self, d: &Directive) {
        let key = singular(&d.name);
        if let Some((_, why)) = UNSUPPORTED.iter().find(|(k, _)| *k == d.name) {
            self.err(d.line, format!("`{}` is not supported by SixM: {why}", d.name));
            return;
        }
        match key {
            "fx_version" => {
                let Some(v) = self.single(d) else { return };
                if let Some(prev) = self.fx_line {
                    self.err(d.line, format!("`fx_version` is set twice (first on line {prev})"));
                    return;
                }
                self.fx_line = Some(d.line);
                match FxVersion::parse(&v) {
                    Some(fx) => self.m.fx_version = Some(fx),
                    None => self.err(
                        d.line,
                        format!("unknown fx_version `{v}`; use `cerulean`, `bodacious` or `adamant`"),
                    ),
                }
                self.meta(key, v);
            }
            "game" => {
                for g in self.strings(d) {
                    let game = match g.as_str() {
                        "gta6" => Some(Game::Gta6),
                        "common" => Some(Game::Common),
                        "gta5" | "rdr3" => {
                            self.err(d.line, format!("this resource is for `{g}`; SixM runs GTA VI, so use game 'gta6' (or 'common' for game-independent resources)"));
                            None
                        }
                        _ => {
                            self.err(d.line, format!("unknown game `{g}`; use 'gta6' or 'common'"));
                            None
                        }
                    };
                    if let Some(game) = game {
                        if !self.m.games.contains(&game) {
                            self.m.games.push(game);
                        }
                    }
                    self.meta(key, g);
                }
            }
            "author" | "description" | "version" => {
                let Some(v) = self.single(d) else { return };
                let slot = match key {
                    "author" => &mut self.m.author,
                    "description" => &mut self.m.description,
                    _ => &mut self.m.version,
                };
                if slot.is_some() {
                    self.diags.push(
                        Diagnostic::warning(format!("`{key}` is set twice; the last value is used")).at_line(d.line),
                    );
                }
                *slot = Some(v.clone());
                self.meta(key, v);
            }
            "client_script" | "server_script" | "shared_script" | "file" => {
                for raw in self.strings(d) {
                    if let Some(p) = self.path(d, &raw) {
                        match key {
                            "client_script" => self.m.client_scripts.push(p),
                            "server_script" => self.m.server_scripts.push(p),
                            "shared_script" => self.m.shared_scripts.push(p),
                            _ => self.m.files.push(p),
                        }
                    }
                    self.meta(key, raw);
                }
            }
            "ui_page" | "loadscreen" => {
                let Some(v) = self.single(d) else { return };
                let set = if key == "ui_page" { self.m.ui_page.is_some() } else { self.m.loadscreen.is_some() };
                if set {
                    self.err(d.line, format!("`{key}` is set twice"));
                    return;
                }
                let lower = v.to_ascii_lowercase();
                let page = if lower.starts_with("http://") || lower.starts_with("https://") {
                    Some(UiPage::Url(v.clone()))
                } else if lower.contains("://") {
                    self.err(d.line, format!("`{key}` URL `{v}` must use http:// or https://"));
                    None
                } else if let Some(p) = self.path(d, &v) {
                    if crate::glob::is_glob(&p.pattern) {
                        self.err(d.line, format!("`{key}` must name one file, not a pattern"));
                        None
                    } else {
                        Some(UiPage::File(p))
                    }
                } else {
                    None
                };
                if key == "ui_page" {
                    self.m.ui_page = page;
                } else {
                    self.m.loadscreen = page;
                }
                self.meta(key, v);
            }
            // SixM v0.5: map files load with the rest of `stream/` when the game starts, so nothing depends on this.
            "this_is_a_map" => {
                let Some(v) = self.single(d) else { return };
                if !matches!(v.to_ascii_lowercase().as_str(), "yes" | "no") {
                    self.err(d.line, format!("`this_is_a_map` must be 'yes' or 'no', not `{v}`"));
                }
                self.meta(key, v);
            }
            "loadscreen_manual_shutdown" => {
                let Some(v) = self.single(d) else { return };
                match v.to_ascii_lowercase().as_str() {
                    "yes" => self.m.loadscreen_manual_shutdown = true,
                    "no" => self.m.loadscreen_manual_shutdown = false,
                    _ => self.err(d.line, format!("`loadscreen_manual_shutdown` must be 'yes' or 'no', not `{v}`")),
                }
                self.meta(key, v);
            }
            "dependency" => {
                for name in self.strings(d) {
                    if ["/onesync", "/native:", "/server:"].iter().any(|r| name.starts_with(r)) {
                        // What these ask of a FiveM server says nothing about SixM: SixM's own version numbers and
                        // GTA VI's natives are others, and its server always knows the players and entities.
                        self.diags.push(Diagnostic::warning(format!("FiveM's requirement `{name}` isn't checked by SixM")).at_line(d.line));
                    } else if name.starts_with('/') {
                        self.err(d.line, format!("runtime requirement `{name}` is not supported yet; only resource names can be dependencies"));
                    } else if name.trim().is_empty() || name.contains(['/', '\\']) {
                        self.err(d.line, format!("dependency `{name}` is not a valid resource name"));
                    } else if !self.m.dependencies.contains(&name) {
                        self.m.dependencies.push(name.clone());
                    }
                    self.meta(key, name);
                }
            }
            "export" | "server_export" => {
                for name in self.strings(d) {
                    if name.is_empty() || name.len() > MAX_EXPORT_NAME || name.chars().any(char::is_control) {
                        self.err(d.line, format!("`{}`: {name:?} is not a function name (at most {MAX_EXPORT_NAME} bytes)", d.name));
                    } else if self.metadata.iter().any(|e| e.key == key && e.value == name) {
                        self.diags.push(Diagnostic::warning(format!("`{}` lists {name} twice", d.name)).at_line(d.line));
                    } else if self.metadata.iter().filter(|e| e.key == key).count() == MAX_EXPORTS {
                        self.err(d.line, format!("`{}`: a resource may list {MAX_EXPORTS} of them", d.name));
                        return;
                    } else {
                        self.meta(key, name);
                    }
                }
            }
            // How FiveM's Lua calls natives fast. SixM's scripts call them one way, so there is nothing to switch.
            "use_experimental_fxv2_oal" | "use_fxv2_oal" => {}
            "lua54" => {
                // Deprecated in FiveM: every Lua script now runs as Lua 5.4, as SixM's will.
                self.diags.push(
                    Diagnostic::warning("`lua54` is deprecated and has no effect; all Lua scripts use Lua 5.4")
                        .at_line(d.line),
                );
                for a in &d.args {
                    if let Some(t) = a.metadata_text() {
                        self.meta(key, t);
                    }
                }
            }
            _ => self.custom(d),
        }
    }

    /// Any other key is custom metadata, as FiveM documents (`pizza_topping 'pineapple'`).
    fn custom(&mut self, d: &Directive) {
        let mut extra = None;
        for a in &d.args {
            match a {
                Value::Table(_) => {
                    if extra.is_some() {
                        self.err(d.line, format!("`{}` has more than one table", d.name));
                        return;
                    }
                    extra = Some(a.to_json());
                }
                Value::Nil => {}
                v => {
                    let t = v.metadata_text().unwrap();
                    self.meta(&d.name, t);
                }
            }
        }
        if let Some(json) = extra {
            let k = format!("{}_extra", d.name);
            self.meta(&k, json);
        }
    }

    fn finish(mut self) -> (Option<Manifest>, Vec<Diagnostic>) {
        if self.m.fx_version.is_none() && self.fx_line.is_none() {
            self.diags.push(Diagnostic::error("missing `fx_version`; add fx_version 'cerulean'"));
        }
        let declared_game = self.metadata.iter().any(|e| e.key == "game");
        if !declared_game {
            self.diags.push(Diagnostic::error("missing `game`; add game 'gta6'"));
        }
        let ok = !self.diags.iter().any(Diagnostic::is_error);
        if ok {
            self.m.metadata = self.metadata.into();
        }
        (ok.then_some(self.m), self.diags)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> Manifest {
        let (m, d) = parse_manifest(src);
        assert!(d.iter().all(|d| !d.is_error()), "{d:?}");
        m.unwrap()
    }

    fn errors(src: &str) -> Vec<String> {
        let (m, d) = parse_manifest(src);
        assert!(m.is_none());
        d.into_iter().filter(|d| d.is_error()).map(|d| d.to_string()).collect()
    }

    const HEAD: &str = "fx_version 'cerulean'\ngame 'gta6'\n";

    #[test]
    fn full_manifest() {
        let m = ok(r#"
fx_version 'cerulean'
games { 'gta6', 'common' }
author 'Someone <a@example.com>'
description 'Example resource'
version '1.0.0'
client_scripts { 'client/*.lua', 'client.js' }
server_script 'server.lua'
shared_script 'shared\\config.lua'
files { 'html/index.html', 'html/**' }
ui_page 'html/index.html'
dependencies { 'base', 'utility' }
dependency 'base'
pizza_topping 'pineapple'
my_data 'one' { two = 42 }
"#);
        assert_eq!(m.fx_version, Some(FxVersion::Cerulean));
        assert_eq!(m.games, vec![Game::Gta6, Game::Common]);
        assert_eq!(m.author.as_deref(), Some("Someone <a@example.com>"));
        assert_eq!(m.client_scripts.len(), 2);
        assert_eq!(m.shared_scripts[0].pattern, "shared/config.lua");
        assert_eq!(m.server_scripts[0].line, 8);
        assert_eq!(m.files.len(), 2);
        assert!(matches!(&m.ui_page, Some(UiPage::File(p)) if p.pattern == "html/index.html"));
        assert_eq!(m.dependencies, vec!["base", "utility"]);
        assert_eq!(m.metadata("client_script").collect::<Vec<_>>(), vec!["client/*.lua", "client.js"]);
        assert_eq!(m.metadata("dependency").count(), 3);
        assert_eq!(m.metadata("pizza_topping").collect::<Vec<_>>(), vec!["pineapple"]);
        assert_eq!(m.metadata("my_data").collect::<Vec<_>>(), vec!["one"]);
        assert_eq!(m.metadata("my_data_extra").collect::<Vec<_>>(), vec![r#"{"two":42}"#]);
    }

    #[test]
    fn missing_versions() {
        let e = errors("client_script 'a.lua'");
        assert!(e.iter().any(|e| e.contains("missing `fx_version`")), "{e:?}");
        assert!(e.iter().any(|e| e.contains("missing `game`")), "{e:?}");
    }

    #[test]
    fn bad_versions_and_games() {
        let e = errors("fx_version 'zebra'\ngame 'gta5'");
        assert!(e[0].contains("line 1: unknown fx_version `zebra`"), "{e:?}");
        assert!(e[1].contains("line 2: this resource is for `gta5`"), "{e:?}");
        assert!(errors("fx_version 'cerulean'\nfx_version 'adamant'\ngame 'gta6'")[0].contains("set twice"));
    }

    #[test]
    fn unsupported_directives_are_refused() {
        for key in ["data_file 'A' 'b'", "provide 'x'"] {
            let e = errors(&format!("{HEAD}{key}"));
            assert!(e[0].contains("is not supported by SixM"), "{key}: {e:?}");
            assert!(e[0].contains("line 3"), "{e:?}");
        }
        let e = errors(&format!("{HEAD}dependency '/gameBuild:h4'"));
        assert!(e[0].contains("runtime requirement `/gameBuild:h4`"), "{e:?}");
        let (m, d) = parse_manifest(&format!("{HEAD}dependencies {{ '/onesync', '/server:5104', '/native:0x6AE51D4B', 'base' }}"));
        assert_eq!(m.unwrap().dependencies, ["base"]);
        assert_eq!(d.iter().filter(|d| d.to_string().contains("isn't checked by SixM")).count(), 3, "{d:?}");
    }

    #[test]
    fn export_lines_name_each_sides_functions() {
        let m = ok(&format!("{HEAD}export 'a'\nexports {{ 'b', 'c', 'a' }}\nserver_export 'd'\nserver_exports {{ 'a' }}"));
        assert_eq!(m.exports(ScriptKind::Client), ["a", "b", "c"]);
        assert_eq!(m.exports(ScriptKind::Server), ["d", "a"]);
        assert!(m.exports(ScriptKind::Shared).is_empty());
        let long = format!("export '{}'", "x".repeat(MAX_EXPORT_NAME + 1));
        for bad in ["export ''", "export { 1 }", "export 'a\\n'", &long] {
            assert!(errors(&format!("{HEAD}{bad}"))[0].contains("line 3"), "{bad}");
        }
        let many: String = (0..=MAX_EXPORTS).map(|i| format!("export 'f{i}'\n")).collect();
        assert!(errors(&format!("{HEAD}{many}"))[0].contains("may list 256"));
    }

    #[test]
    fn bad_paths_are_refused() {
        for (p, needle) in [
            ("../x.lua", "`..`"),
            ("a/../../x.lua", "`..`"),
            ("..\\\\x.lua", "`..`"),
            ("/etc/x.lua", "absolute"),
            ("C:/x.lua", "absolute"),
            ("@other/*.lua", "`@resource/file.lua`"),
            ("@other/../x.lua", "`@resource/file.lua`"),
            ("@other", "`@resource/file.lua`"),
            ("@/x.lua", "`@resource/file.lua`"),
            ("@other/x.net.dll", "`@resource/file.lua`"),
            ("", "empty"),
        ] {
            let e = errors(&format!("{HEAD}client_script '{p}'"));
            assert!(e[0].contains(needle), "{p}: {e:?}");
        }
    }

    #[test]
    fn scripts_may_come_from_another_resource() {
        let m = ok(&format!("{HEAD}shared_script '@lib/imports.lua'\nserver_scripts {{ '@db/lib/a.js', 'b.lua' }}"));
        assert_eq!((m.shared_scripts[0].pattern.as_str(), m.server_scripts[0].pattern.as_str()), ("@lib/imports.lua", "@db/lib/a.js"));
        assert!(errors(&format!("{HEAD}file '@lib/x.lua'"))[0].contains("only script lines"));
    }

    #[test]
    fn ui_page_url_and_pattern() {
        let m = ok(&format!("{HEAD}ui_page 'https://example.com/ui'"));
        assert_eq!(m.ui_page, Some(UiPage::Url("https://example.com/ui".into())));
        assert!(errors(&format!("{HEAD}ui_page 'ftp://x/y'"))[0].contains("http"));
        assert!(errors(&format!("{HEAD}ui_page 'html/*.html'"))[0].contains("one file"));
    }

    #[test]
    fn loadscreen_and_manual_shutdown() {
        let m = ok(&format!("{HEAD}files {{ 'ls/index.html' }}\nloadscreen 'ls/index.html'\nloadscreen_manual_shutdown 'yes'"));
        assert!(matches!(&m.loadscreen, Some(UiPage::File(p)) if p.pattern == "ls/index.html"));
        assert!(m.loadscreen_manual_shutdown);
        assert!(!ok(HEAD).loadscreen_manual_shutdown);
        assert!(errors(&format!("{HEAD}loadscreen 'ls/*.html'"))[0].contains("one file"));
        assert!(errors(&format!("{HEAD}loadscreen 'a.html'\nloadscreen 'b.html'"))[0].contains("set twice"));
        assert!(errors(&format!("{HEAD}loadscreen_manual_shutdown 'maybe'"))[0].contains("'yes' or 'no'"));
    }

    #[test]
    fn wrong_value_shapes() {
        assert!(errors(&format!("{HEAD}client_script {{ a = 'b' }}"))[0].contains("list of strings"));
        assert!(errors(&format!("{HEAD}client_scripts {{ }}"))[0].contains("empty list"));
        assert!(errors(&format!("{HEAD}version '1' '2'"))[0].contains("exactly one"));
        assert!(errors(&format!("{HEAD}client_script {{ 1 }}"))[0].contains("strings only"));
    }

    #[test]
    fn fast_native_calls_have_nothing_to_switch() {
        let (_, d) = parse_manifest(&format!("{HEAD}use_experimental_fxv2_oal 'yes'\nuse_fxv2_oal 'yes'"));
        assert!(d.is_empty(), "{d:?}");
    }

    #[test]
    fn lua54_is_a_warning() {
        let (m, d) = parse_manifest(&format!("{HEAD}lua54 'yes'"));
        assert!(m.is_some());
        assert_eq!(d.len(), 1);
        assert!(!d[0].is_error());
    }
}
