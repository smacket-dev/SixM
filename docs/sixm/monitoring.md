# Monitoring and recovery

SixM v0.6 gives a server operator what txAdmin's monitor gives a FiveM server: a health
endpoint, scheduled restarts with in-game warnings, automatic recovery from crashes and
local crash reports. No protocol change was needed: warnings are server chat lines, and a
stopping server sends the existing shutdown Bye. Players then
[come back by themselves](#players-come-back-by-themselves).

Everything here is off until it is configured, and nothing leaves the machine.

For backups of a whole server, on demand or on a schedule, see [backups.md](backups.md).

## Offline server config snapshot and restore

These Unix-only, standalone commands take exactly one explicit dedicated-server
config and a destination directory that does not yet exist:

```sh
sixm-server --snapshot-config /host/sixm-server.toml /private/config-backup
sixm-server --restore-config /private/config-backup/sixm-server.snapshot.toml /private/recovered-host
```

Use a stopped host and trusted existing parent directories. Neither files nor
their path components may be links; an input must be a regular file with
one hard link. Do not change these files or directories concurrently.
The commands statically validate one UTF-8 file no larger than 64 KiB and
preserve its exact bytes, including comments and passwords. Treat both outputs
and their parent directories as sensitive; don’t share the files. The commands
never print paths, values or parser excerpts.

Snapshot creates only `sixm-server.snapshot.toml`; restore creates only
`sixm-server.toml`. The new directory is requested as mode `0700`, and the
file as `0600`. A stricter umask that prevents these exact modes is refused.
The fresh directory may be visible before success, but the named output is
published without overwriting only after a complete private staging write.
The filesystem must support same-directory hard links; there is no weaker
fallback. If a process is interrupted, a new empty directory or private
staging file may remain. Use a fresh name on retry; inspect any leftover only
offline. This does not guarantee power-loss durability.

Neither command starts a server or follows references inside the config. It
does not back up `server.cfg`, resources, identity files, allowlists, bans,
dashboard credentials or player data, and restores none of them. A restored
config can still name paths, services and deployment-specific settings.
Review those references separately before deliberately starting the recovered
host. Leave the live installation unchanged.

## Offline recovery of one resource journal

Stop the source host before making or choosing its cold copy. From an
operator-controlled, quiescent directory, name exactly one resource and its
normally named V1 journal:

```text
sixm-server --restore-resource-kvp Fixture /private/cold/%46ixture.kvp /private/isolated/sixm-kvp
```

This Unix-only command does not start the server, run scripts or read config.
The resource argument is an exact, case-sensitive 1–64 character ASCII name
beginning with a letter or digit; hyphens and underscores are also allowed.
The basename must equal the runtime's encoded filename for that name. A V1
journal carries no resource identity or signature: this check prevents an
accidental namespace mismatch, but does not verify the journal's origin.

The command reads just the named single-link regular file (not a symbolic link),
with existing non-symlink parents. It refuses any already existing destination, including
an empty directory. It validates the exact bytes before publishing: at most
32 MiB, 200,000 records, no damaged checksum or partial tail, and the dedicated
default per-key, per-value, live-entry and live-byte limits during replay.
The new directory is mode 0700, the new file is mode 0600, and publication
requires the filesystem to support a same-directory no-clobber hard link.
There is no trim or repair fallback. The source is unchanged. Use only
operator-controlled files and parents; the checks are not protection against
an actively manipulated directory or a running writer.

To inspect recovery, choose a fresh isolated host folder and name its new
destination `sixm-kvp`. Install the known resource and an explicit safe test
configuration there, then start that separate server. Do not point this
operation at an existing store or automatically move it into production.
It restores one journal, not configuration, other resources, permissions or
player identity, and does not guarantee recovery after a power loss.

## Health endpoint

```toml
health_port = 30121   # 0 (the default) turns it off
```

The server then answers HTTP on `127.0.0.1:30121` only:

| Path | Answer |
| --- | --- |
| `/health` | JSON: version, protocol, uptime, players and limit, tick timing over the last 200 ticks (10 s), resources found and started, Lua memory, process memory, traffic totals, next restart |
| `/metrics` | The same numbers in the Prometheus text format (`sixm_players`, `sixm_tick_p99_microseconds`, ...) |

```
curl http://127.0.0.1:30121/health
```

Use `required_resource = "base"` to require one exact existing resource. To
require independent resources together, set `required_resources = "base, maps"`
instead. The quoted list accepts 1 to 16 distinct exact names, each 1 to 64
ASCII letters, digits, underscores or hyphens. Spaces and tabs around entries
are ignored; empty entries, duplicate names, repeated list settings, and a
nonempty singular setting combined with the list are refused. Existing
singular configurations keep their behavior. Omit both settings for no check.

The server checks that every configured resource is marked running after
ordinary `server.cfg` startup and before announcing readiness. The settings
do not start any resources. The separate offline `--check-host-layout` command
checks declarations and dependencies within the explicit working directory;
it does not run startup commands or prove that resources will start.

If configured, the health JSON includes `required_resource_running` after its
first sample. It is true only when all configured resources are marked
running and updates about once a second. A missing value means unconfigured
or not yet sampled. Use it separately from liveness: HTTP still returns 200
and `"status":"ok"` even when the flag is false. It does not stop or restart
the server, and does not prove script success. No resource names are
included. The dashboard and Prometheus output do not gain this field.

Type `required-status` on the running server's stdin to check current running
state without waiting for a health sample. For `required_resources = "base, maps"`,
`required resources: 1=running 2=not-running` means the second configured entry
isn't marked running. Positions are in configuration order, not startup order.
With the legacy singular setting, the command reports only `running` or
`not-running`; with neither setting, it reports `unconfigured`.

This command prints no names or paths. Its output goes to stdout, which a
host may capture. It isn't a chat, script, startup-file, or dashboard command.
It doesn't read the config file again, start or stop resources, or establish
that a running resource's scripts succeeded.

Safety rules:

- It listens on the loopback address, and no setting binds it anywhere else. A connection
  from another address is closed without an answer.
- A request whose `Host` header is not `127.0.0.1`, `localhost` or `[::1]` is refused
  (403), so a web page can't read it through DNS rebinding.
- It never lists player names, addresses or identifiers. Use `status` on the console for those.
- It runs on its own threads (one per connection, at most 32) with 2-second timeouts and an
  8 KiB header limit, so a slow client can't delay a server tick.
- With `http_handlers = true` it also serves resources' `SetHttpHandler` handlers under
  `/<resource>/`, under the same rules. See [HTTP for server scripts](http.md#serving-requests).

To watch a server from another machine, tunnel to it (for example `ssh -L`). The same numbers
are on the [web dashboard](dashboard.md)'s Performance page.

## Scheduled restarts

```toml
restart_times = "06:00, 18:00"                  # local time; "" (default) = none
restart_warnings = "30, 15, 10, 5, 4, 3, 2, 1"  # minutes before; this is the default
```

At each warning time every player sees a chat line such as
`Server restarting in 5 minutes: scheduled restart`. At the restart time players hear
`Server restarting now: scheduled restart`, get a clean Bye and the server exits with
**exit code 3**. A server started inside the warning window gives one warning with the
real time left instead of a burst of old ones. Daylight saving changes are followed.

From the console (or chat, with the `command.restart_server` ACE):

| Command | What it does |
| --- | --- |
| `restart_server 10 New map` | Restart in 10 minutes and tell everyone why (`90s` for seconds, `0` for now, up to 1440 minutes) |
| `restart_server cancel` | Cancel the planned restart. A cancelled daily restart skips only that one. |
| `restart_server` | Say when the next restart is |

`quit <reason>` stops the server and tells players the reason first.

### Direct Linux service stop

After normal startup checks and before announcing its UDP listener, a directly run
Linux server installs graceful `SIGTERM` handling. A termination request observed
when choosing the shutdown path stops the server normally (exit 0) rather than asking
for a planned restart. The server attempts the existing shutdown notice and Bye,
attempts directory withdrawal if configured, and stops its resources. UDP delivery
is best effort. Shutdown still waits for work already in progress; prompt exit isn't
guaranteed. This doesn't apply before handler installation, after a kill or crash,
or to a signal other than `SIGTERM`. The built-in supervisor passes `SIGTERM` on to its
server and stops with it. A supervised server that gets `SIGTERM` by itself says goodbye, exits with code 143
and is started again. Non-Linux builds keep their previous behavior.

To verify with binaries built from this checkout, run the
[owned loopback fixture](../../tools/sixm/Test-DirectTerm.py):

```sh
python3 tools/sixm/Test-DirectTerm.py --server /absolute/path/to/revived-server --bot /absolute/path/to/revived-bot
```

It sends SIGTERM only to its own temporary server process after its own bot has joined.

## Players come back by themselves

When a server restarts, crashes or stops answering for 10 s, each player's game joins it again without going back to the
launcher. A panel at the top of the screen shows why the session ended and counts down. Holding Backspace, or View on a
controller, for a second stops it. There is nothing to set on the server.

| The session ended because | The game |
| --- | --- |
| the server shut down or restarted | joins again |
| the server stopped answering for 10 s | joins again |
| the player was kicked, banned or dropped by a script | stays out |
| the player closed the game or stopped the countdown | stays out |

**Waits.** The first try comes 2 to 10 s after the session ends, the second 4 to 12 s after the first failed, then 8 to 20,
15 to 30, and 20 to 40 s for every later one. Each game picks its waits at random within those ranges, so 128 players don't
return in the same instant. A try that gets no answer takes 3 s (6 s through a relay). The game gives up 10 minutes after
it lost the server. A session or a place in the queue that lasted a minute starts the count over.

**A server that refuses ends it.** Banned, not on the allowlist, wrong password, server full with no queue, another SixM
version, refused by a script, or another server key: the game stops trying and shows the reason. Only a server
that is silent is tried again. This includes refusals that ask to try later: paused joins, and, on a server that checks
client mods, more than 8 players of one network joining at once.

**The same checks as the first time.** A return is a new join: a new encrypted connection, the player's own key, the password,
bans, the [queue and deferrals](joining.md). The server must prove the same [key](server-identity.md) as before, also when it
was first seen in this game session. A returning player has no reserved place, so on a full server with a queue they wait
in it. Scripts see `playerDropped` and `playerConnecting` as for any player, and get a new player id.

**What is cleared first.** Other players, their vehicles and the server's entities leave the game, client scripts stop with
their pages, drawings and voice settings, and state bags, replicated convars and what scripts chose for voice are forgotten. After the join, the resources the server
runs now start fresh, and the game downloads the files that changed.

**Kicks.** A kick is one UDP packet, and losing it would look like a silent server. For 15 s after removing a player the
server therefore answers anything that game still sends with the goodbye again. The player can still join by hand, unless banned.

Limits:

- The address is looked up once, when the game starts. A server that moves to another address while it is down isn't found.
- Objects the player broke in the old session stay broken in their game.
- If every packet from the server is lost for 10 s right after a kick, the game can't know of the kick and comes back. Use a ban to
  keep someone out.

## Supervisor

```
sixm-server --supervise [--max-failures N] [the usual arguments]
```

The supervisor runs the server as a child process with the same arguments and the same
console input, and passes its output through. When the server exits:

| Exit | Supervisor |
| --- | --- |
| 0 (`quit`) | Stops. |
| 3 (planned restart) | Starts it again at once. |
| 2 (bad arguments or config) | Stops: it would fail the same way again. |
| anything else (panic, crash, kill) | Writes a crash report, waits 1 s (doubling to at most 30 s) and starts it again. After N failures in a row (default 5) it gives up with exit code 1. A run of 10 minutes or more clears the count. |

With [server updates](updates.md) the supervisor may run another build than itself, and leaves a new build
that crashes 3 times in a row for the one before it.

Without `--supervise` a server with `restart_times` warns at start that it will stop and
not come back at each restart.

## Crash reports

Reports are written to `crash-reports/` in the server's working folder and never sent anywhere:

- `server-<time>-panic.txt`: written by the server when it panics, with the message,
  place, thread, uptime and a backtrace.
- `server-<time>-exit.txt`: written by the supervisor for any other unplanned exit, with
  the exit code or signal and the last 200 log lines.

Before writing, memory addresses, IP addresses, long hex values (identifiers, keys) and the
user name in home folder paths are replaced (`0x<addr>`, `<ip>`, `<hex>`, `<user>`), so a
report can be shared to get help. The newest 20 reports are kept.

Players' game clients keep their own redacted reports and can send them to the server with consent; those go to
`crash-reports/clients/` ([screenshots.md](screenshots.md#crash-reports)).

## Tests

- `server/src/restart.rs`: warning schedule, late start, stalls, several times across midnight,
  manual restart and cancel, clock changes.
- `server/src/health.rs`: tick window, JSON and Prometheus output, refused non-local peers
  and foreign `Host` headers, a real TCP fetch.
- `server/src/supervise.rs` and `server/tests/supervise.rs`: backoff, stop after N failures,
  count reset; the real binary failing twice and giving up with two reports, and a planned
  restart coming back before `quit` stops it.
- `server/src/crash.rs`: redaction and report retention.
- `crates/revived-net/src/rejoin.rs`: which endings are tried again, the waits, how 128 players spread out, giving up. It
  runs without the game.
- `server/tests/session/rejoin.rs`: real server sessions over a simulated network: 64 players back after a restart, 24 players through three
  restarts with 20% loss and reordering, a dropped connection, a server that hung, a server back after 8 minutes, giving up, and a lost
  kick, a kick while returning and a full server.
- `client/src/core/net.rs`: the client's own network thread against a real server over UDP: a restart and then a kick, a
  changed password or key, and stopping while in the queue.
- `client/src/core/session.rs` and `client/src/overlay/rejoin.rs`: the countdown, holding the key, and the panel's layout.

Not verified in game: players seeing the warnings in GTA VI's chat, and coming back after a restart. The panel's window was
only drawn under Wine.
