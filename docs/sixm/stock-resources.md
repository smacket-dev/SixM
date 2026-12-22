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
ensure adminmenu     # in-game admin menu, see admin-menu.md
# ensure hardcap
ensure race          # your game type
ensure city-track    # your map
```

Start mapmanager before your game type and map, and spawnmanager before mapmanager, as in FiveM.

## chat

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
- **`chat:clear`** is logged: scripts can't empty the game's chat list yet.
- **`seObject`** is kept but doesn't limit who gets a line yet (server scripts can check ACEs with
  `IsPlayerAceAllowed` since v0.6).
- The author of a typed line is always the player's name on the server, whatever the client sent.

## spawnmanager

Client exports: `spawnPlayer(spawnIdx or spawn, cb)`, `addSpawnPoint(spawn)` (returns its index),
`removeSpawnPoint(idx)`, `loadSpawns(json)` (`{"spawns": [...]}` or a bare array), `setAutoSpawn(on)`,
`setAutoSpawnCallback(fn)`, `forceRespawn()`. Client event: `playerSpawned(spawnInfo)` with `x`, `y`,
`z`, `heading`, `idx`, `model` and `skipFade`. A spawn is `{ x, y, z, heading, model, skipFade }`.

With auto-spawn on, the player is spawned once they are in the world, and again 2 seconds after each
death. The auto-spawn callback, if set, decides where instead.

GTA VI differs: the game respawns a dead player itself, so a spawn waits until the player is alive
and in the world, then moves them with the game's long teleport (they land on the ground near the
height asked for), turns them to the heading and restores full health. Scripts can't change the
player's model or fade the screen yet: `model` is kept and passed on but not applied (logged once),
and `skipFade` changes nothing.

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

## adminmenu

An in-game moderation menu (players, spectate, teleports, heal, revive, freeze, noclip, warn, kick, ban,
announcements, weather and time), checked on the server with ACE and audited. See [admin-menu.md](admin-menu.md).

## Callbacks between resources

Exports that take functions (`spawnPlayer(idx, cb)`, `setAutoSpawnCallback`, `registerMessageHook`,
`registerMode`'s `cb`) work because a Lua function passed to a Lua export now becomes a function
reference (see [scripting.md](scripting.md#values-between-resources)): calling it runs the function in
the resource that passed it.

## Testing

- `cargo test -p sixm-lua --test stock_resources`: chat hooks, routing and cancellation, function
  references, map and game type changes with spawn points and rotation, the session host handshake and
  the player cap, through the real resource manager.
- `cargo test -p sixm-lua-client --test stock`: chat rendering, templates and `/help`, spawn points,
  `loadSpawns`, auto-spawn after death with a callback, and map spawn points, against the mock game.
- `cargo test -p revived-server --test session stock_chat`: typed lines over the encoded wire reach the
  chat resource and come back to both players; without it the server relays them.
- A live run (server plus two bots on one PC, one with `--client-scripts on`): the map's spawn point was
  used on join and again after the bot died and respawned, and the other bot got the chat line as
  `chat:addMessage`. Not verified in game.
