//! The text of `sixm-server.toml`: flat `key = value` lines, `#` comments and quoted strings.
//!
//! The server reads it with its own parser (`revived_server::Config`). This crate holds what both the server and
//! the launcher need to *change* one setting: [`set`] rewrites the value on that key's line and keeps every other
//! byte, so comments, unknown keys, order and line endings survive.

use std::ops::Range;

/// `line` without a `#` comment that isn't inside a quoted string.
pub fn strip_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut esc = false;
    for (i, c) in line.char_indices() {
        match c {
            '\\' if in_str && !esc => {
                esc = true;
                continue;
            }
            '"' if !esc => in_str = !in_str,
            '#' if !in_str => return &line[..i],
            _ => {}
        }
        esc = false;
    }
    line
}

/// The text of a quoted string, or `None` when `v` isn't one.
pub fn unquote(v: &str) -> Option<String> {
    let inner = v.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                _ => return None,
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// `s` as a quoted string on one line. Control characters the format has no escape for are dropped.
pub fn quote(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The key of a `key = value` line and where its value is. `None`: a blank line, a comment or something else.
pub fn setting(line: &str) -> Option<(&str, Range<usize>)> {
    let body = strip_comment(line).trim_end_matches(['\r', '\n']);
    let eq = body.find('=')?;
    let key = body[..eq].trim();
    if key.is_empty() {
        return None;
    }
    let start = eq + 1 + (body[eq + 1..].len() - body[eq + 1..].trim_start().len());
    let end = body.trim_end().len().max(start);
    Some((key, start..end))
}

/// The last `key = value` line's value as written (a later line wins, as in the server).
pub fn raw<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().filter_map(|l| setting(l).filter(|(k, _)| *k == key).map(|(_, r)| &l[r])).last()
}

/// The last value of `key` as text: a quoted string's content, or the bare word.
pub fn get(text: &str, key: &str) -> Option<String> {
    raw(text, key).map(|v| unquote(v).unwrap_or_else(|| v.to_string()))
}

/// `text` with `key` set to `value`, which is written as given ([`quote`] a string first). The key's last line is
/// changed in place, its comment kept; without one a line is added at the end.
pub fn set(text: &str, key: &str, value: &str) -> String {
    let mut at = 0;
    let mut found = None;
    for line in text.split_inclusive('\n') {
        if let Some((k, r)) = setting(line) {
            if k == key {
                found = Some(at + r.start..at + r.end);
            }
        }
        at += line.len();
    }
    let mut out = text.to_string();
    match found {
        Some(r) => out.replace_range(r, value),
        None => {
            let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(end);
            }
            out.push_str(&format!("{key} = {value}{end}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_changes_one_value_and_nothing_else() {
        let t = "# my server\r\nport = 7777   # game port\r\n\r\nname = \"A # b\"\t# shown\r\nfuture_key = 3\r\n#name = \"old\"\r\n";
        let u = set(t, "name", &quote("New \"x\""));
        assert_eq!(u, t.replace("\"A # b\"", "\"New \\\"x\\\"\""));
        assert_eq!(get(&u, "name").as_deref(), Some("New \"x\""));
        assert_eq!(set(t, "port", "7777"), t);
        assert_eq!(set(t, "motd", "\"hi\""), format!("{t}motd = \"hi\"\r\n"));
        assert_eq!(set("a = 1", "b", "2"), "a = 1\nb = 2\n");
        assert_eq!(set("", "b", "2"), "b = 2\n");
    }

    #[test]
    fn the_last_line_of_a_key_is_the_one_that_counts() {
        let t = "port = 1\nport = 2\n";
        assert_eq!((raw(t, "port"), set(t, "port", "3").as_str()), (Some("2"), "port = 1\nport = 3\n"));
        // A prefix of another key and an empty value are not confused.
        assert_eq!(set("ports = 1\nport =\n", "port", "5"), "ports = 1\nport =5\n");
        assert_eq!(setting("# port = 1"), None);
        assert_eq!(setting(" = 1"), None);
    }

    #[test]
    fn quotes_round_trip_on_one_line() {
        for s in ["", "plain", "a\"b\\c", "tab\tnew\nline", "# not a comment", "é✓"] {
            let q = quote(s);
            assert!(!q.contains('\n'));
            assert_eq!(unquote(&q).as_deref(), Some(s));
            assert_eq!(strip_comment(&q), q);
        }
        assert_eq!(quote("a\r\u{0}b"), "\"ab\"");
    }
}
