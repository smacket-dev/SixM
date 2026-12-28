# Web admin dashboard

SixM v0.6 gives a server operator a web dashboard in the spirit of FiveM's
[txAdmin](https://docs.fivem.net/docs/resources/txAdmin/): a live console, the player list with
kick and ban, resource start and stop, performance, the ban list, a setup wizard, config editing,
backups, a redacted audit log and operator accounts. It is built into `sixm-server` as plain HTML, CSS and JavaScript (no
libraries, no CDN, nothing fetched from anywhere else). It was written from txAdmin's public
documentation and behaviour, not its source. There is no game protocol change.

It is off until it is configured, it only answers on this computer, and nothing leaves the machine.

## Turning it on

For a new server, make an empty folder and run in it:

```
sixm-server --supervise --setup
```

`--setup` turns the dashboard on in `sixm-server.toml` (it makes the file if there is none) and starts the server.
In the launcher, press **Set up in the browser** on the Host page. By hand it is one line:

```toml
dashboard_port = 40120   # 0 (the default) turns it off
```

The server prints:

```
dashboard: http://127.0.0.1:40120/ (this machine only)
dashboard: setup PIN 12345678 (good for 15 minutes): open the dashboard and make the host account
```

Open the address, type the PIN, a name and a password of 10 characters or more. That makes the
first **host** account and signs it in. The PIN works once. If it ran out, type `dashboard_pin`
in the server console for a new one (that also lets you add a host if every host password was lost).

## Setup

A host who signs in to a server that nobody set up yet lands on the **Setup** page. It asks for the server's name and
description, player limit, password, listing ([directory.md](directory.md)), which
[stock resources](stock-resources.md) to use, and what to start from:

- **Free roam**: a small game type of your own to change (`resources/freeroam`): a greeting, join and leave messages,
  `/players`, and shared traffic and people.
- **Empty**: only the stock resources you ticked.

**Show the changes** lists every line and file it would write, and **Save** writes them. The stock resources are built into
the server, so nothing is downloaded.

It works on a server that is set up already, too. Then it changes only the settings on the page. Comments, your own lines
and your own resources stay, and a resource that is there is never overwritten. One you untick stays on the disk with its
`ensure` line commented out.

## Settings

The **Settings** page edits `sixm-server.toml` and the startup file that `server_cfg` names.

- **Check** reads the file as the next start would and names each mistake with its line. A file with a mistake is not
  saved. Things that only look wrong (a missing resource, a command the server doesn't know) are warnings.
- The changes are shown as a diff before you save them.
- **Undo the last save** goes back to the version before it, kept beside the file as `<file>.undo`. Undoing twice
  brings the change back.
- If the file changed since you opened it, the save is refused, so nobody's edit is lost.
- Values that look like a secret (by a name such as password, token, secret, webhook or `..._key`, or by how they are
  written) never leave the server, with any comment on a password's line in the config. They show as `"<hidden 1>"`: leave that to keep
  the value, or type a new one over it. The undo copy holds them, like the file itself.

Setup and Settings change the files. The running server uses them **after a restart**, and a note says so until then.
**Restart now** warns players like any planned restart. It needs something that starts the server again: `--supervise`
([monitoring.md](monitoring.md#supervisor)) or the launcher. Without that, stop and start the server yourself.

## Backups

The **Backups** page makes, checks, restores and deletes backups: [backups.md](backups.md). They hold the server key and
passwords.

## History

The **History** page searches the [player records](player-records.md) by name, identifier or entry code. Open a player to see their visits,
time played and every note, warning, kick and ban, and to add a note, warn, kick, ban or undo an entry. Hosts can also export
or delete a record. Players who [ask for the allowlist](player-records.md#allowlist-requests) are at the top, to accept or refuse.

## Roles

There are two roles, and they never mix.

| | Host | Moderator |
| --- | --- | --- |
| Players: list, kick, ban | yes | yes |
| Bans: list, ban, unban | yes | yes |
| History: search, notes, warnings, undo, allowlist requests ([player-records.md](player-records.md)) | yes | yes |
| History: export and delete a record | yes | no |
| Addresses in the ban list (`players.ip`) | yes | only if you allow it |
| Performance | yes | yes |
| Cheats: the anticheat's evidence ([anticheat.md](anticheat.md)) | yes | yes |
| Screenshots: take one of a player's screen, view them ([screenshots.md](screenshots.md)) | yes | yes |
| Crash reports players sent ([screenshots.md](screenshots.md#crash-reports)) | yes | no |
| Live console (read and type commands) | yes | no |
| Resources: start, stop, restart | yes | no |
| Updates: check, install, go back ([updates.md](updates.md)) | yes | no |
| Setup and Settings, and the restart they need | yes | no |
| Backups ([backups.md](backups.md)) | yes | no |
| Audit log | yes | no |
| Operators and sessions | yes | no |

A moderator's limit is fixed in the server. No ACE entry can give a moderator a host action,
so a mistake in `server.cfg` can't turn a moderator into a host. The host adds moderators (and
other hosts) on the Operators page.

## ACE on every action

Every request names an ACE object, and the operator must be allowed it. An operator holds two
principals: `operator.<name>` and `group.dashboard_host` or `group.dashboard_moderator`. When the
dashboard is on, the server adds these defaults:

```
add_ace group.dashboard_host dashboard allow
add_ace group.dashboard_host command allow
add_ace group.dashboard_moderator dashboard.view allow
add_ace group.dashboard_moderator command.clientkick allow
add_ace group.dashboard_moderator command.ban allow
add_ace group.dashboard_moderator command.unban allow
add_ace group.dashboard_moderator command.banlist allow
add_ace group.dashboard_moderator command.screenshot allow
add_ace group.dashboard_moderator dashboard.screenshots allow
add_ace group.dashboard_host players.ip allow
add_ace group.dashboard_moderator command.player.find allow
add_ace group.dashboard_moderator command.player.show allow
add_ace group.dashboard_moderator command.player.note allow
add_ace group.dashboard_moderator command.player.warn allow
add_ace group.dashboard_moderator command.player.undo allow
add_ace group.dashboard_moderator command.allowlist.requests allow
```

| Object | Used for |
| --- | --- |
| `dashboard.view` | Players and performance |
| `dashboard.console` | Reading the live console |
| `dashboard.resources` | The resource list |
| `dashboard.audit` | The audit log |
| `dashboard.operators` | Operators and sessions |
| `dashboard.updates` | The Updates page |
| `dashboard.settings` | Setup and Settings, reading and changing |
| `dashboard.backups` | Backups, reading and changing |
| `command.clientkick`, `command.ban`, `command.unban`, `command.banlist` | Kicks and bans |
| `command.player.<find, show, note, warn, undo, export, delete>` | The History page |
| `command.allowlist.requests` | Allowlist requests |
| `players.ip` | Seeing the address of an `ip:` ban, otherwise `ip:<hidden>` |
| `command.start`, `stop`, `restart`, `ensure` | Resource buttons |
| `command.update_server` | Update buttons |
| `command.restart_server` | **Restart now** |
| `command.<word>` | A line typed into the live console |

Deny wins, as everywhere, so `server.cfg` can narrow any operator or role:

```
add_ace operator.kim command.ban deny     # kim can kick but not ban
add_ace group.dashboard_host command.quit deny
add_ace operator.sam dashboard.backups deny
```

A host who may edit the settings can grant itself anything there, so denying single commands to a host with
`dashboard.settings` or the live console is a reminder, not a wall.

A change is checked twice: by the dashboard when the request arrives, and again on the server's
main loop with the live ACL just before it runs. A line typed into the live console runs with
the server console's reach (as the host would at the server's own window), and bans and kicks
are recorded as made by `<name> (dashboard)`.

## Sign-in and sessions

- Accounts are in `sixm-operators.txt` in the server's folder: `name`, `role` and an Argon2id
  password hash, tab-separated. Plain passwords are never stored, logged or audited. A bad line
  stops the dashboard's sign-ins until it is fixed.
- Signing in gives the browser a random session token in an `HttpOnly; SameSite=Strict` cookie.
  The server keeps only its SHA-256.
- A session ends after 30 minutes without use, 12 hours after sign-in, on sign-out, or when it
  is revoked. Revoke from the Operators page (one session, or all of an operator's), or type
  `dashboard_revoke [name]` in the server console (no name: everyone). Removing an operator, or
  changing its role or password (also by editing the file), ends its sessions at once.
- Five wrong passwords for a name lock it for a minute. Unknown names take as long to refuse as
  known ones.

## Safety rules

- It listens on `127.0.0.1` only, and no setting binds it anywhere else. A connection from
  another address is closed without an answer.
- A request whose `Host` header is not `127.0.0.1`, `localhost` or `[::1]` is refused (403), so a
  web page can't reach it through DNS rebinding.
- **CSRF.** Every change needs the session's own CSRF token in an `X-CSRF-Token` header, the
  `X-SixM-Dashboard: 1` header (which a form on another site can't send), and, when the browser
  sends them, a loopback `Origin` and `Sec-Fetch-Site: same-origin`. Reads never change anything.
- The page has a strict Content Security Policy (scripts and styles from itself only, no frames),
  and it shows everything from the server as text, never as HTML.
- Requests are limited to 8 KiB of headers and 16 KiB of body (256 KiB for a settings file), with 3-second timeouts, on the
  dashboard's own thread, so a slow browser can't delay a server tick.
- The player list and the player records never show addresses. The ban list shows them only with `players.ip`.

To manage a server from another machine, tunnel to it (for example `ssh -L 40120:127.0.0.1:40120`).
Cookies are shared between ports of the same host, so don't run untrusted web apps on `localhost`
of the server machine while signed in.

## Audit log

Every sign-in (right or wrong), sign-out, revocation, refused request and change goes into
`sixm-audit.log` (appended, never rewritten) and onto the Audit page (the last 200, for hosts):

```
1797281400	alex	resource	ok	stop hello
1797281404	kim	ban	ok	ban ip:<ip> 7d griefing
1797281406	kim	unban	denied	access denied (needs command.unban)
```

Columns: Unix time, operator, action, `ok`/`denied`/`failed`, detail. IP addresses are written as
`<ip>`, and `set`, `setr` and `sets` lines keep only the convar's name (`sets sv_licenseKey
<value hidden>`). Passwords, PINs and tokens never reach it.
A search and an opened player record are one line each, however long the page stays open.
Saved settings are listed by name only (`settings.save ok config: password, max_players`).

The [anticheat](anticheat.md) writes its judgements here too, as operator `anticheat` (`anticheat detect`,
`anticheat kick`, `anticheat ban`), even when the dashboard is off.

## Not done yet

- Not verified in game: checked with unit tests, the real server binary in a browser, and a bot
  kicked from the Players page.
- Screenshots and players' crash reports are on their own pages ([screenshots.md](screenshots.md)). The allowlist and scheduled restarts
  work from the live console (`allowlist add ...`, `restart_server 10 reason`).

### Inspect a running resource

The host-only Resources page shows each running resource's average time per tick and its memory over the last
second as bars against its limits ([resource-limits.md](resource-limits.md)); hover over the time for the longest tick.
A resource the server has warned about says **over its limits**. Memory is what its Lua, QuickJS and .NET heaps
hold, not process memory. Waiting counts its threads and timers, and Cut off counts calls ended by the time
budget of a single call since it started.
A stop (or unavailable runtime) displays a dash, not zero. A restart
starts a new instance and resets those counters. Ordinary script errors remain
tagged by resource in the existing host Console; Runtime adds no log content.
