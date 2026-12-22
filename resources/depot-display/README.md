# Depot display: explicit server-side restore

This optional Lua example stores one anonymous mode (`open` or `closed`) and can
recreate one authored `prop_box` display at (0, 0, 10) in bucket 0. Starting the
resource alone does not write, restore or spawn anything. It registers no
commands, network handlers or exports.

A trusted server script **in this same resource** may call:

```lua
local written, why = SaveDepotDisplayMode('open')   -- no display changes
local request, reason = RestoreDepotDisplay()       -- 'pending' is not success
-- On a later tick:
local state, handle, mode = GetDepotDisplayStatus()
-- Only 'ready' reports an accepted live handle and its mode.
```

The synchronous KVP write stores only a version and the approved mode. It takes
no mode from observations or from the live entity's bag. Missing, malformed or
unavailable KVP is handled without creating an entity; malformed records are
not overwritten. Saving a new mode doesn't change a pending or live display.

Poll `GetDepotDisplayStatus()` on later server ticks until it reports `ready`
or `failed`. A status poll assigns the replicated `depot_mode` string once the
entity is live. A local queued write is not confirmation: a later poll requires
the host's accepted bag change and a live matching readback. The request expires
after four seconds of server game time. If the driver stops polling, there is
no background task: the next trusted status/restore call checks expiry and
cleans up only its own provisional handle and listener. A normal resource stop
also performs ordinary cleanup. Another restore before expiry reports `pending`;
an existing display gives `already_present`, not a second spawn. A later state
divergence can return `unavailable`; this example does not enforce ownership or
ongoing authority. Restart alone doesn't restore; an explicit request then
uses the same resource-local KVP record.

This is a headless example, not a rendered map, a generic entity backup, or a
copy of a live world. It saves no player information, handles, network IDs,
positions, physics state or permissions. There is no power-loss or native-game
claim.
