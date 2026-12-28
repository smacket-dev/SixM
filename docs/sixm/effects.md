# Explosions, fire and effects

SixM v0.2, protocol 18. Code: [effects.rs](../../server/src/effects.rs) (server rules and the server's own explosions
and fires), [weapons.rs](../../server/src/weapons.rs) (players' explosions, `explosionEvent`),
[natives.lua](../../crates/sixm-lua/src/natives.lua) (server Lua),
[effects.rs](../../crates/sixm-lua-client/src/effects.rs) and [client.lua](../../crates/sixm-lua-client/src/client.lua)
(client scripts), [script_game.rs](../../client/src/game/script_game.rs) and
[map_fx.rs](../../client/src/game/map_fx.rs) (the game side),
[boom.rs](../../client/src/sixm/boom.rs) and [boom_game.rs](../../client/src/game/boom_game.rs) (the game's own explosions,
ported from VI:MP). Wire format:
[protocol.md](../protocol.md#explosions-fire-and-effects-sixm-v02-protocol-18-serversrceffectsrs-docssixmeffectsmd).

Behaviour follows FiveM's public documentation (the server events page, the OneSync game events cookbook and the
native reference), never its source. Explosion types are GTA VI's own numbers; particle asset and effect names are
hashed like `GetHashKey`.

## What the server decides

| | Who decides | Notes |
| --- | --- | --- |
| A player's explosion | Its game, checked by the server | Range (1000 m), rate (10/s, burst 30), `ac_blocked_explosions`, then `explosionEvent`, then to players within 400 m, who show it without damage (the causing game deals and reports it). One of the same type and flags, and no stronger, that another player reported within 4 m and 1.5 s before is the same one and is dropped. The server strips the server flag from players' explosions, and games honour it only on explosions from player id 0. |
| A server script's explosion | Server | `AddExplosion` and `AddOwnedExplosion` on the server go to players within 400 m; every game deals its damage itself, as for a fall. |
| Fires | Server | Every fire has the world's number. A player's fire is checked (300 m, 2/s burst 8, 16 a player, 128 a world), waits for `fireEvent`, then burns for everyone in the routing bucket, also players who arrive later. A refused fire goes out in its starter's game. It goes out when removed, cleared, its starter leaves the world (a player moving to another bucket hears its own fires go out too), its resource stops, or after 10 minutes. A player's `StopFireInRange` puts out only its own fires for the others; a server script's clears every fire in range for everyone. |
| Networked particle effects | Starter's game, checked by the server | Range (500 m, or a 50 m offset on the player's own ped: effects on other entities are refused), scale at most 10, rate (10/s burst 30), looped caps (32 a player, 256 a world, checked again after `ptFxEvent`), then `ptFxEvent`. One-shots go to players within 400 m; looped ones to the whole world and to arrivals, until stopped or their owner leaves. |

Drops for range, rate or a player's own caps, and blocked explosion types, are findings of the `explosions` cheat check (a full world refuses quietly: that's everyone's doing).
([anticheat.md](anticheat.md)): `ac_explosions = "log"` by default, `kick` or `ban` after `ac_strikes`. Players allowed
`anticheat.bypass.explosions` are only logged. One player may have at most 64 game events waiting for scripts.

## Server scripts

```lua
-- Only admins' games may cause explosions, and no petrol fires near the hospital.
AddEventHandler('explosionEvent', function(sender, ev)
    if not IsPlayerAceAllowed(sender, 'sixm.explosions') then CancelEvent() end
end)

AddEventHandler('fireEvent', function(sender, fires)
    local f = fires[1]
    if f.isGasFire and vector_length(vector3(f.posX, f.posY, f.posZ) - vector3(300.0, -580.0, 43.0)) < 100.0 then CancelEvent() end
end)

AddEventHandler('ptFxEvent', function(sender, ev)
    if ev.effectHash == GetHashKey('scr_clown_appears') then CancelEvent() end
end)

RegisterCommand('campfire', function(src)
    local p = GetEntityCoords(GetPlayerPed(src))
    local fire = StartScriptFire(p.x + 2.0, p.y, p.z, 0, false)
    SetTimeout(60000, function() RemoveScriptFire(fire) end)
end, true)

RegisterCommand('airstrike', function(_, args)
    AddExplosion(tonumber(args[1]), tonumber(args[2]), tonumber(args[3]), 2, 1.0, true, false, 1.0)
end, true)
```

- **`fireEvent(sender, fires)`**: FiveM documents the event by name only, so the fields are SixM's: `fires` is a list
  (SixM sends one fire per event) of `posX`, `posY`, `posZ`, `maxChildren`, `isGasFire`, `isEntity` (false) and
  `entityGlobalId` (0). Cancelable.
- **`ptFxEvent(sender, ev)`**: FiveM's documented fields: `assetHash`, `effectHash` (signed hashes), `posX..Z` (the
  world position, 0 on an entity), `offsetX..Z` (on an entity), `rotX..Z`, `scale`, `axisBitset`, `isOnEntity`,
  `entityNetId` (a player's ped is its player id), and the undocumented `f92`..`f111` as 0 and false. Cancelable.
- **`explosionEvent`** is as in [weapons.md](weapons.md).
- **Functions** (SixM's server gets FiveM's client names): `AddExplosion(x, y, z, type, scale, audible, invisible,
  shake)`, `AddOwnedExplosion(ped, ...)` (a player's ped; its bucket, and `ownerNetId` names the player),
  `StartScriptFire(x, y, z, maxChildren, isGasFire)` (returns a handle), `RemoveScriptFire(handle)`,
  `StopFireInRange(x, y, z, radius)` (at most 500 m, the game's own fires too). They act in routing bucket 0;
  `SixM.AddExplosionInBucket(bucket, ...)`, `SixM.StartScriptFireInBucket(bucket, ...)` and
  `SixM.StopFireInRangeInBucket(bucket, ...)` take another. A resource's fires go out when it stops.

## Client scripts

FiveM's natives: `AddExplosion` (with `noDamage`), `AddOwnedExplosion`, `StartScriptFire`, `RemoveScriptFire`,
`StopFireInRange`, `GetNumberOfFiresInRange`, `GetClosestFirePos`, `RequestNamedPtfxAsset`,
`HasNamedPtfxAssetLoaded`, `RemoveNamedPtfxAsset`, `UseParticleFxAsset` (and `UseParticleFxAssetNextCall`), the
`StartParticleFx*` and `StartNetworkedParticleFx*` families (at a place, on an entity, on a ped bone),
`StopParticleFxLooped`, `RemoveParticleFx` and `DoesParticleFxLoopedExist`. A vector3 may stand for three coordinates.

- The game shows a script's explosion, fire or effect at once; the server hears it and decides whether others do.
  Non-networked `StartParticleFx*` stay in this game.
- Without `UseParticleFxAsset` an effect uses GTA's `core` asset. Request and wait for an asset before using it.
- Networked effects on an entity reach others only on the player's own ped (`PlayerPedId`): other entities aren't
  known to other players' scripts yet, so those play locally (logged once).
- `GetNumberOfFiresInRange` and `GetClosestFirePos` count the script fires SixM knows (this player's, others', the
  server's), not the game's own fires (a burning car).
- Bones aren't mapped for GTA VI yet: the `OnPedBone` forms play on the ped at the offset. Effect colour, alpha, scale
  and evolution setters are accepted and ignored.
- A resource's fires and looped effects end when it stops, here and for everyone; its assets are released.

## The game (Windows client)

- Explosions use the game's `ADD_EXPLOSION` and `ADD_OWNED_EXPLOSION`, found by name hash, with the arguments both native
  databases list. The group is off when its native isn't in the running game.
- **Shown without damage.** GTA VI's `ADD_EXPLOSION` has no "no damage" argument, unlike GTA V's. For another player's
  explosion, or a script's with `noDamage`, the client makes the people and vehicles within 30 m explosion proof for half
  a second (at least 28 frames), then takes that back. What a script or the game made proof stays proof. If the proof
  commands are missing or don't work, such explosions are made at damage scale 0: they harm nobody and are hardly seen.
- **The game's own explosions** (a grenade, a rocket, a car) are found by asking the game every frame for explosions within
  250 m of the player, and told to the server once each, with scale and shake 1. Ones made here for another player, a script
  or the server aren't told. At most 5 a second (15 at once) are, so that a chain of cars isn't a cheat finding.
- GTA VI doesn't tell scripts who caused an explosion. If two games both have the same one, such as a car of the traffic they
  share, both report it and the server passes on the first. `explosionEvent` then names whichever game was first.
- Since games now report their own explosions, a type listed in `ac_blocked_explosions` is a finding for every player whose
  game has one, whatever caused it.
- **Script fires** use the game's own world fires. Its fire pool holds 32, so the 24 script fires nearest the player
  within 150 m burn, and one the game lets go out is lit again 2 s later (one that never shows, less and less often). Removing a fire or `StopFireInRange` puts out
  the pool's fires there. `maxChildren` and `isGasFire` are ignored: what `START_SCRIPT_FIRE` takes isn't clear.
- **Particle effects** use the game's own routines, by asset and effect name hash. An effect waits up to 10 s for its
  asset. A looped one plays while its place or entity is within 300 m, and starts again if the game ends it or its
  player's body is made anew. Mirrored axes are ignored.
- Fires and effects are on only if the bytes of every routine they use match build 1.0.2.1. Otherwise scripts get one
  log line saying why, and the server still syncs them.
- The game side runs as soon as the server sends an explosion, fire or effect, even with no client resources.

## Tests

[server/tests/session/effects.rs](../../server/tests/session/effects.rs): protocol 11 builds refused; a player's fires
under 20% loss and reordering reaching everyone exactly once, a late joiner, removal and the starter leaving; far
fires, floods and a blocked explosion type dropped and found; looped effects replayed, stopped and ended by a bucket
move; `fireEvent` and `ptFxEvent` seen and canceled with their fields, and `explosionEvent` gated by ACE; server
scripts' explosions (with the server flag, an owned one naming its owner, a far one not sent), fires, removal, clears
and cleanup when the resource stops. [crates/sixm-lua-client/tests/effects.rs](../../crates/sixm-lua-client/tests/effects.rs):
the client natives against the mock game, what they send, what others' events do, cleanup, turned-off groups and
JavaScript.

[boom.rs](../../client/src/sixm/boom.rs) tests the shield's timing and which explosions are told, against a mock of the game's
two questions. [Session test](../../server/tests/session/weapons.rs): an explosion two games report reaches a third once.

## Not yet

- Verified in game: the native signatures above, how far explosions and fires carry, and that remote explosions
  deal no damage (VI:MP measured the shield in the game, SixM hasn't); that a grenade, a rocket and a burning car are each told
  once, with the right type; that script fires burn, stay lit and go out, and that looped effects show and stop.
- Fire children and gas fires, effect colours, mirrored axes, bones, and networked effects on vehicles and objects.
- The game's own fires (a burning car) reported by the game client; wreckage sync.
- The shield keeps out every explosion while it lasts. Someone hit by a rocket in the half second after another player's explosion is
  shown nearby isn't hurt by it, and a cheater could cause explosions near themselves for that. Invisible ones and ones without
  damage don't shield anybody. Such a player shows up in `explosionEvent`.
- One of your grenades that goes off within 8 m of another player's explosion that still burns counts as part of that one.
- Another player's explosion is shown at a scale and shake of 1 at most.
- Another player's explosion does nothing to your car: everyone near is shielded, and the message doesn't say whether its
  player may harm you. It doesn't throw your character about either. Damage to players comes from the causing game.
