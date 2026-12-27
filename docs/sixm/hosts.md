# Game hosts: VODKA, larp and LarpMoreBetter

Host reporting started in protocol 29. A *host* here is the program that runs the game on a player's PC and loads SixM. SixM supports
[VODKA](https://github.com/skuza-oss/vodka), larp and LarpMoreBetter. Players on different hosts can share a
server. Code: [the client's host profiles](../../client/src/sixm/host.rs), [the launcher](../../launcher/src/larp.rs),
[the server's rule](../../server/src/hosts.rs), tests in [session::hosts](../../server/tests/session/hosts.rs).

Mixed sessions have been tested with bots that report each host. SixM's current client has
not been run under larp. The [check list](#in-game-check-list) says what to look at.

FiveM's nearest feature is [`sv_enforceGameBuild`](https://docs.fivem.net/docs/server-manual/server-commands/), which
puts every player on one game build. SixM can't switch a player's game build. It checks it instead.

## For players

1. Extract the chosen host into a persistent folder, set up the game and start it once without SixM.
   Close the game and host launcher before joining. Running a launcher directly from an archive
   can leave settings, saves and shortcuts pointing into a temporary extraction folder.
2. In the SixM launcher, open **Settings > Game** and choose that program's folder: VODKA's holds `vodka.exe` and
   `vodka-launcher.exe`, larp's holds `series-s.cmd` and `bin\larp.exe`.
   For LarpMoreBetter choose the folder containing `larp-launcher.exe`, `lmb.toml` and `bin\larp.exe`.
3. Join as usual. With VODKA, press **Play** in its launcher. With larp the game starts at once, as the console you
   chose in **Settings > Game** (Xbox Series S or X).
   Turn off **Clean Session** in LarpMoreBetter before joining. It skips all mods, including SixM.
   SixM checks this setting and leaves your profile unchanged.
   With LarpMoreBetter, SixM runs `larp-launcher.exe --play`. Change the game folder and console
   in LarpMoreBetter. SixM reads `[meta].game_dir` and leaves the profile and CPU choice to the host.
   Direct split launches and plain launches through SixM require the older larp scripts.

Every player and the server still need the same SixM build. `Join-Vodka.cmd` is for VODKA only.

If SixM doesn't know your version of the game, it stays off, says so on screen and in its log, and
changes nothing in the game. It works with game version 1.0.2.1.

## For server owners

Everyone may join unless you say otherwise. In `server.cfg` or the console:

```
# Only VODKA:
set sixm_allowedHosts "vodka"
# VODKA, and larp with this game version:
set sixm_allowedHosts "vodka, larp@1.0.2.1"
# Include LarpMoreBetter as a distinct host.
set sixm_allowedHosts "vodka, larp, larp-more-better@1.0.2.1"
# Everyone (the default):
set sixm_allowedHosts ""
```

- Names are `vodka`, `larp` and `larp-more-better`. A program SixM doesn't know reports `other`. At most 16 entries. A value that makes no
  sense is refused: the console keeps the old one, and a server with a mistake in `server.cfg` doesn't start.
- It applies at once to new joins in every routing bucket. Players who are already in, or
  waiting in the queue, aren't checked again.
- A refused player reads why: `This server only allows games running on vodka. Yours runs on larp 1.3.1, game 1.0.2.1.`
- `exe_sha256` in `sixm-server.toml` allows a single program file, so it shuts out the other host. Leave it empty for
  mixed sessions.
- `status`, the join line in the log and the dashboard's Players page ("Runs on") show each player's host, its version,
  the game version and whether the mod loader for [add-ons](addons.md) is there.

**The game reports this itself.** A changed client can claim any host, so use the rule for compatibility, never as
protection. [Cheat detection](anticheat.md) doesn't rely on it.

What is sent: the host's name and version (or the first 8 digits of its program's checksum when the file has no
version), the game version and the add-on flag. It goes over the encrypted channel, after the server has proved its key.

## What differs

LarpMoreBetter 0.8.1 uses `bin\larp.exe` or `bin\larp-znver5.exe` on Zen 5.
SixM recognizes the shared executable by the adjacent installation's launcher and
`lmb.toml`. The DLL goes into the installation's `mods` folder. Saves use the
larp data layout. SixM leaves the frame hook disabled on this host.

**Experimental support.** In the [0.8.1 Windows run](evidence/2026-12-24-lmb.md),
the client entered the world and exchanged player states. Dedicated bodies
failed validation at `LOCK_ENTER`: this host replaces the game's `Lock_Enter`
with its own through a jump at the function's start ([addresses compared](evidence/2026-12-26-lmb-menus.md)).
SixM accepts that jump only when it leads into the host's program and the rest
of the function is as expected. Bodies and the F8 menu [work with it](evidence/2026-12-27-lmb-sixm7.md). The launcher defaults to the name and
distance overlay on LarpMoreBetter. Set `SIXM_OVERLAY=0` in extra settings
to turn it off. A marker does not confirm a spawned body.

| | VODKA | larp |
| --- | --- | --- |
| Program | `vodka.exe`, started from `vodka-launcher.exe` | `bin\larp.exe`, started by `series-s.cmd` or `series-x.cmd` |
| Game settings | In VODKA's launcher | In the SixM launcher: game folder and console |
| Mods folders | `mods` | `mods` and `bin\mods` |
| Mods folders, both | `%LOCALAPPDATA%\larp\mods` and `LARP_MODS_DIR` | the same |
| Mouse look | Always hooks the game's look function, so SixM never does | Hooks it only with `LARP_MOUSE_CAMERA`. SixM can hook it with `SIXM_GAME_THREAD=1`, if its code is unchanged |
| Closing the game | Ends its process at once. SixM says goodbye to the server first | May end normally. SixM says goodbye then too |
| Conflicting mods | The launcher moves them out of `mods` | Also out of `bin\mods`. In `%LOCALAPPDATA%\larp\mods` it asks you to |
| Host log with `-IncludeRaw` | VODKA's launcher log | `logs\play.log` |
| Add-ons | With [the mod loader](addons.md) | The same |

The game code is the same on both, so SixM uses the same addresses. The larp column comes from its source and public
pages ([research notes](../research/larp-host.md), larp 1.1.6). Newer versions haven't been checked.

A feature that only one host has is reported as a feature bit, and the server treats the player accordingly. Add-ons
are the only one so far. A player without the mod loader can be in the same world, but doesn't see the server's own models.

## Adding a host or a game version

- **A host** is one `Profile` in `client/src/sixm/host.rs`: its program, the name of the game module it maps, its mods
  folders and whether SixM may hook the look function. The launcher needs to find its folder and start it
  (`launcher/src/larp.rs`, `launcher/src/join.rs`).
- **A game version** is one `Build` in the same file, with code to recognise it by, and its own address for everything
  SixM calls or reads. Without those addresses, don't add the version: SixM would write to the wrong places.
- Raise the protocol only when what is sent changes. A new name or version needs no new protocol.

## Tests

- Session tests with encoded packets: players on both hosts join, one of them late, share a car and an add-on car, and
  hurt each other under 10% loss and reordering. The rule changes while the server runs, holds in every routing bucket
  and checks a player who comes back on another host. The previous protocol is refused in its own version.
- 2026-12-23, Linux, real UDP on one machine: a `vodka` bot with add-ons, a `larp` bot and a late `larp` bot shared a server.
  After `set sixm_allowedHosts vodka`, a new `larp` bot was refused with the text above and the others stayed.
- The launcher's larp path has unit tests with a made-up larp folder, and its window was checked on Linux.

To pose as a host with the test client:

```
revived-bot --server 127.0.0.1:7777 --name Ari --game-host larp/1.3.1@1.0.2.1
revived-bot --server 127.0.0.1:7777 --name Kim --game-host vodka/0.8.1@1.0.2.1+addons
```

## In-game check list

Run it once on larp and once on VODKA, against a server on the same PC with one bot posing as the other host. Record the commit, the
host's version and the results in [the evidence folder](evidence/history.md).

**On larp**

1. **Settings > Game** finds the larp folder, shows the game folder and starts the chosen console.
2. SixM's log (in the launcher under **Sessions**) says `runs on larp <version>, game 1.0.2.1`, and the server's `status` shows the same.
3. You spawn, see the bot walk and drive, and the bot's log shows you moving.
4. Look around with the mouse, then again with `LARP_MOUSE_CAMERA=1`. Both feel as they do without SixM.
5. SixM's menu (F8), chat and name tags show over the game, also after a resize and in full screen.
6. Close the game normally, then again with Alt+F4. Both times the server logs `leave` at once and not after 10 seconds.
7. On a server with `mods_default = "warn"`, a mod in `mods` and one in `bin\mods` are both listed.
8. With the mod loader in place, `status` says `add-ons`, and a server's add-on car shows.
9. **Create diagnostic ZIP on Desktop** reports session counts without paths or names. Only `-IncludeRaw` includes `play.log`.
10. After `set sixm_allowedHosts vodka`, a new join is refused with the reason, in the game and in SixM's log.

**On VODKA**

1. Points 2, 3, 5, 6 and 8 above, with `runs on vodka <version>`.
2. Mouse look feels as it does without SixM, also with `SIXM_GAME_THREAD=1`, and SixM's log says
   `game-thread hook: not used on VODKA`.
3. Check the diagnostic ZIP for timing and session counts. Only `-IncludeRaw` includes VODKA's log.
4. After `set sixm_allowedHosts larp`, a new join is refused with the reason.
