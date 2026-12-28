# Server information over HTTP

A server answers the three pages that tools and server lists know from FiveM:

| Page | What it says |
| --- | --- |
| `/info.json` | `resources` (names of the running ones), `server` (SixM's version), `vars` (the convars set with `sets`) and `version`, a number that changes when any of them does |
| `/players.json` | For each player `id`, `name`, `endpoint`, `identifiers` and `ping` |
| `/dynamic.json` | `clients`, `sv_maxclients`, `hostname`, `gametype`, `mapname` and `iv`, the `version` of `/info.json` |

They are on the **game's port number over TCP**, 7777 unless you changed it: `http://25.1.2.3:7777/players.json`. That is the
port that sends resources' files to players, so a server whose players can download has nothing more to open. With
`assets = false` nothing listens there and the pages are off too. The server's log says at the start where they are.

The pages are written about once a second. Asking for them costs the game loop nothing.

## What they never say

Anyone can read the pages, so they hold only what is public already.

- **No addresses and no identifiers.** `endpoint` is always `127.0.0.1` and `identifiers` is always empty. The fields are there
  because tools expect them.
- **No convars except those set with `sets`**, or by a script with `SetConvarServerInfo`, `SetGameType` or `SetMapName`. `gametype` and
  `mapname` follow the same rule, so write `sets gametype "Race"` in `server.cfg`. A name that says it holds a secret, such as
  `rcon_password`, stays out even with `sets`.
- **No ping.** The server doesn't measure it, so `ping` is always 0.
- **No names** with `discovery_player_names = false`, and none on a server whose config puts players into routing buckets by name.
  `/players.json` is then an empty list. `clients` still counts everyone. Players whom a script moved to another bucket are listed like
  the others, without their bucket.

## Turning them off

```toml
info_pages = false     # in sixm-server.toml; the paths then answer 404
```

## Limits

Each address may ask for each page 4 times a second, and 10 times at once after a pause. More gets `429 Too Many Requests`. All of
one IPv6 /64 network counts as one address. `server.cfg` can change it, with FiveM's names, also while the server runs:

```cfg
set rateLimiter_http_players_rate 10
set rateLimiter_http_players_burst 30
```

The same for `http_info` and `http_dynamic`.

`sv_requestParanoia` turns away floods that come through proxies or browsers:

| Value | Effect |
| --- | --- |
| 0 | Off (the default) |
| 1 | An address that sends a request with a `Via` header is locked out of the port for ten minutes |
| 2 | The same for an `Upgrade-Insecure-Requests` header, which every browser sends. The three pages answer `Nope.` to everyone |
| 3 | The same, and such a request gets no answer at all |

An address that is locked out can't download resources either. Someone who opens your server's page in a browser at level 2 can't
join for ten minutes, and a player whose network adds a `Via` header can't at level 1. Lowering the value lets everyone back in.
Behind a [proxy](proxies.md#a-web-proxy) named in `sv_proxyIPRanges` all of this goes by the visitor's own address, and the proxy's own `Via`
header doesn't count. A proxy that isn't named is locked out like anyone. Requests from the server's own machine are refused but never locked out.
