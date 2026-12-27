# Browser UI (NUI)

SixM v0.5 lets resources draw their interface with HTML, CSS and JavaScript, the way FiveM's
[NUI](https://docs.fivem.net/docs/scripting-manual/nui-development/) does. It was written from FiveM's public
documentation and behaviour only. No game protocol change: pages and their files come through the
[asset delivery](assets.md).

Code: [`crates/sixm-nui`](../../crates/sixm-nui) (pages, routing, focus and callbacks, no I/O), the natives in
[`crates/sixm-lua-client/src/nui.rs`](../../crates/sixm-lua-client/src/nui.rs) with their Lua and JavaScript
forms, and the Windows browser in [`client/src/sixm/nui/`](../../client/src/sixm/nui/). Examples:
[hud-example](../../resources/hud-example/README.md) and [loading-example](../../resources/loading-example/README.md). Pages on screens in the world (FiveM's DUI) are
[below](#in-world-pages), with [screen-example](../../resources/screen-example/README.md).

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
| `GetNuiCursorPosition()` | The mouse cursor's x and y (in JavaScript `[x, y]`) in pixels from the game window's top left corner. A page's own coordinates differ when Windows scales the display. `0, 0` when it can't be read. |
| `loadscreen 'file.html'` (+ `loadscreen_manual_shutdown 'yes'`, `loadscreen_cursor 'yes'`) | A [loading screen](#loading-screens) shown while the player joins. It gets FiveM's `{ eventName = 'loadProgress', loadFraction }` messages while files download. Without manual shutdown it closes once every resource has started. |
| `SendLoadingScreenMessage(jsonText)`, `ShutdownLoadingScreenNui()` | Talk to and close the loading screen. |
| `SixMIsLoadingScreenReady()` | SixM only. Whether this resource's loading screen has loaded: `true`, `false` (also while it is about to open), or `nil` when it has none. |

On the page, `GetParentResourceName()` returns the resource's name. JavaScript client scripts have the same
natives (`RegisterNuiCallback(name, (data, cb) => ...)`, `SendNUIMessage(object)`). Typings are in
[`crates/sixm-js/types/client.d.ts`](../../crates/sixm-js/types/client.d.ts).

## Loading screens

The first started resource with a `loadscreen` shows it once the player is admitted. Before that, the player reads what
[`playerConnecting`](joining.md#for-scripts) and the queue say.

```lua
-- fxmanifest.lua
loadscreen 'load.html'
loadscreen_cursor 'yes' -- shows the mouse cursor
file 'load.html'
server_script 'server.lua'

-- server.lua
AddEventHandler('playerConnecting', function(name, setKickReason, deferrals)
    deferrals.handover({ name = name, tips = { 'Drive on the right.', 'Say hello with /me.' } })
end)
```

```html
<!-- load.html -->
<h1 id="hello"></h1>
<script>
  // Names come from players: textContent shows them as text, innerHTML would run what is in them.
  document.getElementById('hello').textContent = `Welcome, ${window.nuiHandoverData.name}`;
</script>
```

- **`window.nuiHandoverData`** is there before the page's first script. It holds what every resource gave `deferrals.handover`, and
  `serverAddress`, the address and port the player's game talks to. Each player's page gets that player's data only. Frames inside
  the page don't get it. Lists arrive as arrays, an empty table as `{}` and a vector as `{ x, y, z }`.
- **It is for joining.** Three seconds after everything has loaded it is over, and a resource started or restarted later doesn't bring it
  back. A screen with `loadscreen_manual_shutdown 'yes'` stays until a script closes it, five minutes at most.
- **Keys and mouse** go to the loading screen, as in FiveM, once the player is in the world. Until then the game keeps them, so that
  its own menus work. The cursor shows only with `loadscreen_cursor 'yes'`. `SetNuiFocus` puts a resource's page above it, and
  `IsNuiFocused` tells only about `SetNuiFocus`.
- **Older versions.** An older server sends no data: the page then opens after 1.5 seconds with only `serverAddress`, and without a cursor.
  Data that comes later than that, on a very slow connection, opens the page again.
  An older game client ignores the data.

## Rules SixM keeps

- **One page per resource**, opened when the resource starts on the player's game and closed when it stops. Each
  page is a transparent full-screen view over the game, in its own origin `https://sixm-nui-<resource>/`
  (`https://cfx-nui-<resource>/` also works, for pages written for FiveM). Resource names that can't be part of a
  web address (only letters, digits, `-` and `_` can) get no page, said once in the log.
- **Pages are kept apart.** A page reads only its own resource's delivered files and calls only its own
  resource's callbacks. A request to another resource's files or callbacks is refused (403) whatever the URL
  says: the page is known by the view it runs in. Streamed game assets are never served to pages. Unlike
  FiveM, one resource's page can't load another resource's pictures; ship them in the resource that uses them.
- **This computer and the local network are off limits.** Requests to `localhost`, `127.x`, `[::1]` and private
  addresses (`192.168.x`, `10.x`, `172.16.x` to `172.31.x`, `169.254.x`, `100.64.x` to `100.127.x`, IPv6 local ones) are
  refused, so a server's page can't reach SixM's local dashboard, the player's router or other devices. A page or
  frame that goes to a web address opens only if its name doesn't lead to one of those. For everything else a page
  asks for by name, and for WebSockets and WebRTC, SixM turns on the browser's own Local Network Access checks and
  denies the permission. Those checks are a WebView2 feature flag that Microsoft may change, and a name whose address
  changes between SixM's look-up and the browser's still opens. Other internet addresses load as on any web page.
- **Callbacks are for the resource's own pages.** They are answered only for its own files
  (`https://sixm-nui-<resource>`, `https://cfx-nui-<resource>`) and, if the manifest's `ui_page` is a web address, for that
  site. Frames from elsewhere (ads, say) and web pages opened with `CreateDui` get 403.
- **Focus always comes back.** The game gets its keyboard and cursor back when the script lets go, the page fails
  to load or crashes, its resource stops, the session ends, or the browser goes away. Script key mappings and
  SixM's F8 menu don't react to keys typed into a page.
- **No pop-ups, downloads, permission prompts, dialogs, context menus or zoom.** A file page can't navigate away
  from its own origin. Developer tools (F12) only with `SIXM_NUI_DEVTOOLS=1` on the player's PC.
- **One loading screen**: the first started resource's, closed after five minutes at most.

`SIXM_NUI=0` turns the browser UI off on a player's PC. The browser starts only when a server has a
page or a script opens an in-world one.

## In-world pages

A script can open more pages, each at a size of its own, and draw them on screens, signs or monitors in the world,
as FiveM's DUI does. Written from FiveM's native reference; [screen-example](../../resources/screen-example/client.lua)
is a whole resource.

```lua
local dui = CreateDui('nui://' .. GetCurrentResourceName() .. '/html/tv.html', 1280, 720)
local txd = CreateRuntimeTxd('my_tv')
CreateRuntimeTextureFromDuiHandle(txd, 'screen', GetDuiHandle(dui))
-- every frame, one triangle of two (corners counter-clockwise as the viewer sees them):
DrawSpritePoly(x1, y1, z1, x2, y2, z2, x3, y3, z3, 255, 255, 255, 255, 'my_tv', 'screen', u1, v1, 1.0, u2, v2, 1.0, u3, v3, 1.0)
```

| Native | What it does |
| --- | --- |
| `CreateDui(url, width, height)` | Opens a page: `https://`, `http://`, or a file of this resource as `nui://<resource>/file` or `https://cfx-nui-<resource>/file`. 1 to 2048 pixels a side. Returns 0 if it can't open; the log says why. |
| `DestroyDui(dui)` | Closes it. Its textures draw nothing afterwards. |
| `IsDuiAvailable(dui)` | The page finished loading. |
| `SetDuiUrl(dui, url)` | Opens another address in its place. Its textures follow. |
| `SendDuiMessage(dui, jsonText)` | A `message` event on the page's `window`. Waits until the page loaded. |
| `SendDuiMouseMove(dui, x, y)`, `SendDuiMouseDown(dui, button)`, `SendDuiMouseUp(dui, button)`, `SendDuiMouseWheel(dui, deltaY, deltaX)` | Mouse input in the page's own pixels; `button` is `'left'`, `'middle'` or `'right'`. The player's cursor doesn't move. |
| `GetDuiHandle(dui)`, `CreateRuntimeTxd(name)`, `CreateRuntimeTextureFromDuiHandle(txd, name, handle)` | Give the page's picture a texture name. Any resource may draw it. |
| `DrawSpritePoly(...)` (also `DrawTexturedPoly`) | The texture on a triangle in the world, this frame. It shows from one side only, as in FiveM. |
| `DrawSprite(dict, name, x, y, width, height, heading, r, g, b, a)` | The texture on the player's screen, this frame. |

Pages from the resource's own files call back with `fetch('https://<resource>/<name>')` and `RegisterNUICallback`, like
any page. All follow the same rules about files, other resources, this computer and the local network. They never
get the keyboard. A page from the web can't use callbacks (unlike FiveM), and runs in the browser's InPrivate mode:
its cookies and storage are gone once such pages close, so the next server doesn't see them.

**Frame budget.** Screens can't take the game's frame rate with them:

- A page nobody drew for a second is hidden: it stops rendering (its scripts run on) and nothing is copied. So
  draw only screens that are near.
- New pictures are copied at most 30 times a second a page and 62 million pixels a second over all pages (one
  full HD page at 30, or two 1280x720 pages at 30). More pages share that evenly. A page that doesn't change costs nothing.
- The overlay draws up to 1.5 million screen pixels of pages at full detail, then in 2x2 blocks, and at most 3
  million samples a repaint, the nearest pages first, on its own thread.
- A resource may open 16 pages in a row, then two a second; until then a page waits and only its newest address counts.
- 8 pages a resource, 16 in all, and at most eight full HD pages' worth of pixels. 64 texture dictionaries and 64
  textures a resource, 256 of each in all.

**Cleanup.** A resource's pages, pictures and textures go when it stops, when the session ends, or when the browser
goes away. A page that fails to load or crashes closes, with a line in the log. A texture dictionary that several
resources made stays until the last of them stops. If the graphics driver restarts, pages open again from their address;
messages sent before that have to be sent again (`IsDuiAvailable` is false until the page is back).

**What differs from FiveM:**

- Pages are drawn by SixM's overlay (`SIXM_OVERLAY=1`), not by the game's renderer. **They show through walls**,
  peds and vehicles, aren't lit by the world, and are fully solid or not there: a page pixel that is less than
  half solid isn't drawn, and `alpha` below 40 hides the page. Hide a screen yourself when something is in the way.
- `AddReplaceTexture` logs that it can't work: there is no way to swap GTA VI's own textures yet. Scripts that put a page on a TV prop
  need `DrawSpritePoly` at the prop's screen instead. `DrawMarker` ignores its texture.
- `DrawSprite` draws in-world pages' textures only.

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

An in-world page takes the same way with a size instead of a window: [`dui.rs`](../../crates/sixm-nui/src/dui.rs) keeps the
pages and textures, [`offscreen.rs`](../../client/src/sixm/nui/offscreen.rs) lets WebView2 draw into a visual that belongs to no
window and captures that visual with `Windows.Graphics.Capture` (never the screen; Windows 10 1903 or later) on a
Direct3D device of its own, [`surface.rs`](../../crates/sixm-nui/src/surface.rs) holds the newest picture and the copy budget, and
the overlay draws it with [`raster.rs`](../../crates/sixm-nui/src/raster.rs), a perspective-correct software rasterizer.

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
  browser loss and shutdown, callback answers, timeouts and limits, loading screens. One test opens a loading screen in Chromium
  and reads its handover data back (`SIXM_CHROMIUM` names the program; `SIXM_REQUIRE_CHROMIUM=1` makes a missing one a failure).
- `cargo test -p revived-server --test session loading_screen`: `deferrals.handover` from a server script to the page's script, at 20%
  packet loss with reordering, for several players and a reused ID.
- `cargo test -p sixm-lua-client --test nui`: real Lua and JavaScript client scripts against a mock browser that
  routes through the same router; the example HUD's script.
- The example pages were loaded in headless Chromium with the same init script, files at
  `https://sixm-nui-<resource>/` and callbacks at `https://<resource>/<name>` (bars, clock, panel, callbacks,
  loading progress).

- In-world pages: addresses, limits, messages, mouse and cleanup, the copy budget and the rasterizer in
  `cargo test -p sixm-nui`; the example screen and JavaScript against the mock browser; and
  [`browser_test.rs`](../../client/src/sixm/nui/browser_test.rs) opens the example screen in the real WebView2, checks its picture,
  a message, a click, the picture rate, hiding, a lost graphics device and closing, and that a page from the web reaches
  neither a local service nor the resource's callbacks. It runs in the `browser` suite of the
  [headless Windows workflow](../../.github/workflows/sixm-windows-headless.yml).

**Not verified in game yet.** To check on a VODKA PC: pages show over the game and are see-through; clicks pass
through while unfocused; `/hud` gives the panel the keyboard and cursor and Done/Esc gives them back (does the
game ignore keys while the page is in front?); alt-tab and minimise hide the pages; the loading screen shows
while joining, with its handover data, takes keys and shows a cursor only when asked, and gives the game its input back;
`GetNuiCursorPosition` follows the mouse; opening the pause menu while a page has focus; and a PC without the WebView2 Runtime. The full
list is in [TESTING.md](TESTING.md#in-game-checks-browser-ui-screenshots-and-crash-reports).
