# Population and traffic control

SixM v0.2, no protocol change. Server scripts can turn a routing bucket's NPCs and traffic off and
cancel ambient spawns. Client scripts can thin the game's own population, turn scenario types off
and clear an area. Behaviour follows FiveM's public documentation
(`SetRoutingBucketPopulationEnabled`, `entityCreating`, `GetEntityPopulationType` and the client
density, scenario and clear-area natives), adapted to how SixM syncs ambient population (one
player's game hosts an area, see [scoped-sync.md](scoped-sync.md) and `server/src/ambient.rs`).

**Not verified in game.** The server side and the script side are covered by tests with bots and
the mock game. What the game client does with them is checked against build 1.0.2.1 by reading only.
The in-game checks below wait until a PC with the game is available again; see
[what to check in game](#what-to-check-in-game).

## Per-bucket population (server)

```lua
SetRoutingBucketPopulationEnabled(3, false) -- no NPCs or traffic for anyone in bucket 3
SetRoutingBucketPopulationEnabled(3, true)  -- back to normal
```

- Off: every player in the bucket, and every player who joins it or is moved into it, is told so.
  The player's game stops making NPCs and traffic and clears its own near the player. This uses the
  same path as a player following another player's area. The bucket's ambient sync drops what it held
  and takes no reports. Who hosts where stays recorded, so turning it on again resumes at once.
- On: every player in the bucket hears its real ambient source again. With `ambient = false` that
  means "no host", so each game runs its own population.
- Other buckets are untouched. A player moved out of a bucket hears "no host" first, then the new
  bucket's source or its "population off".
- The client is told with the `AmbientHost` event and the reserved id `255`
  (`AMBIENT_POPULATION_OFF`), which no player can have. Older clients treat it as "another player
  hosts" and suppress their own population too, so this needs no protocol version.
  The client honours it even with ambient sync off on that client.

The server log shows `routing bucket N: population off by a script`.

## Cancelling ambient spawns (server)

While any resource has an `entityCreating` handler, each NPC or car a host's game reports for the
first time waits for the handlers before the server relays it. That takes one server pass.

```lua
AddEventHandler('entityCreating', function(handle)
    if GetEntityPopulationType(handle) == 5 and GetEntityModel(handle) == GetHashKey('a_m_y_example') then
        CancelEvent()
    end
end)
```

- In the handler, `GetEntityModel`, `GetEntityCoords`, `GetEntityHeading`, `GetEntityType`,
  `GetEntityRoutingBucket`, `GetEntityPopulationType`, `NetworkGetEntityOwner` (the host) and
  `DoesEntityExist` read the entity. The handle lasts only while the handlers run, because ambient
  entities belong to the host's game, not to the server. `DeleteEntity` on it logs that
  `CancelEvent` is the way.
- `GetEntityPopulationType` uses FiveM's numbers: 2 parked car, 4 NPC at a scenario, 5 ambient.
  Script entities are 7. Players' peds and unknown handles are 0.
- Cancelled: the entity is never relayed, later reports of it are dropped, and its host's game is
  asked to delete it. The server sends the reserved network event
  `__sixm_internal:ambientRemove(kind, key)`. Clients act on it before scripts and no resource can
  register it. An older client ignores it, so the entity stays on the host's screen only.
- Let through: relayed from then on, without asking again. A key that comes back with another
  model is a new entity and is asked about again. A verdict is forgotten 10 s after the entity stops
  being reported.
- The first handler being added does not ask about what areas already hold. Removing the last
  handler lets everything waiting through.

Counters: `held`, `blocked`, `allowed_new`, `canceled_new`, `creating_full` and `population_off`
in the server's ambient stats (`Server::ambient_stats`).

## Density, scenarios and clearing (client)

| Group | Natives |
| --- | --- |
| Density (one frame) | `SetPedDensityMultiplierThisFrame`, `SetScenarioPedDensityMultiplierThisFrame` (the lower of its two), `SetVehicleDensityMultiplierThisFrame` (traffic and parked), `SetRandomVehicleDensityMultiplierThisFrame`, `SetParkedVehicleDensityMultiplierThisFrame` |
| Scenarios | `SetScenarioTypeEnabled`, `IsScenarioTypeEnabled`, `ResetScenarioTypesEnabled`; `SetScenarioGroupEnabled` is off on this build and `IsScenarioGroupEnabled` is always true |
| Clearing | `ClearArea`, `ClearAreaOfEverything`, `ClearAreaOfPeds`, `ClearAreaOfVehicles` |

What differs from FiveM, and why:

- **Removal, not spawn rates.** On build 1.0.2.1 the game resets the per-frame density multipliers
  every frame before SixM's tick can set them ([native handlers](../research/native-handlers.md),
  section 3). So SixM keeps the share `m` of the game's own NPCs (or cars) within 150 m and removes
  the rest, a few every half second. A stable hash of each entity's id picks which ones stay, so a
  lower value removes a subset of what a higher one keeps. Traffic at 0 also turns the game's road
  population off (`DISABLE_AMBIENT_ROAD_POPULATION`, proven by A-2). The natives are still called in
  case a later build reads them in time. Values above 1 count as 1.
- **One frame.** As in FiveM, a multiplier counts only in the frames a script sets it, so call it in
  every frame (`while true do ... Wait(0) end`). The lowest value any script set in a frame wins.
- **Hosts and followers.** Culling applies while the player's own game makes the population (it hosts
  its area, or nobody does). While it follows another player, that player's density counts. Set
  the same multipliers on every client to thin a whole area.
- **Scenario types** are names (`WORLD_HUMAN_SMOKING` ...) or their `GetHashKey`. NPCs using a turned
  off type are removed. This assumes the game reports the type as that hash, as A109's scenario
  copies already do. Scenario groups aren't mapped for this build.
- **Clearing** removes the game's own NPCs and cars within the radius: never the player, its car,
  other players' bodies or cars, copies of a host's NPCs, script entities or anything a mission owns.
  A copy of a host's NPC is the host's to clear. Objects and the `ignoreCopCars` flag aren't
  supported. Up to 40 entities go per frame and the rest on the next frames.
- **Build checks.** Deletion and the "made by the game's population" test are VIper's, checked when
  SixM installs. Scenario types need two commands found by name hash
  (`IS_PED_ACTIVE_IN_SCENARIO`, `GET_SCENARIO_POINT_TYPE_PED_IS_USING`). Without them the group is
  off and each native logs `... is turned off in this game (reason)` once per resource.

## Copied NPCs at an area hand-off (client)

Turning a bucket's population off or on, or a player taking an area over, changes the area's host.
For 15 s after such a change, a copy of a host's NPC whose outfit the host reports differently is
**replaced, not dressed again**: the copy is removed and made anew from the host's next update,
dressed from the start. Re-dressing copied peds on the same body at an area hand-off crashed the game
in ReVIvedMP, so SixM never does it there (`HANDOFF_REPLACE_MS` and `COPIES_REPLACED` in
`client/src/game/dedicated.rs`; the `outfit_state` test command shows the count as `replaced=`).
Outside that window a changed outfit is still dressed on the same body, as before. Copies a player
takes over as its own NPCs when it becomes the host keep the clothes they have.

Three cases go further (`client/src/game/handoff.rs`, with tests):

- A copy whose body is one of **this game's own NPCs** (claimed when another player took the area over, or
  store staff standing in for the host's, only with `REVIVED_CLAIM_STAFF=1`) keeps its clothes during those 15 s and is never removed for them.
- A **key that comes back for another model** (keys are the low bits of an entity id) starts a new copy, and the
  old ped's outfit is forgotten. Cars already did this; a ped copy was dressed in the other ped's clothes.
- If the area gets a **new host halfway through a game tick**, that tick leaves the copies alone. It used to be able
  to dress the old host's copies in the new host's outfits, since both number their peds the same way.

These were found by reading the code. The crash itself was not reproduced, and the fixes are **not verified
in game**. `outfit_state` shows `kept_ticks=` and `races=`.

## Tests

- `cargo test -p revived-server --test session population::`: bucket isolation (off in one bucket,
  reports in the other still relayed), host handoff while off, moves between buckets,
  `entityCreating` with cancel, population types, the host told to delete, keys reused with another
  model, script errors, and nothing waiting without a handler. These run over the encoded wire with
  bots.
- `cargo test -p sixm-lua-client --test population`: the client natives against the mock game,
  including the lowest-wins and one-frame rules, turned-off groups, the server's removal (never seen
  by scripts) and the same natives from JavaScript.
- `cargo test -p revived --lib population_off`: the client session honours "population off" with
  ambient sync off.
- Live check with the real server and two bots (2026-12-20, Linux): a resource cancelled one
  model of `revived-bot --ambient-host 6 --ambient-models 11,22 --client-scripts on`. The host bot
  logged `ambient vehicle 0x0001 removed by the server's scripts` for keys 1, 3 and 5. Both bots
  logged `the server turned population off in our routing bucket` and their host again when the
  script turned it back on.

## What to check in game

1. `SetRoutingBucketPopulationEnabled(0, false)`: no NPCs or traffic appear near the player, the
   ones nearby go, and the session bar shows "No traffic here". On again: population comes back.
2. A host and a follower, with an `entityCreating` handler cancelling a common NPC model. The
   follower never sees it, and it disappears on the host.
3. `SetPedDensityMultiplierThisFrame(0.3)` each frame: about a third of the walkers stay.
   `SetVehicleDensityMultiplierThisFrame(0.0)`: traffic goes and road population stays off.
4. `SetScenarioTypeEnabled('WORLD_HUMAN_SMOKING', false)`: smokers go. If not, the scenario type
   hash isn't the name's `GetHashKey` on this build.
5. `ClearArea` at the player with 30 m: own NPCs and cars go, the player's car and other players'
   bodies stay.
6. Hand-offs: turn population off and on a few times with a follower near NPCs, and let the host
   leave. The game doesn't crash, and `outfit_state` shows `replaced=` counting up instead of
   `redressed=`.
