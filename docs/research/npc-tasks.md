# NPC tasks

How SixM reads what an NPC is doing in game build 1.0.2.1, and what is sent to other players.

## How a ped's task list is read
- The title's `GET_IS_TASK_ACTIVE` (handler RVA 0x44BEC30) → fn 0x20F4600(ped, type) → the ped's component 0x46,
  looked up by entity id (fn 0x4DA10F0, lock-free) → the task summary at component +0x350, searched by
  fn 0x4E92640.
- Summary layout: up to 26 `u32` entries at +0x00, count (`i32`) at +0x68, a 64-bit quick mask at +0x70 (bit =
  type & 63), one byte per task tree at +0x78.
- An entry is `type << 16 | tree << 12 | level << 8 | ..`. It is the tree's running task when `level` equals
  the byte at +0x78 + tree. `ped_task_list()` returns (type, tree, level, running).
- No task names are in the image (searched for `CTask...` strings: none). Types are named by observation.

## Peds without the component ("simplified" peds)
- Many peds, mostly the far ones at a busy road, have **no component 0x46** and **no health component**.
- Several of the title's own natives do not check for that and crash:
  - `GET_ITEM_INTERACTION_STATE` (0x44BEF20 → fn 0x44F5BC0 reads `[component + 0x658]`): host down at
    +0x44F5BFA.
  - `TASK_KNOCKED_OUT` (0x44C7010 → fn 0x44E3090 reads `[component + 0x650]`): read, not run.
  - `CPed::SetHealth` (fn 0x191D9B0): on a missing health component (lookup fn 0x5049640) it asks
    fn 0x1A61C00 for one and uses the answer unchecked: host down at +0x191D9E0 when a kill was
    applied to a ped 54 m away.
- Rule in the client since 0.0.54: `ped_has_tasks()` before any task native, `ped_has_health()` before any
  health change; a kill or knock-out for a ped that lacks the component waits up to 30 s for it.

## What the task types mean (seen at the quiet start spot and the hospital road)
| types (tree) | seen on |
|---|---|
| 123 (0), 267 (3) | every ped: top-level ambient task, motion task |
| 12 (0), 240/238/255 (2) | a ped wandering on its own, or the **leader** of a pair/group |
| 220 (0), 255 (2) | the **follower** in a pair/group: same heading and speed as a ped with task 12 one metre away |
| 1, 113, 114, 116 (0), 163 (3), 164 (2) | a ped **using a scenario** (standing, leaning...): `IS_PED_ACTIVE_IN_SCENARIO` true, speed 0 |
| 354, 355 (1), 298 (3) | **item interaction** (0x162 is the type `IS_PED_RUNNING_TASK_ITEM_INTERACTION` looks up): holding something while walking |
| 46 (2) | standing still |
| 207, 402, 358, 264, 100, 201, 280, 319, 302 | reactions after a ped died nearby (running off at ratio 2.0, cowering) |

- **Phone:** `IS_PED_RUNNING_MOBILE_PHONE_TASK` is true exactly for peds whose item interaction has item
  `0x84648FA4`. Other items seen: `0x3C9C3511` (most common), `0x001C44E7`, `0xA1DE5A95`, `0xDBECA8C0`,
  `0xB71C4296`. `_GET_FIRST_ENTITY_PED_IS_CARRYING` returned the same value (`0xF77F3F5EA6D3CA4E`) for all.
- **Scenario type:** `_GET_SCENARIO_POINT_TYPE_PED_IS_USING` gives a different hash per kind of spot
  (`0x9C6DD335`, `0xC62144F0`, `0x219B88D6`, `0xA1784D18`, `0xF9AB6F11`, `0x671519D0`); `0x6C8555B7` for a ped in
  no scenario.
- **Pace:** `GET_PED_DESIRED_MOVE_BLEND_RATIO` of walkers is a fraction: 0.21 at 0.8 m/s, 0.31 at 0.86,
  0.59 at 1.19, 0.64 at 1.3, 0.79 at 1.4, 0.89 at 1.58; 2.0 when running off. The copies had been sent to their
  goal at 1.0 (about 1.7 m/s) whatever the original did.
- **Groups:** `IS_PED_IN_GROUP` is true for most street peds, pairs included; `GET_PED_GROUP_INDEX` gave 0.

## What is sent and mimicked
- Per ped, in the two quaternion slots a yaw doesn't use (docs/protocol.md): scenario type, desired move
  blend ratio, flags (phone, item, talking, in scenario, down).
- Copies: walk at the original's ratio (or one derived from its speed when the ped is simplified), stand on
  the original's spot facing its way when it stands, take its scenario in place (`amb act on` in tests),
  go down when it is down, die when it dies; put on the spot when more than 3.5 m off.
- **Not mimicked yet:** the item in the hand (phone, cup...). The task is created through a factory object
  (vtable 0x64EEF90, built in fn 0x3732210, reached through a table, not by a direct call), and the native that
  starts it has not been identified among the unnamed TASK natives.

## Measured
- Game 2's copies against the host's report: mean error 0.15-0.19 m at the start spot and the first
  20 s at the road, 0.5-1.0 m later (16-19 copies); before this work 0.4-1.9 m.
- Scenario mimic: 3 started in 110 s (the host reported 0-2 peds in a scenario at a time there).
- A kill on game 2 reached the host: `kills_sent=2`, host `kills_applied=2`, both copies reported dead by the
  host afterwards. The second pair took the host down (the SetHealth case above).
