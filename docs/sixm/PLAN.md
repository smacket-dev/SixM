# SixM plan

SixM is an independent multiplayer framework for GTA VI on PC. It runs under VODKA and larp,
the program VODKA is a fork of, and players on both share a server ([game hosts](hosts.md)).
The goal is to recreate FiveM as closely as possible: the same experience for players,
server owners, administrators and script developers, so that someone who knows FiveM can
host, script and run a SixM server the same way. A server owner creates and runs a custom
game mode without rebuilding the client.

This plan defines direction and scope. The [engineering roadmap](ROADMAP.md) holds the
milestone work items, exit tests and stable acceptance ledger. The two documents use the
same milestones. When they differ, update both.

See also the [feature comparison](FEATURE-PARITY.md), [architecture](ARCHITECTURE.md),
[test guide](TESTING.md), [known issues](KNOWN-ISSUES.md), [test history](evidence/history.md)
and [next steps](NEXT-STEPS.md).

## Parity target

FiveM's public documentation is the specification for behavior. Each capability is matched
at one of these levels, recorded per row in the [feature comparison](FEATURE-PARITY.md):

- **Same surface.** The framework layer matches FiveM's names, formats and semantics:
  resource manifests and folder layout, resource commands, server configuration and convars,
  ACE permissions and principals, player identifiers and connection deferrals, local and
  network events, exports, commands and key mappings, state bags, routing buckets,
  server-created entities and ownership, cancelable gameplay events, HTTP requests and
  handlers, resource files, NUI messaging, focus and callbacks, and asset streaming. A resource that uses only these APIs should run with no or minimal changes.
- **Same runtimes.** Lua, JavaScript and C# resources, on client, server and shared scripts.
- **Same experience.** Server browser, direct connect, join links, queue and deferral
  screens, F8-style console, proximity voice, profiler, a txAdmin-style dashboard and
  in-game admin menu, stock resources (spawning, map and game type, base events, player
  names), Discord linking and rich presence, and moderation screenshots.
- **Equivalent, adapted to GTA VI.** Game natives, models, asset formats and world behavior
  follow GTA VI on the supported hosts. FiveM's GTA V natives and asset formats do not carry over.
  Compatibility aliases for common natives are allowed where the semantics really match.
  This covers the game control API, weapons and damage, every entity type, animations
  and attachments, vehicle tuning and handling, world and population control, map and
  screen helpers (blips, markers, notifications), text input and add-on vehicles, maps
  and clothing.

Out of scope: FiveM's wire protocol and client compatibility, Cfx.re services (accounts,
license keys, master list, store integrations), GTA V content, and official Rockstar online
services.

Mixed sessions are in scope: players on VODKA and on other hosts play in one session. larp comes first,
because it runs the same game code. Another host needs a host profile. Another game version needs
its own addresses. SixM stays off with a clear message on a game version it doesn't know.

Implement from public documentation and observed behavior only. Do not copy CitizenFX or
FiveM source code, assets, documentation text or branding. Use SixM names in player-facing
output. Check every dependency license before adding it.

## Starting point

The current targets are VODKA and larp with game version 1.0.2.1. In-game tests so far used VODKA 0.7.
The launcher detects either, passes session settings, backs up saves and exports logs. The player
presses Play in VODKA; larp starts the game at once. The server list uses
LAN replies, favorites and recent addresses. Local tests covered a join and clean leave,
log export and two bots with world sync. These tests do not establish remote rendering,
human input or long-session stability. See [test notes](vodka-facts.md).

Optional [scoped replication](scoped-sync.md) and [routing buckets](routing-buckets.md)
are available for testing. The four-bot loopback regression covers two simultaneous
worlds and rejoining. The first human session gate remains open.

## Milestones

Each milestone closes only when its exit test in the [roadmap](ROADMAP.md) passes.

| Milestone | Outcome | FiveM reference point |
| --- | --- | --- |
| v0.1 Reliable shared sessions | One player and scripted bot partners on one PC play for 30 minutes, then again from a fresh install, with consistent movement, vehicles, NPCs, disconnects and rejoins, after a 30-minute bot soak. | A vanilla server with friends connected |
| v0.2 Authoritative world sync | Network IDs, ownership migration, interest culling, deltas, state bags and isolated routing buckets. Gameplay sync: weapons and damage, explosions and effects, props, pickups, doors, boats, aircraft, trains, interiors, animations and attachments, vehicle tuning and world control. | OneSync, state bags, routing buckets |
| v0.3 Access and communication | Public listing, join links, identifiers, deferrals, queue, ACE permissions, Discord linking and proximity voice. | Server list, `connect`, deferrals, ACE, Discord identifiers, voice |
| v0.4 Resources and scripting | FiveM-compatible manifests and lifecycle, client and server Lua and JavaScript runtimes, events, exports, commands, convars, key mappings, HTTP, resource files, the game control API and stock resources. A resource-only race. | Resources, `ensure`/`restart`, natives, stock resources, scripting manual |
| v0.5 Interfaces and custom content | NUI-equivalent browser UI, map and screen helpers, text input and localization, in-world UI, streamed add-on vehicles, maps and clothing, and a client add-on policy. Two races in separate buckets. | NUI, DUI, `stream` folders, pure mode |
| v0.6 Administration and recovery | Web dashboard, in-game admin menu, setup wizard, moderation, screenshots, crash reports, monitoring and backups with separated roles. | txAdmin, screenshot resources |
| v0.7 Developer ecosystem | C# runtime, SDK, templates, profiler, persistence interfaces and gameplay examples. | C# runtime, profiler, docs and examples |
| v0.8 Production hardening | Measured capacity of 32 simulated clients, stretch 64 and 128, soaks, cheat detection and security audit. | OneSync player counts, server-side event filtering |
| v0.9 Release candidates | Frozen v1 APIs, completed guides and numbered candidates. | — |
| v1.0 Stable | All acceptance ledger gates pass with dated evidence. | — |

Milestone names are labels while builds use `0.0.x-sixm.N`. After the launcher migration to
SemVer is tested, finishing a milestone produces release `X.Y.0` (for example `0.1.0`).

## Release and design decisions

- Keep existing package names and updater parsing until a tested migration is ready.
  Version incompatible protocol changes and report mismatches clearly when joining.
- Validate VODKA and larp updates against the recorded host assumptions before announcing support.
- Use original code and properly licensed dependencies. Preserve the [license](../../LICENSE),
  [credits](../../LEGAL.md) and corresponding source for distributed builds.
- SixM sets its own schedule. No automatic imports, shared release schedule or external
  protocol compatibility requirement applies.
