# SixM known issues

## Unreleased

- **Node.js packages.** Server JavaScript isn't Node.js: ES modules, native add-ons, WebSockets, `zlib`, ciphers and `Intl` are missing, so
  discord.js, express, luxon and better-sqlite3 don't run ([list](nodejs.md#packages-that-were-tried)).
- **Files.** `io` and `fs` read another resource's files only with [`add_filesystem_permission`](files.md#other-resources-files). FiveM
  allows reading without it. They work on the server's own thread, so a slow disk holds up the server.
- **Proxies and join forms** haven't been [checked in the game](proxies.md#to-check-in-game). Cloudflare Spectrum in front of the game port is untested. A server
  behind a proxy can't be in a directory without showing its own address. A join form needs WebView2.
- **World sync.** Clients can't ask for ownership of an entity. Entities and their state bags are culled by distance only with
  [`scoped_sync`](scoped-sync.md). [Saved entities](saved-entities.md) come back after a restart without animations
  and attachments.
- **Vehicle damage, parts, plates and fuel** haven't been [checked in the game](vehicles.md#in-the-game). Only the owner's game
  decides a car's damage. FiveM's mod numbers, extras, liveries and towing are missing ([differences](vehicles.md#differences-from-fivem)).
- **Game sessions of 2026-12-27** ([first](evidence/2026-12-27-lmb-sixm7.md), [second](evidence/2026-12-27-lmb-weapons-weather.md)).
  On one LarpMoreBetter PC giving weapons, weather, seating players and typing in chat work. Cars made by SixM didn't drive,
  taking a weapon away did nothing, and chat didn't show while playing. All three are fixed in code since; the fixes haven't
  run in the game yet.
- **LarpMoreBetter's keys.** F5 switches its on-foot mode, in which cars don't take the gas, and Backspace opens its frame
  generation menu, which takes the keyboard. Press the same key again to undo either.
- **Street race route.** `hamlet-sprint` starts beside the road. [Record a route](race.md) of your own until it is replaced.
- **GTA V weapon names.** GTA VI doesn't know `weapon_pistol` and the 51 others tried. Use the game's own hashes: the client log
  lists them when scripts start (`scripts: the game's weapons`).
- **Armor.** The game's armor commands don't read armor, so `SetPedArmour` counts on the server but doesn't show in the game.
- **`SetPlayerModel`.** The new body wasn't drawn in that session. New bodies now get [their model's clothes](clothing.md#clothes-of-new-peds),
  which should fix it; that hasn't run in the game yet.
- **Loading screens.** The handover data, `loadscreen_cursor` and the keys and mouse going to the loading screen haven't been seen in
  the game. SixM opens the page once the player is admitted, and it takes keys only in the world.
- **Owner settings.** `sv_filterRequestControl`, `sv_authMinTrust` and rate limits for things SixM doesn't have say so when they are set and
  change nothing ([settings](console.md)).
- **Player console, client figures and profiler** haven't been [checked in the game](player-console.md#to-check-in-game). `connect` takes
  addresses, not invite codes, and can't load another server's add-ons without a restart of the game. Packet loss is measured only on
  the way to the player.
- **Player records.** The warning window hasn't been [checked in the game](player-records.md#to-check-in-game). A game that crashes and is
  back before the server noticed shows a waiting warning up to 30 seconds late. Deleting a record doesn't change logs and backups.
- **Clothing from scripts** hasn't been [checked in the game](clothing.md#to-check-in-game). FiveM's clothing numbers do nothing until
  the server's owner fills in a [table](clothing.md#fivems-numbers), and hair and faces can't be changed.

## Experimental 0.0.92-sixm.7

- **Not verified in game.** Nobody has loaded this build's client in GTA VI, and it is the first with Microsoft's C++ runtime
  built in. Earlier test builds of this version ran on one PC ([VODKA](evidence/2026-12-23-vodka-first-session.md),
  [LarpMoreBetter](evidence/2026-12-26-lmb-menus.md)). The [feature comparison](FEATURE-PARITY.md) gives the evidence per feature.
- **Two PCs.** Two people on two PCs, a clean Windows PC with the game and long sessions with real players are untested.
- **Matching versions.** Players, server and bots need the same release. Every [protocol change](../protocol.md) refuses others.
- **Unsigned programs.** The programs have no Windows code signature, so SmartScreen or an antivirus may
  warn about them. Compare the ZIP's SHA-256 with the release page before you run anything.
- **Updating.** The launcher offers this prerelease only under **Settings > Updates > Test builds**. Launchers up to 3.0.7
  refuse it: download the ZIP by hand once and extract it into a new folder. There is no signed [server update](updates.md)
  list yet, so update servers by hand.
- **Browser UI on VODKA.** Two starts with the browser UI on crashed VODKA 0.9.1. The browser now starts later, which worked on
  LarpMoreBetter but hasn't been tried on VODKA. If the game crashes at the start, add `SIXM_NUI=0` to the launcher's extra settings.
- **LarpMoreBetter 0.8.1.** Turn off Clean Session to load SixM. Three sessions reached the
  world, two of them with the browser UI on. The host replaces the game's `Lock_Enter`, so SixM's check turned off
  player bodies, the F8 menu, health and clock readings, and scripts' weather, time, freeze and noclip. SixM now accepts
  that exact change. The fix hasn't run in the game yet.
- **Browser UI.** The example HUD and the admin menu draw over the game, take the mouse and keyboard and give them
  back ([test results](evidence/2026-12-26-lmb-menus.md)). The loading page still needs checking in the game.
- **Players on larp.** VODKA and larp players can [share a server](hosts.md). This has been tested with bots only: SixM's
  current client hasn't run under larp, and the newest larp version checked is 1.1.6. Players' games report their
  own host, so `sixm_allowedHosts` is for compatibility and not protection. `Join-Vodka.cmd` is for VODKA only.
- **One game version.** SixM works with game version 1.0.2.1 and stays off on any other.
- **Add-ons.** [Server vehicles, maps and clothing](addons.md) need a separate mod loader and a launcher setting, and
  haven't been seen in game. New vehicle and clothing names and custom audio don't work yet.
- **Server identity.** The first join of a server that isn't in a directory is only as safe as the network, unless you
  compare its key with the host's ([server identity](server-identity.md)). Files over TCP are signed, not encrypted. The changed-key
  message in game hasn't been seen there.
- **Bulk lane.** Script downloads and latent events have been measured only with bots and simulated links. A line whose
  queue is shorter than a server tick (50 ms) carries them at 40 to 60% of its speed ([measurements](CAPACITY.md)).
- **In-world pages.** Pages drawn on screens in the world show through walls and peds, because SixM's overlay draws them
  and can't see the game's depth. They need the overlay (`SIXM_OVERLAY=1`), and the game's own textures can't be
  replaced ([browser UI](nui.md#in-world-pages)). Not verified in game.
- **Pickups.** Only server scripts can make [pickups](pickups.md). Not verified in game.
- **Weapons and health.** The game client applies the server's weapons, ammo, health and armour, but nobody has seen it in
  GTA VI yet. The armour call was corrected from public databases, not from the game. Grenades, rockets and
  explosions are sent to the server and shown to others, but nobody has seen that in GTA VI either
  ([weapons](weapons.md#grenades-and-rockets)). Another player's explosion doesn't damage your car.
- **Vehicles, peds and props from the server.** They now [appear in the players' games](entity-sync.md), but nobody has seen
  that in GTA VI. A ped's tasks, clothes and weapons, and a vehicle's colours, tuning and damage, aren't sent for them.
  Clients can't ask for ownership.
- **Player control.** Server scripts can move, freeze and change players, but nobody has seen it in GTA VI yet. Taking the
  controls away is off in the game ([limits](player-control.md#limits)).
- **Backups.** A [backup](backups.md) holds the server key and passwords and isn't encrypted. Restoring needs a restart of
  the server. Not tried on a server with real players.
- **Scripts and commands.** A resource that uses `ExecuteCommand` for built-in commands needs an
  [`add_ace` line](permissions.md#resources) since this version. The log shows which.
- **Remote console.** [It](console.md#remote-console) sends its password unencrypted, like every `rcon`. Leave it to the server's own
  machine, a VPN or an SSH tunnel. No third-party rcon program has been tried.
- **Failed restarts.** The copy that comes back has its own scripts, but files sent to players come from disk
  ([details](resources.md#starting-and-stopping)).
- **Event order.** Latent and ordinary events keep no order between them ([scripting](scripting.md)).
- **Example resources.** The [stock resources](stock-resources.md) are built into the server's Setup page. The examples and the
  street race aren't in the ZIPs: copy them from `resources` in the release's source code download.
- **Overlay.** On VODKA and larp the launcher starts the game with SixM's overlay off, so scripts' markers and drawn text don't
  show unless you add `SIXM_OVERLAY=1` to the launcher's extra settings.
- **C#.** Only [server scripts](scripting.md#c) can use C#, and the host needs .NET 10. The Linux archive has no C# host.
- **QBCore and ESX.** Their cores start and save players in a [database](database.md), tested with a bot. Resources that need
  GTA V content don't work, and hair and faces from `skinchanger` are kept but not shown.
- **Large servers.** 128 players were tested with bots on one PC only ([upload per size](CAPACITY.md)).
- **World state.** Entities that scripts create don't survive a server restart.
- **Sounds.** Synced script sounds reach players' games but don't play: no audio function is
  identified for this game version yet ([details](sounds.md)).
- **Text box.** The [on-screen text box](scripting.md#text-input-and-language) takes the keyboard but not a
  controller, which still moves the player while it is open. Input methods were not tested.
- **Client mods.** The [client mod policy](client-mods.md) trusts the list a player's own game reports. It is not
  cheat protection.
- **Not built yet.** Discord linking and full vehicle tuning.

## Experimental 0.0.92-sixm.6

- **Not verified in game.** This build has not been played in GTA VI. Features added since
  0.0.91-sixm.4 pass automated tests with encoded sessions, bots and mock games. Most have not been
  watched in GTA VI. Each guide lists what to check, and the [feature comparison](FEATURE-PARITY.md)
  gives the evidence per feature.
- **Two PCs.** Two people on two PCs, a clean-machine install and long sessions with real players are untested.
- **Updating from an older launcher.** Launchers up to 3.0.7 refuse this archive ("unexpected executable"). Download the
  ZIP by hand once and extract it into a new folder.
- **Matching builds.** Use a server, client and bots from the same release or commit. Every
  [protocol change](../protocol.md) refuses other builds.
- **Unsigned programs.** The programs have no Windows code signature, so SmartScreen or an antivirus may
  warn about them. Compare the ZIP's SHA-256 with the release page before you run anything.
- **Updates.** This is a prerelease: the launcher offers builds like it only under **Settings > Updates >
  Test builds**. There is no signed [server update](updates.md) list yet, so update servers by hand.
- **Resources.** The ZIPs hold no [stock resources](stock-resources.md) or examples. Copy `resources` from the
  release's source code download.
- **Overlay.** The launcher starts the game with SixM's overlay off, so scripts' markers and drawn text don't show
  unless you add `SIXM_OVERLAY=1` to the launcher's extra settings.
- **Linux server.** Its archive has no C# host. Lua and JavaScript resources work.
- **World sync.** Client-requested ownership, culling of entities and state bags by distance,
  and state that persists across restarts are open. Clients have no entity state bags.
- **Sounds.** Synced script sounds reach clients but don't play: no audio function is
  identified for this game build yet ([details](sounds.md)).
- **HTTP.** [Script HTTP](http.md) is tested on loopback only, not behind public HTTPS.
- **C#.** Only [server scripts](scripting.md#c) can use C#, and the host needs .NET 10.
- **Not built yet.** Discord linking and full vehicle tuning.
- **Client mods.** The [client mod policy](client-mods.md) trusts the list a player's own game reports. It is not
  cheat protection, and the list has not been verified in game.

## Experimental 0.0.91-sixm.4

- The v0.1 gate is now a one-PC test with bot partners, and it remains open. Remote driving,
  passenger seats, animation, NPC consistency, appearance after handoff and duplicate body
  cleanup need visual checks in game. How a second game draws the local player is not
  verified until separate-PC testers run the v1.0 ledger check.
- The server allows up to 128 players, 16 by default. Bots on one PC filled it over loopback
  ([capacity](CAPACITY.md)), which does not establish what real players, games and home lines manage.
- In a crowd of more than about 30, distant players are sent less often and shown up to half a second late.
  How that looks in game is not checked.
- Players behind one public address share per-address limits (16 waiting to join, 4 asset downloads), so many
  players on one line may join in turns.
- Streaming is opt-in. Distant movement at 5 Hz could freeze under packet loss: one lost
  snapshot left a 400 ms gap, beyond the 250 ms extrapolation limit. Fixed on main (protocol 4):
  streamed-out players are drawn further behind with longer extrapolation. Before the unreleased
  scheduling fix, distant players were sent every 250 ms on real servers. Recently retired
  session IDs are filtered in memory, without a persistent handshake generation.
- Bucket assignments use self-selected names. Use separate servers for separate access
  policies. Discovery can expose player names when buckets are disabled. Server logs
  include network addresses. Review logs locally and redact identifying data before sharing.
- VODKA 0.7.0 is the recorded host target. Keep the game-thread hook disabled.
  F8 can change the driving camera and Backspace may activate an add-on overlay.
- Updating from sixm.3 to sixm.4 and rolling back passed from the launcher window on one
  PC, including a resumed Restart with Git's Unix tools ahead of Windows on PATH.
  Launchers up to 3.0.5 call `find` and `timeout` by name during Restart: with Git's
  `usr\bin` first on PATH, the old launcher stays in place without an error. Updating to
  3.0.6 still runs that older swap, so start the old launcher with a plain Windows PATH.
  Backups that 3.0.5 made after a 3.0.4 or older update can hold a stale
  `SHA256SUMS.txt`; 3.0.6 leaves it out of new backups. Clean-machine
  installation and save recovery still need end-to-end validation. Keep the previous
  install and backups.
- That release has no public listings, voice, scripting, downloadable resources, browser UI or
  dashboard. Do not deploy it as a public service.
