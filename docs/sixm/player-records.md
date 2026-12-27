# Player records

The server remembers who played on it: names used, first and last visit, number of visits, time played, and every note,
warning, kick and ban with who did it, when and why. It is built into `sixm-server` and needs no database. You use it from the
[dashboard](dashboard.md#history), the [in-game admin menu](admin-menu.md), the console, chat commands and scripts.

A record belongs to the player's proven `sixm:` identifier ([server-identity.md](server-identity.md)), never to a name.
Someone who changes their name keeps their record, and someone who takes another player's name doesn't get theirs.

**Not verified in game.** See [what to check](#to-check-in-game).

## Commands

| Command | What it does |
| --- | --- |
| `player find [text]` | Players by a part of any name they used, the start of their identifier, or an entry's code. Without text, the last to have been here. |
| `player show <player>` | One player and their history. |
| `player note <player> <text>` | A note for moderators. The player doesn't see it. |
| `player warn <player> <reason>` | A warning the player must confirm, now or at their next visit. |
| `player undo <entry>` | Takes back a note, warning, kick or ban by its code (`W-7K3F9Q`). The entry stays, marked with who undid it. Undoing a ban in force lifts it. |
| `player export <player>` | Writes everything on record to `exports/` in the server's folder, as JSON. |
| `player delete <player>` | Deletes the record. A ban stays in the ban list. |
| `allowlist requests` | Who asks for a place on the allowlist. |
| `allowlist accept <code>`, `allowlist refuse <code>` | Answers one of them. |

`<player>` is a server ID or a `sixm:` identifier. Kicks and bans go on the record whoever makes them: the console, the
dashboard, the admin menu, a script or the [cheat checks](anticheat.md).

## Permissions

Each part of `player` has its own ACE object, so `command.player.warn` lets someone warn and nothing else, and
`command.player` lets them do it all.

```cfg
add_ace group.mod command.player.find allow
add_ace group.mod command.player.show allow
add_ace group.mod command.player.warn allow
add_ace group.mod command.allowlist.requests allow
```

| Object | Dashboard moderators | Admin menu moderators |
| --- | --- | --- |
| `command.player.find`, `command.player.show` | yes | `adminmenu.records` |
| `command.player.note` | yes | `adminmenu.note` |
| `command.player.warn` | yes | `adminmenu.warn` |
| `command.player.undo` (a ban also needs `command.unban`) | yes | `adminmenu.undo` (a ban also needs `adminmenu.ban`) |
| `command.allowlist.requests` | yes | `adminmenu.allowlist` |
| `command.player.export`, `command.player.delete` | hosts only | not in the menu |
| `players.ip`: see addresses in the ban list | no | not in the menu |

Every use is written to the [audit log](dashboard.md#audit-log), refused ones too.

## Warnings

A warning covers the game in SixM's own window, over everything a resource draws, with the moderator's name and reason. To
confirm it, the player holds **Backspace**, or **View** on a controller, for three seconds. A key that was already down
doesn't count. The game goes on behind it.

- Someone who is away sees it at their next visit. So does someone who leaves without confirming. Several come one after
  the other, the oldest first.
- The record says when it was confirmed. The server takes that only from the player it was shown to, for the warning it
  showed them, and no sooner than anyone could hold the key.
- Scripts can't see, answer or hide it. Undoing the warning takes it off the screen.

A changed game client can still claim to have shown a warning. "Confirmed" means the player's game said so.

## Allowlist requests

With the [allowlist](admin.md#the-allowlist) on, a player who isn't on it is refused with a code. They give it to a moderator, who
accepts or refuses it in the dashboard (History), the admin menu (Records) or the console. The player then joins as usual.

- Trying again gives the same code. A request ends after seven days. A refused player gets no new code until then.
- One address can have five requests at a time, and the server 1,000. Beyond that players are refused without a code. The
  addresses are counted in memory and never stored.
- Requests are kept in `sixm-allowlist-requests.txt` in the server's folder.

## Privacy

```toml
player_records = true      # false: nothing is stored
player_records_days = 365  # delete a record this many days after the player's last visit (0 = never)
```

- **Kept:** the identifier, the last 20 names, first and last visit, visits, time played, and up to 200 history entries (the oldest go
  first, but a warning that waits or a ban in force only when there is nothing else).
- **Never kept:** IP addresses. An address is only in the ban list, for a ban you made on it, and shown only with
  `players.ip`. A ban on an address appears in the record without the address.
- **Off:** with `player_records = false` nothing is written, and a player is forgotten when they leave. Notes and warnings work only
  while the player is here. A file from before stays until you delete it: the server's log says where it is.
- **Export and delete:** for a player who asks what you know about them, or wants it gone. Deleting also removes it from the
  file on the disk. It does not change the audit log, the server's log, an earlier export or a [backup](backups.md), which can
  still name the player.
- Old records are looked for once an hour, starting ten minutes after the server starts or its clock changes.
- A record with a ban in force stays until the ban ends, whatever its age.

You decide what you keep about your players, and local law may ask you to tell them.

## The file

Records are in `sixm-kvp/sixm%2Fplayers.kvp`, beside what resources save, and in every [backup](backups.md) that has the stored data.
A change is written within moments, in the background. If the server or the computer stops in the middle of a write, the next start
reads everything up to that write. At most the newest change is lost, and at most five minutes of time played.

It holds up to 100,000 players or 14 MiB. When it is full, the player who was away longest and has no history
makes room. When everyone has a history, new players aren't stored, and the server's log says so.

Measured with 50,000 players on a cloud Linux machine (release build, 2026-12-27): 65 ms to open the file (4.4 MiB), at most 6 ms for a
search, and a warning is on the disk within a millisecond.

## Scripts

Each function needs the ACE object of the command it is like. Without it, the readers give `nil` and the others `false`.

```cfg
add_ace resource.mymod command.player allow
add_ace resource.mymod command.ban allow
```

| Function | |
| --- | --- |
| `SixM.FindPlayers(query, limit)` | A list of `{ identifier, name, source, lastVisit, playTime, notes, warnings, kicks, bans, banned }`. `source` is the server ID of one who is here. |
| `SixM.GetPlayerRecord(player)` | The same for one player, with `names`, `firstVisit`, `visits` and `actions`: `{ id, type, timestamp, author, reason, expiration, confirmed, revoked, revokedBy, state }`. |
| `SixM.AddPlayerNote(player, text, author)` | |
| `SixM.WarnPlayer(player, reason, author)` | |
| `SixM.KickPlayer(player, reason, author)` | `DropPlayer` with an entry in the record. Needs `command.clientkick`. |
| `SixM.BanPlayer(player, length, reason, author)` | `length` as in the `ban` command. Needs `command.ban`. |
| `SixM.UndoPlayerAction(actionId, author)` | A ban also needs `command.unban`. |
| `SixM.GetAllowlistRequests()` | A list of `{ code, name, identifier, timestamp }`. |
| `SixM.AnswerAllowlistRequest(code, accept, author)` | |

`player` is a server ID or a `sixm:` (or `license:`) identifier. `author` is who the script acts for, shown as `Kim (mymod)`. `true`
means the server took the request. It carries it out once the script yields (`Wait(0)`), and a mistake, such as a player it
doesn't know, is a line in the server's log.

The server triggers the events [txAdmin documents](https://github.com/tabarra/txAdmin/blob/master/docs/events.md), with one table each:

| Event | Fields |
| --- | --- |
| `txAdmin:events:playerWarned` | `author`, `reason`, `actionId`, `targetNetId`, `targetIds`, `targetName` |
| `txAdmin:events:playerKicked` | `target`, `author`, `reason`, `dropMessage` |
| `txAdmin:events:playerBanned` | `author`, `reason`, `actionId`, `expiration`, `durationInput`, `durationTranslated`, `targetNetId`, `targetIds`, `targetHwids`, `targetName`, `kickMessage` |
| `txAdmin:events:actionRevoked` | `actionId`, `actionType`, `actionReason`, `actionAuthor`, `playerName`, `playerIds`, `playerHwids`, `revokedBy` |
| `txAdmin:events:whitelistRequest` | `action` (`requested`, `approved`, `denied`), `playerName`, `requestId`, `license`, `adminName` |
| `txAdmin:events:whitelistPlayer` | `action` (`added`, `removed`), `license`, `playerName`, `adminName` |

What differs from txAdmin: SixM has no hardware identifiers, so `targetHwids` and `playerHwids` are empty. Identifiers are `sixm:` and the
same digits as `license:`. There is no Discord. Only the functions above are SixM's own.

```lua
AddEventHandler('txAdmin:events:playerWarned', function(data)
    print(('%s was warned by %s: %s'):format(data.targetName, data.author, data.reason))
end)
```

## Tests

- [Records](../../server/src/records_tests.rs): a file cut at every byte, 50,000 players, retention, export and delete, turned off, forged
  confirmations, address bans.
- [Sessions](../../server/tests/session/records.rs) with the real server and client scripts: a warning over 20% loss and
  reordering, forged and early confirmations, a warning for someone away across a restart, refused roles and scripts, events and
  allowlist requests. The [admin menu](../../server/tests/session/adminmenu.rs) and the
  [dashboard](../../server/src/dashboard/tests.rs) have their own.

## To check in game

1. Warn yourself from the dashboard: the panel covers the game, Backspace held for three seconds closes it, a short press doesn't,
   and the dashboard says "confirmed". Try View on a controller too.
2. Warn a player who is away, then join as them.
3. F2 > Records: search, open a player, add a note, ban and lift the ban.
4. Turn the allowlist on, join without being on it, and accept the code in the dashboard.
