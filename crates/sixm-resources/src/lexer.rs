//! Tokenizer for the declarative subset of Lua used by resource manifests.

use crate::diag::Diagnostic;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Name(String),
    Str(String),
    /// Numeric literal, kept as written after validation.
    Num(String),
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Assign,
    /// Any other character or operator. The parser refuses these with a clear error.
    Other(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
}

pub fn tokenize(src: &str) -> Result<Vec<Token>, Diagnostic> {
    let mut lx = Lexer { s: src.as_bytes(), src, i: 0, line: 1 };
    // Skip a UTF-8 byte order mark and a leading shebang line, as Lua does.
    if src.starts_with('\u{feff}') {
        lx.i = 3;
    }
    if lx.peek(0) == Some(b'#') {
        while let Some(c) = lx.peek(0) {
            if c == b'\n' {
                break;
            }
            lx.i += 1;
        }
    }
    let mut out = Vec::new();
    while let Some(t) = lx.next()? {
        out.push(t);
    }
    Ok(out)
}

struct Lexer<'a> {
    s: &'a [u8],
    src: &'a str,
    i: usize,
    line: u32,
}

impl Lexer<'_> {
    fn peek(&self, off: usize) -> Option<u8> {
        self.s.get(self.i + off).copied()
    }

    fn err(&self, line: u32, msg: impl Into<String>) -> Diagnostic {
        Diagnostic::error(msg).at_line(line)
    }

    fn next(&mut self) -> Result<Option<Token>, Diagnostic> {
        loop {
            let Some(c) = self.peek(0) else { return Ok(None) };
            match c {
                b'\n' => {
                    self.line += 1;
                    self.i += 1;
                }
                b' ' | b'\t' | b'\r' | 0x0b | 0x0c => self.i += 1,
                b'-' if self.peek(1) == Some(b'-') => {
                    self.i += 2;
                    if self.peek(0) == Some(b'[') {
                        if let Some(level) = self.long_bracket_level() {
                            let start = self.line;
                            self.long_body(level)
                                .map_err(|_| self.err(start, "unfinished long comment"))?;
                            continue;
                        }
                    }
                    while let Some(c) = self.peek(0) {
                        if c == b'\n' {
                            break;
                        }
                        self.i += 1;
                    }
                }
                _ => break,
            }
        }
        let line = self.line;
        let c = self.peek(0).unwrap();
        let single = |t: Tok| Token { tok: t, line };
        let tok = match c {
            b'{' => single(Tok::LBrace),
            b'}' => single(Tok::RBrace),
            b'(' => single(Tok::LParen),
            b')' => single(Tok::RParen),
            b']' => single(Tok::RBracket),
            b',' => single(Tok::Comma),
            b';' => single(Tok::Semi),
            b'=' if self.peek(1) != Some(b'=') => single(Tok::Assign),
            b'[' => {
                if let Some(level) = self.long_bracket_level() {
                    let text = self.long_body(level).map_err(|_| self.err(line, "unfinished long string"))?;
                    return Ok(Some(Token { tok: Tok::Str(text), line }));
                }
                single(Tok::LBracket)
            }
            b'\'' | b'"' => return self.short_string(c).map(Some),
            b'0'..=b'9' => return self.number().map(Some),
            b'.' if matches!(self.peek(1), Some(b'0'..=b'9')) => return self.number().map(Some),
            c if c == b'_' || c.is_ascii_alphabetic() => {
                let start = self.i;
                while matches!(self.peek(0), Some(c) if c == b'_' || c.is_ascii_alphanumeric()) {
                    self.i += 1;
                }
                return Ok(Some(Token { tok: Tok::Name(self.src[start..self.i].to_string()), line }));
            }
            _ => {
                // Report the whole UTF-8 character (or a two-character operator) as written.
                let ch = self.src[self.i..].chars().next().unwrap();
                let mut text = ch.to_string();
                self.i += ch.len_utf8();
                if let Some(n) = self.peek(0) {
                    let pair = [c, n];
                    if matches!(&pair, b".." | b"==" | b"~=" | b"<=" | b">=" | b"::" | b"//") {
                        text.push(n as char);
                        self.i += 1;
                    }
                }
                return Ok(Some(Token { tok: Tok::Other(text), line }));
            }
        };
        self.i += 1;
        Ok(Some(tok))
    }

    /// If the input at `i` is `[`, `=`*, `[`, consumes it and returns the number of `=`.
    fn long_bracket_level(&mut self) -> Option<usize> {
        debug_assert_eq!(self.peek(0), Some(b'['));
        let mut j = 1;
        while self.peek(j) == Some(b'=') {
            j += 1;
        }
        if self.peek(j) == Some(b'[') {
            self.i += j + 1;
            Some(j - 1)
        } else {
            None
        }
    }

    /// Reads the body of a long bracket up to `]`, `=`*level, `]`.
    fn long_body(&mut self, level: usize) -> Result<String, ()> {
        // A newline right after the opening bracket is not part of the string.
        if self.peek(0) == Some(b'\r') {
            self.i += 1;
        }
        if self.peek(0) == Some(b'\n') {
            self.i += 1;
            self.line += 1;
        }
        let start = self.i;
        loop {
            match self.peek(0) {
                None => return Err(()),
                Some(b']') => {
                    let mut j = 1;
                    while self.peek(j) == Some(b'=') {
                        j += 1;
                    }
                    if j - 1 == level && self.peek(j) == Some(b']') {
                        let text = self.src[start..self.i].to_string();
                        self.i += j + 1;
                        return Ok(text);
                    }
                    self.i += 1;
                }
                Some(b'\n') => {
                    self.line += 1;
                    self.i += 1;
                }
                Some(_) => self.i += 1,
            }
        }
    }

    fn short_string(&mut self, quote: u8) -> Result<Token, Diagnostic> {
        let line = self.line;
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(c) = self.peek(0) else {
                return Err(self.err(line, "unfinished string"));
            };
            self.i += 1;
            match c {
                b'\n' => return Err(self.err(line, "unfinished string (line break inside quotes)")),
                c if c == quote => break,
                b'\\' => {
                    let Some(e) = self.peek(0) else {
                        return Err(self.err(line, "unfinished string"));
                    };
                    self.i += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'a' => out.push(7),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'v' => out.push(11),
                        b'\\' | b'\'' | b'"' => out.push(e),
                        b'\n' => {
                            self.line += 1;
                            out.push(b'\n');
                        }
                        b'z' => {
                            while let Some(c) = self.peek(0) {
                                if !c.is_ascii_whitespace() {
                                    break;
                                }
                                if c == b'\n' {
                                    self.line += 1;
                                }
                                self.i += 1;
                            }
                        }
                        b'x' => {
                            let hex = self.src.get(self.i..self.i + 2).unwrap_or("");
                            let v = u8::from_str_radix(hex, 16)
                                .map_err(|_| self.err(self.line, "invalid \\x escape in string"))?;
                            out.push(v);
                            self.i += 2;
                        }
                        b'0'..=b'9' => {
                            let mut v: u32 = (e - b'0') as u32;
                            for _ in 0..2 {
                                match self.peek(0) {
                                    Some(d @ b'0'..=b'9') => {
                                        v = v * 10 + (d - b'0') as u32;
                                        self.i += 1;
                                    }
                                    _ => break,
                                }
                            }
                            if v > 255 {
                                return Err(self.err(self.line, "decimal escape too large in string"));
                            }
                            out.push(v as u8);
                        }
                        b'u' => {
                            let rest = &self.src[self.i..];
                            let close = rest.find('}');
                            let ok = rest.starts_with('{') && close.is_some();
                            let ch = ok
                                .then(|| u32::from_str_radix(&rest[1..close.unwrap()], 16).ok())
                                .flatten()
                                .and_then(char::from_u32)
                                .ok_or_else(|| self.err(self.line, "invalid \\u{...} escape in string"))?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                            self.i += close.unwrap() + 1;
                        }
                        other => {
                            return Err(self.err(
                                self.line,
                                format!("invalid escape \\{} in string", other as char),
                            ))
                        }
                    }
                }
                c => out.push(c),
            }
        }
        let text = String::from_utf8(out).map_err(|_| self.err(line, "string is not valid UTF-8"))?;
        Ok(Token { tok: Tok::Str(text), line })
    }

    fn number(&mut self) -> Result<Token, Diagnostic> {
        let line = self.line;
        let start = self.i;
        let hex = self.peek(0) == Some(b'0') && matches!(self.peek(1), Some(b'x' | b'X'));
        if hex {
            self.i += 2;
        }
        loop {
            match self.peek(0) {
                Some(c) if c.is_ascii_alphanumeric() || c == b'.' || c == b'_' => self.i += 1,
                Some(b'+' | b'-')
                    if !hex && matches!(self.s[self.i - 1], b'e' | b'E') =>
                {
                    self.i += 1
                }
                _ => break,
            }
        }
        let text = &self.src[start..self.i];
        let valid = if hex {
            text.len() > 2 && i64::from_str_radix(&text[2..], 16).is_ok()
        } else {
            text.parse::<f64>().is_ok()
        };
        if !valid {
            return Err(self.err(line, format!("invalid number `{text}`")));
        }
        Ok(Token { tok: Tok::Num(text.to_string()), line })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(s: &str) -> Vec<Tok> {
        tokenize(s).unwrap().into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn strings_and_comments() {
        assert_eq!(
            toks("-- hi\nfx 'a\\'b' --[[ long\n comment ]] \"c\\n\" [==[\nx]]y]==]"),
            vec![
                Tok::Name("fx".into()),
                Tok::Str("a'b".into()),
                Tok::Str("c\n".into()),
                Tok::Str("x]]y".into()),
            ]
        );
    }

    #[test]
    fn line_numbers_follow_newlines() {
        let t = tokenize("a\n--[[\n\n]]\nb [[\nq\n]] c").unwrap();
        assert_eq!(t.iter().map(|t| t.line).collect::<Vec<_>>(), vec![1, 5, 5, 7]);
    }

    #[test]
    fn numbers_and_operators() {
        assert_eq!(
            toks("1 0x1F 2.5e-3 .. ~="),
            vec![
                Tok::Num("1".into()),
                Tok::Num("0x1F".into()),
                Tok::Num("2.5e-3".into()),
                Tok::Other("..".into()),
                Tok::Other("~=".into()),
            ]
        );
        assert!(tokenize("12abc").is_err());
    }

    #[test]
    fn unfinished_string_is_an_error() {
        let e = tokenize("x 'abc").unwrap_err();
        assert!(e.message.contains("unfinished string"));
        assert!(tokenize("x [[abc").is_err());
    }

    #[test]
    fn escapes() {
        assert_eq!(toks(r#"'\65\x42\u{43}\z   D'"#), vec![Tok::Str("ABCD".into())]);
        assert!(tokenize(r"'\q'").is_err());
    }
}
