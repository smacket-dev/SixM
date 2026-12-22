# Game build facts

Addresses are virtual addresses at the preferred base 0x140000000; RVA = address - 0x140000000.
They apply to game build 1.0.2.1 only. Check the expected bytes at a hook target before using it.

Most of this was first found for xVIce (GPL-3.0), in `victory-hle/src/mousehook.rs` and
`victory-loader/src/teleport.rs`. The latter credits the ProjectLeonida/mandy mod menu (GPL-3.0).

## Known
### Player
- **Player ped global.** Found by the pattern
  `48 83 EC 38 48 8B 05 ?? ?? ?? ?? 48 89 CA 48 85 C0 74 1B C5 F8 28 40 70` (the title's "player
  position" function, which calls 0x144dc3790). The rel32 at +7 (from +11) gives the global.
  mousehook.rs also names `LOCAL_PLAYER` RVA 0x0ab56e38.
- **Ped transform.** A 4×4 matrix at ped+0x40. The position row is at ped+0x70: x, y, z f32 plus two
  i16 sector numbers in the 4th dword (low = sx, high = sy). World position =
  (x + 32·sx, y + 32·sy, z).
- **Writing the position alone doesn't move the player.** The title puts it back within a frame.
  teleport.rs moves every copy that moves with the player, written every 2 ms, and finds the copies
  by searching memory (1 minute after spawn). Scripted scenes also put the player back.

### Entity pools and components
- Pools: peds `CPed::ms_pPool` RVA 0x0abb6918; entity pools array RVA 0x0abbe7c0 (+type×8), where
  vehicles are type 2 (0x0abbe7d0, handle bits 0x40000) and peds type 3 (0x0abbe7d8, handle bits
  0x60000). Invalid handle index 0x1ffff.
- Ped component table: stride RVA 0x0abbeecc, map RVA 0x0abbeed8 (u16, 0xffff = absent), pools RVA
  0x0abbeee8 (+comp×16 = base, +8 = elem size).
- Ped vehicle state: component 0x47 (+0x10 & 0x20 = in vehicle, +0x898). Fallback component 0x46
  (+0xdb2 & 1, +0xda0).
- Vehicle model: `[veh+0x20]` = `CVehicleModelInfo`. `(u8 [mi+0x99] & 7) == 5` means a vehicle.
  `eVehicleType` u32 at veh+0x1dc: 0 car, 1 plane, 2 quad, 5 heli, 6 blimp, 7 bike, 8 bicycle,
  9–11 boat, 12–13 train.
- Seats: global component registry RVA 0x0abbf3b0 (stride 0x238). Vehicle `+0x77` = `CSeatComponent`
  slot (0xff = none). seat_comp+0x40 = `CSeatManager`.

### Frame, camera, UI and map
- **Per-frame candidate.** `look_pull` 0x140e4e3d0 (prologue `41 57 41 56 56 57 55 53`) feeds both
  cameras each frame: `camOrbitAimRigNode::Update` 0x14420a0e0 and `camFirstPersonOrFreeCam::Update`
  0x143220c70. Follow-cam auto-centre call site 0x1407c5ee1 → 0x140b69900.
- **Engine time.** Milliseconds u32 at RVA 0x0abbef40.
- **Pause and UI flags.** Frontend active RVA 0x09848c01; user pause 0x0abbe2e0; menu pause
  0x0abbe2e1; system pause 0x07446278; extra 0x07453ed0; modal manager 0x09e24df8; HUD manager
  0x0999abd8.
- **HUD components by joaat.** `hud_quick_select` 0x2c790e9c, `pause_menu` 0x01c46ad2, `shop_menu`
  0x4ce02008. The title uses RAGE `joaat` hashes.
- **Pause map.** Manager RVA 0x074fc260; update 0x142322ea0; screen-normalized→world 0x1422da8c0;
  get-camera call site 0x142322ec3 → 0x142324020; interior mode 0x1422da980. Used for blips.
- **Archives.** The title loads `script.rpf`, among others (scripts, for the natives research track).

### From larp's source (larp-hle `vehicle.rs`, `mousehook.rs`, `mapmouse.rs`, GPL-3.0, ported from Darner/TrustNo1)
- **Build identity.** larp names 1.0.2.1 by the BLAKE3 of the original exe:
  `b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93` ("Xbox Series master").
- **How larp maps the title.** As `larp-image-<first 16 hex of that hash>.dll`, relocated: on the test PC
  at `0x7ffa56f80000`. Use base + RVA. See larp-host.md.
- **Camera directors (`camInterface`).**
  - Gameplay director RVA 0x099fece8 (`camGameplayDirector`, joaat 0x3e9ed27f).
  - Cinematic director 0x098c1470 (0xd9b9a56e); a second cinematic director 0x098c1478 (0xfe7349f3).
  - **Dominant rendered director** 0x098c14e8 (`camInterface::ms_DominantRenderedDirector`).
  - Per director: `m_RenderState` u8 at +0x258 (0 rendering, 1 in, 2 out, 3 not rendering); paused at
    +0x25e. A starting point for the view-projection.
- **Vehicle model type.** In `[veh+0x20]`: aircraft when `u32 [+0x1dc] & 0x62` is set (plane, heli, blimp).
- **HUD.** Standard state virtual function RVA 0x04df8430 (larp uses it with the HUD manager for the radial
  wheel check).
- **Pause map (larp hooks part of this; larp-host.md "Hook sites larp already uses").**
  - Manager 0x074fc260; input handler vtable 0x061bae50.
  - Screen-normalized→world 0x1422da8c0, prologue `56 48 83 ec 30 48 89 ce`.
  - Add target delta 0x1422daac0; zoom step at pivot 0x1422daf20; interior mode 0x1422da980.
  - Set cursor normalized 0x1423246d0; init cursor 0x142324060; set cursor active 0x1423240c0;
    mark panned 0x142324120; manager reset idle 0x1422ddfc0.
  - The map counts as open while its handler updated within 250 ms.

### Player and camera ([details](player-and-camera.md))
- **Ped transform** (from `[LOCAL_PLAYER]`): right +0x40, **forward +0x50**, up +0x60 (f32 rows, stride 16).
  **Position** is packed at +0x70: f32 x, y, z + i16 sectors at +0x7c/+0x7e, ×32 m.
  Heading = atan2(-fwd.x, fwd.y) (0 = +Y, counter-clockwise).
- **Camera director frame** (dominant `[0x098c14e8]`, gameplay `[0x099fece8]`):
  - right +0x20, **forward +0x30**, up +0x40;
  - **position packed at +0x50**;
  - **vertical fov (deg) +0x70**, **near +0x74**, **far +0x78**;
  - a second frame copy at +0x180 (fov +0x1d0).
  - Dominant ≠ gameplay means a cutscene camera.

### Ped pool ([details](ped-pool.md))
- **Pool** `[0x0abb6918]`:
  - storage u64 +0x00, element size u32 +0x08 (0x100), **capacity u32 +0x0c (600)**, live count u32 +0x10;
  - flags array u64 +0x28 (u32 per slot), mask u32 +0x30.
- **The player is slot 1.**
- `[ped+0x20]` is the model info, shared by peds of the same model.

### Native handlers ([details](native-handlers.md))
- **Handler ABI:** `void h(ctx*)`; `ctx+0x00` -> argument cells, `ctx+0x08` -> return cells; 8 bytes a cell; a GUID
  or a Vec3 takes two. Resolvers: `0x526e340` GUID -> ped, `0xd35050` GUID -> vehicle, `0x350170` GUID -> entity.
- **Aim:** no `TASK_AIM_GUN_AT_*` in this game. `TASK_GO_TO_COORD_WHILE_AIMING_AT_COORD` `0xC7A4753FEECEA54C`:
  ped, go-to xyz, aim xyz, f32 move blend, f32, i32, i32 flags, u32, entity (13 cells). Starts gun task type `0x152`. `0xF3B516B4BECDC0B1` / `0xCE08AD99DBE913D0` only retarget a running gun task.
- **Density multipliers (f32, reset to 1.0 every frame):** random vehicles `0xa4a7d14`, parked `0xa4a7d20`, peds
  `0x6dd5880`, ambient peds `0x6dd5888` and scenario peds `0x6dd588c` (the last two have no reader). Resets:
  `0x95c700` (vehicles), `0x62f310` (peds). Our tick's calls are wiped before the next tick.
- **Bullet native** `0xF485D0741C588BD1`: 16 cells, owner GUID in cells 7-8; the native accepts any ped owner.
- **Not paint:** `0x9CD285459F2C40F9` (NativeDB "GET_VEHICLE_COLOURS") returns two Vec3 (bounds).
  `_GET_VEHICLE_CUSTOMIZATION_VALUE_BY_KEY` `0x5F92584040AFFA8B` returns 0 for keys 0..119 (keys are hashes).
- **Test fixture:** the cpt3 save needs brief W/S taps to leave its parking cinematic; the boat save needs none.
