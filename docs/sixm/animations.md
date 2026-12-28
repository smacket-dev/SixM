# Scripted animations, scenarios and attachments

SixM v0.2, wire protocol 13. A script that plays an animation, starts a scenario, holds a prop or attaches one
entity to another now shows the same thing to every player in its routing bucket, including players who join
later. Behaviour follows FiveM's public docs for the natives named below, not its source. Wire details are in
[protocol.md](../protocol.md) ("Animations and attachments").

**Not verified in game.** Everything here is covered by unit and session tests and the Windows client builds, but
no one has watched it in GTA VI with SixM yet. ViceHook's author saw clips play with the game call SixM now uses. See [What to check in game](#what-to-check-in-game).

## Natives

| Side | Natives |
| --- | --- |
| Client Lua/JS | `RequestAnimDict`, `HasAnimDictLoaded`, `RemoveAnimDict`, `DoesAnimDictExist`, `TaskPlayAnim`, `TaskPlayAnimAdvanced`, `StopAnimTask`, `IsEntityPlayingAnim`, `ClearPedTasks`, `ClearPedTasksImmediately`, `ClearPedSecondaryTask`, `TaskStartScenarioInPlace`, `TaskStartScenarioAtPosition`, `IsPedUsingScenario`, `IsPedUsingAnyScenario`, `CreateObject`, `CreateObjectNoOffset`, `DeleteObject`, `GetPedBoneIndex`, `AttachEntityToEntity`, `DetachEntity`, `GetEntityAttachedTo`, `IsEntityAttached`, `IsEntityAttachedToEntity`; `GetPlayerPed` now returns other players' peds too |
| Server Lua/JS | `TaskPlayAnim`, `StopAnimTask`, `ClearPedTasks`, `ClearPedTasksImmediately`, `ClearPedSecondaryTask`, `TaskStartScenarioInPlace`, `TaskStartScenarioAtPosition`, `AttachEntityToEntity`, `DetachEntity` on players' peds (`GetPlayerPed`) and network entities |

FiveM's argument order is kept. Animation flags 1 (loop), 2 (hold the last frame), 16 (upper body) and 32 (player
control) are understood by the server for replay; other bits do nothing.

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
- GTA VI has no native like GTA V's `TASK_PLAY_ANIM`. `TaskPlayAnim` uses `PLAY_ENTITY_SCRIPTED_ANIM` with a block of
  settings, as [ViceHook](https://github.com/0x000NULL/vicehook) does (MIT). The upper-body filter comes from
  [VI:MP](https://github.com/VI-MP/VI-MP) and [vimp](https://github.com/Geckomacabre/vimp) (GPL-3.0-or-later). The code is in
  `client/src/sixm/anim_clip.rs`.
- **Names are GTA VI's.** GTA V's dictionaries, clips and scenarios are mostly not in this game. A dictionary the game
  lacks is never requested; the client log says so once, and `HasAnimDictLoaded` stays false.
- Blend speeds become seconds (8.0 is an eighth of a second). A duration of 0 plays the whole clip. A playback rate of 0 is
  normal speed.
- A clip on the whole body ends what the ped was doing. One with flag 16 plays over it.
- Names go to the game as hashes and angles in radians, as ViceHook's native list has them. The object entity type (1) is a guess. A scenario at a
  position places the ped there, then starts it in place.

## Known gaps

- Flags 2 (hold the last frame) and 32 (player control) do nothing in the game itself: how GTA VI spells them isn't known. A
  clip that should hold its last frame ends instead. `TaskPlayAnim`'s start time and axis locks aren't passed on either.
- The server still replays a clip with flag 2 to late joiners, who see it once.
- A clip from a dictionary the game lacks counts as playing for `IsEntityPlayingAnim`, and `DoesAnimDictExist` always says yes.
- A whole-body clip may also end an upper-body clip in the game, while SixM and late joiners still count that one. Not known yet.
- `AttachEntityToEntity`'s `fixedRot` does nothing, because GTA VI's native has no such argument.
- A remote player's ped copy made again (after a stream-out and in) doesn't get its clips again until the next
  report. Facial animations and synced scenes are not done.

## What to check in game

1. Request `gameplay@ai_getup@player@enter@to_skydive`, then `TaskPlayAnim(PlayerPedId(), "gameplay@ai_getup@player@enter@to_skydive", "From_Back_01", 8.0, -8.0, -1, 1, 0, false, false, false)`
   on one game and watch from a bot view or second game: the pose shows and loops; `ClearPedTasks` ends it.
2. `TaskStartScenarioInPlace(PlayerPedId(), "WORLD_HUMAN_SMOKING", 0, true)`: the other view sees it.
3. Create a phone or bottle prop and `AttachEntityToEntity` it to the right hand bone: the copy sits in the hand
   on the other view; `DetachEntity` drops it; leaving removes it.
4. Join late while 1-3 run: the joiner sees them.
5. Die while holding a pose: it ends everywhere.
6. The same clip with flag 49 while walking: only the upper body plays it.
7. `RequestAnimDict("missfam5_yoga")`, a GTA V name: one log line, and nothing else happens.
8. Attach a prop with a rotation of 90 degrees: it is turned a quarter, on both views.
9. A server-made vehicle on a slope or on its roof has the same tilt in every game.
10. `SetEntityHeading(PlayerPedId(), 90.0)` while standing: the player stays turned that way.
