# Server updates

A dedicated server can install newer builds of itself: it checks a place you choose, verifies what it
finds, switches when nobody is playing or at a planned restart, and goes back to the build before
if the new one keeps crashing. It is off until you configure it. SixM runs no update service: the
place is an https address or a folder that you, or someone you trust, publish builds to.

There is no game protocol change.

## Turning it on

```toml
update_source = "https://example.com/sixm"   # or a folder; "" (the default) turns updates off
update_key = "<64 hex digits>"               # the public key the release list is signed with
update_mode = "notify"
update_check_hours = 6                       # 1 to 168
update_protocol_changes = false
```

Run the server with [`--supervise`](monitoring.md#supervisor). Without it, updates are only reported.

| `update_mode` | A newer build goes in |
| --- | --- |
| `notify` (default) | when you type `update_server now` |
| `restart` | at the next planned restart (`restart_times` or `restart_server`) |
| `empty` | once nobody has played, joined or queued for a minute, or at the next planned restart |

`update_key` is required. It takes up to four keys with commas, so a new key can be added before the
old one is dropped. An address must be `https://` and can't hold a user name, password or query;
`http://` works for this machine only. The first check comes 30 seconds after the start.

A build that speaks another [protocol](../protocol.md) turns away players who don't have the
matching client. No mode installs one by itself unless `update_protocol_changes = true`. It is downloaded
and kept for `update_server now`.

## Commands

From the server console, the [dashboard](dashboard.md)'s Updates page, or chat with the
`command.update_server` ACE:

| Command | What it does |
| --- | --- |
| `update_server` | Say which build runs, what is available and what happened last |
| `update_server check` | Look for a newer build now |
| `update_server now [5]` | Install the newest build and restart, warning players this many minutes ahead (`30s` for seconds). Without a delay: one minute, or at once when nobody is on. Also installs a build that failed here before or changes the protocol. |
| `update_server cancel` | Don't install the waiting build. The automatic modes then leave that version alone. |
| `update_server rollback [5]` | Go back to the build before this one, or to the installed server |

`restart_server cancel` only stops the restart: the build goes in at the next planned one, and an empty
server doesn't restart for it by itself.

## What is checked

1. The release list must carry a valid Ed25519 signature by `update_key`. Nothing in it is used before that.
2. It must not have expired, and must not be older than the newest list this server has seen, so nobody can
   bring back a withdrawn build with an old list. Its version must be newer than the running one.
3. The archive must have exactly the size and SHA-256 in the list.
4. Only its `server/` folder is unpacked. Links and paths that leave the folder are refused, and so are names that clash or that Windows can't hold.
5. The new program must start on this machine (`--version`) and be the version the list says. A build for
   another system or a newer C library stops here, with the old server still running.

A signature proves who published a build, not that the build is good. Anyone holding the private key
can run code on every server that trusts it. Someone who controls the address but not the key can
withhold updates, which shows as an error once the last list expires, but not change them. A server
that has never seen a list can't tell an old, unexpired one from the newest.

## Switching and rolling back

Builds go into `sixm-updates/builds/<version>/` in the server's folder. The server you installed is never
changed. The supervisor starts the chosen build with the same arguments, folder and console.

A new build is on trial until it has run for 10 minutes. During the trial the supervisor goes back to the
build before it at once when the new one:

- crashes 3 times in a row (fewer if `--max-failures` is lower),
- refuses the server's arguments or config, or
- can't be started.

If the build before then crash-loops as well, the installed server is next. A build that failed is remembered and not installed again by itself. The reason is in the server log, in
`update_server` and in [`crash-reports/`](monitoring.md#crash-reports). The count survives a machine restart.

To leave updates for good, use `update_server rollback` until the installed server runs and set `update_source = ""`, or stop the server and
delete `sixm-updates/`. Replacing the installed server by hand with a newer one also wins over older builds.

Limits:

- Only the program goes back. Bans, resource storage and other files stay as the newer build left them.
- A build that hangs without exiting is not noticed.
- Give each server its own folder: two servers can't share `sixm-updates/`.
- The supervisor itself stays the installed version. Replace the installed server now and then.

## Publishing builds

Make a key once, on a machine you trust, and keep the file private and backed up:

```sh
sixm-server --make-update-key sixm-update.key    # prints the update_key line for servers
```

Put the archives into one folder and sign the list:

```sh
sixm-server --sign-update sixm-update.key out 0.0.92-sixm.3 \
  windows-x86_64=SixM-0.0.92-sixm.3.zip \
  linux-x86_64=SixM-0.0.92-sixm.3-linux-x86_64.zip
```

Name every platform in one go; signing the same version again with one missing is refused. A list is good for
180 days (`--valid-days N` changes that): sign it again before then, even without a new build.

To withdraw a build, sign a list with the version servers should have instead and add `--revoke <version>`.
Servers where the withdrawn build only waits drop it, and servers that run it log a warning. Nothing goes back by itself.
Withdrawals carry over when you sign again in the same folder.

Signing writes `sixm-update.txt` and `sixm-update.txt.sig`. Upload the archives first and these two last.
For a public GitHub repository, attach all of them to a release and use
`https://github.com/<owner>/<repository>/releases/latest/download`. A private repository's downloads need a
sign-in, which the server doesn't do: use a folder instead.

A release marked as a prerelease is not "latest" on GitHub, so that address skips it. SixM's own releases are
prereleases and carry no signed list yet.

- Windows: `tools/sixm/Build-Release.ps1 -Sixm 3 -UpdateKey sixm-update.key` makes and signs the release
  archive. Add `-LinuxArchive out\SixM-0.0.92-sixm.3-linux-x86_64.zip` to sign the Linux one with it.
- Linux: `tools/sixm/Pack-Server.py --revision 3 --out out` packs a built server as
  `SixM-<version>-sixm.<revision>-linux-<arch>.zip`, or use Docker below. The revision is 1 or more.
  For stable builds from 0.1.0 onward, replace `--revision 3` with
  `--stable-version X.Y.Z` (Docker build argument `STABLE_VERSION=X.Y.Z`).
  The version must match Cargo.toml. The archive and its root use
  `SixM-vX.Y.Z-linux-<arch>` and BUILD.txt contains only `X.Y.Z`.
  Omitting both options stages the server directory without an archive.
  Packaging alone does not publish a release.

The list is plain text:

```
sixm-update 1
version 0.0.92-sixm.3
issued 1797900000
expires 1813452000
revoked 0.0.92-sixm.2
archive linux-x86_64 SixM-0.0.92-sixm.3-linux-x86_64.zip 9437184 <sha256>
```

An archive holds `server/sixm-server` (`.exe` on Windows), at its top or inside one folder. `BUILD.txt` beside
an installed server tells it its release number; without it the server counts as older than any numbered
release of its version.

## Docker

Optional, for Linux hosts. The [Dockerfile](../../tools/sixm/docker/Dockerfile) builds the server from this
checkout and runs it under the supervisor as an ordinary user. From the repository root:

```sh
docker build -f tools/sixm/docker/Dockerfile -t sixm-server .
docker run -d --name sixm --network host -v sixm-data:/data --restart unless-stopped sixm-server
```

`/data` holds `sixm-server.toml`, `server.cfg`, resources, bans, keys and installed updates, so they survive a
new container. `docker stop` gives players a goodbye. Add `-i` to type into the console with `docker attach`.

`--network host` keeps the [health endpoint](monitoring.md#health-endpoint) and [dashboard](dashboard.md)
reachable on the host's own `127.0.0.1`. With `-p 7777:7777/udp -p 7777:7777/tcp` instead, the game works but
those two can't be reached from outside the container.

An image with a newer server takes over from older installed updates. To make only the signed-update archive:

```sh
docker build -f tools/sixm/docker/Dockerfile --build-arg REVISION=3 --target archive --output out .
```

C# resources need the .NET 10 runtime, which the image leaves out.

## Tests

- `server/src/update/tests.rs`: lists, signatures, changed and oversized archives, unsafe paths, every mode,
  rollback through the supervisor's loop, damaged state, a feed over HTTP.
- `server/tests/update.rs`: the real server installs itself as a newer build, leaves a crash-looping one and
  rolls back by hand; a SIGTERM to the supervisor stops the server cleanly.

Not verified in game, and not run on Windows yet (only compiled for it).
