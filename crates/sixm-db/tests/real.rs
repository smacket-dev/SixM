//! SixM's database access against a real MariaDB.

mod mariadb;

use std::time::{Duration, Instant};

use mariadb::MariaDb;
use sixm_db::{Cell, Db, Done, Finished, Kind, Limits, Note, Param, Reply, Rows, Target, Work};

fn text(s: &str) -> Param { Param::Text(s.into()) }
fn list(v: &[Param]) -> Param { Param::List(v.to_vec()) }
fn one(kind: Kind, sql: &str, params: Param) -> Work { Work::One { kind, sql: sql.into(), params } }

struct Run(Db);

impl Run {
    fn new(url: &str, limits: Limits) -> Self {
        Run(Db::new(Target::parse(url).unwrap(), limits, 1))
    }

    fn wait(&mut self) -> Finished {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            if let Some(f) = self.0.poll() { return f; }
            assert!(Instant::now() < end, "no answer");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn work(&mut self, w: Work) -> Result<Reply, String> {
        let id = self.0.submit("test", w).unwrap();
        let f = self.wait();
        assert_eq!(f.id, id);
        f.result
    }

    fn get(&mut self, kind: Kind, sql: &str, params: Param) -> Reply {
        self.work(one(kind, sql, params)).unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    fn err(&mut self, kind: Kind, sql: &str, params: Param) -> String {
        self.work(one(kind, sql, params)).expect_err(sql)
    }

    fn scalar(&mut self, sql: &str) -> Cell {
        match self.get(Kind::Scalar, sql, Param::Null) {
            Reply::Cell(c) => c,
            other => panic!("{other:?}"),
        }
    }
}

fn int(n: i64) -> Reply { Reply::Cell(Cell::Int(n)) }

#[test]
fn every_kind_of_call_and_value() {
    let Some(server) = MariaDb::start("kinds") else { return };
    kinds(&server.url());
}

/// The same with a server that already runs, such as MySQL 8: its address with an empty database, in
/// `SIXM_TEST_MYSQL_URL`. The user's password must not be in the server's cache yet to try the whole sign-in.
#[test]
fn every_kind_on_another_server() {
    let Ok(url) = std::env::var("SIXM_TEST_MYSQL_URL") else { return };
    kinds(&url);
    let limits = Limits { timeout: Duration::from_secs(1), ..Limits::default() };
    let mut db = Run::new(&url, limits);
    let start = Instant::now();
    assert!(db.err(Kind::Query, "SELECT COUNT(*) FROM information_schema.COLUMNS a, information_schema.COLUMNS b, information_schema.COLUMNS c", Param::Null).contains("longer than 1 s"));
    assert!(start.elapsed() < Duration::from_secs(5));
    db.get(Kind::Query, "DROP TABLE t", Param::Null);
}

fn kinds(url: &str) {
    let mut db = Run::new(url, Limits::default());
    db.get(Kind::Query, "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(50) UNIQUE, money BIGINT NOT NULL DEFAULT 0, on_duty TINYINT(1), small TINYINT(4), flag BIT(1), bits BIT(12), price DECIMAL(10,2), f FLOAT, d DOUBLE, born DATE, seen DATETIME, t TIME, big BIGINT UNSIGNED, j JSON, b BLOB)", Param::Null);
    assert_eq!(db.0.notes().len(), 1);
    assert!(db.0.connected());
    let row = list(&[text("Zoë 🌴"), Param::Int(5_000_000_000), Param::Bool(true), Param::Int(7), Param::Int(1), Param::Int(0xABC), Param::Num(12.5), Param::Num(0.1), Param::Num(0.1),
        text("2026-12-27"), text("2026-12-27 10:30:00"), text("26:01:02"), text("18446744073709551615"), text("{\"a\":1}"), Param::Text(vec![0, 255, 1])]);
    assert_eq!(db.get(Kind::Insert, "INSERT INTO t (name, money, on_duty, small, flag, bits, price, f, d, born, seen, t, big, j, b) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)", row), int(1));
    assert_eq!(db.get(Kind::Insert, "INSERT INTO t SET name = @name, money = :money", Param::Map(vec![("@name".into(), text("Bo")), ("money".into(), Param::Int(3))])), int(2));

    let Reply::Row(Rows { columns, rows }) = db.get(Kind::Single, "SELECT * FROM t WHERE id = ?", list(&[Param::Int(1)])) else { panic!() };
    let r = |name: &str| rows[0][columns.iter().position(|c| c == name).unwrap()].clone();
    assert_eq!(r("name"), Cell::Text("Zoë 🌴".into()));
    assert_eq!((r("money"), r("on_duty"), r("small"), r("flag"), r("bits")), (Cell::Int(5_000_000_000), Cell::Bool(true), Cell::Int(7), Cell::Bool(true), Cell::Int(0xABC)));
    assert_eq!((r("price"), r("f"), r("d")), (Cell::Num(12.5), Cell::Num(0.1), Cell::Num(0.1)));
    // MySQL writes it with a space.
    let json = r("j");
    assert!(json == Cell::Text("{\"a\":1}".into()) || json == Cell::Text("{\"a\": 1}".into()), "{json:?}");
    assert_eq!((r("t"), r("big"), r("j"), r("b")), (Cell::Text("26:01:02".into()), Cell::Num(u64::MAX as f64), json, Cell::Text(vec![0, 255, 1])));
    let (Cell::Int(born), Cell::Int(seen)) = (r("born"), r("seen")) else { panic!() };
    assert_eq!(seen - born, (10 * 60 + 30) * 60 * 1000);

    // What changes say, and that a row found but not changed counts.
    assert_eq!(db.get(Kind::Update, "UPDATE t SET money = 3 WHERE name = ?", text("Bo")), int(1));
    let Reply::Done(Done { affected, changed, .. }) = db.get(Kind::Query, "UPDATE t SET money = money + (id = 1)", Param::Null) else { panic!() };
    assert_eq!((affected, changed), (2, 1));
    assert_eq!(db.get(Kind::Single, "SELECT * FROM t WHERE id = 99", Param::Null), Reply::Nothing);
    assert_eq!(db.get(Kind::Scalar, "SELECT name FROM t WHERE id = 99", Param::Null), Reply::Nothing);
    assert_eq!(db.scalar("SELECT born FROM t WHERE id = 2"), Cell::Null);
    assert_eq!(db.scalar("SELECT SUM(money) FROM t"), Cell::Int(5_000_000_004));
    assert_eq!(db.get(Kind::Query, "SELECT id FROM t WHERE id = 99", Param::Null), Reply::Rows(Rows { columns: vec!["id".into()], rows: vec![] }));
    let ids = list(&[list(&[Param::Int(1), Param::Int(2), Param::Int(5)])]);
    assert_eq!(db.get(Kind::Scalar, "SELECT COUNT(*) FROM t WHERE id IN (?)", ids), int(2));
    assert_eq!(db.get(Kind::Scalar, "SELECT ?? FROM ?? WHERE id = ? LIMIT ?", list(&[text("name"), text("sixm.t"), Param::Int(2), Param::Num(1.0)])), Reply::Cell(Cell::Text("Bo".into())));

    // prepare gives as little as it can, and TINYINT(1) as a number.
    let p = |id| list(&[Param::Int(id)]);
    assert_eq!(db.get(Kind::Prepare, "SELECT on_duty FROM t WHERE id = ?", p(1)), int(1));
    assert!(matches!(db.get(Kind::Prepare, "SELECT id, name FROM t WHERE id = ?", p(1)), Reply::Row(_)));
    assert!(matches!(db.get(Kind::Prepare, "SELECT id FROM t WHERE id > ?", p(0)), Reply::Rows(r) if r.rows.len() == 2));
    assert_eq!(db.get(Kind::Prepare, "SELECT id FROM t WHERE id = ?", p(9)), Reply::Nothing);
    assert!(matches!(db.get(Kind::RawExecute, "SELECT id FROM t WHERE id = ?", p(1)), Reply::Rows(r) if r.rows.len() == 1));
    assert_eq!(db.get(Kind::Prepare, "UPDATE t SET money = ? WHERE id = ?", list(&[list(&[Param::Int(1), Param::Int(1)]), list(&[Param::Int(2), Param::Int(2)])])), Reply::Each(vec![int(1), int(1)]));
    assert_eq!(db.scalar("SELECT SUM(money) FROM t"), Cell::Int(3));
    // One set that fails doesn't lose the others.
    let e = db.err(Kind::Prepare, "INSERT INTO t (name) VALUES (?)", list(&[list(&[text("Cy")]), list(&[text("Bo")]), list(&[text("Di")])]));
    assert!(e.starts_with("1 of 3 sets") && e.contains("Set 2: Duplicate entry 'Bo'"), "{e}");
    assert_eq!(db.scalar("SELECT COUNT(*) FROM t"), Cell::Int(4));
    assert_eq!(db.0.finish(Duration::from_secs(5), |_| ()), 0);
}

#[test]
fn mistakes_and_injection() {
    let Some(server) = MariaDb::start("mistakes") else { return };
    let limits = Limits { timeout: Duration::from_secs(1), result_bytes: 1 << 20, waiting: 3, connections: 1, ..Limits::default() };
    let mut db = Run::new(&server.url(), limits);
    db.get(Kind::Query, "CREATE TABLE users (id INT PRIMARY KEY, name VARCHAR(200), admin TINYINT(1) DEFAULT 0)", Param::Null);
    db.get(Kind::Query, "INSERT INTO users (id, name) VALUES (1, 'kim')", Param::Null);

    for evil in ["' OR '1'='1", "\\' OR 1=1 -- ", "x'; DROP TABLE users; -- ", "`; DELETE FROM users", "%27 OR 1", "\u{0}'\u{1a}\"", "¿' OR 1=1#"] {
        assert_eq!(db.get(Kind::Scalar, "SELECT id FROM users WHERE name = ?", text(evil)), Reply::Nothing, "{evil}");
        assert_eq!(db.get(Kind::Scalar, "SELECT id FROM users WHERE name = @n", Param::Map(vec![("n".into(), text(evil))])), Reply::Nothing);
        assert_eq!(db.get(Kind::Update, "UPDATE users SET name = ? WHERE id = 1", text(evil)), int(1));
        assert_eq!(db.scalar("SELECT name FROM users WHERE id = 1"), Cell::Text(evil.into()), "kept as it was written");
        assert!(!db.err(Kind::Query, "SELECT ?? FROM users", text(evil)).contains("1064"), "a name, not SQL");
    }
    // SQL that a script glued together: at least no second statement runs.
    assert!(db.err(Kind::Query, "SELECT 1; DROP TABLE users", Param::Null).contains("error 1064"));
    assert_eq!(db.scalar("SELECT COUNT(*) FROM users"), Cell::Int(1));

    assert!(db.err(Kind::Query, "SELEC 1", Param::Null).contains("SQL syntax"));
    assert!(db.err(Kind::Query, "SELECT * FROM nothing", Param::Null).contains("doesn't exist (error 1146)"));
    assert!(db.err(Kind::Query, "SELECT ?", list(&[Param::Int(1), Param::Int(2)])).contains("2 parameters for 1"));
    assert!(db.err(Kind::Query, "COMMIT", Param::Null).contains("MySQL.transaction"));
    assert_eq!(db.scalar("SELECT 1"), Cell::Int(1), "the connection is still good");

    // All or nothing.
    let good = ("UPDATE users SET admin = ?".to_string(), text("1"));
    let e = db.work(Work::Transaction(vec![good.clone(), ("INSERT INTO users (id) VALUES (1)".into(), Param::Null)])).unwrap_err();
    assert!(e.starts_with("statement 2 of 2, so the transaction was given up: Duplicate entry"), "{e}");
    assert_eq!(db.scalar("SELECT admin FROM users"), Cell::Bool(false));
    assert_eq!(db.work(Work::Transaction(vec![good, ("INSERT INTO users (id) VALUES (?)".into(), Param::Int(2))])), Ok(Reply::Yes));
    assert_eq!(db.scalar("SELECT SUM(admin) + COUNT(*) FROM users"), Cell::Int(3));

    // A procedure's later errors count too.
    db.get(Kind::Query, "CREATE PROCEDURE late() SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'too late'", Param::Null);
    db.get(Kind::Query, "CREATE PROCEDURE p(fails INT) IF fails THEN SELECT 1 AS a; CALL late(); ELSE SELECT 2 AS a; SELECT 3 AS b; END IF", Param::Null);
    assert!(db.err(Kind::Query, "CALL p(1)", Param::Null).contains("too late"));
    assert_eq!(db.get(Kind::Scalar, "CALL p(0)", Param::Null), int(2));
    let e = db.work(Work::Transaction(vec![("UPDATE users SET admin = 0".into(), Param::Null), ("CALL p(1)".into(), Param::Null)])).unwrap_err();
    assert!(e.contains("too late"), "{e}");
    assert_eq!(db.scalar("SELECT SUM(admin) FROM users"), Cell::Int(1), "taken back");

    // Too long, too large, too many.
    let start = Instant::now();
    assert!(db.err(Kind::Query, "SELECT SLEEP(20) FROM users", Param::Null).contains("longer than 1 s"));
    let e = db.err(Kind::Query, "SELECT REPEAT('x', 1000) FROM seq_1_to_10000000", Param::Null);
    assert!(e.contains("over 1 MiB"), "{e}");
    assert_eq!(db.scalar("SELECT 1"), Cell::Int(1));
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    let ids: Vec<_> = (0..6).map(|_| db.0.submit("test", one(Kind::Query, "SELECT SLEEP(0.3)", Param::Null))).collect();
    assert!(ids[5].as_ref().unwrap_err().contains("waiting already"), "{ids:?}");
    assert!(db.0.submit("other", one(Kind::Query, "SELECT 1", Param::Null)).is_ok(), "one resource's flood is not another's");
    // Ending waits for what was asked for.
    assert_eq!(db.0.finish(Duration::from_secs(10), |_| ()), 0);
}

#[test]
fn connections_that_break() {
    let Some(mut server) = MariaDb::start("breaks") else { return };
    let limits = Limits { connections: 2, patience: Duration::from_secs(3), ..Limits::default() };
    let mut db = Run::new(&server.url(), limits);
    db.get(Kind::Query, "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, n INT)", Param::Null);

    // Restarted while nothing runs: nobody notices.
    server.down();
    server.up();
    assert_eq!(db.get(Kind::Insert, "INSERT INTO t (n) VALUES (?)", Param::Int(1)), int(1));

    // Killed under a read, which runs again, and under a change, which must not.
    let mut other = Run::new(&server.url(), limits);
    let mut kill = |what: &str| {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let q = format!("SELECT ID FROM information_schema.PROCESSLIST WHERE INFO LIKE '{what}%'");
            if let Reply::Cell(Cell::Int(id)) = other.get(Kind::Scalar, &q, Param::Null) {
                return other.get(Kind::Query, &format!("KILL {id}"), Param::Null);
            }
            assert!(Instant::now() < end, "{what} never ran");
        }
    };
    db.0.submit("test", one(Kind::Scalar, "SELECT SLEEP(1) + 5", Param::Null)).unwrap();
    kill("SELECT SLEEP(1)");
    assert_eq!(db.wait().result, Ok(int(5)));
    db.0.submit("test", one(Kind::Update, "UPDATE t SET n = n + 1 + SLEEP(1)", Param::Null)).unwrap();
    kill("UPDATE t");
    let e = db.wait().result.unwrap_err();
    assert!(e.contains("may or may not have been made"), "{e}");
    assert_eq!(db.scalar("SELECT n FROM t"), Cell::Int(1));
    // Neither does a transaction that had changed something: some tables and statements keep it.
    db.get(Kind::Query, "CREATE TABLE kept (n INT) ENGINE=Aria", Param::Null);
    db.get(Kind::Query, "INSERT INTO kept VALUES (0)", Param::Null);
    db.0.submit("test", Work::Transaction(vec![("UPDATE kept SET n = n + 1".into(), Param::Null), ("DO SLEEP(1)".into(), Param::Null)])).unwrap();
    kill("DO SLEEP");
    let e = db.wait().result.unwrap_err();
    assert!(e.starts_with("statement 2 of 2, so the transaction was given up: the connection"), "{e}");
    assert_eq!(db.scalar("SELECT n FROM kept"), Cell::Int(1));
    // One that had only read starts over.
    db.0.submit("test", Work::Transaction(vec![("SELECT SLEEP(1)".into(), Param::Null), ("UPDATE t SET n = n + 1".into(), Param::Null)])).unwrap();
    kill("SELECT SLEEP(1)");
    assert_eq!(db.wait().result, Ok(Reply::Yes));
    assert_eq!(db.scalar("SELECT n FROM t"), Cell::Int(2));

    // Away for a while: requests wait, and then say why they failed.
    server.down();
    db.0.notes();
    let start = Instant::now();
    db.0.submit("test", one(Kind::Update, "UPDATE t SET n = 10", Param::Null)).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(!db.0.connected());
    server.up();
    assert_eq!(db.wait().result, Ok(int(1)), "it waited for the server");
    assert!(start.elapsed() < Duration::from_secs(20));
    server.down();
    for _ in 0..50 { db.0.submit("test", one(Kind::Query, "SELECT 1", Param::Null)).unwrap(); }
    let start = Instant::now();
    for _ in 0..50 { assert!(db.wait().result.unwrap_err().contains("no database server answers")); }
    assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
    let notes = db.0.notes();
    assert!(matches!(&notes[..], [Note::Lost(_), Note::Connected(v), Note::Lost(_)] if v.starts_with("MariaDB ")), "{notes:?}");
    db.0.submit("test", one(Kind::Query, "SELECT 1", Param::Null)).unwrap();
    let start = Instant::now();
    assert_eq!(db.0.finish(Duration::from_millis(500), |_| ()), 1);
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn signing_in_and_encryption() {
    let made = |dir: &std::path::Path| {
        // An authority of our own and a certificate it signed.
        let openssl = |args: &[&str]| {
            let ok = std::process::Command::new("openssl").current_dir(dir).args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2"]).args(args).output().unwrap();
            assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        };
        openssl(&["-subj", "/CN=test authority", "-keyout", "ca-key.pem", "-out", "ca.pem"]);
        openssl(&["-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1", "-addext", "basicConstraints=critical,CA:FALSE",
            "-CA", "ca.pem", "-CAkey", "ca-key.pem", "-keyout", "key.pem", "-out", "cert.pem"]);
        vec![format!("--ssl-cert={}", dir.join("cert.pem").display()), format!("--ssl-key={}", dir.join("key.pem").display())]
    };
    let Some(server) = MariaDb::start_with("tls", made) else { return };
    let cipher = "SELECT VARIABLE_VALUE FROM information_schema.SESSION_STATUS WHERE VARIABLE_NAME = 'Ssl_cipher'";
    let fails = |url: String, why: &str| {
        let mut db = Run::new(&url, Limits::default());
        let e = db.err(Kind::Query, "SELECT 1", Param::Null);
        assert!(e.contains(why) && !e.contains("s3cret") && !e.contains("wrong-one"), "{e}");
        assert_eq!(db.0.notes().len(), 1, "said once");
    };
    let url = server.url();
    fails(url.replace("s3cret", "wrong-one"), "user name or password");
    fails(format!("{url}nowhere"), "doesn't exist");
    fails(format!("{url}?ssl=true"), "certificate");
    fails(format!("{url}?sslca=/no/such/file"), "can't be read");
    assert_eq!(Run::new(&url, Limits::default()).scalar(cipher), Cell::Text(vec![]));
    for o in ["ssl=skip-verify".to_string(), format!("sslca={}", server.dir().join("ca.pem").display())] {
        assert!(matches!(Run::new(&format!("{url}?{o}"), Limits::default()).scalar(cipher), Cell::Text(c) if !c.is_empty()), "{o}");
    }
}
