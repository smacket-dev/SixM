# SixM: start here

SixM is multiplayer for GTA VI on **VODKA** (https://github.com/skuza-oss/vodka, tried with v0.7.0 and v0.7.1)
or **larp**, the program VODKA is a fork of (not tried in game with this version yet). Players on both can share a server. Everyone needs the same SixM build:
client and server from this ZIP.

## Easiest: the launcher
1. Set up the game in VODKA or larp, keep its default mods folder, then close it.
2. Extract the full ZIP and start **`SixM-Launcher.exe`**. Under **Settings > Game**, select the
   folder containing both `vodka.exe` and `vodka-launcher.exe`, or larp's folder with `series-s.cmd`.
3. Host a server or join one with your player name and the host's address. SixM moves conflicting
   multiplayer mods into `mods-off` and installs its DLL. Press **Play** when VODKA opens; larp starts the game at once.
4. After a test, use **Settings > Game > Create diagnostic ZIP on Desktop**. Review the ZIP before
   sharing it. The launcher does not upload it.

To pick resources, a starter game type and more for your server, press **Set up in the browser** on the launcher's Host
page. It opens a page that only this PC can reach; type the PIN the launcher shows. The same pages edit the server's files
and make backups (`docs/sixm/dashboard.md`).

For another session close VODKA or larp first. Each player needs a separate PC. Set graphics and console
options in VODKA, or for larp under **Settings > Game**. To update, select **Test builds** and click **Check now** under **Settings > Updates**, or extract the next ZIP into a new folder.

## Or the scripts (VODKA only)
**Joining (every player):**
1. Close VODKA's launcher and the game.
2. Double-click **`Join-Vodka.cmd`**. It asks for your VODKA folder (the one with `vodka.exe`), an optional
   free-roam save, the host's address, your name and the password. Press Enter to reuse last time's answers.
3. VODKA's launcher opens: press **Play**. VODKA's Console page should say `Mod sixm-... loaded`.

What Join-Vodka changes in your VODKA folder:
- It copies SixM's DLL into `mods\`.
- It moves other multiplayer mods (`larp_online.dll`/`.ini`, older SixM or ReVIvedMP DLLs) to `mods-off\`. Nothing is
  deleted; move them back to play without SixM.
- If you choose a save, your current one is copied to `save-backups\<time>` first.

**Hosting (one player):** double-click **`Host-Server.cmd`** and leave its window open. Give the others your
Radmin VPN or Hamachi address. On the same PC, use the same address the server bound to.
The host script writes the session password into the local server configuration. Keep it private.

For a manual local server run `server\sixm-server.exe --config server\sixm-server.example.toml`
from the extracted folder. The example accepts local clients on `127.0.0.1:7777`.
For a private network copy the example to a separate configuration, set the bind
address and password and pass that file with `--config`. Type `quit` to stop.
Or start `sixm-server.exe --supervise --setup` in the `server` folder and set it up in the browser.

**After a crash or a test:** double-click **`Send-Logs-Vodka.cmd`**. It saves a diagnostic ZIP on your
Desktop with timings, host and game versions, session counters and selected events.
Review it before sharing. The launcher offers the same export under Settings > Game.

For private troubleshooting, `.\Send-Logs-Vodka.ps1 -IncludeRaw` collects up to the last 8 MiB
of each selected original log or status file. These files can contain names, addresses, chat and
local paths. Keep this archive private. Neither option uploads anything.

## Good to know
- **Frame rate:** one local test found no measurable difference. Results can vary with workload and hardware.
- **Quitting:** close the game normally. A lost departure packet may leave a player visible until timeout.
- **Standing still is fine:** the game's idle camera no longer makes you vanish for the others (fixed in SixM).
- **Console:** Shift+F8 (or F8 > Console) opens a console: `connect`, `disconnect`, `quit`, key binds, frame and network
  figures, and what scripts print. `help` lists the commands (`docs/sixm/player-console.md`).
- **F8 menu keys:** if you use the MFG-Unlocker add-on, Backspace also opens its overlay. Use **F7** to go
  back in the SixM menu instead (or change MFG-Unlocker's key). In a car, F8 also switches VODKA's camera
  auto-centre mode.
- Test checklist for a session: `TESTS.md`.
