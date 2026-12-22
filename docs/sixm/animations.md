# Scripted animations, scenarios and attachments

SixM v0.2, wire protocol 13. A script that plays an animation, starts a scenario, holds a prop or attaches one
entity to another now shows the same thing to every player in its routing bucket, including players who join
later. Behaviour follows FiveM's public docs for the natives named below, not its source. Wire details are in
[protocol.md](../protocol.md) ("Animations and attachments").

**Not verified in game.** Everything here is covered by unit and session tests and the Windows client builds, but
no one has watched it in GTA VI yet (no test PC was available). See [What to check in game](#what-to-check-in-game).

## Natives

| Side | Natives |
| --- | --- |
| Client Lua/JS | `RequestAnimDict`, `HasAnimDictLoaded`, `RemoveAnimDict`, `DoesAnimDictExist`, `TaskPlayAnim`, `TaskPlayAnimAdvanced`, `StopAnimTask`, `IsEntityPlayingAnim`, `ClearPedTasks`, `ClearPedTasksImmediately`, `ClearPedSecondaryTask`, `TaskStartScenarioInPlace`, `TaskStartScenarioAtPosition`, `IsPedUsingScenario`, `IsPedUsingAnyScenario`, `CreateObject`, `CreateObjectNoOffset`, `DeleteObject`, `GetPedBoneIndex`, `AttachEntityToEntity`, `DetachEntity`, `GetEntityAttachedTo`, `IsEntityAttached`, `IsEntityAttachedToEntity`; `GetPlayerPed` now returns other players' peds too |
| Server Lua/JS | `TaskPlayAnim`, `StopAnimTask`, `ClearPedTasks`, `ClearPedTasksImmediately`, `ClearPedSecondaryTask`, `TaskStartScenarioInPlace`, `TaskStartScenarioAtPosition`, `AttachEntityToEntity`, `DetachEntity` on players' peds (`GetPlayerPed`) and network entities |

FiveM's argument order is kept. Animation flags 1 (loop), 2 (hold the last frame), 16 (upper body) and 32 (player
control) are understood by the server for replay; other bits pass through to the game.

## What syncs

- **A player's own ped.** A client script's animation, scenario or ped task clear is reported and relayed with the
  player's id. Other games play it on their copy of that player.
- **Props.** An object a client script creates is local, like in FiveM without network objects. When the script
  attaches it to a ped or another entity, each viewer makes its own copy of the same model and attaches it the
  same way; the copy goes when it is detached, deleted or its owner leaves. At most 32 attached props per player.
- **Network entities** a client owns (or any, from a server script) may be animated and attached by network id.
- **Bones** use the game's bone index from `GetPedBoneIndex`. Since indices can differ between builds, the client
  sends the bone tag itself (`0x40000000 | tag`) and every game resolves it.

## Server rules

- A client may only animate or attach its own ped, its own props and network entities it owns. Targets must be
  in the same routing bucket; a chain that would loop (A on B on A, or deeper than 8) is refused.
- Reports are rate limited at 20 a second (burst 40); at most 4 clips per ped and 1024 subjects per bucket.
- **Late joiners** get attachments first (parents before children), then scenarios, then clips that loop, hold or
  still have time left, with only the time left. One-shot clips that already ended are not replayed.
- **Cleanup.** A player who leaves loses their clips, scenario, props and attachments; one who dies has their
  clips and scenario cleared and their ped detached from others (props in hand stay); moving to another bucket
  carries everything there. A deleted network entity drops its attachments, and anything attached to it falls.
  Resources that stop end what they started, like FiveM.
- Counters: `anim_stats()` (relayed, refused, rate limited, replayed, cleaned).

## Game binding (build 1.0.2.1)

- Natives are looked up from the SHVI table at start-up; groups whose natives are missing are turned off
  (Animations, ScenarioTasks, Attachments, Objects) and their script calls fail cleanly with "unsupported".
- `TASK_PLAY_ANIM` is not in the SHVI table yet, so animations are off unless `SIXM_NATIVE_TASK_PLAY_ANIM` holds
  its hash in hex. Dictionaries, scenarios and attachments work without it.
- Argument layouts are GTA V's (not checked on GTA VI). The object entity type (1) is a guess. A scenario at a
  position places the ped there, then starts it in place.

## Known gaps

- A remote player's ped copy made again (after a stream-out and in) doesn't get its clips again until the next
  report. Facial animations and synced scenes are not done.

## What to check in game

1. With `SIXM_NATIVE_TASK_PLAY_ANIM` set, `TaskPlayAnim(PlayerPedId(), "missfam5_yoga", "a2_pose", 8.0, -8.0, -1, 1, 0, false, false, false)`
   on one game and watch from a bot view or second game: the pose shows and loops; `ClearPedTasks` ends it.
2. `TaskStartScenarioInPlace(PlayerPedId(), "WORLD_HUMAN_SMOKING", 0, true)`: the other view sees it.
3. Create a phone or bottle prop and `AttachEntityToEntity` it to the right hand bone: the copy sits in the hand
   on the other view; `DetachEntity` drops it; leaving removes it.
4. Join late while 1-3 run: the joiner sees them.
5. Die while holding a pose: it ends everywhere.
