# SixM engineering roadmap

[PLAN](PLAN.md) defines the product direction and the FiveM parity target. This
roadmap defines what must ship and how to decide whether it works. Both documents
use the same milestones, v0.1 through v1.0. All milestones below are open. A version in a
manifest, a merged implementation or a passing bot run alone cannot close a milestone.

## Starting point and order of work

The initial assessment covers workspace 0.0.91 and launcher 3.0.3. The [host
record](vodka-facts.md) documents local VODKA 0.7.0 observations, including a
clean exit, idle camera recovery and driving a locally spawned vehicle. The
[session server](../../server/src/lib.rs) runs at 20 Hz with a ten-second inactivity
timeout. The [bot](../../bot/src/main.rs) supports seeded loss and jitter, passenger
simulation and ambient reports. None of this establishes sustained remote play.

1. Make the session tests reproducible on Windows. Exercise clean departure, timeout,
   a restarted client and a late join with an observer still connected. Check the
   observer's entity count and state after each transition.
2. Validate the experimental [distance filters](scoped-sync.md) and [routing
   buckets](routing-buckets.md) separately and together. Repeat with the flags off.
   Resolve any stale state or cross-world delivery before enabling these by default.
3. Run the one-PC acceptance exercise below. Collect separate-PC evidence for the
   v1.0 ledger later from testers. Meanwhile continue deterministic tests, packaging,
   profiling and independent platform work.
4. Use the session results to establish the synchronization budget. Build identity,
   ownership and world isolation before exposing network state to third-party scripts.
   Establish authenticated principals before granting remote administration rights.

Match FiveM's documented framework behavior at the level PLAN assigns. Write each
API from public documentation and observed behavior, never from CitizenFX source.
Keep the Rust workspaces independent of external development schedules. Preserve
history, safety comments, GPL-3.0-or-later notices and attribution. Use permitted
interfaces, validate the host build before reading game state, and disable unsupported
paths with an actionable diagnostic. Keep official multiplayer services out of scope.
Never distribute game material, credentials, keys, private logs or saves.

## v0.1 — Reliable shared sessions

- **Connection lifecycle.** Validate protocol, build and password before admission.
  Distinguish refusal, connection loss, timeout and server shutdown in the launcher
  and client. Bound retries and clean up stale endpoints, pending events, slot
  assignments and owned entities on exit. Test lost welcomes, duplicate joins,
  network loss, rapid restart, server restart and a full server.
- **Player lifecycle.** Track session identifiers separately from names. Verify one
  spawn and one removal per visible player, including delayed model loads, death,
  respawn, pause, idle, stream transitions and slot reuse. Check rotation, movement,
  animation, clothing, name tags and text chat from both perspectives.
- **Vehicles and world.** Compare driver and passenger seats, entry, exit, moving
  handoff and departure mid-ride. Check consistency of NPCs, traffic, world time
  and weather on join, after an authority change and after reconnecting.
- **Game hosts.** Let players on VODKA and larp share a session. Keep every difference in
  one host profile, tell the server each player's host and game version, and let owners choose
  which may join. Stay off on a game version without addresses.
  *Status (protocol 29):* profiles, reporting, `sixm_allowedHosts`, the launcher's larp path
  and mixed bot sessions are in place ([game hosts](hosts.md)). The larp and VODKA check lists
  in game remain.
- **Reliability.** Record sanitized disconnect reasons, tick timings, snapshot age,
  loss and entity counts. Verify VODKA and larp launch, save backup and restore, conflicting
  mod handling, log export and recovery after an interrupted session. Test controls
  with add-ons and movement with frame generation enabled and disabled.

**Exit test.** On one VODKA PC, run the [one-PC exit test](TESTING.md#v01-exit-test-on-one-pc):
a 30-minute bot soak with churn and impaired links, then at least 30 minutes in game
with scripted bot partners as remote walker, driver, passenger, outfit, ambient host,
lossy link, death and crash, an interrupted and rejoined game client and a clean
leave. Repeat in game from a fresh installation. Record build IDs, timing, sanitized
logs, the game client's observations and every bot's log. Require no critical crashes,
persistent divergence, stale occupants or duplicate entities. Add a regression for
each reproduced failure. Views that need a second game (your player as another game
draws it, a driver swap between games, two games agreeing on weather and NPCs) move to
v1.0 ledger rows 04 and 05.

## v0.2 — Authoritative world synchronization

1. Define server-issued network IDs with lifetime generations, separate from local
   handles. Implement creation, ownership, validation of owner writes, migration,
   removal and cleanup. Reject delayed writes from a prior owner or reused ID.
   *Status (protocol 1):* the server registry, wire events, receiver view and
   encoded-wire tests are in place ([protocol, "Network entities"](../protocol.md)).
   Client game binding, ownership requests and the exit test remain.
2. Add configurable interest radii, hysteresis, routing buckets and explicit
   stream-in and stream-out. Buckets are SixM's world instances: assign players and
   entities, set entity lockdown and population per bucket, and isolate every
   channel. Today's name-based groups are the starting point. Distinguish leaving
   visibility from leaving the session. Today's distant updates and local body release cover only part of this behavior.
   *Status (protocol 4):* explicit player stream-in and stream-out, radii, hysteresis and
   distant sample rate per bucket, and distant players bridged over lost samples
   ([scoped sync](scoped-sync.md)). Entity and state bag culling, live bucket changes, per-bucket
   lockdown and population, and an in-game check remain.
3. Build versioned full snapshots, acknowledged delta baselines, interpolation,
   periodic recovery and bounded late-join replay. Track encoded bytes, retry depth,
   missing baselines, correction distance and time to recover.
   *Status (protocol 20):* player snapshots are deltas from acknowledged states with
   whole states as recovery ([protocol](../protocol.md), [measurements](CAPACITY.md)). Entity
   writes and ambient entities are still sent whole; an in-game check remains.
4. Define replicated state bags for global, player and entity state with FiveM's
   semantics: typed keys, size limits, write permissions, replicated and local-only
   values, revisions, change handlers and scope. Persist selected entity state
   across restarts with schema migration. Test deletion, restore and isolation
   across buckets.
   *Status (protocol 2):* bags, limits, permissions, revisions, handlers,
   replay and bucket isolation are in place with encoded-wire and bot tests
   ([protocol, "State bags"](../protocol.md)), and scripts read and write them.
   Entity bags follow [scope](scoped-sync.md#network-entities), and [saved entities](saved-entities.md)
   keep theirs across restarts. An in-game check remains.
5. **Gameplay sync.** Replicate weapons, ammunition, shots, projectiles and hits with
   authoritative health, armor, death and kill attribution. Replicate explosions,
   fires, particle effects and positional sounds. Give server scripts inspectable,
   cancelable damage, weapon, explosion and entity creation events.
6. **More entity types.** Network props, pickups with server-decided collection,
   door state, boats, helicopters, planes and trains. Load interiors, map variants
   and hidden map objects per bucket so late joiners match.
7. **Animations, attachments and vehicles.** Replicate script-started animations,
   scenarios and held props, entity attachments, and vehicle mods, liveries, extras,
   damage, doors, lights, sirens and fuel. Apply resource-supplied handling data.
8. **World control.** Let the server set NPC and traffic density, disable population
   per bucket and filter NPC creation, applied to every client.

**Exit test.** With bots and then real clients, cross both visibility boundaries
repeatedly, leave as owner, reconnect during migration and reuse IDs. Run two
coincident worlds, inject loss, delay, duplication and reordering, and compare the
final authoritative and visible sets. Require convergence with no cross-world
events, stale properties or duplicate bodies.

**Gameplay sync check.** With bots, then in game: fire at, damage and kill a bot and
compare health, ammunition and kill attribution on every side; set off an explosion
and a lasting fire; collect a contested pickup; lock and open a door; ride a boat,
helicopter, plane and train with a passenger; play a synced animation holding a prop;
tune a vehicle; lower traffic density. Join late, change owner and move buckets, then
compare entity, door, map and vehicle state. Require one pickup grant and no
cross-world sounds or effects.

**Measurement plan.** First record the unfiltered baseline at 2, 8 and 16 bots on
identical hardware, seeds and paths. Repeat with scopes, then deltas. Include
clustered and dispersed populations. Measure p50/p95/p99 server work per tick,
deadline misses, bytes per player per second including retransmits, CPU, memory
and recovery time. At 20 Hz the interval is 50 ms. Target p99 work below that
interval and lower dispersed-session bandwidth than the baseline with equivalent
correctness. Set recovery and bandwidth budgets from measured runs and record
them before scaling. The current 16-slot ceiling is a configuration limit, not
measured capacity.

## v0.3 — Server access and communication

- Keep direct joins, LAN discovery, the browser, favorites, recent servers and
  Quick Join usable with the directory offline. Validate dedicated server settings,
  metadata and capacity. Add an opt-in public listing with heartbeat expiry, removal,
  join codes and revocable invitations. Minimize published data and document it.
- Add authenticated, server-scoped player identifiers, connection deferrals with
  progress and rejection messages, private and password-protected admission, a
  bounded queue, cancellation and moderation. Implement ACE-style permissions with
  principals, inheritance and runtime grants. Bind privileges to verified identities. Display names and routing groups alone cannot
  authorize access.
- Implement proximity voice, channels, push-to-talk, device selection, mute and
  individual volume. Expose voice targets and channels to scripts so voice
  resources can be written as they are on FiveM. Enforce recipient membership
  server-side and drain stale audio on disconnect, channel change or world change.
- Let players link a Discord account with consent. Expose a `discord:` identifier,
  sync chosen Discord roles to ACE principals and show a rich presence status.

**Exit test.** Deploy from the hosting guide and join across separate networks,
then test each supported network configuration. Verify directory expiry, rejected
and expired invitations, queue fairness, private LAN fallback and moderator limits.
Use actual microphones and listeners to check distance, controls, reconnect and
silence across worlds. Retain an automated recipient-matrix test. Link and unlink a
Discord account and check that a role change grants and revokes its principal.

## v0.4 — Resources and scripting

1. Accept FiveM's resource manifest format and folder layout: version declaration,
   client, server and shared scripts, files, UI page, dependencies and metadata.
   Refuse any key SixM cannot honor with a clear error and document it. Discover
   resources deterministically. Reject missing versions, cycles and invalid paths
   before activation.
2. Implement `start`, `stop`, `restart`, `ensure` and `refresh` with dependency
   ordering and hot reload. Release timers, callbacks, handlers, exports, owned entities and permissions on teardown.
   Preserve the last good deployment when reload fails.
3. Provide isolated Lua and JavaScript environments for server, client and shared
   scripts, with TypeScript typings. C# follows in v0.7. Enforce resource
   capabilities and time and memory budgets.
4. Publish a versioned API that matches FiveM's framework functions for local and
   network events, exports, commands, key mappings, convars, timers, callbacks and
   replicated state. Validate sender, schema, rate, authority and destination on the server. Give developers a console,
   per-resource logs, error context, execution timings, reference and examples.
   *Status (protocol 5):* network events between server Lua and clients:
   `TriggerClientEvent` (a player or `-1`), `TriggerServerEvent` through `RegisterNetEvent` with
   `source`, validated MessagePack payloads up to 16 KiB, per-player rate and byte budgets, send
   backlog caps, bucket-aware targets. Latent events (protocol 21) carry up to 4 MiB both ways at a
   byte rate, with progress and cancelling, in a bulk lane with its own congestion control (protocol 23).
5. Expose a documented game control API, SixM's equivalent of FiveM's natives: GTA VI
   functions for client scripts and an authoritative subset for server scripts
   (entities, position, teleport, health, weapons, player model, vehicles, time and
   weather). Alias common FiveM names only where behavior matches. Check host build
   assumptions before every call and disable mismatched functions with a diagnostic.
6. Match `RegisterKeyMapping` (rebindable, saved per player), `PerformHttpRequest`
   and `SetHttpHandler` with limits and an operator allowlist, and `LoadResourceFile`
   and `SaveResourceFile` confined to the resource.
7. Ship original equivalents of FiveM's stock resources: spawn manager, map and game
   type manager, session manager, base events and overhead player names.
   *Status:* all there ([stock resources](stock-resources.md)). The exit test's race is
   [street-race](race.md), written once in Lua and once in JavaScript. Bots play both in the same tests, which also cover joining
   late, a reload, a stop, script errors, a denied permission, a failed dependency and the posted result. Still to do for the
   exit test: playing it in the game.

**Exit test.** Install an entirely resource-defined multiplayer race with
checkpoints and server-scored results without recompiling either binary. Write it
once in Lua and once in JavaScript, with client and server scripts that spawn
players and vehicles through the game control API and the stock spawn manager, a
rebindable key and an HTTP result posted to a local endpoint. Run a FiveM resource that uses only framework
APIs with no source changes. Join late,
reload during a race, stop and restart. Verify cleanup and recovery after a script
error, denied permission and failed dependency. Confirm unrelated resources continue.

## v0.5 — Interfaces and custom content

- Select a redistributable browser runtime. Match NUI's model: a UI page per
  resource, messages from scripts, callbacks to scripts and explicit focus with
  cursor control. Isolate each resource's HTML, CSS and
  JavaScript. Validate UI callbacks, assign input focus and restore it on close,
  failure and unload. Provide original HUD, menu, loading screen and scoreboard
  examples with interface development instructions.
- Give scripts GTA VI map blips, routes, world markers, notifications, help text,
  3D text and large message screens, an on-screen text input dialog, the player's
  language with per-resource translations, and browser pages drawn on in-world surfaces.
- Stream add-on vehicles, maps, interiors, clothing and audio from resources. Let
  the server declare which client-side mods and add-ons are allowed and check them
  at join with a clear refusal or warning.
- Stream permitted assets declared by resources, following FiveM's streaming
  workflow with GTA VI formats. Use versioned manifests, integrity checks,
  bounded downloads, progress, local caching and atomic activation. Reject corrupt,
  oversized and out-of-root files. Document ownership, cache eviction and rollback.

**Exit test.** Run two simultaneous races in different routing buckets. Verify separate
scoreboards, input routing and callbacks. Compare first download with a cache hit,
interrupt an upgrade, corrupt a file and roll back. Install custom visuals without
changing the core or granting access to unrelated resources. Show race blips,
checkpoint markers, notifications and a translated scoreboard. Drive an add-on car on
an add-on map from a clean cache, and get refused with a disallowed client mod.
*Status:* [street-race](race.md) runs two races in two buckets with their own scoreboards, blips, markers and
notifications, in English and Spanish. Session tests check that nothing crosses between them. Not played in the game yet.

## v0.6 — Administration and recovery

- Provide a SixM web dashboard and setup wizard. Require secure administrator
  authentication, revocable sessions, role checks per action and redacted audit
  logs. Default management to local access. Separate host and moderator powers.
- Add live console and performance views, player management, kick, ban, allowlist,
  resource control, validated configuration editing and scheduled restarts.
- Monitor health, bound automated recovery attempts, report crashes privately,
  and back up and restore configuration, persistent data and resources together.
- Provide an in-game admin menu like txAdmin's: player list, spectate, noclip,
  teleport, heal, revive, freeze, kick, warn and ban, each ACE-gated and audited.
  Capture player screenshots on request with a visible notice, and collect client
  crash reports with consent and redaction.

**Exit test.** A new owner deploys a server through the wizard. A moderator manages
a session while host settings remain inaccessible. Verify denied actions and audit
records, revoke access, restart with players present, simulate a crash and recover
from backup on a clean host. Compare restored data and permissions. Use every in-game
menu action as admin and as moderator, take a screenshot and file a client crash report.

## v0.7 — Developer ecosystem

- Add the C# runtime for client, server and shared scripts with the same API and
  isolation as Lua and JavaScript. Check runtime licensing before distribution.
  Record a parity difference only if a measured blocker prevents it.
- Ship the public SDK, resource creation tools, templates and a profiler. Document APIs,
  events, permissions, compatibility and deprecation policy, migration, debugging,
  profiling, developer onboarding and server operations.
- Define database and persistence interfaces with migrations and failure handling.
  Keep gameplay frameworks optional. Supply runnable examples for custom chat,
  character selection, persistent player data, inventory, economy, jobs, vehicle
  ownership, custom menus, multiplayer racing and administrative commands.

**Exit test.** Port the v0.4 race to C# and run all three versions. A developer
follows the guide from a clean checkout to scaffold,
debug, profile, package and deploy a resource. Exercise every example, replay a
transaction after disconnection, restore persisted data after restart and migrate
an older resource. Confirm the base server still runs without example frameworks.

## v0.8 — Production hardening

- Profile CPU, memory and network use against v0.2 results. Review every fixed
  player count, ID encoding, packet size, queue and per-recipient allocation before
  increasing limits. Scale progressively to at least 32 simulated clients, then
  attempt 64 and 128 as stretch targets. Report the highest passing scenario and
  first failing one separately for simulated and real clients.
- Stress entity and resource lifecycles, connection churn, late joins, latency,
  packet loss and slow recipients. Run extended soaks, track memory growth after
  warm-up, count orphaned entities and handlers, and compare with idle recovery.
- Detect impossible speed, teleports, invalid health, weapons and entity creation, and
  unauthorized or flooding events. Record evidence for moderators and let operators
  choose to warn, kick or ban.
- Audit dependencies and redistribution terms. Exercise malformed and truncated
  inputs, defensive bounds and privacy-preserving diagnostics. Test installation
  repair, interrupted updates, disk errors and backward-compatible config migration.

**Exit test.** Publish reproducible benchmark settings, durations, hardware class,
raw aggregate measurements and supported limits. Repeat failures after fixes.
Require bounded queues, no unexplained sustained memory growth, no loss of user
configuration and successful recovery. A short load burst cannot establish
long-session stability. Cheating bots are flagged with no false positive during the
legitimate-play soak.

## v0.9 — Release candidates

Audit every parity row and unresolved issue. Resolve critical and high-severity
defects, finish essential gaps, polish the launcher and in-game interfaces and
freeze the documented v1 APIs. Complete installation, hosting, scripting,
administration, upgrade and recovery guides. Publish numbered prerelease candidates
and repeat affected gates after each change.

**Exit test.** Use the downloaded candidate on clean and upgraded PCs. Exercise
automatic update, rollback, server deployment, discovery, resource authoring,
administration and extended real multiplayer sessions. Record tester observations,
remaining differences, defect dispositions and exact artifact hashes. Rebuild and
retest if the intended stable binaries differ.

## Release controls for every milestone

- Run `cargo test --workspace` and `cargo test --manifest-path launcher/Cargo.toml`.
  Add GitHub Actions coverage for both suites, Windows release builds, package
  inspection and install/update tests within available no-cost capacity. Distinguish
  skipped tests from passes. Version incompatible wire changes alongside the protocol
  specification and test both supported peers and explicit mismatch rejection.
- Milestone names are labels while builds use `0.0.x-sixm.N`. After the SemVer
  migration, finishing milestone vX.Y produces release `X.Y.0`.
- Keep the existing [packager](../../tools/sixm/Build-Release.ps1) naming until
  a bridge launcher understands both `0.0.x-sixm.N` revisions and SemVer. Test
  numeric ordering, prerelease opt-in, RC-to-stable with the same version triple,
  mixed DLL folders, legacy settings, independent launcher versions and the
  `Launcher x.y.z` notes field. Verify signed-in private update and rollback with
  two real releases. Switch to `SixM-vX.Y.Z.zip` only after that path works.
- Build from a clean identified commit. Include `SixM-Launcher.exe`,
  `sixm-server.exe`, `sixm-client.dll` or its compatible versioned equivalent,
  required configuration including `sixm.toml`, permitted runtimes, example
  resources as available, installation and upgrade guides, LICENSE, LEGAL.md,
  notices, corresponding source information, versioned changelog, known issues,
  actual test results and SHA-256 checksums. Preserve `SIXM_*`, `%APPDATA%\SixM`
  and tested legacy fallbacks. Inspect the archive for unexpected files.
- Use unique release tags. Publish experimental builds as
  prereleases and verified fixes as patch releases. Never replace a published
  version. Download uploaded assets, compare hashes and inspect contents again.
  Record the release URL, commit, launcher version, protocol, host build and
  evidence in the progress record.

## v1.0.0 — Stable acceptance ledger

Attach dated evidence for each row against the release build. Track implementation,
compilation, unit tests, integration tests, bot runs, in-game checks, separate-PC
verification and release readiness independently. Missing evidence keeps a row open.
Gates 02, 09, 13, 15 and 19 have [first evidence and a list of what each lacks](evidence/2026-12-27-hosting-release-archives.md#what-the-v10-gates-still-lack).
For gate 19 that is a [review of every parity row](evidence/2026-12-27-parity-review.md), to be repeated on the v1.0 release build.

| Gate | Evidence required |
| --- | --- |
| 01 | New player completes documented installation on a clean machine. |
| 02 | New owner deploys a working dedicated server from the guide. |
| 03 | Players discover and join servers through supported paths. |
| 04 | Multiple real players sustain a persistent session on separate PCs. |
| 05 | Both perspectives confirm consistent movement, vehicles and world entities. |
| 06 | Ownership migration and streaming converge under impairment. |
| 07 | Disconnects and reconnects recover without stale state. |
| 08 | Proximity voice and text chat pass real participant tests. |
| 09 | Server owners install, manage and recover resources. |
| 10 | Developers build a custom mode using the documented scripting APIs. |
| 11 | Custom interfaces and permitted assets work from a clean cache. |
| 12 | Replicated state and network events survive loss, late join and reload. |
| 13 | Administrators manage servers and players within assigned permissions. |
| 14 | Launcher installation, automatic updates and rollback pass. |
| 15 | Benchmarks and supported player limits are documented by test type. |
| 16 | Extended multiplayer stability tests pass with recorded duration. |
| 17 | Defect review finds no open critical or high-severity release blockers. |
| 18 | Installation, hosting, scripting and administration guides are complete and exercised. |
| 19 | FiveM parity matrix reviewed and remaining differences documented. |
| 20 | Release artifacts built, inspected and verified against checksums. |
| 21 | Weapons, damage, every entity type, animations, vehicle tuning and world control converge for real players. |
| 22 | Scripts control the game through the documented game control API on client and server. |
| 23 | Cheat detection, screenshots and the in-game admin menu pass abuse and permission tests. |
| 24 | GitHub release `v1.0.0` is published as stable and its downloads verified. |
| 25 | Repository, release notes and documentation accurately describe the shipped build. |

Review gates 01–23 and the intended documentation before publication. Confirm
24–25 against the live release before declaring completion.
