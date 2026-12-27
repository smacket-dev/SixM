//! SixM v0.4: the additions FiveM's Lua makes to the language, written out as plain Lua 5.4 before a script is
//! compiled. Resources use them freely, and Lua itself refuses every one, so a plain script never changes.
//!
//! - `` `adder` `` is the hash of a name, as `GetHashKey` gives it.
//! - `x += 1`, and `-= *= /= //= %= ^= ..= <<= >>= &= |=`.
//! - `a?.b`, `a?[k]`, `a?:f()`: if `a` is nil or false the rest of the chain is skipped, and it is the chain's value.
//! - `local a, b in t` for `local a, b = t.a, t.b`.
//! - `{ .a, .b }` for `{ a = true, b = true }`.
//! - `/* comments */`.
//!
//! The result keeps every statement on its line, so errors name the right one. A script this can't read is handed to
//! Lua as it was, which says what is wrong with it. Written from public descriptions of these additions.

use std::borrow::Cow;

/// Expressions and blocks may nest this deep here (Lua's own limit is 200).
const MAX_DEPTH: usize = 180;

/// FiveM's name hash (`GetHashKey`, `joaat`): Jenkins' one-at-a-time over the lowercase bytes, as a signed number.
pub fn joaat(name: &[u8]) -> i32 {
    let mut h = 0u32;
    for b in name {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15) as i32
}

/// `src` as plain Lua.
pub fn plain(src: &[u8]) -> Cow<'_, [u8]> {
    if !uses_additions(src) {
        return Cow::Borrowed(src);
    }
    let mut p = Parser { lex: Lexer { src, at: 0 }, tok: Token::default(), next: Token::default(), out: Vec::with_capacity(src.len() + src.len() / 8), depth: 0, varargs: true };
    match p.chunk() {
        Some(()) => Cow::Owned(p.out),
        None => Cow::Borrowed(src),
    }
}

/// Whether some token of `src` is one Lua doesn't have. `in` and `{ .a }` need a look at the tokens before them.
fn uses_additions(src: &[u8]) -> bool {
    let mut lex = Lexer { src, at: 0 };
    let mut before = Token::default();
    let mut local = false;
    loop {
        let Some(t) = lex.next() else { return false };
        let field = t.is(b".") && (before.is(b"{") || before.is(b",") || before.is(b";"));
        if t.kind == Kind::Hash || t.block_comment || t.is(b"?") || field || compound(t.text).is_some() && t.kind == Kind::Op || (local && t.is(b"in")) {
            return true;
        }
        match t.kind {
            Kind::End => return false,
            Kind::Name if !t.is(b"local") => {}
            _ => local = t.is(b"local") || (local && [",", "<", ">"].iter().any(|o| t.is(o.as_bytes()))),
        }
        before = t;
    }
}

/// The operator of a compound assignment.
fn compound(op: &[u8]) -> Option<&[u8]> {
    const OPS: [&[u8]; 12] = [b"+=", b"-=", b"*=", b"/=", b"//=", b"%=", b"^=", b"..=", b"<<=", b">>=", b"&=", b"|="];
    OPS.contains(&op).then(|| &op[..op.len() - 1])
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    End,
    Name,
    /// `and`, `end` and the rest, except values.
    Keyword,
    /// A number, a string, `nil`, `true`, `false` or `...`.
    Value,
    /// A string that may follow a function as its only argument.
    Str,
    /// `` `name` ``.
    Hash,
    Op,
}

#[derive(Clone, Copy, Debug, Default)]
struct Token<'a> {
    kind: Kind,
    /// Blanks and comments before it.
    blank: &'a [u8],
    /// Whether those have a `/* */` comment.
    block_comment: bool,
    text: &'a [u8],
}

impl Token<'_> {
    fn is(&self, text: &[u8]) -> bool {
        self.text == text && matches!(self.kind, Kind::Op | Kind::Keyword | Kind::Value)
    }
}

struct Lexer<'a> {
    src: &'a [u8],
    at: usize,
}

const KEYWORDS: [&[u8]; 19] = [
    b"and", b"break", b"do", b"else", b"elseif", b"end", b"for", b"function", b"goto", b"if", b"in", b"local", b"not", b"or", b"repeat", b"return",
    b"then", b"until", b"while",
];
/// Longest first.
const OPS: [&[u8]; 27] = [
    b"...", b"//=", b"..=", b"<<=", b">>=", b"..", b"//", b"<<", b">>", b"==", b"~=", b"<=", b">=", b"::", b"+=", b"-=", b"*=", b"/=", b"%=", b"^=",
    b"&=", b"|=", b"+", b"-", b"*", b"/", b"%",
];

impl<'a> Lexer<'a> {
    fn peek(&self, by: usize) -> u8 {
        self.src.get(self.at + by).copied().unwrap_or(0)
    }

    /// The length of a long bracket's `[==[` here.
    fn long_open(&self) -> Option<usize> {
        let mut n = 1;
        while self.peek(n) == b'=' {
            n += 1;
        }
        (self.peek(0) == b'[' && self.peek(n) == b'[').then_some(n + 1)
    }

    /// Past the long bracket that opens here with `open` bytes.
    fn long(&mut self, open: usize) -> Option<()> {
        let mut close = vec![b'='; open];
        close[0] = b']';
        close[open - 1] = b']';
        let end = memchr::memmem::find(&self.src[self.at + open..], &close)?;
        self.at += open + end + open;
        Some(())
    }

    /// The next token, or `None` where Lua couldn't read one either.
    fn next(&mut self) -> Option<Token<'a>> {
        let start = self.at;
        let mut block_comment = false;
        loop {
            match self.peek(0) {
                b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c => self.at += 1,
                b'-' if self.peek(1) == b'-' => {
                    self.at += 2;
                    match self.long_open() {
                        Some(n) => self.long(n)?,
                        None => self.at += memchr::memchr(b'\n', &self.src[self.at..]).unwrap_or(self.src.len() - self.at),
                    }
                }
                b'/' if self.peek(1) == b'*' => {
                    block_comment = true;
                    self.at += 2;
                    self.at += memchr::memmem::find(&self.src[self.at..], b"*/")? + 2;
                }
                _ => break,
            }
        }
        let blank = &self.src[start..self.at];
        let from = self.at;
        let c = self.peek(0);
        let kind = match c {
            _ if self.at >= self.src.len() => Kind::End,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                while matches!(self.peek(0), b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'0'..=b'9') {
                    self.at += 1;
                }
                match &self.src[from..self.at] {
                    b"nil" | b"true" | b"false" => Kind::Value,
                    t if KEYWORDS.contains(&t) => Kind::Keyword,
                    _ => Kind::Name,
                }
            }
            b'0'..=b'9' => self.number(),
            b'.' if self.peek(1).is_ascii_digit() => self.number(),
            b'"' | b'\'' | b'`' => {
                self.at += 1;
                loop {
                    match self.peek(0) {
                        q if q == c => break,
                        b'\\' if c != b'`' => {
                            // `\z` skips blanks, lines among them; `\` before a line end carries on on the next line.
                            self.at += 1;
                            match self.peek(0) {
                                b'z' => {
                                    self.at += 1;
                                    while self.peek(0).is_ascii_whitespace() || self.peek(0) == 0x0b {
                                        self.at += 1;
                                    }
                                }
                                b'\r' if self.peek(1) == b'\n' => self.at += 2,
                                _ => self.at += 1,
                            }
                        }
                        b'\n' | b'\r' => return None,
                        _ if self.at >= self.src.len() => return None,
                        _ => self.at += 1,
                    }
                }
                self.at += 1;
                if c == b'`' { Kind::Hash } else { Kind::Str }
            }
            b'[' if self.long_open().is_some() => {
                let n = self.long_open()?;
                self.long(n)?;
                Kind::Str
            }
            _ => {
                let op = OPS.iter().find(|o| self.src[self.at..].starts_with(o));
                self.at += op.map_or(1, |o| o.len());
                if op.is_some_and(|o| *o == b"...") { Kind::Value } else { Kind::Op }
            }
        };
        Some(Token { kind, blank, block_comment, text: &self.src[from..self.at] })
    }

    fn number(&mut self) -> Kind {
        let hex = self.peek(0) == b'0' && self.peek(1) | 0x20 == b'x';
        if hex {
            self.at += 2;
        }
        loop {
            match self.peek(0) {
                b'+' | b'-' if matches!(self.src[self.at - 1] | 0x20, b'e') && !hex || matches!(self.src[self.at - 1] | 0x20, b'p') && hex => {}
                // `1..x` is no number in Lua either.
                c if c.is_ascii_alphanumeric() || c == b'.' || c == b'_' => {}
                _ => return Kind::Value,
            }
            self.at += 1;
        }
    }
}

/// What a prefix expression (`a.b[c]:d()`) turned out to be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ends {
    Name,
    Paren,
    /// `.name` or `[key]`, from this place in the output.
    Index(usize),
    Call,
}

struct Parser<'a> {
    lex: Lexer<'a>,
    tok: Token<'a>,
    next: Token<'a>,
    out: Vec<u8>,
    depth: usize,
    /// Whether the function at hand has `...`.
    varargs: bool,
}

type Parsed<T = ()> = Option<T>;

impl Parser<'_> {
    fn chunk(&mut self) -> Parsed {
        self.tok = self.lex.next()?;
        self.next = self.lex.next()?;
        self.block()?;
        if self.tok.kind != Kind::End {
            return None;
        }
        self.blank();
        Some(())
    }

    fn put(&mut self, text: &[u8]) {
        self.out.extend_from_slice(text);
    }

    /// Writes the blanks before the token at hand.
    fn blank(&mut self) {
        if !self.tok.block_comment {
            self.put(self.tok.blank);
            return;
        }
        let blank = self.tok.blank;
        let mut i = 0;
        while i < blank.len() {
            let rest = &blank[i..];
            if rest.starts_with(b"/*") {
                let end = memchr::memmem::find(&rest[2..], b"*/").map_or(rest.len(), |e| e + 4);
                self.out.push(b' ');
                self.out.extend(rest[..end].iter().filter(|c| **c == b'\n'));
                i += end;
            } else if rest.starts_with(b"--") {
                let mut lex = Lexer { src: rest, at: 2 };
                let end = match lex.long_open().map(|n| lex.long(n)) {
                    Some(_) => lex.at,
                    None => memchr::memchr(b'\n', rest).unwrap_or(rest.len()),
                };
                self.out.extend_from_slice(&rest[..end]);
                i += end;
            } else {
                self.out.push(rest[0]);
                i += 1;
            }
        }
    }

    /// Drops the token at hand.
    fn skip(&mut self) -> Parsed {
        self.tok = std::mem::replace(&mut self.next, self.lex.next()?);
        Some(())
    }

    /// Writes the token at hand and moves on.
    fn take(&mut self) -> Parsed {
        self.blank();
        self.put(self.tok.text);
        self.skip()
    }

    fn expect(&mut self, text: &[u8]) -> Parsed {
        if self.tok.is(text) { self.take() } else { None }
    }

    fn accept(&mut self, text: &[u8]) -> Parsed<bool> {
        let found = self.tok.is(text);
        if found {
            self.take()?;
        }
        Some(found)
    }

    fn name(&mut self) -> Parsed {
        if self.tok.kind == Kind::Name { self.take() } else { None }
    }

    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        if self.depth == MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    fn block(&mut self) -> Parsed {
        self.deeper(|p| {
            while p.tok.kind != Kind::End && !["end", "else", "elseif", "until"].iter().any(|k| p.tok.is(k.as_bytes())) {
                if p.accept(b"return")? {
                    let over = p.tok.kind == Kind::End || ["end", "else", "elseif", "until", ";"].iter().any(|k| p.tok.is(k.as_bytes()));
                    if !over {
                        p.expressions()?;
                    }
                    p.accept(b";")?;
                    break;
                }
                p.statement()?;
            }
            Some(())
        })
    }

    fn statement(&mut self) -> Parsed {
        if self.tok.kind != Kind::Keyword {
            return match self.tok.text {
                b";" => self.take(),
                b"::" => {
                    self.take()?;
                    self.name()?;
                    self.expect(b"::")
                }
                _ => self.expression_statement(),
            };
        }
        let word = self.tok.text;
        self.take()?;
        match word {
            b"break" => Some(()),
            b"goto" => self.name(),
            b"do" => {
                self.block()?;
                self.expect(b"end")
            }
            b"while" => {
                self.expression()?;
                self.expect(b"do")?;
                self.block()?;
                self.expect(b"end")
            }
            b"repeat" => {
                self.block()?;
                self.expect(b"until")?;
                self.expression()
            }
            b"if" => loop {
                self.expression()?;
                self.expect(b"then")?;
                self.block()?;
                if self.accept(b"elseif")? {
                    continue;
                }
                if self.accept(b"else")? {
                    self.block()?;
                }
                return self.expect(b"end");
            },
            b"for" => {
                self.name()?;
                while self.accept(b",")? {
                    self.name()?;
                }
                if !self.accept(b"=")? {
                    self.expect(b"in")?;
                }
                self.expressions()?;
                self.expect(b"do")?;
                self.block()?;
                self.expect(b"end")
            }
            b"function" => {
                self.name()?;
                while self.accept(b".")? {
                    self.name()?;
                }
                if self.accept(b":")? {
                    self.name()?;
                }
                self.function_body()
            }
            b"local" => self.local(),
            _ => None,
        }
    }

    fn local(&mut self) -> Parsed {
        if self.accept(b"function")? {
            self.name()?;
            return self.function_body();
        }
        let mut names = Vec::new();
        loop {
            names.push(self.tok.text);
            self.name()?;
            if self.accept(b"<")? {
                self.name()?;
                self.expect(b">")?;
            }
            if !self.accept(b",")? {
                break;
            }
        }
        if self.accept(b"=")? {
            return self.expressions();
        }
        if !self.tok.is(b"in") {
            return Some(());
        }
        self.blank();
        self.skip()?;
        self.put(b"= (function(__t) return ");
        for (i, n) in names.iter().enumerate() {
            if i > 0 {
                self.put(b", ");
            }
            self.put(b"__t.");
            self.put(n);
        }
        self.put(b" end)(");
        self.expression()?;
        self.put(b")");
        Some(())
    }

    fn expressions(&mut self) -> Parsed {
        self.expression()?;
        while self.accept(b",")? {
            self.expression()?;
        }
        Some(())
    }

    fn expression(&mut self) -> Parsed {
        self.deeper(|p| loop {
            while ["not", "-", "#", "~"].iter().any(|o| p.tok.is(o.as_bytes())) {
                p.take()?;
            }
            p.simple()?;
            const BINARY: [&str; 21] =
                ["+", "-", "*", "/", "//", "%", "^", "..", "<<", ">>", "&", "|", "~", "==", "~=", "<", ">", "<=", ">=", "and", "or"];
            if !BINARY.iter().any(|o| p.tok.is(o.as_bytes())) {
                return Some(());
            }
            p.take()?;
        })
    }

    fn simple(&mut self) -> Parsed {
        match self.tok.kind {
            Kind::Value | Kind::Str => self.take(),
            Kind::Hash => {
                self.blank();
                let hash = joaat(&self.tok.text[1..self.tok.text.len() - 1]);
                self.skip()?;
                // `a-`x`` must not turn into a comment, and Lua would read a `)` before a `(` on the next line as a call.
                let text = match hash {
                    0.. => hash.to_string(),
                    _ if self.tok.is(b"^") => format!("({hash})"),
                    _ => format!(" {hash}"),
                };
                self.put(text.as_bytes());
                Some(())
            }
            _ if self.tok.is(b"{") => self.table(),
            _ if self.tok.is(b"function") => {
                self.take()?;
                self.function_body()
            }
            _ => self.prefix(false).map(|_| ()),
        }
    }

    fn table(&mut self) -> Parsed {
        self.expect(b"{")?;
        while !self.tok.is(b"}") {
            if self.tok.is(b"[") {
                self.take()?;
                self.expression()?;
                self.expect(b"]")?;
                self.expect(b"=")?;
                self.expression()?;
            } else if self.tok.is(b".") && self.next.kind == Kind::Name {
                self.blank();
                self.skip()?;
                self.name()?;
                self.put(b" = true");
            } else {
                if self.tok.kind == Kind::Name && self.next.is(b"=") {
                    self.take()?;
                    self.take()?;
                }
                self.expression()?;
            }
            if !self.accept(b",")? && !self.accept(b";")? {
                break;
            }
        }
        self.expect(b"}")
    }

    fn function_body(&mut self) -> Parsed {
        self.expect(b"(")?;
        let outer = std::mem::replace(&mut self.varargs, false);
        while !self.tok.is(b")") {
            if self.accept(b"...")? {
                self.varargs = true;
            } else {
                self.name()?;
            }
            if !self.accept(b",")? {
                break;
            }
        }
        self.expect(b")")?;
        self.block()?;
        self.varargs = outer;
        self.expect(b"end")
    }

    fn arguments(&mut self) -> Parsed {
        if self.tok.kind == Kind::Str {
            return self.take();
        }
        if self.tok.is(b"{") {
            return self.table();
        }
        self.expect(b"(")?;
        if !self.tok.is(b")") {
            self.expressions()?;
        }
        self.expect(b")")
    }

    /// A name or `(expression)` and what follows it. With `?` in it, it is written as a function that is called at
    /// once, or for a `statement` as a block; [`Ends::Paren`] then, which nothing can be assigned to.
    fn prefix(&mut self, statement: bool) -> Parsed<Ends> {
        self.blank();
        self.tok.blank = b"";
        self.tok.block_comment = false;
        let start = self.out.len();
        let mut ends = Ends::Name;
        if self.tok.is(b"(") {
            self.take()?;
            self.expression()?;
            self.expect(b")")?;
            ends = Ends::Paren;
        } else {
            self.name()?;
        }
        // Where each `?` was.
        let mut marks = Vec::new();
        let plain_name = ends == Ends::Name;
        let mut calls = false;
        loop {
            let asked = self.tok.is(b"?");
            if asked {
                self.blank();
                self.skip()?;
                marks.push(self.out.len());
            }
            if self.tok.kind != Kind::Str && ![".", "[", ":", "(", "{"].iter().any(|s| self.tok.is(s.as_bytes())) {
                if asked {
                    return None;
                }
                break;
            }
            self.blank();
            self.tok.blank = b"";
            self.tok.block_comment = false;
            let at = self.out.len();
            if self.tok.is(b".") {
                self.take()?;
                self.name()?;
                ends = Ends::Index(at);
            } else if self.tok.is(b"[") {
                self.take()?;
                self.expression()?;
                self.expect(b"]")?;
                ends = Ends::Index(at);
            } else {
                if self.accept(b":")? {
                    self.name()?;
                }
                self.arguments()?;
                ends = Ends::Call;
                calls = true;
            }
        }
        let Some(&first) = marks.first() else { return Some(ends) };
        let chain = self.out.split_off(start);
        let object = &chain[..first - start];
        let ends_at = marks.iter().skip(1).copied().chain([start + chain.len()]);
        let mut parts: Vec<&[u8]> = marks.iter().zip(ends_at).map(|(a, b)| &chain[a - start..b - start]).collect();
        let last = parts.pop()?;
        let varargs = self.varargs && memchr::memmem::find(&chain[first - start..], b"...").is_some();
        if statement {
            if ends != Ends::Call {
                return None;
            }
            self.put(b"do local __t = ");
            self.put(object);
            for part in parts {
                self.put(b" if __t then __t = __t");
                self.put(part);
            }
            self.put(b" if __t then __t");
            self.put(last);
            self.put(&b" end".repeat(marks.len() + 1));
        } else if plain_name && !calls && marks.len() == 1 && !object.iter().any(|c| matches!(c, b'\n' | b'(')) && memchr::memmem::find(object, b"--").is_none() {
            // Written twice. Never with a `(` in it: a chain in the key would double again at every level.
            self.put(b"(");
            self.put(object);
            self.put(b" and ");
            self.put(object);
            self.put(last);
            self.put(b")");
        } else {
            self.put(if varargs { b"(function(__t, ...) " } else { b"(function(__t) " });
            for part in parts {
                self.put(b"if __t then __t = __t");
                self.put(part);
                self.put(b" ");
            }
            self.put(b"if __t then return __t");
            self.put(last);
            self.put(&b" end".repeat(marks.len()));
            self.put(b" return __t end)(");
            self.put(object);
            self.put(if varargs { b", ...)" } else { b")" });
        }
        Some(Ends::Paren)
    }

    fn expression_statement(&mut self) -> Parsed {
        self.blank();
        self.tok.blank = b"";
        self.tok.block_comment = false;
        let start = self.out.len();
        let ends = self.prefix(true)?;
        if let Some(op) = compound(self.tok.text).filter(|_| self.tok.kind == Kind::Op) {
            let target = self.out.split_off(start);
            // Written twice, unless that would call something twice, or carry a line or a comment along.
            let once = target.iter().any(|c| matches!(c, b'(' | b'\n' | b'"' | b'\'' | b'{')) || [&b"--"[..], b"[[", b"[="].iter().any(|s| memchr::memmem::find(&target, s).is_some());
            match ends {
                Ends::Name | Ends::Index(_) if !once => {
                    self.put(&target);
                    self.blank();
                    self.put(b"= ");
                    self.put(&target);
                }
                Ends::Index(at) => {
                    let (object, key) = target.split_at(at - start);
                    self.put(b"do local __t, __k = ");
                    self.put(object);
                    self.put(b", ");
                    if key[0] == b'[' {
                        self.put(b"(");
                        self.put(&key[1..key.len() - 1]);
                        self.put(b")");
                    } else {
                        if key[1..].iter().any(|c| !c.is_ascii_alphanumeric() && *c != b'_') {
                            return None; // blanks after the dot
                        }
                        self.put(b"\"");
                        self.put(&key[1..]);
                        self.put(b"\"");
                    }
                    self.blank();
                    self.put(b"; __t[__k] = __t[__k]");
                }
                _ => return None,
            }
            self.put(b" ");
            self.put(op);
            self.put(b" (");
            self.skip()?;
            self.expression()?;
            self.put(if once { b") end" } else { b");" });
            return Some(());
        }
        if ends == Ends::Call || (ends == Ends::Paren && self.out[start..].starts_with(b"do local")) {
            return Some(());
        }
        while self.accept(b",")? {
            self.prefix(false)?;
        }
        self.expect(b"=")?;
        self.expressions()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::{Lua, MultiValue};

    /// What `src` returns, as text.
    fn run(src: &str) -> String {
        let lua = Lua::new();
        let out = plain(src.as_bytes());
        assert_eq!(out.iter().filter(|c| **c == b'\n').count(), src.matches('\n').count(), "lines moved");
        match lua.load(&out[..]).set_name("=t").eval::<MultiValue>() {
            Ok(v) => v.iter().map(|v| v.to_string().unwrap()).collect::<Vec<_>>().join(" "),
            Err(e) => panic!("{e}\n{}", String::from_utf8_lossy(&out)),
        }
    }

    #[test]
    fn hashes_are_what_get_hash_key_gives() {
        assert_eq!(joaat(b"WEAPON_PISTOL"), 0x1B06_D571);
        assert_eq!(joaat(b"weapon_unarmed") as u32, 0xA271_9263);
        assert_eq!(run("local a = 1 return `WEAPON_pistol`, a-`weapon_unarmed`, ({ [`a b`] = 3 })[`a b`]"), format!("{} {} 3", 0x1B06_D571, 1 - i64::from(joaat(b"weapon_unarmed"))));
    }

    #[test]
    fn compound_assignments() {
        assert_eq!(run("local a, t = 2, { n = 1, s = 'x' } a += 3 * 2 t.n -= a t['n'] *= 2 + 1 t.s ..= 'y' .. 1 return a, t.n, t.s"), "8 -21 xy1");
        assert_eq!(run("local a = 7 a //= 2 a ^= 2 a /= 2 a %= 4 return a"), "0.5");
        assert_eq!(run("local a = 1 a <<= 4 a |= 3 a &= 18 a >>= 1 return a"), "9");
        // The object and key are worked out once.
        assert_eq!(run("local n, t = 0, { 5, 6 } local function f() n += 1 return t end\nf()[f()[1] - 4] += 10\nf().x = 1 f().x\n+= 1 return n, t[1], t.x"), "4 15 2");
        assert_eq!(run("local i, t = 1, { 1, 2 } t[i] += t[i + 1] t[ -- which\n i ] += 1 return t[1]"), "4");
    }

    #[test]
    fn safe_navigation() {
        assert_eq!(run("local a, t = nil, { b = { c = 5 }, f = function(self, x, ...) return x, ... end } return a?.b.c.d, t?.b?.c, t.x?.y, t?.b.c, t?['b']['c'], (false)?.x"), "nil 5 nil 5 5 false");
        assert_eq!(run("local t = { f = function(self, x, ...) return x, ... end } local function g(...) return t?:f(...) end return t.no?:f(1), g(1, 2, 3)"), "nil 1 2 3");
        assert_eq!(run("local t, n = { f = function(x) return x end }, 0 local function get() n += 1 return t end\nlocal function h() return get()?.f(function(...) return ... end)(7) end return h(), n"), "7 1");
        assert_eq!(run("local n = 0 local t = { add = function() n += 1 end, in_ = {} } t?.add() t.nope?.add() t?.in_?.nope?.add()\nt?.add() return n"), "2");
        assert_eq!(run("local t = {} return (t?.x?.y or 4) + 1, #(t?.z or 'abc')"), "5 3");
    }

    #[test]
    fn a_line_may_start_with_a_bracket() {
        assert_eq!(run("local x, n = 1, 0 local function f() n += 1 return n end\nx += 1\n(function() f() end)()\nlocal h = `weapon_unarmed`\n(function() f() end)() return x, n, h, 3 < `weapon_unarmed`, `weapon_unarmed` ^ 0"),
            format!("2 2 {} false 1", joaat(b"weapon_unarmed")));
        assert_eq!(run("local a = { b = 4 } local c = a -- which\n?.b return c"), "4");
        assert_eq!(run("local n, t = 0, { 1 } local function f() n = n + 1 return 1 end t[f[[x]]] += 1 t[f[=[x]=]] += 1 return n, t[1]"), "2 3");
        assert_eq!(run("local t = { a = 1, b = 2 } local a <const>, b in t return a, b"), "1 2");
    }

    #[test]
    fn unpacking_sets_and_comments() {
        assert_eq!(run("local t = { a = 1, b = 2 } local a, b in t local t in { t = 'inner' } return a, b, t"), "1 2 inner");
        assert_eq!(run("local s = { .a, .b, c = 3, 4; .5 } return s.a, s.b, s.c, s[1], s[2]"), "true true 3 4 0.5");
        assert_eq!(run("local a = 1 /* one\n two */ + 2 -- /* not\n --[[ `x` */ ]] return a --[==[ ]] ]==]"), "3");
    }

    #[test]
    fn plain_lua_is_left_alone() {
        for s in [
            "return '`a` += ?.b', \"/* */\", [[ a?.b ]], [==[ `x` ]==] -- `c` += /*",
            "local a <const>, b <close> = 1 for k, v in pairs({}) do goto out end ::out:: return a ~= b, 5 // 2, 1 .. ''",
            "local function f(...) return ... end return f'x', f{ 1 }, f[[y]], a.b['c'] == 0x1e+1, 1e+5, 3 .. 4",
            "local s = 'a\\\nb\\z\n  c' return s",
        ] {
            assert!(matches!(plain(s.as_bytes()), Cow::Borrowed(_)), "{s}");
        }
        // The rest of a script with additions in it goes through the parser unchanged.
        let all = "local x = `a`\nlocal function f(a, ...) while a do break end repeat local z = 1 until z end\nfunction f2() end t = {} function t.a.b:c(...) if a then return elseif b then return 1, 2; else x = 1, 2 end end\n\
            for i = 1, 2, 3 do end for k, v in next, {} do ; end goto l ::l:: a.b[1], c = -1, not #x ~ ~y local z <const> = function() end f'x':g{}[1](2).h = 0x.1p-3 .. 1e-5 return f(...)";
        let hash = joaat(b"a").to_string();
        assert_eq!(String::from_utf8_lossy(&plain(all.as_bytes())), all.replace("`a`", &if hash.starts_with('-') { format!(" {hash}") } else { hash }));
    }

    #[test]
    fn what_cant_be_read_is_left_to_lua() {
        for s in ["x += ", "`a", "a?", "a?.b = 1", "f() += 1", "x = `a` end", "/* open", "return a?.b +", "local a in", "{ .a }", "x = 'a\n' `b`", "\\ `a`", "x += 1 \u{e9}"] {
            assert!(matches!(plain(s.as_bytes()), Cow::Borrowed(_)), "{s}");
        }
        for deep in ["(", "{", "-(", "f(", "function() return ", "a?.b(", "do "] {
            let s = format!("x += {}", deep.repeat(50_000));
            assert!(matches!(plain(s.as_bytes()), Cow::Borrowed(_)));
        }
    }

    /// Client scripts come from servers, and this text is outside the resource's memory limit.
    #[test]
    fn nested_chains_dont_double_in_length() {
        for (open, close) in [("a[", "]?.c"), ("a[", "]?.c?.d"), ("a?.b(", ")"), ("a[(", ")]?.c")] {
            let len = |n: usize| {
                let s = format!("return {}b{}", open.repeat(n), close.repeat(n));
                let out = plain(s.as_bytes());
                assert!(matches!(out, Cow::Owned(_)), "{s}");
                out.len()
            };
            assert!(len(40) < 5 * len(10), "{open}{close}");
        }
        assert_eq!(run("local a, b = { x = { c = 'y' }, y = { c = 'z' } }, 'x' return a[a[b]?.c]?.c, a[a[1]?.c or 'x']?.c"), "z y");
    }

    #[test]
    fn any_mix_of_tokens_ends_and_keeps_its_lines() {
        let parts = ["a", "?.", "b", "+=", "1", "(", ")", "`h`", "{", "}", ".", ",", "local", "in", "=", "\n", "function", "end", "...", "[", "]", ":", "?", "'s'", "/* \n */", "--x\n", "return", "do", "and"];
        let mut seed = 12345u32;
        let mut read = 0;
        for _ in 0..40_000 {
            let mut s = String::new();
            for _ in 0..seed % 12 + 3 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                s.push_str(parts[(seed >> 16) as usize % parts.len()]);
                s.push(' ');
            }
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let out = plain(s.as_bytes());
            if let Cow::Owned(o) = &out {
                read += 1;
                assert_eq!(o.iter().filter(|c| **c == b'\n').count(), s.matches('\n').count(), "{s}");
            }
        }
        assert!(read > 20, "{read}");
    }
}
