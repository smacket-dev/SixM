# Stock resources

SixM ships original equivalents of FiveM's default resources in
[`resources/[sixm]`](../../resources/%5Bsixm%5D). They use the event names and exports that FiveM's
public pages describe ([chat](https://docs.fivem.net/docs/resources/chat/),
[spawnmanager](https://docs.fivem.net/docs/resources/spawnmanager/),
[mapmanager](https://docs.fivem.net/docs/resources/mapmanager/)), so resources written against those
names work. They were written for SixM from those pages and FiveM's observable behaviour, not from
cfx-server-data.

Copy the folder into your resources folder and ensure the ones you want, as
[`tools/sixm/server.example.cfg`](../../tools/sixm/server.example.cfg) does:

```
ensure chat
ensure spawnmanager
ensure sessionmanager
ensure mapmanager
# The in-game admin menu, see admin-menu.md:
ensure adminmenu
# Engine, lights, indicators, siren and /flip:
ensure vehiclecontrols
# FiveM's events about deaths and vehicles:
ensure baseevents
# Your game type and your map:
ensure street-race
ensure city-track
```

`interiors` (loads interiors from your own lists), `playernames` (restyles the names over players), `hardcap`,
[`oxmysql`](database.md) (a MySQL or MariaDB database for scripts) [`skinchanger`](#skinchanger) (for ESX) and
[`clothing-table`](#clothing-table) are there too.
The dashboard's [Setup page](dashboard.md#setup) adds these resources for you.

Start mapmanager before your game type and map, and spawnmanager before mapmanager, as in FiveM.

## chat

**T** opens SixM's text box: a line goes to everyone, and one that starts with `/` runs a command, a client script's or the
server's. Players can change the key in **F8 > Settings > Server key bindings**. The client command `/chat` opens it too.

Players' typed lines (not `/commands`) go to the chat resource while it runs: the server hands each line
to the net event `_chat:messageEntered` instead of relaying it. Without the chat resource the server
relays lines itself, as before. No protocol change: the lines come back to players as ordinary script
events.

| Side | Name | What it does |
| --- | --- | --- |
| Server export | `addMessage(target, message)` | Sends a message to a player's server ID or `-1`. A message is a string or `{ args, color, template, multiline }`. |
| Server export | `registerMessageHook(fn(source, outMessage, hookRef))` | Runs for each typed line. `hookRef.updateMessage(t)`, `cancel()`, `setRouting(id or list)` and `setSeObject(o)`. |
| Server export | `registerMode(mode)`, `unregisterMode(name)` | Keeps a chat mode. The game's chat box has no mode picker, so a client script sends a line in a mode with `TriggerServerEvent('chat:sendInMode', name, text)`. |
| Server event | `chatMessage(source, author, text)` | Runs after the hooks. `CancelEvent()` stops the line. |
| Client events | `chat:addMessage`, `chatMessage`, `chat:addTemplate`, `chat:addSuggestion`, `chat:addSuggestions`, `chat:removeSuggestion`, `chat:clear` | As in FiveM. |
| Client exports | `addMessage(message)`, `addSuggestion(name, help, params)`, `getSuggestions()` (SixM's own) | |

How it differs, and why:

- **Plain text.** The game's chat list shows plain text, so a message is rendered before it is shown:
  a template's `{0}`, `{1}` take the args (default `{0}: {1}`), HTML tags and `^0`-`^9` colour codes
  are dropped, `<br>` and newlines split a multiline message (8 lines at most), and `color` is kept
  but not drawn.
- **Suggestions** are kept and listed by the client command `/help` (or `/help car`), since the chat
  box has no suggestion popup.
- **On screen** the newest lines show at the top left for 12 seconds, and all that are kept (8) while
  the player types.
- **`seObject`** on a mode or set by a hook: only players with that ACE object use the mode and get the line.
- **`say <message>`** in the server console speaks as "console". Players need `command.say`.
- The author of a typed line is always the player's name on the server, whatever the client sent.

## spawnmanager

Client exports: `spawnPlayer(spawnIdx or spawn, cb)`, `addSpawnPoint(spawn)` (returns its index),
`removeSpawnPoint(idx)`, `loadSpawns(json)` (`{"spawns": [...]}` or a bare array), `setAutoSpawn(on)`,
`getAutoSpawn()` (SixM's own), `setAutoSpawnCallback(fn)`, `forceRespawn()`. Client event: `playerSpawned(spawnInfo)` with `x`, `y`,
`z`, `heading`, `idx`, `model` and `skipFade`. A spawn is `{ x, y, z, heading, model, skipFade }`.

With auto-spawn on, the player is spawned once they are in the world, and again 2 seconds after each
death. The auto-spawn callback, if set, decides where instead.

GTA VI differs: the game respawns a dead player itself, so a spawn waits until the player is alive
and in the world, then moves them with the game's long teleport (they land on the ground near the
height asked for), turns them to the heading and restores full health. `model` is kept and
passed on but not applied (logged once), and the screen isn't faded, so `skipFade` changes nothing.

## mapmanager

A game type is a resource whose manifest says `resource_type 'gametype' { name = 'Race' }`. A map says
`resource_type 'map' { gameTypes = { race = true } }` and lists spawn points in its manifest or in map
files:

```lua
-- fxmanifest.lua of a map
fx_version 'cerulean'
game 'gta6'
resource_type 'map' { gameTypes = { race = true } }
map 'map.lua'
spawnpoint 'a_m_y_runner' { x = 120.0, y = -40.0, z = 31.0, heading = 90.0 }

-- map.lua: the same lines; it is read, never run
spawnpoint 'a_m_y_runner' { x = 130.0, y = -42.0, z = 31.0 }
```

Server exports: `getCurrentGameType()`, `getCurrentMap()`, `changeGameType(name)`, `changeMap(name)`,
`doesMapSupportGameType(gameType, map)`, `getMaps()`, `roundEnded()`. Server events: `onMapStart`,
`onMapStop`, `onGameTypeStart`, `onGameTypeStop`, `mapmanager:roundEnded`. Client events:
`onClientMapStart`, `onClientMapStop`, `onClientGameTypeStart`, `onClientGameTypeStop`. Clients get
the current map's spawn points and hand them to spawnmanager.

Starting a map (or `changeMap`) makes it current and stops the previous map; game types work the same
way. `changeGameType` also stops a map that doesn't list the new type. `roundEnded()` moves to the
next map (in name order) that supports the current game type, or restarts the current one.

SixM can only read the manifests of running resources, so `getMaps()` and `doesMapSupportGameType`
know a map once it has run while mapmanager was running. A restart of mapmanager forgets the current
map until the next one starts.

## sessionmanager

The SixM server owns the session, so no player's game hosts it. Resources that use FiveM's host
handshake still get answers: the first player to send `hostingSession` hears `sessionHostResult` `go`,
others hear `wait`, and they hear `free` once the host sends `hostedSession`, leaves, or 5 seconds pass.
Server export: `getSessionHost()` (SixM's own).

## hardcap

Refuses a join with "This server is full (n/max players)" once `sv_maxClients` players are in. Without
it, SixM's own join queue holds extra players until a slot frees up.

## interiors

Loads and unloads interiors and map variants (IPLs) per routing bucket, from lists your resources bring, on
top of the [map state natives](map-state.md). FiveM has no stock equivalent. **It ships no map data:** SixM
doesn't include a list of GTA VI's IPLs or interiors, so you add the ones you know.

A resource names its lists in its manifest and depends on `interiors`, so it starts after it:

```lua
-- fxmanifest.lua
fx_version 'cerulean'
game 'gta6'
dependency 'interiors'
interior_list 'interiors.json'
```

```json
[
  {
    "id": "my-club",
    "label": "My club",
    "category": "venue",
    "x": 10.5, "y": -20.0, "z": 30.0,
    "ipls": ["my_club_interior"],
    "removeIpls": ["my_club_boarded_up"],
    "entitySets": { "set_bar": true, "set_dust": false }
  }
]
```

| Field | Meaning |
| --- | --- |
| `id` | Required and unique across resources: 1 to 64 letters, digits, `_`, `-`, `.` or `:` |
| `label`, `category` | For your menus. `label` defaults to the ID |
| `x`, `y`, `z` | A point inside the interior. Required with `entitySets` |
| `ipls`, `removeIpls` | IPLs to request and to remove while it is loaded |
| `entitySets` | Entity sets to turn on (`true`) or off (`false`) while it is loaded |

An interior needs at least one IPL or entity set. Bad entries are logged and skipped. The names above are
placeholders, and SixM can't check that a name exists in the game.

| Server export | What it does |
| --- | --- |
| `loadInterior(id, bucket)` | Sets it on the routing bucket (0 if left out) for everyone there, late joiners included. False for an unknown ID, or if the bucket can't hold all of it, which leaves the bucket as it was |
| `unloadInterior(id, bucket)` | Takes it off again. False if it wasn't loaded |
| `isInteriorLoaded(id, bucket)`, `getLoadedInteriors(bucket)` | What is loaded |
| `getInteriors(category)`, `getInterior(id)` | The IDs listed (all, or one category's), and one interior's fields with its `resource` |
| `registerInteriors(list)` | Adds a Lua list with the same fields for the calling resource; returns how many were added |

```lua
-- A resource's own lists are read right after its scripts first run, so load them when it has started.
AddEventHandler('onResourceStart', function(name)
    if name ~= GetCurrentResourceName() then return end
    exports.interiors:loadInterior('my-club')      -- everyone in bucket 0
    exports.interiors:loadInterior('my-club', 7)   -- one instance
end)
```

- A JSON file can be 64 KiB with 4,096 values in all (every field and name counts). Split a longer list over several
  `interior_list` lines. At most 2,048 interiors can be listed.
- Listing an interior doesn't load it. A script loads it.
- When two loaded interiors want the same IPL or entity set, the one loaded last decides, and unloading it
  puts the other's choice back. Don't also set those names with `SetRoutingBucketIpl` yourself.
- An interior is unloaded when the resource that listed it stops, and all of them when `interiors` stops.
  After a restart of `interiors`, load them again.
- The game client holds this state but doesn't apply it in GTA VI yet (see [map state](map-state.md#status)).

## adminmenu

An in-game moderation menu (players, spectate, teleports, heal, revive, freeze, noclip, warn, kick, ban,
announcements, weather and time), checked on the server with ACE and audited. See [admin-menu.md](admin-menu.md).

## vehiclecontrols

Commands for the vehicle the player is in. Each works from the chat or F8 and can be bound to a key in F8 > Settings >
Server key bindings. Other players see the change when this player drives. See [vehicles.md](vehicles.md).

| Command | Default key | What it does |
| --- | --- | --- |
| `/engine` | | Engine on or off |
| `/headlights` | | Automatic, low beams, high beams, off, in turn |
| `/indicateleft`, `/indicateright` | `-`, `=` | An indicator on or off |
| `/hazards` | Backspace | Both indicators |
| `/siren` | | Siren on or off |
| `/silentsiren` | | The siren's lights with or without its sound |
| `/flip` | | Puts a tipped-over vehicle back on its wheels |

`/flip` works on the vehicle the player is in, or was in last and stands within 6 m of. It has to lean at least 60 degrees
and stand still, and it works once every 5 seconds. Stop the resource, or leave it out, if your game type shouldn't have
these.

## baseevents

FiveM's events about deaths and vehicles. Each one fires on the player's own game, and on the server with `source` the
player. As every event from a game, they reach the server scripts that call `RegisterNetEvent('baseevents:...')`.

| Event | Arguments |
| --- | --- |
| `baseevents:onPlayerKilled` | `killerId` (server ID), `{ killerType, weaponHash, killerInVeh, killerVehSeat, killerVehName, deathCoords, killerpos }` |
| `baseevents:onPlayerDied` | `killerType`, `deathCoords`: nobody else did it |
| `baseevents:onPlayerWasted` | `deathCoords`, after each of the two above |
| `baseevents:enteredVehicle`, `baseevents:leftVehicle` | `vehicle`, `seat` (-1 is the driver), `displayName`, `netId` |

- **Who killed whom comes from the server** (`sixm:playerDied`). The rest is what the player's game says, and a changed
  game can make these events up. Scripts that pay or score kills should use `sixm:playerDied(killer, weapon)`
  ([weapons.md](weapons.md)).
- Places are lists `{ x, y, z }`. The fields of `onPlayerKilled` are there in lower case as well (`killertype`,
  `weaponhash`, `killerinveh`...), since scripts use both.
- `killerType` is 2 for a player and -1 for no killer: SixM can't read ped types.
- `displayName` and `killerVehName` are the model's hash, such as `0xBC7992D1`: SixM has no list of model names.
- `vehicle` is a handle of the player's own game, 0 for a car scripts have no handle for. Server scripts use `netId`.
- `baseevents:enteringVehicle` and `enteringAborted` don't fire: SixM can't tell that a player is on the way to a car.

## playernames

Shows names over the other players within 60 m of the camera, and a loudspeaker while they talk. Nobody's name shows through a
wall, if the game can tell. It turns SixM's own name tags off while it runs. Without it players see SixM's tags. It is a small
script to copy and change, made with [gamer tags](scripting.md#gamer-tags).

| Setting or export | What it does |
| --- | --- |
| `setr playernames_template "[{{id}}] {{name}}"` | What a tag says. Default `{{name}}`. |
| `setr playernames_distance 60` | How far away names show, 5 to 300 m |
| `exports.playernames:setTemplate(id, text)` | One player's own text; `nil` goes back |
| `exports.playernames:setColour(id, r, g, b)` | One player's colour; none goes back to white |
| `exports.playernames:setVisible(id, false)` | Hides one player's name |

The exports are client side and take server IDs. They aren't FiveM's own `playernames` exports.

## skinchanger

For servers that run ESX. Its login waits for a resource of this name to load the character's looks. ESX's own one waits for GTA V's
freemode characters, which GTA VI doesn't have, so nobody would ever get in. This one answers to the same events
(`skinchanger:loadSkin`, `loadClothes`, `loadDefaultModel`, `change`, `getSkin`, `getData`, `modelLoaded`) and exports (`GetSkin`,
`LoadSkin`, `Change`, `GetData`). It keeps the looks and gives them back, so they stay in the database. The player keeps the
character they came with.

Clothes in a look (`torso_1`, `helmet_1` and the others) are put on where your [clothing table](clothing.md#fivems-numbers) has an
entry for the number. What the player wears goes into the look as `outfit`, in GTA VI's items, and comes back at the next login.
Hair, faces and make-up are kept but can't be shown.

If you want one body for men and one for women, name two ped models of GTA VI:

```
setr skinchanger_male "0x1234ABCD"
setr skinchanger_female "0x5678ABCD"
```

SixM has no list of ped model names. F8 › Appearance › Model lists the game's as `Ped model 1234abcd`. Try them there and
write the number with `0x` in front. A player can only get one of these two.

## clothing-table

A list for you to fill in: what FiveM's component, drawable and texture numbers stand for in GTA VI. Scripts that call
`SetPedComponentVariation` or `SetPedPropIndex` then dress peds with it. It starts empty. `/outfit` writes the items you wear to the
client log in the form the list takes. See [clothing.md](clothing.md#fivems-numbers).

## Callbacks between resources

Exports that take functions (`spawnPlayer(idx, cb)`, `setAutoSpawnCallback`, `registerMessageHook`,
`registerMode`'s `cb`) work because a Lua function passed to a Lua export now becomes a function
reference (see [scripting.md](scripting.md#values-between-resources)): calling it runs the function in
the resource that passed it.

## Testing

- `cargo test -p sixm-lua --test stock_resources`: chat hooks, routing and cancellation, function
  references, map and game type changes with spawn points and rotation, the session host handshake, the
  player cap, and interior lists, loading per bucket, shared IPLs and full buckets (made-up names), through
  the real resource manager.
- `cargo test -p sixm-lua-client --test stock`: chat rendering, templates and `/help`, spawn points,
  `loadSpawns`, auto-spawn after death with a callback, map spawn points, `baseevents` and `playernames`, against the
  mock game.
- `cargo test -p revived-server --test session stock_chat`: typed lines over the encoded wire reach the
  chat resource and come back to both players; without it the server relays them.
- A live run (server plus two bots on one PC, one with `--client-scripts on`): the map's spawn point was
  used on join and again after the bot died and respawned, and the other bot got the chat line as
  `chat:addMessage`. Not verified in game.
