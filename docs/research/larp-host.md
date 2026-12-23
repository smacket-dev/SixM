# Host integration (larp)

What the larp host provides to a mod DLL, read from its GPL-3.0 source (`459db13`) and confirmed
with a read-only probe on v1.1.6. VODKA is a fork of larp; see [the VODKA notes](../sixm/vodka-facts.md)
for what differs and [game hosts](../sixm/hosts.md) for how SixM handles both. Addresses are RVAs for game build 1.0.2.1.

## How mods load
1. **When mods load: before the title is even read.** `main.rs` (`Command::Run`, `--execute`) calls
   `mods::load_all` before `run::run` reads, prepares and maps the title. Mods load with `LoadLibraryW`,
   from three places in this order: `<Larp>\mods`, `<Larp>\bin\mods`, then `%LOCALAPPDATA%\larp\mods`.
   Files are sorted by name within each folder, and a file name already loaded is skipped. **`DllMain`
   cannot see the title**: SixM's client core must wait for it.
2. **Finding the title image.** It is not `game_scarlett_master.exe`.
   - larp writes a prepared copy to `cache\images\larp-image-<first 16 hex of BLAKE3>.dll` and maps it
     with `LoadLibraryExW` (`larp-loader/src/windows.rs` `load`). That copy has the `DLL` flag set, its
     entry point cleared, and no imports or TLS callbacks.
   - **Find it** by enumerating modules for the `larp-image-` prefix, or with an `LdrRegisterDllNotification`
     callback.
   - It's relocated, so every address is base + RVA.
3. **Network: larp already keeps the title offline.**
   - `larp-hle/src/modules/net.rs` vets every Winsock and WinHTTP export the title imports or looks up:
     connects and datagram sends go to loopback (127/8, ::1) only, lookups to `localhost` and IP literals
     only, `WinHttpConnect` only to loopback, and binds to all interfaces are narrowed to loopback.
   - **This covers the title's imports only.** `revived.dll` imports Windows' real `ws2_32.dll`, so our
     sockets are unaffected. SixM needs no blocking of its own (unlike xVIce's `net.rs` plan).
4. **Addresses: same build, and larp uses many of ours.** larp reads `LOCAL_PLAYER` `0x0ab56e38`, the
   pause and UI flags, engine time, the ped component tables, the ped and entity pools, and the
   pause-map functions, at the RVAs in game-facts.md. That's an independent source agreeing with xVIce.
   The probe still checks prologue bytes live.
5. **Overlay: a plain DXGI swap chain.**
   - larp presents with `IDXGISwapChain3::Present(0, flags)` (`larp-gpu/src/host.rs` ~13358). The swap
     chain is made by `CreateSwapChainForHwnd` on larp's D3D12 graphics queue.
   - Its F9/F10 panels (`larp-gpu/src/overlay.rs`) are opaque blocks copied into the back buffer just
     before Present, so **a Present hook (B) draws on top of them**.
   - Frame generation presents on its own path (DLSS FG through Streamline, FSR FG), so with FG on the
     hook sees more presents. FG is off at start (`play.log`); M1 tests keep it off.

## When SixM may hook: the title's main thread
`run.rs` installs all of larp's own title hooks first: subrender, settings, first person, pause-map
mouse, heap events, mouse camera, vehicle. Then `spawn_main` starts the title on a new `std::thread`
named `title-main`, with stack reserve = the title header's `SizeOfStackReserve` (at least 1 MiB).
That thread binds title DLLs, runs TLS callbacks, and then calls the entry point.

So the first `DLL_THREAD_ATTACH` that our DLL gets **on that thread** comes after every larp hook and
before any title code runs. That's the safe moment to hook. The probe logs every thread start with its
stack reserve, to confirm the title-main thread can be told apart by its reserve.
SixM installs its hooks there.

## Hook sites larp already uses (never hook these)
| Site (VA at preferred base) | larp hooks it | When |
|---|---|---|
| `look_pull` entry `0x140e4e3d0` | `mousehook.rs` entry hook | only `LARP_MOUSE_CAMERA` = `direct`, `1` or `native`, with mouse & keyboard (launcher: unset) |
| Pause-map update entry `0x142322ea0` | `mapmouse.rs` | **default with mouse & keyboard** (`play.log`: "map mouse hooks installed") |
| Pause-map bind / unbind / dtor entries `0x142323df0` / `0x142322a20` / `0x142322dc0` | `mapmouse.rs` | same |
| Pause-map get-camera call `0x142322ec3` → `0x142324020` | `mapmouse.rs` call redirect | same |
| Pause-map hover call `0x142323009` → `0x142324d50`, center-cursor call `0x142323392` | `mapmouse.rs` | same |
| Follow-cam auto-centre call `0x1407c5ee1` → `0x140b69900` | `vehicle.rs` | only `vehicle_auto_center = 0` |
| Many render-side sites (subrender, heap events, settings, first person, key caps) | `apps/larp/src/hooks.rs`, `larp-game/src/{hooks,subrender}.rs` | always |

**Consequences:**
- **Map blips** can't hook the map update. Read the map manager (`0x074fc260`) and call
  `screen-normalized→world` (`0x1422da8c0`) or its inverse from our own frame tick.
- `look_pull` is free unless direct mouse camera is on.
- Every SixM hook keeps the xVIce/larp rule: compare the bytes first, and refuse if they aren't the
  original ones.

## Reusable code (all GPL-3.0, like SixM)
- **`callhook` (entry hooks, call-site redirects, `after_stub`).** It's identical in larp
  (`larp-loader/src/callhook.rs`) and xVIce. Both are from Darner (TrustNo1), so it's the natural port.
- **Player position and memory reads.** xVIce `victory-loader/src/teleport.rs`:
  - the `PLAYER_PED` pattern and the `Packed` position decode (x, y, z + i16 sectors × 32 m);
  - reads and writes through `ReadProcessMemory` / `WriteProcessMemory` (no faults).
- **Ped, vehicle and seat reads, camera directors.** larp `larp-hle/src/vehicle.rs`, `mousehook.rs` and
  `mapmouse.rs`, ported from Darner. New facts from these are in game-facts.md.

## Measured on larp v1.1.6
The game started normally with the probe in `mods\` (larp: "mod loaded mod_name=revived-probe-0.0.1").
- **Mod load → title mapped: 360 ms.** At `DllMain` the image wasn't mapped (confirms item 1). It was
  `larp-image-b99f876b74d4a77f.dll` at `0x7ffa56f80000` (same base as the run before), size `0xb06d000`.
  `dxgi.dll`, `d3d12.dll` and `ws2_32.dll` were already loaded when the mod loaded.
- **The player global is confirmed.** The position-function pattern has exactly 1 match, at RVA `0x4f93c60`.
  Its global is RVA `0xab56e38`, the same as larp's `LOCAL_PLAYER`.
- **The title-main thread, corrected.**
  - The header's stack reserve is 1 MiB, the same as any Windows default thread, so **reserve alone
    doesn't pick it out** (driver and D3D12 threads matched too).
  - What does: **a thread whose start address is larp.exe's Rust thread entry (`larp.exe+0x981640`
    here) with a 1 MiB reserve.** larp's other Rust threads have Rust's 2 MiB default.
  - Exactly one such thread started, 4.07 s after mod load, about 3.7 s after mapping: title-main.
  - **Rule:** start address inside larp.exe, and reserve = `max(header reserve, 1 MiB)` ≠ 2 MiB.
    Compare the start address with the module range, not a fixed offset, because larp's offset changes
    every build.
- **Hook sites: all six original** at map time, before title-main and 60 s later. That's because
  **this run had mouse & keyboard off** (`controls.ini` `enabled = 0`, set from F10 → Controls), and
  larp's map-mouse hooks only go in with M&K on. The run before (M&K on) logged "map mouse hooks
  installed". So whether those sites are free depends on the player's settings; SixM must never
  rely on them.
- **The title runs:** engine time starts counting 20 s after mod load. The player ped was still 0 at
  85 s (title screen / shaders compiling). The in-world reads come from a later probe log.

## Game-thread hook on `look_pull`
`REVIVED_GAME_THREAD=1`: the callhook entry-hook port (`client/src/core/hook.rs`) hooked `look_pull` (RVA 0xe4e3d0, prologue
`41 57 41 56 56 57 55 53` checked) 0.28 s after load, before title code ran. The routine only counts calls and notes the thread.
- The game ran normally through the job (no crash, world reached as usual).
- **0 calls on loading screens; 32–34 calls a second in the world** (larp ~30 fps on Series S): about once per frame.
- **Not one thread:** after the first caller, 80–90% of calls came from other threads, so `look_pull` runs on the
  title's job/worker threads, not a single main thread. Code placed here runs inside the frame update. That's the
  timing puppet writes need, but where it sits relative to the ped/physics update is unknown.
- **Next:** run the puppet writes (or just the copies) from this callback instead of our own thread, and measure
  put-backs again; or look for a site that runs after the ped update. The callback must stay tiny and thread-safe
  (several worker threads can enter it).
