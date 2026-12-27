# Headless checkpoint sample in JavaScript

**Not a playable race.** To host one, use [street-race](../../docs/sixm/race.md).

This optional server resource offers the headless receipt-based race described in
[the scripting guide](../../docs/sixm/scripting.md#server-received-position-observations).
Starting it alone does not register events or start a race.

## Use a selected deployed route

Start this game resource, the optional [map selector](../map-selection/README.md)
and a compatible map descriptor with `sixm_map_for 'race'` and ordered
`sixm_race_checkpoint '[x,y,z,radius]'` metadata, as in the
[Lua race descriptor example](../race-lua/README.md#start-from-a-selected-map-descriptor).
Select this exact JavaScript game resource and the map for a bucket explicitly,
using the selector's existing server-only API. A trusted server script in this
same running resource, loaded after `server.js`, can then call:

```javascript
const { round, reason } = startSelectedObservedJsRound(4, 2); // bucket, capacity
if (round) {
    round.tick(); // poll from your server-side round driver
    console.log(round.standings());
} else {
    console.log(reason);
}
```

The selector does not choose between Lua and JavaScript automatically. The round
accepts only a selection that names its own game resource and reads only active
deployed descriptor metadata. A route has 1–128 ordered JSON rows of four finite
numbers, at most 128 bytes per row; coordinates are within ±100,000 and radii
within 0.1–10,000. Invalid requests return no round. The round keeps its copied
route through a scan-only refresh, reselection or descriptor stop. Explicitly
start a new round to use a new active selection.

This uses existing bucket-local, consecutive server receipts. Client-reported
positions are not verified physical movement. It does not start resources,
load a map, move players, register a network event, write results, or establish
playable native racing.

## Save a completed observed round

Trusted code in this resource can explicitly call `round.saveResult('course-a')`
after every original entrant has finished and is still observed in the same
bucket and session epoch. Use only static, nonsensitive route labels (1 to 48
lowercase ASCII letters, digits, underscores or hyphens). Late arrivals are not
entrants; a reset or removed entrant cannot turn a partial round into a complete
one. There is no autosave and no scoring change.

The call returns `{ saved, reason }`. One successful save is allowed per round.
An identical existing summary returns `already_recorded` without writing; a
different valid summary can replace the previous one for that bucket.
`getObservedJsRaceResult(bucket)` returns `{ result, reason }`, including
`not_found` for an absent summary. The versioned record contains only
`schema`, `bucket`, `routeLabel`, `checkpoints`, `entrants` and `finishers`;
it excludes player IDs, names, times, positions and epochs. An invalid existing
record is refused without clearing or overwriting it. This uses ordinary
resource KVP; persistence after a resource restart requires a configured disk
store. This feature adds no journal repair; ordinary KVP open and recovery
rules still apply. It does not guarantee crash durability or verify physical
movement. Moves not seen between samples are not proven.
