//! One connection: opening it, running a piece of [`Work`] on it, and reading values.

use std::time::{Duration, Instant};

use chrono::{Local, LocalResult, NaiveDate, TimeZone};
use mysql::consts::ColumnType;
use mysql::prelude::{Protocol, Queryable};
use mysql::{Column, Conn, DriverError, Error, OptsBuilder, QueryResult, SslOpts, TxOpts, Value};

use crate::config::{scrub, Target, Tls};
use crate::pool::Limits;
use crate::sql::{self, Bound};
use crate::{Cell, Done, Kind, Param, Reply, Rows, Work};

/// Prepared statements each connection keeps.
const STATEMENTS: usize = 64;
/// A connection unused for this long is tried before it is used.
const TRY_AFTER: Duration = Duration::from_millis(50);
/// What a value counts for beside its bytes: it takes a place in a script's table.
const CELL_COST: usize = 32;

/// Why a piece of work failed.
pub struct Fail {
    pub why: String,
    /// The connection can't be used any more.
    pub lost: bool,
    /// Nothing of it was done, or doing it again does no harm.
    pub again: bool,
    /// It ran out of time, so the server may still be at it.
    pub late: bool,
}

impl Fail {
    fn plain(why: impl Into<String>) -> Self {
        Fail { why: why.into(), lost: false, again: false, late: false }
    }

    fn during(self, what: &str) -> Self {
        Fail { why: format!("{what}{}", self.why), ..self }
    }
}

fn is_timeout(e: &Error) -> bool {
    matches!(e, Error::IoError(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock))
}

/// A server or driver error for a script's log. `harmless`: running the statement again would be.
fn failure(e: Error, limits: &Limits, harmless: bool) -> Fail {
    let secs = limits.timeout.as_secs();
    if is_timeout(&e) {
        return Fail { why: format!("it took longer than {secs} s and was given up; a change may still have been made"), lost: true, again: false, late: true };
    }
    match e {
        Error::MySqlError(e) => match e.code {
            // MariaDB's max_statement_time and MySQL's max_execution_time.
            1969 | 3024 => Fail::plain(format!("it took longer than {secs} s and was stopped")),
            1213 => Fail { why: "it was in a deadlock with another query".into(), lost: false, again: true, late: false },
            // The server is going down, or closed the connection before this arrived.
            1053 | 1927 | 4031 => cut_off(harmless),
            code => Fail::plain(format!("{} (error {code})", scrub(&e.message))),
        },
        Error::DriverError(DriverError::PacketTooLarge) => {
            Fail { why: "it is larger than the database server's max_allowed_packet".into(), lost: true, again: false, late: false }
        }
        Error::DriverError(
            e @ (DriverError::MixedParams | DriverError::Params(_) | DriverError::MismatchedStmtParams(..)),
        ) => Fail::plain(format!("its placeholders and values don't fit: {e}")),
        _ => cut_off(harmless),
    }
}

fn cut_off(harmless: bool) -> Fail {
    let why = if harmless { "the connection to the database was lost" } else {
        "the connection to the database was lost while it ran; the change may or may not have been made"
    };
    Fail { why: why.into(), lost: true, again: harmless, late: false }
}

/// Why there is no connection.
pub struct NoLink {
    pub why: String,
    /// Waiting won't help: somebody has to change something.
    pub lasting: bool,
}

pub struct Link {
    conn: Conn,
    used: Instant,
}

impl Link {
    pub fn open(target: &Target, limits: &Limits) -> Result<Self, NoLink> {
        let tls = match &target.tls {
            Tls::Off => None,
            Tls::Verified { ca } => {
                if let Some(ca) = ca {
                    if let Err(e) = std::fs::File::open(ca) {
                        return Err(NoLink { why: format!("the file that sslca names can't be read: {}", e.kind()), lasting: true });
                    }
                }
                Some(SslOpts::default().with_root_cert_path(ca.clone()))
            }
            Tls::Unverified => Some(SslOpts::default().with_danger_accept_invalid_certs(true).with_danger_skip_domain_validation(true)),
        };
        // The server ends a statement at the limit; the socket gives up a little later, should it not.
        let patience = limits.timeout + Duration::from_secs(3);
        let opts = OptsBuilder::new()
            .ip_or_hostname(Some(&target.host))
            .tcp_port(target.port)
            .user(Some(&target.user))
            .pass(Some(&target.password))
            .db_name(target.database.as_ref())
            .prefer_socket(false)
            .ssl_opts(tls)
            .tcp_connect_timeout(Some(Duration::from_secs(5)))
            .read_timeout(Some(patience))
            .write_timeout(Some(patience))
            .tcp_keepalive_time_ms(Some(60_000))
            .stmt_cache_size(STATEMENTS)
            // As FiveM's scripts expect: an UPDATE that finds a row counts it, changed or not.
            .additional_capabilities(mysql::consts::CapabilityFlags::CLIENT_FOUND_ROWS);
        let mut conn = Conn::new(opts).map_err(|e| no_link(e, target))?;
        // One of the two exists, depending on the server. Without either the socket's limit holds.
        let secs = limits.timeout.as_secs();
        if conn.query_drop(format!("SET SESSION max_statement_time = {secs}")).is_err() {
            let _ = conn.query_drop(format!("SET SESSION max_execution_time = {}", secs * 1000));
        }
        Ok(Self { conn, used: Instant::now() })
    }

    pub fn id(&self) -> u32 {
        self.conn.connection_id()
    }

    /// "MariaDB 10.11.14", for the log.
    pub fn server(&mut self) -> String {
        let v: String = self.conn.query_first("SELECT VERSION()").ok().flatten().unwrap_or_default();
        let number: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        format!("{} {number}", if v.contains("MariaDB") { "MariaDB" } else { "MySQL" })
    }

    /// Ends whatever connection `id` still does.
    pub fn end_other(&mut self, id: u32) {
        let _ = self.conn.query_drop(format!("KILL {id}"));
    }

    /// Whether it still works. A server that restarted closed it without a word. `suspect`: another one just broke.
    pub fn alive(&mut self, suspect: bool) -> bool {
        !suspect && self.used.elapsed() < TRY_AFTER || self.conn.ping().is_ok()
    }

    pub fn run(&mut self, work: &Work, limits: &Limits) -> Result<Reply, Fail> {
        let out = match work {
            Work::One { kind, sql, params } => self.one(*kind, sql, params, limits),
            Work::Transaction(all) => self.transaction(all, limits),
        };
        self.used = Instant::now();
        out
    }

    fn one(&mut self, kind: Kind, text: &str, params: &Param, limits: &Limits) -> Result<Reply, Fail> {
        if let Some(why) = sql::refused(text) {
            return Err(Fail::plain(why));
        }
        let prepared = matches!(kind, Kind::Prepare | Kind::RawExecute);
        if let (true, Param::List(sets)) = (prepared, params) {
            if matches!(sets.first(), Some(Param::List(_))) {
                return self.each(kind, text, sets, limits);
            }
        }
        let bound = sql::bind(text, params, prepared).map_err(Fail::plain)?;
        let mut room = limits.result_bytes;
        let got = execute(&mut self.conn, &bound, limits, !prepared, &mut room)?;
        Ok(shape(kind, text, got))
    }

    /// `prepare` with several sets of values. They go through together, as that is much faster, but one that fails
    /// doesn't keep the others from being saved: frameworks save all their players like this.
    fn each(&mut self, kind: Kind, text: &str, sets: &[Param], limits: &Limits) -> Result<Reply, Fail> {
        let bound = sets.iter().map(|s| match s {
            Param::List(_) => sql::bind(text, s, true),
            _ => Err("each set of values must be a list".into()),
        }).collect::<Result<Vec<_>, String>>().map_err(Fail::plain)?;
        let mut room = limits.result_bytes;
        let mut out = Vec::with_capacity(bound.len());
        let (mut failed, mut first) = (0, None);
        // Nothing is kept until the end, so a connection lost before that makes no half-saved state.
        let mut tx = self.conn.start_transaction(TxOpts::default()).map_err(|e| failure(e, limits, true))?;
        for (i, b) in bound.iter().enumerate() {
            match execute(&mut tx, b, limits, false, &mut room) {
                Ok(got) => out.push(shape(kind, text, got)),
                Err(f) if f.late => return Err(f),
                Err(f) if f.lost || f.again => return Err(Fail { again: may_repeat(&f, bound[..i].iter()), ..f }),
                Err(f) => {
                    failed += 1;
                    first.get_or_insert((i + 1, f.why));
                }
            }
        }
        tx.commit().map_err(|e| failure(e, limits, false))?;
        match first {
            None => Ok(Reply::Each(out)),
            Some((n, why)) => Err(Fail::plain(format!("{failed} of {} sets of values failed, the others were saved. Set {n}: {why}", bound.len()))),
        }
    }

    fn transaction(&mut self, all: &[(String, Param)], limits: &Limits) -> Result<Reply, Fail> {
        let mut bound = Vec::with_capacity(all.len());
        let which = |i: usize| format!("statement {} of {}, so the transaction was given up: ", i + 1, all.len());
        for (i, (text, params)) in all.iter().enumerate() {
            let b = match sql::refused(text) {
                Some(why) => Err(why.to_string()),
                None => sql::bind(text, params, false),
            };
            bound.push(b.map_err(|e| Fail::plain(e).during(&which(i)))?);
        }
        let opts = TxOpts::default().set_isolation_level(Some(limits.isolation));
        let mut tx = self.conn.start_transaction(opts).map_err(|e| failure(e, limits, true))?;
        let mut room = limits.result_bytes;
        for (i, b) in bound.iter().enumerate() {
            execute(&mut tx, b, limits, true, &mut room).map_err(|f| {
                let again = may_repeat(&f, bound[..i].iter());
                Fail { again, ..f }.during(&which(i))
            })?;
        }
        tx.commit().map_err(|e| failure(e, limits, false))?;
        Ok(Reply::Yes)
    }
}

fn no_link(e: Error, target: &Target) -> NoLink {
    let lasting = |why: &str| NoLink { why: why.into(), lasting: true };
    match e {
        Error::MySqlError(e) => match e.code {
            1045 | 1698 => lasting("the user name or password in mysql_connection_string is wrong"),
            1049 => lasting("the database that mysql_connection_string names doesn't exist: create it first"),
            1044 => lasting("the user in mysql_connection_string may not use that database"),
            1130 => lasting("the database server doesn't let this PC in: allow the user to connect from it"),
            1040 | 1203 => NoLink { why: "the database server has too many connections".into(), lasting: false },
            1053 => NoLink { why: "the database server is shutting down".into(), lasting: false },
            code => lasting(&format!("{} (error {code})", scrub(&e.message))),
        },
        Error::TlsError(_) => lasting("the encrypted connection failed: the certificate isn't valid for this server (see sslca and skip-verify in the guide)"),
        Error::DriverError(DriverError::TlsNotSupported) => lasting("mysql_connection_string asks for encryption, which the database server doesn't offer"),
        Error::DriverError(DriverError::UnknownAuthPlugin(p)) => lasting(&format!(
            "the user signs in in a way SixM can't ({}): use mysql_native_password or caching_sha2_password",
            p.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(40).collect::<String>()
        )),
        // The driver gives the certificate's fault as a reading or a packet error.
        e @ (Error::IoError(_) | Error::CodecError(_)) if target.tls != Tls::Off && e.to_string().contains("certificate") => {
            lasting("the encrypted connection failed: the certificate isn't valid for this server (see sslca and skip-verify in the guide)")
        }
        _ => NoLink { why: "no database server answers at the address in mysql_connection_string".into(), lasting: false },
    }
}

/// What came back.
enum Got {
    Rows(Rows),
    Done(Done),
}

fn done(affected: u64, insert_id: Option<u64>, warnings: u16, info: &str) -> Done {
    // "Rows matched: 1  Changed: 0  Warnings: 0"
    let changed = info.split_once("Changed: ").and_then(|(_, r)| r.split_whitespace().next()?.parse().ok());
    Done { affected, changed: changed.unwrap_or(0), insert_id: insert_id.unwrap_or(0), warnings, info: info.into() }
}

/// Whether a transaction can start over after `f`, with `before` already run. A deadlock takes back what INSERT and the
/// like did. A lost connection does so for InnoDB, but not for other kinds of tables, and CREATE and the like are
/// kept at once: so nothing is repeated once a change may have been made.
fn may_repeat<'a>(f: &Fail, mut before: impl Iterator<Item = &'a Bound>) -> bool {
    f.again && before.all(|b| sql::reads_only(&b.sql) || (!f.lost && sql::taken_back(&b.sql)))
}

fn execute<Q: Queryable>(conn: &mut Q, b: &Bound, limits: &Limits, booleans: bool, room: &mut usize) -> Result<Got, Fail> {
    run(conn, b, limits, booleans, room).map_err(|f| {
        // A procedure can have kept a part of its work before the deadlock.
        let again = f.again && (f.lost || sql::reads_only(&b.sql) || sql::taken_back(&b.sql));
        Fail { again, ..f }
    })
}

fn run<Q: Queryable>(conn: &mut Q, b: &Bound, limits: &Limits, booleans: bool, room: &mut usize) -> Result<Got, Fail> {
    let harmless = sql::reads_only(&b.sql);
    // Preparing runs nothing, so what fails here can be tried again.
    let stmt = match conn.prep(&b.sql) {
        Ok(s) => s,
        // Some servers can't prepare some statements, such as LOAD DATA. Those go as they are, if they surely are one.
        Err(Error::MySqlError(e)) if e.code == 1295 && b.values.is_empty() => {
            if b.sql.trim_end().trim_end_matches(';').contains(';') {
                return Err(Fail::plain("this server runs such a statement only from a database tool, not from a script"));
            }
            let result = conn.query_iter(&b.sql).map_err(|e| failure(e, limits, harmless))?;
            return read(result, limits, booleans, room, harmless);
        }
        Err(e) => return Err(failure(e, limits, true)),
    };
    if usize::from(stmt.num_params()) != b.values.len() {
        return Err(Fail::plain(format!("the database server counts {} placeholders and SixM {}: a quote may be missing", stmt.num_params(), b.values.len())));
    }
    let result = conn.exec_iter(&stmt, b.values.clone()).map_err(|e| failure(e, limits, harmless))?;
    read(result, limits, booleans, room, harmless)
}

/// Reads the first result. A procedure can give more: those are read over, as one of them can be an error.
fn read<P: Protocol>(mut result: QueryResult<'_, '_, '_, P>, limits: &Limits, booleans: bool, room: &mut usize, harmless: bool) -> Result<Got, Fail> {
    let columns = result.columns().as_ref().to_vec();
    let nothing = columns.is_empty()
        .then(|| done(result.affected_rows(), result.last_insert_id(), result.warnings(), &result.info_str()));
    let end = Instant::now() + limits.timeout;
    let mut rows = Vec::new();
    let mut stop = None;
    let mut first = true;
    while let Some(mut set) = result.iter() {
        for row in set.by_ref() {
            let row = match row {
                Ok(r) => r,
                Err(e) => {
                    stop = Some(failure(e, limits, harmless));
                    break;
                }
            };
            if first {
                let cells: Vec<Cell> = row.unwrap_raw().into_iter().zip(&columns).map(|(v, c)| cell(v.unwrap_or(Value::NULL), c, booleans)).collect();
                let size: usize = cells.iter().map(|c| CELL_COST + if let Cell::Text(t) = c { t.len() } else { 0 }).sum();
                match room.checked_sub(size) {
                    Some(left) => *room = left,
                    None => {
                        let why = format!("the result is over {} MiB: ask for fewer rows or columns, or use LIMIT", limits.result_bytes >> 20);
                        stop = Some(Fail { why, lost: true, again: false, late: true });
                        break;
                    }
                }
                rows.push(cells);
            }
            if Instant::now() > end {
                stop = Some(Fail { why: format!("it took longer than {} s and was stopped", limits.timeout.as_secs()), lost: true, again: false, late: true });
                break;
            }
        }
        first = false;
        if stop.is_some() {
            // Dropping it would read the rest of the rows first, however many there are. The connection is thrown
            // away instead, and nothing uses the result again. After an error from the server there is no rest.
            std::mem::forget(set);
            break;
        }
    }
    if let Some(f) = stop {
        std::mem::forget(result);
        return Err(f);
    }
    Ok(match nothing {
        Some(d) => Got::Done(d),
        None => Got::Rows(Rows { columns: columns.iter().map(|c| c.name_str().into_owned()).collect(), rows }),
    })
}

/// The answer a script expects from this kind of call.
fn shape(kind: Kind, text: &str, got: Got) -> Reply {
    let int = |n: u64| Reply::Cell(whole(n));
    match (kind, got) {
        (Kind::Query | Kind::RawExecute, Got::Rows(r)) => Reply::Rows(r),
        (Kind::Single, Got::Rows(r)) => first(r),
        (Kind::Scalar, Got::Rows(r)) => corner(r),
        (Kind::Insert, Got::Rows(r)) => corner(r), // INSERT ... RETURNING id
        (Kind::Update, Got::Rows(r)) => int(r.rows.len() as u64),
        (Kind::Prepare, Got::Rows(r)) => match (r.rows.len(), r.columns.len()) {
            (0, _) => Reply::Nothing,
            (1, 1) => corner(r),
            (1, _) => Reply::Row(r),
            _ => Reply::Rows(r),
        },
        (Kind::Insert, Got::Done(d)) => int(d.insert_id),
        (Kind::Update, Got::Done(d)) => int(d.affected),
        (Kind::Prepare, Got::Done(d)) => match sql::verb(text).as_str() {
            "INSERT" | "REPLACE" => int(d.insert_id),
            _ => int(d.affected),
        },
        (Kind::Scalar, Got::Done(_)) => Reply::Nothing,
        (Kind::Query | Kind::Single | Kind::RawExecute, Got::Done(d)) => Reply::Done(d),
    }
}

fn first(r: Rows) -> Reply {
    if r.rows.is_empty() { Reply::Nothing } else { Reply::Row(r) }
}

fn corner(r: Rows) -> Reply {
    r.rows.into_iter().next().and_then(|r| r.into_iter().next()).map_or(Reply::Nothing, Reply::Cell)
}

fn whole(n: u64) -> Cell {
    i64::try_from(n).map_or(Cell::Num(n as f64), Cell::Int)
}

/// A date as FiveM's scripts get it: milliseconds since 1970, reading the date in this PC's time zone.
fn millis(y: u16, mo: u8, d: u8, h: u8, mi: u8, s: u8, us: u32) -> Cell {
    let Some(at) = NaiveDate::from_ymd_opt(i32::from(y), u32::from(mo), u32::from(d))
        .and_then(|d| d.and_hms_micro_opt(u32::from(h), u32::from(mi), u32::from(s), us))
    else {
        return Cell::Null; // 0000-00-00
    };
    match Local.from_local_datetime(&at) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Cell::Int(t.timestamp_millis()),
        // The hour that clocks skip in spring.
        LocalResult::None => match Local.from_local_datetime(&(at + chrono::Duration::hours(1))).earliest() {
            Some(t) => Cell::Int(t.timestamp_millis()),
            None => Cell::Null,
        },
    }
}

/// `2026-12-27 10:30:00.5`, as statements that can't be prepared give dates.
fn written_date(s: &str) -> Cell {
    let mut n = s.split(|c: char| !c.is_ascii_digit()).map(|p| p.parse::<u32>().unwrap_or(0));
    let mut next = || n.next().unwrap_or(0);
    let (y, mo, d, h, mi, sec) = (next(), next(), next(), next(), next(), next());
    millis(y as u16, mo as u8, d as u8, h as u8, mi as u8, sec as u8, 0)
}

/// Whole numbers stay whole. One with more digits than a number holds stays text.
fn number(text: Vec<u8>) -> Cell {
    let Some(s) = std::str::from_utf8(&text).ok() else { return Cell::Text(text) };
    let digits = s.bytes().filter(u8::is_ascii_digit).count();
    let short = s.split_once('.').map_or(s, |(w, f)| if f.bytes().all(|b| b == b'0') { w } else { s });
    if let Ok(i) = short.parse::<i64>() {
        return Cell::Int(i);
    }
    match s.parse::<f64>() {
        Ok(n) if digits <= 15 => Cell::Num(n),
        _ => Cell::Text(text),
    }
}

/// A value for scripts. `booleans`: TINYINT(1) and BIT(1) are true and false.
fn cell(v: Value, c: &Column, booleans: bool) -> Cell {
    use ColumnType::*;
    let kind = c.column_type();
    let flag = booleans && c.column_length() == 1 && matches!(kind, MYSQL_TYPE_TINY | MYSQL_TYPE_BIT);
    let out = match v {
        Value::NULL => return Cell::Null,
        Value::Int(i) => Cell::Int(i),
        Value::UInt(u) => whole(u),
        // The shortest text of a FLOAT: 0.1, not 0.10000000149.
        Value::Float(f) => Cell::Num(f.to_string().parse().unwrap_or(f64::from(f))),
        Value::Double(d) => Cell::Num(d),
        Value::Date(y, mo, d, h, mi, s, us) => millis(y, mo, d, h, mi, s, us),
        Value::Time(neg, d, h, m, s, us) => {
            let part = if us > 0 { format!(".{us:06}") } else { String::new() };
            Cell::Text(format!("{}{:02}:{m:02}:{s:02}{part}", if neg { "-" } else { "" }, d * 24 + u32::from(h)).into_bytes())
        }
        Value::Bytes(b) => match kind {
            MYSQL_TYPE_BIT => whole(b.iter().take(8).fold(0u64, |n, b| n << 8 | u64::from(*b))),
            MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => number(b),
            MYSQL_TYPE_TINY | MYSQL_TYPE_SHORT | MYSQL_TYPE_INT24 | MYSQL_TYPE_LONG | MYSQL_TYPE_LONGLONG | MYSQL_TYPE_YEAR
            | MYSQL_TYPE_FLOAT | MYSQL_TYPE_DOUBLE => number(b),
            MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE | MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 | MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => {
                written_date(&String::from_utf8_lossy(&b))
            }
            _ => Cell::Text(b),
        },
    };
    match out {
        Cell::Int(i) if flag => Cell::Bool(i != 0),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_written_out() {
        for (s, want) in [
            ("12", Cell::Int(12)), ("12.00", Cell::Int(12)), ("-0.5", Cell::Num(-0.5)), ("9223372036854775807", Cell::Int(i64::MAX)),
            ("1234567890123.4567", Cell::Text(b"1234567890123.4567".to_vec())), ("99999999999999999999", Cell::Text(b"99999999999999999999".to_vec())),
        ] {
            assert_eq!(number(s.into()), want, "{s}");
        }
    }

    #[test]
    fn dates_are_milliseconds_here() {
        let want = Local.with_ymd_and_hms(2026, 12, 27, 10, 30, 5).unwrap().timestamp_millis();
        assert_eq!(millis(2026, 12, 27, 10, 30, 5, 0), Cell::Int(want));
        assert_eq!(written_date("2026-12-27 10:30:05.25"), Cell::Int(want));
        assert_eq!(millis(0, 0, 0, 0, 0, 0, 0), Cell::Null);
    }
}
