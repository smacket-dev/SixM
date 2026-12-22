//! SixM resource discovery and manifest parsing.
//!
//! This crate finds resources under a server's `resources/` folder and reads their
//! `fxmanifest.lua` files the way FiveM's public
//! [resource manifest reference](https://docs.fivem.net/docs/scripting-reference/resource-manifest/resource-manifest/)
//! and [introduction to resources](https://docs.fivem.net/docs/scripting-manual/introduction/introduction-to-resources/)
//! describe them. It was written from those pages only.
//!
//! There is no Lua runtime yet. Manifests are read by a restricted, declarative parser
//! that accepts directive calls with string, number, boolean and table literals, such as
//! `client_scripts { 'a.lua', 'b.lua' }`. Anything that needs Lua to run (variables,
//! `local`, functions, conditions, concatenation) is refused with a clear error.
//!
//! Everything is checked before a resource may be activated: missing `fx_version` or
//! `game`, unsupported directives, paths that leave the resource folder, missing files,
//! duplicate resource names, missing dependencies and dependency cycles. See
//! `docs/sixm/resources.md` for the supported and refused directives.
//!
//! ```no_run
//! let found = sixm_resources::discover(std::path::Path::new("resources"));
//! for d in &found.diagnostics { eprintln!("{d}"); }
//! let plan = found.activation_plan();
//! println!("start order: {:?}", plan.order);
//! ```
//!
//! [`Manager`] starts, stops, restarts and refreshes resources in dependency order, for
//! the server console and `server.cfg`:
//!
//! ```no_run
//! use sixm_resources::{Manager, NoRuntime};
//! let mut m = Manager::new(std::path::Path::new("resources"), NoRuntime);
//! let (done, problems) = m.exec_cfg("ensure chat\nstart [gameplay]\n");
//! for (line, cmd, outcome) in &done {
//!     for e in &outcome.events { println!("server.cfg:{line}: {cmd}: {e}"); }
//! }
//! for p in &problems { println!("server.cfg:{}: {}", p.line, p.error); }
//! ```

mod diag;
mod discover;
pub mod files;
mod glob;
mod lexer;
mod manager;
mod manifest;
mod parser;

pub use diag::{Diagnostic, Severity};
pub use discover::{discover, discover_host_layout, ActivationPlan, Blocked, Discovery, LayoutScanError, Resource};
pub use manager::{CfgProblem, Command, CommandError, Event, Manager, NoRuntime, Outcome, PreparedRestartSources, RestartPreview, RestartSourceBudget, Runtime};
pub use manifest::{
    parse_manifest, FxVersion, Game, Manifest, MetadataEntry, PathSpec, ScriptKind, UiPage,
};
pub use parser::{Directive, Table, Value};

/// File name of a resource manifest.
pub const MANIFEST_FILE: &str = "fxmanifest.lua";
/// Legacy manifest name that SixM recognises but does not load.
pub const LEGACY_MANIFEST_FILE: &str = "__resource.lua";
/// Largest manifest SixM will read, in bytes.
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
