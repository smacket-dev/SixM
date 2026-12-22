# SixM asset HTTP delivery through local Caddy

On 2026-12-17 UTC a Linux loopback run used the SixM server and stock asset
fetcher from `d5586d1c7b086b303be9fb57d912067668f71298` (tree
`cbf7cf28a7c7675e0a3bc5a52c547691cbdfaa91`). The Caddy binary matched the
binary in the [official Caddy 2.10.2 Linux amd64 archive](https://github.com/caddyserver/caddy/releases/tag/v2.10.2)
(archive SHA-256 `5c218bc34c9197369263da7e9317a83acdbd80ef45d94dca5eff76e727c67cdd`).

Build the two binaries with the locked dependency cache:

```sh
cargo build --locked --offline -p revived-server
cargo build --locked --offline -p sixm-assets --example fetch
```

In a new scratch server directory, declare a file `probe.txt` in a resource
named `asset_probe`: use `fx_version 'cerulean'`, `game 'gta6'` and
`file 'probe.txt'` in `fxmanifest.lua`. The file contains
`SixM asset proxy fixture` followed by one LF. Start it with
`ensure asset_probe` in `server.cfg`. In `server.toml`, set
`resources = "resources"`, `server_cfg = "server.cfg"`, `assets = true`,
`bind = "127.0.0.1"` and pick a free port `P` for both TCP and UDP.
Use a local lobby, empty directory address, and leave health, dashboard
and resource HTTP handlers off. Run `revived-server --config server.toml`
from the scratch directory. Wait until its asset manifest lists `probe.txt`.

Run Caddy with its admin API and automatic HTTPS disabled, listening only
on `127.0.0.1:Q` at a different free port. Route only
`/sixm/assets/v1/*` to `127.0.0.1:P` without rewriting the path and enable
HTTP access logs. Run the following twice with the same path, absent before
the first invocation:

```sh
/path/to/target/debug/examples/fetch "127.0.0.1:$Q" /path/to/scratch/cache
```

- Cold: one file downloaded, 25 bytes. The cache blob bytes matched the
  fixture exactly, SHA-256
  `846e00418fb06d7839f74ba76bf8d0c41cc6f7b83ba56bc9901aa75380e80d19`.
- Warm: one cached file, zero bytes downloaded. Both runs used manifest
  SHA-256 `75f52d53f6235a756aff430465f465f6474acab13a51371fb9eded6c96e35096`.
- Caddy recorded, in order: manifest 200, blob 200, manifest 200, with no
  second blob request. Both processes stopped cleanly.

This tests the asset TCP path and cache, not the separate Lua HTTP proxy
fixture. It does not test a proxied player join, public hosting, TLS,
native asset loading or custom interfaces, and closes no acceptance gate.
