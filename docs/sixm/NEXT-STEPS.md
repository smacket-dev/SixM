# Next steps

Start with [test history](evidence/history.md), the [test guide](TESTING.md),
[known issues](KNOWN-ISSUES.md), and the [roadmap](ROADMAP.md). Use matched server and bot
builds from the same commit. Keep the workspace 0.0.x and the launcher 3.0.x line until the
migration tests cover both legacy ordering and SemVer prereleases.

1. Continue executable server and headless work against the [feature comparison](FEATURE-PARITY.md),
   with exact-revision tests and documented limits. Live bucket moves and lockdown,
   server Lua state bags, protocol 8 join queues, and server damage rules already have
   [routing](routing-buckets.md), [scripting](scripting.md), [joining](joining.md) and
   [encoded session](../../server/tests/session/weapons.rs) evidence. These are not native
   client results. The join regression did not reproduce the historical duplicate
   `playerJoining` print; do not describe it as a confirmed fix.
2. The player limit is 48 since protocol 22, backed by 30-minute one-PC bot soaks at 32 and
   48 ([capacity](CAPACITY.md)). Bots are not real players: measure real uplinks and real
   games at 32 and 48 before recommending those counts to hosts. Keep environments and
   metrics separately labeled.
3. The [one-PC v0.1 exit test](TESTING.md#v01-exit-test-on-one-pc) still needs a supported
   Windows game client and supported interfaces for applying game state. It requires the
   30-minute in-game session and a fresh-install repeat, distinct from the bot soak.
   The local [harness](../../tools/sixm/Test-VodkaLocal.ps1) accepts resource, server-config
   and streaming options, but requires the actual game installation and manual in-game
   checks. Headless Windows builds, bots and simulations do not substitute for those runs.
4. When the supported client is available, capture current on-screen HUD, timeout and
   stream-in/out behavior as well as health, armour, loadout and respawn application.
   Historical one-PC observations and client logs are useful context, not proof on current
   main. Separate-PC checks remain in the [stable acceptance ledger](ROADMAP.md).
