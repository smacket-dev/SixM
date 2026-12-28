# SixM changelog

## Unreleased

- **Fixed:** cars from the F8 spawner hung in the air and didn't drive, and a car moved by a script while it rested stayed in the
  air. SixM now wakes their physics. Not verified in game.
- **Fixed:** `RemoveWeaponFromPed` and `RemoveAllPedWeapons` left the weapons with the player. Not verified in game.
- **New:** chat shows on screen while playing, at the top left, each line for 12 seconds. It only showed on the F8 menu's PvP
  page. `chat:clear` and the new `SixM.ClearChat` empty it. Not verified in game.
- **Changed:** the street race's reset key is Home. F5 also switches a mode of LarpMoreBetter.
- **Protocol 39.** Players, server and bots need the same version.
- **New:** download mirrors (docs/sixm/proxies.md): `fileserver_add`, `fileserver_remove` and `fileserver_list`. Players get files from a cache or
  another machine. Each is checked against the server's signed list, and what a mirror lacks, spoils or sends too slowly comes from the server.
- **New:** servers behind a proxy: files over HTTPS under your own name (`files_address`), `sv_proxyIPRanges` and `sv_httpFileServerProxyOnly`, and
  `sixm-relay forward` for the game port, so players don't learn the server's address and bans and limits still see theirs. With tested
  Caddy and nginx examples. Not verified in game.
- **New:** `deferrals.presentCard` shows a form while joining, in Lua, JavaScript and C# (docs/sixm/joining.md#forms-while-joining): text, pictures, fields, choices and
  buttons, with the answer to the callback. The page is ported from [VI:MP](https://github.com/VI-MP/VI-MP). Not verified in game.
- **New:** network vehicles look the same to everyone: locks, doors, windows, tyres, health, dirt, dents, parts, number plates and
  fuel, with FiveM's functions for server and client scripts (docs/sixm/vehicles.md#damage-parts-plates-and-fuel). Players who join
  later see them too, and saved entities keep them. `SixM.GetVehicleProperties` and `SixM.SetVehicleProperties` save and
  restore a car for garages. Players' own cars show their plates and dents. The game side is adapted from VI:MP, VISE, ViceHook
  and Kerosene. Not verified in game.
- **New:** voice effects (docs/sixm/voice.md#voice-effects). Client scripts send players' voices through submixes with FiveM's radio
  effect and a volume for each ear. `resources/radio-example` is a radio and a phone. Not verified in game.
- **New:** checkpoints and gamer tags for client scripts, with FiveM's functions (docs/sixm/scripting.md#checkpoints). SixM draws
  them. No protocol change. Not verified in game.
- **Changed:** the street race's checkpoints have an arrow to the next one and a flag at the finish. `playernames` shows who is talking,
  and no names through walls.
- **Fixed:** the outline of a marker the player stands in no longer vanishes.
- **New:** the server keeps player records (docs/sixm/player-records.md): first and last visit, time played, names used, and a history
  of notes, warnings, kicks and bans with who did it and why. Search them, add notes, warn, ban and undo in the dashboard's
  new History page, the admin menu's Records page, the console and scripts. They hold no IP addresses, are deleted a year after the
  player's last visit (`player_records_days`), and can be exported, deleted or turned off (`player_records = false`). Not verified in game.
- **New:** a warned player sees the warning in SixM's own window until they hold a key to confirm it, at their next visit if they
  were away. The admin menu used to show its own, which a restart of the resource took away. Not verified in game.
- **New:** a player who isn't on the allowlist gets a code, and a moderator accepts or refuses it.
- **New:** scripts get txAdmin's documented events (`txAdmin:events:playerWarned` and five more) and `SixM.WarnPlayer`, `KickPlayer`,
  `BanPlayer`, `UndoPlayerAction` and more.
- **Changed:** the ban list hides the address of `ip:` bans from dashboard moderators and players' chat commands. Allow
  `players.ip` to show it.
- **Changed:** warning counts the admin menu kept before this aren't carried over to the records.
- Server scripts have files and Node.js modules. No protocol change. Not verified in game.
  - Lua's `io` and the rest of `os` in the resource's own folder, with FiveM's `io.readdir` and clocks, and `GetResourcePath`
    (docs/sixm/files.md). `add_filesystem_permission` opens one resource's folder to another. Everything else stays closed.
  - Server JavaScript has `require`, for its own files, JSON and packages in `node_modules`, and SixM's versions of `fs`, `path`, `events`,
    `crypto`, `http` and others (docs/sixm/nodejs.md). axios, node-fetch, lodash, winston and 37 more npm packages ran.
    Programs, sockets, native add-ons and ES modules don't work and say so.
  - **Changed:** `LoadResourceFile` and `SaveResourceFile` share the new limits on speed and growth, and scripts can't save `.dll` files.
  - **Changed:** a Buffer or `Uint8Array` passed from JavaScript to another resource arrives as a string of bytes, not as a table.
  - **Fixed:** the log no longer calls a promise's failure unhandled when the script handles it in the same step.
- **New:** players have a console (Shift+F8, or F8 > Console): `connect`, `disconnect`, `quit`, `bind`, `rbind`, `unbind` and the server's
  commands, with history, search and copy, and what scripts print (docs/sixm/player-console.md). Servers and scripts can't run
  its own commands or read it. Not verified in game.
- **New:** `resmon`, `cl_drawfps`, `cl_drawperf` and `netgraph` in that console show client scripts' time and memory, the frame rate, ping,
  packet loss and traffic. Off until switched on. Not verified in game.
- **New:** a profiler for server and client scripts in Lua, JavaScript and C# (docs/sixm/profiler.md). `profiler record`, `view` and `save`
  write files that chrome://tracing and Perfetto open, and scripts can name parts of their own with `ProfilerEnterScope`. Not verified in game.
- **New:** `TaskPlayAnim` plays animations in the game (docs/sixm/animations.md). It needs GTA VI's own dictionary and clip names;
  one the game lacks is said once in the client log. `SIXM_NATIVE_TASK_PLAY_ANIM` is gone. Ported from
  [ViceHook](https://github.com/0x000NULL/vicehook), with the upper-body part from [VI:MP](https://github.com/VI-MP/VI-MP) and
  [vimp](https://github.com/Geckomacabre/vimp). Not verified in game.
- **Fixed:** calls that gave the game GTA V's arguments. Animation dictionaries, `StopAnimTask` and scenarios now go by hash,
  `AttachEntityToEntity` passes its offset and rotation as the game takes them, `ClearPedTasksImmediately` calls the right
  function, and headings and the tilt of server-made vehicles and props are in radians. Not verified in game.
- The [natives list](docs/sixm/natives.md) names about 4,100 of the game's 6,829 script functions, up from about 2,200, from ViceHook
  and VI:MP.
- **New:** other players see your grenades and rockets fly and your explosions go off, cars you blow up among them
  (docs/sixm/effects.md, docs/sixm/weapons.md). `explosionEvent` and `startProjectileEvent` run for them. A type in
  `ac_blocked_explosions` now also counts when a player's game has such an explosion by itself. Ported from
  [VI:MP](https://github.com/VI-MP/VI-MP). Not verified in game.
- **Fixed:** other players' explosions, and a script's with `noDamage`, could do their damage a second time, because GTA VI's
  `ADD_EXPLOSION` has no "no damage" argument. Everyone near is now explosion proof while one is shown. Not verified in game.
- Scripts can dress players (docs/sixm/clothing.md). `SixM.SetPlayerOutfit` on the server puts GTA VI clothing items on a player:
  everyone sees them, late joiners too, and they come back after a respawn or a model change. Client scripts read, change and undo
  what the player's ped and script-made peds wear. Not verified in game.
  - `SetPedComponentVariation`, `SetPedPropIndex` and their readers work through a list the server's owner fills in
    (`SixM.RegisterClothing`, or the new stock resource `clothing-table`). GTA VI has no such numbers of its own.
  - The `skinchanger` stand-in puts on clothes from that list and saves what a player wears with the look.
  - Peds that scripts or a model change make now get the clothes their model comes with. The game makes them undressed,
    and in one test it drew nothing of the player after `SetPlayerModel` but the old character's backpack.
- **Fixed:** weapons given by server scripts never reached players who joined while their game was loading, and their ammo wasn't
  synced. SixM read the game's weapon list too early and kept an empty one. The client log now lists the game's weapons
  with their hashes, as GTA VI doesn't know GTA V's weapon names.
- **Fixed:** weather set by scripts and the admin menu stays. The game used to move on to its next weather after a few minutes.
- **Fixed:** `TaskWarpPedIntoVehicle` and `TaskEnterVehicle` left the player standing. They used another of the game's vehicle tasks.
- **Changed:** `SetEntityHeading` also sets the way a ped wants to face, as a standing player turned back to its old heading.
- **Fixed:** the key that closes a browser page, such as Escape, no longer reaches the game too, where it opened the pause menu.
- **New:** players can type in chat. T opens a text box, and a line that starts with `/` runs a command. The key can be changed in
  F8 > Settings > Server key bindings.
- **Fixed:** `ExecuteCommand` did nothing in client scripts. It now runs a client script's command, or sends the line to the server.
- Server scripts can save vehicles, peds and props, which then come back after a server restart or crash with their place, bucket and
  state bag: `SixM.SaveEntity`, `GetSavedEntity`, `GetSavedEntities` and `ForgetEntity` (docs/sixm/saved-entities.md). A save that is
  cut short never loses the one before it, and backups include them. Not verified in game.
- **Changed:** with `scoped_sync` on, players hear of network entities and their state bags only while they are in scope
  (docs/sixm/scoped-sync.md). Far entities used to come once a second. With it off, nothing changes. No protocol change.
- A test sends on every channel and checks that nothing reaches another routing bucket. docs/sixm/routing-buckets.md lists what is
  global on purpose.
- Every row of the parity list was compared with FiveM's public documentation of 2026-12-23
  (docs/sixm/evidence/2026-12-27-parity-review.md). What was small is fixed. Not verified in game.
  - A FiveM-style `server.cfg` runs: `sv_maxclients 48` and other settings need no `set`, a comment may follow a command
    (`ensure chat # talk`), and settings without a use in SixM say so, with `set` too.
  - `say Hi!` in the server console speaks in the chat, and a chat line or mode with a `seObject` reaches only players with
    that permission.
  - A resource can no longer register a command named like a setting or secret (`rcon_password`), and logs hide the value of
    `name value` lines.
  - `onResourceStarting` (cancelable), `onPlayerBucketChange` and `onEntityBucketChange` for server scripts. `playerDropped` also
    says which resource dropped the player.
  - `RegisterCommand` returns an ID and `UnregisterCommand` takes the command away, in Lua, JavaScript and C#.
  - Lua: `slerp`, `inv`, `vector`, `vector1`, `quat` from two directions, `q.angle`, `q.axis`, and `cross` with quaternions.
  - `server_only` and `this_is_a_map` are on with any value but 'no' and 'false'.
  - **Changed:** a latent event with a rate of 0 or less goes at 25,000 bytes a second, as in FiveM. It had no limit.
- FiveM events and settings that were missing. No protocol change. Not verified in game.
  - `playerEnteredScope` and `playerLeftScope` for server scripts (docs/sixm/scoped-sync.md), also with `scoped_sync` off.
  - `/info.json`, `/players.json` and `/dynamic.json` on the game's port for websites and server lists, without addresses or secrets,
    limited per address. `info_pages = false` turns them off (docs/sixm/server-info.md).
  - Loading screens read `deferrals.handover` data as `window.nuiHandoverData`, and `loadscreen_cursor 'yes'` shows the mouse cursor.
    `GetNuiCursorPosition` for client scripts (docs/sixm/nui.md).
  - **Changed:** a loading screen opens once the player is admitted, not while they wait in the queue, and has the keyboard and mouse as in
    FiveM. `IsNuiFocused` doesn't count it.
  - `add_convar_permission`, `block_net_game_event`, `rateLimiter_` settings, `sv_requestParanoia` and
    `sv_clientConnectedTimeoutMilliseconds` (docs/sixm/console.md). Settings that have nothing to control say so.

## 0.0.92-sixm.7 (experimental) · Launcher 3.0.9

An experimental test build with everything made since 0.0.92-sixm.6.

**Everyone on a server needs this version.** It speaks protocol 34 and 0.0.92-sixm.6 speaks 22, so players and servers on
different versions refuse each other. Update the server and every player together.

**Server owners: make a backup first.** Stop the server and copy its whole folder, with the settings, `resources`, `sixm-kvp`
and `sixm-server.identity`. Then read "Before you update a server" below.

**Not checked in game.** Nobody has loaded this build's client in GTA VI yet. The client now has Microsoft's C++ runtime
built in, which no game has loaded either. Earlier test builds of this version ran in the game on one PC between 23 and 26 December. Seen there:
joining through VODKA and LarpMoreBetter, bots with bodies and name tags on VODKA, the F8 menu on VODKA, and the example HUD and the admin menu on
LarpMoreBetter. Most features below have only passed automated tests with bots. Two people on two PCs have never tested SixM.

- **Playing:** players come back by themselves after a server restart. Others' cover, sitting, drive-bys, sirens, lights and
  guns on the back are synced. There is a playable street race.
- **Hosts:** set up, edit and back up a server in the browser, up to 128 players, limits per resource, a remote console,
  and a [server guide](https://github.com/smacket-dev/SixM/blob/main/docs/sixm/dedicated-server.md) for Windows and Linux.
- **Security:** servers prove who they are with a key of their own, and sessions are encrypted.
- **Scripts:** many more FiveM scripts run. The cores of QBCore and ESX start and keep money and jobs in MySQL or MariaDB, tested with a bot.
  Scripts get pickups, player control, text input, pages on screens in the world, and add-on vehicles, maps and clothing.
- **Game hosts:** VODKA, larp and LarpMoreBetter (experimental) players can share a server.
- **Fixed:** the Windows server and launcher didn't start on a clean Windows without Microsoft's Visual C++ runtime.

**Before you update a server**

- The first start makes `sixm-server.key`. Back it up and keep it private: without it, players are warned that the server changed.
- A resource that runs built-in or restricted commands with `ExecuteCommand` needs a line such as
  `add_ace resource.<name> command.<command> allow` in `server.cfg`. The log shows the line to add.
- A resource that stays over 10 ms per tick or 64 MiB for 30 seconds is stopped. `resource_limit` in `server.cfg` changes that.
- Latent and ordinary events no longer keep an order between them.
- `#` on a vector is now its length, and C# handlers with `dynamic` get vectors with `X`, `Y` and `Z`.
- Going back to 0.0.92-sixm.6 means going back on every PC. That server refuses settings it doesn't know, such as
  `movement_rate`, so start it with the folder you copied.

### Every change since 0.0.92-sixm.6

- A guide to running a dedicated server from the release archive on Windows or Linux
  (docs/sixm/dedicated-server.md), and one to putting scripts' HTTP endpoints behind a reverse proxy (docs/sixm/http.md).
- Mistakes in a server's settings say more: the file's name, the range a number must be in, what to change when the port can't
  be opened, and that `lobby` does nothing without a `directory`.
- Fixed: a caller who sent a script's HTTP endpoint too large a body through a reverse proxy got a 502 instead of the 413.
- Fixed: the Windows server and launcher didn't start on a clean Windows without Microsoft's Visual C++ runtime.
- Fixed: on a busy server or a slow connection, a player who joined late could wait for the rest of the world for as long as
  things kept changing. The world now arrives while it changes.
- Fixed: when a server's scripts changed the world faster than a player's connection could carry, the changes piled up for that
  player without end. Now a newer value replaces the one that waits, and a deleted entity takes its changes with it.
- Resources, permissions and the console work much more like FiveM's (docs/sixm/resources.md, permissions.md, console.md),
  **protocol 34** (provided names in file lists; protocols 0-33 are refused). Not verified in game.
  - **Changed:** `ExecuteCommand` from a script needs `add_ace resource.<name> command.<command> allow` for built-in and
    restricted commands, as in FiveM. Without it the command is refused, and the log has the line to add. `StartResource` and
    `StopResource` need nothing, and SixM's own resources are set up already.
  - Manifests may use Lua: variables, conditions, loops and functions, in a sandbox without files or network and with limits.
  - `provide`, `server_only`, `permission` and `convar_category` work, and directives without a meaning here no longer refuse a
    resource.
  - A restart whose new copy fails leaves nothing behind and brings the working copy back with its own sources, also when the
    files were edited. JavaScript is checked for syntax errors before anything stops, like Lua.
  - `IsPrincipalAceAllowed` and `IsAceAllowed`, `resource.<name>` and `player.<ID>` principals, and `/role` and `/perms` for players.
  - `exec @resource/file.cfg`, `seta` for convars that survive a restart, and `+set`, `+exec` and other commands on the command line.
  - A remote console for programs that speak `rcon`, off until `rcon_password` is set and for the server's own machine unless you
    allow more. Weak passwords are refused, guessing locks out, and every command is audited. It isn't encrypted.
  - Convars that hold a secret no longer print their value anywhere.
- The launcher shows what a server says about itself (`sets`) in its details.
- Server scripts can keep their data in MySQL or MariaDB (docs/sixm/database.md). A stock resource named `oxmysql` has the
  functions oxmysql documents, for Lua, JavaScript and C#. Off until `mysql_connection_string` is set. No protocol change.
  - Values always travel apart from the SQL, queries run beside the game tick with limits on time, size and number, slow ones are
    logged, and SixM connects again after the database restarts. TLS is supported.
  - The connection string never shows in the log, the dashboard, crash reports or to scripts, and backups leave it out.
  - QBCore's and ESX's cores keep money and jobs over a server restart with it (with the bot, not verified in game).
- New stock resource `skinchanger`: lets ESX logins finish without GTA V's characters. Looks are kept but not shown yet.
- When a server stops or restarts, `playerDropped` runs for everyone still on it before resources stop, as in FiveM, so scripts can
  save players. Scripts get up to 5 s for it, and queries that still wait up to 10 s more.
- FiveM's big script libraries get much further (docs/sixm/scripting.md#running-a-fivem-resource), **protocol 33** (functions in
  script events, exports in file lists; protocols 0-32 are refused). The cores of QBCore and ESX start, log a bot in and save it
  with a stand-in database; what still needs a database or GTA V content is listed there. Not verified in game.
  - Functions work in network events, both ways, in Lua, JavaScript and C#. Each belongs to the player it was sent to, and
    calling one gives a promise. Forged and foreign references are refused.
  - `Citizen.Await`, `promise`, `ClearTimeout`, `export` and `server_export` manifest lines, and scripts of other resources in a
    manifest (`@my_lib/init.lua`). A caller of an export or function that waits now waits with it, where it got nil or an error.
  - `DisableControlAction`, `DisableAllControlActions` and `EnableControlAction` for the controls whose GTA VI action is known.
  - FiveM's additions to Lua: `` `hash` ``, `+=`, `?.`, `local a, b in t`, `{ .a }`, `/* */`, `joaat`, `table.clone` and others, `msgpack`,
    `debug.getinfo` and `debug.traceback`.
  - `json` takes up to 4 MiB and 262,144 entries, and lists with holes and mixed tables as FiveM does.
  - Client scripts start once their resource's other files are there, `DoScreenFadeOut` and `DoScreenFadeIn` fade the screen, and many
    functions that spawning code calls exist, though some only say so in the log.
  - `GetPlayerIdentifiers` also gives `license:<hex>`, the `sixm:` number under the name frameworks look for.
  - `GetResourceState` says `missing` for a resource that isn't there.
- LarpMoreBetter: player bodies, the F8 menu and scripts' game control no longer turn off because this host replaces the
  game's lock function. Not verified in game.
- The street race is also written in JavaScript, with the same rules, routes, texts and page. Four lines in its manifest choose
  the language (docs/sixm/race.md). Its Lua scripts moved to `lua/` and its texts to `locales.json`. Not verified in game.
- TypeScript typings: `Vector3` has `x`, `y` and `z`, and `CreateVehicleServerSetter` takes only the vehicle types there are.
- `resources/race` and `resources/race-lua` now say that they are headless samples, not playable races.
- A server's C# resource is no longer ended because a handler's first run is slow: .NET compiles it then, so it may take
  2 s instead of 250 ms.
- Players come back by themselves when a server restarts, crashes or stops answering
  (docs/sixm/monitoring.md#players-come-back-by-themselves). No protocol change. A panel counts down, and holding Backspace or
  View on a controller stops it. The waits grow and differ per player, and end after 10 minutes. A return passes the same
  checks as any join and starts clean. A kick, ban, refusal, full server, other version or changed server key ends it.
  Not verified in game.
- Fixed: a kicked player whose game missed the goodbye packet saw a silent server instead of the kick.
- Common FiveM scripts run with fewer changes (docs/sixm/scripting.md), **protocol 32** (event 115, packed state values and
  vectors in script events; protocols 0-31 are refused). Not verified in game.
  - `#(a - b)` between vectors is the distance, as on FiveM. It was the number of components. `quat`, `dot`, `cross`,
    `norm`, swizzles such as `.xy`, and vectors in place of coordinates in more functions. `vector_length` still works.
  - Vectors stay vectors through events, exports and state bags. C# handlers with `dynamic` now get a `Vector3` with `X`,
    `Y` and `Z` where they got an object with `x`, `y` and `z`.
  - Tables in state bags, up to 8 KiB a value, and `Entity(handle).state` writes from server JavaScript and C#.
  - Functions passed in exports and local events work between Lua, JavaScript and C#.
  - Client scripts keep KVP on the player's PC, per server and resource.
  - `IsControlJustPressed(0, 38)` and its relatives read the key a FiveM control number stands for, and client scripts get
    `GetDistanceBetweenCoords` and `Vdist`.
- SixM waits for game frames or a local player before starting WebView2. This addresses an early memory
  allocation failure seen with VODKA 0.9.1. The loading page and HUD passed a Windows browser test.
  In-game rendering and focus still need verification.
- A playable street race made only of scripts, `resources/street-race` (docs/sixm/race.md). Join at its marker or with
  `/race`, race in a server-made car through checkpoints the server decides, with positions and lap times on screen. Several
  races run at once without seeing each other. Routes are JSON files; `/racerecord` makes one by driving it. No protocol
  change. Not verified in game.
- New stock resources: `baseevents`, FiveM's events about deaths, kills and vehicles, and `playernames`, names over players that
  a server can restyle (docs/sixm/stock-resources.md). Not verified in game.
- Client scripts can read the peds of other players the game shows (`GetPlayerPed(player)`), and get `SixM.GetPedSeat`
  and `SixM.ShowNameTags`. `IsPedInAnyVehicle` is now true in the game's own cars too. All scripts get `GetNumResources` and
  `GetResourceByFindIndex`.
- Vehicles, peds and props that server scripts create now appear in the players' games (docs/sixm/entity-sync.md). No
  protocol change. Each game shows those within 300 m, a few per frame, and follows their owner. A vehicle belongs to
  whoever drives it, and an entity far from its owner goes to a player near it. A script's move is repeated until it is seen.
  Client scripts get `NetworkGetEntityFromNetworkId`, `NetworkGetNetworkIdFromEntity`, the ownership functions and
  `Entity(handle).state`, in Lua and JavaScript, and a server script's `TaskWarpPedIntoVehicle` puts a player in one. Not verified in game.
- Fixed: a ped a client script made was hidden and deleted while another player supplied the area's traffic and pedestrians,
  and was sent to others as a pedestrian of the game's own.
- The example loading screen now waits until its page loads before starting its two-second countdown.
- The log ZIP for bug reports (`Send-Logs-Vodka.cmd`, and **Create diagnostic ZIP on Desktop** in the launcher) now holds timings,
  versions, counters and selected events instead of the raw logs, which can contain names, addresses and chat. `-IncludeRaw` adds those.
- The launcher warns before joining when LarpMoreBetter's Clean Session is on, because it skips all mods, SixM included.
- When the launcher can't restart to finish an update, it says why and can try again.
- The launcher orders SixM versions correctly, with release candidates before their release.
- SixM's new sunset look in the launcher, the game and the dashboard.
- Updating the launcher alone now preserves a newer installed mod and server. The updater reports missing launcher files before installing a combined update.
- Launcher session history now shows the last disconnect reason and whether the client recorded entry into the
  game world. Time spent disconnected no longer counts toward time in the session.
- Added experimental LarpMoreBetter support. Choose its folder in Settings > Game.
  The 0.8.1 Windows test reached the world and exchanged states with two bots.
  Remote bodies failed validation on that build. Session history shows the reason.
- Server scripts can act on players (docs/sixm/player-control.md), **protocol 31** (events 120-121, and State names the newest
  order done; protocols 0-30 are refused). `SetEntityCoords`, `SetEntityHeading`, `FreezeEntityPosition`,
  `SetEntityVelocity`, `SetPlayerModel` and `TaskLeaveVehicle` work on a player's ped in Lua, JavaScript and C#, and
  `GetVehiclePedIsIn`, `IsEntityPositionFrozen` and `GetEntityModel` read back. The player's own game does each in order.
  Late reports don't pull a teleported player back, and the cheat checks let only that jump through. If a game
  can't do something, the server logs why. `SetPlayerControl` is there but off in GTA VI for now. Not verified in game.
- Set up, edit and back up a server in the browser (docs/sixm/dashboard.md, docs/sixm/backups.md), no protocol change.
  `sixm-server --setup`, or **Set up in the browser** on the launcher's Host page, opens a wizard for the name, password,
  player limit, listing, stock resources (now built into the server) and an empty or free roam start. The Settings page
  edits `sixm-server.toml` and `server.cfg` with the checks of a real start, a diff, an undo copy and a note when a restart is
  needed. Passwords never leave the server. The Backups page and `backup_hours` save the config, resources, bans, KVP and
  the server key in one zip. A restore checks the archive, saves the current state and swaps the files at the next start,
  also after an interruption. For hosts only. **A backup holds the server key and passwords: keep it private.** Not
  verified in game.
- The launcher keeps the lines it doesn't own in the hosted server's `sixm-server.toml`, instead of writing the file new
  at each start, and starts the server again after a restart asked for in the dashboard. A split
  screen game's server has a config of its own.
- Fixed: `tools/sixm/server.example.cfg` had comments behind two `ensure` lines, so the admin menu and vehicle controls
  didn't start. A comment in `server.cfg` needs a line of its own.
- Client scripts can ask the player for text and read the player's language (docs/sixm/scripting.md "Text input and
  language"), in Lua and JavaScript. No protocol change. `DisplayOnscreenKeyboard`, `UpdateOnscreenKeyboard`,
  `GetOnscreenKeyboardResult` and `CancelOnscreenKeyboard` show SixM's own text box, with Unicode, paste and Windows input
  methods. Only the resource that asked gets the text. `GetCurrentLanguage` reads the game's language, or Windows' while the
  game's isn't known. `resources/localization` now also translates on the client. Push-to-talk ignores keys typed into
  the box. Not verified in game.
- Up to 128 players on one server, **protocol 30** (protocols 0-29 are refused). `max_players` and `sv_maxClients` take 1 to
  128; the default stays 16. A new `movement_rate` caps what each player gets of the others' movement, with the nearest 12
  always at the full rate. Traffic and pedestrians take about a third less, entities outside a player's radius go out once a
  second with `scoped_sync`, and the queue of reliable events no longer grows without end in a crowd. Everyone in one place
  at 128 needs about 60 Mbit/s of upload (docs/sixm/CAPACITY.md). The launcher shows what each size needs. Tested with bots
  on one PC, not with real players. Not verified in game.
- Players on VODKA and larp can share a server (docs/sixm/hosts.md), **protocol 29** (AuthProof grows; protocols 0-28 are
  refused). The launcher finds, prepares and starts larp again beside VODKA, with its game folder and console under
  Settings > Game. The game tells the server its host, versions and whether it has the add-on mod loader.
  `status`, the join log line and the dashboard show them, and `set sixm_allowedHosts "vodka, larp@1.0.2.1"` chooses who may
  join. On a game version SixM doesn't know, it now stays off and says so on screen. On VODKA it never installs the
  look-function hook that VODKA uses itself. `revived-bot --game-host` poses as a host. Not verified in game.
- Client scripts read the server's settings (docs/sixm/console.md "Who reads a convar"), **protocol 28** (event 114;
  protocols 0-27 are refused). `setr` convars reach every player before its first client script runs, and again when they
  change. `GetConvarFloat`, `GetConvarBool` and `AddConvarChangeListener` work on both sides, and server scripts get
  `SetConvar`, `SetConvarReplicated` and `SetConvarServerInfo`, in Lua, JavaScript and C#. `sets` convars are part of the
  server's status answer. `set` values, `sv_` settings and names that look like secrets are never sent. `GetConvar` ignores the
  case of names, as the console does. Not verified in game.
- Fixed: in a routing bucket first used after the server started, a player's game that restarted, or was still
  downloading, didn't get the client scripts.
- Weapons, ammo, health and armour from the server now reach the player's game: `GiveWeaponToPed`, `SetPedArmour`, pickup
  rewards, hits, deaths and `SixM.RevivePlayer` (docs/sixm/weapons.md "In the game"). No protocol change. The client tells
  the server which health it has applied only once the game shows it, so a hit counts once and falls reach the server.
  It reports the player's weapons, and its hits name the weapon. The server waits for that first report
  before it sends a weapon list, so a gift to a joining player takes nothing away. Each part stays off with one log line if its
  check of the game's code fails. Grenades, rockets and explosions still aren't sent. Not verified in game.
- Fixed: the client set armour with the arguments in the wrong order and read it from a function that public databases name
  as a damage setting. `SetEntityHealth` with 0 now kills a ped.
- Pickups held by the server (docs/sixm/pickups.md), **protocol 26** (events 112-113; protocols 0-25 are refused). Server
  scripts make weapon, ammo, health, armour and custom pickups per routing bucket with FiveM's `CreatePickup`,
  `CreatePickupRotate`, `CreateAmbientPickup`, `SetPickupRegenerationTime` and their readers, in Lua, JavaScript and C#.
  The server decides who collects one and gives the reward. Scripts can cancel `sixm:pickupCollecting` and hear
  `sixm:pickupCollected`. The game shows a prop. `resources/pickup-example` shows them all, and `revived-bot` logs what it
  could collect. Not verified in game.
- Fixed: a player who was still joining when its area host changed, or when a script switched the bucket's population, lost
  the state bags, animations and vehicle states it hadn't received yet.
- Fixed: a script's `GiveWeaponToPed` or `RemoveWeaponFromPed` no longer hides the shots of the player's other weapons from
  everyone else.
- Fixed: an animation or prop that stopped while a player was still joining could reach that player after its stop and stay.
- Fixed: in a routing bucket first used after the server started, `weaponDamageEvent`, `explosionEvent` and the other
  cancelable game events didn't run, so scripts couldn't refuse anything there.
- Limits per resource (docs/sixm/resource-limits.md), no protocol change. The server measures each Lua, JavaScript and C#
  resource's time per tick and memory, warns about one that stays over 10 ms or 64 MiB, and stops it after 30 seconds.
  `resource_limit` in `server.cfg` or the console changes that for all or one resource, and can turn it off. `resmon` and
  the dashboard's Resources page show the usage. Required resources are never stopped, and
  only the operator can start a resource again after such a stop. Many slow threads of one resource
  now spread over ticks instead of freezing one. Scripts can no longer get past the `sixm_http*` guard of
  `ExecuteCommand` with quotes or `exec`. Lua `__gc` finalizers no longer run, because an endless one hung the server.
  JavaScript frees cyclic garbage before a nearly full heap runs out. Not verified in game.
- Servers now prove who they are, and sessions are encrypted (docs/sixm/server-identity.md), **protocol 27** (messages 21-22;
  protocols 0-26 are refused). A server signs with its own key before the game sends a name, password or identity, and a
  proof or password given to one server is useless on any other. The launcher and the game remember each server's key in
  `known-servers.txt`. If it changes, they show the old and the new one, and nothing is sent until the player accepts.
  Relays can't read, change or take over a session. Directory listings carry the key, so a first join by code is checked
  too. Hosts: back up `sixm-server.key`, and post the `server key` line from the log. The game takes files and pages
  only from the server that proved its key, and only signed with it. Add-on lists are signed with the same key, so
  launchers ask about add-ons once more. The server no longer starts if that file can't be read. `revived-bot
  --server-key` checks a server's key. Files kept from an earlier session are used only if they came from the server that
  proved its key now. Not verified in game.
- Vehicle extras (docs/sixm/vehicles.md), **protocol 25** (event 57; protocols 0-24 are refused). Players see each other's
  engine on or off, headlights, high beams, indicators and sirens, including a siren that flashes without sound. Long guns
  show on players' backs (docs/sixm/weapons.md "Guns on the back"), and a networked aircraft belongs to the player flying
  it. Client scripts get `SetVehicleSiren`, `SetVehicleHasMutedSirens`, `SetVehicleLights`, `SetVehicleFullbeam`,
  `SetVehicleIndicatorLights`, `SetVehicleOnGroundProperly`, `IsEntityUpright` and their readers, server scripts the
  readers, and `GetVehiclePedIsIn` now gives a handle to vehicles the game made. The new stock resource `vehiclecontrols`
  adds commands and key bindings for all of it and `/flip` for a tipped-over vehicle. `revived-bot` sends and logs the new
  state. Not verified in game.
- Other players now take cover, sit on benches and shoot out of vehicles, and their weapons show what is fitted to them
  (docs/sixm/stance.md), **protocol 24** (events 104-105, two state flags; protocols 0-23 are refused). Crouching
  shows at once on a standing player instead of within 2 seconds. Players who join later or change routing bucket see it
  too. The aim pitch no longer travels in the armor field, where the server read it as armor. An area hand-off no longer
  dresses an NPC of this game's own again, or a copy in the clothes of another model, either of which could crash the game.
  `revived-bot --stance` and `--weapon-look` test it without the game. Not verified in game.
- Browser pages on screens in the world (docs/sixm/nui.md#in-world-pages), FiveM's DUI, no protocol change: `CreateDui`,
  `DestroyDui`, `IsDuiAvailable`, `SetDuiUrl`, `GetDuiHandle`, `SendDuiMessage`, `SendDuiMouse*`, runtime textures from
  them, `DrawSpritePoly` and `DrawSprite`, in Lua and JavaScript. Pages render off screen, stop when nobody draws them,
  share a copy budget and close with their resource. `resources/screen-example` shows one. The overlay draws them, so
  they show through walls. Browser fixes on the way: pages opened while the browser is still starting no longer
  fail, a page that fails to load is closed, and a page stopped from leaving its site isn't treated as failed.
  Pages can no longer reach the player's local network, and a resource's callbacks answer only its own pages, not web
  pages or frames from elsewhere. Web pages on in-world screens keep no cookies. Not verified in game.
- Add-on vehicles, maps and clothing (docs/sixm/addons.md), no protocol change. Resources stream models, textures and map
  files in GTA VI formats. The launcher puts a server's files in place before the game starts and takes them out when it
  closes. It is off until the player turns it on in Settings > Game, asks once per server, and needs vicerpf's
  mod loader, which SixM doesn't include. The server signs its file list, and the launcher asks again if its key
  changes. The server log reports files that clash or can't load, and compiled game scripts are never delivered.
  `this_is_a_map` is accepted. New vehicle names and custom audio don't work yet. `revived-bot --addons` tests it
  without the game. Not verified in game.
- The game client now applies what the server already syncs: IPLs, interior entity sets and doors (docs/sixm/map-state.md),
  script fires and named particle effects (docs/sixm/effects.md). Each is on only if its build check passes, and says why
  when it isn't. Client scripts' natives for them work too. A locked door is held shut every frame, since GTA VI's
  lock flag isn't known. No protocol change. Not verified in game.
- Editor typings for Lua scripts (docs/sixm/scripting.md#editor-typings), generated from the JavaScript typings, and release
  archives now carry both in `server/types/`. A natives parity list (docs/sixm/natives.md) shows which FiveM functions
  SixM has and which GTA VI natives have public names. No protocol change.
- Faster script downloads and latent events (docs/protocol.md "Bulk lane"), **protocol 23** (messages 19-20; protocols
  0-22 are refused). Both leave the ordinary reliable events for a lane of their own with full-size packets, a send
  window that follows the connection and backs off when it fills up, and selective resends. With bots a player gets
  about 210 to 240 KiB/s on links with up to 300 ms round trip or 5% loss, where it was 3 to 19, and chat and script events no
  longer wait behind a download. Latent and ordinary events therefore keep no order between them: send the follow-up
  from the latent event's handler. `download_rate` (256 KiB/s a player, 16-2048) caps it. `bot/soak/throughput.py`
  measures it; bots simulate a narrow link with `--bandwidth-kbit` and `--queue-ms`. Not verified in game.
- Stock `interiors` resource (docs/sixm/stock-resources.md), no protocol change. Resources list interiors with
  their IPLs and entity sets in JSON (`interior_list` in the manifest) or with `registerInteriors`, and scripts load
  and unload them per routing bucket with `loadInterior` and `unloadInterior`. Interiors that share an IPL give it
  back, and one that doesn't fit leaves the bucket unchanged. It ships no GTA VI map data. Not verified in game.

## 0.0.92-sixm.6 (experimental) · Launcher 3.0.8

Fixes updating from the launcher. The server and the game client are the same as in 0.0.92-sixm.5, the first public
release, and both builds can play together.

**Not checked in game.** Nobody has played this build or 0.0.92-sixm.5 in GTA VI yet. Their features pass automated
tests with bots and a mock game.

- The launcher's updater refused the 0.0.92-sixm.5 archive, because it holds the directory, the relay and the C# host
  beside the server. Nothing was changed when that happened.
- The updater also installs the C# host's settings files now.
- **Launchers up to 3.0.7 can't install this update.** Download the ZIP by hand once and extract it into a new folder.
  Later updates work from the launcher.
- Every release archive is now installed with the launcher's own code before it is published.

## 0.0.92-sixm.5 (experimental) · Launcher 3.0.7

The first public release. It speaks protocol 22, so every player and the server need this build.

**Not checked in game.** Nobody has played this build in GTA VI yet, and most features below have never been seen
in the game: they pass automated tests with bots and a mock game. Earlier builds were tried in game on 13 and 14
December, on one PC with bots. Seen on screen: joining and leaving through VODKA, a bot's body and a bot as a
passenger. Seen only in logs: streaming players out, identity, Lua server scripts and state bags. SixM has never been
tested by two people on two PCs.

- **Scripting:** FiveM-style resources with server scripts in Lua, JavaScript and C#, and client scripts in Lua and
  JavaScript, with events, exports, state bags, commands and convars.
- **Shared world:** weapons and damage, vehicles, animations, explosions, wanted levels, population, map state and
  separate worlds (routing buckets), for up to 48 players.
- **Interfaces:** browser UI, blips, key mappings, subtitles and loading screens. Markers and text drawn by scripts need
  `SIXM_OVERLAY=1` in the launcher's extra settings.
- **Server tools:** web dashboard, in-game admin menu, bans, allowlist, join queue, cheat detection, client mod
  policy, scheduled restarts and signed server updates.
- **Stock resources:** the chat, spawn, map and admin menu resources and the examples are not in the ZIPs. Copy
  `resources` from this release's source code download.
- **Joining:** server directory, join codes, router port forwarding, a self-hosted relay and proximity voice.
- **Launcher:** the updater no longer takes a release's Linux server archive for the Windows one.
- **Linux:** the server is also released as a Linux archive, now with the relay.

### Every change since 0.0.91-sixm.4

- Up to 48 players (docs/sixm/CAPACITY.md), **protocol 22** (protocols 0-21 are refused). A full Welcome roster is
  split into the Welcome and the session's first reliable joins. `max_players` stays 16 by default. Measured with bots
  on one PC, not with real players.
- Smaller snapshots (docs/protocol.md), **protocol 20**. The server sends each receiver what changed since the last state
  it acknowledged, and whole states again when that is missing. Not verified in game.
- Easier hosting (docs/sixm/hosting.md), no protocol change. `upnp = true` asks the router to forward the game port, and
  a self-hosted `sixm-relay` introduces players for a direct path or relays them. Not verified in game or on real routers.
- Latent events (docs/sixm/scripting.md), **protocol 21** (event 96; protocols 0-20 are refused).
  `TriggerLatentClientEvent` and `TriggerLatentServerEvent` send up to 4 MiB little by little at a byte rate, behind
  ordinary events, from Lua, JavaScript and server C#. They return an id for SixM's `SixM.GetLatentEventProgress` and
  `SixM.CancelLatentEvent`. A player who leaves loses the rest; the server holds each player to a latent byte budget
  and bounded memory. Not verified in game.
- Safe dedicated-server updates (docs/sixm/updates.md), no protocol change, off by default. The server checks a
  signed release list at an https address or in a folder (`update_source`, `update_key`), verifies the archive's
  signature, size and SHA-256, tries the new build out and switches when nobody is on or at a planned restart
  (`update_mode`). `update_server` and the dashboard's Updates page install now, cancel or go back. The supervisor
  returns to the build before when a new one crashes 3 times in a row. Builds that change the protocol wait for
  the operator. `--supervise` now stops cleanly on SIGTERM on Linux. Optional Linux Dockerfile. Not verified in game.
- At most 8 joins from one address wait for the client mod check at a time (docs/sixm/client-mods.md), so one host can't
  fill the server's waiting joins. No protocol change.
- Client mod policy (docs/sixm/client-mods.md), **protocol 19** (messages 17-18; protocols 0-18 are refused).
  `mods_allow`, `mods_warn` and `mods_refuse` list client mods by file name (`*` = anything) or SHA-256, and
  `mods_default` covers the rest. A server with a policy asks a joining game for the names and checksums of its loaded
  mods before scripts, the queue or a slot. Refused players are told which mod to remove, warned ones get a chat line,
  and the server log lists each mod with its checksum. Servers without a policy never ask. `revived-bot --mods` reports
  test mods. Not verified in game.
- Protocol 18: explosions, fire and effects (docs/sixm/effects.md). Server Lua gets `AddExplosion`,
  `AddOwnedExplosion`, `StartScriptFire`, `RemoveScriptFire` and `StopFireInRange` (bucket 0, or `SixM.*InBucket`),
  and cancelable `fireEvent` and `ptFxEvent` beside `explosionEvent`. Fires are numbered by the server, reach
  everyone in the routing bucket (also players who join later) and go out with their starter, a clear, their
  resource or after 10 minutes. Networked particle effects are relayed; looped ones are replayed and stopped. Client
  scripts get FiveM's explosion, fire and particle effect natives. Far, flooding or capped explosions, fires and
  effects, and types in `ac_blocked_explosions`, are findings of the new `explosions` cheat check. The game shows
  explosions and fire clears; script fires and particle effects stay off in game until their natives are mapped.
  Protocol 0-17 builds are refused. Not verified in game.
- Screenshots and crash reports (docs/sixm/screenshots.md), no protocol change. `screenshot <id> [reason]`
  (ACE `command.screenshot`), the dashboard's Players > Screenshot and the admin menu's Screenshot
  (`adminmenu.screenshot`) ask a player's game, which shows a notice, captures its window and uploads a JPEG
  to the asset port for a one-time ticket. The server keeps it in `screenshots/` with who asked and why
  (`screenshot_keep`, `screenshot_days`, `screenshot_total_mib`, `screenshot_max_kib`), shows it on the new
  Screenshots page and audits every step. The game client writes redacted reports of panics and unhandled
  faults to `sixm-crash-reports\` and offers them on the next join only with consent (`crash_reports = "ask"`,
  `always`, `never`; `/sixm_crash send|show|delete`); hosts see them on the Crash reports page. Bots upload
  the mock game's picture. Not verified in game.
- Synced sounds (docs/sixm/sounds.md), protocol 15. Client scripts get `GetSoundId`, `ReleaseSoundId`,
  `PlaySound`, `PlaySoundFrontend`, `PlaySoundFromCoord`, `PlaySoundFromEntity`, `StopSound`, `HasSoundFinished`
  and `SetVariableOnSound`. Coordinate and entity sounds played with `isNetwork` are relayed to players of the same
  routing bucket within range (0 = 60 m, at most 500 m), start for players who walk into range and stop for those
  who leave it, the bucket or the server. GTA VI's audio natives aren't mapped for build 1.0.2.1 yet, so the game
  doesn't play them itself. Builds of protocols 0-14 are refused. Not verified in game.
- Wanted levels and police (docs/sixm/wanted.md), **protocol 17** (events 88-89; protocols 0-16 are refused). The
  server holds every player's wanted level and caps it at the routing bucket's maximum. Server scripts get
  `SetPlayerWantedLevel`, `ClearPlayerWantedLevel`, `GetPlayerWantedLevel`, and per bucket `SetMaxWantedLevel` and
  `EnableDispatchService` (alias `SetDispatchServiceActive`) (config `max_wanted_level`, `police`); client scripts get FiveM's local forms, which can
  only lower the server's rules. The wanted player hosts its area's police, and the area moves to the next most
  wanted player when it leaves. Bots: `--wanted N`. Not verified in game.
- Scripted animations, scenarios, props and attachments (docs/sixm/animations.md), **protocol 13** (events 72-77;
  protocols 0-12 are refused). Client and server scripts' `TaskPlayAnim`, `StopAnimTask`, `ClearPedTasks`,
  scenarios and `AttachEntityToEntity`/`DetachEntity` show to everyone in the routing bucket and to late joiners;
  props a client script attaches are copied by each viewer. The server checks ownership, loops and limits, and
  cleans up on resource stop, death, leave, bucket move and entity delete. `TASK_PLAY_ANIM` needs
  `SIXM_NATIVE_TASK_PLAY_ANIM` until its GTA VI hash is known. Not verified in game.
- Interiors and map state per routing bucket (docs/sixm/map-state.md), protocol 12: server scripts set IPLs,
  interior entity sets and doors (lock state, open ratio) per bucket with `SetRoutingBucketIpl`,
  `SetRoutingBucketInteriorEntitySet`, `AddRoutingBucketDoor`, `SetRoutingBucketDoorState` and readers, and every
  player of the bucket, late joiners and players moving in get them. Client scripts get FiveM's local `RequestIpl`,
  `RemoveIpl`, `ActivateInteriorEntitySet`, `RefreshInterior`, `AddDoorToSystem`, `DoorSystemSetDoorState` and
  readers. The game client holds the state and shows it in its status file; applying it in GTA VI waits for those
  game functions to be mapped (not verified in game). Builds before protocol 12 are refused.
- C# server resources (docs/sixm/scripting.md#c), no protocol change. `.net.dll` server scripts built
  against `SixM.Core.dll` (FiveM's `CitizenFX.Core` names: `BaseScript`, `EventHandlers`, `Exports`,
  `[EventHandler]`, `[Tick]`, `[Command]`, `[FromSource]`, `Delay`, `Player`, `GlobalState`, `playerConnecting`
  deferrals, and `API` with every server native) share events, exports, commands and state bags with Lua and
  JavaScript. Each C# resource runs in its own .NET 10 process, ended when it runs past its time budget, with its
  heap capped at the memory limit. The server needs the .NET 10 runtime and the release's `server\dotnet` folder.
  Client and shared C# are refused. Not verified in game.
- Population and traffic control (docs/sixm/population.md), no protocol change. Server Lua and JS get
  `SetRoutingBucketPopulationEnabled` (players in the bucket hear the reserved `AmbientHost` id 255 and their games
  make no NPCs or traffic; ambient sync stops there), cancelable `entityCreating` for hosts' new ambient NPCs and
  cars with `GetEntityPopulationType` (cancelled ones are never relayed and the host deletes them), and client
  scripts get the density multipliers, `SetScenarioTypeEnabled` and `ClearArea` variants. On build 1.0.2.1 the
  density multipliers are applied by removing the game's own NPCs and cars. For 15 s after an area hand-off, copies
  of a host's NPCs whose outfit changed are replaced instead of dressed again. Not verified in game.
- SixM look everywhere (docs/sixm/branding/BRANDING.md), no protocol change: the web dashboard, the admin menu,
  the example HUD and loading screen use SixM's slate, burnt orange and split-six mark. The F8 menu gains a SixM
  theme, now the default and what the launcher's SixM theme opens (it used to show Leonida dusk), with the mark
  in its header.
- Cheat detection (docs/sixm/anticheat.md), no protocol change. The server flags impossible speed, teleports,
  invalid health and armor, weapons no script gave (opt-in), entity floods, blocked models and creation in
  locked-down buckets, and flooding, broken, malformed or unregistered network events. Each check is `off`, `log`,
  `kick` or `ban` (`ac_*` config keys, `ac_strikes` within `ac_window`, `ac_ban`); `anticheat.bypass.<check>` ACE
  only logs. Evidence goes to the server log, `sixm-audit.log`, the dashboard's new Cheats page and Lua's
  `sixm:cheatDetected`. The soak treats any finding as a problem; `revived-bot --cheat` acts like a cheater.
- Browser UI for client scripts (docs/sixm/nui.md), no protocol change: each resource's `ui_page` opens in
  Microsoft Edge WebView2 over the game when the resource starts, with FiveM's `SendNUIMessage`,
  `RegisterNUICallback` (pages `fetch('https://<resource>/<name>')`), `SetNuiFocus` and
  `SetNuiFocusKeepInput` in Lua and JavaScript, plus `loadscreen`, `loadscreen_manual_shutdown`,
  `SendLoadingScreenMessage` and `ShutdownLoadingScreenNui`. Pages read only their own resource's files and
  callbacks and can't reach this PC's own services; focus goes back to the game when a page closes, fails or
  its resource stops. Servers list pages at `/sixm/assets/v1/ui`. Client scripts get `json` too. Examples:
  `resources/hud-example`, `resources/loading-example`. `SIXM_NUI=0` turns it off. Not verified in game.

- Protocol 8: connection deferrals and a join queue (docs/sixm/joining.md). Server Lua gets FiveM's
  `playerConnecting(name, setKickReason, deferrals)` with `defer`, `update`, `presentCard` (shown as
  text), `done([reason])` and `handover`, `CancelEvent` with `setKickReason`, identifiers by temporary
  id, and `playerJoining(oldId)`; `GetPlayerHandoverData` reads handover data. A join whose scripts
  don't finish within `deferral_timeout` (120 s) is refused, as is one whose deferring handler fails.
  A full server can queue joins (`queue_size`, off by default), one queue across routing buckets,
  ordered by `queue_priority` (ACE principals) and then arrival. The bot logs queue position and
  refusal reasons. Protocol 0-7 builds are refused. Native client integration is pending.

- Protocol 7: weapons and damage. The server holds every player's health, armor, death and respawn: hits from
  players land on the server (armor first) and go out as Health to everyone, deaths name their killer (the shooter,
  or whoever hurt the player in the last 10 s), and the dead come back only after `respawn_delay_ms` (default 5 s).
  A player's own reports are believed only after it applied the server's newest health, so a late report never
  undoes a hit; `health_strict = true` caps players' own healing. Players report their weapons (Loadout); shots
  with a weapon they don't hold are dropped. Projectiles and explosions are checked and relayed. Server Lua gets
  cancelable `weaponDamageEvent`, `explosionEvent` and `startProjectileEvent`, `sixm:playerDied`, and
  `GiveWeaponToPed`, `RemoveWeaponFromPed`, `RemoveAllPedWeapons`, `SetPedAmmo`, `SetPedArmour`,
  `GetEntityHealth`, `GetEntityMaxHealth`, `GetPedArmour`, `GetSelectedPedWeapon`, `GetPedCauseOfDeath`,
  `GetPedSourceOfDeath`, `NetworkGetEntityFromNetworkId`. A player's ped's network ID is its server ID. The bot
  follows the server's health and asks to respawn. Protocol 0-6 builds are refused. The game client doesn't send
  loadouts, projectiles or explosions or apply Health yet.
- HTTP for server scripts (docs/sixm/http.md): `PerformHttpRequest` and `PerformHttpRequestAwait` in
  Lua and JavaScript run on worker threads with time limits, size limits and a concurrency cap,
  through an operator host allowlist (`sixm_httpAllowedHosts`) and a guard that refuses loopback,
  private and link-local addresses (also after DNS and on redirects) unless `sixm_httpAllowPrivate`
  is set. `SetHttpHandler` serves `/<resource>/` on the local-only health port with
  `http_handlers = true` (off by default). New crate `sixm-http` (ureq with rustls). No game protocol change.
- Resource files and streamed assets (docs/sixm/assets.md). `LoadResourceFile` reads a started
  resource's files (server) or its downloaded files (client); `SaveResourceFile` writes atomically
  into the calling resource's own folder. Paths leaving the resource folder are refused and logged.
  The server sends each running resource's `files` and `stream/` folder over HTTP on TCP at the game
  port number (no game protocol change), pinned by size and SHA-256 in a manifest, with connection
  caps, pacing and timeouts (`assets*` settings). The client downloads into `sixm-cache/assets/` with
  progress, resume, checks, atomic activation, rollback and a bounded cache (`SIXM_ASSET_CACHE_MIB`).
  Programs and code (`.dll`, `.asi`, `.exe`, ...) are never delivered; streamed game assets are kept
  but not loaded, as VODKA has no asset loader (docs/sixm/assets-policy.md).
- Web admin dashboard (docs/sixm/dashboard.md). `dashboard_port` serves a txAdmin-style page on
  127.0.0.1 only, off by default, in plain HTML, CSS and JavaScript with no CDN. The first host
  account is made with a one-time setup PIN the server prints; hosts add moderators. Passwords are
  Argon2id hashes in `sixm-operators.txt`; sessions are revocable (`dashboard_revoke`, the
  Operators page, or editing an operator) and time out. Hosts get the live console, resources,
  operators and the audit log; moderators get players, kicks, bans and performance, and no ACE
  entry can give them more. Every request is ACE-checked (`dashboard.*`, `command.*`), changes
  need a CSRF token, and every sign-in, refusal and change goes into a redacted
  `sixm-audit.log`. No protocol change.
- Client scripts drive the game: entities (coordinates, heading, type, vehicle), health and armour,
  weapons, models and streaming, `CreateVehicle`/`CreatePed`/`DeleteEntity`, getting into vehicles,
  clock and weather (held against the server's sync until cleared), feed notifications and help text,
  under FiveM's names with GTA VI values (64-bit models). Each group is checked against the game build
  at start and turned off with a logged reason if it differs; a resource's entities and model requests
  go when it stops. No protocol change. Not verified in game yet.
- JavaScript resources: `.js` server, client and shared scripts run beside Lua (QuickJS-ng through
  rquickjs, MIT), with FiveM's JavaScript API (`on`, `onNet`, `emit`, `emitNet`, `exports`,
  `setTick`, timers, `RegisterCommand`, state bags, `console`) and every Lua native forwarded.
  Events, exports, commands and state bag handlers cross between Lua and JavaScript. Same sandbox,
  64 MiB and 250 ms budgets and cleanup on stop as Lua. TypeScript typings in
  `crates/sixm-js/types`. No wire change.
- Server directory and join codes: `sixm-directory` is a small, self-hosted directory (no outside
  service). A server with `lobby = "public"` or `"private"` and `directory = "host:port"` registers
  with signed heartbeats every minute. Its listing expires after three missed heartbeats and is
  withdrawn on quit. Private servers aren't listed. Every registered server has a stable join code,
  and `invite [minutes] [uses]` and `uninvite CODE` issue and revoke expiring invitations. The
  launcher resolves codes typed in "Invite code" and lists directory servers next to LAN, favourites
  and recent servers, which keep working while the directory is offline. Settings > You sets the
  directory, and Host's Public and Private options now work. The directory API has its own version
  (1). There is no game protocol change. See docs/sixm/directory.md.
- Monitoring and recovery (docs/sixm/monitoring.md). `health_port` serves `/health` (JSON) and
  `/metrics` (Prometheus) on 127.0.0.1 only, off by default: tick timing, players, resources, Lua
  and process memory, uptime, traffic and the next restart. `restart_times` plans daily restarts at
  local times with chat warnings at `restart_warnings` (txAdmin's 30 to 1 minutes); `restart_server`
  plans or cancels one; `quit <reason>` tells players why. A restarting server exits with code 3.
  `sixm-server --supervise` restarts it after planned restarts and crashes, backing off and giving
  up after `--max-failures` (5) failures in a row. Panics and crashes leave redacted reports in
  `crash-reports/`. No protocol change.
- Protocol 6: client scripts. The server sends each running resource's `shared_scripts` and
  `client_scripts` to players (by SHA-256, only what they don't already have, kept in
  `sixm-cache/resources/` next to the client DLL), and the game client runs them in Lua with the
  server's sandbox, budgets and cleanup: `TriggerServerEvent`, server events (`source` 65535),
  `LocalPlayer.state`, client `RegisterCommand`, `PlayerPedId`, `GetEntityCoords`,
  `SetEntityCoords` and a few more local-ped natives, and `SixM.ChatLine`. Restarts and stops reach
  players; a reconnect starts everything afresh. Protocol 0-5 builds are refused. The Lua engine is
  now the shared `sixm-lua-core` crate (with resource KVP), so both sides behave alike. Lua gains
  `vector2`/`vector3`/`vector4`. `SIXM_SCRIPTS=0` turns client scripts off in a game; the bot runs
  them with `--client-scripts on|DIR`.
- Server Lua gets FiveM's server entity, player and routing bucket functions: `CreateVehicle`,
  `CreatePed`, `CreateObject`, `DeleteEntity`, `DoesEntityExist`, `Get`/`SetEntityCoords`,
  `Get`/`SetEntityHeading`, `GetEntityModel`, `GetEntityType`, `GetPlayerPed`,
  `NetworkGetNetworkIdFromEntity`, `NetworkGetEntityOwner`, `Get`/`SetPlayerRoutingBucket`,
  `Get`/`SetEntityRoutingBucket`, `SetRoutingBucketEntityLockdownMode`, `GetHashKey` and `vector3`.
  Scripts move players and entities between routing buckets 0 to 255 at runtime, and a resource's
  entities are deleted when it stops. No protocol change: `NetRefused` gains reason 4 (lockdown),
  which older clients read as an unknown reason.
- Protocol 5: network events. Server Lua sends `TriggerClientEvent(name, playerId or -1, ...)`;
  players' `TriggerServerEvent` reaches handlers of resources that called `RegisterNetEvent`, with
  `source` set. Arguments travel as MessagePack (up to 16 KiB, split into ordered chunks).
  Events nobody registered or that don't unpack are dropped and logged; each player is held to 20
  events and 8 KiB a second. Protocol 0-4 builds are refused with a readable reason. The bot
  sends (`--net-event NAME=TEXT`) and logs (`--listen NAME,...`) them; the game client ignores
  them until it runs scripts.
- Protocol 1: the server issues network IDs (slot and lifetime generation) separate from game
  handles, with owners, ownership epochs, migration to the nearest player when the owner leaves,
  and cleanup. Writes from a previous owner, from before a migration, or for a deleted or reused
  ID are refused and counted.
- A build on another protocol version is refused with a reason it can read instead of silence.
- The bot keeps a view of network entities and reports their count.
- Protocol 2: state bags. The global bag, each player's bag and each network entity's bag hold typed,
  size-limited values, replicated or server-only, with revisions so a late copy never rolls a key back.
  Clients may write only their own player bag and entities they own (nothing with
  `state_bag_strict = true`). Change handlers run on the server and in the client library. Joiners get
  a bounded replay; routing buckets keep player and entity bags apart and share the global bag; an
  entity's bag goes with its ID. Bags are not saved across restarts yet.
- The bot can write a counter to its player bag (`--state-every`, `--state-count`) and reports what
  it holds of everyone's.

- Kicks, bans and an allowlist: `status`, `clientkick`/`kick`, `ban <id or identifier> <perm|30m|12h|7d|2w>
  [reason]`, `unban`, `banlist` and `allowlist add|remove|list` with `sv_allowlist true`. Players run them
  from chat with `command.<name>`. Bans and the allowlist are kept in `sixm-bans.txt` and `sixm-allowlist.txt`
  across restarts; a banned identity is refused at join with the reason. Lua gets `DropPlayer` and
  `GetPlayerIdentifiers`. A removed player sees the reason in chat and a Bye with reason 2.

- One console dispatcher for the server console, `server.cfg` and files it runs with `exec`:
  resource and ACE commands, FiveM-style convars (`set`, `setr`, `sets`, and a bare name reads
  one), `cmdlist`, and clear errors for unknown commands. `exec` loops are skipped with the
  chain shown. `sv_hostname` renames the server and `sv_maxClients` sets the player limit at
  startup. `server_cfg` no longer needs `resources`.
- Players run built-in commands from chat (`/ensure race`) when they hold the ACE object
  `command.<name>`. ACE changes, `exec` and `quit` stay console-only. Other `/` chat is
  relayed as before.
- Server-side Lua 5.4 for resources: `shared_scripts` and `server_scripts` run in their own
  sandboxed Lua state per resource, with threads and `Wait`, timeouts, events, exports,
  `RegisterCommand` (from the console and from chat, restricted ones behind `command.<name>`),
  `ExecuteCommand`, `GetConvar`, `GlobalState` and `Player(id).state` with change handlers,
  `playerJoining` and `playerDropped`. Each resource may hold 64 MiB and run 250 ms between
  waits; runaway loops are ended without stopping the server. Stopping a resource releases
  everything it registered. No protocol change. See docs/sixm/scripting.md.
- Lua string patterns (`string.find`, `match`, `gmatch`, `gsub`) honour the script time budget:
  a pattern with many repeats ends with an error instead of blocking the server.
- Resource KVP for server Lua: `SetResourceKvp`, `SetResourceKvpInt`/`Float`, the `NoSync` forms,
  `GetResourceKvpString`/`Int`/`Float`, `DeleteResourceKvp`, `FlushResourceKvp` and
  `StartFindKvp`/`FindKvp`/`EndFindKvp`. Each resource has its own store in `sixm-kvp/` in the
  server's working folder, kept across restarts. Writes are checksummed records, so a crash
  mid-write loses only that write. Size-limited per resource. No protocol change.

- Protocol 3: authenticated player identifiers. Each player has a persistent identity file
  (`%APPDATA%\SixM\sixm-identity.key`, created on first start) and proves it with a signature of a
  fresh, single-use server challenge before joining. The server knows each player by a
  server-scoped `sixm:` identifier (different on every server) and `ip:`, never shared with other
  players. Roles and ACEs bind to them (`add_principal identifier.sixm:... group.admin`); name-based
  roles still work and warn at start-up. One identity plays once per server; a restarted game with
  the same identity takes its old place at once, another player can't take a silent player's name.
  Servers keep their identity scope in `sixm-server.identity` (or `identity_scope`). `SIXM_IDENTITY`
  picks another file for a second game on one PC; bots take `--identity FILE`.

- Protocol 4: explicit player stream-in and stream-out. With `scoped_sync`, a player who moves
  out of your interest radius is streamed out (body released, still on the roster and map) instead
  of looking like someone who left, and streamed back in on return. Radii, hysteresis and how often
  a distant player is sampled are set per server and per routing bucket (`stream_radius`,
  `stream_hysteresis`, `distant_interval_ms`, `bucket.N.stream_radius`, ...). `distant_interval_ms = 0`
  sends nothing about streamed-out players.
- Distant players no longer freeze under packet loss: they are drawn further behind with longer
  extrapolation, so lost samples are bridged (0 % frozen draws at 20 % loss in the scale example,
  against 5 % before).

This changes the protocol: use matching builds on all PCs.

## 0.0.91-sixm.4 (experimental) · Launcher 3.0.6

- Restart now swaps in the new launcher even when Git's Unix tools come first on PATH.
  Before, the old launcher could reopen without an error.
- A launcher update staged before the launcher was closed without Restart is offered
  again the next time the launcher starts.
- Backups keep `SHA256SUMS.txt` only when it matches the files kept with it.

This build retains the 0.0.91 protocol and has no client or server source changes. Use matching
builds on all PCs. See KNOWN-ISSUES.md for open validation.

## 0.0.91-sixm.3 (experimental) · Launcher 3.0.5

- `SHA256SUMS.txt` is now installed, backed up and restored with the mod, so the checksums
  always describe the installed build.
- The rollback list names the installed build with its `-sixm.<n>` revision and no longer
  offers it as a rollback target.
- Install is refused while a launcher update waits for Restart. Reinstalling the same build
  keeps no duplicate backup.
- Launcher rollbacks keep a backup of the running launcher, like mod rollbacks.

This build retains the 0.0.91 protocol and has no client or server source changes. Use matching
builds on all PCs. See KNOWN-ISSUES.md for open validation.

## 0.0.91-sixm.2 (experimental) · Launcher 3.0.4

- The launcher now checks the whole release package before installing. It refuses archives that are
  too large, use unsafe paths, list files they don't contain or have more than one client or server.
- Mod updates are staged and swapped in together. A failed update restores the previous files.
- Server settings and logs stay in place through updates and rollbacks.
- The server's `quit` command now works when the console sends a UTF-8 byte-order mark first.
- Added a bot regression for an abruptly closed client: timeout, reused slot and fresh state.

This build retains the 0.0.91 protocol and has no client source changes. Use matching builds
on all PCs. See KNOWN-ISSUES.md for open validation.

## 0.0.91-sixm.1 (experimental) · Launcher 3.0.3

- Preserved the existing VODKA integration, launcher save backups and private release support.
- Added optional distance scheduling, local player body streaming and name-based routing buckets.
- Fixed delayed movement restoring departed players. A reused slot now waits for a sample from the replacement.
- Kept reliable player updates in order across roster changes under queue pressure.
- Reset timing and appearance state on session restart and ignore duplicate welcomes from the last 32 retired sessions.
- Added a four-bot UDP regression for shared capacity, isolated worlds, chat, disconnects and rejoining.

This build retains the 0.0.91 protocol. Use matching builds on all PCs. See KNOWN-ISSUES.md for open validation.
