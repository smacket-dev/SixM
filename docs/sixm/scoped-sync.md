# Scoped replication in SixM

Add this line to the server's active configuration (normally `sixm-server.toml`) and restart the server.

```toml
scoped_sync = true
```

Omit the setting or set it to `false` to restore the original relay. Optional streaming settings (defaults shown) apply to the whole server, and any routing bucket can override them:

```toml
stream_radius = 1000        # metres: players stream in for each other at this distance or closer
stream_hysteresis = 100     # metres: and stream out beyond radius + hysteresis
distant_interval_ms = 200   # a streamed-out player is sampled this often; 0 = never (50..1000)
bucket.1 = "Ari, Bea"
bucket.1.stream_radius = 300   # bucket 1 only; its other two settings follow the lines above
```

A bucket override needs players assigned to that bucket. Radius is 10..20,000 m, hysteresis 0..5,000 m. Player scheduling works independently of `ambient`. Servers already running `ambient = true` also get scoped appearance delivery. Clients need no changes.

For local body streaming, add the following setting to the client's `sixm.toml` or set `SIXM_STREAM_PLAYERS=1` before starting the game.

```toml
stream_players = true
```

Both features default to off. Either can run independently, including a SixM client on an upstream server. On a server with `scoped_sync`, the server's stream decisions (protocol 4) decide which players have bodies, whatever `stream_players` says.

## Design

The public [OneSync architecture guide](https://docs.fivem.net/docs/scripting-reference/onesync/) describes a server that tracks world state, limits replication by viewer focus and moves simulation ownership as scope changes. [State bags](https://docs.fivem.net/docs/scripting-manual/networking/state-bags/) associate changeable properties with entities. SixM applies those ideas using its existing Rust types and UDP messages.

| Concern | SixM implementation |
| --- | --- |
| Server view | The server keeps each player's latest full state. The per-recipient filter runs only when building snapshots. Recording, the roster, chat and game rules retain their existing inputs. |
| Player focus | Each connection tracks distance in three dimensions, the stream state and the last send time for each peer. At 16 players there are at most 240 directed pairs per tick, at 128 there are 16,256. |
| Network entities | A player hears of an entity, its state bag and what it does only while it is in scope ([below](#network-entities)). |
| Stream-in and stream-out | Protocol 4 `StreamIn`, `StreamOut` and `StreamPolicy` events (see [protocol](../protocol.md#player-streaming-sixm-v02-protocol-4-serversrcscopers-revived_netstream)). Leaving visibility is a stream-out; leaving the session is a `Leave`. |
| Simulation ownership | The existing ambient area manager selects hosts and moves followers between them. A source change clears pending appearances and the recipient's revision history. |
| Entity properties | The host's existing outfit and vehicle component revisions drive reliable updates. The server uses the same nearest-entity list as the ambient relay, including its distance and capacity limits. |

## Player movement

Every joiner hears its world's policy (`StreamPolicy`: radius, exit distance, distant interval). Every other player starts streamed in. The first sample is immediate. A receiver without a position gets normal 20 Hz updates and its peers keep their stream state. Peers within the radius (default 1,000 metres) get 20 Hz and stay at that rate through radius + hysteresis (default 1,100 metres) to avoid switching repeatedly at the boundary. A peer that goes past that distance is sent `StreamOut` and then a full sample every `distant_interval_ms` (default 200 ms), or nothing with 0. Returning within the radius sends `StreamIn` and restores full rate on that tick. A peer that leaves the session gets `Leave`, streamed out or not. A reused player id starts streamed in.

A distant peer is due half a tick early, because real ticks start a little late: without that slack it was sent every 250 ms. Sparse samples are still lost: the [capacity measurements](CAPACITY.md) found 400–800 ms gaps at 5% loss and 1.2–1.4 s at 20%. Since protocol 4 the client knows a peer is streamed out and draws it `100 + 2 × interval` ms behind (500 ms at the default) with up to 1 s of extrapolation, so gaps are bridged instead of freezing the peer after 250 ms. Empty snapshot heartbeats and reliable event retries continue. Distance scheduling provides no privacy or session isolation; with `distant_interval_ms = 0` no positions of streamed-out players are sent, but their names and other events still are.

## Network entities

An entity comes into scope for a player at `stream_radius` and leaves it past `stream_radius + stream_hysteresis`, like players do. This
covers the entities scripts and players' games make, not [ambient traffic](population.md).

- **Coming in** sends the entity, its vehicle state, its state bag, and the animations and attachments on it, all as they are at that
  moment. Someone who joins gets the same.
- **While it is in scope** every change follows. A change made while the first news still waits replaces it, so a change handler never
  sees an old value after a newer one.
- **Leaving** removes the entity and its bag from the player's game. `Entity(handle).state` is empty from then on, and
  `NetworkDoesNetworkIdExist` is false. Nothing about the entity is sent until it comes back.
- **Owners** always have their entities in scope. What a server script made goes to the nearest player who has it in scope, and the
  server holds it (`NetworkGetEntityOwner` is -1) while nobody does. What a player's game made stays that player's.
- **Warping** a player into a far vehicle brings the vehicle into scope first.
- **Sounds** on an entity a player doesn't have in scope play at its place instead.

Scripts that need something at any distance, such as a blip for a far car, should send it with an event or put it in `GlobalState` or
a player's state. FiveM's OneSync asks the same of scripts. With `scoped_sync` off, every entity in the bucket goes to every player.

Games show network entities from 300 metres. A smaller `stream_radius` makes them appear later than that.

## Scope events

Server scripts hear when a player comes into another player's scope and when it leaves, with FiveM's events and data:

```lua
AddEventHandler('playerEnteredScope', function(data)
    print(GetPlayerName(data['player']) .. ' came into the scope of ' .. GetPlayerName(data['for']))
end)
AddEventHandler('playerLeftScope', function(data)
    print(data['player'] .. ' left the scope of ' .. data['for'])
end)
```

Both IDs are strings, like the ones `GetPlayers` gives, and `source` is empty. JavaScript gets an object and C# an
`IDictionary<string, object>` (or `dynamic`). Each direction is its own event: two players who meet cause two.

- **With `scoped_sync`** the events follow the stream decisions above: in at `stream_radius`, out past
  `stream_radius + stream_hysteresis`. A bucket's own radius counts for its players.
- **Without it** every player in a routing bucket is in the scope of all others there, at any distance. The events then
  come on joins, leaves and bucket moves only.
- A player is in no scope, and has nobody in its own, until its game said where it is. That is a moment after
  `playerJoining`, and again after a bucket move or a restarted game.
- Someone who leaves or changes buckets leaves every scope first. `playerLeftScope` comes before `playerDropped` and
  before `onPlayerBucketChange`, both ways, so an ID that is used again starts with none.
- A resource that starts later isn't told of the players who are already in scope, like in FiveM.

## Local player bodies

FiveM distinguishes [network identity from local handles](https://docs.fivem.net/docs/scripting-manual/networking/ids/). SixM keeps a remote player's session ID, name, map position and interpolation history while releasing the local body and active vehicle copy. Returning to range uses the current sample without a join event. Both dedicated bodies and borrowed puppets follow this policy.

On a server that streams players (it sent `StreamPolicy` or a stream event) the client follows the server: `StreamOut` releases the body even with `stream_players` off, `StreamIn` brings it back. Otherwise, with `stream_players` on, the client applies the default 1,000/1,100 metre thresholds in `crates/revived-net/src/focus.rs` to the local player's position and interpolated remote positions. A missing local position preserves existing membership. When streaming is enabled, the client status JSON includes `body_scope`, the IDs requested for physical representation. Model loading can delay creation.

## Ambient appearances

Every 100 ms the server checks the selected entities against each follower's queued revisions. Pedestrians and vehicles can share a numeric key, so kind is part of the identity. On entry the server queues the latest available appearance, including changes received before the first entity report. A later report for that property replaces an unsent copy in place. Leaving scope discards unsent work and re-entry queues the current value again. Already sequenced reliable messages drain in order. Appearance data can arrive later than movement under backlog pressure.

## Bandwidth

`cargo run --release -p revived-server --example scale -- --clients 16 --layout groups --seconds 30 [--scoped] [--radius M] [--distant-ms N]` runs 16 encoded clients in groups of four, 2 km apart. Server upload (bytes per second, whole server, no loss):

| Settings | Server out (B/s) | Per client (B/s) |
| --- | --- | --- |
| `scoped_sync = false` | 297,244 | 18,578 |
| Scoped, radius 2,500 m (neighbouring groups in range) | 206,157 | 12,885 |
| Scoped, distant every 100 ms | 180,435 | 11,277 |
| Scoped, defaults (1,000 m, every 200 ms) | 122,035 | 7,627 |
| Scoped, `distant_interval_ms = 0` | 63,635 | 3,977 |

Distant players under loss (same layout, 60 s, `--scoped --loss L`): share of the client's draws of streamed-out players that held one still. `--old-client` draws them as clients before protocol 4 did.

| Loss each way | Worst sample gap | Frozen, old client | Frozen, protocol 4 client |
| --- | --- | --- | --- |
| 0 % | 200 ms | 0.00 % | 0.00 % |
| 5 % | 800 ms | 0.28 % | 0.00 % |
| 20 % | 1,400 ms | 5.00 % | 0.00 % |
| 20 %, 40 ms latency + 0–30 ms jitter (seed 7) | 1,400 ms | 12.82 % | 0.00 % |

## Verification

`cargo test -p revived-server --test session entity_scope` covers entities and state bags coming into scope and leaving it at 20% loss
with reordering, changes while a player joins, and owners. A [soak with 32 bots](evidence/2026-12-27-saved-entities.md) sent about 40%
less entity traffic with `scoped_sync` on.

Run `cargo test --workspace --exclude revived` (the session tests in `server/tests/session/scoped.rs` cover the policy per bucket, repeated boundary crossings under 20 % loss with reordering, stream-out then leave and slot reuse, and a player moving to another bucket) and `cargo test -p revived --lib streaming` for the client's body decisions. The encoded session test uses two groups of eight vehicle occupants separated by 2,000 metres. Each viewer receives 7 x 20 + 8 x 5 = 180 entries per second versus 15 x 20 = 300 at full rate. This counts player entries only. Packet headers, acknowledgments and reliable events also consume bandwidth.

For an in-game check, drive across both thresholds, return at speed, and watch for pauses or stale vehicles. The client log shows `#N streamed out` and `#N streamed in`. With ambient sync enabled, check outfits and fitted parts after a late join and a host handoff.
