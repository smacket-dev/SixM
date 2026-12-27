//! Generates C#'s `CitizenFX.Core.Native.API` from the JavaScript typings (`crates/sixm-js/types`),
//! so the three languages offer the same natives. The JavaScript tests already fail when a native lacks
//! a typing; `tests/api.rs` fails when `dotnet/SixM.Core/Native/API.g.cs` is out of date
//! (`SIXM_UPDATE_GENERATED=1 cargo test -p sixm-dotnet --test api` rewrites it).

use std::fmt::Write as _;

/// Typed natives that C# offers in its own form (BaseScript, handwritten API members) or not at all.
pub const HANDWRITTEN: &[&str] = &[
    // BaseScript and the event API.
    "TriggerEvent", "RegisterNetEvent", "RegisterServerEvent", "AddEventHandler", "RemoveEventHandler",
    "Wait", "Delay", "Player", "Entity",
    // Handwritten in API.cs: they take C# delegates or return handles C# owns.
    "RegisterCommand", "UnregisterCommand", "AddStateBagChangeHandler", "RemoveStateBagChangeHandler", "AddConvarChangeListener",
    "RemoveConvarChangeListener", "PerformHttpRequest",
    "PerformHttpRequestAwait", "SetHttpHandler", "TriggerClientEvent", "TriggerLatentClientEvent",
    // JavaScript-only wrappers over generic natives.
    "SixMQueueOwnedEntityStateScalar", "addRawEventListener", "addRawEventHandler",
];

/// Natives returning a JavaScript `number` that C# types as `float` (FiveM's own C# types).
const FLOAT_RESULTS: &[&str] = &["GetEntityHeading", "GetResourceKvpFloat", "GetConvarFloat"];
/// ... as `uint`.
const UINT_RESULTS: &[&str] = &["GetHashKey"];

const KEYWORDS: &[&str] = &[
    "abstract", "as", "base", "bool", "break", "byte", "case", "catch", "char", "checked", "class", "const", "continue",
    "decimal", "default", "delegate", "do", "double", "else", "enum", "event", "explicit", "extern", "false", "finally",
    "fixed", "float", "for", "foreach", "goto", "if", "implicit", "in", "int", "interface", "internal", "is", "lock",
    "long", "namespace", "new", "null", "object", "operator", "out", "override", "params", "private", "protected",
    "public", "readonly", "ref", "return", "sbyte", "sealed", "short", "sizeof", "stackalloc", "static", "string",
    "struct", "switch", "this", "throw", "true", "try", "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort",
    "using", "virtual", "void", "volatile", "while",
];

/// One `declare function` (or a function in `declare namespace`).
#[derive(Debug, Clone, PartialEq)]
pub struct Decl {
    /// `Table.Name` for namespace members.
    pub path: String,
    pub params: String,
    pub ret: String,
    /// The `/** ... */` comment above it, if any.
    pub doc: Option<String>,
}

/// Every function declaration in a `.d.ts` file, statements joined across lines.
pub fn parse(dts: &str) -> Vec<Decl> {
    let mut out = Vec::new();
    let mut ns: Option<String> = None;
    let mut doc: Option<String> = None;
    let mut lines = dts.lines().peekable();
    while let Some(line) = lines.next() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("/**") {
            let mut text = rest.to_string();
            while !text.contains("*/") {
                let Some(more) = lines.next() else { break };
                text.push(' ');
                text.push_str(more.trim().trim_start_matches('*').trim());
            }
            let text = text.split("*/").next().unwrap_or_default().trim().to_string();
            doc = Some(text);
            continue;
        }
        if let Some(name) = t.strip_prefix("declare namespace ").and_then(|r| r.strip_suffix('{')) {
            ns = Some(name.trim().to_string());
            doc = None;
            continue;
        }
        if t == "}" {
            ns = None;
            doc = None;
            continue;
        }
        let body = if ns.is_some() { t.strip_prefix("function ") } else { t.strip_prefix("declare function ") };
        let Some(body) = body else {
            if !t.is_empty() && !t.starts_with("//") {
                doc = None;
            }
            continue;
        };
        // Join until the statement ends: parentheses balanced and a `;` at the end.
        let mut stmt = body.to_string();
        while !(balanced(&stmt) && stmt.trim_end().ends_with(';')) {
            let Some(more) = lines.next() else { break };
            stmt.push(' ');
            stmt.push_str(more.trim());
        }
        if let Some(d) = split(&stmt, ns.as_deref(), doc.take()) {
            out.push(d);
        }
    }
    out
}

fn balanced(s: &str) -> bool {
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => depth -= 1,
            _ => {}
        }
    }
    depth == 0
}

fn split(stmt: &str, ns: Option<&str>, doc: Option<String>) -> Option<Decl> {
    let open = stmt.find('(')?;
    let name = stmt[..open].trim();
    let mut depth = 0;
    let mut close = None;
    for (i, c) in stmt.char_indices().skip(open) {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let params = stmt[open + 1..close].trim().to_string();
    let ret = stmt[close + 1..].trim().trim_start_matches(':').trim().trim_end_matches(';').trim().to_string();
    let path = match ns {
        Some(n) => format!("{n}.{name}"),
        None => name.to_string(),
    };
    Some(Decl { path, params, ret, doc })
}

/// Splits a parameter list at top-level commas.
pub fn split_params(list: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for c in list.chars() {
        match c {
            '(' | '{' | '[' | '<' => depth += 1,
            ')' | '}' | ']' | '>' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut cur).trim().to_string());
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn is_string_literals(t: &str) -> bool {
    t.split('|').all(|p| {
        let p = p.trim();
        p.len() >= 2 && p.starts_with('\'') && p.ends_with('\'')
    })
}

fn result_type(name: &str, ret: &str) -> &'static str {
    match ret {
        "void" => "void",
        "boolean" | "true" => "bool",
        "string" => "string",
        "string | null" => "string?",
        "string[]" => "string[]",
        "Vector3" => "Vector3",
        "number" if FLOAT_RESULTS.contains(&name) => "float",
        "number" if UINT_RESULTS.contains(&name) => "uint",
        "number" => "int",
        r if is_string_literals(r) => "string",
        _ => "dynamic",
    }
}

fn param_type(t: &str) -> &'static str {
    match t {
        "string" => "string",
        "boolean" => "bool",
        t if is_string_literals(t) => "string",
        _ => "object",
    }
}

fn ident(name: &str) -> String {
    if KEYWORDS.contains(&name) { format!("@{name}") } else { name.to_string() }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Why a declaration has no generated C# form, if it has none.
fn skipped(d: &Decl) -> Option<&'static str> {
    let top = d.path.split('.').next().unwrap_or_default();
    let last = d.path.rsplit('.').next().unwrap_or_default();
    if !last.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        return Some("JavaScript-only name");
    }
    if HANDWRITTEN.contains(&d.path.as_str()) || HANDWRITTEN.contains(&top) {
        return Some("handwritten");
    }
    if d.params.contains("=>") || d.ret.starts_with("Promise") {
        return Some("takes a callback");
    }
    None
}

/// The generated C# for the server's natives (`shared.d.ts` then `server.d.ts`).
pub fn generate(sources: &[(&str, &str)]) -> String {
    let mut seen = std::collections::BTreeSet::new();
    let mut top = String::new();
    let mut nested: std::collections::BTreeMap<String, String> = Default::default();
    for (file, text) in sources {
        for d in parse(text) {
            if skipped(&d).is_some() || !seen.insert(d.path.clone()) {
                continue;
            }
            let (table, name) = match d.path.split_once('.') {
                Some((t, n)) => (Some(t.to_string()), n.to_string()),
                None => (None, d.path.clone()),
            };
            let indent = if table.is_some() { "            " } else { "        " };
            let mut m = String::new();
            let ret = result_type(&name, &d.ret);
            if let Some(doc) = &d.doc {
                let _ = writeln!(m, "{indent}/// <summary>{}</summary>", xml(doc));
            }
            let _ = writeln!(m, "{indent}/// <remarks>From {file}: <c>{}({}): {}</c></remarks>", xml(&d.path), xml(&d.params), xml(&d.ret));
            let mut sig = Vec::new();
            let mut fixed = Vec::new();
            let mut rest = None;
            for p in split_params(&d.params) {
                let (lhs, ty) = match p.split_once(':') {
                    Some((l, t)) => (l.trim().to_string(), t.trim().to_string()),
                    None => (p.clone(), "any".into()),
                };
                if let Some(r) = lhs.strip_prefix("...") {
                    let n = ident(r);
                    sig.push(format!("params object[] {n}"));
                    rest = Some(n);
                    continue;
                }
                let optional = lhs.ends_with('?');
                let n = ident(lhs.trim_end_matches('?'));
                let mut t = param_type(&ty).to_string();
                if optional {
                    t.push('?');
                    sig.push(format!("{t} {n} = null"));
                } else {
                    sig.push(format!("{t} {n}"));
                }
                fixed.push(n);
            }
            let args = format!("new object?[] {{ {} }}", fixed.join(", "));
            let args = match rest {
                Some(r) => format!("Native.Concat({args}, {r})"),
                None if fixed.is_empty() => "System.Array.Empty<object?>()".to_string(),
                None => args,
            };
            let call = if ret == "void" {
                format!("Native.InvokeVoid(\"{}\", {args})", d.path)
            } else {
                format!("Native.Invoke<{ret}>(\"{}\", {args})", d.path)
            };
            let _ = writeln!(m, "{indent}public static {ret} {name}({}) => {call};", sig.join(", "));
            match table {
                Some(t) => nested.entry(t).or_default().push_str(&m),
                None => top.push_str(&m),
            }
        }
    }
    let mut out = String::new();
    out.push_str("// <auto-generated>\n// Generated by crates/sixm-dotnet/src/api.rs from crates/sixm-js/types/{shared,server}.d.ts.\n// Do not edit: run `SIXM_UPDATE_GENERATED=1 cargo test -p sixm-dotnet --test api`.\n// </auto-generated>\n");
    out.push_str("#nullable enable\n#pragma warning disable CS1591\nusing CitizenFX.Core;\n\nnamespace CitizenFX.Core.Native\n{\n");
    out.push_str("    /// <summary>The server's natives: the resource's Lua-side natives, forwarded (docs/sixm/scripting.md#c).</summary>\n");
    out.push_str("    public static partial class API\n    {\n");
    out.push_str(&top);
    for (t, body) in nested {
        let _ = writeln!(out, "\n        /// <summary>The <c>{t}.*</c> natives.</summary>\n        public static partial class {t}\n        {{");
        out.push_str(&body);
        out.push_str("        }\n");
    }
    out.push_str("    }\n}\n");
    out
}

/// The typings, as the repository has them.
pub fn server_typings() -> [(&'static str, &'static str); 2] {
    [
        ("shared.d.ts", include_str!("../../sixm-js/types/shared.d.ts")),
        ("server.d.ts", include_str!("../../sixm-js/types/server.d.ts")),
    ]
}

/// Native paths (as [`sixm_lua_core::Host::natives`] lists them) that the generated API offers.
pub fn generated_paths() -> Vec<String> {
    let mut out = Vec::new();
    for (_, text) in server_typings() {
        for d in parse(text) {
            if skipped(&d).is_none() {
                out.push(d.path);
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiline_namespaces_and_docs() {
        let d = parse(
            "/** Says hi. */\ndeclare function Hi(a: number, b?: boolean, ...rest: any[]): string | null;\n\
             declare namespace SixM {\n    function Go(x: 'a' | 'b'): void;\n}\n\
             declare function Long(\n  a: string,\n  b: (x: number) => void,\n): number;\n",
        );
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].doc.as_deref(), Some("Says hi."));
        assert_eq!(d[1].path, "SixM.Go");
        assert!(d[2].params.contains("=>"));
        let cs = generate(&[("t.d.ts", "declare function GetThing(object: number, opt?: boolean, ...rest: any[]): number;\n")]);
        assert!(cs.contains("public static int GetThing(object @object, bool? opt = null, params object[] rest) => Native.Invoke<int>(\"GetThing\", Native.Concat(new object?[] { @object, opt }, rest));"), "{cs}");
    }
}
