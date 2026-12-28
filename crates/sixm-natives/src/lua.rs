//! Lua typings (LuaLS annotations) from the JavaScript typings, so that both languages offer the same
//! natives. What Lua has in a form of its own is written by hand in `lua/*.lua`.

use sixm_dotnet::api::{parse, split_params, Decl};
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Declared for JavaScript only.
const JS_ONLY: &[&str] = &["Delay", "SixMQueueOwnedEntityStateScalar"];

/// Client functions of which Lua takes a `vector3` in place of three coordinates (`xyz`, `flat` and
/// `type(x) == 'table'` in `crates/sixm-lua-client/src/client.lua`). JavaScript passes numbers.
const VECTORS: &[&str] = &[
    "SetEntityCoords", "SetEntityCoordsNoOffset", "CreateVehicle", "CreatePed", "CreateObject", "CreateObjectNoOffset", "AddBlipForCoord",
    "AddBlipForRadius", "SetBlipCoords", "GetInteriorAtCoords", "SetDrawOrigin", "PlaySoundFromCoord", "AddExplosion", "AddOwnedExplosion",
    "StartScriptFire", "StopFireInRange", "GetNumberOfFiresInRange", "GetClosestFirePos", "StartParticleFxNonLoopedAtCoord",
    "StartNetworkedParticleFxNonLoopedAtCoord", "StartParticleFxLoopedAtCoord", "StartNetworkedParticleFxLoopedAtCoord",
    "StartParticleFxNonLoopedOnEntity", "StartNetworkedParticleFxNonLoopedOnEntity", "StartParticleFxLoopedOnEntity",
    "StartNetworkedParticleFxLoopedOnEntity", "StartParticleFxNonLoopedOnPedBone", "StartNetworkedParticleFxNonLoopedOnPedBone",
    "StartParticleFxLoopedOnPedBone", "StartNetworkedParticleFxLoopedOnEntityBone",
];

const KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in", "local", "nil", "not",
    "or", "repeat", "return", "then", "true", "until", "while",
];

pub struct Side {
    /// `shared`, `server` or `client`.
    pub name: &'static str,
    dts: &'static str,
    head: &'static str,
}

pub const SIDES: [Side; 3] = [
    Side { name: "shared", dts: crate::SHARED, head: include_str!("lua/shared.lua") },
    Side { name: "server", dts: crate::SERVER, head: include_str!("lua/server.lua") },
    Side { name: "client", dts: crate::CLIENT, head: include_str!("lua/client.lua") },
];

/// The functions a Lua typings file defines (`Name`, `Table.Name`).
pub fn defined(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("function "))
        .filter_map(|l| l.split('(').next())
        .map(|n| n.replace(':', "."))
        .collect()
}

/// Natives of a script engine that `typings` lack, and functions `typings` have that the engine lacks. By name: an
/// engine doesn't tell a function's arguments.
pub fn gaps(natives: &[String], typings: &str) -> (Vec<String>, Vec<String>) {
    let natives: BTreeSet<String> = natives.iter().cloned().collect();
    // Methods (`Player:Name`) aren't natives, and lower-case names are the language's own.
    let functions = typings.lines().filter_map(|l| l.strip_prefix("function ")?.split('(').next());
    let typed: BTreeSet<String> = functions.filter(|n| !n.contains(':')).map(str::to_string).collect();
    let extra = typed.difference(&natives).filter(|n| n.starts_with(|c: char| c.is_ascii_uppercase()));
    (natives.difference(&typed).cloned().collect(), extra.cloned().collect())
}

/// Splits at top-level occurrences of `at`.
fn split(text: &str, at: char) -> Vec<&str> {
    let (mut out, mut depth, mut start, mut before, mut quote) = (Vec::new(), 0, 0, ' ', None);
    for (i, c) in text.char_indices() {
        match c {
            _ if quote.is_some() => {
                if quote == Some(c) {
                    quote = None;
                }
            }
            '\'' | '"' => quote = Some(c),
            '(' | '{' | '[' | '<' => depth += 1,
            ')' | '}' | ']' => depth -= 1,
            '>' if before != '=' => depth -= 1,
            c if c == at && depth == 0 => {
                out.push(text[start..i].trim());
                start = i + c.len_utf8();
            }
            _ => {}
        }
        before = c;
    }
    out.push(text[start..].trim());
    out.retain(|p| !p.is_empty());
    out
}

/// A TypeScript type as LuaLS writes it. Panics on a form it doesn't know, so none gets a wrong type.
fn ty(ts: &str) -> String {
    let ts = ts.trim();
    let parts = split(ts, '|');
    if parts.len() > 1 {
        let mut seen = Vec::new();
        for p in parts.into_iter().map(ty) {
            if !seen.contains(&p) {
                seen.push(p);
            }
        }
        return seen.join("|");
    }
    if let Some(inner) = ts.strip_prefix("Record<").and_then(|r| r.strip_suffix('>')) {
        let kv = split(inner, ',');
        assert_eq!(kv.len(), 2, "{ts}");
        return format!("table<{}, {}>", ty(kv[0]), ty(kv[1]));
    }
    if let Some(inner) = ts.strip_suffix("[]") {
        let inner = ty(inner);
        return if inner.contains('|') { format!("({inner})[]") } else { format!("{inner}[]") };
    }
    if ts == "[number, number, number]" {
        return "number[]".into();
    }
    if let Some(inner) = ts.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
        let fields = split(inner, ';').into_iter().map(|f| {
            let (name, t) = f.split_once(':').unwrap_or_else(|| panic!("field {f:?} of {ts}"));
            format!("{}: {}", name.trim(), ty(t))
        });
        return format!("{{ {} }}", fields.collect::<Vec<_>>().join(", "));
    }
    let quoted = |q: char| ts.len() > 1 && ts.starts_with(q) && ts.ends_with(q);
    let literal = ts.parse::<i64>().is_ok() || quoted('\'') || quoted('"');
    match ts {
        "number" | "string" | "boolean" | "any" | "true" | "false" => ts.into(),
        "null" | "undefined" => "nil".into(),
        "unknown" | "SixMValue" => "any".into(),
        "object" => "table".into(),
        "Vector3" => "vector3".into(),
        "ModelHash" => "number|string".into(),
        "SixMOutfitItem" | "SixMOutfitInput" | "SixMClothingEntry" | "SixMFoundPlayer" | "SixMPlayerRecord" | "SixMVehicleProperties" => ts.into(), // src/lua/shared.lua
        _ if literal => ts.into(),
        _ => panic!("no Lua type for the TypeScript type {ts:?}: add it to crates/sixm-natives/src/lua.rs, or write the function by hand in src/lua/"),
    }
}

/// Return types: JavaScript's `[boolean, number]` is two results in Lua.
fn results(ts: &str) -> Vec<String> {
    match ts.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        Some(tuple) => split(tuple, ',').into_iter().map(ty).collect(),
        None if ts == "void" => Vec::new(),
        None => vec![ty(ts)],
    }
}

fn vectors(side: &Side, path: &str) -> bool {
    match path {
        // The only one the server's own `natives.lua` also takes a vector for.
        "TaskStartScenarioAtPosition" => true,
        _ => side.name == "client" && VECTORS.contains(&path),
    }
}

/// The same function with a `vector3` for its first three coordinates, for `---@overload`.
fn with_vector(params: &[(String, String)], ret: &[String]) -> String {
    // `x`, `xPos`, `xOffset` and `offsetX` all name the first coordinate.
    let ends = |i: usize, c: char| {
        let name = params[i].0.trim_end_matches('?');
        name.ends_with(c) || name.ends_with(c.to_ascii_uppercase()) || matches!(name.strip_prefix(c), Some("Pos" | "Offset"))
    };
    let at = (0..params.len().saturating_sub(2)).find(|&i| ends(i, 'x') && ends(i + 1, 'y') && ends(i + 2, 'z')).expect("three coordinates");
    let mut out: Vec<String> = params.iter().map(|(n, t)| format!("{n}: {t}")).collect();
    out.splice(at..at + 3, ["coords: vector3".to_string()]);
    let ret = if ret.is_empty() { String::new() } else { format!(": {}", ret.join(", ")) };
    format!("---@overload fun({}){ret}\n", out.join(", "))
}

fn function(d: &Decl, vectors: bool) -> String {
    let mut out = String::new();
    if let Some(doc) = d.doc.as_deref().filter(|d| !d.is_empty()) {
        let _ = writeln!(out, "---{doc}");
    }
    let mut names = Vec::new();
    let mut typed = Vec::new();
    for p in split_params(&d.params) {
        let (name, t) = p.split_once(':').unwrap_or((&p, "any"));
        if name.starts_with("...") {
            let _ = writeln!(out, "---@param ... {}", ty(t.trim().trim_end_matches("[]")));
            typed.push(("...".to_string(), ty(t.trim().trim_end_matches("[]"))));
            names.push("...".to_string());
            continue;
        }
        let bare = name.trim().trim_end_matches('?');
        let lua = if KEYWORDS.contains(&bare) { format!("_{bare}") } else { bare.to_string() };
        let optional = if name.trim().ends_with('?') { "?" } else { "" };
        let _ = writeln!(out, "---@param {lua}{optional} {}", ty(t));
        typed.push((format!("{lua}{optional}"), ty(t)));
        names.push(lua);
    }
    let ret = results(&d.ret);
    for r in &ret {
        let _ = writeln!(out, "---@return {r}");
    }
    if vectors {
        out.push_str(&with_vector(&typed, &ret));
    }
    let _ = writeln!(out, "function {}({}) end", d.path, names.join(", "));
    out
}

/// The typings file of one side.
pub fn generate(side: &Side) -> String {
    // The other sides' files are read together with the shared one.
    let by_hand: BTreeSet<String> = defined(SIDES[0].head).union(&defined(side.head)).cloned().collect();
    let mut seen = BTreeSet::new();
    let mut out = String::from(
        "---@meta\n-- Generated by crates/sixm-natives from crates/sixm-js/types and crates/sixm-natives/src/lua.\n\
         -- Do not edit: run `SIXM_UPDATE_GENERATED=1 cargo test -p sixm-natives`.\n\n",
    );
    out.push_str(side.head.trim_end());
    out.push('\n');
    let upper = |p: &str| p.rsplit('.').next().is_some_and(|n| n.starts_with(|c: char| c.is_ascii_uppercase()));
    for d in parse(side.dts) {
        if upper(&d.path) && !JS_ONLY.contains(&d.path.as_str()) && !by_hand.contains(&d.path) && seen.insert(d.path.clone()) {
            out.push('\n');
            out.push_str(&function(&d, vectors(side, &d.path)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_and_results() {
        assert_eq!(ty("string | null"), "string|nil");
        assert_eq!(ty("ModelHash | null"), "number|string|nil");
        assert_eq!(ty("'a|b' | 'c'"), "'a|b'|'c'");
        assert_eq!(ty("\"a|b'\" | 'c\"' | null"), "\"a|b'\"|'c\"'|nil");
        assert_eq!(ty("Record<string, boolean>"), "table<string, boolean>");
        assert_eq!(ty("{ sent: number; note?: string } | null"), "{ sent: number, note?: string }|nil");
        assert_eq!(results("[boolean, Vector3]"), ["boolean", "vector3"]);
        assert_eq!(results("[number, number, number]"), ["number", "number", "number"]);
        assert_eq!(results("Vector3"), ["vector3"]);
        assert!(results("void").is_empty());
    }

    #[test]
    #[should_panic(expected = "no Lua type")]
    fn unknown_types_stop_the_generator() {
        ty("Promise<void>");
    }

    #[test]
    fn functions() {
        let d = parse("/** Does it. */\ndeclare function Do(end: number, how?: 'a' | 'b', ...rest: any[]): [boolean, number];\n");
        assert_eq!(
            function(&d[0], false),
            "---Does it.\n---@param _end number\n---@param how? 'a'|'b'\n---@param ... any\n---@return boolean\n---@return number\nfunction Do(_end, how, ...) end\n"
        );
        let d = parse("declare function Put(ped: number, xPos: number, yPos: number, zPos: number, r?: number): number;\n");
        assert!(function(&d[0], true).contains("---@overload fun(ped: number, coords: vector3, r?: number): number\nfunction Put("));
    }
}
