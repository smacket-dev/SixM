# ScriptHookVI

What the third-party ScriptHookVI SDK documents about calling GTA VI natives. Static analysis only; SixM
includes none of its code.

## What it is
It's the GTA VI equivalent of GTA V's ScriptHookV: a DLL that lets plugin mods call the game's natives from
the game's own script update.

| File | What it does |
|---|---|
| `ScriptHookVI.dll` | The hook itself. It finds the mapped title image and resolves native handlers, then hooks `scrThread::UpdateAll` by signature. It runs plugins as fibers on that update, loading them from `<game>\scripts\*.asi`, and adds a small DX12 overlay. It logs to `%LOCALAPPDATA%\ScriptHookVI\ScriptHookVI.log`. |
| `dinput8.dll`, `xinput1_4.dll` | Proxy DLLs. Placed beside the runtime's exe, they load `ScriptHookVI.dll` automatically. |
| `ScriptHookVI_Injector.exe` | Alternative to the proxies: finds a running recomp process and injects the DLL. |
| `sdk/` | Headers and an import lib for writing plugins (`natives.h`, `native_caller.h`, `scripthook_vi.h`, `nod_renderer.h`). |

**Which runtimes it targets.** It's built for the PC recomp runtimes:
- The injector looks for `victory*.exe`, `leonida*.exe`, `viper*.exe`, `furrvi*.exe` and `foxhound*.exe`.
- It finds the title image by the `victory-` / `leonida-` / `foxhound-image-` prefixes or by `game_scarlett_master.exe`.
- The DLL exports `victory_on_title_mapped`.
- larp's `larp-image-` prefix isn't in its lists, so it's untested whether it finds the title under larp.

**Safety, from imports and strings.**
- No networking imports (no Winsock or WinHTTP).
- No registry writes, and nothing that deletes files.
- The injector does the usual `OpenProcess` / `CreateRemoteThread` injection. It skips system and common desktop
  processes. It can relaunch itself elevated (`--elevated`, `ShellExecuteW`).
- It looks like a genuine modding tool, but it's a closed binary from an unknown author. **SixM does not depend
  on it or ship it.** Only facts from its SDK (names, hashes, calling convention) are used here.

## 1. 816 named natives (tools/shvi/shvi_native_names.json)
The larger [native data](../../crates/sixm-natives/data/README.md) takes names from these too, and records where the sources disagree.

`sdk/natives.h` gives names to 816 GTA VI native hashes. They are grouped as PLAYER, ENTITY, PED, WEAPON,
INVENTORY, VEHICLE, CAMERA, SHAPETEST, WORLD, CLOCK, WEATHER, MAP, AUDIO, TXD, STREAMING, GRAPHICS, PAD, INTERIOR
and HUD.
- **785 of the 816 are in the PS5 01.002.001 native table.** This SDK targets the Xbox build running on PC.
  So **native hashes are the same on Xbox and PS5** for this patch.
  - The pinned VIper revision (`e056381`) points the same way: 199 of its 237 64-bit constants are in the PS5 table.
- **715 of the 816 named hashes are not in VIper.** They're names VIper doesn't give us yet.
- The names are the SDK author's labels, reused from GTA V names. Treat a name as a strong hint, and confirm
  behaviour in a test session before relying on it.

Ones that matter for puppets and vehicles:

| Native | Hash | Signature in the SDK |
|---|---|---|
| SET_ENTITY_COORDS | `0xF9F5FD94F97BC258` | (ent, Vec3, keepTasks, clearArea, setHeading, skipVehGround, f32) |
| SET_ENTITY_COORDS_NO_OFFSET | `0x53E25C7ADC65CCAE` | (ent, Vec3, keepTasks, clearArea, setHeading, f32) |
| SET_ENTITY_HEADING | `0xBA3B9AE430D463F9` | (ent, **radians**) |
| SET_ENTITY_VELOCITY | `0x91692E90E3664484` | (ent, Vec3) |
| FREEZE_ENTITY_POSITION | `0x294E68AB82610485` | (ent, bool) |
| CLEAR_PED_TASKS_IMMEDIATELY | `0x8A0947B3918CD635` | (ped) |
| SET_PED_INTO_VEHICLE | `0x61E3F9C208A4F29D` | (ped, veh, seat = -1) |
| DOES_ENTITY_EXIST | `0xD1F0E9882BD42914` | (ent) |
| GET_ENTITY_MODEL | `0x6DEF2C9A2589560C` | (ent), returns a 64-bit model hash |
| GET_PLAYER_PED | `0x2DFE46C8D8A0DAA1` | (player index) |
| PLAYER_PED_ID | `0x6471F11FF69D8A77` | () |

There is no CREATE_PED, CREATE_VEHICLE or CLONE_PED in the SDK. Ped creation still goes through VIper's engine
functions (`CREATE_PED_FROM_PARAMS`).

## 2. The calling convention (useful for any native call SixM makes)
From `native_caller.h`:
- **Entity handles are 16-byte GUIDs `{u64 lo, u64 hi}`**, not GTA V's 32-bit ints, and are pushed as **two**
  arguments. This matches `OUTFIT_REQUEST_IS_LOADED(u64 lo, u64 hi)`.
- **A Vec3 is 16 bytes `{x, y, z, pad}`, pushed as two 64-bit slots.** It is not three floats.
- Each argument takes one 64-bit slot. Floats go in the low 32 bits, bools as 0/1.
- Model and asset hashes are joaat (`shvi::joaat`). `GET_ENTITY_MODEL` returns a u64.
- Headings are in radians.

## 3. Hook site: `scrThread::UpdateAll`
- It is found by an exact 19-byte signature:
  `41 57 41 56 56 57 55 53 48 83 EC 28 48 8D B1 10 07 00 00`. The last instruction is `lea rsi,[rcx+0x710]`.
- If the function already starts with a runtime jump, the DLL chains after it. The log calls this "chained after
  runtime jump".
- This is the script update, where natives are meant to run. A site there would come after the world update every
  frame, unlike `look_pull`, which runs on worker threads.
- **Not the same function as `look_pull`:** the first 8 bytes match `look_pull`'s prologue, but that prologue is
  common. Only the full 19 bytes identify it.
- Unverified: find the 19 bytes in the title image (base + RVA) before using it.

## 4. Other SDK features that correspond to SixM work
`worldGetAllPeds` / `Vehicles` / `Objects` (GUID lists), `shviGetRenderViewProj` and `shviGetRenderCamFrame`
(the camera), and `shviEmbedInit(imageBase, textBase, …)`, which lets a host start the hook on an image it
mapped itself.
