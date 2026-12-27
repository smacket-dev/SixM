# Headless checkpoint sample in Lua

**Not a playable race.** To host one, use [street-race](../../docs/sixm/race.md).

This optional, headless resource is a Lua counterpart to the JavaScript
[receipt-based checkpoint example](../../docs/sixm/scripting.md#server-received-position-observations).
Starting it alone does nothing; it registers no client or network events.

To exercise it in a server resource, copy this example and add
`server_script 'driver.lua'` after `server.lua` in its manifest. For example:

```lua
RegisterCommand('race_lua_begin', function(source)
    if source ~= 0 then return end
    local round = StartObservedLuaBucketRound({
        { center = {0, 0, 0}, radius = 10 },
    }, 4, 0)
    CreateThread(function()
        for _ = 1, 30 do
            Wait(50)
            round.tick()
        end
        for _, member in ipairs(round.standings()) do
            print(member.id, member.score, member.finished)
        end
        round.reset()
    end)
end, true)
```

The starting grid is bucket-local. Checkpoints consume only consecutive fresh
server receipts (no more than 250 ms old or apart); a gap resets crossing
continuity and may miss a crossing. A bucket or epoch change retires admission.
Client-reported positions are not verified physical positions.

## Start from a selected map descriptor

The optional [map selector](../map-selection/README.md) can choose a descriptor for
each bucket. With `map-selection`, this game resource, and the descriptor already
started, a trusted server script in this same resource can start a new round from
the chosen route. For example, a manifest-only descriptor can declare:

```lua
fx_version 'cerulean'
game 'gta6'
sixm_map_for 'race'
sixm_race_checkpoint '[0, 0, 0, 1]'
sixm_race_checkpoint '[5, 0, 0, 1]'
```

After selecting that running descriptor for this game resource and bucket using
`map-selection.select`, call:

```lua
local round, reason = StartSelectedObservedLuaRound(4, 2) -- bucket, capacity
-- On success, use round.tick() and round.standings() as in the example above.
```

Each row is a JSON array `[x,y,z,radius]`, not a script. There must be 1–128 rows,
each at most 128 bytes, in checkpoint order. Coordinates must be finite and
between −100,000 and 100,000; radii must be between 0.1 and 10,000. The selected
game must be this resource and have type `race`. An unavailable selector,
missing selection, incompatible game, or invalid route returns `nil, reason`
instead of starting a round. The existing explicitly authored route API is
unchanged.

This reads only the running descriptor's deployed metadata; it does not read
map files, run descriptor scripts, start resources, move players, or load a
native map. A scan-only refresh doesn't change the active metadata. An existing
round keeps its route snapshot when a descriptor is reselected or stopped.
Only an explicit new round can use a new valid selection.

## Opt-in result archive

A trusted server script in this same resource can explicitly record its latest
**fully completed** round for a bucket:

```lua
local ok, reason = round.saveResult('training-loop')
local summary, readReason = GetObservedLuaRaceResult(4)
-- summary: schema, bucket, routeLabel, checkpoints, entrants, finishers
```

Call after the normal `round.tick()` flow has scored every original entrant.
Saving doesn't tick, change standings, or reset the round. An empty, incomplete,
reset, or invalidated round cannot replace a result. A transport epoch or bucket
change invalidates the member even if the round hasn't ticked since that change.
A live round handle saves at most once; a failed save can be retried. Nothing
writes automatically, and there is no client event, console command, or export.

Use a **static, non-personal route label** set in the server script, 1–48 lowercase
ASCII letters, digits, underscores or hyphens. Never derive it from a player name,
ID, chat or other player input. There is one versioned aggregate per bucket; no
player identities, places, receipt timing or raw observations are stored. Readback
returns a fresh summary or `nil, reason` (`not_found`, `invalid_bucket`,
`invalid_record`, `storage_unavailable`). Save failures return `false, reason`
and do not overwrite invalid records; only successful synchronous KVP writes
return `true`. The archive uses the server's existing resource-local KVP, not
the client or an external service. It survives ordinary resource restart with
the same KVP directory. This is not a race history, a recoverable active round,
a power-loss guarantee, or proof of physical movement.

This is not a playable client race. It does not establish native gameplay,
vehicle spawning, HTTP integration, or active-round reload recovery.
