# Street race

`resources/street-race` is a multiplayer race made only of scripts: a game mode to host as it is, or to copy and change.
Several races can run at once, each in its own [routing bucket](routing-buckets.md). It uses no private SixM functions. The same race is
there twice, [in Lua and in JavaScript](#lua-or-javascript).

**Not verified in game.** Bots have driven whole races in tests. The shipped route's coordinates come from known places on
the map. Nobody has driven it, so check it first ([below](#check-in-the-game)) or record your own.

## Host it

Copy `resources/street-race` into your resources folder and add it after the stock resources in `server.cfg`:

```
ensure spawnmanager
ensure street-race
```

Players need no download beyond what the server sends them.

## Lua or JavaScript

The scripts exist in both languages, with the same rules, settings, routes, texts, HUD page, exports and saved results. Lua runs
as shipped. For JavaScript, change these lines in `street-race/fxmanifest.lua`, then `restart street-race`:

```lua
-- server_scripts { 'lua/routes.lua', 'lua/server.lua', 'lua/recorder.lua' }
-- client_script 'lua/client.lua'
server_scripts { 'js/routes.js', 'js/server.js', 'js/recorder.js' }
client_script 'js/client.js'
```

Only one pair of lines may be active. It makes no difference to other resources which one runs.

The older `resources/race` and `resources/race-lua` are headless checkpoint samples for script authors, not races to play.

## Play it

1. Go to a race's marker (a flag on the map) and press E, or type `/race` or `/race hamlet-sprint` anywhere.
2. The race starts when the time is up, or 3 seconds after the grid is full. Everyone is put in a car on the grid, and the
   cars are held until GO.
3. Drive through the checkpoints in order. The next one is on the map and in the world, with an arrow to the one
   after it. The last has a flag.
4. When everyone has finished, or 60 seconds after the first, the results show for 10 seconds. Then everyone is back
   where they were when the race began.

`/race leave` leaves. Home or `/race reset` brings you back to the last checkpoint in a new car. Players can change both keys
in F8 > Settings > Server key bindings.

What happens when something goes wrong:

| Case | What the race does |
| --- | --- |
| Someone joins while a race runs | They get the next race on that route, in a bucket of its own |
| A driver leaves or loses the connection | Their car goes, the others race on. A time they had already finished with still counts |
| A driver dies | Back at the last checkpoint after 3 seconds, in a new car |
| The car burns out or is gone | The same. The way since the last checkpoint is lost |
| A driver gets out | Nothing counts until they are back in their car or reset |
| A game can't load the car | Two tries of 25 seconds, and at most a minute on the grid. Then that driver is out and the log says why |
| The resource restarts or stops | Everyone goes back where they were, the dead to a spawn point if there is one. The race isn't continued |
| Another script or an admin changes a driver's bucket | That driver is out and stays where they were put |

## Settings

In `server.cfg`, all optional:

| Line | Default | What it does |
| --- | --- | --- |
| `set race_join_anywhere false` | `true` | `/race` then works only at the marker |
| `set race_max_races 4` | `4` | Races at once |
| `set race_first_bucket 100` | `100` | Races use this bucket and the 63 after it, skipping any with players in it. Keep them free |
| `set race_results_url "https://example.com/results"` | none | Each result is posted there as JSON. Addresses on your own network need [`sixm_httpAllowPrivate`](http.md) |

## Routes

A route is a JSON file named in a manifest:

```lua
race_route 'routes/hamlet-sprint.json'
```

Put yours in a resource of your own, so that an update of `street-race` doesn't overwrite them:

```lua
fx_version 'cerulean'
game 'gta6'
race_route 'harbour.json'
```

```json
{
  "id": "harbour",
  "label": "Harbour run",
  "laps": 2,
  "vehicle": "0xBC7992D1",
  "start": { "x": 0, "y": 0, "z": 5 },
  "grid": [{ "x": 0, "y": 10, "z": 5, "heading": 90 }],
  "checkpoints": [
    { "x": -100, "y": 10, "z": 5, "radius": 15 },
    { "x": -100, "y": 200, "z": 5, "radius": 15 }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `id` | Letters, digits, `_` and `-`. What players type after `/race` |
| `label` | What players read. Default: the id |
| `vehicle` | The car's model hash, 32 bits |
| `grid` | 1 to 32 places with a heading. As many drivers fit |
| `checkpoints` | 1 to 128 places with a radius of 3 to 100 m (default 12). The last one is the finish line. Neighbours may not overlap |
| `start` | The join marker. Default: the first grid place |
| `laps` | 1 to 50, default 1 |
| `minPlayers` | The race waits for this many, default 1 |
| `lobbySeconds` | Time to join, default 30 |
| `finishSeconds` | Time for the others after the first has finished, default 60 |
| `maxMinutes` | The race ends after this long in any case, default 15 |

A route with a mistake is left out, and the server log says what is wrong with it.

### Record a route in the game

`/racerecord` needs a permission: `add_ace group.admin command.racerecord allow`. Sit in the car the race should use.

1. `/racerecord start harbour 2` where the marker should be (2 laps).
2. `/racerecord grid` at each grid place, facing the way the cars should.
3. `/racerecord point 15` at each checkpoint, with its radius. `/racerecord undo` takes the last one back.
4. `/racerecord save` writes `street-race/routes/harbour.json`, and the route can be raced at once. Add the `race_route` line the
   message shows to keep it after a restart.

## For other resources

| Name | What it does |
| --- | --- |
| `exports['street-race']:joinRace(player, routeId)`, `leaveRace(player)` | Returns whether it worked |
| `exports['street-race']:getRoutes()`, `getRaces()` | The routes, and the races under way with their standings |
| `exports['street-race']:getResults(routeId)` | The last 20 results, newest first. They survive restarts |
| `exports['street-race']:getRecord(routeId)` | `{ time, name }` of the best lap |
| Server event `race:ended(result)` | `{ route, laps, endedAt, drivers = { { place, name, time, best } } }`. Times in ms |

## Change it

- `html/` is the HUD, in SixM's colours. Replace them with your own.
- `locales.json` holds every text, in English and Spanish. The game's language decides which one a player reads.
- `lua/server.lua` or `js/server.js` decides everything that counts. `lua/client.lua` or `js/client.js` only shows it, and asks to
  join, leave or reset. Delete the folder of the language you don't use.

## What the server checks

The server works out checkpoints from the places it receives, in order, at 20 reports a second. A jump of more than 150 m between two
reports doesn't count, nor does the way on foot. Times are worked out between two reports, so a finish is good to a few
milliseconds of the server's own clock plus the driver's connection delay. A changed game can still lie about where its car is; the
[cheat checks](anticheat.md) limit how fast it can move.

## Tests

`cargo test -p revived-server --test session race::` plays the resource as shipped, with bots whose games run the real client
scripts, at 20% packet loss: a whole race, two at once, a late joiner, leaving, a lost connection, a death, a wreck, a
shortcut, a restart and a stop in the middle, broken routes and a recorded one, faults in other resources and in one race. Every
test runs once for each language, and one switches the language between races.

## Check in the game

One PC is enough: a server, the game, and a second player if there is one. Go through the list with the Lua race, then steps 1 to 6
with the JavaScript one.

1. `/race hamlet-sprint`. After 30 seconds you sit in a car on the road, on the ground, facing down the street, and it doesn't move.
2. The countdown runs, and the car is let go at GO.
3. Each checkpoint is on the road and can be driven through, its arrow points the way, and the last has a flag. Note any that isn't, and record the route again if needed.
4. The clock, lap, position and lap times on the screen follow the race, and the results show at the end.
5. You are back where you stood when the race began, on foot and able to move.
6. Race again: Home brings you back to the last checkpoint. Die once, and burn the car once. Each time the race goes on.
7. `restart street-race` from the server console in the middle of a race puts you back, with no blip or marker left.
8. With `ensure playernames`, names from the script replace SixM's own tags over a bot, and SixM's come back after `stop playernames`.
