# Wanted levels and police

SixM v0.2, protocol 17. Written from FiveM's public native reference (`SetPlayerWantedLevel`,
`GetPlayerWantedLevel`, `ClearPlayerWantedLevel`, `SetMaxWantedLevel`, `EnableDispatchService`), never its source.
Code: `server/src/wanted.rs`, `crates/sixm-lua/src/world.rs`, `crates/sixm-lua-client/src/game.rs`,
`client/src/game/dedicated.rs` (`wanted_rules_tick`). Not verified in game.

## How it works

- **The server holds every player's wanted level, as each game reports it.** Each game reports its own level (on
  change and every 10 s while above 0). As on FiveM, the server trusts a game's report up to the routing bucket's
  maximum: it caps it there, keeps it and relays it to the rest of the bucket. A report above the maximum is answered
  with a `WantedSet` down to it. Raises are rate limited; a report that lowers the level always gets through (a game
  doesn't repeat a 0). After the server sends a `WantedSet` (a script, a lowered maximum, a cap), a report that
  differs is taken for one sent before the game applied it and ignored for 2 s, or until the game reports the set
  level (`wanted_stats.stale` counts them). A game that can't apply it is believed again after that. A player who joins late, or moves into a
  bucket, hears everyone's level above 0 and the bucket's rules; a mover's own level is capped at the new bucket's
  maximum.
- **Rules are per routing bucket**: a maximum wanted level (0 to 6) and the dispatch services that are off, with
  FiveM's service numbers (1 police automobile, 2 police helicopter, 3 fire department, 4 SWAT, 5 ambulance, ...
  15 biker backup). Players hear them on join, on a bucket move and whenever they change. GTA VI has a single police
  dispatch switch (`SET_POLICE_DISPATCH_DISABLED`): SixM turns police off while service 1 is off. The other services
  are held and read back, but GTA VI can't turn them off one by one.
- **The wanted player hosts the police.** The game's police only answer to its own player, so the wanted player
  hosts its area's ambient population (`ambient = true`) and its officers are synced from its game to everyone
  near it. When it leaves, the area goes to the next host, the most wanted player first, and the copies of its
  officers on that game become its own. While a bucket's police dispatch is off, a wanted level doesn't move hosting.

## Config

```toml
max_wanted_level = 6   # 0..6: every bucket's starting maximum
police = true          # false: every law service starts off in every bucket
```

## Server scripts

Server-side wanted natives are SixM extras: FiveM has these on the client only. The routing bucket argument is
SixM's too.

| Function | Notes |
| --- | --- |
| `SetPlayerWantedLevel(player, level, delayed)` | Held at once (reads see it), capped at the player's bucket's maximum; the game is told |
| `ClearPlayerWantedLevel(player)` | Level 0 |
| `GetPlayerWantedLevel(player)`, `IsPlayerWantedLevelGreater(player, n)` | The level the server holds |
| `SetMaxWantedLevel(level, bucket)` | SixM takes a routing bucket as the last argument (default 0). Levels above it come down |
| `GetMaxWantedLevel(bucket)` | |
| `EnableDispatchService(service, toggle, bucket)` | FiveM's name; `SetDispatchServiceActive` is an alias. Service 1..15 (anything else is an error) |
| `IsDispatchServiceActive(service, bucket)` | SixM extra |

JavaScript has the same functions, C# has them under `API`.

## Client scripts

`GetPlayerWantedLevel` (the local player from its game, others as the server relays them),
`IsPlayerWantedLevelGreater`, `SetPlayerWantedLevel`, `SetPlayerWantedLevelNoDrop`, `ClearPlayerWantedLevel` (the
local player only), `SetPlayerWantedLevelNow` (does nothing: GTA VI applies a level at once), `SetMaxWantedLevel`,
`GetMaxWantedLevel`, `EnableDispatchService` (alias `SetDispatchServiceActive`), `IsDispatchServiceActive` (SixM
extra). Limits a client script set are dropped when the game leaves the server. The server's rules come first: a client
script can lower the maximum or turn services off, never raise or turn back on what the server set.

## Not done yet

`SetPoliceIgnorePlayer`, `SetEveryoneIgnorePlayer`, `SetDispatchCopsForPlayer` and `SetWantedLevelMultiplier`
aren't implemented.

## Checks

- `cargo test -p revived-proto` (encoding and limits), `cargo test -p revived-server --lib wanted` (rules, config),
  `cargo test -p revived-server --test session wanted` (at 20% loss with reordering: capping, late joiners, bucket
  moves, the wanted host leaving, police off, server scripts), `cargo test -p sixm-lua-client --test game wanted`.
- One PC, bots only: start a server with `ambient = true` and `max_wanted_level = 2`, then
  `revived-bot --name robber --circle 0,0,10 --wanted 4 --ambient-host 3 --seconds 25`,
  `revived-bot --name witness --circle 20,0,10 --ambient-host 3` and
  `revived-bot --name late --circle 40,0,10 --loss 0.2 --latency-ms 60`. The robber logs "the server set our level
  to 2", the others log "#1 wanted level 2" and the robber as ambient host; when the robber leaves, the witness
  hosts.
- In game (open): get a wanted level with a bot nearby and check the cap, a server-set level, police off, and the
  police staying on the wanted player after the area's host leaves.
