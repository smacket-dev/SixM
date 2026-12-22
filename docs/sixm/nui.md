# Browser UI (NUI)

SixM v0.5 lets resources draw their interface with HTML, CSS and JavaScript, the way FiveM's
[NUI](https://docs.fivem.net/docs/scripting-manual/nui-development/) does. It was written from FiveM's public
documentation and behaviour only. No game protocol change: pages and their files come through the
[asset delivery](assets.md).

Code: [`crates/sixm-nui`](../../crates/sixm-nui) (pages, routing, focus and callbacks, no I/O), the natives in
[`crates/sixm-lua-client/src/nui.rs`](../../crates/sixm-lua-client/src/nui.rs) with their Lua and JavaScript
forms, and the Windows browser in [`client/src/sixm/nui/`](../../client/src/sixm/nui/). Examples:
[hud-example](../../resources/hud-example/README.md) and [loading-example](../../resources/loading-example/README.md).

## For resource authors

```lua
-- fxmanifest.lua
files { 'html/index.html', 'html/app.js', 'html/app.css' }
ui_page 'html/index.html'
```

| Native | What it does |
| --- | --- |
| `SendNUIMessage(table)` | Sends the table as JSON to this resource's page. It arrives as a `message` event on `window` with the table in `event.data`. Sent before the page loaded, it waits (up to 256 messages or 4 MiB). At most 1 MiB each. |
| `SendNuiMessage(jsonText)` | The same with JSON text (checked). |
| `RegisterNUICallback(name, function(data, cb) ... end)` | Answers the page's `fetch('https://<resource>/<name>', { method: 'POST', body })`. `data` is the decoded JSON body (or the text, if it isn't JSON); `cb(result)` answers once with JSON. Unanswered after 10 s, the page gets HTTP 504. |
| `RegisterNuiCallbackType(name)` | Lets `AddEventHandler('__cfx_nui:' .. name, function(data, cb) ... end)` answer instead. |
| `SetNuiFocus(hasFocus, hasCursor)` | Gives this resource's page the keyboard and/or the mouse cursor; `(false, false)` gives them back. The newest page to ask gets them. |
| `SetNuiFocusKeepInput(keep)` | While a page has focus, the game keeps its own controls too. |
| `IsNuiFocused()`, `IsNuiFocusKeepingInput()` | The current state. |
| `loadscreen 'file.html'` (+ `loadscreen_manual_shutdown 'yes'`) | A loading screen shown while the player joins. It gets FiveM's `{ eventName = 'loadProgress', loadFraction }` messages while files download. Without manual shutdown it closes once every resource has started. |
| `SendLoadingScreenMessage(jsonText)`, `ShutdownLoadingScreenNui()` | Talk to and close the loading screen. |

On the page, `GetParentResourceName()` returns the resource's name. JavaScript client scripts have the same
natives (`RegisterNuiCallback(name, (data, cb) => ...)`, `SendNUIMessage(object)`). Typings are in
[`crates/sixm-js/types/client.d.ts`](../../crates/sixm-js/types/client.d.ts).

## Rules SixM keeps

- **One page per resource**, opened when the resource starts on the player's game and closed when it stops. Each
  page is a transparent full-screen view over the game, in its own origin `https://sixm-nui-<resource>/`
  (`https://cfx-nui-<resource>/` also works, for pages written for FiveM). Resource names that can't be part of a
  web address (only letters, digits, `-` and `_` can) get no page, said once in the log.
- **Pages are kept apart.** A page reads only its own resource's delivered files and calls only its own
  resource's callbacks. A request to another resource's files or callbacks is refused (403) whatever the URL
  says: the page is known by the view it runs in. Streamed game assets are never served to pages. Unlike
  FiveM, one resource's page can't load another resource's pictures; ship them in the resource that uses them.
- **This computer is off limits.** Requests to `localhost`, `127.x` and `[::1]` are refused, so a server's page
  can't reach SixM's local dashboard or other local services. Other internet addresses load as on any web page.
- **Focus always comes back.** The game gets its keyboard and cursor back when the script lets go, the page fails
  to load or crashes, its resource stops, the session ends, or the browser goes away. Script key mappings and
  SixM's F8 menu don't react to keys typed into a page.
- **No pop-ups, downloads, permission prompts, dialogs, context menus or zoom.** A file page can't navigate away
  from its own origin. Developer tools (F12) only with `SIXM_NUI_DEVTOOLS=1` on the player's PC.
- **One loading screen**: the first started resource's, closed after five minutes at most.

`SIXM_NUI=0` turns the browser UI off on a player's PC. The browser starts only when a server has a page.

## How it works

1. The server lists each running resource's `ui_page` and `loadscreen` beside the asset manifest
   (`GET /sixm/assets/v1/ui`, [`crates/sixm-assets/src/ui.rs`](../../crates/sixm-assets/src/ui.rs)). A file page
   is listed only if it is one of the resource's delivered files. Older clients never ask; older servers answer
   404 and no pages open.
2. The game client gives the script runtime the files and pages after each sync. [`Nui`](../../crates/sixm-nui/src/lib.rs)
   decides which views are open, queues messages, tracks focus and holds callback requests, and emits commands.
3. The browser thread (`sixm-nui`) carries them out on WebView2: one popup window per view, owned by the game's
   window and kept over its client area, see-through and click-through until the page has focus. Every request a
   page makes passes [`route`](../../crates/sixm-nui/src/route.rs): its files are answered from the asset cache on
   that thread, callbacks wait (a WebView2 deferral) until the script answers.

## Licence and redistribution

The Windows browser is [Microsoft Edge WebView2](https://learn.microsoft.com/microsoft-edge/webview2/), chosen over
the Chromium Embedded Framework because the runtime already ships with Windows 11 and nearly every Windows 10 PC
(no 200+ MB browser in each release), it updates itself, and it gives per-request interception, transparent
views and deferred responses, which FiveM's callback model needs.

- **WebView2 Runtime**: Microsoft's licence terms. SixM does **not** bundle or redistribute it. Where it's missing,
  the browser UI is off with one log line, scripts keep running and the game keeps its input. SmartScreen
  reputation checks are off for these pages, which also means no SmartScreen data goes to Microsoft from them.
- **WebView2 loader** (part of the WebView2 SDK, inside the `webview2-com-sys` crate): BSD-3-Clause, Microsoft.
  Linked statically into the client DLL on MSVC builds. Its notice,
  [`client/src/sixm/nui/WebView2-LICENSE.txt`](../../client/src/sixm/nui/WebView2-LICENSE.txt), is appended to
  every release's `NOTICE.md` by `tools/sixm/Build-Release.ps1`.
- **webview2-com** (MIT) and **windows** (MIT OR Apache-2.0): the Rust bindings.

See [LEGAL.md](../../LEGAL.md) sections 8 and 10.

## Tests

- `cargo test -p sixm-nui`: routing (own files, other resources refused, callbacks, loopback, traversal),
  views opening and closing with resources, queued messages, focus order and its return on stop, failure,
  browser loss and shutdown, callback answers, timeouts and limits, loading screens.
- `cargo test -p sixm-lua-client --test nui`: real Lua and JavaScript client scripts against a mock browser that
  routes through the same router; the example HUD's script.
- The example pages were loaded in headless Chromium with the same init script, files at
  `https://sixm-nui-<resource>/` and callbacks at `https://<resource>/<name>` (bars, clock, panel, callbacks,
  loading progress).

**Not verified in game yet.** To check on a VODKA PC: pages show over the game and are see-through; clicks pass
through while unfocused; `/hud` gives the panel the keyboard and cursor and Done/Esc gives them back (does the
game ignore keys while the page is in front?); alt-tab and minimise hide the pages; the loading screen shows
while joining; opening the pause menu while a page has focus; and a PC without the WebView2 Runtime. The full
list is in [TESTING.md](TESTING.md#in-game-checks-browser-ui-screenshots-and-crash-reports).
