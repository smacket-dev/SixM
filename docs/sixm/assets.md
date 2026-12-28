# Resource files and streamed assets

SixM sends each running resource's declared `files` and its `stream/` folder to players, the way
FiveM's public [resource manifest](https://docs.fivem.net/docs/scripting-reference/resource-manifest/resource-manifest/)
and streaming documentation describe it. Scripts read and write resource files with
`LoadResourceFile` and `SaveResourceFile`, and on the server with [`io` and `fs`](files.md) too. Written from FiveM's public documentation only. What
may be delivered at all is in the [add-on policy](assets-policy.md).

Code: [`crates/sixm-assets`](../../crates/sixm-assets) (manifest, server, client cache),
[`server/src/assets.rs`](../../server/src/assets.rs), [`client/src/sixm/assets.rs`](../../client/src/sixm/assets.rs),
and [`crates/sixm-resources/src/files.rs`](../../crates/sixm-resources/src/files.rs) (path checks).

## Resource files from scripts

| Function | Where | Behavior |
| --- | --- | --- |
| `LoadResourceFile(resource, file)` | Server and client | The file's contents as a string, or `nil` if there is no such file. On the server it reads any started resource's folder. On the client it reads the files that resource delivered (its `files` and `stream/` entries). |
| `SaveResourceFile(resource, file, data, length)` | Server | Writes `data` (its first `length` bytes; `-1` means all) and returns `true`. The file is replaced atomically (a temporary file, then a rename), and missing folders are made. The [limits for files](files.md#limits) hold for both. |

Paths are relative to the resource folder; `\` counts as `/`. Both functions refuse, log the
reason as a script error line and return `nil` or `false` for:

- absolute paths, drive letters (`C:`), `..`, `.` and empty parts, `:` (NTFS streams), control
  characters and `* ? " < > |`;
- a path that leads out of the resource folder through a link (links that stay inside work);
- files over 16 MiB (or half the resource's Lua memory limit, if lower).

**Differences from FiveM, on purpose:** a resource saves only into its own folder, and into another one's once the owner allows it with
[`add_filesystem_permission`](files.md#other-resources-files). It can't save `.dll` files, and a refused path is logged instead of failing silently.
Client scripts can't save files.

A client's scripts start once all the files their resource delivers are there, so a script can read them as it loads. If the
download makes no progress for 30 seconds, the scripts start without them and the log says so.

## Delivery

The server lists the files of its running resources in a manifest whenever a resource starts,
stops or restarts:

- every file matched by `file`/`files` (the `ui_page` must be one of them);
- every file under `stream/`, any depth up to 16 folders. Names starting with `.` are skipped.

Each entry pins the file's size and SHA-256. The manifest's own SHA-256 is its version.
Files are hashed on a worker thread, so a large `stream/` folder never holds up the game loop;
unchanged files are not hashed again on the next start.

Left out, with a line in the server log (`[race] not delivered to players: ...`):

- programs, libraries and system scripts (`.exe`, `.dll`, `.asi`, `.bat`, `.ps1` and the other
  types listed in the [policy](assets-policy.md));
- files whose real location is outside the resource folder;
- `stream/` files the game can't load, and all but the first of two with one name ([add-ons](addons.md#conflicts));
- files over `assets_max_file_mib`, and files past `assets_max_total_mib` in all.

### The asset server

It answers HTTP on **TCP**, at the same address and port number as the game's UDP socket (so a
server on UDP 7777 serves files on TCP 7777). Forward or allow both on the firewall. The game
protocol is unchanged: clients find the server by its game address, or where `files_address` says.
Files can also come from [download mirrors and through a web proxy](proxies.md).

| Request | Answer |
| --- | --- |
| `GET /sixm/assets/v1/manifest` | The manifest (plain text), `ETag` = its SHA-256; with `X-SixM-Nonce`, also its [signature](#signature) |
| `GET /sixm/assets/v1/blob/<sha256>` | One listed file; `Range: bytes=N-` gives 206 from byte N |
| `GET /sixm/assets/v1/mirrors` | The [download mirrors](proxies.md#download-mirrors) and the resources each has, signed like the manifest |

Anything else is 404 (unknown or unlisted file), 405 (not `GET`), 416 (bad range) or 400. A
file that changed on disk after it was listed is refused (404) until its resource restarts, so
players never get bytes that don't match the manifest.

`server.toml` settings:

| Key | Default | Meaning |
| --- | --- | --- |
| `assets` | `true` | `false` turns delivery off |
| `files_address` | none | Where players get files instead, such as `https://files.example.com`: see [proxies](proxies.md#a-web-proxy) |
| `info_pages` | true | [`/info.json`, `/players.json` and `/dynamic.json`](server-info.md) on the same port |
| `assets_connections` | 64 | Downloads at once; more get 503 with `Retry-After` |
| `assets_per_address` | 4 | Downloads at once from one address |
| `assets_rate_kib` | 0 | Pace each download to N KiB/s (0 = unpaced) |
| `assets_max_file_mib` | 256 | Largest delivered file |
| `assets_max_total_mib` | 4096 | Largest total |

Every read and write has a 10 second timeout and a request head is at most 8 KiB. The server
itself has no TLS ([a proxy](proxies.md#a-web-proxy) adds it): integrity comes from the SHA-256 pins, and nothing private is served (only files that
resources declare for players).

### Signature

A client that sends `X-SixM-Nonce` (64 hex digits, fresh each time) gets `X-SixM-Key` (the server's public key) and
`X-SixM-Signature` (Ed25519, 128 hex digits) over:

```
"SixM asset manifest v1\0" ‖ nonce ‖ SHA-256 of the manifest
```

The key is the one the server [proves to players](server-identity.md), derived from the secret seed in
`sixm-server.key`. Checks are strict, as for directory requests. The launcher uses this for
[add-ons](addons.md) and the game for every list: it must be signed with the key the server proved.
The UI index (`GET /sixm/assets/v1/ui`) is signed the same way, over its own SHA-256. The game asks for neither before
the server proved its key, so a server the player didn't accept can't show pages.

## The client cache

The client syncs on its own thread when it starts, then checks the manifest every 20 seconds,
so a restarted resource is fetched again. Joining does not wait for it.

The cache lives in `sixm-cache\assets` next to the mod DLL:

```
blobs\<sha256>            files whose size and SHA-256 were checked
partial\<sha256>.part     unfinished downloads
servers\<address>\current the active manifest for that server
servers\<address>\previous the one before it
servers\<address>\signer   the key of the server both came from
```

- **One server's files.** When the server at an address proves another key than the one in `signer`, the game forgets the
  manifests kept for it before it uses any. Files both servers have aren't downloaded again.
- **Integrity.** Every download is checked against its size and SHA-256 before it enters
  `blobs`. A server that sends more than the manifest says is cut off. A mismatch deletes the
  part and the sync fails; the next sync fetches the file again. A cached file is hashed again
  the first time each session uses it (and whenever its size or time changes); a damaged one
  is fetched again (counted as `repaired`).
- **Resume.** An interrupted download keeps its part, and the next attempt asks for the rest
  with a byte range. Within one sync a dropped connection is resumed up to 3 times.
- **Atomic activation.** Only when every file of the new manifest is in place and checked is
  the manifest written (`next`, flushed) and swapped in with two renames: `current` becomes
  `previous`, `next` becomes `current`. A failure anywhere leaves `current` as it was, so an
  interrupted upgrade keeps the old files in use. If the process stops between the two
  renames, the client uses `previous`. On a stopped, trusted cache, the operator can
  finish just that phase using the original numeric server address and an independently
  known SHA-256 of the staged manifest:
  `cargo run -p sixm-assets --example fetch -- 127.0.0.1:7777 cache --finish-activation EXPECTED_SHA256`.
  It never resolves or contacts the server. Under the existing cache lock, it refuses if
  `current` is occupied, `previous` or `next` is missing, or `swap` or `next.tmp` remains.
  Both retained manifests and their blobs must pass the same bounded offline checks as
  rollback recovery. On success only `next` becomes `current`; `previous` remains available
  for normal rollback. No files are repaired or overwritten, no automatic action is taken,
  and this is not a power-loss durability guarantee.
- **Rollback.** `Cache::rollback` (or `cargo run -p sixm-assets --example fetch -- <server>
  <cache> --rollback`) checks every file of `previous`, then swaps it with `current`; rolling
  back again goes forward.
  If a manual rollback is interrupted between its renames, stop cache clients and run
  `cargo run -p sixm-assets --example fetch -- 127.0.0.1:7777 cache --recover-rollback`
  with that server's original numeric address and existing cache folder. This does not connect to
  the server. If only the first rename happened it restores `current`; if the second happened
  it restores `previous`. It checks both retained manifests (512 KiB and 4,096 entries each)
  and their named blobs (128 MiB each and 512 MiB total unique bytes). It refuses ambiguous,
  oversized, incomplete or damaged sets, and never overwrites an occupied slot or accepts an
  unfinished activation. Sync, rollback and eviction for this shared cache remain blocked
  while a swap marker remains; other cache folders are independent. The cache checks only
  the fixed swap marker name in each existing server directory before allowing mutations.
  Use only a trusted cache and parent with no outside filesystem edits; this is not a
  power-loss durability guarantee.
- **Eviction.** After each sync, least-recently-used files that no server's `current` or
  `previous` needs are deleted until the cache is under its size limit
  (`SIXM_ASSET_CACHE_MIB`, default 2048), then unfinished parts. Kept sets are never evicted;
  a set bigger than the whole cache is refused before anything is downloaded.
- **Sharing.** Two games on one PC share the cache folder: a sync takes a lock on it, so the
  second waits instead of writing the same part. The system releases the lock if a game dies.
- **Ownership.** Files are stored by SHA-256, not by resource: two resources (or two servers)
  shipping the same bytes share one copy. Which resource a file belongs to is in the manifest.

`SIXM_ASSETS=0` turns the client side off. Client log lines start with `assets:`: progress
about once a second, then `assets: ready: N files, H from the cache, X MiB downloaded ...`.

**Add-on vehicles, maps and clothing** load only while the game starts. The launcher puts them in place first, for
players who turned that on: see [add-ons](addons.md). Other `stream/` files and `files` are for
`LoadResourceFile` and the [UI page](nui.md).

## Checking it without the game

For an existing trusted cache, inspect the asset set for the original numeric server address:

```
cargo run -p sixm-assets --example fetch -- 127.0.0.1:7777 cache --verify-active
```

This offline check takes the existing cache lock. It verifies the selected manifest and all
its cached bytes, not whether the set is current on the server. It checks `current` first
and considers `previous` only if the first manifest is absent or malformed within the
verification limits. It refuses a selected set with unreadable, oversized or damaged data;
a missing/damaged blob never triggers fallback to another set. It neither repairs nor
activates anything and does not create a cache or look up a hostname. Limits are 512 KiB
and 4,096 files per manifest, 128 MiB per blob and 512 MiB checked in total. The result is
an observation under the cache lock, not a promise about later edits. Use normal sync to
repair data; a successful repair may leave the manifest ID and activation state unchanged.
This is a standalone verification tool, not game client's startup or browser integration.

```
cargo test -p sixm-assets            # manifest, server, cache: resume, corruption, rollback, eviction
cargo run -p sixm-assets --example fetch -- 127.0.0.1:7777 cache
```

The tests run on loopback: first download then cache hit, a download cut mid-transfer and
resumed with a range, a corrupt transfer refused, a damaged cached file repaired, a file
changed on the server refused, oversized sets refused, an interrupted upgrade that leaves the
old set active, rollback and forward again, eviction keeping both kept sets, two syncs sharing
one cache, busy (503) retries, and requests the server must refuse.

The [local Caddy asset-cache smoke](evidence/asset-proxy-linux-2026-12-17.md)
records a clean download and warm cache hit using the same stock fetcher.
It does not configure the game client to use a separate asset address.
