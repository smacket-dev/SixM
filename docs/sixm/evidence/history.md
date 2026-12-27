# Test and release history

- 2026-12-26 [Windows WebView2 loading page and HUD](2026-12-26-webview.md) passed with a temporary host window on main and the combined #18 build.

- 2026-12-24 [LarpMoreBetter 0.8.1 and two bots](2026-12-24-lmb.md) reached the world on Windows. State exchange and rejoin worked. Dedicated bodies failed validation.
- 2026-12-24 [Windows public upgrade, rollback and undo](2026-12-24-public-rollback.md) passed with the published sixm.5 and sixm.6 archives.
- 2026-12-24 [Windows game startup on protocol 31](2026-12-24-windows-startup.md) reached the server and loaded two scripts. World entry and browser rendering remain open.
- 2026-12-24 [Windows protocol 31 Part A](v0.1-part-a-windows-37816a1.md) passed the 30-minute soak and four UDP sessions at `37816a1`.
- 2026-12-23 in this repository. [VODKA and two bots](2026-12-23-vodka-loopback.md) and [Windows UDP sessions](2026-12-23-windows-session.md) with the locally staged protocol 30 package.

Dated results as they were recorded. For the current state see the [feature comparison](../FEATURE-PARITY.md).
Pull request numbers, commits and CI runs here and in the other evidence files refer to SixM's original
development repository up to 2026-12-22, so they don't match this repository's own.

Workspace 0.0.91 and launcher 3.0.6. The original release list held four
prereleases: `v0.0.91-sixm.1` (launcher 3.0.3) from 426b23c, `v0.0.91-sixm.2`
(launcher 3.0.4) from 795a8e8, `v0.0.91-sixm.3` (launcher 3.0.5) from cd179eb and
`v0.0.91-sixm.4` (launcher 3.0.6) from 1293cc7.
The [roadmap](../ROADMAP.md) and [comparison](../FEATURE-PARITY.md) track open features.

- Baseline e9eb41d plus pre-existing changes passed a workspace build, 231 workspace
  tests and 57 launcher tests with three ignored. Saved the opt-in scope and routing
  work as 00039a3. Recorded the assessment in 4ce0ca0.
- b28e3de fixed stale snapshots, reliable ordering and session timing. 235 workspace
  tests passed. Four concurrent loopback bots passed in two worlds on Windows.
  Signed-in private release enumeration also passed.
- The Windows candidate pipeline adds path remapping, an example config, source
  references, actual test counts, upgrade notes, manifest and tamper checks.
  Run `git log -1 --oneline` to identify the current checkout.
- 2026-12-14: checked the published `v0.0.91-sixm.1`. The tag, the release target and
  the corresponding source link name 426b23c. A fresh download matched the GitHub
  asset digest and the pinned SHA-256 `2933d808…01fbb54`. `Test-Release.ps1` passed
  with version pins and tamper rejection. With launcher 3.0.4 the ignored signed-in
  tests listed, downloaded, verified and installed that release into a temporary folder.
- 803ac27 made launcher installs transactional and verifies whole packages. 74498c0
  fixed a server that ignored `quit` after a UTF-8 byte-order mark on stdin. A local
  `sixm.2` candidate from 74498c0 passed 236 workspace tests, 59 launcher tests with
  four ignored, release builds, the four-bot session and `Test-Release.ps1`. It was
  not published because CHANGELOG.md had no `sixm.2` entry.
- 2026-12-14: 795a8e8 added the `sixm.2` changelog, made packaging refuse release notes
  that do not start with the build, and added the bot timeout scenario to the candidate
  script. The candidate passed 236 workspace tests, 59 launcher tests with four ignored,
  release builds, both bot scenarios and `Test-Release.ps1`. Published as prerelease
  `v0.0.91-sixm.2` with SHA-256 `d4d9f909…af543edd8`. The tag and release target name
  795a8e8. A fresh download matched the local build and GitHub's asset digest and
  passed `Test-Release.ps1` with pins and tamper rejection.
- `signed_in_install` with launcher 3.0.4 code downloaded and verified both pinned
  releases, installed `sixm.1`, backed it up, upgraded to `sixm.2`, kept a server
  configuration and rolled back to `sixm.1`, all in a temporary folder. This exercises
  the updater functions, not the launcher window, the 3.0.3 launcher's self-update or
  a clean machine.
- 2026-12-14: window test on one PC, with the `sixm.1` archive extracted to a scratch
  folder and `APPDATA` redirected there. Update from the 3.0.3 window installed `sixm.2`
  and Restart swapped in launcher 3.0.4. Every file then matched the `sixm.2` package
  except `SHA256SUMS.txt`, which the updater never replaces. A local
  `sixm-server.toml` survived. Mod and launcher rollback from the 3.0.4 window restored
  every `sixm.1` file and launcher 3.0.3, kept the configuration and kept a `sixm.2`
  backup. Synthetic clicks did not reach the window, so a person clicked. Not a clean
  machine, and VODKA was not started.
- Updater fixes from that test: `SHA256SUMS.txt` is installed, kept and
  restored with the mod, and removed when a kept version has none. The rollback list
  names the installed `-sixm.<n>` build. Install is refused while a launcher restart is
  pending, and reinstalling a build keeps no duplicate. Launcher roll-backs keep the
  running launcher first. 61 launcher tests passed with four ignored, and the signed-in
  `sixm.1` to `sixm.2` upgrade and rollback test passed again.
- 2026-12-14: cd179eb bumped the launcher to 3.0.5 and added the `sixm.3` changelog.
  The candidate passed 236 workspace tests, 61 launcher tests with four ignored,
  release builds, both bot scenarios and `Test-Release.ps1`. Published as prerelease
  `v0.0.91-sixm.3` with SHA-256 `61f104bd…79019f70`. The tag and release target name
  cd179eb. A fresh download matched the local build and GitHub's asset digest and
  passed `Test-Release.ps1` with pins and tamper rejection.
- 2026-12-14: window test on one PC from the published `sixm.2` archive in a scratch
  folder, with `APPDATA` redirected there and `GH_CONFIG_DIR` set so the GitHub CLI
  kept its sign-in. A person clicked; synthetic clicks again mostly missed the window.
  The first Restart reopened 3.0.4: the test was started from Git Bash, so the swap
  script ran Git's Unix `find`, skipped the wait and failed the move silently. With a
  plain Windows PATH, Update from 3.0.4 installed every `sixm.3` file, and Restart
  started launcher 3.0.5. `SHA256SUMS.txt` stayed the `sixm.2` list, as expected from
  3.0.4. In 3.0.5 the rollback list showed the installed `0.0.91-sixm.3` and offered only
  `sixm.2`. Mod rollback restored every `sixm.2` file and removed the checksum list,
  because the 3.0.4 backup had none. The new `sixm.3` backup kept the stale `sixm.2`
  list. Launcher rollback disabled Install until Restart, then Restart started 3.0.4
  and kept a 3.0.5 copy matching the release. The server configuration survived
  every step. VODKA was not started.
- The swap script now calls `tasklist`, `find` and `ping` from System32 and retries the
  move for about 20 seconds. A new test runs it against a running exe with decoy tools
  first on PATH. 62 launcher tests passed with four ignored. Unreleased.
- Also unreleased: a mod backup keeps `SHA256SUMS.txt` only when every listed mod file
  matches, so a list left by launcher 3.0.4 or older is dropped. A launcher that starts
  with `SixM-Launcher.new.exe` beside it writes a swap script for itself and offers
  Restart again. 64 launcher tests passed with four ignored. The resumed Restart has not
  been clicked in the window.
- 2026-12-14: 1293cc7 bumped the launcher to 3.0.6 with those three fixes and added the
  `sixm.4` changelog. The candidate passed 236 workspace tests, 64 launcher tests with
  four ignored, release builds, both bot scenarios and `Test-Release.ps1`. Published as
  prerelease `v0.0.91-sixm.4` with SHA-256 `bdf5da36…30aec4a9`. The tag and release
  target name 1293cc7. A fresh download matched the local build and GitHub's asset
  digest and passed `Test-Release.ps1` with pins and tamper rejection.
- 2026-12-14: window test on one PC from the published `sixm.3` archive in a scratch
  folder, with `APPDATA` redirected and the GitHub CLI sign-in kept. A person clicked.
  From a plain Windows PATH, Update in 3.0.5 installed every `sixm.4` file with a
  matching `SHA256SUMS.txt`, and Restart started 3.0.6. The kept `sixm.3` backup's list
  matched its files. Reopened with Git's `usr\bin` first on PATH, 3.0.6 rolled the mod
  back to `sixm.3` with its own list and kept `sixm.4` with its list. The launcher
  rollback was staged, the window closed without Restart and reopened from the same
  PATH: 3.0.6 offered Restart again, and its new swap script started 3.0.5. Every file
  then matched the `sixm.3` package and passed its checksums. The kept 3.0.6 matched the
  release, and the server configuration survived every step. VODKA was not started.
- Unreleased: the client link now reports why a session ended. A Bye with reason 1 is a
  server shutdown, another Bye ends the session with its reason, and ten seconds of
  silence is a lost server. The client log and status file (`closed`) name the reason.
  The bot's new `--rejoin-after S` joins again as a new client after the session ends.
  `Test-BotSession.ps1 -RestartTest` stops the server with an observer and a dead guest
  connected, checks that both report the shutdown, starts a new server on the same port,
  and checks the observer's rejoin, a living guest's late join, chat and fresh snapshots.
  The candidate script runs it. 237 workspace tests and all three bot scenarios passed.
  No wire change. Not verified in game.
- Unreleased: when the session ends the client shows `Disconnected  |  <reason>` in game,
  and the HUD keeps the reason after the alert fades. The steps to check it and slot reuse
  on one PC are in the [test guide](../TESTING.md#in-game-restart-and-slot-reuse).
- 2026-12-14, in game on one PC with VODKA 0.7.1, release build of commit 2791660 (the PR 6
  head), one game client and bots on a local server. Slot reuse passed: `ride` joined as #2
  and sat in seat 2 of the local player's pickup with its tag shown, `dead` joined as #2 and
  died at 10 s, then `fresh` joined as #2 on foot, alive, with the default body, outfit and
  tag, and no seat or corpse left over (bodies created 5, removed 5, freed 5). A second
  `fresh` pass after a respawn also got #2. The restart reason passed: `quit` on the
  server's stdin stopped it cleanly, the HUD read `Disconnected | the server shut down`,
  the alert count rose by one and `sixm.log` had `session closed: the server shut down`.
  The 10-second timeout reason was not checked in game. `Test-VodkaLocal.ps1` did not park
  an installed `sixm-*-lan.dll`, so two SixM copies could load; it now does.
- Unreleased: a server with `perf_every = N` logs tick time (mean, p99, max), late ticks and
  UDP traffic every N seconds. Bots log when they first see every player on the roster.
  The `scale` server example and `Measure-BotScale.ps1` recorded the clustered baseline at
  2, 4, 8 and 16 clients in [CAPACITY.md](../CAPACITY.md). At 16 the worst real tick took
  315 µs of 50 ms with no late ticks, and the server sent 297 KB/s, growing with the square
  of the player count. The simulation matched real loopback traffic within 1%. 238
  workspace tests passed. Not measured on separate machines or with real players.
- Unreleased: the scale example and `Measure-BotScale.ps1` gained clustered, dispersed and
  grouped layouts, packet loss and a worst snapshot gap; bots log that gap in their status
  line. With 16 players 2 km apart, `scoped_sync` cut server output by 72%. Real runs found
  distant players sent every 251 ms instead of 200 ms, because late ticks missed the
  interval by a fraction of a millisecond. The server now treats a distant peer as due half
  a tick early, and the worst real gap fell to 202–218 ms. At 5% loss distant players
  still waited 400–800 ms. Results are in [CAPACITY.md](../CAPACITY.md). 239 workspace tests
  and all three bot scenarios passed. Not verified in game.
- Unreleased: the scale example takes latency, jitter, periodic reliable chat and long runs,
  and reports resent reliable bytes, server busy time, live heap and resident memory. Most
  reliable resends happen without loss: 87% of reliable bytes at 16 clients were repeat copies
  at 0% loss, and 20% loss added 13%. Latency and jitter changed traffic by under 0.1%. Eight
  simulated hours at 5% loss showed no growth in memory, tick time or traffic, but scoped
  distant players reached 1.0–1.2 s gaps every hour. Simulation only, on one machine.
- 2026-12-14: the v0.1 exit test became a [one-PC test](../TESTING.md#v01-exit-test-on-one-pc)
  with bot partners. Part A at 545553e on Linux (4 cores): `soak.py --minutes 35 --bots 16
  --seed 7` exited 0 with no problem lines. 475 joins; 116 timeouts, 87 clean departures
  and 256 same-name takeovers; 989 refusals at the 16-player limit, as intended. Server CPU
  2.6% of a core and resident memory 3.0 to 3.4 MB. The worst state age, 10.0 s, matches
  the timeout after crashed bots. Parts B and C, in game, are not run yet.

- 2026-12-14, in game on one PC with VODKA 0.7.1 and bots, release build of 916ed27 (main
  570b758, protocol 4, plus game-client logging of state bag changes). First Windows build of
  the Lua runtime: lua-src compiled under MSVC with no warnings; `sixm-lua` 10 of 10 and the
  session `scripting` test passed in release. The server ran `resources`, `server_cfg` with
  `ensure hello`, `scoped_sync` and `stream_players`.
  - Identity passed. The first join created `sixm-identity.key`; client and server named the
    same `sixm:` id, and a rejoin after a server restart kept it. A restricted script command
    was refused, ran after console `add_principal identifier.sixm:<id> group.admin`, and was
    refused again after `remove_principal`.
  - Timeout reason passed in the log: after the server process was killed, `sixm.log` had
    `session closed: the server stopped answering for 10 s` about 10.7 s later and an alert
    was raised. The on-screen text was not seen: the overlay was off and the game sat in its
    idle camera.
  - Lua resource passed. Boot and join lines printed; chat `/score 42` reached the command and
    the change handler; `restart hello` ran the stop handler, started fresh, kept one `score`
    command, and the uptime thread kept one update every 5 s. A bot saw the global changes
    (stale 0, unknown bag 0).
  - State bags reached the game client: `net: state global uptime = Int(..)` every 5 s and
    `net: state player:1 score = Int(42)` after the command, stale and unknown bag 0 through
    45 changes.
  - Stream-out passed in the log: `server streams players: in at 1000 m, out past 1100 m`. A
    walker bot 9 m away jumped to 1,574 m: `#3 streamed out`, its body freed, still on the
    roster with its distance. On return `#3 streamed in` and one new body, no duplicate. The
    body was not seen on screen (camera faced away).
  - Odd: once, after a server restart, `playerJoining` printed twice for one `join` line. A
    rerun on Linux with the same resource, `add_ace` in server.cfg and two joins printed once
    per join; not reproduced.

- 2026-12-16, main through `d4494903`. No acceptance gates closed.
  - #43 (`ddc7d7d7`), [progress scoring](../PROGRESS-SCORE.md). Gate credit now requires
    a visible inline report link. The read-only `--check` flags drift in the README
    and progress SVG. All 12 Python tests passed.
  - #42 (`d59304ae`) added a [server test](../../../server/tests/session/scripting.rs)
    for one `playerJoining` callback per join, no replay on resource reload and a
    rejoin in the same slot. Production code was unchanged. All 251 Linux server
    tests passed. The duplicate reported on Windows remains open after 100 controlled
    joins failed to reproduce it.
  - #45 (`d4494903`) added [JavaScript checkpoint scoring](../../../resources/race/server.js).
    Three Node tests passed. Independent scratch checks covered 5,000 deterministic
    state transitions. A playable race and its acceptance test remain pending.
  - #44 remains on hold for native Windows validation of the local test harness.
    Linux runs used stubbed launches. VODKA gameplay remains untested for this change.
  - Separately, #32 proposes protocol 7 and #36 proposes protocol 8. Each bump needs
    approval. #36 assumes #32 lands first and would then need a rebase.

The [known issues](../KNOWN-ISSUES.md) include
in-game session stability, ownership, installation and update recovery.

## 2026-12-16 — Linux review handoff

Main at `5ab99ede` still uses protocol 6. #51
records a [30-minute Linux bot soak](v0.1-part-a-linux-4adf72e.md) at
`4adf72e8`. That result covers Linux only. Progress remains 16.4% with 0 of 25
acceptance gates closed.

Both original PRs remain open and unmerged. The following results apply
only to separate review snapshots. Both Linux suites excluded the native client.

- #32 (protocol 7, original head
  `94c6a821`): 566 tests passed in the locked Linux workspace at
  `7a5bfd76`
  on `codex/pr32-linux-review`. Windows still lacks a supported interface to
  confirm state application. Native Windows validation remains outstanding.
- #36 (protocol 8, original head
  `9f569cbd`) remains on hold until #32 is accepted. The Linux server snapshot
  `2247b973`
  passed 585 tests, including all 18 joining tests. At the later
  `fb08a93d`
  tip of `codex/pr36-linux-review`, only eight tests of the join display logic
  ran in a reconstructed Rust harness. All eight passed. A native Windows build,
  end-to-end status delivery and a rendered HUD check remain outstanding.

## 2026-12-17 — Portable evidence after the Linux review handoff

The protocol-7 and protocol-8 PRs #32
and #36 subsequently merged. The
previous section records their earlier review snapshots, not their current status.
Native game application and HUD checks are still open.

- #129 and
  #135 compared 16 and 32 encoded
  clients in process, including one fixed impaired scenario. These are simulated,
  not a 32-player dedicated deployment or a human session.
- #137 checked a private Linux staged
  kit and ran a local bot smoke. The separate #139
  recovery drill used two staged directories and restored one synthetic journal and
  config; it verified the bot artifact without running it. Neither establishes
  whole-host recovery, a native client, or release acceptance.

## 2026-12-22 — First public release, 0.0.92-sixm.5

Pull request numbers and commits from here on refer to this repository.

- [v0.0.92-sixm.5](https://github.com/smacket-dev/SixM/releases/tag/v0.0.92-sixm.5), a prerelease with launcher 3.0.7 and
  protocol 22, built from `89cadc33` by the
  [release workflow](https://github.com/smacket-dev/SixM/actions/runs/51187916856).
- Windows: 1,108 workspace and 70 launcher tests passed, 4 launcher tests ignored. All three bot sessions, the package
  check and the tamper check passed. Linux: 1,044 workspace tests passed, and the packed server started on plain Debian.
- Downloaded from the public release page: both archives match GitHub's digests, `SHA256SUMS.txt` matches every file in
  the Windows one, and a build attestation exists for it.
- The launcher's own updater code refused the Windows archive ("unexpected executable server/dotnet/SixM.Core.dll"), so no
  launcher could update to it. Fixed in 0.0.92-sixm.6.
- SHA-256: `10010bd81749e193488b5e52f2ce191b50168fd579d0eeca7bd71a78cfea3305` (Windows),
  `9ccd2b4ba621aa6b79689c265c99dea3c09b81510ea6368083ffca887adbfb2c` (Linux).
- Not verified in game, on two PCs or on a clean Windows machine.

## 2026-12-22 — 0.0.92-sixm.6

- [v0.0.92-sixm.6](https://github.com/smacket-dev/SixM/releases/tag/v0.0.92-sixm.6), a prerelease with launcher 3.0.8 and
  protocol 22, built from `fc9a9b41` by the
  [release workflow](https://github.com/smacket-dev/SixM/actions/runs/51195355312). It fixes the launcher's updater.
- Windows: 1,108 workspace and 71 launcher tests passed, 5 launcher tests ignored. The three bot sessions, the package and
  tamper checks passed, and the launcher's own code installed the finished archive.
- Downloaded from the public release page on Linux: both archives match GitHub's digests, and the launcher's release
  list, download, check and install code accepted the Windows one.
- SHA-256: `a8fcf0c7d4cebbe022dd996934498d2926e00a5cc45b7d210d266effabab8fa9` (Windows),
  `fedc40c2fe9546ed67c888df5c3e5eae850005afe8d5c6f311567830dbfa4f71` (Linux).
- Not verified: an update from inside the launcher window, a clean Windows machine, two PCs or anything in game.

## 2026-12-23 — Map state, script fires and particle effects in the game client

- The Windows client applies IPLs, interior entity sets, doors, script fires and particle effects. **Not verified in
  game:** there was no PC with the game to run it on. The Windows code was type-checked with
  `cargo check -p revived --target x86_64-pc-windows-gnu`; the parts that don't touch the game have tests.
- Still **not verified**, and left as they were: three native hashes the public databases disagree with.

  | SixM calls | Hash | What the databases say |
  | --- | --- | --- |
  | `GET_PED_ARMOUR` | `0x6FC6758E4241EB7C` | A weapon damage modifier (a float), inferred |
  | `SET_PED_ARMOUR_IN_SLOT(ped, slot, amount)` | `0xC3357AF4A6E5DEC9` | A setter of ped vitals, `(ped, float value, int slot)`, described as tested |
  | `CLEAR_PED_TASKS_IMMEDIATELY` | `0x8A0947B3918CD635` | `0x834CDF67555CB075` is the one of that name |

  To check in game: set armor from the F8 menu and from a script and watch the armor bar, then call
  `ClearPedTasksImmediately` on a ped in a scenario.

## 2026-12-23 — The server's weapons and health in the game client

- The Windows client applies the server's weapons, ammo, health, armour, deaths and revivals, and reports its own weapons.
  **Not verified in game:** there was no PC with the game. The decisions are tested against a mock game, and with the real
  server at 20% loss with reordering. The Windows code was type-checked with
  `cargo check -p revived --tests --examples --target x86_64-pc-windows-gnu`.
- The armour calls of 2026-12-23 above were changed to what both databases describe: read with `0x8A0D044446E8FB87`
  `(ped, slot)` and its maximum with `0x9B2B5774602469A3`, both floats, and set with `0xC3357AF4A6E5DEC9`
  `(ped, value, slot)`, slot 0. A reading that can't be armour, or that is the ped's health, turns armour off with a log line.
- What to check in game is listed in [weapons.md](../weapons.md#in-the-game).

## 2026-12-27 — 0.0.92-sixm.7

- [v0.0.92-sixm.7](https://github.com/smacket-dev/SixM/releases/tag/v0.0.92-sixm.7), a prerelease with launcher 3.0.9 and
  protocol 34, built from `32b6537a` by the
  [release workflow](https://github.com/smacket-dev/SixM/actions/runs/52113624274).
- Windows: 1,739 workspace and 99 launcher tests passed, with 4 and 6 ignored. The four bot sessions, the package and tamper
  checks passed, and the launcher's own code installed the finished archive.
- Before publishing, a [build of the same files](https://github.com/smacket-dev/SixM/actions/runs/52105856080) with publishing
  off went through the [hosting proof](../TESTING.md#hosting-proof-on-two-machines). The published archives come from a second
  build and didn't go through it themselves.
- The [first proof run](https://github.com/smacket-dev/SixM/actions/runs/52108426479) failed in its hosting part: GitHub's
  request limit refused the test's own calls to `api.github.com`. The hosting part
  [ran again](https://github.com/smacket-dev/SixM/actions/runs/52109019300) on the same archives and passed. The test can fail
  this way again. The first run's four 30-minute load tests ended without problems or late ticks. The longest tick was 75 ms, on
  Windows with 64 bots.
- Downloaded from the public release page on Linux: both archives match the release notes and GitHub's digests, and GitHub's
  build record names the release workflow and `32b6537a`. The record's signature wasn't verified there.
- Update: the launcher code of 0.0.92-sixm.6 (3.0.8) installs the public Windows archive. The 3.0.9 code went from
  sixm.6 to sixm.7, back and forward again with the server's settings kept (`public_release_rollback`). Both ran as tests on
  Linux, without a launcher window.
- Server: one folder ran under the public Linux servers of sixm.6, sixm.7 and sixm.6 again, and its script data stayed. A
  sixm.6 server refuses a config with a newer setting such as `movement_rate`.
- SHA-256: `23f5d52acef4e241dfb587c3dd36c2a5a9731dc85e57ca3e9f9a75d97ef44fda` (Windows),
  `c546f766f185bd3f3f36e4809d22dc80e576a9e0e66b6c1484e8619b0ae29c49` (Linux).
- Not verified when it was published: anything in game, an update from inside the launcher window, or two PCs.
