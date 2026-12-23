# Interiors and map state

SixM v0.2, protocol 12. Code: `server/src/map.rs`, `crates/revived-proto/src/map.rs`,
`crates/sixm-lua/src/world.rs` (server natives), `crates/sixm-lua-client/src/map.rs` (`MapSync`) and
`crates/sixm-lua-client/src/game/map.rs` (client natives), `client/src/sixm/map_rules.rs` and
`client/src/game/map_fx.rs` (the game). Written from FiveM's public native reference only.

## What FiveM does and what SixM adds

In FiveM, map state belongs to each client: a resource's client script calls `RequestIpl`,
`ActivateInteriorEntitySet` or `DoorSystemSetDoorState` on every player's game, and a late joiner or a player
moving to another routing bucket only matches if the script repeats itself. SixM keeps those client natives
and adds a **server-held map state per routing bucket** that the server gives every player of the bucket.

| Held per bucket | Key | Value |
| --- | --- | --- |
| IPLs (map variants) | name, lowercased | active or removed |
| Interior entity sets | interior point and set name | active or removed |
| Doors of the door system | the script's door hash | model, place, lock state, open ratio |

At most 512 IPLs, 512 entity sets and 1,024 doors per bucket. Names are 1 to 64 bytes without control
characters. Nothing is undone when the resource that set a state stops (FiveM's client natives aren't either).

## Server natives (Lua and JavaScript)

| Native | Does |
| --- | --- |
| `SetRoutingBucketIpl(bucket, iplName, active)` | Every player of the bucket requests (true) or removes (false) the IPL |
| `ClearRoutingBucketIpl(bucket, iplName)` | The bucket stops holding it: each game goes back to what it had |
| `IsRoutingBucketIplActive(bucket, iplName)`, `GetRoutingBucketIpls(bucket)` | Read it (`{ [name] = true/false }`) |
| `SetRoutingBucketInteriorEntitySet(bucket, x, y, z, setName, active)` | The entity set of the interior at that point (each client's `GetInteriorAtCoords`), then `RefreshInterior` |
| `ClearRoutingBucketInteriorEntitySet(bucket, x, y, z, setName)`, `IsRoutingBucketInteriorEntitySetActive(...)` | As for IPLs |
| `AddRoutingBucketDoor(bucket, doorHash, modelHash, x, y, z)` | The door joins the bucket's door system, unlocked (adding again moves it, keeping its state) |
| `RemoveRoutingBucketDoor(bucket, doorHash)` | Takes it out |
| `SetRoutingBucketDoorState(bucket, doorHash, state)` | `DoorSystemSetDoorState`'s states: 0 unlocked, 1 locked, 2 locked until out of area, 3-6 forced this frame |
| `SetRoutingBucketDoorOpenRatio(bucket, doorHash, ratio)` | -1..1 held open, or nil to stop holding it |
| `IsRoutingBucketDoorRegistered`, `GetRoutingBucketDoorState` (-1: no door), `GetRoutingBucketDoorOpenRatio` | Read it |

Door and model hashes are numbers or names hashed like `GetHashKey`. Setters return false when the bucket holds
as many as it may or the door isn't there; a bad name or state is a script error.

```lua
SetRoutingBucketIpl(0, 'hei_carrier', true)
AddRoutingBucketDoor(0, 'mrpd_front', `v_ilev_ph_door01`, 434.7, -980.6, 30.8)
SetRoutingBucketDoorState(0, 'mrpd_front', 1)
SetRoutingBucketIpl(7, 'hei_carrier', false) -- a heist instance without the carrier
```

The stock [`interiors`](stock-resources.md#interiors) resource loads named sets of IPLs and entity sets from
lists you write.

## Client natives

Client scripts get FiveM's names, acting on their own game only: `RequestIpl`, `RemoveIpl`, `IsIplActive`,
`GetInteriorAtCoords`, `ActivateInteriorEntitySet`, `DeactivateInteriorEntitySet`, `IsInteriorEntitySetActive`,
`RefreshInterior`, `AddDoorToSystem`, `RemoveDoorFromSystem`, `DoorSystemSetDoorState`, `DoorSystemSetOpenRatio`,
`DoorSystemGetDoorState`, `DoorSystemGetOpenRatio`, `IsDoorRegisteredWithSystem`. A game that can't serve them
logs once per native and resource and returns FiveM's empty values.

## On the wire and in the client

The server sends events 64 to 67 (see "Map state" in [protocol.md](../protocol.md)).
A joiner gets the bucket's state at the front of its paced backlog; a change replaces a still-queued copy. A bucket
move sends `MapReset`, then the new bucket's state.

`MapSync` (in `sixm-lua-client`) applies it through the game host: it remembers what the game had before the
server's first state for each IPL or entity set, so a clear or a reset puts it back, and takes the server's doors
out of the door system. An entity set whose interior isn't loaded yet waits and is tried again, also to put it back.

## In the game

The game client applies the state on the game thread once the player is in the world, with or without client scripts.

| | How | On only if |
| --- | --- | --- |
| Interior entity sets | The game's own activate, deactivate and "is active" commands, and `GET_INTERIOR_AT_COORDS` for the place | The commands' bytes match build 1.0.2.1 and `GET_INTERIOR_AT_COORDS` is in the running game |
| IPLs | `REQUEST_IPL_HASH`, `REMOVE_IPL` and `IS_IPL_ACTIVE_HASH`, by name hash | All three are there and their code reads a 32-bit hash (a string's address there would close the game) |
| Doors | The door object of that model within 1.5 m of the door's place, then `GET_DOOR_FROM_ENTITY` and `SET_DOOR_OPEN_RATIO` | Both are there, and the second's code reads a 32-bit door number |

A group that isn't on says why in the log, and nothing of it is called. What differs from FiveM:

- GTA VI's lock flag isn't known, so a **locked door is held at its open ratio** (shut without one) every frame.
  An unlocked door with a ratio is held at it too. States 3 and 4 count as locked; 5 (open) and 6 (shut) are set once
  each time a script sets them. The 64 nearest doors within 100 m of the player are held.
- `RefreshInterior` does nothing: the game has no named function for it, and the entity set commands switch props.
- What client scripts read is up to a quarter of a second old. The first `IsIplActive` or `IsInteriorEntitySetActive`
  for a name returns false, and `GetInteriorAtCoords` returns a stand-in number for a new place until the game has
  looked (the next frame); that number stays usable for the interior.
  Places are told apart to the metre, so for a moving entity compare the answer a frame later.
  Entity set functions take only interior numbers the game gave out. At most 256 of each are kept.

The status file shows `"map"` (the server's state), `"map_applied"` (the game was asked for all of it),
`"map_waiting"` (entity sets without an interior yet and doors not near the player) and `"map_problems"`.

## Status

- **Tested:** session tests over the encoded wire (late joiner, bucket move and back, 20% loss with reordering,
  client writes dropped), script tests in Lua and JavaScript, `MapSync` and client native tests against the mock
  game, and a live UDP run on one PC:

  ```
  Early: map: ipls=2 sets=1 doors=1 digest=913b7495 | game: 1 ipls on, 1 entity sets on, 1 doors (1 locked)
  Mover: map: ipls=1 sets=1 doors=0 digest=cfc075b0  (in bucket 2, after MapReset)
  Mover: map: ipls=2 sets=1 doors=1 digest=8f1ae8d2  (back in bucket 0, door unlocked meanwhile)
  Late:  map: ipls=2 sets=1 doors=1 digest=913b7495, then 8f1ae8d2 with Early
  ```

- **Not verified in game.** The Windows client compiles, and the parts that don't touch the game are tested. To check in
  game: that the three IPL commands pass the code check and load and unload a map piece, that an entity set appears and
  goes, that a locked door can't be pushed and a held one stays open, and that a late joiner and a bucket move see the
  same map.
- **Open:** hidden map objects (`CreateModelHide`), and the checks in game listed above.

## Try it with bots

Put the example lines above in a resource, start the server, and run `revived-bot`s: each logs a
`map:` line with the state digest and what its stand-in game holds whenever the state changes.
