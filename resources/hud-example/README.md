# Example HUD (browser UI)

An original health, armour and clock HUD drawn by an HTML page, with a settings panel that takes the keyboard
and cursor. It shows SixM's browser UI the way FiveM resources use NUI:

- `ui_page 'html/index.html'` in [fxmanifest.lua](fxmanifest.lua); the page and its files are listed in `files`
  and reach players through the asset delivery.
- [client.lua](client.lua) sends `SendNUIMessage({ type = 'stats', ... })` four times a second when something
  changed, and the page ([html/hud.js](html/hud.js)) listens with `window.addEventListener('message', ...)`.
- The page calls back with `fetch('https://hud-example/settings', { method: 'POST', body })`, answered by
  `RegisterNUICallback('settings', function(data, cb) ... cb(result) end)`.
- `/hud` (or F7, rebindable in F8 > Settings > Server key bindings) opens the panel with
  `SetNuiFocus(true, true)`; Done or Esc closes it and gives the game its input back.

Start it with `ensure hud-example` (or list it in `server.cfg`). Players need SixM 0.5 or later and the
Microsoft Edge WebView2 Runtime (part of Windows 11 and nearly every Windows 10 PC).
