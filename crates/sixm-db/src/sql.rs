//! Scripts' SQL and its parameters. Values never become part of the SQL: every placeholder turns into a `?` and its
//! value travels beside the statement. Only `??` puts text into it: names of columns and tables, quoted.

use mysql::Value;

/// A script's parameter.
#[derive(Clone, Debug, PartialEq)]
pub enum Param {
    Null,
    Bool(bool),
    Int(i64),
    Num(f64),
    Text(Vec<u8>),
    /// `{ 1, nil, 'a' }`, with the gaps filled in.
    List(Vec<Param>),
    /// `{ name = 'a' }`.
    Map(Vec<(String, Param)>),
}

impl Param {
    /// Roughly the bytes it takes.
    pub fn size(&self) -> usize {
        16 + match self {
            Param::Text(t) => t.len(),
            Param::List(l) => l.iter().map(Param::size).sum(),
            Param::Map(m) => m.iter().map(|(k, v)| k.len() + v.size()).sum(),
            _ => 0,
        }
    }

    fn value(&self) -> Result<Value, String> {
        Ok(match self {
            Param::Null => Value::NULL,
            Param::Bool(b) => Value::Int(i64::from(*b)),
            Param::Int(i) => Value::Int(*i),
            // LIMIT and the like take whole numbers only, and JavaScript has no others.
            Param::Num(n) if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 => Value::Int(*n as i64),
            Param::Num(n) if n.is_finite() => Value::Double(*n),
            Param::Num(_) => return Err("a parameter is not a finite number".into()),
            Param::Text(t) => Value::Bytes(t.clone()),
            Param::List(_) | Param::Map(_) => return Err("a parameter is a table: store it as text with json.encode".into()),
        })
    }
}

/// A statement ready to run.
#[derive(Debug, PartialEq)]
pub struct Bound {
    pub sql: String,
    pub values: Vec<Value>,
}

/// One piece of SQL, as far as placeholders care.
enum Piece<'a> {
    /// SQL to keep: code, a quoted string or name, or a comment the server reads.
    Text(&'a str),
    /// `?`
    Value,
    /// `??`
    Name,
    /// `@name` or `:name`, sign included.
    Named(&'a str),
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// Cuts `sql` into pieces. Comments are left out, so a question mark in one is none.
fn pieces(sql: &str) -> Vec<Piece<'_>> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut start) = (0, 0);
    while i < b.len() {
        let from = i;
        let piece = match b[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' && q != b'`' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len()); // a doubled quote starts the next string right away
                continue;
            }
            b'#' => {
                while i < b.len() && b[i] != b'\n' { i += 1; }
                Some(Piece::Text(" "))
            }
            b'-' if b.get(i + 1) == Some(&b'-') && b.get(i + 2).is_none_or(u8::is_ascii_whitespace) => {
                while i < b.len() && b[i] != b'\n' { i += 1; }
                Some(Piece::Text(" "))
            }
            b'/' if b.get(i + 1) == Some(&b'*') && !matches!(&b[i + 2..], [b'!' | b'+', ..] | [b'M', b'!', ..]) => {
                i = sql[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
                Some(Piece::Text(" "))
            }
            b'?' if b.get(i + 1) == Some(&b'?') => { i += 2; Some(Piece::Name) }
            b'?' => { i += 1; Some(Piece::Value) }
            // @@global.setting, and :: or := .
            c @ (b'@' | b':') if b.get(i + 1) == Some(&c) => { i += 2; None }
            c @ (b'@' | b':') if b.get(i + 1).is_some_and(|n| word(*n)) && !(c == b':' && i > 0 && word(b[i - 1])) => {
                i += 1;
                while i < b.len() && word(b[i]) { i += 1; }
                Some(Piece::Named(&sql[from..i]))
            }
            _ => { i += 1; None }
        };
        if let Some(p) = piece {
            if start < from { out.push(Piece::Text(&sql[start..from])); }
            out.push(p);
            start = i;
        }
    }
    if start < b.len() { out.push(Piece::Text(&sql[start..])); }
    out
}

/// A quoted name: `a.b` becomes `` `a`.`b` ``.
fn quoted(p: &Param) -> Result<String, String> {
    match p {
        Param::Text(t) => {
            let name = std::str::from_utf8(t).map_err(|_| "a name for ?? is not text")?;
            if name.is_empty() || name.len() > 256 || name.contains('\0') {
                return Err("a name for ?? is empty or too long".into());
            }
            Ok(name.split('.').map(|n| format!("`{}`", n.replace('`', "``"))).collect::<Vec<_>>().join("."))
        }
        Param::List(l) if !l.is_empty() && !l.iter().any(|p| matches!(p, Param::List(_))) => {
            Ok(l.iter().map(quoted).collect::<Result<Vec<_>, _>>()?.join(", "))
        }
        _ => Err("?? takes a column's or table's name, or a list of them".into()),
    }
}

/// A `?`'s value, or a list's: `IN (?)` takes a list, `VALUES ?` a list of lists.
fn put(p: &Param, out: &mut Bound, depth: usize) -> Result<(), String> {
    match p {
        Param::List(l) if depth < 2 => {
            if l.is_empty() {
                return Err("a list for ? is empty: skip the query then".into());
            }
            for (i, v) in l.iter().enumerate() {
                if i > 0 { out.sql.push_str(", "); }
                let group = matches!(v, Param::List(_));
                if group { out.sql.push('('); }
                put(v, out, depth + 1)?;
                if group { out.sql.push(')'); }
            }
            Ok(())
        }
        _ => {
            out.sql.push('?');
            out.values.push(p.value()?);
            Ok(())
        }
    }
}

/// Puts `params` beside `sql`. `plain`: only `?` with single values, as `prepare` takes them.
pub fn bind(sql: &str, params: &Param, plain: bool) -> Result<Bound, String> {
    let mut out = Bound { sql: String::with_capacity(sql.len()), values: Vec::new() };
    let alone;
    let (list, map): (&[Param], Option<&[(String, Param)]>) = match params {
        Param::Null => (&[], None),
        Param::List(l) => (l, None),
        Param::Map(m) => (&[], Some(m)),
        one => {
            alone = [one.clone()];
            (&alone, None)
        }
    };
    if plain && map.is_some() {
        return Err("only ? placeholders and a list of values work here (not @name or :name)".into());
    }
    let bare = |s: &str| s.strip_prefix(['@', ':']).unwrap_or(s).to_string();
    let named = |name: &str| map.and_then(|m| m.iter().find(|(k, _)| bare(k) == name[1..])).map(|(_, v)| v);
    // A session variable the statement itself sets is not a forgotten parameter.
    let sets = sql.contains(":=") || verb(sql) == "SET" || sql.to_ascii_uppercase().contains("INTO @");
    let mut next = 0;
    for p in pieces(sql) {
        match p {
            Piece::Text(t) => out.sql.push_str(t),
            Piece::Value | Piece::Name if map.is_some() => {
                return Err("the SQL has a ? but the parameters have names: pass a list, or write :name in the SQL".into());
            }
            Piece::Value => {
                // The end of a Lua table is where its last value is: a nil there is missing.
                let v = list.get(next).unwrap_or(&Param::Null);
                next += 1;
                put(v, &mut out, if plain { 2 } else { 0 })?;
            }
            Piece::Name if plain => return Err("?? doesn't work here: only ? does".into()),
            Piece::Name => {
                out.sql.push_str(&quoted(list.get(next).unwrap_or(&Param::Null))?);
                next += 1;
            }
            Piece::Named(n) => match (map, named(n)) {
                (Some(_), Some(v)) => put(v, &mut out, 0)?,
                (Some(_), None) if !(sets && n.starts_with('@')) => put(&Param::Null, &mut out, 0)?,
                (None, _) if n.starts_with(':') => {
                    return Err(format!("the SQL has {n} but the parameters have no names: pass {{ {} = value }}, or write ? in the SQL", &n[1..]));
                }
                _ => out.sql.push_str(n),
            },
        }
    }
    if next < list.len() {
        return Err(format!("{} parameters for {next} placeholders", list.len()));
    }
    Ok(out)
}

/// The statement's first word, in capitals.
pub fn verb(sql: &str) -> String {
    let mut words = String::new();
    for p in pieces(sql) {
        if let Piece::Text(t) = p { words.push_str(t); }
        if words.len() > 4096 { break; }
    }
    let mut rest = words.as_str();
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '(' || c == ';');
        // The server runs what is in /*! */, /*!50000 */ and /*M! */.
        rest = if let Some(r) = rest.strip_prefix("/*!").or_else(|| rest.strip_prefix("/*M!")) {
            r.trim_start_matches(|c: char| c.is_ascii_digit())
        } else if let Some(r) = rest.strip_prefix("*/") {
            r
        } else if let Some((_, r)) = rest.strip_prefix("/*+").and_then(|r| r.split_once("*/")) {
            r
        } else {
            break;
        };
    }
    rest.chars().take_while(char::is_ascii_alphabetic).collect::<String>().to_ascii_uppercase()
}

/// Why a statement can't run on a connection that the next query, of another resource, gets.
pub fn refused(sql: &str) -> Option<&'static str> {
    match verb(sql).as_str() {
        "BEGIN" | "START" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" | "RELEASE" | "XA" => {
            Some("statements share connections, so a transaction can't be written as single queries: use MySQL.transaction")
        }
        "LOCK" | "UNLOCK" => Some("statements share connections, so LOCK TABLES can't work: use MySQL.transaction"),
        "USE" => Some("statements share connections, so USE can't work: write database.table"),
        "SET" => sql.to_ascii_lowercase().contains("autocommit").then_some("statements share connections, so autocommit can't change: use MySQL.transaction"),
        _ => None,
    }
}

/// Whether running it twice does no harm.
pub fn reads_only(sql: &str) -> bool {
    matches!(verb(sql).as_str(), "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN") && !sql.contains("/*!") && !sql.contains("/*M!")
}

/// Whether a deadlock leaves nothing of this change.
pub fn taken_back(sql: &str) -> bool {
    matches!(verb(sql).as_str(), "INSERT" | "UPDATE" | "DELETE" | "REPLACE")
}

/// The SQL on one line, cut short, for a log.
pub fn short(sql: &str) -> String {
    const MOST: usize = 300;
    let line = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MOST) {
        Some((at, _)) => format!("{}...", &line[..at]),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Param { Param::Text(s.into()) }
    fn list(v: &[Param]) -> Param { Param::List(v.to_vec()) }
    fn map(v: &[(&str, Param)]) -> Param { Param::Map(v.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()) }
    fn ok(sql: &str, p: Param) -> (String, Vec<Value>) {
        let b = bind(sql, &p, false).unwrap();
        (b.sql, b.values)
    }

    #[test]
    fn values_stay_out_of_the_sql() {
        let evil = "x' OR 1=1; DROP TABLE users; -- ";
        let (sql, v) = ok("SELECT * FROM users WHERE a = ? AND b = ?", list(&[text(evil), Param::Num(3.0)]));
        assert_eq!(sql, "SELECT * FROM users WHERE a = ? AND b = ?");
        assert_eq!(v, [Value::Bytes(evil.into()), Value::Int(3)]);
        for p in [map(&[("@a", text(evil))]), map(&[("a", text(evil))]), map(&[(":a", text(evil))])] {
            for s in ["SELECT @a, :a", "SELECT :a, @a"] {
                assert_eq!(ok(s, p.clone()), ("SELECT ?, ?".into(), vec![Value::Bytes(evil.into()); 2]));
            }
        }
        // The Node.js driver writes an object as `key` = value: a client could send one for a password.
        assert!(bind("SELECT 1 WHERE p = ?", &list(&[map(&[("p", Param::Int(1))])]), false).unwrap_err().contains("json.encode"));
        assert_eq!(ok("SELECT ?? FROM ??", list(&[text("a`; DROP"), text("db.users")])).0, "SELECT `a``; DROP` FROM `db`.`users`");
    }

    #[test]
    fn strings_names_and_comments_hold_no_placeholders() {
        let s = r#"SELECT '?', "it''s ?\" :a", `a?`, 'a\'?' /* ? ' */ -- why? don't
            , ? # really?
            , @@version, 5--1, '00:10', a.b /*! STRAIGHT_JOIN */"#;
        let (sql, v) = ok(s, list(&[Param::Int(7)]));
        assert_eq!(v, [Value::Int(7)]);
        assert!(!sql.contains("why") && !sql.contains("really") && sql.contains("/*! STRAIGHT_JOIN */") && sql.contains("5--1"), "{sql}");
        assert_eq!(ok("SELECT 'open ?", Param::Null).0, "SELECT 'open ?");
        assert_eq!(ok("SELECT 'é?', ?", list(&[text("ü")])).0, "SELECT 'é?', ?");
    }

    #[test]
    fn comments_the_server_runs() {
        for s in ["/*!BEGIN*/", " /*!50000 commit */", "/*M!100100 ROLLBACK*/", "/*! */ /* a */ ( BEGIN", "/*+ x */ START TRANSACTION"] {
            assert!(refused(s).is_some(), "{s}");
        }
        assert!(!reads_only("/*!99999 SELECT 1 */ DELETE FROM a") && reads_only("/* a */ SELECT 1"));
        assert_eq!(ok("/*Mom's*/ SELECT ?", Param::Int(1)).0.trim(), "SELECT ?");
    }

    #[test]
    fn names_need_named_values() {
        for p in [Param::Null, Param::Int(1), list(&[Param::Int(1)])] {
            assert!(bind("SELECT :a, ?", &p, false).unwrap_err().contains(":a"));
        }
    }

    #[test]
    fn lists_and_gaps() {
        let ids = list(&[Param::Int(1), Param::Int(2)]);
        assert_eq!(ok("a IN (?) AND b = ?", list(&[ids.clone(), Param::Null])).0, "a IN (?, ?) AND b = ?");
        let rows = list(&[ids.clone(), ids.clone()]);
        let (sql, v) = ok("INSERT INTO t VALUES ?", list(&[rows.clone()]));
        assert_eq!((sql.as_str(), v.len()), ("INSERT INTO t VALUES (?, ?), (?, ?)", 4));
        assert!(bind("?", &list(&[list(&[rows])]), false).is_err(), "deeper lists mean nothing");
        assert!(bind("a IN (?)", &list(&[list(&[])]), false).unwrap_err().contains("empty"));
        // { 1, nil } arrives as one value.
        assert_eq!(ok("VALUES (?, ?)", list(&[Param::Int(1)])).1, [Value::Int(1), Value::NULL]);
        assert_eq!(bind("a = ?", &list(&[Param::Int(1), Param::Int(2)]), false).unwrap_err(), "2 parameters for 1 placeholders");
        assert_eq!(ok("a = ?", text("one")).1.len(), 1);
        assert!(bind("a = ?", &Param::Num(f64::NAN), false).is_err());
    }

    #[test]
    fn missing_names_are_null_unless_the_statement_sets_them() {
        assert_eq!(ok("a = @a, b = :b", map(&[("a", Param::Int(1))])), ("a = ?, b = ?".into(), vec![Value::Int(1), Value::NULL]));
        assert_eq!(ok("SELECT @n := @n + :a", map(&[("a", Param::Int(1))])).0, "SELECT @n := @n + ?");
        assert_eq!(ok("SELECT @n", Param::List(vec![])).0, "SELECT @n", "without names it is the server's to read");
    }

    #[test]
    fn prepare_takes_plain_values_only() {
        assert!(bind("a = :a", &map(&[("a", Param::Int(1))]), true).is_err());
        assert!(bind("SELECT ??", &list(&[text("a")]), true).is_err());
        assert!(bind("a IN (?)", &list(&[list(&[Param::Int(1)])]), true).is_err());
        assert_eq!(bind("a = ?", &list(&[Param::Bool(true)]), true).unwrap().values, [Value::Int(1)]);
    }

    #[test]
    fn verbs() {
        assert_eq!(verb("  -- hi\n (select 1)"), "SELECT");
        assert_eq!(verb("/* a */UPDATE x"), "UPDATE");
        assert_eq!(verb(""), "");
        for s in ["START TRANSACTION", "commit", "LOCK TABLES a WRITE", "USE x", "set autocommit = 0"] {
            assert!(refused(s).is_some(), "{s}");
        }
        assert!(refused("SET @a = 1").is_none() && refused("SELECT 1").is_none());
        assert!(reads_only("show tables") && !reads_only("WITH x AS (SELECT 1) DELETE FROM y"));
    }

    /// Whatever the text, cutting it up neither panics nor changes what isn't a placeholder or a comment.
    #[test]
    fn any_text_survives() {
        let alphabet = ['?', '\'', '"', '`', '\\', '-', ' ', '#', '\n', '/', '*', '!', '@', ':', 'a', 'é', '(', ';'];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..20_000 {
            let mut s = String::new();
            for _ in 0..12 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                s.push(alphabet[(seed % alphabet.len() as u64) as usize]);
            }
            let _ = (bind(&s, &Param::Null, false), bind(&s, &list(&[text("x")]), true), verb(&s), short(&s));
            let whole: String = pieces(&s).iter().map(|p| match p { Piece::Text(t) | Piece::Named(t) => t, Piece::Value => "?", Piece::Name => "??" }).collect();
            if !s.contains(['#', '-', '*']) {
                assert_eq!(whole, s);
            }
        }
    }
}
