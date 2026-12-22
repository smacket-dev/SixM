# Player state and camera

Offsets for the local player and camera in game build 1.0.2.1, found from memory snapshots.

## Player ped (`[LOCAL_PLAYER]`, RVA 0x0ab56e38)
| Offset | What | How it was found |
|---|---|---|
| +0x40 | right vector (f32 x, y, z, 0) | unit, orthogonal to +0x50/+0x60 in all 235 records |
| +0x50 | **forward vector** | `atan2` of its x, y follows the walking direction (mean error 12.6° over the walking samples) |
| +0x60 | up vector | (0, 0, 1) on flat ground |
| +0x70 | **position**, packed: f32 x, y, z + i16 sector x, y at +0x7c/+0x7e (× 32 m) | as xVIce's `Packed`; it equals the probe's own read |

**Heading** = `atan2(-fwd.x, fwd.y)`: radians, 0 = facing +Y, counter-clockwise positive (the game's convention).
That's what `RealGame` puts in `PlayerState.heading`.

## Camera (dominant director `[0x098c14e8]`; it equals the gameplay director `[0x099fece8]` in 99.6 % of in-world records, not in cutscenes)
| Offset | What |
|---|---|
| +0x20 / +0x30 / +0x40 | right / **forward** / up rows (f32 ×3, stride 16) |
| +0x50 | **position**, packed as the ped's (same sectors) |
| +0x60..+0x6c | 0.5 ×4 (0.667 in the cutscene) |
| +0x70 | **vertical field of view**, degrees: 49.55 in gameplay, 26.99 in the cutscene |
| +0x74 / +0x78 | **near / far clip**: 0.05 / 800 m (0.15 in the cutscene) |
| +0x88 | 90.0 |
| +0x180.. | a second copy of the frame (rows at +0x180, fov at +0x1d0): another frame of the director |

The camera sits 2.4 m behind and 0.8 m above the player in gameplay.

**Check:** the view-projection built from this frame (16:9, left-handed, row-vector) projects the player's head
to (0.18, −0.10) at the end of one session. That's top-left, where the last screenshot shows it. The same
numbers are the unit test `real.rs::projects_like_the_screenshot`.

## Velocity
- **Not stored in the ped's first 0x800 bytes.** One session had 46 walking samples, and no f32 triple correlates
  with d(position)/dt. It is likely in the physics instance (a later probe can follow the ped's pointers).
- For now `RealGame` derives velocity from successive positions, smoothed over ~100 ms. A jump over 100 m/s
  counts as a teleport and gives 0.

## Code
`client/src/game/mem.rs` (reads, packed positions) and `client/src/game/real.rs` (`RealGame: GameApi`): in_world,
local_state (position, heading, velocity, move mode from speed, PAUSED flag), camera. 5 tests.

## In a vehicle (ported from larp, 2026-12-06)
- `client/src/game/vehicle.rs` ports larp's vehicle reads (from Darner/TrustNo1, GPL-3.0), which larp ships
  and uses on 1.0.2.1:
  - the ped's vehicle component (ids 0x47 / 0x46) → the vehicle the player is in;
  - the seat manager → which seat (0 = driver);
  - the model's type (1 plane, 5 helicopter, 6 blimp).
- The vehicle's position and rotation are read with the ped's entity layout (both have the entity type byte at
  +0x30): rows +0x40/+0x50/+0x60, packed position +0x70. **Not yet checked in a vehicle run**, because the
  scripted keys can't get the player into a car from the boat save.
- `RealGame::local_state` fills `PlayerState.vehicle` from this.
