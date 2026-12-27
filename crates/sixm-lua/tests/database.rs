//! SixM v0.4: the stock resource `oxmysql` with a real MariaDB: its Lua and JavaScript libraries, its exports and
//! C#'s `MySQL`, through the real resource manager. Skipped without `mariadbd` unless `SIXM_REQUIRE_MARIADB=1`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::{Manager, Runtime};

#[path = "dotnet/build.rs"]
mod build;
#[path = "../../sixm-db/tests/mariadb/mod.rs"]
mod mariadb;
use mariadb::MariaDb;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Server {
    m: Manager<LuaRuntime>,
    dir: PathBuf,
    now: u64,
    /// Every line so far.
    log: Vec<String>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Server {
    /// A resources folder with the stock `oxmysql` and `resources`: name, scripts for the manifest, files.
    fn new(name: &str, resources: &[(&str, &str, &[(&str, &str)])]) -> Self {
        let dir = std::env::temp_dir().join(format!("sixm-oxmysql-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("oxmysql/lib")).unwrap();
        for f in ["fxmanifest.lua", "server.lua", "lib/MySQL.lua", "lib/MySQL.js"] {
            std::fs::copy(repo().join("resources/[sixm]/oxmysql").join(f), dir.join("oxmysql").join(f)).unwrap();
        }
        for (name, scripts, files) in resources {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::write(dir.join(name).join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta6'\ndependency 'oxmysql'\nserver_scripts {{ {scripts} }}\n")).unwrap();
            for (f, text) in *files {
                std::fs::write(dir.join(name).join(f), text).unwrap();
            }
        }
        // C# compiles its handlers at their first run.
        let limits = Limits { call: Duration::from_secs(2), start: Duration::from_secs(10), ..Limits::default() };
        Self { m: Manager::new(&dir, LuaRuntime::new(&dir, limits)), dir, now: 0, log: Vec::new() }
    }

    fn convar(&mut self, name: &str, value: &str) {
        self.m.runtime_mut().convar(name, value);
    }

    fn ensure(&mut self, name: &str) {
        let o = self.m.run_line(&format!("ensure {name}")).unwrap().unwrap();
        assert!(o.ok(), "{:?}", o.events);
    }

    fn tick(&mut self) {
        self.now += 10;
        self.m.runtime_mut().tick(self.now);
        self.lines();
    }

    fn lines(&mut self) {
        for l in self.m.runtime_mut().take_log() {
            assert!(!l.text.contains("s3cret") && !l.text.contains("127.0.0.1"), "a secret in the log: {}", l.text);
            self.log.push(format!("{}: {}{}", l.resource, if l.error { "ERROR " } else { "" }, l.text.replace('\t', " ")));
        }
    }

    /// Runs a command, then ticks until the log has each of `want`.
    fn run(&mut self, command: &str, want: &[&str]) {
        if !command.is_empty() {
            self.m.runtime_mut().run_command(0, command, &[], command).unwrap();
        }
        self.until(want);
    }

    fn until(&mut self, want: &[&str]) {
        let start = Instant::now();
        while !want.iter().all(|w| self.log.iter().any(|l| l.contains(w))) {
            assert!(start.elapsed() < Duration::from_secs(20), "never logged {want:?}; got {:#?}", self.log);
            self.tick();
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    fn has(&self, what: &str) -> bool {
        self.log.iter().any(|l| l.contains(what))
    }
}

const LUA: &str = r#"
MySQL.ready(function() print('ready') end)
CreateThread(function()
    MySQL.ready.await()
    MySQL.query.await('CREATE TABLE users (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(80), money INT, job VARCHAR(20), data JSON)')
    print('made')
end)

RegisterCommand('kinds', function()
    local id = MySQL.insert.await('INSERT INTO users (name, money, job) VALUES (?, ?, ?)', { 'Kim', 500, nil })
    print('insert', id)
    print('update', MySQL.update.await('UPDATE users SET money = money + ? WHERE id = ?', { 50, id }))
    print('scalar', MySQL.scalar.await('SELECT money FROM users WHERE id = ?', { id }), MySQL.scalar.await('SELECT 1 FROM users WHERE id = -1'))
    local row = MySQL.single.await('SELECT * FROM users WHERE name = @name AND money > :least', { ['@name'] = 'Kim', least = 10 })
    print('single', row.id == id, row.name, row.money, row.job)
    local rows = MySQL.query.await('SELECT * FROM users')
    print('query', #rows, rows[1].name)
    print('empty', #MySQL.query.await('SELECT * FROM users WHERE id < 0'), MySQL.single.await('SELECT * FROM users WHERE id < 0'))
    print('prepare', json.encode(MySQL.prepare.await('SELECT ? + 1', { { 1 }, { 2 } })), MySQL.prepare.await('SELECT money FROM users WHERE id = ?', { id }))
    print('raw', json.encode(MySQL.rawExecute.await('SELECT ? AS a', { 7 })))
    print('changed', json.encode(MySQL.query.await('UPDATE users SET job = "taxi"').affectedRows))
    MySQL.scalar('SELECT 41 + ?', { 1 }, function(v) print('callback', v) end)
    MySQL.scalar('SELECT 6 * 7', function(v) print('no values', v) end)
    MySQL.Async.fetchAll('SELECT @a AS a', { ['@a'] = 'old' }, function(r) print('async', r[1].a) end)
    print('sync', MySQL.Sync.fetchScalar('SELECT 5'), MySQL.Sync.execute('UPDATE users SET money = 1 WHERE id = -5'))
    local t = {}
    for i = 1, 70000 do t[i] = i end
    print('large', pcall(MySQL.scalar.await, 'SELECT 1 FROM users WHERE id IN (?)', { t }))
end)

RegisterCommand('wrong', function()
    print('bad sql', pcall(MySQL.query.await, 'SELEC 1'))
    MySQL.query('SELECT * FROM nowhere WHERE a = ?', { 'hidden value' }, function() print('NOT REACHED') end)
    print('two', pcall(MySQL.query.await, 'SELECT 1; DROP TABLE users'))
    print('vector', pcall(MySQL.query.await, 'SELECT ?', { vector3(1, 2, 3) }))
    print('function', pcall(MySQL.query.await, 'SELECT ?', { print }))
    print('no sql', pcall(MySQL.query.await, nil))
    local loop = {} loop[1] = loop
    print('loop', pcall(MySQL.query.await, 'SELECT ?', loop))
    -- What a player's event could hold: small to send, large once its gaps are filled in.
    local holes = {}
    for i = 1, 40 do holes[i] = { [1048576] = 1 } end
    print('holes', pcall(MySQL.insert.await, 'INSERT INTO users (name) VALUES (?)', { holes }))
    print('hole', #MySQL.query.await('SELECT ? AS a, ? AS b, ? AS c', { [3] = 1 }))
    local evil = "x' OR '1'='1"
    print('injected', #MySQL.query.await('SELECT * FROM users WHERE name = ?', { evil }), #MySQL.query.await('SELECT * FROM users WHERE name = @n', { n = evil }))
    print('all errors')
end)

RegisterCommand('transactions', function()
    local count = function() return MySQL.scalar.await('SELECT COUNT(*) FROM users') end
    local before = count()
    print('t1', MySQL.transaction.await({
        { query = 'INSERT INTO users (name) VALUES (?)', values = { 'a' } },
        { query = 'INSERT INTO users (name) VALUES (@n)', parameters = { n = 'b' } },
        { 'INSERT INTO users (name) VALUES (?)', { 'c' } },
    }), count() - before)
    print('t2', MySQL.transaction.await({ 'INSERT INTO users (name) VALUES (:n)', 'INSERT INTO nowhere VALUES (1)' }, { n = 'd' }), count() - before)
    MySQL.transaction({ 'UPDATE users SET money = 3 WHERE name = @n' }, { n = 'a' }, function(ok) print('t3', ok) end)
    print('t4', MySQL.transaction.await({}))
end)

RegisterCommand('through_exports', function()
    exports.oxmysql:scalar('SELECT ? + 1', { 1 }, function(v) print('export', v) end)
    print('export async', exports.oxmysql:query_async('SELECT 3 AS n')[1].n, exports.oxmysql:scalarSync('SELECT 4'))
    print('export error', pcall(function() return exports.oxmysql:query_async('SELEC 1') end))
    exports.oxmysql:execute('SELECT * FROM nowhere')
end)

RegisterCommand('slow', function() MySQL.query.await('SELECT SLEEP(?)', { 0.3 }) print('slept') end)
"#;

const JS: &str = r#"
RegisterCommand('js_db', async () => {
    await MySQL.ready();
    const id = await MySQL.insert('INSERT INTO users (name, money) VALUES (?, ?)', ['Jo', 9]);
    const row = await MySQL.single('SELECT id, name, money, job FROM users WHERE id = ?', [id]);
    console.log('js row', row.id === id, row.name, row.money, row.job === null);
    console.log('js rows', (await MySQL.query('SELECT * FROM users WHERE name = @n', { n: 'Jo' })).length, JSON.stringify(await MySQL.query('SELECT 1 FROM users WHERE id < 0')));
    MySQL.scalar('SELECT 8', (v) => console.log('js callback', v));
    try { await MySQL.query('SELEC 1'); } catch (e) { console.log('js caught', e.message.includes('SQL syntax')); }
    console.log('js transaction', await MySQL.transaction([['UPDATE users SET money = ? WHERE id = ?', [10, id]]]), await MySQL.transaction(['SELEC 1']));
    console.log('js export', await exports.oxmysql.scalar_async('SELECT ?', [12]));
}, false);
"#;

#[test]
fn lua_javascript_and_exports() {
    let Some(db) = MariaDb::start("oxmysql") else { return };
    let mut s = Server::new("all", &[
        ("app", "'@oxmysql/lib/MySQL.lua', 'main.lua'", &[("main.lua", LUA)]),
        ("jsapp", "'@oxmysql/lib/MySQL.js', 'main.js'", &[("main.js", JS)]),
    ]);
    s.convar("mysql_connection_string", &db.url());
    s.ensure("app");
    s.ensure("jsapp");
    s.until(&["app: ready", "app: made", "mysql: connected to MariaDB"]);
    s.run("kinds", &[
        "insert 1", "update 1", "scalar 550 nil", "single true Kim 550 nil", "query 1 Kim", "empty 0 nil", "prepare [2,3] 550", "raw [{\"a\":7}]",
        "changed 1", "callback 42", "no values 42", "async old", "sync 5 0", "large false",
    ]);
    s.run("wrong", &[
        "bad sql false", "(in: SELEC 1)", "app: ERROR database error: ", "two false", "vector false", "json.encode", "a function can't be a parameter",
        "no sql false", "the SQL is not a string", "loop false", "holes false", "too many gaps", "hole 1", "injected 0 0", "all errors",
    ]);
    assert!(!s.has("NOT REACHED") && !s.has("hidden value"), "{:#?}", s.log);
    s.run("transactions", &["t1 true 3", "t2 false 3", "t3 true", "t4 false", "ERROR database error: the transaction has no queries"]);
    s.run("through_exports", &["export 2", "export async 3 4", "export error false", "oxmysql: ERROR database error (for app): "]);
    s.run("js_db", &["js row true Jo 9 true", "js rows 1 []", "js callback 8", "js caught true", "js transaction true false", "js export 12"]);
    assert!(!s.has("slow database query, 3"));
    s.run("slow", &["slept", "app: slow database query, 3"]);
    s.convar("mysql_debug", "[\"app\"]");
    s.run("slow", &[]);
    s.run("kinds", &["app: database query, "]);
    // Settings that change keep what waits and what answers.
    s.convar("sixm_mysqlTimeout", "1");
    s.convar("sixm_mysqlTimeout", "never");
    s.until(&["mysql: ERROR sixm_mysqlTimeout: \"never\" is not a number of seconds"]);
    s.log.clear();
    s.run("kinds", &["scalar 550 nil", "large false"]);
}

#[test]
fn stopping_restarting_and_no_database() {
    const SAVES: &str = r#"
        AddEventHandler('onResourceStop', function(name)
            if name ~= GetCurrentResourceName() then return end
            for i = 1, 20 do MySQL.insert('INSERT INTO saved (n) VALUES (?)', { i }, function() print('NOT REACHED') end) end
            MySQL.insert('INSERT INTO nowhere VALUES (1)')
        end)
        AddEventHandler('playerDropped', function(why)
            local name = GetPlayerName(source)
            CreateThread(function()
                MySQL.query.await('CREATE TABLE IF NOT EXISTS people (name VARCHAR(20))')
                Wait(20)
                MySQL.insert.await('INSERT INTO people VALUES (?)', { name })
                Wait(20)
                print('left', name, why, MySQL.scalar.await('SELECT COUNT(*) FROM people WHERE name = ?', { name }))
            end)
        end)
        RegisterCommand('count', function() print('saved', MySQL.scalar.await('SELECT COUNT(*) FROM saved')) end)
        RegisterCommand('hidden', function() print('string', GetConvar('mysql_connection_string', 'none')) end)
        MySQL.query('CREATE TABLE IF NOT EXISTS saved (n INT)', {}, function() print('table') end)
    "#;
    let Some(mut db) = MariaDb::start("oxmysql-stop") else { return };
    let mut s = Server::new("stop", &[("saver", "'@oxmysql/lib/MySQL.lua', 'main.lua'", &[("main.lua", SAVES)])]);
    s.ensure("saver");
    s.until(&["oxmysql: no database: set mysql_connection_string", "saver: ERROR database error: there is no database: set mysql_connection_string in server.cfg"]);
    s.convar("mysql_connection_string", "mysql://sixm:s3cret@");
    s.convar("mysql_connection_string", "nonsense s3cret");
    s.until(&["mysql: ERROR mysql_connection_string can't be used: "]);
    s.m.run_line("stop saver").unwrap().unwrap();
    s.tick();
    s.convar("mysql_connection_string", &db.url());
    s.ensure("saver");
    s.until(&["saver: table"]);
    s.run("hidden", &["string mysql://hidden/sixm"]);
    // What a stopping resource saves gets there, and its errors to the log.
    s.log.clear();
    s.m.run_line("stop saver").unwrap().unwrap();
    s.until(&["saver: ERROR database error: "]);
    s.ensure("saver");
    // The connections work side by side: a save may still be on its way.
    s.run("count", &["saved "]);
    let saved = |s: &Server| s.log.iter().filter_map(|l| l.strip_prefix("saver: saved ")).next_back().unwrap().parse::<u32>().unwrap();
    let start = Instant::now();
    while saved(&s) % 20 != 0 || saved(&s) == 0 {
        assert!(start.elapsed() < Duration::from_secs(10), "{}", saved(&s));
        s.log.clear();
        s.run("count", &["saved "]);
    }
    // The new run hears nothing of the old one's queries, so the log has their errors.
    s.log.clear();
    s.m.run_line("restart saver").unwrap().unwrap();
    s.until(&["saver: ERROR database error: "]);
    loop {
        s.log.clear();
        s.run("count", &["saved "]);
        if saved(&s) >= 40 && saved(&s) % 20 == 0 { break; }
        assert!(start.elapsed() < Duration::from_secs(20), "{}", saved(&s));
    }
    let before = saved(&s);
    assert!(!s.has("NOT REACHED"));
    // The database restarts under the script.
    db.down();
    s.log.clear();
    s.m.runtime_mut().run_command(0, "count", &[], "count").unwrap();
    for _ in 0..20 { s.tick(); std::thread::sleep(Duration::from_millis(10)); }
    db.up();
    s.until(&["saver: saved "]);
    assert_eq!(saved(&s), before);
    // Everyone leaves when the server ends, and a script saves them in steps.
    s.m.runtime_mut().player_joined(3, "Kim");
    s.m.runtime_mut().player_joined(4, "Jo");
    s.m.runtime_mut().drop_everyone("bye", Duration::from_secs(5));
    s.lines();
    for who in ["Kim", "Jo"] { assert!(s.has(&format!("saver: left {who} bye 1")), "{:#?}", s.log); }
    // The server's end waits for what a stopping resource saves.
    s.m.stop_all();
    assert_eq!(s.m.runtime_mut().finish_database(Duration::from_secs(10)), 0);
    s.lines();
    let mut again = Server::new("again", &[("saver", "'@oxmysql/lib/MySQL.lua', 'main.lua'", &[("main.lua", SAVES)])]);
    again.convar("mysql_connection_string", &db.url());
    again.ensure("saver");
    again.run("count", &["saved "]);
    assert_eq!(saved(&again), before + 20, "{:#?}", s.log);
}

#[test]
fn csharp() {
    let Some(db) = MariaDb::start("oxmysql-cs") else { return };
    let Some((host, out)) = build::build(&repo(), "crates/sixm-lua/tests/dotnet/Fixture", "sixm-dotnet-database") else { return };
    std::env::set_var("SIXM_DOTNET_HOST", &host);
    let mut s = Server::new("cs", &[("cs", "'Fixture.net.dll'", &[]), ("setup", "'@oxmysql/lib/MySQL.lua', 'main.lua'", &[
        ("main.lua", "MySQL.query('CREATE TABLE cs (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(80), money BIGINT)', function() print('made') end)"),
    ])]);
    std::fs::copy(out.join("Fixture.net.dll"), s.dir.join("cs/Fixture.net.dll")).unwrap();
    s.m = Manager::new(&s.dir, LuaRuntime::new(&s.dir, Limits { call: Duration::from_secs(2), start: Duration::from_secs(10), ..Limits::default() }));
    s.convar("mysql_connection_string", &db.url());
    s.ensure("setup");
    s.until(&["setup: made"]);
    s.ensure("cs");
    s.run("cs_db", &["cs row Kim' OR 1=1 500", "cs update 1", "cs scalar 400 True", "cs rows 1 True", "cs transaction False 1", "cs null True", "cs caught True"]);
}

/// A resource that restarts with queries on their way, 500 times: what it saved gets there, no copy hears another's
/// answers, and neither queries nor connections stay.
#[test]
fn restarts_leave_no_queries_or_connections() {
    const BUSY: &str = r#"
        local run = GetConvarInt('run', 0)
        MySQL.insert('INSERT INTO busy (run) VALUES (?)', { run }, function() if GetConvarInt('run', 0) ~= run then print('OLD COPY HEARD') end end)
        MySQL.scalar('SELECT ?', { run }, function(v) if v ~= run then print('ANOTHER ANSWER', v, run) end end)
        CreateThread(function() MySQL.query.await('SELECT SLEEP(0.001)') MySQL.query.await('SELECT 1') end)
        RegisterCommand('total', function()
            print('total', MySQL.scalar.await('SELECT COUNT(DISTINCT run) FROM busy'), MySQL.scalar.await('SELECT COUNT(*) FROM information_schema.processlist') <= 9)
        end)
    "#;
    let Some(db) = MariaDb::start("oxmysql-restarts") else { return };
    let mut s = Server::new("restarts", &[
        ("table", "'@oxmysql/lib/MySQL.lua', 'main.lua'", &[("main.lua", "MySQL.query('CREATE TABLE busy (run INT)', {}, function() print('made') end)")]),
        ("busy", "'@oxmysql/lib/MySQL.lua', 'main.lua'", &[("main.lua", BUSY)]),
    ]);
    s.convar("mysql_connection_string", &db.url());
    s.ensure("table");
    s.until(&["table: made"]);
    s.ensure("busy");
    for run in 1..=500 {
        s.convar("run", &run.to_string());
        assert!(s.m.run_line("restart busy").unwrap().unwrap().ok());
        // Some copies end before their queries are even sent, some after a few answers.
        for _ in 0..run % 4 { s.tick(); }
    }
    let start = Instant::now();
    while !s.has("busy: total 501 true") {
        assert!(start.elapsed() < Duration::from_secs(20), "{:#?}", s.log);
        s.log.retain(|l| !l.contains("total"));
        s.run("total", &["total"]);
    }
    assert!(!s.has("OLD COPY") && !s.has("ANOTHER") && !s.has("ERROR"), "{:#?}", s.log);
    s.m.run_line("stop busy").unwrap().unwrap();
    assert_eq!(s.m.runtime_mut().finish_database(Duration::from_secs(20)), 0);
}
