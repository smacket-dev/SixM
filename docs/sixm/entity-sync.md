# Vehicles, peds and props from the server

What a server script creates with `CreateVehicle`, `CreatePed` or `CreateObject` appears in every nearby player's game, and
one player's game at a time decides where it is. This page says who that is, what scripts can do with such an entity, and
what to check in the game. **Not verified in game.**

There is no protocol change: the messages are the ones in [protocol.md](../protocol.md#network-entities-sixm-v02-protocol-1-serversrcnetidrs-revived_netnetview).

## Example

```lua
-- server.lua: /car <model hash>
RegisterCommand('car', function(src, args)
    local at = GetEntityCoords(GetPlayerPed(src))
    local car = CreateVehicle(tonumber(args[1]), at.x + 3.0, at.y, at.z, 90.0, true, true)
    while not DoesEntityExist(car) do Wait(0) end
    Entity(car).state.fuel = 80
    TriggerClientEvent('garage:spawned', src, NetworkGetNetworkIdFromEntity(car))
end, false)

-- client.lua
RegisterNetEvent('garage:spawned', function(netId)
    -- The car may still be on its way: its model has to load first.
    while not NetworkDoesEntityExistWithNetworkId(netId) do Wait(50) end
    local car = NetworkGetEntityFromNetworkId(netId)
    print('fuel', Entity(car).state.fuel, 'mine', NetworkHasControlOfEntity(car))
    TaskWarpPedIntoVehicle(PlayerPedId(), car, -1)
end)
```

GTA VI's models have [hashes of their own](scripting.md#game-control-on-the-client); `GetHashKey` of a GTA V name finds none.

## What a player's game shows

- Entities of the player's [routing bucket](routing-buckets.md) within 300 m. One that is shown goes at 350 m.
- At most 128 at once, the nearest first. Two are made and four removed per frame, so a full car park takes about a second.
- A model streams in first. A model this game doesn't have, or that doesn't load in 15 seconds, leaves the entity out with one
  log line. An entity the game itself removed is made again.
- `NetworkGetEntityFromNetworkId` gives a handle for this game only, and 0 while the entity isn't there. The network ID is
  the same for everyone. An entity that comes back after going out of range has a new handle and the same network ID.
- A player in a vehicle that is deleted, or that moves to another bucket, gets out first.
- When the session ends, everything the server made goes.

These entities aren't part of the [ambient population](population.md): density settings, `ClearArea` and the removal of a
player's own traffic leave them alone, and they aren't sent to others as traffic.

## Who owns an entity

One player, the owner, has the entity in their game's physics and reports where it is, how it is turned, its speed and its
health, up to 20 times a second. For a vehicle also its engine, lights, siren, gear and the rest of the
[vehicle state](vehicles.md). Everyone else's game follows, 0.15 seconds behind. Each change of owner starts a new
epoch, and the server refuses reports from an earlier one. `NetworkGetEntityOwner` names the owner on both sides.

The server chooses the owner:

1. A new entity goes to the nearest player in its bucket.
2. **A vehicle goes to whoever drives it**, within 6 m of where their game says theirs is (15 m for an aircraft). It stays theirs
   after they get out. Trains aren't handed over this way, and passengers never get a vehicle.
3. An entity whose owner is more than 350 m away goes to the nearest player within 300 m, if there is one. A
   vehicle someone drives stays with its driver.
4. When the owner leaves, it goes to the nearest player. With nobody in the bucket, it waits on the server.
5. With [`scoped_sync`](scoped-sync.md#network-entities), what a server script made has an owner only while someone has it in scope.

Clients can't ask for an entity. `NetworkRequestControlOfEntity` answers whether this player has it now, so FiveM's usual
loop (ask, wait, ask again) works for the driver and goes on for anyone else.

While another player drives a network vehicle, their own movement drives it, as it does for any other
car, so there is one vehicle and not two.

## Moves by the server

`SetEntityCoords` and `SetEntityHeading` on the server reach every game. The owner's game puts the entity there. Until its reports
show that, the server repeats the move and refuses older places, for up to 2 seconds. So a lost packet doesn't undo a
script's move.

## Client functions

| Function | Answers |
| --- | --- |
| `NetworkGetEntityFromNetworkId`, `NetToVeh`, `NetToPed`, `NetToObj`, `NetToEnt` | this game's handle, or 0 |
| `NetworkGetNetworkIdFromEntity`, `VehToNet`, `PedToNet`, `ObjToNet` | the network ID, or 0 for an entity only this game has |
| `NetworkDoesNetworkIdExist` | whether the server has it, near or far. With [`scoped_sync`](scoped-sync.md#network-entities), whether it is in scope |
| `NetworkDoesEntityExistWithNetworkId` | whether it is in this game now |
| `NetworkGetEntityIsNetworked`, `NetworkGetEntityIsLocal` | what kind of entity a handle is |
| `NetworkGetEntityOwner`, `NetworkHasControlOfEntity`, `NetworkHasControlOfNetworkId` | who owns it (a server ID; -1 for none) |
| `NetworkRequestControlOfEntity`, `NetworkRequestControlOfNetworkId` | whether this player owns it now |
| `Entity(handle).state` | its state bag |
| `GetEntityFromStateBagName`, `GetPlayerFromStateBagName` | the entity or player of a bag name, or 0 |

- **State bags.** The owner's writes reach everyone. Anyone may read, and `state:set(key, value, false)` keeps a value in this
  game only. A replicated write by another player is an error. A server with `state_bag_strict` refuses clients' writes.
  A bag's name is `entity:<network ID>`.
- **Moving.** `SetEntityCoords` and the like work for the owner. On someone else's entity the next report undoes them.
- **Deleting.** `DeleteEntity` by the owner asks the server to delete it for everyone. The server refuses it for
  [an aircraft they own by flying it](vehicles.md#who-owns-an-aircraft). Anyone else's call does nothing and says so
  in the log.
- `CreateVehicle`, `CreatePed` and `CreateObject` in a client script still make something only that player sees. Create on
  the server what everyone should see.

All of these work in Lua and JavaScript.

## Players who cheat

The server applies only the owner's reports, and refuses places outside any map and speeds over 500 m/s. SixM's game client
never creates network entities by itself, but the server accepts them from players by default, as FiveM does, and
other players then see them. `SetRoutingBucketEntityLockdownMode(bucket, 'relaxed')` refuses them. The
[cheat checks](anticheat.md) limit how fast a player creates them and which models.

## Limits

- A ped's walk is worked out from its place and speed. Its tasks, clothes and weapons aren't sent, nor is
  the seat of a ped in a vehicle. [Animations and attachments](animations.md) set by scripts are.
- A vehicle's colours, extras and liveries aren't sent for a network vehicle. [Damage, parts, plates and
  fuel](vehicles.md#damage-parts-plates-and-fuel) are.
- A new entity and a teleport can arrive before their model or the ground there has loaded.
- At most 4096 entities per bucket, and 256 made by one game's scripts including the network entities it shows.

## Tests

`crates/sixm-lua-client/tests/entities.rs` runs client scripts in a mock game: scope, caps, slot reuse, deletes
while a model loads, owner changes while driving, a deleted vehicle with a player in it, missing models, lost and late
packets, resource stops. `server/tests/session/entity_sync.rs` runs a real server with two client runtimes at 20%
loss and reordering: a server script's vehicle appears, is driven by one player and then the next, follows a script's move,
changes buckets and is deleted, and a late joiner sees it. `client/src/sixm/steer.rs` and `scripts.rs` test how the game side
moves entities and what crosses to it. What the game does with it hasn't been seen.

## What to check in the game

One PC is enough: a server, the game, and `revived-bot` as the second player.

1. Run the example above. The car appears once, on the ground, facing the right way, and can be driven.
2. Create ten vehicles, a ped and a prop from a server script. All appear, and stopping the resource removes them.
3. `SetEntityCoords` from the server on a car you sit in and on one you don't. You stay in the first.
4. Delete the car you are driving from the server. You stand on the road, and the game goes on.
5. Drive 400 m away and back. The car is gone and then there again, and `NetworkGetNetworkIdFromEntity` is unchanged.
6. Let the bot drive a server's car (`revived-bot --vehicle <model hash in hex>` beside it). One car moves, with the bot in it.
   When the bot leaves it, the car stays. Get in: it is yours.
7. Turn a car over as its owner. A second game shows it on its roof (needs a second player).
8. Watch the log for `scripts:` lines about models, vehicles and the game refusing something.
