# Pending-creation set overflow

Why creating many vehicles froze the game, and the fix. Addresses are RVAs for game build 1.0.2.1.

## What happens
The world entity manager (global at RVA `0x99AAD30`) keeps three "pending creation" sets, one per entity
kind. Each is a fixed array `{u32 capacity, u32 count, u32 ids[100]}` (0x198 bytes), set up by fn `0x3F302F0`
(`mov eax, 0x64` into the three headers):

| kind | set at | lock word at | insert | remove | "is pending" check |
|---|---|---|---|---|---|
| object (type 4) | +0x2F60 | +0x3428 | fn 0x3F308C0 | fn 0x3F30B00 | fn 0x3DBBA0 |
| ped (type 3) | +0x30F8 | +0x3440 | fn 0x3F309E0 | fn 0x3F30C20 | fn 0x4DEC80 |
| vehicle (type 2) | +0x3290 | +0x3458 | fn 0xF3DFB0 | fn 0x3F30D40 | fn 0xC60560 |

- The shared insert helper, fn `0x20A34A0(id, set)`, looks the id up (fn `0x51C37D0`) and, if absent, does
  `ids[count] = id; count += 1` **with no bounds check**.
- The three sets are back to back and the vehicle set ends at +0x3428, exactly where the **object lock word**
  starts. The 101st pending vehicle's entity id is written onto that lock word.
- The lock is a reader/writer word (readers in the low byte, waiters in bits 16..23, writer bit 24; acquire in
  fn 0x3DBBA0 / 0x3F308C0, release in fn 0x323580 / 0x465670). With an entity id in it, every reader and writer
  waits for ever. The main thread then waits for a task group whose jobs are stuck on that lock (fn 0x5098940
  from fn 0x67B730), its heartbeat stops, and the title's watchdog (fn 0x2215A60) aborts after 30 s at
  `0x2215C35`. That is the "crash" seen in game 2: three workers in `...3dbc62,3dbb62,501cba2...`, one
  in `...3f30986,be1f4d,10a404e...`, nobody holding the lock.

## Why our vehicles filled the set
- A vehicle goes on the set when it is created from params (fn `0xF3DE40`, called by
  `CREATE_VEHICLE_FROM_PARAMS` 0x2363CB0).
- The only code that takes it off is the title's post-create step, fn `0xEE2BF0(vehicle, params)`
  (`Vehicle_PostCreateFinalize`; its last call is the remove). The title's vehicle spawner runs it for each of
  its requests after the manager has processed the registration (fn `0xC2F900` creates and flags the request
  0x40; fn `0xDCD860` then calls the thunk `0xEE2BE0` → `0xEE2BF0`).
- viper's `engine::create_vehicle` creates and registers (`WORLD_REGISTER_NEW_ENTITY` 0xA7E7E0) but never runs
  the post-create step (the site `VEHICLE_POST_CREATE` exists in viper-layout and is used nowhere). Peds are
  fine: `create_ped` calls `PED_POST_CREATE`.
- So **every vehicle SixM ever made stayed pending**, deleted or not (deleting does not remove the id): other
  players' cars, parked copies, traffic copies. The 101st one froze the game. At the quiet start spot a session
  never got to 100; at the hospital road it took 30-60 s.
- A pending vehicle is also only half in the world: besides the update scheduler (fn 0x3DBB10), three more of
  the title's systems skip a vehicle the check says is pending (callers of fn 0xC60560: fn 0x1D0EA20,
  fn 0x3119E00, fn 0x5A8DDB0).

## The fix (client/src/game/dedicated.rs)
- `Car::settle`: once the physics instance is attached (the manager has processed the registration), run the
  title's own step: `veh_finish(vehicle, params)` → `VEHICLE_POST_CREATE` (mode 2, default from 0.0.52), then
  `veh_pending_drop` (fn 0x3F30D40, a no-op when post-create already removed it). `amb finish off|drop|post`
  switches the mode in a test.
- `release_and_delete` and the car grave drop a vehicle from the set before deleting it.
- `veh_room()`: no new vehicle while the vehicle or ped set holds 60 or more (never reached since).
- `world_tables_line()`: counts, capacities and lock words of the three sets, in every status line, in
  `traffic`/`world` command output and in the STALL line.

## Measured (two real games, 305 s at the hospital road, traffic cap 24 then 40)
- Game 2 made 298 vehicles (195 finished by drop only, 103 by the title's post-create step) and never froze.
- Vehicle set: 0-2 entries the whole time (was: grows by one per vehicle made). Lock words stayed 0.
- Traffic copies: mean error 0.6-0.9 m in most samples, as before.
