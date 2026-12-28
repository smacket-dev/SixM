# Kicks, bans and the allowlist

SixM can remove players, ban identities and limit who may join, from the server console,
`server.cfg`, players' chat commands and server Lua. The code is
[`server/src/admin.rs`](../../server/src/admin.rs) (the ban list and allowlist) and the
dispatcher in [`server/src/console.rs`](../../server/src/console.rs).

FiveM's public [server commands](https://docs.fivem.net/docs/server-manual/server-commands/)
page offers `status` and `clientkick`, and scripts have `DropPlayer`. FiveM servers usually
get bans and allowlists from resources. SixM builds them into the server, so they work
without scripts. This is roadmap item "Live administration". It changes no wire format.

## Commands

| Command | What it does |
| --- | --- |
| `status` | Lists players: server ID, name, `sixm:` identifier and [what their game runs on](hosts.md). The console also sees each player's address. |
| `clientkick <id> [reason]`, `kick <id> [reason]` | Removes a player. They see the reason and may join again. |
| `ban <id or identifier> <length> [reason]` | Bans an identity and removes every player holding it. `<length>` is `perm` or a number with `m`, `h`, `d` or `w` (`30m`, `12h`, `7d`, `2w`), at most ten years. |
| `unban <identifier>` | Lifts a ban. |
| `banlist` | Lists bans in force, newest first (50 at most; the file holds the rest). |
| `allowlist add <id or identifier>`, `allowlist remove <id or identifier>`, `allowlist list` | Edits or shows the allowlist. |
| `allowlist requests`, `allowlist accept <code>`, `allowlist refuse <code>` | [Who asks for a place](player-records.md#allowlist-requests), and the answer. |
| `player find`, `show`, `note`, `warn`, `undo`, `export`, `delete` | [Player records](player-records.md): notes, warnings and each player's history. |

`<id>` is a server ID from `status`. An identifier is `sixm:<40 hex digits>` (a player's
proven key on this server, see [permissions.md](permissions.md#identity)), the same digits as `license:<40 hex digits>`
(the name FiveM scripts use; not a Rockstar account), or `ip:<address>`.
Banning a server ID bans that player's `sixm:` identifier. An `ip:` ban shuts out everyone
behind that address, so prefer `sixm:`. A reason may have spaces; quotes are optional.

```cfg
ban 3 7d "griefing at the airport"
ban sixm:0123456789abcdef0123456789abcdef01234567 perm cheating
unban sixm:0123456789abcdef0123456789abcdef01234567
```

## Who may run them

The console always may. A player runs them from chat (`/kick 3 spam`) when they hold the ACE
object `command.<name>`, as for every command ([console.md](console.md#player-commands)).
Grant them to identifiers, not names, since anyone can type a name:

```cfg
add_principal identifier.sixm:0123456789abcdef0123456789abcdef01234567 group.mod
add_ace group.mod command.status allow
add_ace group.mod command.kick allow
add_ace group.mod command.clientkick allow
add_ace group.mod command.ban allow
add_ace group.mod command.banlist allow
```

`add_ace group.admin command allow` covers all of them. Deny wins as everywhere. Players see
`status` without addresses, and `banlist` and `allowlist list` show `ip:<hidden>` to who doesn't hold `players.ip`. The log names who kicked or banned (`banned by Kim`).

## What a removed player sees

The player gets a server chat line, `You were removed from the server: <reason>`, followed by a
Bye with reason 2 (`bye::KICKED`) in the same packet, and their game reports
`the server removed you`. A banned player who joins again is refused once their identity
proof is in, with Refuse reason 6 (identity) and the text
`you are banned from this server: <reason> (ends in 1 d 3 h)` or `(permanent)`. The refusal
holds under any name, since the ban is on the key. Older clients show a Bye 2 as an ended
session, so none of this needed a protocol change.

## Persistence

Bans live in `sixm-bans.txt` and the allowlist in `sixm-allowlist.txt`, in the server's working
folder (its data folder). Each change is written at once, to a temporary file that then
replaces the old one, so a crash never leaves half a file. If a write fails, the change still
holds until the server stops and the command says so.

The ban file has one ban per line, tab-separated: identifier, end (Unix seconds or `perm`),
time made, who made it, reason. Lines starting with `#` are comments. The allowlist file has
one identifier per line. Edit them with the server stopped. If the server can't read a line,
it refuses to start and names the file and line, so a damaged file never lets banned players
in. Expired bans stop applying at once and are left out the next time the file is written.

## The allowlist

`set sv_allowlist true` (in `server.cfg` or the console) lets in only players with an
identifier on the allowlist. `set sv_allowlist false` turns it off. The list is kept whether
it is on or off. A ban beats the allowlist. Turning the allowlist on, or removing someone from
it, affects later joins only. Use `kick` to remove someone who is playing.

Someone who isn't on the list is refused with a code. A moderator who gets it from them can
[accept or refuse it](player-records.md#allowlist-requests).

## Scripts

Server Lua has FiveM's `DropPlayer(source, reason)`, `GetPlayerIdentifiers(source)`,
`GetNumPlayerIdentifiers`, `GetPlayerIdentifier(source, index)` and
`GetPlayerIdentifierByType(source, 'sixm')` (see [scripting.md](scripting.md)). A script bans
with `SixM.BanPlayer(id, '1d', 'reason', 'who asked')`, once `server.cfg` has
`add_ace resource.<name> command.ban allow` ([permissions.md](permissions.md#resources)). It and `SixM.KickPlayer` put
who asked on the [player's record](player-records.md#scripts).
`playerDropped` gets the same reason the log shows, such as `kicked by Kim: spam`.

## Limits

- At most 65,536 bans and 65,536 allowlist entries. Reasons are cut to 200 bytes, with tabs and
  line breaks turned into spaces.
- There is no immunity: a moderator can kick an admin. Use ACE denies to limit who can run what.
- The [in-game admin menu](admin-menu.md) kicks, warns and bans from the game.
- The [remote console](console.md#remote-console) runs these commands too, once you turn it on.
- Not yet: bans by hardware or other identifier types, which SixM doesn't have.
