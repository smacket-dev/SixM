//! GTA VI's named natives (`data/`), and the files made from them and from the JavaScript typings:
//! the Lua typings ([`lua`]) and the natives parity list ([`parity`]). C#'s natives come from the same
//! typings (`crates/sixm-dotnet/src/api.rs`).
//!
//! `tests/generated.rs` fails when a generated file is out of date
//! (`SIXM_UPDATE_GENERATED=1 cargo test -p sixm-natives` rewrites them).
//!
//! The data holds names, hashes and argument types, never addresses: a hash means the same native in
//! every build that has it, and the client looks it up in the running game's own table.

pub mod lua;
pub mod parity;

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

/// A native of GTA VI build 1.0.2.1 that a source names.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Native {
    /// The game's name (`GET_ENTITY_COORDS`); a leading `_` marks a name its source calls unconfirmed.
    pub name: String,
    /// `0x` and 16 hex digits.
    pub id: String,
    pub ns: String,
    pub ret: Option<String>,
    pub params: Vec<String>,
    pub confidence: String,
    pub source: String,
    /// Other sources with the same name.
    #[serde(default)]
    pub agree: Vec<String>,
    /// Other sources with another name.
    #[serde(default)]
    pub differ: BTreeMap<String, String>,
}

impl Native {
    pub fn hash(&self) -> u64 {
        u64::from_str_radix(self.id.trim_start_matches("0x"), 16).expect("a native id is hex")
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    pub attribution: String,
    pub build: String,
    pub pe_timestamp: u32,
    pub commits: BTreeMap<String, String>,
    /// Every native of the build, the unnamed ones too.
    pub total: usize,
    pub natives: Vec<Native>,
}

/// FiveM's function names to compare with.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FiveM {
    pub attribution: String,
    pub commit: String,
    /// The game natives common FiveM resources call.
    pub common: Vec<String>,
    /// FiveM's own functions, and the sides (`client`, `server`) that have them.
    pub functions: BTreeMap<String, Vec<String>>,
}

pub fn database() -> Database {
    serde_json::from_str(include_str!("../data/gta6-natives.json")).expect("data/gta6-natives.json")
}

pub fn fivem() -> FiveM {
    serde_json::from_str(include_str!("../data/fivem-functions.json")).expect("data/fivem-functions.json")
}

/// One spelling for `GET_GROUND_Z_FOR_3D_COORD` and `GetGroundZFor_3dCoord`.
pub fn plain(name: &str) -> String {
    name.chars().filter(|c| *c != '_').map(|c| c.to_ascii_lowercase()).collect()
}

pub const SHARED: &str = include_str!("../../sixm-js/types/shared.d.ts");
pub const SERVER: &str = include_str!("../../sixm-js/types/server.d.ts");
pub const CLIENT: &str = include_str!("../../sixm-js/types/client.d.ts");

/// Paths (`Name`, `Table.Name`) a typings file declares for functions scripts of every language call.
pub fn declared(dts: &str) -> BTreeSet<String> {
    sixm_dotnet::api::parse(dts)
        .into_iter()
        .map(|d| d.path)
        .filter(|p| p.rsplit('.').next().is_some_and(|n| n.starts_with(|c: char| c.is_ascii_uppercase())))
        .collect()
}
