//! `mysql_connection_string` stays out of backups: a zip that gets around must not open the database. In a `.cfg` file
//! [`strip`] leaves [`MARK`] in its place, and a restore puts the server's current one back ([`fill`]).

/// In the place of the connection string.
pub const MARK: &str = "\"<not kept in backups>\"";

/// Where the value behind the convar's name is in `line`, whatever command it follows and also in a comment.
fn value_at(line: &[u8]) -> Option<std::ops::Range<usize>> {
    let name = sixm_lua::DATABASE_CONVAR.as_bytes();
    let mut start = line.windows(name.len()).position(|w| w.eq_ignore_ascii_case(name))? + name.len();
    if line.get(start) == Some(&b'"') {
        start += 1; // the name was quoted
    }
    start += line[start..].iter().take_while(|c| c.is_ascii_whitespace()).count();
    let end = line.len() - line.iter().rev().take_while(|c| c.is_ascii_whitespace()).count();
    (start < end && &line[start..end] != b"\"\"").then_some(start..end)
}

/// `text` with `with(value)` in place of every value. `None`: nothing changed.
fn replace(text: &[u8], mut with: impl FnMut(&[u8]) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut changed = false;
    for line in text.split_inclusive(|c| *c == b'\n') {
        match value_at(line).and_then(|at| with(&line[at.clone()]).map(|v| (at, v))) {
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
    replace(text, |_| Some(MARK.into()))
}

/// `text` with `value` where [`strip`] took one out. `None`: nothing was.
pub fn fill(text: &[u8], value: &[u8]) -> Option<Vec<u8>> {
    replace(text, |v| v.starts_with(MARK.as_bytes()).then(|| value.to_vec()))
}

/// The connection string a `.cfg` file sets, as it is written there. A comment sets none.
pub fn value(text: &[u8]) -> Option<Vec<u8>> {
    let set = |l: &&[u8]| !l.trim_ascii_start().starts_with(b"#") && !l.trim_ascii_start().starts_with(b"//");
    text.split(|c| *c == b'\n').filter(set).filter_map(|l| Some(l[value_at(l)?].to_vec())).rfind(|v| !v.starts_with(MARK.as_bytes()))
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
}
