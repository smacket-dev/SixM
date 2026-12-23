# VODKA facts (Phase 0)

How SixM handles the differences between VODKA and larp today: [game hosts](hosts.md).

Checked 2026-12-13 against **VODKA v0.7.0** (tag `v0.7.0`, commit `ad61e45`, source
[skuza-oss/vodka](https://github.com/skuza-oss/vodka), GPL-3.0-or-later) and ReVIvedMP 0.0.91. Static checks
only (source and the installed `vodka.exe`); nothing has been run in game yet.

## Summary
VODKA is a fork of the **CNF larp build**, the same larp line ReVIvedMP's launcher targets. Every larp-specific
thing the ReVIvedMP client depends on is still there in VODKA. **`revived.dll` should load and run under VODKA
with no code changes**, provided the frame hook stays off (it already is in upstream's launcher and kit). The
open questions are runtime ones: see "Still to check in game".

| ReVIvedMP needs | VODKA v0.7.0 | Evidence |
|---|---|---|
| A `mods\` loader that loads `.dll` files before the title | Yes: every `.dll`/`.asi` in `mods\` beside `vodka.exe` (and `LARP_MODS_DIR`), loaded with `LoadLibraryW` before the title; `LARP_NO_MODS=1` turns it off | `apps/larp/src/mods.rs`, `main.rs:303` |
| Title image mapped as `larp-image-*.dll` | Yes: `larp-image-<16 hex of hash>.dll`, `LoadLibraryExW` | `crates/larp-loader/src/prepare.rs:30`, `windows.rs:64` |
| Game build 1.0.2.1 (all of upstream's RVAs) | Yes: VODKA's own 1.0.2.1 features (FOV, aim vignette) use the same RVAs | README; `mouselook.rs:34` matches upstream `frame.rs` |
| TLS loads rewritten as `call thunk; nop4` (`dedicated.rs` `translated_lock`) | Same shape | `crates/larp-loader/src/tls.rs:90` |
| `XInputGetState`/`SetState` imported by the exe from `xinput1_4.dll` (split screen) | Present in `vodka.exe`'s strings | `pads.rs` swaps the import in the **exe**, which is now `vodka.exe` |
| `CHEAT_PROCESS_PAD_INPUT` (RVA `0x1BAE8B0`) free to hook | VODKA doesn't patch it | no reference in VODKA source |
| `LOCK_ENTER` (RVA `0x4B40`) callable | VODKA only calls it | `larp-game/src/hooks.rs:1444`, `larp-hle/src/native_actions.rs:56` |

## The one known conflict: `look_pull` (RVA `0xE4E3D0`)
VODKA hooks `look_pull` **always**, for its built-in mouse aiming (`apps/larp/src/run.rs:277` →
`larp-hle/src/mouselook.rs`). In larp it was hooked only with `LARP_MOUSE_CAMERA` set. ReVIvedMP's "frame mode"
hooks the same entry (`client/src/core/frame.rs`). It checks the prologue first, so under VODKA it fails safely
("game-thread hook: not installed") and the tick falls back to its own thread. Upstream's launcher and
`Join-Larp.ps1` already set `REVIVED_GAME_THREAD=0`, so that is the tested path anyway.
**SixM rule for now: always `REVIVED_GAME_THREAD=0` on VODKA.** If frame mode is wanted later, chain onto VODKA's
hook, or tick from another once-per-frame function.

## Differences the launcher/kit must handle (Phase 3)
- Exe and layout: `vodka.exe` + `vodka-launcher.exe` in one folder, `mods\` beside them. There is no
  `bin\larp.exe`, `series-s.cmd` or `configure.cmd`.
- Settings are `LARP_*` environment variables (same names as larp) plus the Tauri launcher's own settings.
- Data/cache: `%LOCALAPPDATA%\larp\data` and `...\cache`, or `data\`/`cache\` beside `vodka.exe` if they exist
  (`vodka.exe config` prints them). Logs: where `vodka.exe` writes them (check in game).
- VODKA bundles extra hooks the original larp lacks: ultrawide, first-person FOV, weather, mips, pieces,
  population group, `wc_demand`, frame generation (DLSS/FSR MFG), shader replacement. None share an RVA with
  ReVIvedMP's hooks, but their effects on the game (population, streaming) may change what world sync sees.

## First in-game test: 2026-12-13 (one PC, local server + bot)
VODKA v0.7.0 (`ad61e45`), game build 1.0.2.1 Series X preset, RTX 5070 Ti Laptop, DLSS FG 2x on, revived 0.0.91
unmodified, `REVIVED_GAME_THREAD=0`, `larp_online.dll` moved out. About 5 minutes in world.

| Check | Result |
|---|---|
| VODKA loads `revived.dll` | Yes: `Mod revived loaded (...)` |
| Title image found | Yes: `larp-image-b99f876b74d4a77f.dll`; the hash matches VODKA's build line |
| `CHEAT_PROCESS_PAD_INPUT` hook + TLS check | Yes: `dedicated: validated Xbox home callback installed` |
| Join, snapshots, RTT | Yes: joined as #2 with the bot in; RTT about 2 ms; 6,100 snapshots |
| In-world detection | Yes: "in the world" and "left the world" follow loads and menus |
| Remote body (the bot) | Yes: created, dressed, driven, blip shown; seen on screen at 14 m (`Interpolated`) |
| World sync (we host) | Sends: about 318k ambient states in 2,721 reports (about 19 cars, 110 peds near the player) |
| Clean leave | **No**: the server saw `leave #2 (timed out)` about 10 s (its timeout) after the client's last log line. No Bye reached it. **Fixed in SixM**, see below |
| Tick budget | **Often over**: 43 of 61 five-second windows "NOT held" (avg 250-650 µs, max 33 ms against 300 µs) |

Game frame rate was about 25-30 fps in world, with FG 2x on. See the second test below for the mod's cost.

## Second in-game test: 2026-12-13 (fps with the mod off vs on; clean leave)
Same PC and settings, same spawn (a parking lot), standing still. VODKA's own 5-second fps lines from
`%APPDATA%\app.skuza.vodka\logs\launcher.log`, the last 24 samples (about 2 minutes) of each run:

| Run | fps avg | min | max |
|---|---|---|---|
| `revived.dll` in `mods\`, `REVIVED_ENABLED=0` | 26.0 | 24.3 | 27.3 |
| Mod on: joined, bot in, ambient host (about 130k states sent) | 26.4 | 24.9 | 27.0 |

- **The mod costs no measurable fps** here: the difference is inside the noise. The low frame rate is VODKA on
  this scene, not ReVIvedMP.
- **Clean leave confirmed in VODKA**: client log `sixm: clean leave on TerminateProcess (1 import slot(s)
  wrapped)`; on Alt+F4 the server logged `leave #2 "sixm-test" (bye)` at once.
- Tick budget still "NOT held" in every window (avg 490-680 µs, max 10-17 ms against 300 µs), yet with no fps
  cost: the 300 µs target may be tight for this PC rather than a real problem. Still worth a profile.
- The status line said `in world false` for most of the run while standing in the world: **fixed**, see
  below. The bot circled about 33 m away, so its body was not drawn (`bodies=0`).

### Idle player dropped out of the world: fixed (`client/src/sixm/pause.rs`)
Standing still for about 13 s, the game switches to its idle camera, and on that frame VODKA's
`SYS_PAUSE` byte (RVA `0x07446278`) reads **2** for under half a second. The pause menu sets it to **1**.
Upstream's `in_world` counts any set pause flag at once: it said "left the world" and forgot that the
gameplay camera had been seen (upstream's A96 fix for the idle camera), so the idle camera then kept the client
out until the player moved. Meanwhile it sent nothing (`sent` stuck at 239) and removed the other players'
bodies. The same blip shortly after spawning removed the bot's body and made the client rebuild it.

SixM counts a pause flag only once it has stayed set for 0.5 s. The client now logs why it left the world
(`left the world (...): player yes, ..., sys_pause 2, dominant camera ..., seen gameplay camera ...`) and
`sixm: pause flag blip ignored` for each blip. Checked in game (fourth run): two blips ignored, in the world
the whole time, 2,379 states sent, the bot's body created once and never removed. The pause menu still counts
(`sys_pause 1`), and the client comes back when it closes. Whether larp blips too is unknown; if it does,
this belongs upstream.

### Open issues from this test
1. **No Bye on exit: fixed (`client/src/sixm/exit.rs`).** VODKA always ends with
   `TerminateProcess(GetCurrentProcess())` (`lifecycle.rs` `end`, `host.rs` `window_gone`), so upstream's
   `DLL_PROCESS_DETACH` Bye never ran and others kept a frozen body for the server's 10 s timeout. SixM now
   wraps `vodka.exe`'s `TerminateProcess` import and sends the ready Bye first. Checked without the game by
   `cargo run --release -p revived --example sixm_exit_check`: PASS with the wrapper, FAIL with
   `SIXM_EXIT_SKIP=1`. **Confirmed in game** in the second test: the server logged `(bye)`.
2. **Tick budget: profiled, no fix needed for VODKA** (see "Tick profile" below).
3. **Cost to fps: none measurable** (second test: 26.0 fps off, 26.4 on).
4. Not tested yet: a second real player, cars, shooting/PvP, receiving world sync (a client that follows a host).

## Tick profile: 2026-12-13 (`SIXM_PROFILE=1`, `client/src/sixm/profile.rs`)
Same setup, joined as the ambient host, in a car from the last save, 13 five-second windows. With
`SIXM_PROFILE=1` the client logs each window's wall time split by part (ambient, game reads, other players'
bodies, the rest), the time the thread really ran on a core (`QueryThreadCycleTime`), and whether each tick
over the 300 µs budget was waiting for a core or working.

| | Wall avg | On CPU avg | Max wall / max on CPU |
|---|---|---|---|
| First 25 s after spawn | 540-850 µs | 240-330 µs | 10.7-13.8 ms / 1.4-2.3 ms |
| Settled | 190-435 µs | 160-370 µs | 1.5-9.7 ms / 1.0-2.7 ms |

- **The ambient part is 70-85 % of the tick.** We host: `ambient_report` scans every ped and car pool slot
  near us (about 120 sent) every 100 ms (`AMBIENT_REPORT_EVERY_US`). Game reads take 50-110 µs; bodies and
  the rest are near 0.
- **Real work:** about 45 ticks per window are over budget while working. That's about 9 a second, one per
  ambient report: each report costs about 1-2.7 ms of CPU. That's about 1-2 % of one core.
- **The rest of the overrun is waiting:** VODKA keeps every core busy (the game runs at about 26 fps, GPU and CPU
  bound), and the tick runs on `revived-main`, not the game thread (`REVIVED_GAME_THREAD=0`). The large maxima
  (5-14 ms) are the thread descheduled mid-tick: on-CPU maxima never pass 2.7 ms.
- **Neither costs frames.** The tick isn't on the game thread (see the fps test). The 300 µs budget is
  upstream's target for ticks *on* the game thread, so "NOT held" here is not a VODKA problem. The ambient
  scan's cost is upstream's own code and would be the same under larp; making it cheaper (for example
  spreading the scan across ticks) belongs upstream.

## F8 menu and trainer on VODKA: 2026-12-13 (TESTS.md TM and T0, one PC with the bot)
- **The menu works:** F8 opens it on the left, drawn in the game's own UI and readable. The arrows, Enter
  and Backspace work, and "Players: 2 online" counts the bot. A key must be held for a frame or two (it is
  polled); a real key press is long enough.
- **The trainer works:** god mode on, armor filled (100), and the vehicle list is read from the game (226 cars,
  7 emergency, 20 motorcycles, 7 bicycles, 3 quads, 32 boats, 12 helicopters, 11 planes) with real names.
- **Key clash, Backspace:** the MFG-Unlocker add-on (v1.7.3, shown as active in VODKA's launcher) opens its
  overlay on Backspace, the menu's Back key, and then takes the arrows and Enter as well. Workarounds: **F7** is
  also Back in the SixM menu (the old key set), or change MFG-Unlocker's key in its overlay ("Change key").
- **Key clash, F8 in a vehicle:** VODKA cycles its camera auto-centre mode on F8 while driving
  (`vehicle controls: camera auto-center cycled (F8)`), so opening or closing the menu in a car also changes
  that mode.
- **Spawned car: the player isn't really driving.** Vehicles → Enter spawns the car and seats the player:
  `spawned Albany '50 Hermes`, and viper-rt's `seat_ped` calls the game's own put-into-vehicle command and
  reports success. But the camera stayed in on-foot mode, stuck inside the seat. W didn't drive, and VODKA's seat
  check (`larp-hle` `vehicle::seat`: the ped's vehicle component, in-vehicle bit and driver seat) kept saying
  `seat=None`. F got the player out.
- **Fixed (same day):** not VODKA's fault, and it applies to upstream too. Both instant seats fail for the
  local player: `seat_ped` links the ped to the car but leaves it standing where it was, and the script
  command `SET_PED_INTO_VEHICLE` didn't seat it at all (tried on a world pickup with the `enter_car other` test
  command: `vehicle=none`). Upstream's 0.0.79 test only checked the link ("seated"), never driving. The trainer
  now runs the game's enter-vehicle task (`TASK_ENTER_VEHICLE`, driver's seat, flag 16 = warp; `SIXM_ENTER_FLAGS`
  overrides): the player sits in the car at once, a car drove 50 m and a motorbike (Bravado Aphid, which
  upstream's test couldn't seat) 25 m.
- Wrong lead, for the record: VODKA's `keyboard controls: ... seat=...` line is not logged on every entry,
  so `seat=None` there doesn't mean VODKA missed the seat. Keyboard driving works on VODKA (W/S, mod off and on).
- Seen once: a spawned car landed on a traffic cone, front wheels in the air (the spawn spot is 4 m ahead,
  whatever stands there).

## Remaining release checks
1. On a fresh PC, use the SixM launcher to select VODKA, join, load a save, leave and create a log ZIP.
   Check that the save backup restores and that conflicting multiplayer mods remain in mods-off.
2. Run the [one-PC exit test](TESTING.md#v01-exit-test-on-one-pc) with world sync on for 30 minutes
   with bot partners. Two VODKA PCs are needed only for the v1.0 separate-PC check.
3. Compare remote movement with frame generation on and off. Check F8 and Backspace with add-ons.
4. Verify a signed-in private update and rollback when there are two actual releases available.
