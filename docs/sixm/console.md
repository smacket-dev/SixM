# Console, convars and server.cfg

SixM runs every console line through one dispatcher,
[`server/src/console.rs`](../../server/src/console.rs). The same code reads lines typed into
the server console (standard input), lines in `server.cfg` and the files it runs with `exec`,
`+` commands on the command line, the [remote console](#remote-console), resources' `ExecuteCommand` and players' chat commands. It is written only from FiveM's public
[server commands](https://docs.fivem.net/docs/server-manual/server-commands/) and
[convars](https://docs.fivem.net/docs/scripting-reference/convars/) pages. Convars live in
[`server/src/convar.rs`](../../server/src/convar.rs).

Players' own console in the game is in [player-console.md](player-console.md).

This is roadmap v0.4 item 4 (commands and convars). Replicated convars reach clients since protocol 28.

## Commands

| Command | What it does |
| --- | --- |
| `start`, `stop`, `restart`, `ensure <name or [category]>`, `refresh` | Resource commands. See [resources.md](resources.md#starting-and-stopping). |
| `set <name> <value>` | Sets a server-only convar. |
| `seta <name> <value>` | Sets a server-only convar and [keeps it for the next start](#archived-convars). |
| `setr <name> <value>` | Sets a replicated convar, which every client's scripts may read. Only the server changes it. See [below](#who-reads-a-convar). |
| `sets <name> <value>` | Sets a server info convar, shown in the server's public status answer. |
| `<name>` | Prints a convar's value and kind, such as `game_mode = "race" (replicated)`. |
| `<name> <value>` | Sets a convar that is there already, which keeps its kind, or one of [FiveM's settings](#fivems-settings). |
| `say <message>` | Speaks in the chat as "console". From the stock [`chat`](stock-resources.md#chat) resource. |
| `exec <file>`, `exec @<resource>/<file>` | Runs each line of a file as console commands. Paths start in the server's working folder (its data folder), or in the folder of a resource, which need not run and may be named by what it `provide`s. A resource's file can't be outside its folder. |
| `add_ace`, `remove_ace`, `add_principal`, `remove_principal`, `test_ace`, `list_aces`, `list_principals` | Access control. See [permissions.md](permissions.md). |
| `fileserver_add <resources> <address>`, `fileserver_remove <resources> [address]`, `fileserver_list` | [Download mirrors](proxies.md#download-mirrors). Operator only. |
| `status`, `clientkick`/`kick`, `ban`, `unban`, `banlist`, `allowlist` | Player management. See [admin.md](admin.md). |
| `resmon [resource]` | Lists running resources with their time per tick and memory, the busiest first. See [resource-limits.md](resource-limits.md). |
| `resource_limit [<resource or *> [default \| tick=<ms> memory=<MiB> action=<off\|warn\|stop> after=<seconds>]]` | Shows or changes what resources may use before they are warned about and stopped. Server console, `server.cfg` and the dashboard's Console, never players or scripts. See [resource-limits.md](resource-limits.md). |
| `profiler record <frames or 10s>`, `stop`, `status`, `view`, `save <name>` | Records what server scripts spend their time on. Operator only: the console and the dashboard's Console. See [profiler.md](profiler.md). |
| `restart_server [<minutes> [reason] \| cancel]` | Plans or cancels a restart with in-game warnings. See [monitoring.md](monitoring.md#scheduled-restarts). |
| `update_server [check \| now \| cancel \| rollback]` | Shows, installs or undoes signed server updates. See [updates.md](updates.md). |
| `dashboard_revoke [operator]`, `dashboard_pin` | Ends dashboard sessions (all, or one operator's), or prints a new setup PIN. Server console only. See [dashboard.md](dashboard.md). |
| `cmdlist` | Lists the commands. |
| `cmdlist --resource <name>` | On server stdin only, lists the live commands registered by one running resource (exact, whitespace-free resource name), sorted with their registration restriction. This is not an ACE access check. |
| `cmdlist --resource --measure <name>`, `cmdlist --resource --report <name>` | On server stdin only, start and finish one numeric runtime measurement for one exact running resource. See [Runtime measurement](#runtime-measurement). |
| `cmdlist --resource --drift <name>` | On server stdin only, compare one exact running resource's deployed manifest with the latest discovery snapshot. Reports blocked, invalid or missing scanned candidates and bounded dependency and changed-field summaries without showing paths or metadata values; unresolved dependency strings are counted but not printed. It neither rescans nor reads scripts, prepares a restart or proves readiness, script-byte equality, freshness or rollback. |
| `restart --check <name>` | On server stdin only, previews the stop order for one exact running resource, using the current discovery scan and normal target entry preparation. It reports Lua syntax checks separately from JavaScript read/staging checks and does not keep the prepared bytes. It does not refresh, stop, start or execute scripts. It does not check QuickJS syntax, validate dependent scripts, predict startup success, or cover later file edits. |
| `stop --preserve-required <exact-resource>` | Host stdin only. Stops a running resource and its usual dependents only when the configured required set is nonempty, all are running, and none are in the live stop plan. No categories, manifest rescans or availability guarantees beyond this operation. Ordinary `stop` is unchanged. |
| `drain-quit arm\|cancel` | Host stdin only. After manually pausing admissions, arm a normal clean quit once no live sessions or authenticated pending joins remain in any world. Resume or explicitly cancel to disarm. No kick, timeout change or restart; the command never pauses admissions itself. |
| `departures` | Host stdin only. Reports process-lifetime counts of accepted clean Bye and inactivity removals across all routing buckets. Excludes kicks, session replacement, refused or pending joins and server shutdown. Counts only; no player details. |
| `admissions pause\|resume\|status` | Host stdin only. Reversibly pause fresh authenticated joins for maintenance; see below. |
| `chatmute <live-id> on\|off\|status` | Host stdin only. Mute ordinary text from the current live occupant of that server ID, or turn it off or check its status. |
| `saved_entities`, `saved_entities clear <resource>` | Lists how many [saved entities](saved-entities.md) each resource has, or forgets a resource's. Works only when typed into the console. |
| `quit [reason]` | Stops the server, telling players the reason first. It works only when typed into the console. |

During `admissions pause`, valid fresh joins receive a fixed maintenance refusal and
can reconnect after `admissions resume`. Current players keep playing. Existing
authenticated session refreshes still work on the same address and port with the
same identity and matching name (or a normal unnamed refresh where allowed).
A different port or name is a fresh attempt while paused and does not replace
the live session. Attempts already in deferrals or in the queue can complete
or time out normally, so pause is not an instant empty-server check. A client
that only started the challenge has not yet joined those attempts. This applies
across routing buckets. The pause itself does not kick or restart; normal
authentication and access checks still apply. The setting is not stored in config
or available through startup recipes, chat, scripts or dashboard commands.

Use `chatmute` with the ID of a currently connected player; it selects the
occupant when the command runs. It stops that player's ordinary chat relay and
doesn't record the suppressed text in the chat log. This includes unknown slash
lines that would otherwise be relayed, but not recognized commands or PvP
controls. The player still receives ordinary and server messages, and gameplay
and voice are unaffected. It follows the same live admission across bucket
moves and authenticated connection refreshes. Leaving or timing out discards
the mute; a fresh join starts unmuted even if the same ID, name or identity
returns. It is not a persistent sanction or available through chat, scripts,
startup recipes or the dashboard.

Command words and convar names ignore case. Double quotes group words, as in
`set sv_hostname "Drift night"`, and are removed. Lines starting with `#` or `//` are
comments, and in files so is the rest of a line after a `#` that stands alone (`ensure chat # talk`; `#ff8800` is a value). An unknown word gets `Error: no such command`, and every error starts with
`Error:`.

## Runtime measurement

Type `cmdlist --resource --measure <name>`, reproduce the local workload, then type
`cmdlist --resource --report <name>`. Only one capture may be active. A report ends
collection; stopping or restarting the measured resource discards it. Output stays on
the host console's stdout, outside the dashboard, and contains counts and elapsed time
only, not script output or error messages. Normal logging continues unchanged.

Each outer Lua or JavaScript execution slice contributes to `slices`, `total_us`
and `max_us`. Waiting between slices is excluded, so a Lua thread resumed after
`Wait` contributes another slice. Same-resource nested calls are not counted
again, but time spent in synchronous nested host work, other resources, JavaScript
jobs drained in the call and OS scheduling can be included. These are inclusive
wall times, not CPU time or exclusive attribution. `error_lines` counts the
resource's emitted runtime-error log records, not unique failures. An exception that
does not produce an error record is not counted.
Collection does not change script deadlines or limits.

## server.cfg

`server_cfg = "server.cfg"` in `sixm-server.toml` runs that file at boot, before anyone can
join, exactly as `exec server.cfg` would. It no longer needs `resources`, since it can hold
convars and ACE lines too. Each printed line starts with `file:line:`. A failed line does not
stop the lines after it. The dashboard's
[Settings page](dashboard.md#settings) checks the file before it saves it.

```cfg
set sv_hostname "Drift night"
set sv_maxClients 8
setr game_mode race
sets tags "drift, race"
exec cfg/permissions.cfg
ensure race
```

### FiveM's settings

A `server.cfg` in FiveM's style works: `sv_hostname "My city"`, `sv_maxclients 48`, `sv_projectName`, `sv_projectDesc`,
`gametype`, `mapname`, `steam_webApiKey` and `rcon_password` need no `set`. Others have no use here. Their line changes nothing and
says what does the job in SixM, so the file still runs to its end. With `set` in front the value is kept for scripts to read, and
the console says the same:

| Setting | In SixM |
| --- | --- |
| `endpoint_add_tcp`, `endpoint_add_udp` | `port` in `sixm-server.toml` |
| `sv_licenseKey`, `sv_tebexSecret` | Not needed. The value is never printed. |
| `sv_scriptHookAllowed`, `sv_pureLevel` | [`mods_default` and `mods_allow`](client-mods.md) |
| `sv_enforceGameBuild`, `sv_replaceExeToSwitchBuilds` | [`sixm_allowedHosts`](hosts.md#for-server-owners) |
| `onesync` and its kin | Always on |
| `sv_master1` | [`directory`](directory.md). Without it the server is listed nowhere. |
| `sv_entityLockdown` | `SetRoutingBucketEntityLockdownMode` in a script |
| `sv_stateBagStrictMode` | `state_bag_strict` in `sixm-server.toml` |
| `sv_filterRequestControl` and its settle timer | Nothing to set: no player's game can ask for another's entity, FiveM's mode 4 |
| `sv_clientConnectingTimeoutMilliseconds` | `deferral_timeout` in `sixm-server.toml` |
| `sv_pingIntervalMilliseconds`, `sv_resourceFileDownloadTimeout` | Nothing to set |
| `sv_lan`, `sv_enforceSteamAuth`, `sv_endpointPrivacy`, `voice_internal` | Nothing to set |
| `add_unsafe_child_process_permission`, `add_unsafe_worker_permission` | Nothing: scripts can't start programs or workers |
| `banner_connecting`, `load_server_icon` and some others | Nothing yet |

A resource can't register a command named like one of these settings, a secret or a `sixm_` setting: the operator's line always
reaches the server and never the script.

`basic-gamemode`, which FiveM's example starts, doesn't come with SixM: use your own, or the `freeroam` one the
[setup page](dashboard.md#setup) makes.

### Who may read a convar

Every server script can read every convar, except `rcon_password`. To keep one to the resources that need it, name them in
`server.cfg`:

```cfg
set shop_api_key "..."
add_convar_permission shop read shop_api_key
```

From the first permission on, only resources permitted this way read that convar. Others get the default they pass to `GetConvar`, hear of
no changes, and the log says so once. Each further line adds a resource. Only the operator can run the command, and it holds until the server
stops. No resource can take the convar's name for a command. It is about server scripts: a convar set with `setr` or `sets` is public, and the command warns about one.

### Who may use a resource's files

Server scripts read and write files in their own resource's folder only. To open another's to one:

```cfg
add_filesystem_permission shop read garage
add_filesystem_permission shop write garage
```

`write` includes reading. Only the operator can run the command, and it holds until the server stops. See [files.md](files.md).

### Limits

These follow FiveM's names and work at once, also on a running server. A name or value that has no effect says so.

| Setting | Default | What it limits |
| --- | --- | --- |
| `rateLimiter_netEvent_rate`, `_burst` | 20, 50 | Events a player's scripts send: this many a second, and this many at once |
| `rateLimiter_netEventSize_rate`, `_burst` | 8192, 32768 | Their bytes. The burst is at least 16384, the largest event. Latent events have fixed limits of their own |
| `rateLimiter_netCommand_rate`, `_burst` | 7, 14 | Console and script commands a player types or sends. More are dropped |
| `rateLimiter_stateBag_rate`, `_burst` | 30, 60 | State bag changes a player's game makes |
| `rateLimiter_stateBagSize_rate`, `_burst` | 8192, 32768 | Their bytes. The burst is at least 8192, the largest value |
| `rateLimiter_rcon_rate`, `_burst` | 5, 20 | Commands of the [remote console](#remote-console) |
| `rateLimiter_http_info_rate` and the like | 4, 10 | Requests for the [public pages](server-info.md#limits) |
| `sv_requestParanoia` | 0 | [Who may use the server's web port](server-info.md#limits) |
| `sv_proxyIPRanges` | `127.0.0.0/8 ::1` | [Proxies whose word counts](proxies.md#a-web-proxy) on whom they speak for |
| `sv_httpFileServerProxyOnly` | false | [Files through those proxies only](proxies.md#a-web-proxy) |
| `sv_clientConnectedTimeoutMilliseconds` | 10000 | How long a silent game stays in the session, 5000 to 600000 |

FiveM's defaults for events and state bags are higher. A script that sends more than these allow needs the owner to raise them.
Players over the event limits are also a finding of the [cheat detection](anticheat.md), so don't set them lower than your scripts need.

A longer timeout helps a player whose game hangs while it loads. When the connection itself is gone, the player's game gives up after 10
seconds whatever the server says, and [rejoins](monitoring.md) or shows why.

FiveM has limiters for things SixM limits in another way, such as `netEventFlood`. Setting one prints what does the job here.

### Blocking game events

`block_net_game_event <name>` stops players' games from causing something for the others, and `unblock_net_game_event` allows it again:

| Name | What it stops |
| --- | --- |
| `WEAPON_DAMAGE_EVENT` | Damage to other players |
| `EXPLOSION_EVENT` | Explosions |
| `START_PROJECTILE_EVENT` | Thrown and fired projectiles, as others see them |
| `FIRE_EVENT` | Fires |
| `NETWORK_PTFX_EVENT` | Networked particle effects |
| `NETWORK_PLAY_SOUND_EVENT` | Networked sounds |
| `REQUEST_PICKUP_EVENT` | Picking up what lies around |

Handlers such as `explosionEvent` don't run for a blocked event. What server scripts cause still works. For single explosion types there is
[`ac_blocked_explosions`](anticheat.md). Other names from FiveM's list are refused, since SixM's players can't send them or the server can't tell
them apart.

### On the command line

`+` commands work as with FiveM's server, after or between SixM's own `--` options:

```
sixm-server --port 7777 +set sv_hostname "Drift night" +setr game_mode race +exec server.cfg +ensure race
```

`+set`, `+seta`, `+setr` and `+sets` run before `server.cfg`, which can change what they set. `+exec` and every other
command run after it, in order. `+exec` of the file that `server_cfg` names doesn't run it twice. They run again after each
restart by the supervisor. Other people on the machine may see a command line, so set passwords in a file.

### Archived convars

`seta` keeps a convar in `sixm-convars.cfg`, in the server's data folder, and the next start sets it first: a `+set` or a line
in `server.cfg` wins over it. `set` in the console or `server.cfg` stops keeping a convar. `+set` and scripts' `SetConvar` change it
only until the server stops, and the kept value stays. SixM writes the file
within a second of a change, replaces it in one step, and reads nothing but `seta` lines from it. A line it can't read is
reported and left in the file. [Backups](backups.md)
include it. Convars that hold a secret, such as `rcon_password`, can't be archived.

Three convars change the server:

- `sv_hostname` is the name in the launcher's server list. It replaces `name` from
  `sixm-server.toml` at boot and renames the server at once when set later.
- `sv_maxClients` is the player limit. SixM accepts 1 to 128, its own limit (protocol 30). It can only be set
  at startup: in `server.cfg` it replaces `max_players`, and later changes are refused.
- `sixm_allowedHosts` lists the [game hosts](hosts.md#for-server-owners) players may join with, such as
  `"vodka, larp@1.0.2.1"`. It applies at once to new joins. Empty, the default, lets everyone in.

## SixM rules where the public pages are silent

- **Quiet success.** A `set` that works and does what its kind says prints nothing, so a secret in `server.cfg` never
  reaches the log. Read a value back by typing its name.
- **The last command decides the kind.** `setr` on a `set` convar makes it replicated, and
  `set` makes it server-only again.
- **Changing by name needs what `set` needs.** For a player or a resource, `sv_hostname "x"` takes `command.set`, and reading it
  `command.sv_hostname`. What only the operator may set stays that way.
- **One value.** A value with spaces must be in quotes; `set a b c` is refused.
- **Limits.** Names are 1 to 64 letters, digits and `_ - . :`. Values are at most 4096 bytes
  with no control characters. There are at most 1024 convars.
- **exec loops.** A file that is already running (`a.cfg` runs `b.cfg`, which runs `a.cfg`)
  is skipped with the chain in the error, and so is nesting deeper than 16 files. The rest of
  each file still runs.
- **Secrets stay hidden.** Typing the name of `rcon_password`, `mysql_connection_string`, `steam_webApiKey` or an `sv_` or
  `sixm_` convar that names a password, secret, token or key says that it is set, not what it is.

## Who reads a convar

| Set with | Server scripts | Client scripts | Status answer |
| --- | --- | --- | --- |
| `set`, `seta`, `SetConvar` | Yes | No | No |
| `setr`, `SetConvarReplicated` | Yes | Yes | No |
| `sets`, `SetConvarServerInfo` | Yes | No | Yes |

- **Clients** (protocol 28) get every `setr` convar when they join, before their first client script runs, and each
  change after that. A convar that stops being replicated reads as its default again.
- **Never sent.** A `set` value never leaves the server. Neither does any `sv_` name set with `setr`, nor
  `rcon_password`, `steam_webApiKey`, `mysql_connection_string` and `sv_` or `sixm_` names with `password`, `secret`,
  `token`, `licenseKey` or `apiKey` in them, whatever sets them. The console prints one warning when it holds one back.
  Other names are up to you: anyone who joins can read a `setr` value, and anyone at all a `sets` value.
- **Limits.** Replicated names and values take at most 32 KiB together, and a `setr` past that is refused. Changes go out
  at up to 8 KiB a second per player: a convar that changes faster is sent less often, and its last value always arrives.
- **Status answer.** Up to 24 `sets` convars with values of up to 128 bytes, 512 bytes together, and fewer when the
  description and player names already fill the answer. The launcher shows them under
  Server details, with plain names for `sv_projectName`, `sv_projectDesc`, `locale` and `tags`.
- **Scripts** read, change and watch convars with the functions in [scripting.md](scripting.md#functions). They can't
  change `sixm_http*`, `mysql_*`, `sixm_mysql*`, `sixm_rcon*` or `rcon_password`, by `SetConvar` or `ExecuteCommand`, and can't
  read `rcon_password`.

## Remote console

Programs that speak Quake's and FiveM's `rcon` can run console commands. It is **off** until you set a password:

```cfg
set rcon_password "<a long random password>"
```

> **The password and every answer travel unencrypted.** Keep it to programs on the server's own machine, which is the
> default, or reach it through a VPN or an SSH tunnel. The [dashboard](dashboard.md) is the safer way to manage a server.

- **Password.** At least 12 letters, digits or signs, with 6 different ones, no spaces, and not an obvious word or row. A
  weaker one is refused with a line in the console. The remote console stays as it was: off, if none was set before.
- **Who.** Only the machine the server runs on. `set sixm_rconAllowed "25.1.2.3, 10.8.0.0/24"` adds addresses and
  networks. Everyone else gets no answer, as if it were off. It doesn't work through a relay.
- **Guessing.** Five wrong passwords lock the address out for a minute, and each further lockout is twice as long, up to an
  hour. While locked out, even the right password gets no answer. All other machines together get 60 wrong passwords a minute.
  Someone on your network who can fake an allowed address can cause a lockout there, but not on the server's own machine.
- **Commands.** What the server console runs, except `quit` and the commands marked for stdin. It can't change
  `rcon_password` or `sixm_rcon*`. At most 5 commands a second (20 at once), 1,024 bytes each. Answers are cut at 16 KiB.
  What a script command prints right away is part of the answer.
- **Records.** Every command, wrong password and lockout goes to the log and to `sixm-audit.log`, as `remote console`.
  Values of convars and passwords, right or wrong, are never written.

A request is one UDP datagram to the game port: four `0xFF` bytes, then `rcon <password> <command>`. Each answer datagram is
four `0xFF` bytes, `print ` and text. The tests use a plain socket; no third-party rcon program has been tried yet.

## Player commands

A player runs the same commands from chat with a `/`, such as `/ensure race`. The server
takes a chat line as a command only when its first word is a built-in command, `role` or `perms`, so other `/`
lines, which clients use for their own commands, are relayed as before. Commands that running
resources registered with `RegisterCommand` are taken too (see [scripting.md](scripting.md)).
For the same reason a bare convar name in chat is relayed, not read.

- The console is always allowed.
- A player needs the ACE object `command.<name>`, such as `command.ensure`. A script command
  needs it only when it was registered as restricted, as in FiveM. FiveM's
  convention `add_ace group.admin command allow` covers every command. Deny wins, as everywhere.
- ACE changes, `exec` and `quit` run only from the console, whatever a player holds. Player
  management (`kick`, `ban` and the rest, see [admin.md](admin.md)) works from chat for players
  holding its `command.<name>`. Grant it to `identifier.sixm:...` principals: a grant to
  `name.<player>` is only as safe as the server password.
- Answers go back to that player alone. The log records the command word and whether it
  failed, never its arguments.

No role holds `command` by default: the host role's `*` covers only SixM's own node roots.

### Check a named export without calling it

In the dedicated server's own stdin, use `exportcheck <exact-resource> <literal-export>`.
The two case-sensitive names are single visible ASCII tokens, at most 64 bytes each.
It reports only whether that exact Lua or JavaScript export is registered.
Registration does not guarantee the call will succeed or that its schema is compatible.
The command does not call the export and is not available via scripts, dashboard or chat.
