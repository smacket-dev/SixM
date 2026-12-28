# Parity review against FiveM's public documentation, 2026-12-27

- **SixM:** main at `3ea9ad0` (protocol 34) with the changes of the pull request that brought this page.
  The rows for interest management, late joins, state bags and routing buckets were compared again at `5015fdf`, which changed them.
- **FiveM:** the public [documentation text](https://github.com/citizenfx/fivem-docs) at commit
  `7b1fd1df63e1ef0eb94ebbe99ee2d54f3473af69` of 2026-12-23, read in full except the lists of GTA V assets. Its pages are what
  [docs.fivem.net](https://docs.fivem.net/docs/) shows. Only documentation was read, never FiveM's code.
- **Method:** each row of [FEATURE-PARITY](../FEATURE-PARITY.md) was compared with the pages it answers to and with SixM's code
  and tests. Then the list of pages, and the lists of commands, settings,
  events and functions, were checked for something no row covers. Levels follow [PROGRESS-SCORE](../PROGRESS-SCORE.md).
- **Not verified in game.** This compares documents, code and tests. It ran no game and no FiveM server.

"Same" means nothing the docs show is missing or works differently for players, owners or script authors. It says nothing about
proof in the game, which the row's level does. "Differs" names what a FiveM user would notice.

## What changed with this review

| Before | Now, as documented |
| --- | --- |
| `sv_maxclients 48` in `server.cfg` was refused | `name value` sets a convar that exists or one of FiveM's settings, with the rights `set` needs. Settings with no use here say what to do instead, and with `set` too. |
| A comment after a command was an error | `add_ace group.admin command allow # everything` works in files |
| No `say` | `say Hi, everybody!` from the console speaks in the chat |
| A chat line's or mode's `seObject` did nothing | Only players with that ACE object use the mode and get the line |
| A chat mode's `cancel()` was ignored when no hook was registered | The line stops |
| No `onResourceStarting`, `onPlayerBucketChange` or `onEntityBucketChange` | All three; canceling the first stops the start |
| `playerDropped(reason)` | `playerDropped(reason, resourceName, clientDropReason)`, the last always 0 |
| `RegisterCommand` returned nothing | It returns an ID for `UnregisterCommand` in Lua, JavaScript and C# |
| A latent event at 0 bytes a second had no limit | 0 or less is 25,000 bytes a second |
| No `slerp`, `inv`, `vector`, `vector1`, `quat(from, to)`, `q.angle`, `q.axis`, or `cross` of a vector and a quaternion | All of them, in Lua |
| `server_only` and `this_is_a_map` had to be 'yes' or 'no' | Any value turns them on. 'no' and 'false' still mean no, which is SixM's own rule. |

Levels raised: NPCs and traffic, Chat, and Server scripts (Lua), from Partial to Code. Each is implemented and tested, and what
it lacked now has its own row or was done already. Levels lowered: Scripted animations and attachments, and Synced sounds, from
Code to Partial, because the released game client plays neither animations nor sounds. Twelve new rows lower the score too.

## Tests

On Linux, with the .NET SDK and MariaDB: `cargo test --workspace --exclude revived` (1,670 tests) and `cargo test -p revived --lib`
(144 tests) passed, after merging `5015fdf`. In an earlier run two full-speed latent tests failed because they used rate 0 for "no limit"; they now name a very high rate.
Nothing was run on Windows or in the game.

## Every row

### Joining and playing (0.1)

| Row | FiveM | Verdict | What differs |
| --- | --- | --- | --- |
| [Install and join](../FEATURE-PARITY.md) | [docs](https://docs.fivem.net/docs/client-manual/installing-fivem/) | Same | A launcher starts the game and joins. GTA VI needs a host such as VODKA. |
| [Dedicated hosting](../dedicated-server.md) | [docs](https://docs.fivem.net/docs/server-manual/setting-up-a-server-vanilla/) | Differs | Unpack, write `server.cfg`, start. The port is in `sixm-server.toml`, not `endpoint_add_*`, and no licence key is needed. Since this review every line of FiveM's example `server.cfg` is understood; `basic-gamemode`, which it starts, has to be supplied. |
| [Admission](../joining.md) | [docs](https://docs.fivem.net/docs/scripting-reference/events/list/playerConnecting/) | Same | Refusals carry a reason. SixM adds a password. |
| [Timeout and recovery](../monitoring.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/) | Differs | `sv_clientConnectedTimeoutMilliseconds` and its kin are fixed at 10 s. |
| [Names, spawn and removal](../stock-resources.md) | [docs](https://docs.fivem.net/docs/scripting-manual/networking/ids/) | Differs | IDs are reused, as in FiveM for GTAV Enhanced; Legacy counts up. |
| [Motion and animation](../stance.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | A crouched player who walks shows upright. |
| [Vehicles and passengers](../vehicles.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | Two players in one shared car is not shown in game yet. |
| [Appearance](../../protocol.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Same | Clothes and vehicle colours reach late joiners. |
| [Clock and weather](../FEATURE-PARITY.md) | [docs](https://docs.fivem.net/docs/cookbook/2020/11/27/routing-buckets-split-game-state/) | Differs | The server holds the clock and weather. In FiveM a resource does it. |
| [NPCs and traffic](../population.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | Off until the owner turns it on (`onesync_population` is on). One player's game hosts an area's traffic. Level raised. |
| [Chat](../stock-resources.md) | [docs](https://docs.fivem.net/docs/resources/chat/) | Differs | Plain text only: templates, colours, the suggestion list and the mode picker don't draw. Added here: `say`, and `seObject` limits who reads a line. Level raised. |
| [Diagnostics and recovery](../TESTING.md) | [docs](https://docs.fivem.net/docs/support/client-issues/) | Differs | Own logs and crash reports; full client dumps are missing. |

### Shared world (0.2)

| Row | FiveM | Verdict | What differs |
| --- | --- | --- | --- |
| [Network identity and lifetime](../entity-sync.md) | [docs](https://docs.fivem.net/docs/scripting-manual/networking/ids/) | Same | Nothing the docs show. |
| [Creation, ownership and migration](../entity-sync.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | Client scripts can't make network entities or ask for ownership. Lockdown is set for each bucket, not by `sv_entityLockdown`. |
| [Authority and validation](../anticheat.md) | [docs](https://docs.fivem.net/docs/developers/server-security/) | Differs | No settings for rate limits by kind, `sv_filterRequestControl`, `block_net_game_event`, `sv_requestParanoia` or `sv_authMinTrust`. |
| [Interest management](../scoped-sync.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | Off until the owner sets `scoped_sync`. Then players, entities, entity state bags and ambient looks go only to players in scope. |
| [Interpolation and packet loss](../../protocol.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Same | Nothing the docs show. |
| [Compression](../CAPACITY.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/) | Same | Nothing the docs show. |
| [Late joins and persistence](../FEATURE-PARITY.md) | [docs](https://docs.fivem.net/docs/cookbook/2020/07/10/a-quick-note-about-onesync-server-side-persistence/) | Same | FiveM leaves persistence to scripts. SixM also has [saved entities](../saved-entities.md), which come back after a restart. |
| [State bags](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-manual/networking/state-bags/) | Differs | Strict mode is `state_bag_strict` in `sixm-server.toml`, not `sv_stateBagStrictMode`. A value may take 8 KiB. |
| [World instances (routing buckets)](../routing-buckets.md) | [docs](https://docs.fivem.net/docs/cookbook/2020/11/27/routing-buckets-split-game-state/) | Differs | 256 buckets. Added here: `onPlayerBucketChange` and `onEntityBucketChange`. |
| [Capacity and diagnostics](../CAPACITY.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | Up to 128 players; the docs give OneSync more. |

### Gameplay sync (0.2)

| Row | FiveM | Verdict | What differs |
| --- | --- | --- | --- |
| [Weapons and damage](../weapons.md) | [docs](https://docs.fivem.net/docs/scripting-reference/events/server-events/) | Differs | The game client doesn't report projectiles and explosions yet. |
| [Explosions, fire and effects](../effects.md) | [docs](https://docs.fivem.net/docs/cookbook/2019/08/19/onesync-intercepting-game-events-such-as-explosions/) | Differs | Cancelable on the server, but the game client doesn't report the game's own explosions yet, so a grenade fires no `explosionEvent`. |
| [Props, pickups and doors](../pickups.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | Pickup functions are on the server only. Stale line about props removed: games show them ([entity sync](../entity-sync.md)). |
| [Boats, aircraft and trains](../vehicles.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | `CreateMissionTrain` is off: its GTA VI native isn't named. |
| [Interiors and map state](../map-state.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | More than FiveM: the server holds map state for each bucket. `CreateModelHide` is missing. |
| [Scripted animations and attachments](../animations.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | `TaskPlayAnim` does nothing in the released game client. Level lowered. |
| [Population and traffic control](../population.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/) | Differs | Set for each bucket; `onesync_population` isn't read. |
| [Wanted level and police](../wanted.md) | [docs](https://docs.fivem.net/docs/scripting-reference/onesync/) | Differs | Some functions are missing (named in the row). |
| [Vehicle tuning and handling](../vehicles.md) | [docs](https://docs.fivem.net/docs/scripting-manual/using-new-game-features/fuel-consumption/) | Differs | Mods, damage and doors aren't replicated, and there are no fuel functions. |
| [Synced sounds](../sounds.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/) | Differs | Relayed, but the game client plays none. Level lowered. |
| [Game and scope events](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-reference/events/list/) | New row | `gameEventTriggered`, `populationPedCreating`, `respawnPlayerPedEvent`, `vehicleComponentControlEvent`, `playerEnteredScope` and `playerLeftScope` are missing. |
| [Clothing from scripts](../stock-resources.md) | [docs](https://docs.fivem.net/docs/scripting-manual/using-new-game-features/collection-based-natives/) | New row | Missing. |

### Discovery and communication (0.3)

| Row | FiveM | Verdict | What differs |
| --- | --- | --- | --- |
| [Direct, LAN, favorites, recent and Quick Join](../directory.md) | [docs](https://docs.fivem.net/docs/client-manual/console-commands/) | Same | Nothing the docs show. |
| [Mixed game hosts and versions](../hosts.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/#sv_enforcegamebuild-build) | Differs | FiveM switches the player's game build; SixM admits or refuses (`sixm_allowedHosts`). |
| [Server metadata and directory](../directory.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/#sv_master1-newvalue) | Differs | Nothing is listed unless the owner asks, in a directory anyone can run. No banners or icon. |
| [Invitations](../directory.md) | [docs](https://docs.fivem.net/docs/client-manual/console-commands/) | Same | Join codes, as `connect` takes `cfx.re/join` codes. |
| [Hosting behind home routers](../hosting.md) | [docs](https://docs.fivem.net/docs/server-manual/setting-up-a-server-vanilla/) | Same | More than FiveM, whose docs have the owner forward the port. |
| [Identity, queues and moderation](../joining.md) | [docs](https://docs.fivem.net/docs/scripting-reference/events/list/playerConnecting/) | Differs | `deferrals.presentCard` shows text and returns no input. Only `sixm:`, `license:` and `ip:` identifiers. Stale line about `license:` corrected. |
| [ACE permissions and principals](../permissions.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/) | Same | All five documented commands, `resource.<name>` and `player.<ID>` principals and the [documented framework example](https://docs.fivem.net/docs/cookbook/2021/07/17/quick-note-on-using-built-in-acl-security/) work alike. The docs don't say what wins when allow and deny meet: in SixM, deny. |
| [Discord sign-in, roles and presence](../PLAN.md) | [docs](https://docs.fivem.net/docs/client-manual/console-commands/) | Missing | On hold: no outside sign-in services for now. |
| [Proximity voice and channels](../voice.md) | [docs](https://docs.fivem.net/docs/scripting-manual/voice/) | Same | The Enhanced voice channel functions and the Mumble ones. `voice_use3dAudio` and its kin are the player's settings. |
| [Voice effects](../voice.md) | [docs](https://docs.fivem.net/docs/scripting-manual/voice/#submixes) | New row | Missing. |
| [Player console and key binds](../console.md) | [docs](https://docs.fivem.net/docs/client-manual/console-commands/) | New row | Missing. |

### Resources and custom interfaces (0.4 and 0.5)

| Row | FiveM | Verdict | What differs |
| --- | --- | --- | --- |
| [Manifest and discovery](../resources.md) | [docs](https://docs.fivem.net/docs/scripting-reference/resource-manifest/) | Differs | `data_file`, level metadata and constraints such as `/gameBuild` are refused; `game 'gta5'` is refused on purpose. Changed here: `server_only` and `this_is_a_map` take any value, as documented. |
| [Lifecycle](../resources.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/#resource-commands) | Same | `start`, `stop`, `restart`, `ensure` and `refresh`, categories included. SixM also keeps the working copy when a restart fails. Added here: `onResourceStarting`. |
| [Server scripts (Lua)](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/) | Differs | `Citizen.InvokeNative` and its pointer helpers are missing. Added here: `slerp`, `inv`, `vector`, `vector1` and the other forms of `quat` and `cross`. Quaternions compare exactly, so a product that should equal another may differ in the last digit. Level raised. |
| [Scripts' own files](../scripting.md) | [docs](https://docs.fivem.net/docs/developers/sandbox/) | New row | Missing. |
| [Client and shared scripts](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-manual/introduction/creating-your-first-script/) | Differs | C# runs on the server only. |
| [JavaScript and TypeScript runtime](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-reference/runtimes/javascript/) | Differs | `addRawEventListener` throws; `deferrals` have no cards. |
| [Node.js modules](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-manual/runtimes/javascript/) | New row | Missing. |
| [Game control API (natives)](../natives.md) | [docs](https://docs.fivem.net/docs/scripting-manual/introduction/about-native-functions/) | Differs | GTA VI's natives. The list counts what is there. |
| [Key mappings](../scripting.md) | [docs](https://docs.fivem.net/docs/game-references/input-mapper-parameter-ids/) | Differs | The mouse wheel, mouse buttons 6 to 8, `NUMPADENTER` and the analog and joystick mappers aren't read. |
| [Databases](../database.md) | [docs](https://docs.fivem.net/docs/server-manual/frameworks/) | Same | FiveM leaves it to resources; SixM ships an `oxmysql` stand-in. |
| [HTTP requests and endpoints](../http.md) | [docs](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/functions/PerformHttpRequest/) | Differs | `SetHttpHandler` answers on a port of its own, off by default; private addresses need the operator's leave. |
| [Server information over HTTP](../console.md) | [docs](https://docs.fivem.net/docs/scripting-reference/convars/#server-information-convars) | New row | `info.json` and the others are missing. |
| [Reverse proxies and download mirrors](../hosting.md) | [docs](https://docs.fivem.net/docs/server-manual/proxy-setup/) | New row | Missing. |
| [Resource files](../assets.md) | [docs](https://docs.fivem.net/docs/developers/sandbox/) | Same | Nothing the docs show. |
| [Stock resources](../stock-resources.md) | [docs](https://docs.fivem.net/docs/resources/) | Differs | `enteringVehicle` and `enteringAborted` don't fire, `getMapDirectives`, `sessionInitialized` and `playerActivated` don't exist, `vehicleDisplayName` is a model number. |
| [Console commands and convars](../console.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/) | Differs | Changed here: `name value` sets a known convar and a comment may follow a command. `seta` and `list_aces` are documented for the client console only. A convar prints as `name = "value"`. `quit` works at the server's own console only. |
| [Events and exports](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-manual/working-with-events/) | Differs | Latent events return an ID. Changed here: a rate of 0 or less is 25,000 bytes a second, as documented, and `playerDropped` names the resource that dropped the player. Its third argument is always 0: the docs don't list the numbers. |
| [Runtime diagnostics](../resource-limits.md) | [docs](https://docs.fivem.net/docs/client-manual/console-commands/#resmon) | Differs | `resmon` covers the server only. The client's is in the next row. SixM also has limits FiveM doesn't. |
| [Profiler and client figures](../resource-limits.md) | [docs](https://docs.fivem.net/docs/scripting-manual/debugging/using-profiler/) | New row | Missing. |
| [Custom game mode](../race.md) | [docs](https://docs.fivem.net/docs/scripting-manual/introduction/creating-your-first-script/) | Same | Nothing the docs show. |
| [Map and screen helpers](../scripting.md) | [docs](https://docs.fivem.net/docs/game-references/blips/) | Differs | Markers are outlines, and GPS routes to blips are off. |
| [Scaleform movies](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-manual/using-scaleform/) | New row | Missing. |
| [Checkpoints and gamer tags](../race.md) | [docs](https://docs.fivem.net/docs/game-references/gamer-tags/) | New row | Missing. |
| [Text input and localization](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-reference/client-functions/) | Same | Nothing the docs show. |
| [In-world browser surfaces](../nui.md) | [docs](https://docs.fivem.net/docs/scripting-manual/nui-development/dui/) | Differs | Pages show through walls; `AddReplaceTexture` is missing. |
| [Browser UI](../nui.md) | [docs](https://docs.fivem.net/docs/scripting-manual/nui-development/) | Differs | `window.nuiHandoverData` and `loadscreen_cursor` are missing. Loading screens get `loadProgress` only. Callbacks are always strict. |
| [Add-on vehicles, maps and clothing](../addons.md) | [docs](https://docs.fivem.net/docs/game-references/data-files/) | Differs | No new names, since `data_file` can't work yet; `stream_enhanced/` isn't read. |
| [Client add-on policy](../client-mods.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/#sv_purelevel-level) | Differs | A list of allowed, warned and refused mods in place of `sv_pureLevel` and `sv_scriptHookAllowed`. |
| [Asset delivery](../assets.md) | [docs](https://docs.fivem.net/docs/server-manual/proxy-setup/) | Same | Mirrors have a row of their own. |

### Operators and developers (0.6 and 0.7)

| Row | FiveM | Verdict | What differs |
| --- | --- | --- | --- |
| [Setup and configuration](../dashboard.md) | [docs](https://docs.fivem.net/docs/server-manual/setting-up-a-server-txadmin/) | Differs | A setup page in place of recipes. |
| [Dashboard and authorization](../dashboard.md) | [docs](https://docs.fivem.net/docs/resources/txAdmin/permissions/) | Differs | Two roles with ACE in place of 26 permissions; no activity page or translations. |
| [Live administration](../admin.md) | [docs](https://docs.fivem.net/docs/server-manual/server-commands/#management-commands) | Same | `status` and `clientkick` as documented. |
| [Monitoring and recovery](../monitoring.md) | [docs](https://docs.fivem.net/docs/resources/txAdmin/) | Same | Nothing the docs show. |
| [Server updates](../updates.md) | [docs](https://docs.fivem.net/docs/server-manual/end-of-support-end-of-life/) | Same | More than FiveM, whose owners replace the files by hand. |
| [In-game admin menu](../admin-menu.md) | [docs](https://docs.fivem.net/docs/resources/txAdmin/) | Differs | No vehicle tools, direct messages, area clearing or pranks; spectating is off. |
| [Player records](../admin.md) | [docs](https://docs.fivem.net/docs/resources/txAdmin/) | New row | Missing. |
| [Screenshots and crash reports](../screenshots.md) | [docs](https://docs.fivem.net/docs/client-manual/enabling-full-client-dumps/) | Same | FiveM leaves screenshots to resources. |
| [C# runtime](../scripting.md) | [docs](https://docs.fivem.net/docs/scripting-manual/runtimes/csharp/) | Differs | Server only, without FiveM's entity classes. Added here: `UnregisterCommand`. |
| [Public SDK](../resource-starter.md) | [docs](https://docs.fivem.net/docs/scripting-reference/) | Differs | Not published. Stale "private repository" wording removed. |
| [Optional gameplay examples](../FEATURE-PARITY.md) | [docs](https://docs.fivem.net/docs/server-manual/frameworks/) | Differs | QBCore and ESX cores run; most own examples are open. |

### Production evidence (0.8 to 1.0)

| Row | FiveM | Verdict | What differs |
| --- | --- | --- | --- |
| [Performance and resilience](../CAPACITY.md) | [docs](https://docs.fivem.net/docs/support/server-debug/) | SixM only | Level kept: the bot soaks the row asked for are done. Real players are what it still needs for Done. |
| [Cheat detection](../anticheat.md) | [docs](https://docs.fivem.net/docs/developers/server-security/) | SixM only | FiveM's docs give advice; the checks are SixM's. Stale line about missing reports removed. |
| [Security and privacy](../FEATURE-PARITY.md) | [docs](https://docs.fivem.net/docs/developers/server-security/) | SixM only | Nothing the docs show. |
| [Installation and updates](../updates.md) | [docs](https://docs.fivem.net/docs/client-manual/installing-fivem/) | SixM only | Nothing the docs show. |
| [Candidate and stable release](../ROADMAP.md) | [docs](https://docs.fivem.net/docs/server-manual/onboarding-guide-fivem-for-gtav-enhanced/) | SixM only | Nothing the docs show. |

## Remaining differences, best first

Size: S is up to a day of work, M a few days, L a week or more. "Best" weighs how many FiveM resources and owners need it
against its size. None is planned until the [roadmap](../ROADMAP.md) says so.

| # | Difference | Size |
| --- | --- | --- |
| 1 | Clothing from scripts: `SetPedComponentVariation`, props, readers | M |
| 2 | Node.js built-ins and `node_modules` for server JavaScript, at least `path`, `fs` in resource folders, `crypto`, `events` and `require` | L |
| 3 | Scope events: `playerEnteredScope` and `playerLeftScope` | S |
| 4 | `info.json`, `players.json` and `dynamic.json` | S |
| 5 | Loading screens: `window.nuiHandoverData`, `loadscreen_cursor`; `GetNuiCursorPosition` | S |
| 6 | Lua `io` and `os` inside resource folders, `GetResourcePath`, `add_filesystem_permission`; `add_convar_permission` alone is S | M |
| 7 | Vehicle mods, damage, doors and fuel replicated, with their functions | L |
| 8 | Interactive Adaptive Cards in `playerConnecting` | M |
| 9 | Player console with `bind`, `connect`, `quit` and output | M |
| 10 | Profiler, client `resmon` and network figures | M |
| 11 | Player records and history, as txAdmin's | M |
| 12 | Checkpoints and gamer tags | M |
| 13 | `gameEventTriggered`, `populationPedCreating`, `vehicleComponentControlEvent`, `respawnPlayerPedEvent` | M |
| 14 | Network entities made by client scripts, and asking for ownership | M |
| 15 | Names for `TASK_PLAY_ANIM` and the audio natives, so animations and sounds play | M, needs the game |
| 16 | Voice submixes | M |
| 17 | Client C# with a sandbox, FiveM's C# entity classes | L |
| 18 | Download mirrors and proxies | M |
| 19 | Owner settings for rate limits by kind of event, `sv_filterRequestControl`, `block_net_game_event`, `sv_requestParanoia`, timeouts | S |
| 20 | txAdmin's finer permissions, activity page, translations, recipes, vehicle tools and direct messages | L, in parts |
| 21 | `data_file` and add-ons under new names | L, needs the game |
| 22 | Scaleform or what GTA VI uses instead | L, needs the game |
| 23 | Banners and an icon in the server list; the mouse wheel and the other missing key mappers | S each |
| 24 | `stream_enhanced/`, `/gameBuild`, `getMapDirectives`, `sessionInitialized`, `playerActivated`, `baseevents` on the way to a car | S each |

Items 3, 4, 5 and 19 of this list, and `add_convar_permission` of item 6, were built later the same day: [scope events](../scoped-sync.md#scope-events),
[server information pages](../server-info.md), [loading screens](../nui.md#loading-screens) and [owner settings](../console.md#limits). The tables above
show the state before that. Items 2 and 6 followed: [Node.js modules](../nodejs.md) and [files](../files.md). The current state is in [FEATURE-PARITY](../FEATURE-PARITY.md).

## Pages without a row, and why

| Pages | Why |
| --- | --- |
| Licence keys, the Cfx.re portal, Asset Escrow, Tebex, the featured list, Element Club, resource advisories, `sv_master1` | Services of Cfx.re. SixM needs no account or central service ([parity target](../PLAN.md#parity-target)). |
| FxDK, Alchemist, Catalyst | Cfx.re's own editors and programs, not the platform |
| RedM pages, `rdr3` | Another game |
| Lists of GTA V blips, controls, models, weapons, zones, speeches, radio stations and data files | GTA V's assets. SixM has GTA VI's where they are known ([natives](../natives.md)). |
| Game builds, `sv_replaceExeToSwitchBuilds`, pool sizes, `loadlevel`, `storymode`, `localGame` | They switch or start GTA V. [Game hosts](../hosts.md) cover which GTA VI may join. |
| Handling, time cycle, streaming and archetype editors of the client console | Tools for GTA V's data formats |
| Rockstar Editor, replays, `sync_start_recording`, `replay_start` | GTA V's recorder, and recordings for FiveM's own debugging |
| `game_enable...` switches (ragdoll, windscreen, petrol, doors), `sv_enableNetworkedSounds` and its kin | They turn GTA V behaviour on or off, or hold back GTA V network events |
| `sv_experimental...`, `sv_syncTickRate`, `sv_ioThreads`, `load_handshake_key`, `save_gta_cache` | Knobs of FiveM's own network code and caches |
| `sv_devMode`, console channel filters | How FiveM's console sorts its own log |
| Contributing, support, hosting providers, installing, the assets course | Not features |
| `Citizen.*Ref*`, `Citizen.SetEventRoutine` and the like, script runtimes in native code | How FiveM's own runtimes are built |
| `resource_manifest_version` and `__resource.lua` behaviour | Replaced by `fx_version` in 2019 |
| `rconCommand`, `sv_enforceSteamAuth`, `svgui` | Deprecated or removed by FiveM, or tied to Steam sign-in |

## Gate 19

[Gate 19](../ROADMAP.md#v100--stable-acceptance-ledger) asks for the matrix to be reviewed and the remaining differences
documented. This page does both, for a development build. The ledger wants its evidence against the v1.0 release build, which
doesn't exist yet, so **the gate stays open**. To close it: repeat this review on the release candidate with the documentation of
that day, starting from this page and the changes to both since.
