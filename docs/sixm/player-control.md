# Server scripts that act on players

SixM v0.4, protocol 31. Code: `server/src/orders.rs`, `crates/sixm-lua/src/world/control.rs` (server functions),
`crates/revived-proto/src/order.rs` and `crates/sixm-lua-client/src/orders.rs` (in the player's game). Names and
arguments follow FiveM's public native reference.

**Not verified in game.** Everything here is tested with bots and a mock game only ([what to check](#check-in-game)).

## What it does

A server script can move a player, turn, hold or push it, change its model, put it into a vehicle or take it out. Spawns,
jails, garages and admin tools need this. The same functions work in Lua, JavaScript and C#.

```lua
RegisterCommand('jail', function(_, args)
    local ped = GetPlayerPed(args[1])
    SetEntityCoords(ped, 1690.0, 2565.0, 45.6, false, false, false, false)
    SetEntityHeading(ped, 180.0)
    FreezeEntityPosition(ped, true)
end, true)
```

| Function | Does |
| --- | --- |
| `SetEntityCoords(ped, x, y, z, ...)` | Moves the player there once the place has loaded, with the vehicle it drives |
| `SetEntityHeading(ped, heading)` | Turns the player, in degrees |
| `FreezeEntityPosition(ped, toggle)`, `IsEntityPositionFrozen(ped)` | Holds the player where it is, or lets it go |
| `SetEntityVelocity(ped, x, y, z)` | Gives the player a speed, at most 500 m/s |
| `SetPlayerModel(player, model)` | The player becomes another ped model (hash or name). On foot only |
| `SetPlayerControl(player, bHasControl, flags)` | Takes the controls away or gives them back. **Off in GTA VI for now** |
| `TaskWarpPedIntoVehicle(ped, vehicle, seat)`, `SetPedIntoVehicle(ped, vehicle, seat)` | Into a seat of a vehicle a server script made: -1 is the driver's, 0 to 15 the others. **Off in GTA VI for now** |
| `TaskLeaveVehicle(ped, vehicle, flags)` | Out of the vehicle. Vehicle 0 is whatever the player sits in |
| `GetVehiclePedIsIn(ped, lastVehicle)` | The script-made vehicle the player sits in, or 0. With `lastVehicle`, the last one if it sits in none |
| `GetEntityModel(ped)` | The player's model |

`ped` is `GetPlayerPed(player)`. `SetEntityCoords` and `SetEntityHeading` also work on entities the server made, as before.
The other functions work on players only. The vehicle must be in the player's routing bucket.

## How an order travels

The player's own game moves its ped, so the server sends it an order. Only that player's game gets it.

- **In order.** The game carries out one order after the other. If a script calls the same function again before the first
  call was sent, only the newest goes out.
- **Read back at once.** `GetEntityCoords` and the others give the new value straight away. If the game refuses, they give
  the real one again.
- **Late reports don't pull the player back.** Each order has a number, and each position report says which orders were
  done when it was read. Until a teleport is done, the server keeps the player at the target, for scripts and for the
  other players.
- **Reasons in the log.** If the game can't do it, the server logs the resource, the function and why:
  `[jail] SetPlayerModel for player #3 (Kim) did nothing: 0xbad is not a ped model`. The same function is logged at most
  every 5 seconds per player. A function that the player's game doesn't have isn't sent again in that session.
- **No answer.** If a living player's game keeps reporting but doesn't do an order for 20 seconds, the server logs it and goes
  by the game's own reports again. The same happens after 30 seconds of teleports that never get the player there.

| When | What happens |
| --- | --- |
| The player is dead | Moves, turns, freezes, models and control wait for the next life. A velocity, a warp or leaving a vehicle is refused |
| The player changes routing bucket | Everything goes on, except warps into vehicles of the old bucket |
| The player's game restarts or reconnects within its session | Model, freeze and control, and what wasn't done yet, are sent again |
| The player leaves | Freeze, control and model end with the session. A returning player starts afresh |

## Cheat detection

Orders don't turn the [speed and teleport checks](anticheat.md) off. The jump to a teleport's target passes once per call.
Any other jump is still found, also while a teleport is on its way, and so is one more than 20 seconds late. After `SetEntityVelocity` the player may be that fast
until 10 seconds after its game took it. `SixM.ExemptPlayerMovement` isn't needed for these functions.

## Limits

- **`SetPlayerControl`**: public databases have no name for GTA VI's native, so every game refuses it with that reason.
  `FreezeEntityPosition` holds a player in place meanwhile.
- **Warps**: SixM doesn't show vehicles that server scripts made in the game yet, so every game refuses. Even then the
  vehicle must be near enough to be loaded: move the player there first.
- **No clothing.** `SetPedComponentVariation` isn't provided. GTA VI clothing is a list of item hashes without FiveM's
  component and drawable numbers, and no native for it is named.
- **Teleports need ground.** The place must have ground within 6 m of the given height, or the game gives up after 10
  seconds and the call is refused. Freeze the player first to put it in the air: it is then moved at once.
- **`GetVehiclePedIsIn`** goes by place: a player's report names the model and place of its vehicle, and the server takes the
  nearest script-made vehicle of that model within 15 m. Two of the same model side by side can be mixed up. Vehicles that
  no server script made give 0.
- `SetPlayerModel` makes a new ped, so weapons and clothing may be lost, as in FiveM. Give them again afterwards.
- **A frozen player is moved without its vehicle.** Freezing is meant for players on foot.
- **One freeze per player.** Server scripts, client scripts and the admin menu's freeze and noclip share it in the player's
  game: when one of them lets go, the player is free, though `IsEntityPositionFrozen` on the server may still say true.
- The `alive`, `deadFlag`, `ragdollFlag` and `clearArea` arguments of `SetEntityCoords` do nothing.
- Seat -2 (any free seat) isn't supported.

## Check in game

1. `SetEntityCoords` to a place far away, on foot and driving. The player lands there once, and another player sees it
   there and not back at the old place. No `teleport` line from the cheat detection.
2. `FreezeEntityPosition` on and off, and a teleport while frozen.
3. `SetEntityHeading` and `SetEntityVelocity(ped, 0, 0, 10)`. The velocity native's name comes from public databases.
4. `SetPlayerModel` on foot, then in a vehicle: the second is refused with a reason. After leaving the server the
   player has its own character again.
5. `TaskLeaveVehicle(ped, 0, 0)` and with flag 16, which should put the player outside at once.
6. Die, and have a script call `SetEntityCoords` meanwhile: the move happens after the respawn.
