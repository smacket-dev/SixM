//! `mysql_connection_string` stays out of backups: a zip that gets around must not open the database. In a `.cfg` file
//! [`strip`] leaves [`MARK`] in its place, and a restore puts the server's current one back ([`fill`]).

/// In the place of the connection string.
pub const MARK: &str = "\"<not kept in backups>\"";

/// Where the value behind the convar's name is in `line`, whatever command it follows and also in a comment.
fn value_at(line: &[u8]) -> Option<std::ops::Range<usize>> {
    let name = sixm_lua::DATABASE_CONVAR.as_bytes();
    let word = |c: Option<&u8>| c.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'));
    let at = line.windows(name.len()).enumerate()
        .position(|(i, w)| w.eq_ignore_ascii_case(name) && !word(line.get(i + name.len())) && !(i > 0 && word(line.get(i - 1))))?;
    let mut start = at + name.len();
    if line.get(start) == Some(&b'"') {
        start += 1; // the name was quoted
    }
    start += line[start..].iter().take_while(|c| c.is_ascii_whitespace()).count();
    let end = line.len() - line.iter().rev().take_while(|c| c.is_ascii_whitespace()).count();
    if start >= end || &line[start..end] == b"\"\"" {
        return None;
    }
    // A comment may only speak of it.
    let v = &line[start..end];
    let looks_so = matches!(v[0], b'"' | b'\'') || v.contains(&b'=') || v.windows(3).any(|w| w == b"://") || !v.iter().any(u8::is_ascii_whitespace);
    (looks_so || !comment(&line[..at])).then_some(start..end)
}

/// Whether what follows `before` on its line is a comment.
fn comment(before: &[u8]) -> bool {
    before.contains(&b'#') || before.windows(2).any(|w| w == b"//")
}

/// `text` with `with(value)` in place of every value. `None`: nothing changed.
fn replace(text: &[u8], mut with: impl FnMut(&[u8], &[u8]) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut changed = false;
    for line in text.split_inclusive(|c| *c == b'\n') {
        match value_at(line).and_then(|at| with(&line[..at.start], &line[at.clone()]).map(|v| (at, v))) {
            Some((at, v)) => {
                changed = true;
                out.extend([&line[..at.start], &v, &line[at.end..]].concat());
            }
            None => out.extend(line),
        }
    }
    changed.then_some(out)
}

/// `text` without the connection string. `None`: it has none.
pub fn strip(text: &[u8]) -> Option<Vec<u8>> {
    replace(text, |_, _| Some(MARK.into()))
}

/// `text` with `value` where [`strip`] took one out of a setting; comments stay without. `None`: nothing was.
pub fn fill(text: &[u8], value: &[u8]) -> Option<Vec<u8>> {
    replace(text, |before, v| (v.starts_with(MARK.as_bytes()) && !comment(before)).then(|| value.to_vec()))
}

/// The connection string a `.cfg` file sets, as it is written there. A comment sets none.
pub fn value(text: &[u8]) -> Option<Vec<u8>> {
    let one = |l: &[u8]| value_at(l).filter(|at| !comment(&l[..at.start])).map(|at| l[at].to_vec());
    text.split(|c| *c == b'\n').filter_map(one).rfind(|v| !v.starts_with(MARK.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_string_goes_and_comes_back() {
        let text = b"\xef\xbb\xbfset a 1\r\nset mysql_connection_string \"mysql://u:s3cret@h/d\" # old: s3cret\r\n# SETR \"MySQL_Connection_String\" 'user=u;password=s3cret'\nmysql_connection_string s3cret\nset mysql_connection_string \"\"\nensure oxmysql";
        let out = strip(text).unwrap();
        let shown = String::from_utf8_lossy(&out);
        assert!(!shown.contains("s3cret") && shown.contains(&format!("set mysql_connection_string {MARK}\r\n# SETR")) && shown.ends_with("string \"\"\nensure oxmysql"), "{shown}");
        assert_eq!(strip(b"ensure chat\n"), None);
        assert_eq!(value(b"set mysql_connection_string \"a\"\n#set mysql_connection_string \"b\"\n").unwrap(), b"\"a\"");
        assert_eq!(value(&out), None);
        let back = fill(&strip(b"set mysql_connection_string \"x\" \r\nset b 2\n").unwrap(), b"\"new\"").unwrap();
        assert_eq!(back, b"set mysql_connection_string \"new\" \r\nset b 2\n");
        assert_eq!(fill(b"set mysql_connection_string \"kept\"\n", b"new"), None);
    }

    #[test]
    fn other_lines_stay_as_they_are() {
        for text in ["# mysql_connection_string goes into secrets.cfg\n", "set mysql_connection_string_logs \"on\"\n", "set my.mysql_connection_string 1\n"] {
            assert_eq!(strip(text.as_bytes()), None, "{text}");
        }
        // An old login in a comment goes too, but the new one doesn't come into it.
        let out = strip(b"# mysql_connection_string mysql://u:s3cret@h/d\n").unwrap();
        assert!(!String::from_utf8_lossy(&out).contains("s3cret"));
        assert_eq!((fill(&out, b"new"), value(b"set a 1 # mysql_connection_string \"b\"")), (None, None));
    }
}
