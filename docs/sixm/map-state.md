# Interiors and map state

SixM v0.2, protocol 12. Code: `server/src/map.rs`, `crates/revived-proto/src/map.rs`,
`crates/sixm-lua/src/world.rs` (server natives), `crates/sixm-lua-client/src/map.rs` (`MapSync`) and
`crates/sixm-lua-client/src/game/map.rs` (client natives). Written from FiveM's public native reference only.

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
out of the door system. An entity set whose interior isn't loaded yet waits and is tried every tick.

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

- **Not verified in game.** GTA VI's IPL, interior entity set and door system functions aren't mapped for build
  1.0.2.1 (the SHVI list names `DOOR_SYSTEM_SET_DOOR_STATE` and `GET_INTERIOR_AT_COORDS`, without their arguments,
  and no IPL or `ADD_DOOR_TO_SYSTEM` command). The game client holds the server's state, shows it in its status file
  (`"map"`, `"map_applied": false`) and logs once that it isn't applied; client natives report the groups as off.
- **Open:** hidden map objects (`CreateModelHide`); applying the state in game once the functions are mapped.

## Try it with bots

Put the example lines above in a resource, start the server, and run `revived-bot`s: each logs a
`map:` line with the state digest and what its stand-in game holds whenever the state changes.
