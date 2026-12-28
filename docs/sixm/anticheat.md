# Cheat detection

SixM v0.8. The server watches what each player's game sends and names players who do what a legitimate
game can't. It needs no client support and changes nothing on the wire (protocol 8).

The server already refuses a lot on its own: shots fired from too far away, damage over the cap, writes to
entities the player doesn't own, and network events over budget. The anticheat notices those attempts, keeps
evidence for moderators, and can kick or ban.

Implementation: [`server/src/anticheat.rs`](../../server/src/anticheat.rs). Tests:
[unit tests](../../server/src/anticheat.rs) and [session tests](../../server/tests/session/anticheat.rs).

## Checks

| Check | What counts | Default |
| --- | --- | --- |
| `speed` | Moving faster than `ac_foot_speed` (25 m/s) on foot or `ac_vehicle_speed` (150 m/s) in a vehicle or `ac_aircraft_speed` (250 m/s) in a plane, helicopter or blimp, by more than 60 m in total. The total lets slower movement afterwards make up for it, so a lossy link that delivers several states at once doesn't count. A player counts as driving for 3 s after leaving a vehicle, and as flying for 8 s after leaving an aircraft. The aircraft class is the player's own report, so a lie buys the aircraft limit and no more; the teleport check still holds. | `log` |
| `teleport` | A jump of more than `ac_teleport_m` (150 m) past what the speed limit allows since the last state. | `log` |
| `health` | Health over 200 or armor over 100. Coming back to life while the server holds the player dead. With `health_strict = true`, healing past natural regeneration or raising armor without the server. | `log` |
| `weapons` | Holding, firing or reporting a weapon no script gave (`GiveWeaponToPed`) and since took away. Fists (`ac_allowed_weapons`) are always allowed. Turn it on only when scripts hand out every weapon. A weapon a script takes out of the player's hand may count until the player's game has put it away. | `off` |
| `entities` | Networking more than `ac_entity_rate` (5) entities a second (bursts up to `ac_entity_burst`, 30), a model in `ac_blocked_models`, trying to own more than 256 entities, a bad position, or creating any entity in a locked-down routing bucket. | `log` |
| `events` | Network events over the budget (20 a second and 8 KiB a second unless the owner [changes it](console.md#limits)), chunks that don't fit together, events no resource registered with `RegisterNetEvent`, and events whose arguments don't unpack. | `log` |
| `explosions` | SixM v0.2 (protocol 18): explosions more than 1000 m away or over 10 a second, fires more than 300 m away, over 2 a second or past 16 burning, particle effects more than 500 m away, over 10 a second or past 32 looping, and explosion types listed in `ac_blocked_explosions` (decimal, always refused while `anticheat` is on). See [effects.md](effects.md). | `log` |

None of these checks applies while a player is dead. They start over after a respawn, after a script moves
the player to another routing bucket, and when the player's game restarts. When a server script moves a player
(`SetEntityCoords`, `TaskWarpPedIntoVehicle`), exactly that jump to that place passes, and `SetEntityVelocity`
allows its speed for a while ([player control](player-control.md#cheat-detection)). A script that has a player's
game move in some other way calls `SixM.ExemptPlayerMovement(player, seconds)`: the speed and teleport checks ignore
that player for up to 60 s. The [in-game admin menu](admin-menu.md#cheat-detection) uses it for go to, bring and
noclip only.
A client script that moves the player's own ped (`SetEntityCoords(PlayerPedId(), ...)`, or spawnmanager's
`spawnPlayer`/`forceRespawn` while the player is alive) looks the same as a teleport cheat to the server, because
the client doesn't tell it the move was scripted. On servers whose resources do that, keep `ac_teleport` at `log`.

Each check reports a player at most once every 2 seconds. Reports held back in that time are counted in the
next one ("+N more since the last report"), so a flood makes one line, not thousands.

## Actions

Each check is `off`, `log`, `kick` or `ban`:

```toml
anticheat = true          # false turns every check off
ac_speed = "log"
ac_teleport = "kick"
ac_health = "log"
ac_weapons = "off"        # only for servers whose scripts give every weapon
ac_entities = "log"
ac_events = "log"
ac_explosions = "log"
ac_strikes = 3            # findings of one check within ac_window before kick or ban act
ac_window = 60            # seconds
ac_ban = "7d"             # "perm", "30m", "12h", "7d"
ac_foot_speed = 25        # m/s
ac_vehicle_speed = 150    # m/s
ac_aircraft_speed = 250   # m/s, planes, helicopters and blimps
ac_teleport_m = 150       # metres
ac_entity_rate = 5        # entities a second
ac_entity_burst = 30
ac_allowed_weapons = "a2719263"   # hex hashes anyone may hold (fists)
ac_blocked_models = ""            # hex model hashes players may never network
ac_blocked_explosions = ""        # explosion types players' games may never cause, e.g. "38, 59"; also counts ones their game makes by itself, so keep `log` if honest play can cause them
```

`kick` and `ban` act on a player's `ac_strikes`-th finding from the same check within `ac_window`. A single
odd moment is only logged. A ban goes on the player's `sixm:` identifier (else its address) in the normal ban
list ([admin.md](admin.md)) with `by` set to `anticheat`, and the player is removed. Its strikes then start
over.

Players allowed the ACE object `anticheat.bypass.<check>` are logged but never kicked or banned.
`anticheat.bypass` covers every check:

```
add_ace group.admin anticheat.bypass allow
```

## Evidence

Every judgement:

- goes to the server log as `anticheat: <check> #<id> "<name>" sixm:...: <evidence> [logged|kicked|banned, strike N]`;
- goes to the audit log `sixm-audit.log` as operator `anticheat` (`anticheat detect`, `anticheat kick` or
  `anticheat ban`), redacted like every audit line, whether or not the dashboard runs;
- shows on the [dashboard](dashboard.md)'s **Cheats** page (the last 500, newest first) for hosts and
  moderators (`dashboard.view`), with the settings line and a Ban button. `ip:` identifiers are hidden there;
- reaches server scripts as `sixm:cheatDetected(check, detail, action)` with `source` set to the player.

## Tuning

The thresholds were set so legitimate play gives no finding:

- The [session test](../../server/tests/session/anticheat.rs) `legitimate_play_finds_nothing` runs a walker,
  a sprinter, a driver at 45 m/s and a player who dies and respawns 500 m away, over 15% loss with reordering,
  plus a routing bucket move, a game restart and a server teleport. Nothing is found. The other session tests
  check that each cheat is found, throttled, and logged, kicked or banned.
- The [bot soak](../../bot/soak/soak.py) now counts any anticheat finding as a problem. The first 20-minute run
  with 16 bots (walkers, drivers at 18 m/s, shooters, deaths and respawns, 40% of bots on links with up to 30%
  loss, 200 ms latency and 60 ms jitter, crashes, rejoins and overflow joiners; 300 joins) found one thing: a bot
  on a 15% loss, 200 ms link reported its own death and showed itself alive again before the server's `Death`
  reached it. Coming back to life now counts only after a death the server's own damage caused, which the game
  must have applied first (session test `only_a_server_kill_makes_coming_back_evidence`). The rerun with the fix
  (20 minutes, 16 bots, 302 joins, 763 bot runs) found nothing and the soak passed.
- `revived-bot --cheat teleport,speed,health,events,entities` acts like a cheating client. Against the real
  server with `ac_teleport = "kick"`, `ac_events = "ban"` and `ac_strikes = 2`, every cheat was found within 2.6 s,
  the teleporter was kicked and the event spammer banned on their second strike, and an honest walker and an
  8 m/s sprinter beside them gave nothing.

The game client sends health revisions, loadouts and the weapon in hand, so the health and weapon checks see real games
too. It reports the [network entities](entity-sync.md) its player owns, and never creates any. None of it is verified in game.
