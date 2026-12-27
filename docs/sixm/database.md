# Databases: MySQL and MariaDB

SixM v0.4 gives server scripts a MySQL or MariaDB database. FiveM servers use [oxmysql](https://coxdocs.dev/oxmysql) for
that, which needs Node.js and so can't run on SixM. The stock resource `oxmysql` answers to its name and has the functions
its documentation describes, so scripts written for it need no change. It was written for SixM from that documentation.
Without `mysql_connection_string` all of this is off.

## Setting it up

1. Install MariaDB 10.6 or later, or MySQL 8. MariaDB is the usual choice: it has an installer for Windows and a package
   in every Linux distribution. Best on the same PC as the server.
2. Make a database, and a user of its own for the server, with a password you use nowhere else. In the MariaDB client:

   ```sql
   CREATE DATABASE city CHARACTER SET utf8mb4;
   CREATE USER 'city'@'localhost' IDENTIFIED BY 'a long password';
   GRANT ALL ON city.* TO 'city'@'localhost';
   ```

   The user can reach nothing but that database. Don't use `root`.
3. Load the `.sql` files your resources bring: `mariadb -u city -p city < qbcore.sql`.
4. Copy `resources/[sixm]/oxmysql` into your resources folder (or choose it on the dashboard's
   [Setup page](dashboard.md#setup)) and put this into `server.cfg`, above the resources that use it:

   ```
   set mysql_connection_string "mysql://city:a%20long%20password@localhost/city"
   ensure oxmysql
   ```

The log then says `[mysql] connected to MariaDB ...`, or what is wrong. Keep the database's port (3306) closed to the
internet: only the SixM server needs it.

### The connection string

Either form works:

```
mysql://user:password@host:3306/database?ssl=true
user=city;password=a long password;host=localhost;port=3306;database=city
```

In the first, write `@ / ? : # %` and spaces in the password as `%40 %2F %3F %3A %23 %25 %20`. In the second a password can't
hold a `;`. Options are `connectionLimit`, those under [Encryption](#encryption), and `charset`, which is always
`utf8mb4`. Others are ignored, and the log names them.

**It is a secret, and SixM treats it as one.** The log, the console, the dashboard and crash reports never show it. Scripts
that read the convar get `mysql://hidden/<database>`, as some frameworks look the name up there. They can't change
`mysql_*` and `sixm_mysql*` convars either. [Backups](backups.md) leave it out of `.cfg` files, and a restore puts the current one back.

### Settings

All go into `server.cfg` with `set`.

| Convar | Default | What it does |
| --- | --- | --- |
| `mysql_connection_string` | | Where the database is. Without it there is none |
| `mysql_slow_query_warning` | 200 | Logs queries that take this many milliseconds or more; 0 logs none |
| `mysql_debug` | false | `true` logs every query, `["shop", "bank"]` those of some resources |
| `mysql_transaction_isolation_level` | 2 | 1 repeatable read, 2 read committed, 3 read uncommitted, 4 serializable |
| `sixm_mysqlConnections` | 4 | Connections at once, 1 to 32. Goes before `connectionLimit` |
| `sixm_mysqlTimeout` | 30 | Seconds one query may take, 1 to 600 |
| `sixm_mysqlMaxResultBytes` | 8388608 | Largest answer |

The log shows a query with its placeholders, never with their values. The database's own error text can quote one, such as
`Duplicate entry 'Kim'`.

### Encryption

On the same PC there is nothing to encrypt. When the database is on another one, the log warns until the connection is:

| Option | Meaning |
| --- | --- |
| `ssl=true` | The database's certificate must be valid for the host's name and come from a public authority |
| `sslca=C:/SixM/ca.pem` | The same, but from the authority in this file. For your own, and for most hosted databases |
| `ssl=skip-verify` | Encrypted, but anyone who gets between can pose as the database. Only inside a network you trust |

The certificates MySQL and MariaDB make for themselves name no host, so with those `skip-verify` is the only one that works.
Client certificates aren't supported.

## In scripts

### Lua

Add the library to the manifest, before your own scripts:

```lua
server_scripts { '@oxmysql/lib/MySQL.lua', 'server.lua' }
dependency 'oxmysql'
```

```lua
MySQL.ready(function() print('the database answers') end)

RegisterCommand('richest', function()
    local rows = MySQL.query.await('SELECT name, money FROM users WHERE money > ? ORDER BY money DESC LIMIT 5', { 1000 })
    for _, row in ipairs(rows) do print(row.name, row.money) end
end)

-- Without waiting:
MySQL.update('UPDATE users SET money = money + ? WHERE id = ?', { 50, id }, function(changed) print(changed) end)
```

| Function | Gives |
| --- | --- |
| `MySQL.query` | Every row. For a change: `affectedRows`, `changedRows`, `insertId`, `info`, `warningStatus` |
| `MySQL.single` | The first row, or nil |
| `MySQL.scalar` | The first row's first column, or nil |
| `MySQL.insert` | The new row's number |
| `MySQL.update` | How many rows it matched, changed or not |
| `MySQL.prepare` | One statement with one set of values, or a list of sets: a value, a row or all rows, whichever is shortest |
| `MySQL.rawExecute` | The same, always with all rows |
| `MySQL.transaction` | `true` if every query went through, `false` if none was kept |
| `MySQL.ready` | Runs the function once the database answers; `MySQL.ready.await()` waits for it |

Each takes `(sql, values, callback)`, and `.await(sql, values)` waits in the calling thread. If a query fails, `.await` raises
an error that `pcall` can catch, and the callback form logs it and doesn't call back. A transaction gives `false` both ways and logs why.

The older names `MySQL.Sync.fetchAll`, `fetchSingle`, `fetchScalar`, `execute`, `insert`, `prepare` and `transaction`, and the same
under `MySQL.Async`, work too.

```lua
local ok = MySQL.transaction.await({
    { query = 'UPDATE users SET money = money - ? WHERE id = ?', values = { 100, from } },
    { query = 'UPDATE users SET money = money + ? WHERE id = ?', values = { 100, to } },
})
```

`false` means that nothing was saved, with two exceptions the database makes: tables that aren't InnoDB (MyISAM, Aria) keep
their changes, and `CREATE`, `ALTER`, `DROP` and `TRUNCATE` save everything before them at once. Keep both out of transactions.
If the connection breaks at the very end, nobody can know: the log then says that the change may have been made.

A transaction also takes `{ sql, values }` pairs, or a list of SQL texts that share one table of named values.

### JavaScript

`server_scripts { '@oxmysql/lib/MySQL.js', 'server.js' }` gives a global `MySQL` with the same functions. Without a callback
they return a promise. `import` from npm doesn't work, as in every [JavaScript resource](scripting.md#javascript).

```js
const row = await MySQL.single('SELECT * FROM users WHERE id = ?', [id]);
```

### C#

`CitizenFX.Core.MySQL` in `SixM.Core.dll`, with `oxmysql` running. This class is SixM's own.

```csharp
await MySQL.Ready();
var id = await MySQL.InsertAsync("INSERT INTO users (name) VALUES (?)", name);
var row = await MySQL.SingleAsync("SELECT * FROM users WHERE id = ?", id);
var money = await MySQL.ScalarAsync<long>("SELECT money FROM users WHERE id = ?", id);
bool ok = await MySQL.TransactionAsync(("UPDATE a SET x = ?", new object[] { 1 }), ("UPDATE b SET x = ?", new object[] { 2 }));
```

### Exports

Every function is also an export, for all languages: `exports.oxmysql:query(sql, values, callback)`, and
`exports.oxmysql:query_async(sql, values)` or `querySync`, which wait. `execute` and `fetch` are other names of `query`. The library is quicker, and an export
passes at most 65,536 values.

## Values stay values

Put `?` where a value goes and give the values beside the SQL. They travel to the database apart from it, so whatever a player types
is a value and never becomes SQL:

```lua
MySQL.query.await('SELECT * FROM users WHERE name = ?', { name })            -- right
MySQL.query.await("SELECT * FROM users WHERE name = '" .. name .. "'")       -- a player can rewrite this query
```

- `@name` and `:name` take values from `{ name = value }`. A name with no value is NULL.
- `IN (?)` takes a list: `{ { 1, 2, 3 } }`. `VALUES ?` takes a list of lists. An empty list is an error.
- `??` is the name of a column or table. Never let a player choose it.
- Values at the end that are missing are NULL, since a Lua table can't end in nil. Too many are an error.
- A table as a value is an error: store it as text with `json.encode`.
- `prepare` and `rawExecute` take only `?`, one value each.

One call runs one statement. A second one behind a `;` is refused.

## What comes back

| Column | Value |
| --- | --- |
| Whole numbers | A number. `BIGINT UNSIGNED` above 9223372036854775807 loses its last digits. In JavaScript every number above 2^53 does |
| `DECIMAL` | A number up to 15 digits, text above |
| `TINYINT(1)`, `BIT(1)` | `true` or `false`; from `prepare` and `rawExecute` 1 or 0 |
| `DATE`, `DATETIME`, `TIMESTAMP` | Milliseconds since 1970, with the time read in the server PC's time zone. Set the database to the same zone |
| `TIME`, `JSON`, text | Text. Use `json.decode` |
| `BLOB` | Its bytes, as text |
| NULL | nil. In Lua and C# the column is missing from the row; in JavaScript it is `null` |

## When something goes wrong

- **The game never waits.** Queries run on threads of their own. What they bring is handed to scripts in small portions per tick.
- **Queries run side by side.** With several connections, two queries sent without waiting for the first can end in either order.
  Use `.await` or a transaction where the order matters.
- **The database restarts.** SixM connects again by itself. Queries wait up to 15 s for it, then fail. A read
  that was cut off runs again. A change that was cut off is not repeated, because nobody knows whether it was made: the script gets an error that says so.
- **Two queries deadlock.** The database takes one back, and SixM runs that one again, up to three times.
- **A query takes too long** (`sixm_mysqlTimeout`) or brings too much: it ends with an error, and the others go on.
- **Too many wait** (5,000 for one resource, 20,000 or 64 MiB in all): new ones fail at once. One call's values take at most 32 MiB.
- **A resource stops.** What it had already sent still runs, and errors are logged, but nobody gets the answers.
- **The server stops or restarts.** Every player is dropped first: `playerDropped` runs for each, and frameworks save there. They get up to
  5 s for it, then the resources stop, and the queries that still wait get up to 10 s. The log says how many were lost.

## Differences from oxmysql

- `BEGIN`, `COMMIT`, `LOCK TABLES`, `USE` and `SET autocommit` are refused, because the next query may use another connection. Use
  `MySQL.transaction` and `database.table`.
- `MySQL.startTransaction` isn't there yet, and says so.
- An object as a value is an error. Node.js drivers can turn one into SQL.
- There is no `mysql_ui`, and `ghmattimysql` and `mysql-async` don't answer to their names: SixM ignores `provide`. Use
  `@oxmysql/lib/MySQL.lua` in place of `@mysql-async/lib/MySQL.lua`.
- `CREATE PROCEDURE` and a few others can't be prepared on some servers. SixM sends those as they are if they have no `;` inside; load the
  rest with a database tool.

## Moving KVP data

[KVP](scripting.md#resource-kvp) needs no database and stays the simplest choice for a resource of your own. Use a
database when several resources share data, when you need to search it, or when a framework asks for one.

Back up the database with its own tool (`mariadb-dump city > city.sql`): SixM's [backups](backups.md) don't hold it.

## Testing

`cargo test -p sixm-db -p sixm-lua --test real --test database` starts a MariaDB in a temporary folder and checks every call in
the three languages, wrong SQL, injection, lost connections, sign-in, TLS and stopping. It needs `mariadb-server` and is
skipped without it, unless `SIXM_REQUIRE_MARIADB=1`. GitHub's Linux workflow requires it. `SIXM_TEST_MYSQL_URL` points a test at another server, such as MySQL 8.
QBCore's and ESX's cores [ran with it](evidence/2026-12-27-database.md).
