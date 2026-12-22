# Headless map and game-type selection

This optional server resource records which **running resource pair** a trusted
server script selected for each routing bucket. It does not start or stop another
resource, move players, load a game map, or register client events. The
`this_is_a_map` directive is still unsupported.

Declare one `sixm_game_type 'race'` in the game resource's manifest and one or
more `sixm_map_for 'race'` entries in a compatible map descriptor resource's
manifest. A descriptor is ordinary server metadata, not a streamed asset.
For example, after the operator starts `map-selection`, `track_rules` and
`city_track`, a trusted JavaScript server resource can call:

```js
const selected = exports['map-selection'].select(4, 'track_rules', 'city_track');
const current = exports['map-selection'].getSelection(4);
```

`select` returns false for an invalid bucket or incompatible/unavailable pair,
leaving any previous valid selection untouched. Bucket integers range from 0 to
255. Type tokens are lowercase letters, digits, underscores or hyphens (1–48
characters). The descriptor accepts at most 32 `sixm_map_for` entries.
`getSelection` returns a fresh `{gameResource, mapResource, gameType}` value or
null. `clear(bucket)` returns whether an entry was removed.

Only deployed metadata counts. Refreshing the scan does not change the running
pair. Stopping either selected resource invalidates its selection; starting it
again does not revive it. A manager restart forgets all selections. This is
server-side selection and lifecycle only, not native map loading or gameplay.
