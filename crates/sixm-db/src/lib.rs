//! SixM: server scripts' database, MySQL or MariaDB (docs/sixm/database.md).
//!
//! [`Db`] takes statements from the script runtime and gives the answers back on a later tick. A few threads hold
//! one connection each and do everything that can wait: connecting, running, reading rows. The game tick never
//! touches the network.
//!
//! - Values travel beside the SQL, never in it ([`sql`]).
//! - One statement per call: the server is asked to prepare each, and it refuses two in one.
//! - Time, size and number of waiting statements have limits ([`Limits`]).
//! - A lost connection is opened again. What surely didn't run is run again; a change that may have run is not, and
//!   its script hears so.
//! - Nothing here writes out the connection string.
//!
//! The behaviour follows oxmysql's public documentation; none of its code was read or used.

pub mod config;
mod link;
mod pool;
pub mod sql;

pub use config::{Target, Tls};
pub use pool::{Db, Finished, Limits, Note};
pub use mysql::IsolationLevel;
pub use sql::Param;

/// What a script asks for, and so the shape of the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Every row, or what a change did.
    Query,
    /// The first row.
    Single,
    /// The first column of the first row.
    Scalar,
    /// The new row's number.
    Insert,
    /// How many rows were matched.
    Update,
    /// One statement for one or more sets of values; the answer as short as it gets.
    Prepare,
    /// The same, always with all rows.
    RawExecute,
}

impl Kind {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "query" => Kind::Query,
            "single" => Kind::Single,
            "scalar" => Kind::Scalar,
            "insert" => Kind::Insert,
            "update" => Kind::Update,
            "prepare" => Kind::Prepare,
            "rawExecute" => Kind::RawExecute,
            _ => return None,
        })
    }
}

/// One request.
#[derive(Clone, Debug, PartialEq)]
pub enum Work {
    One { kind: Kind, sql: String, params: Param },
    /// All of them or none.
    Transaction(Vec<(String, Param)>),
}

impl Work {
    /// Roughly the bytes it takes.
    pub fn size(&self) -> usize {
        match self {
            Work::One { sql, params, .. } => sql.len() + params.size(),
            Work::Transaction(all) => all.iter().map(|(s, p)| s.len() + p.size()).sum(),
        }
    }

    /// What it is, for a log: the SQL without its values.
    pub fn describe(&self) -> String {
        match self {
            Work::One { sql, .. } => sql::short(sql),
            Work::Transaction(all) => match all.first() {
                Some((first, _)) => format!("transaction of {}: {}", all.len(), sql::short(first)),
                None => "empty transaction".into(),
            },
        }
    }
}

/// A value from the database.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Null,
    Bool(bool),
    Int(i64),
    Num(f64),
    /// Text, or a BLOB's bytes.
    Text(Vec<u8>),
}

/// Rows and their columns' names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// What a statement that gives no rows did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Done {
    /// Rows it matched, changed or not.
    pub affected: u64,
    pub changed: u64,
    pub insert_id: u64,
    pub warnings: u16,
    pub info: String,
}

/// An answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Nothing,
    Cell(Cell),
    /// The first of the rows.
    Row(Rows),
    Rows(Rows),
    Done(Done),
    /// A transaction went through.
    Yes,
    /// One for each set of values.
    Each(Vec<Reply>),
}
