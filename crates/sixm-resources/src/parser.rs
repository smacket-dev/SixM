//! Restricted declarative parser for `fxmanifest.lua`.
//!
//! A manifest is read as a list of directive calls. Each statement is a name followed by
//! one or more call arguments, using Lua's call forms:
//!
//! ```lua
//! fx_version 'cerulean'                -- string argument
//! client_scripts { 'a.lua', 'b.lua' }  -- table argument
//! data_file 'KIND' 'path'              -- chained calls append arguments
//! author('Someone')                    -- parenthesised call with comma-separated values
//! ```
//!
//! Values are strings, numbers, booleans, `nil` and tables of values. Anything that needs
//! Lua to run is refused here; `crate::lua` runs those manifests.

use crate::diag::Diagnostic;
use crate::lexer::{tokenize, Tok, Token};

/// A literal value in a manifest.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    /// A number as written in the manifest.
    Num(String),
    Bool(bool),
    Nil,
    Table(Table),
}

/// A table literal: positional items and keyed fields, in source order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Table {
    pub items: Vec<Value>,
    pub fields: Vec<(Value, Value)>,
}

/// One directive call, such as `client_scripts { 'a.lua' }`.
#[derive(Debug, Clone, PartialEq)]
pub struct Directive {
    pub name: String,
    pub args: Vec<Value>,
    pub line: u32,
}

const LUA_KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "for", "function", "goto", "if", "in",
    "local", "not", "or", "repeat", "return", "then", "until", "while",
];

const NO_RUNTIME: &str = "this check reads plain directives and runs no Lua";

pub fn parse_directives(src: &str) -> Result<Vec<Directive>, Diagnostic> {
    let toks = tokenize(src)?;
    let mut p = Parser { toks, i: 0, depth: 0 };
    let mut out = Vec::new();
    while let Some(t) = p.peek().cloned() {
        match t.tok {
            Tok::Semi => p.i += 1,
            Tok::Name(name) => {
                if LUA_KEYWORDS.contains(&name.as_str()) {
                    return Err(Diagnostic::error(format!(
                        "`{name}` statements are not supported; {NO_RUNTIME}. Use plain directives such as `client_script 'main.lua'`"
                    ))
                    .at_line(t.line));
                }
                p.i += 1;
                let mut args = Vec::new();
                if !p.call_args(&mut args)? {
                    return Err(p.unexpected_after(&name, t.line));
                }
                while p.call_args(&mut args)? {}
                if let Some(Token { tok: Tok::Other(op), line }) = p.peek() {
                    return Err(Diagnostic::error(format!(
                        "operator `{op}` is not supported; {NO_RUNTIME}"
                    ))
                    .at_line(*line));
                }
                out.push(Directive { name, args, line: t.line });
            }
            other => return Err(Diagnostic::error(format!("expected a directive name, found {}", describe(&other))).at_line(t.line)),
        }
    }
    Ok(out)
}

/// Deepest table nesting a manifest may use. Parsing, JSON output and dropping a value all
/// recurse per level, so an unbounded `{{{{...` could overflow the stack.
pub(crate) const MAX_TABLE_DEPTH: usize = 32;

struct Parser {
    toks: Vec<Token>,
    i: usize,
    /// Tables currently open.
    depth: usize,
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Name(n) => format!("name `{n}`"),
        Tok::Str(_) => "a string".into(),
        Tok::Num(n) => format!("number `{n}`"),
        Tok::LBrace => "`{`".into(),
        Tok::RBrace => "`}`".into(),
        Tok::LParen => "`(`".into(),
        Tok::RParen => "`)`".into(),
        Tok::LBracket => "`[`".into(),
        Tok::RBracket => "`]`".into(),
        Tok::Comma => "`,`".into(),
        Tok::Semi => "`;`".into(),
        Tok::Assign => "`=`".into(),
        Tok::Other(s) => format!("`{s}`"),
    }
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.toks.get(self.i)
    }

    fn eof_line(&self) -> u32 {
        self.toks.last().map(|t| t.line).unwrap_or(1)
    }

    fn unexpected_after(&self, name: &str, line: u32) -> Diagnostic {
        match self.peek() {
            Some(Token { tok: Tok::Assign, line }) => Diagnostic::error(format!(
                "assignment to `{name}` is not supported; {NO_RUNTIME}. Write `{name} 'value'` instead"
            ))
            .at_line(*line),
            Some(Token { tok: Tok::Other(op), line }) if op == "." || op == ":" => Diagnostic::error(format!(
                "`{name}{op}...` is not supported; {NO_RUNTIME}"
            ))
            .at_line(*line),
            Some(t) => Diagnostic::error(format!(
                "expected a string, table or `(` after `{name}`, found {}",
                describe(&t.tok)
            ))
            .at_line(t.line),
            None => Diagnostic::error(format!("`{name}` has no value")).at_line(line),
        }
    }

    fn expect(&mut self, want: Tok, ctx: &str) -> Result<(), Diagnostic> {
        match self.peek() {
            Some(t) if t.tok == want => {
                self.i += 1;
                Ok(())
            }
            Some(t) => Err(Diagnostic::error(format!(
                "expected {} {ctx}, found {}",
                describe(&want),
                describe(&t.tok)
            ))
            .at_line(t.line)),
            None => Err(Diagnostic::error(format!("expected {} {ctx}, found end of file", describe(&want)))
                .at_line(self.eof_line())),
        }
    }

    /// Parses one call argument group. Returns false if the next token does not start one.
    fn call_args(&mut self, out: &mut Vec<Value>) -> Result<bool, Diagnostic> {
        let Some(t) = self.peek().cloned() else { return Ok(false) };
        match t.tok {
            Tok::Str(s) => {
                self.i += 1;
                out.push(Value::Str(s));
            }
            Tok::LBrace => out.push(Value::Table(self.table()?)),
            Tok::LParen => {
                self.i += 1;
                if matches!(self.peek().map(|t| &t.tok), Some(Tok::RParen)) {
                    self.i += 1;
                } else {
                    loop {
                        out.push(self.value()?);
                        match self.peek().map(|t| &t.tok) {
                            Some(Tok::Comma) => self.i += 1,
                            _ => break,
                        }
                    }
                    self.expect(Tok::RParen, "to close the call")?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn value(&mut self) -> Result<Value, Diagnostic> {
        let Some(t) = self.peek().cloned() else {
            return Err(Diagnostic::error("expected a value, found end of file").at_line(self.eof_line()));
        };
        let v = match t.tok {
            Tok::Str(s) => Value::Str(s),
            Tok::Num(n) => Value::Num(n),
            Tok::Name(n) if n == "true" => Value::Bool(true),
            Tok::Name(n) if n == "false" => Value::Bool(false),
            Tok::Name(n) if n == "nil" => Value::Nil,
            Tok::LBrace => return Ok(Value::Table(self.table()?)),
            Tok::Name(n) => {
                return Err(Diagnostic::error(format!(
                    "`{n}` looks like a variable or function; only literal values are supported ({NO_RUNTIME})"
                ))
                .at_line(t.line))
            }
            Tok::Other(op) if op == "-" => {
                // Negative number literal.
                self.i += 1;
                match self.peek().cloned() {
                    Some(Token { tok: Tok::Num(n), .. }) => Value::Num(format!("-{n}")),
                    _ => return Err(Diagnostic::error("expected a number after `-`").at_line(t.line)),
                }
            }
            other => {
                return Err(Diagnostic::error(format!("expected a value, found {}", describe(&other))).at_line(t.line))
            }
        };
        self.i += 1;
        // Refuse expressions such as concatenation, which need a runtime.
        if let Some(Token { tok: Tok::Other(op), line }) = self.peek() {
            return Err(Diagnostic::error(format!("operator `{op}` is not supported; {NO_RUNTIME}")).at_line(*line));
        }
        Ok(v)
    }

    fn table(&mut self) -> Result<Table, Diagnostic> {
        if self.depth >= MAX_TABLE_DEPTH {
            let line = self.peek().map_or_else(|| self.eof_line(), |t| t.line);
            return Err(Diagnostic::error(format!("tables are nested more than {MAX_TABLE_DEPTH} deep")).at_line(line));
        }
        self.depth += 1;
        let r = self.table_body();
        self.depth -= 1;
        r
    }

    fn table_body(&mut self) -> Result<Table, Diagnostic> {
        self.expect(Tok::LBrace, "to open a table")?;
        let mut table = Table::default();
        loop {
            let Some(t) = self.peek().cloned() else {
                return Err(Diagnostic::error("unfinished table, missing `}`").at_line(self.eof_line()));
            };
            match &t.tok {
                Tok::RBrace => {
                    self.i += 1;
                    return Ok(table);
                }
                Tok::LBracket => {
                    self.i += 1;
                    let key = self.value()?;
                    self.expect(Tok::RBracket, "after a table key")?;
                    self.expect(Tok::Assign, "after a table key")?;
                    let v = self.value()?;
                    table.fields.push((key, v));
                }
                Tok::Name(n)
                    if matches!(self.toks.get(self.i + 1).map(|t| &t.tok), Some(Tok::Assign)) =>
                {
                    self.i += 2;
                    let v = self.value()?;
                    table.fields.push((Value::Str(n.clone()), v));
                }
                _ => {
                    let v = self.value()?;
                    table.items.push(v);
                }
            }
            match self.peek().map(|t| &t.tok) {
                Some(Tok::Comma | Tok::Semi) => self.i += 1,
                Some(Tok::RBrace) => {}
                Some(other) => {
                    let line = self.peek().unwrap().line;
                    return Err(Diagnostic::error(format!(
                        "expected `,` or `}}` in table, found {}",
                        describe(other)
                    ))
                    .at_line(line));
                }
                None => return Err(Diagnostic::error("unfinished table, missing `}`").at_line(self.eof_line())),
            }
        }
    }
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Text used when the value is stored as resource metadata.
    pub fn metadata_text(&self) -> Option<String> {
        match self {
            Value::Str(s) => Some(s.clone()),
            Value::Num(n) => Some(n.clone()),
            Value::Bool(b) => Some(b.to_string()),
            Value::Nil | Value::Table(_) => None,
        }
    }

    /// Serialises the value as JSON, as FiveM stores table arguments in `<key>_extra`.
    pub fn to_json(&self) -> String {
        let mut s = String::new();
        self.write_json(&mut s);
        s
    }

    fn write_json(&self, out: &mut String) {
        match self {
            Value::Str(s) => json_string(s, out),
            Value::Num(n) => out.push_str(&json_number(n)),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Nil => out.push_str("null"),
            Value::Table(t) if t.fields.is_empty() => {
                out.push('[');
                for (i, v) in t.items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write_json(out);
                }
                out.push(']');
            }
            Value::Table(t) => {
                out.push('{');
                let mut first = true;
                let mut sep = |out: &mut String| {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                };
                // Positional items use Lua's 1-based keys.
                for (i, v) in t.items.iter().enumerate() {
                    sep(out);
                    json_string(&(i + 1).to_string(), out);
                    out.push(':');
                    v.write_json(out);
                }
                for (k, v) in &t.fields {
                    sep(out);
                    let key = match k {
                        Value::Str(s) => s.clone(),
                        Value::Num(n) => json_number(n),
                        other => other.to_json(),
                    };
                    json_string(&key, out);
                    out.push(':');
                    v.write_json(out);
                }
                out.push('}');
            }
        }
    }
}

fn json_number(n: &str) -> String {
    let (neg, body) = match n.strip_prefix('-') {
        Some(b) => ("-", b),
        None => ("", n),
    };
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        if let Ok(v) = i64::from_str_radix(hex, 16) {
            return format!("{neg}{v}");
        }
    }
    match n.parse::<f64>() {
        Ok(v) if v.is_finite() => {
            if v.fract() == 0.0 && v.abs() < 1e15 {
                format!("{}", v as i64)
            } else {
                format!("{v}")
            }
        }
        _ => "null".into(),
    }
}

fn json_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Value {
        Value::Str(v.into())
    }

    #[test]
    fn call_forms() {
        let d = parse_directives(
            "fx_version 'cerulean'\nclient_scripts { 'a.lua', \"b.lua\", }\ndata_file 'K' 'p'\nauthor('x', 'y');\nmy_data 'one' { two = 42, ['three'] = { true, nil } }",
        )
        .unwrap();
        assert_eq!(d.len(), 5);
        assert_eq!(d[0], Directive { name: "fx_version".into(), args: vec![s("cerulean")], line: 1 });
        assert_eq!(d[1].args, vec![Value::Table(Table { items: vec![s("a.lua"), s("b.lua")], fields: vec![] })]);
        assert_eq!(d[2].args, vec![s("K"), s("p")]);
        assert_eq!(d[3].args, vec![s("x"), s("y")]);
        assert_eq!(d[4].line, 5);
        assert_eq!(d[4].args[1].to_json(), r#"{"two":42,"three":[true,null]}"#);
    }

    #[test]
    fn refuses_lua_code() {
        for (src, needle) in [
            ("local x = 'a'", "`local` statements"),
            ("x = 'a'", "assignment to `x`"),
            ("client_script(name)", "looks like a variable"),
            ("client_script('a' .. '.lua')", "operator `..`"),
            ("if true then end", "`if` statements"),
            ("exports.foo 'x'", "`exports.."),
            ("client_script", "has no value"),
            ("client_script { 'a' 'b' }", "expected `,` or `}`"),
            ("client_script { 'a'", "unfinished table"),
        ] {
            let e = parse_directives(src).unwrap_err();
            assert!(e.message.contains(needle), "{src}: {}", e.message);
            assert_eq!(e.line, Some(1));
        }
    }

    #[test]
    fn refuses_deep_nesting_without_overflowing() {
        let ok = format!("x {}{}", "{".repeat(MAX_TABLE_DEPTH), "}".repeat(MAX_TABLE_DEPTH));
        assert!(parse_directives(&ok).is_ok());
        let deep = format!("x {}", "{".repeat(500_000));
        let e = parse_directives(&deep).unwrap_err();
        assert!(e.to_string().contains("nested more than"), "{e}");
    }

    #[test]
    fn json_escapes_and_numbers() {
        let v = Value::Table(Table {
            items: vec![s("q\"\n"), Value::Num("0x10".into()), Value::Num("-1.5".into())],
            fields: vec![],
        });
        assert_eq!(v.to_json(), r#"["q\"\n",16,-1.5]"#);
        let mixed = Value::Table(Table { items: vec![s("a")], fields: vec![(s("k"), Value::Bool(false))] });
        assert_eq!(mixed.to_json(), r#"{"1":"a","k":false}"#);
    }
}
