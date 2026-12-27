# Joining: deferrals and the queue

SixM v0.3, protocol 8. Code: [connecting.rs](../../server/src/connecting.rs), the Lua side in
[sixm-lua](../../crates/sixm-lua/src/server.lua), tests in
[session::joining](../../server/tests/session/joining.rs).

## Headless verification, 2026-12-16

Use server and bot binaries built from the same commit for local tests.
Protocol 8 intentionally refuses older builds. A protocol 7 bot received
`WrongVersion` naming both versions and exited with code 3. Upgrade both sides
together. For rollback, stop the test session, restore the previous matched pair
and remove the new queue settings before starting a fresh session.

Linux checks used the server and bot sources from `77db77b5`. The locked workspace
run excluded the native client package (`--exclude revived`). All 587 tests passed,
including 18 joining cases and refusal checks for protocols 0 through 7.

In a separate loopback run, one slot was occupied and two equal-priority bots waited.
A Lua resource sent a custom progress update before approving each connection.
Alpha saw place 1 of 2 and joined when the occupant left. Beta moved from 2 of 2
to 1 of 1 and joined when Alpha left. This demonstrates FIFO for that run.
Priority and scripted reconnect ordering were exercised by session tests.

The client presentation draft was neither compiled as a production client nor
displayed. It receives no parity credit. Native, gameplay, separate-PC and packaging
acceptance remain open. No live deployment or release was tested or authorized.

## Join sequence

Between a player's identity proof and its Welcome, a join goes through two stages, after the [client mod check](client-mods.md)
on a server that has a mod policy:

1. **Deferrals.** Server scripts see FiveM's `playerConnecting` event and may hold the join while
   they check it (a whitelist, a database lookup, a rules card).
2. **Queue.** A server that is full keeps players waiting for a slot, in order.

Nothing in either stage takes a player slot. A slot is taken only when the Welcome goes out.

## For players

The bot logs progress text, queue position and refusal reasons. The shared link resends
the proof twice a second while waiting. A Bye or more than five seconds of silence
gives up the place. Native HUD and alert integration still needs Windows validation.

## For scripts

Written from FiveM's [playerConnecting](https://docs.fivem.net/docs/scripting-reference/events/list/playerConnecting/)
and [server events](https://docs.fivem.net/docs/scripting-reference/events/server-events/) pages.

```lua
AddEventHandler('playerConnecting', function(name, setKickReason, deferrals)
    local src = source                -- a temporary id, 65536 and up
    deferrals.defer()
    Wait(0)
    deferrals.update('Checking the whitelist...')
    local id = GetPlayerIdentifierByType(src, 'sixm')
    if not allowed[id] then
        deferrals.done('You are not on the whitelist.')
        return
    end
    deferrals.handover({ rank = 'gold' })
    deferrals.done()
end)

AddEventHandler('playerJoining', function(oldId)
    -- source is the player's real id now; oldId is the temporary id, as a string
    local data = GetPlayerHandoverData(source)
end)
```

- **`source`** in `playerConnecting` is the join's temporary id. `GetPlayerName`,
  `GetPlayerIdentifiers` and the other identifier functions work with it. `DropPlayer(tempId, reason)`
  refuses the join.
- **Without deferring**, `CancelEvent()` refuses the join at once with the text set by
  `setKickReason` (or a generic one). A handler that neither defers nor cancels lets the join go on.
- **`deferrals.defer()`** makes the join wait until this resource calls `deferrals.done()`. Every
  resource that deferred must finish. The first `done(reason)` refuses the join with that reason.
- **`deferrals.update(text)`** shows `text` to the player at once (250 bytes).
- **`deferrals.presentCard(card, cb)`** shows the card's text for now: every `text` and `title` of
  an Adaptive Card given as a table or a JSON string. The callback is never called, because SixM
  has no card input yet.
- **`deferrals.handover(table)`** gives the player's [loading screen](nui.md#loading-screens) data (up to 16 KiB), which its page reads as
  `window.nuiHandoverData`. Anyone can look into a page on their own PC, so hand over nothing the player may not know. Server
  scripts read the same data with `GetPlayerHandoverData(id)` after the join (a SixM function).
- **Time limit.** A join whose scripts haven't finished after `deferral_timeout` seconds (120) is
  refused, so a script that never calls `done()` can't hold anyone. A handler that deferred and then
  errors refuses the join at once. A resource that stops while it defers a join refuses it.
- With no resources, joins skip this stage.
- Server JavaScript can register the same check with `on('playerConnecting', fn)`,
  `addEventListener`, or `AddEventHandler`. The callback receives the player's name,
  `setKickReason`, and `deferrals` (`defer()`, `update(text)`, `done([reason])`,
  `handover(data)`). Use `CancelEvent()` during the initial callback to refuse without deferring.
  JavaScript does not support cards here. These callbacks are local to the server.
  JavaScript handover copies the data in an object or array into the same join-local store as Lua.
  Later values replace earlier values for the same key, and the same 16 KiB aggregate limit applies.
  If it is exceeded, the staged data is cleared and the call throws. After admission, use
  `GetPlayerHandoverData(source)` in `playerJoining`; the data is removed when the player leaves.

```js
on('playerConnecting', (name, setKickReason, deferrals) => {
    deferrals.defer();
    setTimeout(() => {
        deferrals.update('Example check complete');
        deferrals.done();
    }, 100);
});
```

Register a synchronous callback, not an `async` one: a returned Promise is not awaited.
An error in the initial callback only refuses the join if that resource is still deferring.
Later work can use an ordinary server timer; if that timer fails to finish a deferral, the
normal join timeout still applies. Save the callback arguments you need instead of using
`source` later. A saved deferral no longer acts after its join ends or its resource stops.

Script refusals reach the player as Refuse reason 7 (rejected).

## For hosts

```toml
queue_size = 32                                # players who may wait on a full server (0 = refuse them)
queue_priority = "group.admin = 100, group.vip = 10"   # ACE principals that go first
deferral_timeout = 120                         # seconds scripts may take (5..3600)
```

- One queue serves the whole server, every routing bucket included, because the player limit is
  shared.
- Order: highest priority first, then first come, first served. A join's priority is the highest one
  its name or identifier principals hold, directly or through `add_principal`
  ([permissions.md](permissions.md)). For example `add_principal identifier.sixm:<hex> group.vip`.
- `queue_size = 0` (the default) refuses joins to a full server at once, as before protocol 8.
  Joins past `queue_size` are refused with "server is full ... and so is its queue".
- At most 256 joins wait per world in all, so a flood of proofs can't grow memory.
- The server log shows `connecting <tempId> "<name>" ...` and `connecting <tempId> ended: <why>`.
