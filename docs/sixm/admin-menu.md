# In-game admin menu

SixM v0.6 ships an in-game moderation menu as a stock resource,
[`resources/[sixm]/adminmenu`](../../resources/%5Bsixm%5D/adminmenu). It covers what txAdmin's in-game menu is
publicly described as doing (a player list, spectating, teleports, healing, freezing, noclip, warnings, kicks,
bans, announcements, weather and time), written for SixM from those public descriptions. It uses no txAdmin code
or assets. It changes no wire protocol: requests are ordinary network events, and freeze, weather and time travel
in state bags.

```
ensure adminmenu
```

Players open it with **F2** (rebindable in F8 › Settings › Server key bindings) or `/adminmenu`. The page is
the resource's [browser UI](nui.md).

## Who may do what

The server decides everything. The page only asks: a button it greys out is a hint, and the server checks every
request again with `IsPlayerAceAllowed(player, 'adminmenu.<action>')` against the server's access list
([permissions.md](permissions.md)), then checks the target and arguments.

| ACE object | Action | Moderator | Admin, host |
| --- | --- | --- | --- |
| `adminmenu.open` | Open the menu and see the player list | yes | yes |
| `adminmenu.spectate` | Watch a player | yes | yes |
| `adminmenu.goto` | Go to a player (into their routing bucket) | yes | yes |
| `adminmenu.freeze` | Freeze or unfreeze a player | yes | yes |
| `adminmenu.records` | Search [player records](player-records.md), also of players who are away, and open one | yes | yes |
| `adminmenu.note` | Add a note to a record | yes | yes |
| `adminmenu.undo` | Take back a note, warning, kick or ban (a ban also needs `adminmenu.ban`) | yes | yes |
| `adminmenu.allowlist` | Accept or refuse [who asks for the allowlist](player-records.md#allowlist-requests) | yes | yes |
| `adminmenu.warn` | Warn a player ([they must confirm it](player-records.md#warnings), at their next visit if they are away) | yes | yes |
| `adminmenu.kick` | Kick a player with a reason | yes | yes |
| `adminmenu.ban` | Ban a player (30 m to permanent) on the server's [ban list](admin.md) | yes | yes |
| `adminmenu.screenshot` | Take a screenshot of a player's screen (they see a notice; it appears on the dashboard, [screenshots.md](screenshots.md)) | yes | yes |
| `adminmenu.bring` | Bring a player to you | | yes |
| `adminmenu.heal` | Heal a living player to full health | | yes |
| `adminmenu.revive` | Bring a dead player back where they are | | yes |
| `adminmenu.noclip` | Fly through walls yourself | | yes |
| `adminmenu.announce` | Show an announcement to everyone | | yes |
| `adminmenu.weather` | Set everyone's weather (or back to normal) | | yes |
| `adminmenu.time` | Set everyone's time of day (or back to normal) | | yes |

The roles grant these by default (`nodes.moderator`, `nodes.admin`; the host has everything). The moderator's
set mirrors the [dashboard](dashboard.md)'s moderator ceiling: look, use the records, warn, kick, ban and take screenshots, nothing
that changes the world or heals. Players have none. Change it with ACE lines as usual; deny wins:

```
add_ace group.moderator adminmenu.ban deny          # moderators may not ban from the menu
add_ace group.vip adminmenu.open allow              # a group that may look but do nothing else
add_principal identifier.sixm:0123456789abcdef0123456789abcdef01234567 group.admin
```

Grant roles to `sixm:` identifiers, not names (see [permissions.md](permissions.md#identity)). An admin whose
right is taken away while flying loses noclip within 4 seconds.

The menu itself needs `command.ban`, `command.unban`, `command.clientkick`, `command.player.find`, `show`, `note`, `warn` and `undo`,
`command.allowlist.requests` and `command.screenshot`, which `resource.adminmenu` has by default. Take one away with
`remove_ace resource.adminmenu command.ban allow`, and the menu says that the server doesn't let it.

## Audit

Every request, allowed or refused, is one line in `sixm-audit.log` and on the dashboard's Audit page, whether
the dashboard runs or not:

```
1766214000	player:Kim #3 sixm:0123…4567	adminmenu kick	ok	#5 "Sam" sixm:89ab…cdef: spam
1766214004	player:Sam #5 sixm:89ab…cdef	adminmenu heal	denied	needs adminmenu.heal #5 "Sam"
```

The operator is the player who asked (name, server ID and `sixm:` identifier); the action starts with the
resource's name, so one resource can't pose as another. A burst of more than 20 requests in 10 seconds from one
admin is refused, with one audit line for the burst.

## Cheat detection

The server's [cheat detection](anticheat.md) leaves an admin alone only while the menu moves them on purpose: a
"go to" or "bring" exempts the moved player's speed and teleport checks for 10 seconds, and noclip exempts the
admin in 10-second grants the server renews every 4 seconds while it stays on and the admin keeps the right.
The same jump or flight without the menu is found as usual. Healing and reviving are done by the server, which
holds players' health, so they never look like a cheat. `anticheat.bypass` is separate and still only logs.

## What players see

- **Frozen**: their character is held in place until unfrozen (state bag `adminFrozen`).
- **Warned**: SixM's own [warning window](player-records.md#warnings) with the moderator's name and reason, until the player holds
  the key that confirms it. The list shows how many warnings each player has on record. Counts from before player records
  (`warns:<identifier>` in the resource's KVP) aren't carried over.
- **Kicked or banned**: the server's usual removal and refusal messages with the reason ([admin.md](admin.md)). Who did it is on
  the player's record and in the logs.
- **Announcements**: a banner at the top of the screen for 10 seconds and a chat line.
- **Weather and time**: held on every client until an admin sets them back to normal (`GlobalState.adminWeather`,
  `GlobalState.adminTime`).

Noclip keys: W/S forward and back along the character's heading, A/D turn, Space/Left Ctrl up and down, Left Shift
faster. Each is its own key mapping, so players can rebind them.

## New script functions

The menu needed functions other resources can use too:

| Side | Function | What it does |
| --- | --- | --- |
| Server | `IsPlayerAceAllowed(player, object)` | FiveM's native: whether the player holds the ACE object, through roles, groups and identifiers, deny winning. Unknown players are refused. |
| Server | `SetEntityHealth(ped, health)` | On a living player's ped, 1 to 200 (SixM's server holds health; players hear it). |
| Server | `SixM.RevivePlayer(player)` | Brings a dead player back where they are, at full health, with no respawn delay. |
| Server | `SixM.ExemptPlayerMovement(player, seconds)` | The cheat checks ignore the player's speed and teleports for up to 60 seconds; 0 ends it. For scripts that move players on purpose. |
| Server | `SixM.AuditLog(player, action, outcome, detail)` | One audit record (`outcome` is `ok`, `denied` or `failed`; `player` 0 for the server). |
| Client | `FreezeEntityPosition(entity, toggle)`, `IsEntityPositionFrozen(entity)` | Holds an entity, the player's ped too. While held, `SetEntityCoords` moves it there at once (no long teleport). |
| Client | `SixM.SpectatePlayer(serverId)`, `SixM.StopSpectating()`, `SixM.SpectatedPlayer()`, `NetworkIsInSpectatorMode()` | Watches another player. Other players' peds have no script handles in SixM yet, so it takes the server ID; `NetworkSetInSpectatorMode(false)` stops. |

JavaScript scripts get them too (typings in `crates/sixm-js/types`).

## What differs from txAdmin, and why

- **No web panel inside the game.** Moderation from a browser is the [dashboard](dashboard.md); the menu is the
  in-game half.
- **Spectating needs GTA VI's camera.** The camera isn't mapped for build 1.0.2.1, so in the game the Spectate
  button says it isn't available and suggests Go to. It works against the mock game and will in the game once the
  camera is mapped.
- **Revive.** The server brings the player back and its game gets it up where it lies ([weapons.md](weapons.md#in-the-game)).
  Not verified in game. If that call is off in the game, the player follows GTA VI's own respawn.
- **Freeze and noclip** hold the character by putting it back every frame. How that looks in GTA VI (animations,
  falling) is still to check in game.
- **Bans** go on the server's own ban list by `sixm:` identifier and are enforced at admission, so they hold after
  restarts and under any name.

## Tests

- [Session tests](../../server/tests/session/adminmenu.rs), with the real server, resource and links: a player
  can't open the menu or act, a moderator is refused heal, bring, noclip, weather, time and announcements and may
  freeze, warn and kick; every request is one audit record; an admin heals, revives the dead, bans (on the ban list,
  player removed), sets weather and time and announces; a teleport and 20 s of noclip through the menu find
  nothing, the same moves without it are found. A moderator finds a player who left, adds a note, warns, bans, and answers an
  allowlist request; one without `adminmenu.ban` can't lift the ban, and a player sees no records.
- [Mock-game tests](../../crates/sixm-lua-client/tests/adminmenu.rs) for the client script: noclip holds and flies
  with its keys, teleports, freeze from the state bag, heal, weather and time, announcements,
  spectating and its fallback, and everything let go when the resource stops.
- `cargo test -p sixm-lua --test runtime ace_checks` for `IsPlayerAceAllowed` and `SixM.AuditLog`.

**Not verified in game yet.** To check on a VODKA PC: F2 opens the menu and Esc closes it; the player list
updates; go to and bring land on the ground; freeze holds a player; noclip flies and stops cleanly; the Records
page searches and opens a player; weather and time change and return.
