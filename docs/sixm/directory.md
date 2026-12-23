# Server directory, join codes and invitations

SixM servers can be listed in a directory and joined with a short code. It covers the
"Server metadata and directory" and "Invitations" rows of [FEATURE-PARITY](FEATURE-PARITY.md).
FiveM players find servers in the [server list](https://docs.fivem.net/docs/server-manual/setting-up-a-server/)
and join by `cfx.re/join` codes. SixM offers the same experience without any Cfx.re, Rockstar or
other outside service: the directory is a small program you run yourself (`sixm-directory`), and
nothing is listed unless the server's operator opts in.

The code is [`crates/sixm-directory`](../../crates/sixm-directory) (the directory, its HTTP API
and the client), [`server/src/directory.rs`](../../server/src/directory.rs) (the game server's side)
and [`launcher/src/servers.rs`](../../launcher/src/servers.rs) (the launcher's list and code lookup).
The game protocol is unchanged.

## Running a directory

```
sixm-directory [--bind ADDR:PORT] [--state FILE] [--ttl SECONDS] [--trust-proxy]
```

| Option | Default | Meaning |
| --- | --- | --- |
| `--bind` | `0.0.0.0:7790` | TCP address to listen on |
| `--state` | `sixm-directory.json` | Where open invitations and replay timestamps are kept (`""` = memory only) |
| `--ttl` | `180` | Seconds a listing lives after its last heartbeat (at least 30) |
| `--trust-proxy` | off | Take each client's address from the last `X-Forwarded-For` entry. Use it only behind a proxy you run. |

The release archive ships it as `server/sixm-directory.exe`. It needs one open TCP port.
The API is plain HTTP. Every write is signed (below), so nobody can register, change or
remove a server they don't hold the key of. If the list itself should be private in transit,
put the directory behind a TLS proxy.

## Listing a server (opt-in)

A server contacts a directory only when its config sets both:

```toml
lobby = "public"                     # "public" = listed, "private" = join code only
directory = "directory.example:7790"
```

With `lobby = "local"` (the default) or no `directory`, the server never contacts one. In the
launcher, Host offers Public and Private once Settings > You names a directory.

- **Key.** On first use the server creates `sixm-server.key` in its working folder: a secret seed
  from which its directory key is derived, the same way a player's per-server key is (protocol 3
  identity crypto, [protocol.md](../protocol.md#player-identity-sixm-v03-protocol-3)). Keep it
  secret and back it up. Losing it gives the server a new join code
  and warns every player, because the [key players know it by](server-identity.md) comes from the same seed.
- **Heartbeats.** Every 60 seconds the server sends its name, description, tags, player count,
  limit, version, password flag, PvP rule and world sync flag. A heartbeat failing never affects
  the game. A failure is logged once, and heartbeats keep trying every minute.
- **Expiry.** A listing disappears 180 seconds after its last heartbeat (three missed beats).
- **Withdrawal.** On `quit` the directory worker finishes the job it already
  selected past its shutdown check, even if the request has not been sent yet.
  It then attempts withdrawal without dispatching queued refreshes or host commands. The game server waits at most 3 seconds. A slow or
  offline directory may still leave the listing visible until expiry. A
  successful withdrawal also removes its invitations. The launcher's STOP SERVER asks the server to quit before it
  stops the process.

### Console commands

| Command | What it does |
| --- | --- |
| `joincode` | Shows the server's join code and whether the directory is answering. |
| `invite [minutes] [uses]` | New invitation code. Defaults: 60 minutes and any number of joins. At most 7 days and 50 open invitations. |
| `uninvite CODE` | Revokes an invitation at once. |

These commands are console-only: players can't run them from chat. The launcher's Host page
shows the join code and the newest invitation, and "New invitation" runs `invite 60`.

## Codes

Codes have 8 symbols in Crockford's base 32, shown as `ABCD-EFGH`. Case, dashes and spaces
don't matter, and `O`, `I` and `L` are read as `0`, `1` and `1`.

- A server's **join code** is derived from its key, so it stays the same across restarts of the
  server or the directory. It works while the server is registered, whether listed or not. A
  private server can be joined by its code but never appears in the list.
- An **invitation** is random. It expires, can be limited to a number of joins, and can be
  revoked. A player using an expired, used-up or revoked invitation is told which. A revoked
  or expired invitation is remembered for a day to give that message, then forgotten.

A server behind a home router can name a [relay](hosting.md) in its heartbeats (an optional `relay`
field, ignored by older directories and launchers). Lookups and the list then carry it, and the game
tries hole punching first and joins through the relay if the direct path stays silent.

Heartbeats also carry the server's public key (an optional `server_key` field, 64 hex digits, ignored by older
directories and launchers). Lookups and the list pass it on, so a player's first join by code is
[checked](server-identity.md) too. That is only as safe as the way to the directory: it speaks plain HTTP and doesn't
sign its answers, so put it behind a TLS proxy if that matters. A key the player already remembers for the address wins.

In the launcher, players type a code into "Invite code" on Servers. The launcher asks the
directory set in Settings > You and joins the address it returns. Direct addresses still work
as before, with or without a directory.

## Privacy

A listing publishes only:

| Field | Source |
| --- | --- |
| Address | The IP address the directory saw the heartbeat come from, plus the game port. The server can't claim another address, so nobody can point players at a third party's machine. |
| Join code | Derived from the server's key |
| Name, description, tags | The server's config, cut to the status-answer limits (48, 200, five tags of 20) |
| Players, limit, version, password, PvP, world sync | Live status |

The directory never receives player names, player identifiers, uptime or the server's identity
scope. It never publishes the server's key. Private servers don't appear in `/v1/servers`. To
make guessing codes impractical, lookups are limited to 30 a minute per address, whether
found or not. One address can register at most 4 servers and the directory holds at most 10,000.

## Player names in direct and LAN discovery

Set `discovery_player_names = false` in the game server's TOML config to omit player
names from unauthenticated direct and LAN UDP status replies. The player count, capacity,
and other server metadata still appear. The default is `true` (names in single-world
replies); routed servers already omit names, and directory listings never include them,
regardless of this setting.

This does not make the server unreachable or change who can connect. Authenticated
players still receive normal rosters and join events. Server-side logs, scripts, and
operator tools are unchanged. Older launchers may say “Nobody yet” in the name panel
even when the separate player count is nonzero.

### Check local UDP discovery without the launcher

On the host, from a source checkout, query the game UDP port directly:

```sh
cargo run --locked -p revived-net --example discovery_status -- 127.0.0.1:7777
```

For example, `players=2 capacity=16 names=not-listed` means the reply reported two
players but included no names. `names=listed` indicates names were present; this
command never prints them or other server metadata. An empty name list alone does not
tell you why names are absent, and does not mean the server is empty.

The command accepts only a numeric `127.0.0.1` endpoint with a nonzero port. It sends
one standard query and accepts a matching reply within a bounded wait (up to one
second); it never joins or broadcasts. Exit 2 means incorrect usage. Exit 1 means no
matching reply or a local socket failure, not proof that the server is offline. A
successful reply checks UDP discovery only, not external reachability or playability.

## API (version 1)

The directory API has its own version, separate from the game protocol. Every JSON body
carries `"api": 1`. A directory refuses any other version, and any path outside `/v1/`, with
a message naming the version it speaks. Refusals are `{"api":1,"error":"..."}` with an HTTP
status: 400 (bad request, wrong version or clock), 401 (signature), 404 (unknown), 409
(replay or not registered), 410 (expired, used up or revoked invitation), 429 (too frequent)
or 503 (full).

| Request | Body | Answer |
| --- | --- | --- |
| `GET /v1` | | `api`, `service`, `version`, `listed` |
| `GET /v1/servers` | | `servers`: `address`, `code`, `info` |
| `GET /v1/resolve/<code>` | | `address`, `code` (the server's), `kind` (`server` or `invite`), `name`, `password`. Using an invitation counts one join. |
| `POST /v1/heartbeat` | `time`, `port`, `listed`, `info` | `code`, `listed`, `expires_in` |
| `POST /v1/withdraw` | `time` | `withdrawn`, `invites_removed` |
| `POST /v1/invite` | `time`, `minutes`, `uses` | `code`, `expires_at`, `uses` |
| `POST /v1/revoke` | `time`, `code` | `revoked` |

**Signatures.** A `POST` carries `X-SixM-Key` (the server's directory public key, 64 hex digits)
and `X-SixM-Signature` (Ed25519, 128 hex digits) over:

```
"SixM directory request v1\0" ‖ u16 LE path length ‖ path ‖ body bytes
```

The signature is checked strictly: weak keys and non-canonical signatures are refused. A
signature for one path or body can't be reused for another. `time` is Unix seconds. It must be
within 300 seconds of the directory's clock and newer than the last request from that key. That
makes a captured request useless, even after the directory restarts, because the newest
timestamps are saved. A server heartbeats at most every 15 seconds.

## Tests

`cargo test -p sixm-directory`, `cargo test -p revived-server directory` and
`cargo test --manifest-path launcher/Cargo.toml servers` cover:

- Listing expiry and refresh.
- Forged keys, tampered bodies, signatures reused across requests, replays and stale or future
  timestamps.
- Other API versions.
- Withdrawal, which also ends invitations and can't be replayed.
- Private servers staying unlisted while their code works.
- Expired, used-up and revoked invitations, including revocation by another server.
- Code-guessing limits and per-address limits.
- State surviving a restart.
- A full register, invite, resolve and withdraw over TCP, including from the game server's thread.
- An offline directory: logged once, shutdown doesn't hang, the launcher list falls back to
  favourites, recent servers, the LAN and cached directory servers that still answer.

Not yet verified across separate networks or in game. That is the v0.3 exit test in the
[roadmap](ROADMAP.md).
