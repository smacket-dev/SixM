# Routing buckets

Run multiple independent worlds on one SixM server port. Add a line per group to the active server configuration and restart the server.

```toml
bucket.1 = "Ari, Bea"
bucket.2 = "Cam, Dee"
```

Ari and Bea play together. Cam and Dee share another world. Everyone else joins bucket 0. Remove all bucket lines and restart to restore a single world. Players' games need no settings for it.

## Assignment

- Use bucket numbers 1 through 15 here; scripts can use up to 255. Bucket 0 is implicit. The server rejects repeated bucket numbers, repeated names, empty list entries and names longer than 24 UTF-8 bytes.
- The server trims names and ignores ASCII case. A comma separates names. Names containing commas cannot be assigned through this format.
- Assignment happens at join time. To change groups, disconnect and reconnect under a name assigned to the desired world. A connected endpoint cannot switch worlds by resending a different Hello. After an unclean disconnect the old endpoint may need to time out first.
- With name assignments configured, players must supply a nonempty name so generated names cannot collide with them.

**Use buckets to organize play.** Clients choose their own names and the server password covers every bucket. Anyone who can join can claim an available name. Use separate access-controlled servers for groups requiring independent admission.

## Moves by server scripts

Server Lua can move a connected player or a script's entity to another bucket with
`SetPlayerRoutingBucket` and `SetEntityRoutingBucket`, and refuse players' entities in a bucket
with `SetRoutingBucketEntityLockdownMode`, and turn a bucket's NPCs and traffic off with
`SetRoutingBucketPopulationEnabled` ([population.md](population.md)). Buckets 0 to 255 work; one no configuration names is
made when a script first uses it. A moved player keeps its connection and its ID; if its game
restarts it returns to the bucket the script put it in, not to its name assignment. Player names
are unique across all buckets. See [scripting.md](scripting.md#entities-players-and-routing-buckets).

## What each world owns

The [FiveM routing bucket design](https://docs.fivem.net/docs/cookbook/2020/11/27/routing-buckets-split-game-state/) groups players and entities and gives each group its own population management. SixM implements that separation in [the Rust packet router](../../server/src/routing.rs). The router selects a world before the existing session code handles a packet. Each world has its own connections, reliable queues, membership, movement snapshots, chat, appearance cache, weather authority, object history, map state (IPLs, interior entity sets and doors, see [map-state.md](map-state.md)), PvP state and ambient host selection.

A late joiner receives only their world's history, even when two worlds have changed the same object at the same coordinates. World object history survives an empty bucket until server restart. The same [distance-based replication and streaming](scoped-sync.md) settings can be used within each group.

## What crosses buckets

Only this reaches players in every bucket:

| What | Note |
| --- | --- |
| `GlobalState` | Entity and player state bags stay in their bucket. |
| `TriggerClientEvent` and `TriggerLatentClientEvent` to `-1` | As in FiveM. To reach one bucket, send to its players one by one. |
| Announcements by the server, such as before a restart | Players' chat stays in their bucket. |
| [Replicated convars](convars.md) (`setr`) | |
| The clock, and which client resources run | |
| Player IDs and names | A script can see them all. `GetPlayers` on the server lists every bucket. |
| [Voice channel](voice.md) membership | Two players in one channel hear each other only in the same bucket. |

Everything else stays inside: movement, chat, voice, weapons and damage, animations, explosions, fire and particles, sounds, pickups,
entities and their state bags, vehicles, map state, wanted levels, weather and ambient traffic. A server script that names a player
reaches them in any bucket. The test `isolation::` sends on each channel in one bucket and checks that players in another hear nothing,
with and without `scoped_sync`.

## What the server shares

All worlds share the UDP socket, clock settings, build checks, password, configured rules and player limit. `max_players` counts players in all buckets together (default 16). Player IDs are unique across worlds so the existing recorder can distinguish players. A released ID can be reused in any bucket.

Discovery shows total occupancy and capacity. With buckets enabled it omits player names because a discovery query has no world assignment. The operator can see grouped rosters in the periodic console output. Logs and optional recordings cover all worlds.

## Verification

Run `cargo test -p revived-server --test session isolation::` for the channels above.

Run `cargo test -p revived-server --test session routing::` for assignment validation, same-position isolation, independent hosts and late-join history, shared capacity, password checks, disconnects, timeouts and slot reuse.

For a local check, run four bots at the same location with the names above. Each should see one other player. Enable `ambient = true` and have one bot in each pair offer to host. Each follower should report the host in its own pair.
