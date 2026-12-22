# Native handlers

Behaviour of selected native handlers in game build 1.0.2.1, read statically and then measured in game.

## The tool: `tools/analysis/natdis.py`
Disassembles native handlers of `game_scarlett_master.exe` 1.0.2.1 (PE timestamp 1794606036, image base
`0x140000000`, plain x86-64, not encrypted) by RVA. Names and RVAs come from the public
scripthook-vi NativeDB (`github.com/modpapi/scripthook-vi`, no longer online; 6,829 natives for this exact
build, 2,258 named; the database is CC BY 4.0, [names SixM keeps](../../crates/sixm-natives/data/README.md)). The exe is staged from a local copy for
the session only and never committed.

```
python3 -I tools/analysis/natdis.py EXE native_table_full.json dis  NAME|0xHASH [depth] [max insns]
                                                              near NAME|0xHASH [n]    # neighbours in code order
                                                              grep REGEX | xref 0xRVA | disrva 0xRVA
```

Facts about every handler (seen in all ~40 read):
- `void handler(ctx*)`: `ctx+0x00` = pointer to the argument cells, `ctx+0x08` = pointer to the return
  cells, `ctx+0x10` = an i32 that, when negative, makes the handler store its own hash in cell 0.
- 8 bytes per cell. An entity GUID and a Vec3 each take **two** cells.
- Every handler takes a guard at `.data 0xaad44e0` (`0x4b40`) and releases it (`0x4d9dab0`).
- The entity resolvers: `0x526e340` = GUID -> ped (type hash `0x94821659`), `0xd35050` = GUID -> vehicle
  (`0xf820aaa9`), `0x350170` = GUID -> any entity.
- Natives sit in code in the alphabetical order of their real names, file by file. An unnamed native's
  neighbours bracket its name, and **a missing name has no slot** (used below).

The NativeDB's confidence labels matter: one "inferred-medium" name was wrong (see paint).

## 1. Aim task
**Static: GTA VI has no `TASK_AIM_GUN_AT_COORD/ENTITY` and no `TASK_SHOOT_AT_COORD`.** In the TASK file
the natives run `TASK_ACHIEVE_HEADING` (`0x44c42e0`) -> `TASK_ANIMAL_ALERTED` (`0x44c4340`) with no gap,
and `TASK_SHOCKING_EVENT_REACT` -> `TASK_SHUFFLE_TO_NEXT_VEHICLE_SEAT` likewise. The slots where those
names would sort don't exist.

What exists instead:

| Native | Hash | Cells | What the code does |
|---|---|---|---|
| `TASK_GO_TO_COORD_WHILE_AIMING_AT_COORD` | `0xC7A4753FEECEA54C` | 13 | creates the go-to-while-aiming task (below) |
| go to coord, aim at entity (`_TASK_MOVE_WHILE_AIMING_AT_ENTITY`) | `0x152651B84D5E9BBB` | 13 | same task, entity aim target |
| go to entity, aim at coord | `0x48C6231AFB8FE7CD` (+ unnamed twin `0x2532048ECA2A8720`) | 11 | same |
| go to entity, aim at entity | `0x2CADEF1668B9A779` | 11 | same |
| unnamed `(ped, xyz, int ms, int, bool)` | `0xF3B516B4BECDC0B1` | 7 | **only retargets a gun task the ped already runs** (looks up task type `0x152`; returns if none). ms = -1 for the default time. Not an aim starter |
| `_TASK_FORCE_FIRE_AT_ENTITY_WHILE_AIMING` | `0xCE08AD99DBE913D0` | 7 | the entity twin of the row above |

`TASK_GO_TO_COORD_WHILE_AIMING_AT_COORD`, cell by cell (handler `0x44c5f80`, worker `0x44e6030`):

| Cells | Type | Goes to |
|---|---|---|
| 0-1 | ped GUID | |
| 2-3 | Vec3 | where to walk |
| 4-5 | Vec3 | where to aim |
| 6 | f32 | move blend ratio (task constructor) |
| 7 | f32 | `task+0x234` (stop radius / slow-down distance) |
| 8 | i32 | `task+0x268` |
| 9 | i32 | flag bits, OR-ed into the u16 at `task+0x280`; bit `0x40` = "use cell 10" |
| 10 | u32 | `task+0x250`, only when flag `0x40` is set (a hash, likely the firing pattern) |
| 11-12 | entity GUID, may be zero | if set, the walk target is relative to this entity |

It differs from GTA V's 15-argument version (no `shoot`, `useNavMesh`, `instantBlendToAim`). With cells
7-10 zero it walks and aims without firing. This fits SixM: bodies already move by a nav task, so an
aiming player's body takes this task with the same goal and the player's aim point.

See "Measured in game" below.

## 2. Vehicle paint
- **The NativeDB's `GET_VEHICLE_COLOURS` (`0x9CD285459F2C40F9`) is not a colour getter.** Its code
  (`0x4aac130`) copies the vehicle's matrix (`+0x40..+0x70`) and returns two Vec3 from `0x12b75c0`: a
  bounds/extent query. Don't use it for paint. `GET_NUMBER_OF_VEHICLE_COLOURS` next to it is unchecked.
- There is no `SET_VEHICLE_COLOURS`, `..._EXTRA_COLOURS` or `..._CUSTOM_PRIMARY_COLOUR` slot in the
  VEHICLE file. Paint is not four indices in this game.
- What the code offers instead, all by model index `[vehicle+0x9c]`:

| Native | Hash | Signature | What it does |
|---|---|---|---|
| `_GET_VEHICLE_CUSTOMIZATION_VALUE_BY_KEY` | `0x5F92584040AFFA8B` | (veh, int key) -> int | `0x1244dc0(model index, key)`; -1 when unset or no vehicle |
| `_GET_POSSIBLE_PRESETS_FOR_VEHICLE` | `0xC16C62D9131B10A7` | (veh, array*) | fills a script array with preset hashes for the model (`0x3816a40`). The out argument is the game's growable array object, so calling it needs that layout first |
| `_APPLY_VEHICLE_PRESET_BY_HASH` | `0x6641A3E95C5A9BCF` | (veh, u32 preset) | finds the preset in the global store at `[0xa922f18]` (sorted by hash at entry `+0x20`, model at `+0x28`) and applies it (`0x3815be0`, 1,203 bytes) |

  A "preset" is the likeliest carrier of a car's whole look (paint + parts). The wire shape for paint would
  then be **one u32 preset hash per car**, not `colours: [u8; 4]`.

See "Measured in game" below.

## 3. Population density natives
**The signatures are right** (one f32 cell each). What they do:

| Native | Hash | Writes | Read by |
|---|---|---|---|
| `SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME` | `0x03D84ECC9F9C8B14` | both of the next two | |
| `SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME` | `0x6F1E15F3E06E2BBB` | f32 `0xa4a7d14` | `0x513f300` (x8 other factors, capped by `0xa4a7d1c`) |
| `SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME` | `0xC729E2B501205689` | f32 `0xa4a7d20` | `0x4f566a0` |
| `SET_PED_DENSITY_MULTIPLIER_THIS_FRAME` | `0x20E10293D13ADD21` | f32 `0x6dd5880` (plain store) | `0x4ed4f00`, used by the ped spawn budget `0x4ea8400` |
| `_SET_AMBIENT_PED_DENSITY_MULTIPLIER_THIS_FRAME` | `0x1DF591DA54F2AAC0` | f32 `0x6dd5888` (min) | **no reader found** |
| `SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME` | `0x5E3FC76785AA9EBC` | f32 `0x6dd588c` (min) | **no reader found** |

- The vehicle setters store `value` if the slot still holds 1.0, else `min(slot, value)`.
- **They are reset to 1.0 every frame**: vehicles by `0x95c700` (called from `0x95c690`), peds by
  `0x62f310` (8 floats from `0x6dd5880`). So a call only counts if it lands **after that frame's reset
  and before the population code reads it**. Calls from our tick are at the wrong point of the frame.
  That is why they "do nothing" under larp; the natives themselves are fine.
- The scenario and ambient ped multipliers are written but nothing in the exe reads those two addresses
  directly, so in this build they look like dead stores (an indexed read can't be ruled out statically).
- `0x95c690` applies a **persistent override** right after the reset: if the i32 at `0xa210c54` is
  non-zero, the f32 at `0xa210c68` (random) and `0xa210c6c` (parked) are min-ed in every frame. Writing
  those three values needs no per-frame timing at all.
- Confirmed in game: `DISABLE_AMBIENT_ROAD_POPULATION(true, true)`
  (`0x577DA37A39233D5C`) takes the vehicle pool from 459 to ~165 and `ENABLE_...` restores it.

See "Measured in game" below.

## 4. Bullet owner
`SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY` (`0xF485D0741C588BD1`, 16 cells) confirmed cell by
cell: 0-1 start, 2-3 end, 4 damage, 5 bool, 6 weapon hash, 7-8 owner GUID, 9 bool, 10 f32 speed, 11 bool,
12-13 and 14-15 the two ignored entities. Our call matches.
- The worker (`0x3eb3a90`) resolves the owner as a ped and never rejects it. One special case: when
  `0x4dd7510(owner)` returns an object with bit 2 at `+0x34d`, the owner is swapped for another entity
  (the ped's vehicle or mount, by the look of it).
- So the bullet is not dropped at the native. The drop is later, when the hit is processed, where GTA
  refuses damage between a ped and members of its own relationship group. Our bodies are made from the
  local player, so they most likely sit in the player's group. **Untested lead:**
  `GET_PED_RELATIONSHIP_GROUP_HASH` (`0x9D26A0FB82422FB7`) on a body, then
  `SET_PED_RELATIONSHIP_GROUP_HASH` (`0x7D62226D37F58B53`, (ped, u32)) to another group, or
  `SET_ENTITY_CAN_BE_DAMAGED_BY_RELATIONSHIP_GROUP` (`0x79B61FEAF10E504E`, (ent, bool, u32)).
- This only matters for kill credit: hits are shooter-decided and the visual bullets do zero damage.

## 5. Police / wanted level
Tested in game; the handlers match the tested layouts.

| Native | Hash | Signature |
|---|---|---|
| `GET_PLAYER_WANTED_LEVEL` | `0xF6740262543ACD06` | (ped) -> int |
| raise (`VI_RAISE_PLAYER_WANTED_LEVEL`) | `0x88C97E5E37D82C5F` | (ped, int) |
| `CLEAR_PLAYER_WANTED_LEVEL` | `0x6D738559B1B46693` | (ped) |
| `GET_WANTED_SCORE` | `0xB7E09B7422A029FE` | (ped) -> int (400 at two stars) |
| `IS_LAW_INCIDENT_ACTIVE` | `0xEA75345552BFE39C` | (ped, int, bool) -> bool |
| `SET_MAX_WANTED_LEVEL` | `0x11DC91E6D75B42D3` | (int) |
| `SET_POLICE_IGNORE_PLAYER` | `0x3CDC5451252F7504` | (ped, bool) |
| `SET_CREATE_RANDOM_COPS` | `0xFDB2AC92EFD1974D` | (bool) |
| `REPORT_POLICE_SPOTTED_PLAYER` | `0x05963394343308C0` | (ped, int) |
| `_CREATE_LAW_DISPATCH_RESPONSE_FOR_COORDS` | `0x5B81B0768A340DF4` | (ped, xyz, int, int, u32, int, bool) -> int |

Known: the level is readable and settable; clearing zeroes level, score and incident, while the HUD stars
linger ~40 s. Still open is a design choice more than a fact: how player B *sees* A's chase. Cheapest
route with what we have: send A's wanted level, and let ambient sync carry the police cars and
officers the host's game spawns (they are ordinary vehicles and peds).

## 6. Melee
Nothing was built, but the natives exist: `IS_PED_IN_MELEE_COMBAT` `0xE152AEA6B1DF64D3` (ped) -> bool,
`IS_PED_PERFORMING_MELEE_ACTION` `0x0667F0282335E6E2` (ped, int, u32), `GET_MELEE_TARGET_FOR_PED`
`0xED6802C6E75C1611` (ped) -> entity, `_SET_PED_MELEE_ACTION` `0xC8E38BF83B750BDF` (ped, u32) -> bool,
`TASK_PUT_PED_DIRECTLY_INTO_MELEE` `0x789001C6E3932EB5`, `TASK_COMBAT_PED` `0xF8453B7B0E991B7B`
(ped, target, u32, int, int, int). Since hits are shooter-decided, a punch that lands on a body can
travel as a Hit like a bullet does; what's missing is showing the swing (send the melee action hash, play
it with `_SET_PED_MELEE_ACTION`). Needs an in-game test with a body in arm's reach.

## 7. Vehicle damage, doors, lights, sirens, horn
All named, all `(vehicle, ...)` with the vehicle as a two-cell GUID. Readers: `GET_VEHICLE_BODY_HEALTH`
`0x81CC3E91BDEEC47A`, `GET_VEHICLE_ENGINE_HEALTH` `0xBC4DDF7E6F240053`, `IS_VEHICLE_DOOR_FULLY_OPEN`
`0xC3856EF8851E6EEB` (veh, door), `_IS_VEHICLE_DOOR_BROKEN` `0xFD52CBFD168644A9`, `IS_VEHICLE_TYRE_BURST`
`0x0522993D57192214`, `IS_VEHICLE_WINDOW_INTACT` `0xC1FA4ED3F186EF59`, `IS_VEHICLE_SIREN_ON`
`0x2BD8340A7E0612F6`. Writers: `SET_VEHICLE_BODY_HEALTH` `0x0D73985FAA33551B`, `SET_VEHICLE_ENGINE_HEALTH`
`0x74B9AB107423A466`, `SET_VEHICLE_DOOR_OPEN` `0x5B98DBEDAAF31C6D` (veh, door, bool, bool),
`SET_VEHICLE_DOOR_SHUT` `0xE02F15F695C3DB46`, `SET_VEHICLE_DOOR_BROKEN` `0x5E39287F699930DF`,
`SET_VEHICLE_TYRE_BURST` `0x7EBEF0D1E7E88C8D`, `REMOVE_VEHICLE_WINDOW` `0xEA0D220E8BA0EA5D`,
`SET_VEHICLE_LIGHTS` `0x6AD351829D60F5F1` (veh, int), `SET_VEHICLE_INDICATOR_LIGHTS` `0x1561A233A564614A`,
`_SET_EMERGENCY_VEHICLE_SIREN_STATE` `0x23E82748BCEE97B8` (veh, int, int, int), `SET_HORN_ENABLED`
`0xF7A6B2F189297C3E`. No "is horn on" reader is named; the horn would be read from the pad. This is
protocol work, not research.

## 8. Passengers, bikes, boats, aircraft
Seat natives exist with GTA V's shapes: `SET_PED_INTO_VEHICLE` `0x61E3F9C208A4F29D` (ped, veh, seat),
`TASK_WARP_PED_INTO_VEHICLE` `0xEE3A097B6582F6EB`, `GET_PED_IN_VEHICLE_SEAT` `0x8F49AC9944BF22DD`
(veh, seat) -> ped, `GET_SEAT_PED_IS_USING` `0xDDD5FF1AB18934A8` (ped) -> int, `IS_VEHICLE_SEAT_FREE`
`0x355B131B1FAD3E4E`, `GET_VEHICLE_MODEL_NUMBER_OF_SEATS` `0x00C5E83C65A878C9` (model),
`IS_PED_ON_ANY_BIKE` `0x94C74948338D2A83`, `IS_THIS_MODEL_A_BOAT` `0xA48BC4EA86630383`. The wire already
carries a seat. What's unknown is only behaviour (does a body sit right on a bike, does a boat follow on
water), which needs in-game testing.

## 9. Time and weather
`GET_CLOCK_HOURS` `0x3D4E6E6637D30DF7`, `GET_CLOCK_MINUTES` `0x47DC2440B1E9DDCE`, `SET_CLOCK_TIME`
`0x04D21127C5AD3A60` (h, m, s, bool), `PAUSE_CLOCK` `0x6D40C881B2E5A6F3`: the NativeDB marks the clock
three as behaviour-verified. Weather: `GET_PREV_WEATHER_TYPE_HASH_NAME` `0x4358CD16B414BD51`,
`SET_RANDOM_WEATHER_TYPE` `0x1354C38D91A58041`; the set-weather-now native isn't named yet.

## Measured in game (2026-12-07, larp v1.1.6, probe `client/src/game/grey.rs`)

### Aim task
| Probe time | Call | `GET_IS_TASK_ACTIVE(body, 0x152)` | Distance to us |
|---|---|---|---|
| 0-14 s | nav task (today's behaviour) | false (8 samples) | 12-17 m |
| 16 s | aim task, 2 calls | **true** | 12.8 m |
| 18-30 s | aim task, 1 call/s | **true** (7 samples) | 8.8 -> 4.5 m |

- **`TASK_GO_TO_COORD_WHILE_AIMING_AT_COORD` works as read:** the body's gun task (type `0x152`) starts
  with the first call and stays on, and the body walks to the go-to point (3.5 m in front of us; it settled
  at 4.5 m). No crash, no shots fired (`IS_PED_SHOOTING` false throughout), with cells 7-10 = 0.5, 0, 0, 0.
- `GET_IS_TASK_ACTIVE(body, 0x54)` stays false: `0x54` is the script-task slot the worker passes, not a
  task type. `IS_PED_WEAPON_READY_TO_SHOOT` and `IS_PED_ARMED(body, 4)` were already true before the call
  (the body holds the pistol), so they don't tell aiming from not aiming.
- **Not seen with eyes yet:** the game sat in its idle cinematic camera on the local player, so no
  screenshot shows the body. The raised-gun pose still needs a look in a second game.
- **In the client now, off by default:** `REVIVED_AIM_TASK=1` gives an aiming player's body this task
  toward its normal goal, aimed 20 m along the player's heading (pitch isn't on the wire, so the aim is
  level). Things to watch when someone looks: the task is re-issued once a second (may restart the aim
  intro), and the heading-facing still runs beside it.

### Density (parked car, 150 s)
| Phase (probe time) | What we did | Multipliers at the start of our tick | Right after our calls | Cars in pool | Peds in pool |
|---|---|---|---|---|---|
| 0-30 s | nothing | all 1.0 | 1.0 | 450-452 | 139-143 |
| 30-60 s | the four natives with 0.0, every tick | **all back to 1.0, every sample** | all 0.0 | 455 -> 446 | 146 -> 102 |
| 60-90 s | wrote the persistent override (1, 0.0, 0.0) | 1.0 | 1.0 | 438-457 | 89 -> 70 |
| 90-120 s | restored | 1.0 | 1.0 | 446-455 | 74 -> 52 |

- **Confirmed: the natives write and the game wipes the values before our next tick.** All five addresses
  read 0.0 right after the calls and 1.0 again at the start of the next tick, every time.
- **Cars: no effect** in 30 s (450 -> 446, inside the baseline's noise). Even when it lands, a multiplier
  only slows new spawns; it removes nothing. `DISABLE_AMBIENT_ROAD_POPULATION` stays the working lever.
- **Peds: not proven either way.** The pool fell from ~145 to ~100 near the end of the natives phase, but
  kept falling to ~50 after we stopped, so the natives can't be credited. The W/S taps that keep the
  fixture interactive lurch the car, which may have scared peds off. A clean run needs the boat save.
- **The persistent override is not a plain flag.** The write returned ok but every later sample read
  `(0, 1.0, 1.0)`: the title recomputes those three values itself. A dead end as a simple memory write.

### Paint
`_GET_VEHICLE_CUSTOMIZATION_VALUE_BY_KEY` returned **0 for every key 0..119 on all three cars** (the test
car `bc7992d1`, a parked `916c3935`, another `bc7992d1`), where -1 is its "no vehicle" value. So the keys
are not small indices; they are almost certainly hashes, and guessing them is pointless. Paint stays open.
The lead that remains is the preset pair (section 2): read a car's possible presets, apply one, look.
That needs the script-array layout for the out argument and eyes on the car.
