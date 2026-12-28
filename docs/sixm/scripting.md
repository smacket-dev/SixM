# Lua scripting

SixM runs a resource's `shared_scripts` and `server_scripts` on the server, and its `shared_scripts`
and `client_scripts` in every player's game, in Lua 5.4, the way FiveM's public
[scripting manual](https://docs.fivem.net/docs/scripting-manual/) and Lua function lists describe
them. It was written from those public pages only. It uses [mlua](https://github.com/mlua-rs/mlua)
(MIT), which builds Lua 5.4 (MIT) from source, so no system Lua is needed.

The engine (sandbox, budgets, threads, events, exports, state bags, vectors) is one crate,
[`sixm-lua-core`](../../crates/sixm-lua-core), so both sides behave the same.
[`sixm-lua`](../../crates/sixm-lua) adds the server's players and `TriggerClientEvent`;
[`sixm-lua-client`](../../crates/sixm-lua-client) adds downloads from the server,
`TriggerServerEvent`, `LocalPlayer.state` and game functions through a `GameHost` trait that the
game client implements (and a mock implements in tests). See [Client scripts](#client-scripts).

This is roadmap v0.4 item 3. Network events between the sides work since protocol 5, client
scripts since protocol 6. [JavaScript](#javascript) runs beside Lua, on both sides, in the same
registry.

## A first resource

`resources/hello/fxmanifest.lua` (a server script only; see [Client scripts](#client-scripts) for
one with a client side):

```lua
fx_version 'cerulean'
game 'gta6'
server_script 'server.lua'
```

`resources/hello/server.lua`:

```lua
print('hello from', GetCurrentResourceName(), GetConvar('sv_hostname', 'SixM'))

AddEventHandler('playerJoining', function()
    local src = source -- copy it: `source` is reset after a Wait
    print(GetPlayerName(src) .. ' joined')
    Player(src).state.score = 0
end)

RegisterCommand('score', function(src, args)
    if src == 0 then return print('players only') end
    Player(src).state.score = tonumber(args[1]) or 0
end, false)

CreateThread(function()
    while true do
        GlobalState.uptime = GetGameTimer() // 1000
        Wait(5000)
    end
end)
```

Add `ensure hello` to `server.cfg`, or type it in the server console. Output and errors go to
the server log as `[hello] ...`.

## What runs, and in what order

- `shared_scripts` run first, then `server_scripts`, each in manifest order. All of a
  resource's scripts share one set of globals. Other resources can't see them.
- Every script file, event handler, command handler, timeout and state bag handler runs as
  a thread, so `Wait` works in all of them. Threads resume once per server tick.
- When a script fails while loading, the error is logged and the rest still load. The
  resource stays started, as in FiveM. A JavaScript server script makes the start fail with
  a clear reason, since that runtime does not exist yet.
- After loading, `onResourceStart` and `onServerResourceStart` run for every resource with the
  resource's name. Before a resource stops, `onResourceStop` and `onServerResourceStop` run.
- Stopping drops the resource's Lua state, with everything it registered: event handlers,
  threads and timeouts, exports, commands and state bag handlers. A restart starts from a
  fresh state.

## Functions

| Area | Functions |
| --- | --- |
| [Vectors](#vectors) | `vector2`, `vector3`, `vector4` (`vec2`..`vec4`), `vec`, `quat`, `#v` (length), `dot`, `cross`, `norm`, `table.unpack(v)` |
| Threads | `Citizen.CreateThread`/`CreateThread`, `Citizen.Wait`/`Wait`, `Citizen.CreateThreadNow`, `Citizen.SetTimeout`/`SetTimeout`, `ClearTimeout(id)`, `Citizen.Await(promise)`, `promise.new()` with `:resolve`, `:reject` and `:next`, `promise.all`, `promise.first`, `promise.map`, `Citizen.Trace`, `GetGameTimer` |
| [FiveM's additions to Lua](#fivems-additions-to-lua) | `joaat`, `table.clone`, `table.wipe`, `table.create`, `table.type`, `msgpack.pack`, `msgpack.pack_args`, `msgpack.unpack`, `json` |
| Events | `AddEventHandler` (returns a handle), `RemoveEventHandler`, `RegisterNetEvent`/`RegisterServerEvent`, `TriggerEvent`, `TriggerClientEvent(name, playerId or -1, ...)`, `TriggerLatentClientEvent(name, playerId or -1, bps, ...)`, SixM's `SixM.GetLatentEventProgress(id)` and `SixM.CancelLatentEvent(id)`, `CancelEvent`, `WasEventCanceled`, the `source` global |
| Exports | `exports('name', fn)` to offer one, `exports.resource:name(...)` or `exports['resource'].name(...)` to call one; or the manifest's `export` and `server_export` lines (see [below](#values-between-resources)) |
| Commands | `RegisterCommand(name, fn(source, args, rawCommand), restricted)` (returns an ID), `UnregisterCommand(id)`, `ExecuteCommand(line)` |
| Convars | `GetConvar(name, default)`, `GetConvarInt`, `GetConvarFloat`, `GetConvarBool`, `AddConvarChangeListener(filter, fn(name, reserved))`, `RemoveConvarChangeListener(cookie)`, and on the server `SetConvar(name, value)`, `SetConvarReplicated`, `SetConvarServerInfo` |
| State bags | `GlobalState.key`, `GlobalState:set(key, value, replicated)`, `Player(id).state` and server `Entity(handle).state` (same), client `Entity(handle).state` for [network entities](entity-sync.md#client-functions), `AddStateBagChangeHandler(key, bagName, fn(bagName, key, value, reserved, replicated))`, `RemoveStateBagChangeHandler` |
| Players and resources | `GetPlayers` (IDs as strings), `GetPlayerName`, `GetPlayerTimeOnline`, `GetPlayerIdentifiers`, `GetNumPlayerIdentifiers`, `GetPlayerIdentifier`, `GetPlayerIdentifierByType`, `DropPlayer(source, reason)` ([admin.md](admin.md)), `IsPlayerAceAllowed(source, object)`, `IsPrincipalAceAllowed(principal, object)`, `IsAceAllowed(object)` ([permissions.md](permissions.md#from-scripts)), `SixM.AuditLog`, `SixM.FindPlayers`, `SixM.GetPlayerRecord`, `SixM.WarnPlayer` and the rest of the [player records](player-records.md#scripts), `GetCurrentResourceName`, `GetInvokingResource`, `GetResourceState` (`missing` for one the server doesn't have), `GetNumResources`, `GetResourceByFindIndex` (the running resources only), `IsDuplicityVersion`, `GetGameName`; on the server `StartResource`, `StopResource`, `SetGameType`, `SetMapName` |
| [Players' peds](player-control.md) | `SetEntityCoords`, `SetEntityHeading`, `FreezeEntityPosition`, `IsEntityPositionFrozen`, `SetEntityVelocity`, `SetPlayerModel`, `SetPlayerControl`, `TaskWarpPedIntoVehicle`, `SetPedIntoVehicle`, `TaskLeaveVehicle`, `GetVehiclePedIsIn` |
| [Clothing](clothing.md) | `SixM.SetPlayerOutfit`, `SixM.GetPlayerOutfit`, `SixM.ResetPlayerOutfit`, `SixM.RegisterClothing`, `SetPedComponentVariation`, `SetPedPropIndex`, `ClearPedProp`, `SetPedDefaultComponentVariation` |
| Entities | `CreateVehicle`, `CreateVehicleServerSetter`, `CreatePed`, `CreateObject`/`CreateObjectNoOffset`, `GetAllVehicles`, `GetAllPeds`, `GetAllObjects`, `DeleteEntity`, `DoesEntityExist`, `GetEntityCoords`, `SetEntityCoords`, `GetEntityHeading`, `SetEntityHeading`, `GetEntityModel`, `GetEntityType`, `GetPlayerPed`, `NetworkGetNetworkIdFromEntity`, `NetworkGetEntityFromNetworkId`, `NetworkGetEntityOwner`, `GetHashKey`, `vector3` |
| Boats, aircraft and trains ([vehicles.md](vehicles.md)) | `CreateVehicleServerSetter`'s type, `GetVehicleType`, `GetLandingGearState`, `GetIsVehicleEngineRunning`, `GetHeliMainRotorHealth`, `GetHeliTailRotorHealth`, `GetHeliRearRotorHealth`, `IsHeliTailBoomBroken`, `GetTrainCarriageEngine`, `GetTrainCarriageIndex`, `GetTrainTrackIndex`, `GetTrainDirection`, `GetTrainCruiseSpeed`, `DoesTrainStopAtStations`, `GetTrainForwardCarriage`, `GetTrainBackwardCarriage`, `IsTrainCaboose`; SixM's `GetHeliBladesSpeed`, `GetVehicleFlightNozzlePosition`, `IsBoatAnchored` |
| Lights and sirens ([vehicles.md](vehicles.md#engine-lights-and-siren)) | `IsVehicleSirenOn`, `IsVehicleSirenAudioOn`, `GetVehicleLightsState`, `GetVehicleIndicatorLights` |
| Guns on the back ([weapons.md](weapons.md#guns-on-the-back)) | SixM's `SixM.GetPlayerBackWeapons` |
| Wanted levels and police ([wanted.md](wanted.md)) | `SetPlayerWantedLevel`, `ClearPlayerWantedLevel`, `GetPlayerWantedLevel`, `IsPlayerWantedLevelGreater`, `SetMaxWantedLevel`, `GetMaxWantedLevel`, `EnableDispatchService` (alias `SetDispatchServiceActive`), `IsDispatchServiceActive` (the last four per routing bucket: an optional last argument, default 0; server-side forms are SixM extras) |
| Animations and attachments ([animations.md](animations.md)) | `TaskPlayAnim`, `StopAnimTask`, `ClearPedTasks`, `ClearPedTasksImmediately`, `ClearPedSecondaryTask`, `TaskStartScenarioInPlace`, `TaskStartScenarioAtPosition`, `AttachEntityToEntity`, `DetachEntity` |
| Weapons and health | `GiveWeaponToPed`, `RemoveWeaponFromPed`, `RemoveAllPedWeapons`, `SetPedAmmo`, `SetPedArmour`, `GetSelectedPedWeapon`, `GetEntityHealth`, `GetEntityMaxHealth`, `GetPedArmour`, `GetPedCauseOfDeath`, `GetPedSourceOfDeath`, `SetEntityHealth`, `SixM.RevivePlayer`, `SixM.ExemptPlayerMovement` (players' peds; see [weapons.md](weapons.md) and [admin-menu.md](admin-menu.md#new-script-functions)) |
| Saved entities | `SixM.SaveEntity`, `SixM.GetSavedEntity`, `SixM.GetSavedEntities`, `SixM.ForgetEntity`: entities that come back after a server restart ([saved-entities.md](saved-entities.md)) |
| Routing buckets | `GetPlayerRoutingBucket`, `SetPlayerRoutingBucket`, `GetEntityRoutingBucket`, `SetEntityRoutingBucket`, `SetRoutingBucketEntityLockdownMode`, `SetRoutingBucketPopulationEnabled` ([population.md](population.md)) |
| Pickups ([pickups.md](pickups.md)) | `CreatePickup`, `CreatePickupRotate`, `CreateAmbientPickup`, `RemovePickup`, `RemoveAllPickupsOfType`, `DoesPickupExist`, `HasPickupBeenCollected`, `GetPickupCoords`, `SetPickupRegenerationTime`, `ForcePickupRegenerate`, `GetWeaponTypeFromPickupType`; SixM's own `SetPickupReward`, `SetPickupCollectionRadius`, `SetPickupRoutingBucket`, `GetPickupRoutingBucket` |
| Resource KVP | `SetResourceKvp`, `SetResourceKvpInt`, `SetResourceKvpFloat`, their `NoSync` forms, `GetResourceKvpString`/`Int`/`Float`, `DeleteResourceKvp`, `DeleteResourceKvpNoSync`, `FlushResourceKvp`, `StartFindKvp`, `FindKvp`, `EndFindKvp` (see [below](#resource-kvp)) |
| Resource files | `LoadResourceFile` (server and client), `SaveResourceFile` (server, own resource only); see [assets.md](assets.md#resource-files-from-scripts) |
| Joining | `playerConnecting(name, setKickReason, deferrals)` with `deferrals.defer`, `update`, `presentCard` ([forms](joining.md#forms-while-joining)), `done([reason])`, `handover`; `GetPlayerHandoverData` (SixM's own); see [joining.md](joining.md) |
| Built-in events | `playerConnecting`, `playerJoining(oldId)` and `playerDropped(reason, resourceName, clientDropReason)` with `source` set, `onPlayerBucketChange(player, bucket, oldBucket)`, `playerEnteredScope(data)` and `playerLeftScope(data)` with `data.player` and `data['for']` ([scoped-sync.md](scoped-sync.md#scope-events)), `onEntityBucketChange(entity, bucket, oldBucket)`, `onResourceStarting(name)` (`CancelEvent()` stops the start), `onResourceStart`, `onServerResourceStart`, `onResourceStop`, `onServerResourceStop`; `weaponDamageEvent`, `explosionEvent`, `startProjectileEvent`, `fireEvent` and `ptFxEvent` `(sender, data)`, cancelable ([effects.md](effects.md)); SixM's `sixm:playerDied(killer, weapon)` with `source` the dead player ([weapons.md](weapons.md)), and `sixm:pickupCollecting` (cancelable) and `sixm:pickupCollected` `(sender, data)` ([pickups.md](pickups.md)); `entityCreating(handle)` for hosts' ambient NPCs and cars, cancelable, with `GetEntityPopulationType` ([population.md](population.md)) |

How SixM applies them:

- **`source`.** A player's ID in handlers for their events (`playerJoining`, `playerDropped`,
  net events), an empty string for events the server triggers. After a `Wait` it is back to
  nil, as FiveM's docs warn: copy it into a local first.
- **`TriggerEvent`** runs every handler at once, in registration order. A failing handler is
  logged and the others still run.
- **Net events.** Only handlers of resources that called `RegisterNetEvent` for that name
  run for an event from a player (`TriggerServerEvent` on the client), with `source` set to
  that player. An event no resource registered is dropped, and the server log says so.
  Players are held to 20 events and 8 KiB a second (bursts of 50 and 32 KiB), which the owner can
  [change](console.md#limits); see
  [the protocol](../protocol.md#network-events-sixm-v04-protocol-5-revived_protonetevent-revived_netnetevent-serversrcneteventrs).
- **`SixM.TriggerBucketClientEvent(bucket, name, ...)`** is available to server Lua and
  JavaScript. It uses the same event and payload limits as `TriggerClientEvent` and sends only
  to players connected to that bucket (0–255) at host dispatch time. An empty bucket is a no-op.
  A move before dispatch changes who receives the event; a move after dispatch does not cancel
  already-queued delivery. This helper adds no client trigger rights.
- **`TriggerClientEvent`** sends to one player's server ID, or to every connected player with
  `-1`, in every routing bucket. Arguments are copied like event arguments between resources
  (nil, booleans, numbers, strings, vectors, tables; a table keyed 1..n travels as an array) and may
  take 16 KiB packed. A bad target, name or argument, or more than 16 KiB, is an error in the
  calling script. Players' client scripts get them, and
  bots log them (`revived-bot --listen NAME`) and send them (`--net-event NAME=TEXT`).
- **`TriggerLatentClientEvent(name, playerId or -1, bps, ...)`** (protocol 21) is for data too large
  for `TriggerClientEvent`: up to 4 MiB packed and 65,536 table entries, sent `bps` bytes a second
  to each player (0 or less: 25000, as in FiveM; a large number sends as fast as it goes) without holding
  up other events. Handlers get it like any net event, once it is whole. Unlike FiveM's it returns an id. `SixM.GetLatentEventProgress(id)`
  gives `{ sent, total, players }`: the bytes handed to the slowest player's connection, the
  payload's size and how many players still get it, or nil once it is over.
  `SixM.CancelLatentEvent(id)` stops one of the resource's own events and answers whether it was
  still on its way. A player who leaves loses the rest; stopping the resource doesn't end it.
  Latent and ordinary events keep no order between them, in either direction: a `TriggerClientEvent` sent right after
  a latent event usually arrives first. If something must happen once the data is there, do it in the latent event's
  own handler. After a join or a routing bucket move, latent events wait until the player has the new world's entities
  and state.
  Events up to 64 KiB don't wait for larger ones. A player's connection carries up to the server's
  `download_rate` (256 KiB/s unless set otherwise, shared with script downloads) or what its line allows, so 1 MiB
  takes 4 to 5 seconds at best; to the server it is 64 KiB/s. The server forgets a player's
  event when nothing of it came for a minute. See
  [the protocol](../protocol.md#latent-events-sixm-v04-protocol-21-revived_protonetevent-revived_netlatent-serversrcneteventrs)
  for the limits.

  ```lua
  local id = TriggerLatentClientEvent('shop:stock', source, 50000, stock)
  CreateThread(function()
      while true do
          local p = SixM.GetLatentEventProgress(id)
          if not p then break end
          print(('%d%%'):format(p.sent * 100 // p.total))
          Wait(1000)
      end
  end)
  ```
- **Commands.** The console runs them as source 0, players from chat as `/name` with their
  ID. A command is open to everyone unless it was registered as restricted; then it needs
  the ACE `command.<name>`. Built-in console commands can't be replaced, and a name another
  resource registered is refused. `cmdlist` lists script commands too.
- **`ExecuteCommand`** runs the line right after the script yields, with what the operator let the resource run: a
  built-in or restricted command needs `command.<name>` on [`resource.<name>`](permissions.md#resources). A refusal is
  logged with the line that would allow it. In a client script it runs a client script's own command, and sends any other
  line (up to 199 bytes) to the server as if the player had typed it, with the player's permissions.
- **`DropPlayer`** removes the player after the script yields; the player sees the reason, and
  `playerDropped` gets `dropped by a script: <reason>` and the name of the resource that called it (else `''`). Its third
  argument is always 0, as FiveM's docs don't list the numbers. An unknown ID does nothing.
  `GetPlayerIdentifiers` returns `sixm:<hex>`, `ip:<address>` and `license:<hex>`. The last is the same number as `sixm:`
  under the name FiveM's frameworks look for: SixM never sees a Rockstar account.
- **Convars.** Server scripts read every convar, and client scripts those set with `setr` or `SetConvarReplicated`
  (protocol 28), from their first line. Names ignore case. `GetConvarBool` takes `true` and `1`, `false` and `0`; anything
  else reads as the default. `SetConvar`, `SetConvarReplicated` and `SetConvarServerInfo` do what `set`, `setr` and `sets` do,
  with [the same limits](console.md#who-reads-a-convar): the last one decides who reads the convar, so `SetConvar` on a
  replicated one takes it away from clients. A script reads back what it wrote at once. A write the server refuses, such
  as `sixm_http*`, `rcon_password` or `sv_maxClients`, is logged, and scripts read the old value again. A listener runs after the value
  changed, on the side it was added; its filter is a name, a pattern such as `hud:*`, or nil for all.
  Frameworks ask for `onesync`: server scripts read `on`, as the server always holds the world's state, and `gamename` is `gta6`.
- **State bags.** Reads see the server's value. Writes replicate unless
  `:set(key, value, false)` says otherwise. Values are nil (removes the key), booleans,
  numbers, strings, vectors and tables of those (objects and arrays in JavaScript, dictionaries and lists in C#).
  A value takes at most 8 KiB as sent, 32 levels deep, and a bag 128 keys and 64 KiB, 16 KiB of it written by the
  player's own game. A game may write 32 KiB at once and 8 KiB a second after that. A value past the first two limits,
  or a function, is an error in the calling script. **A read gives a copy**, as on FiveM:
  `state.job.grade = 2` changes nothing. Assign the whole table again. A write the
  server refuses (a full bag, a bad key) is logged and scripts read the server's value again.
  In server Lua, use `Entity(handle).state` with the script handle returned by a server creation
  native such as `CreateVehicle`. The number is interpreted only as a script handle, never as a
  wire network ID, even if the numbers happen to coincide. Player peds, non-script entities and
  unknown or retired handles are not supported. A bag follows the script handle across successful routing
  bucket moves; a failed move leaves it in its original bucket. A change already accepted before
  a move can still be delivered; changes queued for a removed entity are dropped. A retained proxy
  reads nil and refuses writes after retirement is observed by the runtime. After a host-side
  removal, callbacks outside the pump can still see the cached mirror until the next pump starts;
  queued writes and accepted changes are checked against the live server binding before applying
  or dispatching. Filter Lua change
  handlers with `"entity:" .. tostring(handle)`. The existing network owner and strict-mode
  checks are unchanged.

  Server JavaScript (`Entity(handle).state`) and C# (`Entity.FromHandle(handle).State`) read and write the
  same bag under the same rules.

  `SixMQueueOwnedEntityStateScalar(handle, key, value, replicated = true)` is an older SixM extension for
  server JavaScript. It takes only a boolean, finite number, string or `null`, and only for an entity the calling
  resource created. It returns `true` when the request entered its queue (at most 16 pending per resource and 128
  in all), not when the server accepted it, and reads show the value only after that. New scripts can use `state`.
- **Exports** run in the exporting resource and return their results to the caller.
  An unknown export is the error `No such export <name> in resource <resource>`. An export
  must return without `Wait`.

## Active resource metadata

Server Lua and JavaScript can read the already-validated manifest of a started server resource:
`GetNumResourceMetadata(resource, key)` counts matching values, and
`GetResourceMetadata(resource, key, index)` returns the zero-based value in declaration order.
Duplicates and generated `_extra` JSON strings are preserved. Unknown resources, absent keys and
invalid indices give zero for counts and Lua `nil` or JavaScript `null` for lookups. The catalog does not read from disk or start
resources. It is absent during top-level startup and stopping, and visible from
`onResourceStart` once the script runtime is started. A scan-only refresh does not publish a
new snapshot. A start observed within a dependency transaction may still be rolled back; the
snapshot is absent again after teardown. These APIs do not exist on the client.

## Client scripts

A resource's `shared_scripts` and `client_scripts` run in every player's game. The server sends them
(protocol 6, [Client resources](../protocol.md#client-resources-sixm-v04-protocol-6-revived_protoresource-revived_netresources-serversrcdeliveryrs)):
players download what they don't already have, by SHA-256, and keep it in `sixm-cache/resources/`
next to the client DLL. Server scripts never leave the server.

`resources/hello/fxmanifest.lua`:

```lua
fx_version 'cerulean'
game 'gta6'
shared_script 'shared.lua'
client_script 'client.lua'
server_script 'server.lua'
```

`client.lua`:

```lua
RegisterNetEvent('hello:welcome', function(text)
    print('server says', text, 'source', source) -- source is 65535 for the server, as in FiveM
    SixM.ChatLine(text)
    LocalPlayer.state:set('ready', true, true)
end)

RegisterCommand('where', function()
    local p = GetEntityCoords(PlayerPedId())
    print(('at %.1f %.1f %.1f'):format(p.x, p.y, p.z))
end, false)

CreateThread(function()
    while PlayerPedId() == 0 do Wait(500) end -- 0 until the player is in the world
    TriggerServerEvent('hello:ready', GetEntityCoords(PlayerPedId()))
end)
```

What runs where, and how:

- **Same engine.** Client scripts get the same sandbox, libraries, budgets (64 MiB, 250 ms per call,
  2 s per file at start), thread rules, events, exports, commands and cleanup as server scripts.
  `onClientResourceStart` and `onClientResourceStop` replace the server's names.
- **Starting and stopping.** A client starts resources in the order the server started them, once
  every file has arrived and matched its digest; one still downloading holds back those after it.
  A stop or restart on the server stops or restarts it in every game, and a new session (a
  reconnect) starts everything afresh.
- **Events.** `TriggerServerEvent(name, ...)` reaches server handlers registered with
  `RegisterNetEvent`, with `source` set to the player. Server events reach client handlers of
  resources that called `RegisterNetEvent`, with `source` 65535 ([FiveM's server-security page](https://docs.fivem.net/docs/developers/server-security/)).
  Others are dropped and counted. `TriggerLatentServerEvent(name, bps, ...)` sends up to 4 MiB
  little by little, at most 64 KiB and 10 new events a second in all, with the same id, progress and cancel functions
  as the server's.
- **State bags.** `LocalPlayer.state` reads and writes this player's bag; replicated writes go to
  the server, which may refuse them. `Player(serverId).state` and `GlobalState` are read-only here.
- **Players.** SixM names players by their server ID on the client too: `PlayerId()` and
  `GetPlayerServerId(PlayerId())` are the same number, and `GetActivePlayers()` lists server IDs.
  `GetPlayerName`, `GetPlayerFromServerId` and `NetworkIsPlayerActive` take them.
- **Game functions.** See [Game control on the client](#game-control-on-the-client).
  `SixM.ChatLine(text)` shows a line in this player's chat, on screen for 12 seconds. `SixM.ClearChat()`
  empties it.
- **Commands.** `RegisterCommand` in a client script makes a `/command` this player can type; it
  runs in the game and doesn't reach the server.
- **Output.** `print` and script errors go to the client log as `scripts: [resource] ...`.
  `SIXM_SCRIPTS=0` turns client scripts off in a game.
- **The bot.** `revived-bot --client-scripts on` (or a cache folder instead of `on`) downloads and
  runs a server's client scripts against a stand-in game whose player is the bot, and logs their
  output as `script: ...`: one PC can check a resource's client side without a second game.

## Game control on the client

Client scripts drive the game with FiveM's names and GTA VI's meanings. The natives live in
[`sixm-lua-client`](../../crates/sixm-lua-client/src/game.rs) on top of a
[`GameHost`](../../crates/sixm-lua-client/src/host.rs) trait; the game client implements it
([`scripts.rs`](../../client/src/sixm/scripts.rs) on the script thread,
[`script_game.rs`](../../client/src/game/script_game.rs) on the game thread), the bot and the tests use
`MockHost`, and other runtimes (JavaScript) bind the same trait.

```lua
CreateThread(function()
    local ped = PlayerPedId()
    local car = 0x1234567890ABCDEF -- a GTA VI model hash (64-bit), or a vehicle's shown name
    RequestModel(car)
    while not HasModelLoaded(car) do Wait(0) end
    local p = GetEntityCoords(ped)
    local veh = CreateVehicle(car, p.x + 4.0, p.y, p.z, GetEntityHeading(ped), true, false)
    SetModelAsNoLongerNeeded(car)
    while not DoesEntityExist(veh) do Wait(0) end
    TaskEnterVehicle(ped, veh, 5000, -1, 2.0, 16, 0) -- flag 16: warp in
    GiveWeaponToPed(ped, GetHashKey('WEAPON_PISTOL'), 60, false, true)
    SetWeatherTypeNowPersist('RAIN')
    BeginTextCommandThefeedPost('STRING')
    AddTextComponentSubstringPlayerName('Your car is here')
    EndTextCommandThefeedPostTicker(false, true)
end)
```

| Group | Natives |
|---|---|
| Entities | `PlayerPedId`, `GetPlayerPed(-1)`, `DoesEntityExist`, `GetEntityCoords`, `SetEntityCoords`, `SetEntityCoordsNoOffset`, `FreezeEntityPosition`, `IsEntityPositionFrozen`, `SixM.SpectatePlayer` ([admin-menu.md](admin-menu.md#new-script-functions)), `Get`/`SetEntityHeading`, `GetEntityModel`, `GetEntityType`, `IsEntityAPed`/`AVehicle`/`AnObject`, `IsEntityDead`, `IsPedDeadOrDying`, `IsPedInAnyVehicle` (also in the game's own cars), `IsPedInVehicle`, `GetVehiclePedIsIn`, `SixM.GetPedSeat(ped)` (`{ vehicle, seat, model }`, nil on foot), `SixM.ShowNameTags(toggle)`. `GetPlayerPed(player)` of another player this game shows can be read (place, heading, model, health, seat), not changed; `SetEntityAsMissionEntity` and `SetEntityAsNoLongerNeeded` do nothing |
| Health and armour | `Get`/`SetEntityHealth`, `GetEntityMaxHealth`, `Get`/`SetPedArmour`, `AddArmourToPed` |
| [Clothing](clothing.md) | `SixM.GetPedOutfit`, `SetPedOutfit`, `AddPedOutfitItem`, `RemovePedOutfitItem`, `ResetPedOutfit`, `RegisterClothing`; `SetPedComponentVariation`, `SetPedPropIndex`, `ClearPedProp`, `ClearAllPedProps`, `SetPedDefaultComponentVariation` and their readers |
| Weapons | `GiveWeaponToPed`, `RemoveWeaponFromPed`, `RemoveAllPedWeapons`, `HasPedGotWeapon`, `GetSelectedPedWeapon`, `GetCurrentPedWeapon`, `SetCurrentPedWeapon` |
| Models | `RequestModel`, `HasModelLoaded`, `IsModelValid`, `IsModelInCdimage`, `IsModelAVehicle`, `IsModelAPed`, `SetModelAsNoLongerNeeded`, `GetHashKey` (also `joaat`) |
| Spawning | `CreateVehicle`, `CreatePed`, `DeleteEntity`, `DeleteVehicle`, `DeletePed` |
| Vehicles | `SetPedIntoVehicle`, `TaskWarpPedIntoVehicle`, `TaskEnterVehicle` (flag 16 warps) |
| Engine, lights and sirens ([vehicles.md](vehicles.md#script-functions)) | `SetVehicleEngineOn`, `GetIsVehicleEngineRunning`, `SetVehicleSiren`, `IsVehicleSirenOn`, `SetVehicleHasMutedSirens`, `IsVehicleSirenAudioOn`, `SetVehicleLights`, `SetVehicleFullbeam`, `GetVehicleLightsState`, `SetVehicleIndicatorLights`, `GetVehicleIndicatorLights` |
| Righting ([vehicles.md](vehicles.md#righting-a-tipped-over-vehicle)) | `SetVehicleOnGroundProperly`, `GetEntityUprightValue`, `IsEntityUpsidedown`, `IsEntityUpright` |
| Guns on the back | SixM's `SixM.ShowBackWeapons` ([weapons.md](weapons.md#guns-on-the-back)) |
| Clock | `GetClockHours`/`Minutes`/`Seconds`, `SetClockTime`, `NetworkOverrideClockTime`, `NetworkClearClockTimeOverride` |
| Weather | `SetWeatherTypeNow`, `SetWeatherTypeNowPersist`, `SetWeatherTypePersist`, `SetOverrideWeather`, `SetWeatherTypeOverTime`, `ClearOverrideWeather`, `ClearWeatherTypePersist`, `GetPrevWeatherTypeHashName`, `GetNextWeatherTypeHashName`, `GetWeatherTypeTransition` |
| Population | Density multipliers (one frame), `SetScenarioTypeEnabled`, `IsScenarioTypeEnabled`, `ResetScenarioTypesEnabled`, `ClearArea`, `ClearAreaOfEverything`, `ClearAreaOfPeds`, `ClearAreaOfVehicles`; see [population.md](population.md) for how SixM applies them |
| Text | `BeginTextCommandThefeedPost` + `AddTextComponent*` + `EndTextCommandThefeedPostTicker` (and the older `SetNotificationTextEntry`/`DrawNotification`), `BeginTextCommandDisplayHelp` + `EndTextCommandDisplayHelp`, `DisplayHelpTextThisFrame`, `DisplayHelpTextFromStringLabel`, `AddTextEntry`, `GetLabelText` |

What differs from FiveM, and why:

- **GTA VI values.** Models are 64-bit hashes. A number that fits in 32 bits is matched to the
  model whose hash ends in it (what `GetEntityModel` of a player on the wire gives), and a string is
  matched to the name the game shows for a vehicle; GTA VI has no public 64-bit name hash, so
  `GetHashKey('adder')` finds nothing. Weapons and weather types are 32-bit name hashes, so
  `GetHashKey('WEAPON_PISTOL')` and weather names such as `RAIN`, `CLOUDS`, `THUNDER` work. GTA V
  names the game doesn't have (`EXTRASUNNY`) do nothing and log why. Health and armour are the game's
  own units.
- **Handles.** `PlayerPedId()` is 1 while the player is in the world and 0 otherwise. Entities a
  script makes get handles from 256 up, never reused while the game runs; other players' peds and the
  game's own entities have none yet. `DeleteEntity` only deletes what a script made. A client may have
  256 script entities at once.
- **A frame late.** The game thread carries out what scripts ask on its next frame. A script reads back
  what it wrote at once, but `DoesEntityExist` on a new entity turns true a frame or two after
  `CreateVehicle` returns its handle, so wait for it before using the entity. Getting into a new car
  waits until the world has finished it (up to 8 s), as the F8 spawner does.
- **The player's ped moves by long teleport.** `SetEntityCoords(PlayerPedId(), ...)` waits for the
  destination's collision and lands on the ground within 6 m of the height asked for.
- **Clock and weather holds.** Setting the clock or weather holds it against the server's clock and
  weather sync on this client until `NetworkClearClockTimeOverride` or `ClearOverrideWeather` /
  `ClearWeatherTypePersist`. A server that scripts the weather should set it on every client.
- **Text.** Notifications show in SixM's notice chip under the top bar, and help text in the top-left
  text box, both plain text: colour codes are dropped, `~n~` breaks the line and `~INPUT_...~` shows the
  key (`[E]` for `INPUT_CONTEXT`). `AddTextEntry` labels belong to the resource that made them.
- **Cleanup.** When a resource stops, the entities it made are deleted and its model requests let go.
  When client scripts stop altogether (leaving the server), every script entity, request and hold goes.
- **Build checks.** Each group is on only when every game command it calls has the bytes SixM was
  written against (build 1.0.2.1 under VODKA v0.7.0, see [VODKA facts](vodka-facts.md)). A group that
  fails is off: each of its natives logs `... is turned off in this game (reason); calls do nothing`
  once per resource and returns FiveM's empty value (0, `false`, a zero vector). A call the game can't do
  now (no such entity, a model not loaded) does the same with its reason. Armour uses two commands
  looked up by name in the running game; their argument layout is GTA V's and not yet checked in game.
- **Sounds** (protocol 15). `GetSoundId`, `ReleaseSoundId`, `PlaySound`, `PlaySoundFrontend`,
  `PlaySoundFromCoord`, `PlaySoundFromEntity`, `StopSound`, `HasSoundFinished` and `SetVariableOnSound`.
  Coordinate and entity sounds with `isNetwork` set are heard by players of the same routing bucket within
  range. See [Synced sounds](sounds.md); this game build doesn't play them itself yet.

## Map and screen helpers

Client scripts put blips on GTA VI's own map, draw markers and text over the game, and show
subtitles, with FiveM's names ([`game/screen.rs`](../../crates/sixm-lua-client/src/game/screen.rs),
through the same [`GameHost`](../../crates/sixm-lua-client/src/host.rs) as the game natives).

```lua
local shop = vector3(-12.0, 45.0, 30.0)
local blip = AddBlipForCoord(shop)
SetBlipSprite(blip, 52); SetBlipColour(blip, 2); SetBlipAsShortRange(blip, true)
BeginTextCommandSetBlipName('STRING'); AddTextComponentSubstringPlayerName('Shop'); EndTextCommandSetBlipName(blip)

CreateThread(function()
    while true do
        DrawMarker(1, shop.x, shop.y, shop.z - 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.5, 1.5, 0.6,
            255, 200, 0, 160, false, false, 2, false, nil, nil, false)
        SetDrawOrigin(shop.x, shop.y, shop.z + 1.0, 0)
        SetTextScale(0.0, 0.35); SetTextCentre(true); SetTextOutline()
        BeginTextCommandDisplayText('STRING'); AddTextComponentSubstringPlayerName('Shop'); EndTextCommandDisplayText(0.0, 0.0)
        ClearDrawOrigin()
        Wait(0)
    end
end)

BeginTextCommandPrint('STRING'); AddTextComponentSubstringPlayerName('Go to the shop'); EndTextCommandPrint(4000, true)
```

| Group | Natives |
|---|---|
| Blips | `AddBlipForCoord`, `AddBlipForEntity`, `AddBlipForRadius`, `RemoveBlip`, `DoesBlipExist`, `GetBlipFromEntity`, `Set`/`GetBlipSprite`, `Set`/`GetBlipColour`, `SetBlipScale`, `Set`/`GetBlipAlpha`, `SetBlipAsShortRange`, `IsBlipShortRange`, `SetBlipRoute`, `SetBlipRouteColour`, `DoesBlipHaveGpsRoute`, `SetBlipFlashes`, `IsBlipFlashing`, `SetBlipDisplay`, `Set`/`GetBlipCoords`, `GetBlipInfoIdCoord`, `BeginTextCommandSetBlipName` + `EndTextCommandSetBlipName`; `SetBlipHighDetail`, `SetBlipCategory` and `SetBlipPriority` do nothing |
| Screen fades | `DoScreenFadeOut(ms)`, `DoScreenFadeIn(ms)`, `IsScreenFadedOut`, `IsScreenFadedIn`, `IsScreenFadingOut`, `IsScreenFadingIn`. SixM draws them. The screen comes back when the resource that faded it stops. |
| Controls | `IsControlPressed` and its relatives, `DisableControlAction`, `DisableAllControlActions`, `EnableControlAction`, `SetPlayerControl`, `IsPlayerControlOn` ([below](#controls-by-number)) |
| Spawning | `RequestCollisionAtCoord` and `NetworkSetLocalPlayerSyncLookAt` (nothing to do), `HasCollisionLoadedAroundEntity`, `HaveAllStreamingRequestsCompleted`, `NetworkResurrectLocalPlayer` (moves the player; the game revives them itself) |
| Players and vehicles | `IsPedFatallyInjured`, `IsPedOnFoot`, `GetVehiclePedIsUsing`, `GetPedInVehicleSeat` (finds players only), `GetAmmoInPedWeapon` (the player's own ped) |
| Accepted, not done | `SetEntityCollision`, `SetPedConfigFlag`, `SetAudioFlag`, HUD sizes, radio, Discord status and others that frameworks set as they load: each logs once that it does nothing yet ([list](natives.md)) |
| Drawing (one frame) | `DrawMarker`, `DrawRect`, `BeginTextCommandDisplayText`/`SetTextEntry` + `EndTextCommandDisplayText`/`DrawText`, `SetTextFont`, `SetTextScale`, `SetTextColour`, `SetTextCentre`, `SetTextRightJustify`, `SetTextJustification`, `SetTextWrap`, `SetTextOutline`, `SetTextDropShadow`, `SetTextDropshadow`, `SetTextEdge`, `SetDrawOrigin`, `ClearDrawOrigin`, `GetScreenCoordFromWorldCoord`, `World3dToScreen2d` |
| Subtitles | `BeginTextCommandPrint` + `EndTextCommandPrint`, `SetTextEntry_2` + `DrawSubtitleTimed`, `ClearPrints` |

What differs from FiveM, and why:

- **Blips are GTA VI's.** GTA VI has its own blip types and colour styles, not GTA V's numbered sprites
  and colours. Vehicle sprites (225, 326, 56 and the like) show as GTA VI's car blip and every other
  sprite as its location pin; green, blue, yellow and pink colours show in the game's colour style
  nearest them, others in the type's own colour. A sprite that is the name hash of a GTA VI blip type
  (`SetBlipSprite(blip, GetHashKey('BLIP_STYLE_CAR'))`) is used as it is. Scale, alpha, short range,
  display and route colour are kept and read back but don't change the game's blip yet. A blip on an
  entity follows it and goes when the entity does. A client has at most 1,024 script blips.
- **No GPS routes yet.** The game's route to a blip isn't mapped for build 1.0.2.1, so `SetBlipRoute`
  logs that once and leaves the route off.
- **Drawing is SixM's overlay.** Markers, text and rectangles last one frame, as in FiveM, and are drawn
  by SixM's overlay window over the game, not by the game: markers are outlines (cylinders, rings, and a
  pin for the other types), text is Segoe UI, `SetTextScale`'s size 1.0 is about 6.5% of the picture's
  height, and colours show solid from alpha 40 up (below it, not at all). With the overlay off
  (`overlay = false`) these natives log that once and do nothing, and `GetScreenCoordFromWorldCoord`
  answers `false`. At most 2,048 draws a frame.
- **Subtitles** use the game's own subtitle line; a new one replaces the last. If the game's subtitle
  routines differ from the build SixM checks, subtitles show in SixM's text box instead.
- **Build checks and cleanup** work as for the game natives: blips are off when the game's blip
  routines differ (area blips also need the area blip routine), each refused native logs once, and a
  stopped resource's blips are taken off the map.

## Checkpoints

FiveM's [checkpoint functions](https://docs.fivem.net/docs/game-references/checkpoints/), in Lua and JavaScript
([`checkpoint.rs`](../../crates/sixm-lua-client/src/game/checkpoint.rs)). Unlike a marker, a checkpoint stays until you delete it:

```lua
local next = vector3(120.0, 300.0, 30.0)
local cp = CreateCheckpoint(0, 100.0, 200.0, 29.0, next.x, next.y, next.z, 12.0, 255, 134, 88, 200, 0)
SetCheckpointCylinderHeight(cp, 4.0, 4.0, 6.0)
DeleteCheckpoint(cp)
```

| Function | What it does |
|---|---|
| `CreateCheckpoint(type, x, y, z, nextX, nextY, nextZ, diameter, r, g, b, a, reserved)` | Makes one that points at the next. Returns its number, or 0 past the limit |
| `DeleteCheckpoint` | Takes it away |
| `SetCheckpointCylinderHeight(cp, near, far, radius)` | How high the cylinder is while the player is within `radius` of its middle, and otherwise. 5 m until set |
| `SetCheckpointRgba`, `SetCheckpointIconRgba` (`SetCheckpointRgba2`) | The colour of the cylinder or ring, and of the icon |
| `SetCheckpointIconHeight` (`SetCheckpointScale`), `SetCheckpointIconScale` | How high the icon is (1.0 is 2 m) and how large |

| Types | Look |
|---|---|
| 0 to 4, 6 to 10, 22 to 36 | A cylinder with one, two or three arrows, the lap sign or the finish flag, in that order |
| 5, 11 | A cylinder with a wrench |
| 12 to 16 | A ring in the air with the same five |
| 17 to 21 | The same five alone |
| 37 to 40, 42 | A ring with a plane: level, rolled left, rolled right, upside down. 42 is a plain ring |
| 44 to 46 | A cylinder with a number: `reserved` 0 to 99. From 100 on, the tens pick a sign beside the last digit, as in FiveM's list |
| Others | A plain cylinder |

GTA VI names no checkpoint function, so SixM draws them in its overlay, as lines and flat shapes. They show through
walls. A resource may have 128, all together 512. Each frame the nearest 64 within 1,000 m are drawn. They go when the
resource stops. Entering one is up to your script: compare distances.

## Gamer tags

Names, health bars and icons over people's heads, with FiveM's
[gamer tag functions](https://docs.fivem.net/docs/game-references/gamer-tags/), in Lua and JavaScript
([`gamertag.rs`](../../crates/sixm-lua-client/src/game/gamertag.rs)):

```lua
local tag = CreateFakeMpGamerTag(ped, 'Shopkeeper', false, false, '', 0)
SetMpGamerTagVisibility(tag, 2, true) -- the health bar
SetMpGamerTagAlpha(tag, 2, 255)       -- which starts invisible, as in FiveM
SetMpGamerTagColour(tag, 0, 18)       -- the name in a HUD colour
RemoveMpGamerTag(tag)
```

| Function | What it does |
|---|---|
| `CreateFakeMpGamerTag(ped, name, false, false, crew, rank)` (`CreateMpGamerTag`) | A tag over any ped, with its name showing. Returns its number, or -1 |
| `CreateMpGamerTagWithCrewColor(player, name, false, false, crew, rank, r, g, b)` and its three older names | A player's tag, with nothing showing yet. Its number is the player's |
| `RemoveMpGamerTag`, `IsMpGamerTagActive`, `IsMpGamerTagFree` | Takes it away, and whether there is one |
| `SetMpGamerTagName`, `SetMpGamerTagBigText` (`...Chatting`) | The texts |
| `SetMpGamerTagVisibility`, `...VisibilityAll`, `...Alpha`, `...Colour` | Of one part or all. Colours are [HUD colours](https://docs.fivem.net/docs/game-references/hud-colors/) |
| `SixM.SetMpGamerTagRgb(tag, part, r, g, b)` | SixM's own: any colour |
| `SetMpGamerTagHealthBarColour`, `...DisablePlayerHealthSync`, `...OverridePlayerHealth`, `...UseVehicleHealth` | The health bar: its colour, and what it shows. Another player's bar can't show their vehicle's health yet: it stays their own |
| `SetMpGamerTagWantedLevel`, `SetMpGamerTagMpBagLargeCount` | The numbers beside the star and the bag |
| `SetMpGamerTagsVisibleDistance(metres)` | How far from the camera tags show, for all of them. 100 until set |
| `IsMpGamerTagMovieActive`, `IsUpdatingMpGamerTagNameAndCrewDetails`, `SetMpGamerTagsUseVehicleBehavior` | Always true, always false, no effect |

Parts are FiveM's numbers: 0 name, 1 crew, 2 health with armour above it, 3 big text, 4 talking, 5 in a menu, 6 passive, 7 wanted
level, 8 driver, 9 co-driver, 10 tagged, 11 the name again, 12, 18 and 21 arrows, 13 package, 14 following, 15 rank, 16 typing,
17 bag, 19 CEO, 20 biker and 22 to 27 the club's roles as letters, 28 transmitter, 29 bomb.

- **SixM draws them** in its overlay, with icons of its own. An alpha below 40 hides a part, any other shows it solid.
- **Behind walls** a tag is hidden when the player's character can't see that ped. SixM asks the game a few times a second.
  This isn't checked in game yet. Where the game has no such function, the log says so and tags show through walls.
- **Limits:** 256 a resource, 1,024 in all. The nearest 64 are drawn, and texts are cut at 128 characters. They go when the resource stops, and a player's tag also when they leave.
- SixM's own name tags still show too, until a script calls `SixM.ShowNameTags(false)`.
  The stock [`playernames`](stock-resources.md#playernames) does, and is a short example of tags.

## Text input and language

Client scripts ask the player for text with FiveM's natives, in Lua and JavaScript
([`textbox.rs`](../../crates/sixm-lua-client/src/textbox.rs)):

```lua
AddTextEntry('car_name', 'Name your car')
DisplayOnscreenKeyboard(1, 'car_name', '', 'Comet', '', '', '', 30)
while UpdateOnscreenKeyboard() == 0 do Wait(0) end
if UpdateOnscreenKeyboard() == 1 then
    print('Named it ' .. GetOnscreenKeyboardResult())
end
```

| Native | What it does |
|---|---|
| `DisplayOnscreenKeyboard` | Opens the box: type (2 shows dots, the others take any text), title, unused, default text and three more parts of it, longest text (1 to 256) |
| `DisplayOnscreenKeyboardWithLongerInitialString` | The same with seven more parts and up to 500 characters |
| `UpdateOnscreenKeyboard` | -1 never asked, 0 typing, 1 accepted, 2 cancelled, 3 refused |
| `GetOnscreenKeyboardResult` | The text while the status is 1, else nil (null in JavaScript) |
| `CancelOnscreenKeyboard`, `ForceCloseTextInputBox` | Close this resource's box; its status becomes 2 |
| `GetCurrentLanguage` | The game's language: 0 en-US, 1 fr-FR, 2 de-DE, 3 it-IT, 4 es-ES, 5 pt-BR, 6 pl-PL, 7 ru-RU, 8 ko-KR, 9 zh-TW, 10 ja-JP, 11 es-MX, 12 zh-CN |
| `LocalizationGetSystemLanguage` | Windows' display language by the same numbers; 0 for a language not in the list |

- **The box** is SixM's own, over the game, with a Windows text field in it. Enter accepts and Esc cancels. The caret,
  selecting, copy and paste, Unicode and input methods for Chinese, Japanese and Korean are Windows' own.
  It is the window in front while it is open, so Windows sends the keys to it and not to the game. Key mappings, the
  F8 menu and push-to-talk ignore them too. A controller still reaches the game. An emoji counts as two characters.
- **One box at a time.** While one is open, another resource's request is refused (status 3). A second request
  from the same resource leaves its box as it is. A request is also refused while a browser page has the keyboard.
- **Who reads it.** Only the resource that asked. Its status and text stay until it asks again or stops.
- **It closes on its own**, with status 2, when the pause menu opens, a page takes the keyboard with `SetNuiFocus`
  or the player switches to another program. When the resource stops or the player disconnects, it closes and the
  text is dropped.
- **Titles** are a label from `AddTextEntry` or the text itself. GTA V's own labels, such as `FMMC_KEY_TIP8`, aren't
  in GTA VI and show "Enter text".
- **The language** comes from the game's own function, matched by its public name. Until that answers, or if its answer
  isn't one of these numbers, it is Windows' display language. [`resources/localization`](../../resources/localization/README.md)
  uses it to pick each player's translations.

Not verified in game: that the game hears nothing while the box is open, input methods, and the game's language numbers.

## Key mappings

`RegisterKeyMapping(command, description, mapper, key)` binds a client command to a key the player can
change ([`keys.rs`](../../crates/sixm-lua-client/src/keys.rs)). As in FiveM, a command that starts with
`+` runs its `-` twin when the key is let go:

```lua
RegisterCommand('+handsup', function() handsUp = true end, false)
RegisterCommand('-handsup', function() handsUp = false end, false)
RegisterKeyMapping('+handsup', 'Hands up', 'keyboard', 'i')
RegisterKeyMapping('+handsup', 'Hands up', 'pad_digitalbuttonany', 'RUP_INDEX')
```

- **Mappers and keys** are FiveM's: `keyboard` (`E`, `F5`, `LSHIFT`, `NUMPAD4`...), `mouse_button`
  (`MOUSE_LEFT`, `MOUSE_EXTRABTN1`...), `mouse_wheel` and `pad_digitalbutton(any)` (`RDOWN_INDEX` is A,
  `L1_INDEX` is LB...), in any case. A command has one keyboard-and-mouse binding and one controller
  binding. An unknown mapper or key name logs why and maps nothing.
- **Players rebind** in F8 › Settings › Server key bindings: Enter, then the new key or button;
  Backspace leaves it unbound, Delete puts the server's default back, Esc cancels. Two commands on one
  key both run, and the list says so. Choices are saved in `%APPDATA%\SixM\key-bindings.tsv` by
  resource and command, so they come back when the resource restarts, also if its default changed.
- **When keys count.** Only while the game is in front and the F8 menu is closed; controllers through
  XInput. The mouse wheel, mouse buttons 6-8 and keys Windows can't tell apart (`NUMPADENTER`,
  `NUMPADEQUALS`) can't be read: a mapping on one logs that once.
- **Text** shows a mapped command's key with FiveM's code: `~INPUT_` followed by the hex of
  `GetHashKey(command) | 0x80000000` and `~`. For `+handsup` that is `~INPUT_F53DC64D~`; a sign-extended
  16-digit hex from Lua's `%X` works too.
- **Players' own binds** (`bind` in the [player's console](player-console.md#key-binds)) work beside these. Scripts can't make or read them.
- A stopped resource's mappings go; a mapped command that no client script registered logs once.

## Finding slow scripts

`resmon` shows time per tick and memory of each resource: in the server's console for [server scripts](resource-limits.md#seeing-usage),
in the [player's console](player-console.md#client-figures) (Shift+F8) for client scripts. The [profiler](profiler.md) records which
event handlers, threads, commands and exports the time goes to. Name your own parts with `ProfilerEnterScope(name)` and
`ProfilerExitScope()`; `ProfilerIsRecording()` says whether anyone records. Client scripts' prints and errors are in the player's
console too.

## Controls by number

`IsControlPressed(0, 38)`, `IsControlJustPressed`, `IsControlJustReleased`, `IsControlReleased` and their
`IsDisabledControl...` forms work in client scripts, since most FiveM scripts ask for keys this way. GTA VI's own actions
have other numbers, and those scripts mean the key ("press E"), so SixM reads the key a number has by default on a PC
keyboard: 38 is E, 47 is G, 74 is H, 191 is Enter. The
[table](../../crates/sixm-lua-client/src/controls.rs) has the numbers resources commonly use. Any other is never pressed,
and the log says so once.

- They read the keyboard and mouse under the same conditions as [key mappings](#key-mappings), which are the better choice
  for new scripts: players can rebind those.
- The game's own key bindings and controllers don't change them. The input group (the first argument) is ignored.

**Turning a control off.** `DisableControlAction(0, 24, true)` keeps the game from acting on a control for that frame, so
call it every frame while the control is to stay off. `DisableAllControlActions(0)` does it for a whole group and
`EnableControlAction` makes an exception. While a control is off, `IsControlPressed` and its relatives say no and the
`IsDisabledControl...` forms still read the key, as in FiveM. Resources add up: one resource's exception doesn't give back
what another turned off for all. A control comes back by itself a frame after nobody asks, so also when a resource stops
or fails.

- GTA VI names its actions differently, so only controls whose action is known reach the game
  (`ACTIONS` in [controls.rs](../../crates/sixm-lua-client/src/controls.rs)): walking, looking, shooting, aiming, jumping, sprinting, entering vehicles
  and driving among them. For any other, such as 37 (weapon wheel) or 257 (attack 2), the log says once that the
  game keeps it.
- `SetPlayerControl(player, false)` turns every control off until it is given back or the resource stops.
- Not verified in game: whether a control is off in time for the frame it was asked in.

## Entities, players and routing buckets

These follow FiveM's server native reference (docs.fivem.net/natives, server/CFX). The code is
[world.rs](../../crates/sixm-lua/src/world.rs) and [natives.lua](../../crates/sixm-lua/src/natives.lua)
in the runtime and [script_world.rs](../../server/src/script_world.rs) in the server.

```lua
RegisterCommand('car', function(src, args)
    local ped = GetPlayerPed(src)
    local pos = GetEntityCoords(ped)
    local car = CreateVehicle(GetHashKey(args[1]), pos.x + 3.0, pos.y, pos.z, GetEntityHeading(ped), true, false)
    while not DoesEntityExist(car) do Wait(0) end
    SetEntityRoutingBucket(car, GetPlayerRoutingBucket(src))
    TriggerClientEvent('garage:spawned', src, NetworkGetNetworkIdFromEntity(car))
end, false)
```

- **Handles.** `Create*` returns an entity handle at once. The server makes the entity right
  after the script yields, so, as in FiveM, wait for `DoesEntityExist` before you need its network
  ID. Until then `NetworkGetNetworkIdFromEntity` is 0. A refused create (the bucket is full) is
  logged and the handle never exists. Handles are never reused.
- **Models** are GTA VI hashes, passed through: SixM has no model list. A model may be a hash,
  signed or not, or a name, which is hashed like `GetHashKey` (Jenkins one-at-a-time over the
  lowercased name, as a signed 32-bit number). `GetEntityModel` returns the signed form.
- **Where entities go.** New entities are made in bucket 0, owned by the nearest player with a
  known place (else held by the server until someone joins), and stay when their owner leaves.
  The `isNetwork` and mission flags are accepted and ignored: every server entity is networked.
- **Reads** (`GetEntityCoords`, `GetEntityHeading` in degrees 0 to 360, `GetEntityModel`,
  `GetEntityType`, `GetEntityRoutingBucket`, `NetworkGetEntityOwner`) see the server's newest
  values, refreshed every server pass, or the script's own newer change. An unknown handle reads
  as zeros (`NetworkGetEntityOwner` -1). `NetworkGetEntityOwner` is -1 while the server holds it.
- **In the game.** Players near an entity see it, and one of them owns it: see
  [entity-sync.md](entity-sync.md), also for the client's side (`NetworkGetEntityFromNetworkId`, ownership,
  `Entity(handle).state`).
- **Moves.** `SetEntityCoords` and `SetEntityHeading` update the server's entity and send the
  new place to every player in its bucket, its owner included (with [`scoped_sync`](scoped-sync.md#network-entities), to those
  it is in scope for). The alive, dead, ragdoll and
  clear-area flags do nothing yet.
- **Network IDs** are `generation × 65536 + slot`, so an ID kept after its entity was deleted
  never names the slot's next entity.
- **Players' peds.** `GetPlayerPed(id)` gives a handle for the player while connected. Its
  coordinates and heading are where the player's game last said it was, its owner is the player
  and its bucket the player's. Its network ID is the player's ID. `SetEntityCoords`, `SetEntityHeading` and the
  other functions for players have the player's own game do it ([player control](player-control.md)).
  `DeleteEntity` on a ped logs an error and changes nothing.
- **Routing buckets** are 0 to 255 (FiveM allows any integer; another number is an error). A
  bucket no configuration names is made the first time a script uses it.
  `SetPlayerRoutingBucket` moves the player on its connection: the players it leaves see it leave,
  it sees them leave and that world's entities deleted, then it joins the new bucket's players,
  entities and state bags. Its player state bag goes with it; its own entities stay behind. If its
  game restarts it comes back to the same bucket. `SetEntityRoutingBucket` on a ped moves its
  player. An entity keeps its handle, state bag, place and heading in the new bucket, but gets a
  new network ID there (every bucket numbers its own; FiveM keeps the ID). Old-world objects the
  player saw broken stay broken until the game restarts.
- **Lockdown.** `SetRoutingBucketEntityLockdownMode(bucket, mode)`: `inactive` (the default)
  lets players' games create network entities; `relaxed` refuses them; `strict` refuses them
  and stops syncing that bucket's ambient population from players. Scripts may still create
  entities in a locked bucket. Refused players hear reason 4.
- **Map state** (protocol 12). `SetRoutingBucketIpl`, `SetRoutingBucketInteriorEntitySet`,
  `AddRoutingBucketDoor`, `SetRoutingBucketDoorState` and their readers set a bucket's IPLs, interior entity
  sets and doors for every player of it, late joiners and players moving in included. See
  [map-state.md](map-state.md).
- **Cleanup.** When a resource stops, every entity it created is deleted, for the server and
  every player. [Saved ones](saved-entities.md) come back when it starts again.
- **Vectors.** `GetEntityCoords` returns a Lua [`vector3`](#vectors), so `#(GetEntityCoords(a) - GetEntityCoords(b))` is
  the distance. Functions that take coordinates take a vector in their place.

## JSON

Lua scripts on both sides have a `json` table. Use `pcall` for untrusted input.
Both functions raise Lua errors on invalid data or exceeded limits.

```lua
local ok, data = pcall(json.decode, '{"slots":[1,null,3]}')
if ok and data.slots[2] == json.null then
    data.slots[2] = 2
    print(json.encode(data)) -- {"slots":[1,2,3]}
end
```

- `json.decode(text)` reads one UTF-8 JSON value. Duplicate object names keep the last
  value. Integer literals must fit signed 64 bits. Decimal and exponent forms use Lua
  floating point. Use strings for exact decimal amounts or larger identifiers.
- `json.encode(value)` accepts booleans, finite numbers, UTF-8 strings and tables.
  Both `nil` and `json.null` encode as null. Use `json.null` inside a table because
  assigning `nil` removes a key. Decoding null always returns `json.null`.
- Integer keys from 1 form arrays, in which a few holes become null. String keys form objects. A table with both, or a
  list that is mostly holes, is an object with its numbers as text. Empty tables encode as objects unless originally
  decoded as arrays. Use `json.decode('[]')` to create an empty array. Encoding uses raw entries and
  rejects cycles, functions and other unsupported values. `{ indent = true }` as a second argument spreads the text over lines.
- Each call allows at most 4 MiB of JSON text (including escapes), 32 levels
  of containers and 262,144 entries in total across nested arrays and objects, and no more than the resource's
  [memory limit](#sandbox-and-budgets) has room for. Repeated references count each time. Pass encoded text between
  resources to retain nulls and empty array shape.

## HTTP

Server scripts call web services with `PerformHttpRequest` (and SixM's `PerformHttpRequestAwait`)
and serve requests with `SetHttpHandler`, in Lua and JavaScript. Requests go through an operator
allowlist (`sixm_httpAllowedHosts`) and refuse private and loopback addresses unless
`sixm_httpAllowPrivate` is set; handlers are served on the local-only health port when
`http_handlers = true`. See [HTTP for server scripts](http.md).

## Resource KVP

Each resource has its own key-value store on disk, kept across resource restarts and server
restarts, as FiveM's resource KVP natives describe. The server keeps it in `sixm-kvp/` in its
working folder, one file per resource. Back that folder up with the server's data.

```lua
local visits = GetResourceKvpInt('visits') + 1   -- 0 when the key is missing
SetResourceKvpInt('visits', visits)
SetResourceKvp('motd', 'Welcome back')
print(GetResourceKvpString('motd'), GetResourceKvpFloat('ratio')) -- 'Welcome back', 0.0

local h = StartFindKvp('player:')
repeat
    local key = FindKvp(h)
    if key then print(key, GetResourceKvpString(key)) end
until not key
EndFindKvp(h)
```

- **Isolation.** A resource only sees its own keys. A find handle from another resource
  finds nothing.
- **Types.** Strings, 32-bit ints and 32-bit floats, as the natives take them. An int past
  32 bits wraps, and a float is stored at float precision. A missing key, or a key holding
  another type, reads as `nil`, `0` or `0.0`. `SetResourceKvp` also takes a number, stored as
  its text.
- **Writes.** `SetResourceKvp*` and `DeleteResourceKvp` return once the change is on disk.
  The `NoSync` forms change the value at once and write it with the next flush:
  `FlushResourceKvp`, the next plain write, about once a second, the resource stopping, or
  the server shutting down. If the server process dies before then, those changes are lost,
  as FiveM's docs warn.
- **Crash safety.** A write is one checksummed record appended to the resource's file. If the
  server dies mid-write, the next start drops the unfinished record, logs it, and keeps every
  value before it. The file is compacted by writing a new copy and renaming it over the old
  one, so a crash leaves either the old or the new file.
- **Finds.** `StartFindKvp(prefix)` returns a handle, or -1 when the resource already has 64
  open. `FindKvp` returns keys with that prefix in byte order, then `nil`. Keys deleted during
  the walk are skipped. Close handles with `EndFindKvp`; stopping the resource closes them all.
- **Limits per resource.** Keys up to 1 KiB, values up to 1 MiB, 16 MiB of keys and values
  in all, and 100,000 keys. A write past a limit, or one the disk refuses, is a Lua error that
  `pcall` can catch, and it changes nothing.
- **On the client.** Client scripts have the same functions, for settings such as a HUD's position. The store is on the
  player's PC, in `%APPDATA%\SixM\kvp`, with a folder per server (named after the server's key, so a server that moves
  keeps it and another server can't read it) and a file per resource. Limits are lower: values up to 256 KiB, 1 MiB and
  10,000 keys per resource, 16 MiB per server. Writes there don't wait for the disk, except when a file is tidied up
  after growing by about 256 KiB, so a PC that loses power can lose the newest. The player can edit or delete the files: never trust them on the server.
- **Not yet.** `GetExternalKvp*`. Two server processes must not share one `sixm-kvp` folder.

## Vectors

`vector2`, `vector3`, `vector4` and `quat` work as FiveM's
[Lua manual](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/functions/) describes:

```lua
local shop = vector4(-12.0, 45.0, 30.0, 90.0)
if #(GetEntityCoords(ped) - shop.xyz) < 2.0 then ... end      -- #v is the length, so this is the distance
local car = CreateVehicle(model, shop.xyz, shop.w, true, false) -- a vector stands for its numbers
local x, y, z = table.unpack(shop.xyz)
local ahead = quat(shop.w, vector3(0.0, 0.0, 1.0)) * vector3(0.0, 5.0, 0.0) -- 5 m in front
```

- **Parts.** `.x .y .z .w`, `v[1]` to `v[4]`, and any two to four letters together (`.xy`, `.zyx`). A constructor takes
  numbers and vectors: `vector4(coords, heading)`. `vector(...)` picks the size by the count, and `vector1(x)` is a number.
  `quat` takes `w, x, y, z`, degrees and an axis, or two directions to turn the first into the second. `q.angle` (degrees)
  and `q.axis` read it back.
- **Arithmetic.** `+ - * / // %` with a vector of the same size or a number, unary `-`, `==`, `tostring`, `dot`, `cross`,
  `norm`, `inv(q)` and `slerp(a, b, t)`. `quat * quat` joins two rotations, and `quat * vector3` turns the vector. `type(v)` is `'vector3'`.
- **They stay vectors** in events (local and network), exports and state bags. C# has `Vector2`, `Vector3`, `Vector4` and
  `Quaternion`. JavaScript has arrays, as on FiveM (`const [x, y, z] = coords`), on which `coords.x` works too. An array a
  script made itself is a plain list for Lua. One that came from the game or another resource is still a vector when
  passed on.
- **Differences from FiveM.** Vectors are tables underneath, so two equal vectors are different table keys, and
  assigning `v.x = 1.0` changes the vector for everyone who holds it. `json.encode` gives an object with `x`, `y` and `z`.
- `vector_length(v)`, from before `#v` was the length, gives the same as `#v`.

## FiveM's additions to Lua

FiveM's Lua takes some spellings plain Lua 5.4 refuses. SixM rewrites them before it loads a script (and in `load`), so
line numbers stay the same:

| Spelling | Means |
| --- | --- |
| `` `adder` `` | `joaat('adder')`, the same number as `GetHashKey('adder')` |
| `n += 1` (also `-=`, `*=`, `/=`, `<<=`, `>>=`, `&=`, `\|=`, `^=`) | `n = n + 1`; what is in front of it is worked out once |
| `player?.job?.name`, `list?[1]`, `obj?:method()` | nil if the part before `?` is nil |
| `local x, y in coords` | `local x, y = coords.x, coords.y` |
| `{ .open }` | `{ open = true }` |
| `/* ... */` | a comment |

`table.clone(t)` copies a table (not the tables in it), `table.wipe(t)` empties it, and `table.type(t)` says `array`, `hash`,
`mixed` or `empty`. `debug` has `getinfo` and `traceback` only.

**Scripts of other resources.** A script line may name another resource's file: `shared_script '@my_lib/init.lua'`. It runs
among this resource's scripts, with this resource's globals. The other resource must be there, and becomes a dependency.

## Values between resources

Every resource has its own Lua state, so event arguments, export arguments and export
results passed to another resource are copied: nil, booleans, numbers, strings, [vectors](#vectors) and tables of
those, up to 32 levels deep and 65,536 entries. A table inside itself is left out of the copy
(every Lua class holds itself, as `Class.__index`). A change to a copy does not change the
original. Handlers in the same resource get the original values, functions included.

| | Local events | Exports | Network events | State bags | KVP, JSON |
| --- | --- | --- | --- | --- | --- |
| Tables, objects, lists | yes | yes | yes | yes | as JSON text |
| Vectors | yes | yes | yes | yes | no |
| Functions | yes | yes | yes | no | no |

**Function references.** A function in the arguments or results of an export, or in the arguments of a local event
(`TriggerEvent`, `emit`), crosses as a reference, between Lua, JavaScript and C# in any direction. The receiver gets a
function that runs the original in its own resource, with copied arguments and results, in which functions cross the
same way. This is how shared objects and callbacks work:

```lua
-- bank/server.lua
exports('getPlayer', function(id)
    return { addMoney = function(amount) balance[id] = (balance[id] or 0) + amount end }
end)
AddEventHandler('bank:getShared', function(cb) cb({ version = 2 }) end)

-- shop/server.lua
exports.bank:getPlayer(source).addMoney(50)
TriggerEvent('bank:getShared', function(shared) print(shared.version) end)
```

- A reference passed on to a third resource, or back to its owner, still names the first function.
- It stops working when its resource stops or restarts. Calling it then is an error that names the resource.
- The owner keeps a function until every copy of its reference is collected. Past 4,096 in one resource, the oldest go.
- A call runs like an export: at once. **If the function waits** (`Wait`, `Citizen.Await`, a pending promise), the
  calling thread waits with it and then gets its results or its error. In JavaScript the caller gets a promise, in C# a
  `Task<object>`. A caller that can't wait, such as a `table.sort` comparison, gets an error from an export and nothing from a
  function. A C# export must still return a value rather than an unfinished `Task`.
- In state bags and KVP, a function is an error in the calling script. Coroutines and userdata can't cross at all.

**Functions in network events** (protocol 33). `TriggerServerEvent('shop:buy', 'bread', function(ok) ... end)` works: the
server's handler gets a function that runs the player's one over the network, and the other way round. In Lua, JavaScript
and C#, and at any depth in a table.

- **Calling it** gives a promise, since the answer takes a round trip: `Citizen.Await(cb(true))` in Lua, `await cb(true)` in
  JavaScript, `await cb(true)` on a `Task<object>` in C#. Ignore it if you don't need the answer. Only the function's first
  result comes back. If it fails or its owner has gone, the promise is rejected. Players are only told that the function failed on the
  server; the server's log has the reason.
- **It belongs to who got it.** Only the player an event went to can call the functions in it, and only while the resource
  that made them runs. A made-up or borrowed reference is refused and logged. It can't be sent on over the network; wrap it in
  a function of your own.
- **On the server, never trust it.** A player's function returns whatever that player likes, or never answers. Check
  `source` and the values as in any event, and don't hold something important open while awaiting a player. A player's calls count
  against their event budget, and one over it is lost: its promise never ends. Answers the server asked for don't.
- **Limits.** 256 functions in one event; 1,024 of a player's held at once by the server; 1,024 of the server's kept for a player, where
  the oldest go first (a game keeps 4,096 for the server); 256 calls of a resource waiting for one player.
  A resource keeps up to 16,384 for all players together, apart
  from the 4,096 for other resources. Functions nobody holds any more are let go within seconds, and all of a player's when they leave.

**Exports from the manifest.** `export 'getMoney'` (client) and `server_export 'getMoney'` in `fxmanifest.lua` offer the
global function of that name, as in FiveM's older resources. An `exports('getMoney', fn)` in a script wins.

**`TriggerEvent`** returns `true` if a handler called `CancelEvent` (a SixM addition; FiveM's returns
nothing). `WasEventCanceled()` still reports the event that is running.

## Sandbox and budgets

- **Libraries.** `coroutine`, `table`, `string`, `utf8`, `math` and part of `os` (`time`,
  `clock`, `date`, `difftime`). Server scripts also have `io` and more of `os`, for
  [files in their resource's folder](files.md). `debug` has `getinfo` (without functions) and `traceback`. There is no
  `package`/`require`, `dofile`,
  `loadfile`, `collectgarbage` or `string.dump`, and no way to run programs.
  `load` only takes text, never precompiled bytecode.
- **Memory.** Each resource may hold 64 MiB. Past that, allocation fails with a Lua memory
  error in that resource only (it can catch it with `pcall`).
- **Time.** A thread may run 250 ms before it must `Wait`; a handler, command or export call
  the same. A script file may run 2 s while the resource starts. Past the budget the code is
  stopped: first with an error it can see, then, if it keeps going (for example by catching
  the error with `pcall` in a loop), the thread is suspended and ended. The log says
  `script ran past its time budget`. The resource keeps running.
  The budget is checked between Lua instructions and, because Lua's own pattern matching runs
  in C where that check can't reach, `string.find`, `string.match`, `string.gmatch` and
  `string.gsub` are SixM's own implementation of Lua 5.4 patterns that checks it too. A
  pattern with many repeats, such as `string.find(string.rep('a', 3000), string.rep('a*', 6) .. 'b')`,
  ends with the budget error instead of blocking the server. They behave like Lua's,
  error messages included (a test compares them on 30,000 random cases). Other library calls
  are linear or bounded by the memory limit; sorting a very large table without a comparator
  is the slowest left. Still, don't use player text as a pattern: pass `true` as `find`'s
  plain argument.
- **Finalizers.** `__gc` metamethods never run: Lua can't interrupt them, so an endless one would hang the server.
- **Threads.** A resource may have 10,000 threads and timeouts waiting.
- **Nesting.** Calls between resources (events and exports) may nest 32 deep.

The limits are `sixm_lua::Limits`; the server uses the defaults above. An operator can change the memory limit per
resource, and a resource that stays over its time or memory budget is warned about and then stopped: see
[resource-limits.md](resource-limits.md).

### Atomic own-resource batches (SixM extension)

Server Lua and JavaScript on Unix can commit up to 16 distinct string sets or
deletes together, for example when a resource writes points and a receipt.
`SixMCommitResourceKvpBatch({ {'points', '40'}, {'receipt:1', 'applied'}, {'draft', false} })`
in Lua (use arrays in JavaScript) returns `true` after the replacement or
throws an error. `false` deletes; this is not a FiveM native and does not
accept numeric keys or values. JavaScript arrays must have their own dense
numbered slots at both levels; non-index metadata, including symbols, is not
part of the batch. Other resources cannot access the batch or its keys.

First open your resource's store through a normal KVP call (a read is enough);
there must not be buffered `NoSync` changes. Flush such changes using the
ordinary API first. A batch takes up to 16 KiB of keys and values, and requires
both the open store and replacement image to be at most 256 KiB. Ordinary
per-key, per-value and store limits still apply. Use ordinary KVP for stores
outside these bounds.

Use one server per operator-controlled KVP folder. Do not edit or rename active
KVP files or the directory from another process; metadata checks are not locks.
An existing file must already
be an owner-private, single-link regular file with Unix mode `0600`; files
created using a shared default umask (often `0644`) are refused and left alone.
An empty opened store can start with a batch, which creates a private file.
Existing storage is not migrated or repermissioned. The unchanged V1 format is
readable by existing SixM builds and the cold backup checker. A pre-existing
`*.kvp.batch` sidecar is never deleted or overwritten; if an interruption left
one behind, inspect it on a stopped host before clearing it. Do not use the
sidecar as the authoritative store.

The batch syncs a separate image then renames it into place on the same
filesystem; normal errors before replacement leave the original keys intact.
This is not a guarantee for power loss or for filesystems that do not provide
atomic rename. The operation is synchronous, so avoid the gameplay hot path.
Windows and other non-Unix platforms refuse this API; ordinary KVP is unchanged.

## JavaScript

`.js` files in `server_scripts`, `client_scripts` and `shared_scripts` run in JavaScript, the way
FiveM's public [JavaScript manual](https://docs.fivem.net/docs/scripting-manual/runtimes/javascript/)
and its server and client function lists describe it (written from those pages only). The engine is
[QuickJS-ng](https://github.com/quickjs-ng/quickjs) through [rquickjs](https://github.com/DelSkayn/rquickjs),
both MIT, built from source by Cargo, in the crate [`sixm-js`](../../crates/sixm-js). Both the server
and the game client run it; the server sends `.js` client files like Lua ones.

JavaScript and Lua share one registry, so they work together like FiveM's runtimes:

- An event triggered in either language reaches handlers in both. Net events, `source`,
  `CancelEvent` and the start and stop events behave as in Lua.
- Exports call across languages: `exports.race.add(2, 3)` in JavaScript reaches a Lua export, and
  `exports.race:add(2, 3)` in Lua reaches a JavaScript one. A Lua export with several results returns
  an array to JavaScript.
- One resource may mix `.lua` and `.js` files; they run in manifest order, each language in its own
  context, sharing the resource's exports and handlers (not globals).
- Natives are the resource's own Lua-side natives, forwarded: `GetPlayerName`, `TriggerClientEvent`,
  `SetResourceKvp`, `CreateVehicle`, `PlayerPedId` and every other function listed on this page
  behave the same from JavaScript. Vectors come back as arrays (`[x, y, z]`), as in FiveM, and `.x`, `.y` and `.z` work on them.

```js
// resources/race/server.js
let laps = 0;
onNet('race:lap', (time) => {
    laps++;
    console.log(`lap by ${GetPlayerName(source)} in ${time}`);
    emitNet('race:laps', -1, laps);
});
exports('laps', () => laps);
RegisterCommand('resetlaps', () => { laps = 0; }, true);
setTick(async () => {
    GlobalState.laps = laps;
    await Wait(1000);
});
```

The JavaScript API: `on`/`addEventListener`/`AddEventHandler`, `removeEventListener`, `onNet`/
`addNetEventListener`, `RegisterNetEvent`/`RegisterServerEvent`, `emit`/`TriggerEvent`, `emitNet`
(server: `emitNet(name, target, ...args)` with `-1` for everyone; client: `emitNet(name, ...args)`),
`exports`, `setTick`/`clearTick`, `setTimeout`, `setInterval`, `setImmediate` and their `clear*`,
`RegisterCommand`, `GlobalState`, `Player(id).state`, `Entity(handle).state`, `LocalPlayer.state` (client),
`AddStateBagChangeHandler`, `getPlayers()` (server), `console.*`, `source` and `global`. SixM adds
`Wait(ms)`/`Delay(ms)`, a promise for `await`. A `setTick` that returns a promise isn't run again
until the promise settles.

**TypeScript.** [`crates/sixm-js/types`](../../crates/sixm-js/types) has `server.d.ts` and
`client.d.ts` (each pulls in `shared.d.ts`). Compile with `tsc` to a `.js` file and list that in the
manifest. Extend the `CitizenExports` interface to type other resources' exports. A test fails when
a native reaches JavaScript without a declaration.

**Values.** Everything that crosses a resource, a language, a native or the network is copied:
`null`/`undefined` (nil), booleans, numbers (whole numbers below 2^53 become integers), strings,
arrays (Lua tables keyed 1..n, and empty tables, come back as arrays) and plain objects (string
keys), 32 levels and 65,536 entries at most. Functions cross in exports and `emit` as
[references](#values-between-resources). Promises, symbols and BigInts can't cross.
An export may return a promise: the caller in Lua waits for it, and one in JavaScript or C# awaits it.

**Modules and packages.** Server scripts have `require`, for the resource's own files, JSON, packages in its `node_modules`, and
SixM's versions of Node.js's `fs`, `path`, `events`, `crypto`, `http` and others: see [nodejs.md](nodejs.md).

**Sandbox and budgets.** Each resource gets its own QuickJS runtime. A client script has no `require`, files, network or
timers outside the API. A server script has files and HTTP only as [nodejs.md](nodejs.md) says, and no programs, sockets or native add-ons. Its JavaScript heap may hold 64 MiB (counted
apart from its Lua side); past that the running code fails with `out of memory` in the log. Each
entry (a file, a timer, a tick, a handler, an export call, and the promise reactions it queues) may
run 250 ms (a file 2 s). Past that QuickJS stops the code with an error `try`/`catch` can't catch,
the log says `script ran past its time budget`, and the resource keeps running. 10,000 timers at
most, 512 KiB of stack, calls between resources 32 deep. Stopping the resource frees its runtime and
everything in it.

**Not yet.** ES modules, the Node.js modules [nodejs.md](nodejs.md#built-in-modules) names as missing, FiveM's `yarn` resource, raw event listeners (`addRawEventListener` throws), `Citizen.invokeNative` and natives that only exist in FiveM's JavaScript
runtime. Not verified in game yet.

## C#

`.net.dll` files in `server_scripts` run in C# (.NET 10), the way FiveM's public
[C# manual](https://docs.fivem.net/docs/scripting-manual/runtimes/csharp/) and its
[event pages](https://docs.fivem.net/docs/scripting-manual/working-with-events/listening-for-events/)
describe it (written from those pages only). A resource references `SixM.Core.dll`, whose namespaces
are FiveM's: `CitizenFX.Core` (`BaseScript`, `Player`, `Debug`, `Vector3`, the attributes) and
`CitizenFX.Core.Native` (`API`). The server side lives in [`sixm-dotnet`](../../crates/sixm-dotnet),
the managed side in [`dotnet/`](../../dotnet). Only the .NET runtime's own libraries are used (MIT).

C# runs on the **server only**. A `client_scripts` or `shared_scripts` `.net.dll` is a manifest
error: a server could send players any .NET code, and SixM has no client-side sandbox for it yet.

```csharp
// resources/race/src/Server.cs, built into resources/race/Race.net.dll
using System;
using System.Collections.Generic;
using System.Threading.Tasks;
using CitizenFX.Core;
using CitizenFX.Core.Native;

public class Race : BaseScript
{
    private int _laps;

    public Race()
    {
        EventHandlers["race:lap"] += new Action<Player, double>(([FromSource] player, time) =>
        {
            _laps++;
            Debug.WriteLine($"lap by {player.Name} in {time}");
            TriggerClientEvent("race:laps", _laps);
        });
        Exports.Add("laps", new Func<int>(() => _laps));
        API.RegisterCommand("resetlaps", new Action<int, List<object>, string>((src, args, raw) => _laps = 0), true);
    }

    [Tick]
    private async Task Publish()
    {
        GlobalState["laps"] = _laps;
        await Delay(1000);
    }
}
```

```lua
-- resources/race/fxmanifest.lua
fx_version 'cerulean'
game 'gta6'
server_script 'Race.net.dll'
```

Build with the .NET 10 SDK: a class library targeting `net10.0` with a reference to `SixM.Core.dll`
(from the server's `dotnet/` folder) and `<AssemblyName>Race.net</AssemblyName>`. Other assemblies it
uses go beside it in the resource; SixM loads `Name.dll` from the folder of the `.net.dll` that needs
it. [`tests/dotnet/Fixture`](../../crates/sixm-lua/tests/dotnet/Fixture) is a working project.

**The API.** `BaseScript` subclasses are made when the assembly loads. They have `EventHandlers`
(`EventHandlers["name"] += new Action<...>(...)`, `-=` to remove), `Exports` (`Exports.Add(name, fn)`;
`Exports["other"].name(args)` calls any resource's export, Lua, JavaScript or C#), `Players`, the
`Tick` event, `Delay(ms)`, `TriggerEvent`, `TriggerClientEvent(name, args)` (everyone) and
`TriggerClientEvent(player, name, args)`, `TriggerLatentClientEvent` in both forms with the bytes per
second after the name, `GlobalState`, `RegisterScript` and `UnregisterScript`.
Attributes: `[EventHandler("name")]`, `[Tick]`, `[Command("name", Restricted = true)]`,
`[FromSource]` on a parameter (a `Player`, or the server ID as `int` or `string`), and SixM's
`[Export("name")]`. `Player` has `Handle`, `Name`, `Identifiers` (`player.Identifiers["license"]`),
`State`, `Character`, `Drop(reason)` and `TriggerEvent(name, args)`. `Entity.FromHandle(handle)` and
`Entity.FromNetworkId(id)` give an entity with `State`, `Position`, `Heading`, `Model`, `NetworkId`, `Exists()` and
`Delete()`. `Debug.WriteLine` and
`Console.WriteLine` go to the server log. `playerConnecting` handlers get `(string name, dynamic
setKickReason, dynamic deferrals)` with `defer`, `update`, `done` and `handover`, as in Lua.

As on FiveM, C# event handlers also accept the event from players' clients without
`RegisterNetEvent`, so check what clients send. `[EventHandler("name", Net = false)]` keeps an event
local to the server.

**Natives.** `CitizenFX.Core.Native.API` has a typed method for every server native on this page,
generated from the [JavaScript typings](#javascript) (a test fails when it falls behind), so all three
languages offer the same natives. `Native.Call("Name", args)` reaches any native by name. Numbers go
in as given (`int` stays a whole number); results are typed from the typings (whole numbers `int`,
headings `float`, vectors `Vector3`).

**Values.** As for JavaScript: null, booleans, numbers, strings (`byte[]` for bytes), lists and
arrays, dictionaries, `Vector2`, `Vector3`, `Vector4` and `Quaternion` (Lua's [vectors](#vectors)), `Player` (its server ID) and plain or
anonymous objects (their public properties) cross; 32 levels and 65,536 entries at most. Tables come
back as `List<object>` when keyed 1..n (and when empty) and otherwise as `ExpandoObject`, so `dynamic`
reads their fields. Handler arguments convert to the parameter types. Delegates cross in exports and `TriggerEvent` as
[references](#values-between-resources). Another resource's function arrives as a `CallbackDelegate`
(`dynamic cb; cb("text", 5)`), or as the `Action` or `Func` type the parameter names. A `Task` can't cross:
an export must return a value (a finished `Task<T>` gives its result). A call whose answer takes time, to another resource's
waiting export or to a player's function, returns a `Task<object>` to await.

**Isolation and budgets.** .NET can't stop a runaway thread inside a process, so each C# resource
runs in its own .NET process (`dotnet SixM.DotNetHost.dll`) that talks to the server over pipes. Code
runs only while the server waits for it, on the process's one script thread: awaits continue there,
and SixM APIs used from other threads throw. Each entry (loading the assembly, a handler, an export,
a tick and the continuations it queues) may run 250 ms (loading, and the first run of each handler, which .NET
compiles then, 2 s). Past that the server ends the
process: the log says `C# ran past its time budget`, the resource stays started (its Lua and JavaScript
keep running), and its C# returns on restart. The process's managed heap is capped at the resource
memory limit (64 MiB); past that the code gets `out of memory` in the log. Stopping the resource ends
the process. Server C# is trusted code, as on FiveM: it may use the whole .NET library.

**Running it.** The server needs the [.NET 10 runtime](https://dotnet.microsoft.com/download) and
the `dotnet/` folder of a release beside the server executable. `SIXM_DOTNET` overrides the `dotnet`
executable and `SIXM_DOTNET_HOST` the path to `SixM.DotNetHost.dll`. Without them, a C# resource fails
to start with a message saying what is missing; nothing else changes.

**Not yet.** Client and shared C#, `PerformHttpRequest` and
`SetHttpHandler` from C# (use them from Lua or JavaScript), `Function.Call`,
FiveM's client entity classes (`Ped`, `Vehicle`, `World`). Assemblies built against FiveM's own
`CitizenFX.Core` are pointed at SixM.Core, which works only where the members they use match:
rebuild against SixM.Core. Not verified in game yet.

## Editor typings

Editors complete and check SixM's functions from its typings. Release archives have them in `server/types/`:

| Language | In a release | In the repository | Use |
| --- | --- | --- | --- |
| Lua | `types/lua` | [`crates/sixm-lua-core/types`](../../crates/sixm-lua-core/types) | [Lua Language Server](https://luals.github.io) and other editors that read its annotations |
| JavaScript, TypeScript | `types/js` | [`crates/sixm-js/types`](../../crates/sixm-js/types) | See [JavaScript](#javascript) |
| C# (server) | `dotnet/SixM.Core.dll` and its `.xml` | [`dotnet/SixM.Core`](../../dotnet/SixM.Core) | Reference the assembly; see [C#](#c) |

For Lua, put a `.luarc.json` in your resources folder:

```json
{
  "runtime.version": "Lua 5.4",
  "workspace.library": ["<server folder>/types/lua"],
  "workspace.ignoreDir": ["fxmanifest.lua"]
}
```

`server.lua` and `client.lua` each go with `shared.lua`. The editor doesn't know which side a script runs on, so it also offers
the other side's functions. List two of the three files instead of the folder for one side only. That also
stops false warnings where the sides differ. The typings list a `vector3` in place of `x, y, z` for the client's functions only, though the server's take it too.

The typings cover what SixM's scripts can call, and tests compare them with the running script engines. They leave out
GTA VI natives SixM doesn't offer. The [natives parity list](natives.md) shows those, and what FiveM has that SixM lacks.

A change that adds a native adds it to the JavaScript typings, then rewrites the generated files with
`SIXM_UPDATE_GENERATED=1 cargo test -p sixm-natives -p sixm-dotnet --test generated --test api`.

## Running a FiveM resource

Change `game 'gta5'` to `game 'gta6'` in its manifest. SixM refuses `gta5` on purpose, because a resource made for that
game may use models, places and natives GTA VI doesn't have. Scripts that keep to events, exports, state bags, KVP,
commands, threads, vectors and the natives in the [parity list](natives.md) need no other change. A test plays a
[shop, a garage and a delivery job](../../server/tests/session/fivem_style) in that style, written for SixM, in Lua,
JavaScript and C#.

Check the model names and coordinates, and the libraries the resource loads.

**Frameworks.** On 2026-12-27 the cores of QBCore (`qb-core` 1.3.0) and ESX (`es_extended` 1.16.3 with `esx_lib`) were run on a
SixM server with a [MariaDB database](database.md) and the bot as their player: it logged in, its money and job changed, the
server restarted, and both were still there ([what was run](evidence/2026-12-27-database.md), and
[before that without a database](evidence/2026-12-27-frameworks.md)). Their manifests were changed to `gta6`. Not verified in game.
SixM ships none of their code; get them from their own projects, under their licences.

| | QBCore | ESX |
| --- | --- | --- |
| Works | Login, money, jobs, metadata, callbacks both ways, usable items, buckets, saving when a player leaves | Login, accounts, jobs, items, callbacks both ways, usable items, notifications' events, saving when a player leaves; `esx_notify`, `esx_textui`, `esx_context`, the menus and `esx_identity` start |
| Needs from SixM | The stock resource [`oxmysql`](database.md) in place of the original, and `qbcore.sql` loaded | The same with ESX's `legacy.sql`, and the stock resource [`skinchanger`](stock-resources.md#skinchanger) in place of ESX's, without which a login waits forever for GTA V's characters. `esx_multicharacter` wasn't tried |
| Needs GTA V content | Vehicle, weapon, gang and job lists with models and places of Los Santos | The same, and `esx_skin`, which dresses GTA V's freemode characters |
| Missing in the game client | Vehicle colours, mods, plates, fuel and damage, street names, camera position, shape tests | The same, and radio, HUD sizes, Discord status, the pause menu and parachute state (these do nothing or say no) |


## Not supported yet

- JavaScript's and C#'s own gaps are listed in [their](#javascript) [sections](#c).
- Client natives beyond the [game control groups](#game-control-on-the-client), handles for other
  players' peds and the game's own entities. Browser UI (`ui_page`, `SendNUIMessage`, NUI callbacks and focus) and pages on screens in the world (`CreateDui`) are in [nui.md](nui.md).
  GPS routes to blips and large message screens.
- Server game natives beyond the entity, player and routing functions above (time, weather), and `GetPlayerPing`.
- `Citizen.InvokeNative`, and natives SixM has no function for.

## Testing

`cargo test -p sixm-lua --test fivem_style` checks vectors, functions and state tables as FiveM scripts use them, across
languages, and `cargo test -p revived-server --test session fivem` plays a shop, a garage and a job over the encoded wire at
20% loss with reordering. `cargo test -p sixm-lua-core` checks the Lua pattern matcher against Lua's own.
`cargo test -p sixm-lua` starts resources through the real resource manager: the example
resource (threads, timeouts, events, exports, commands, convars, state bags), error
isolation, restart cleanup, runaway loops (also inside `pcall` and coroutines), the memory
limit, the sandbox, copied values and nesting. Its `kvp` tests cover resource KVP: types and
defaults, isolation between resources, values kept across resource and server restarts,
`NoSync` flushing, finds, limits, and a torn write; the store's unit tests cut a log at every
byte to check that no whole record is lost. `cargo test -p revived-server --test session scripting`
links a resource to a server with a connected client: state bag writes, change handlers,
joins and chat commands with ACE checks. `cargo test -p revived-server --test session script_world`
covers entity lifetimes, moves seen by players, bucket moves of players and entities, lockdown
and cleanup when a resource stops. `cargo test -p sixm-lua-client` runs client scripts
against the mock game: game functions, vectors, players, commands, both directions of network
events, state bag rules, the sandbox and budgets, stops and new sessions.
`cargo test -p revived-server --test session client_scripts` sends a resource from a server's
folder to a client over the encoded wire with 20% loss and reordering, runs its client side against
the mock game and checks it talks to its server side; restarts, stops, rejoins with the cache
folder, a 300 KiB file and refused wants too. `cargo test -p revived --lib` checks the game client's
link to the runtime. `cargo test -p sixm-lua --test js` runs JavaScript resources beside Lua ones:
Lua-to-JavaScript and back exports and events, mixed resources, error isolation, runaway code (also
inside `try`/`catch` and regular expressions), memory, restarts, the sandbox, natives and the
typings. `cargo test -p sixm-lua --test node` covers `require`, packages, the Node.js modules and ways out of the folder, and
`--test files` the same for Lua. `cargo test -p sixm-lua-client` and the session test
`javascript_client_and_server_scripts_talk_over_the_wire` do the same for client scripts. These are
bot-free unit and session tests on one machine, not verified play.

### Server-received position observations

`GetPlayerPositionObservation(id)` is a server-script snapshot in Lua and JavaScript. It returns
nil/no object when there is no host observation for that player. Otherwise `bucket` and an opaque
string `epoch` identify the current observation interval. `position` is a three-element XYZ
sequence and `ageUs` is microseconds since the server received it, as of the latest script-pump
tick. Both sample fields are absent before a position is accepted in that interval. A real sample
at the origin is not missing. The snapshot does not replace `GetEntityCoords`.

A new connection, a transport restart, or each actual routing-bucket transition starts a new
interval, including moving away and back between polls. A position received before the transition is not
carried into the new interval. An in-flight or later client report accepted after the transition
can become its first sample; epochs do not track when the sender measured the position.
Consumers should use a bounded maximum age, discard crossing
history on a gap or epoch change, and never use these values to claim a verified physical position.
The timestamp is the server's receipt time for a client-reported state, not the sender's
measurement time. Host callbacks outside the script pump can observe the previous tick's snapshot.

Accepted position observations also include `receiptSeq`, an ordinal within the epoch, and
`receivedAtUs`, the monotonic server receipt timestamp. An ordinal identifies a report even if
two accepted reports share a receipt timestamp. The sample metadata is absent without a sample.

The optional server-side race helper `startObservedBucketRound(route, capacity, bucket)` captures
a starting grid from the current snapshot. An operator resource must call `tick()` explicitly;
nothing runs, sends messages, or registers a network event by default. The helper caps routes at
128 checkpoints and rejects receipt ages or gaps over 250 ms. It consumes each report once and
requires consecutive receipts for an outside-to-inside observation. A skipped receipt resets
crossing history, so slow polling can miss a crossing. `standings()` reflects the last poll;
`reset()` retires the grid, and a new call starts another round. A changed epoch or bucket
retires its admission. This scores server-received positions in the fixture, not cheat-proof
physical crossings or native gameplay.
