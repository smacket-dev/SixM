# Restarting a resource 500 times

2026-12-27, Linux, debug build, no game. The test is `five_hundred_restarts_leave_nothing_behind` in
[`server/tests/session/restarts.rs`](../../../server/tests/session/restarts.rs):

```sh
cargo test -p revived-server --test session restarts
```

One resource with Lua and JavaScript scripts registers event handlers, exports, commands, state handlers and threads, and makes an
entity, a pickup, a page and a blip. The test restarts it 500 times. In between, 20 restarts to a broken copy are refused or
undone.

| After restarts | Memory of the whole process (RSS) |
| --- | --- |
| 50 | 39.3 MiB |
| 100 | 39.3 MiB |
| 150 to 500 | 39.4 MiB |

- At each step the server held the same 4 handlers, 2 exports, 2 commands, 1 state handler and 7 threads, and 1 entity, 1 pickup,
  1 page and 1 blip. After the final stop it held none.
- The whole run took about 12 seconds.
- `restarts_leave_no_queries_or_connections` in [`crates/sixm-lua/tests/database.rs`](../../../crates/sixm-lua/tests/database.rs)
  does another 500 restarts with queries under way against a real MariaDB: none is left waiting, and no connection stays open.

This doesn't show what a restart does inside GTA VI, or how a server with players and many resources behaves.
