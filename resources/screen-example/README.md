# Example screen (in-world browser UI)

A web page on a screen that stands in the world, the way FiveM resources use DUI. Original SixM code.

- `/screen` puts it four metres in front of you, or takes it away. `/screensay some text` changes its text.
- F6 (rebindable in F8 > Settings > Server key bindings) presses the button on the page.
- [client.lua](client.lua) opens the page with `CreateDui`, names it with `CreateRuntimeTextureFromDuiHandle` and
  draws it every frame with two `DrawSpritePoly` triangles. It stops drawing beyond 40 m, which also stops the page.
- [html/screen.js](html/screen.js) is an ordinary page: messages in, `fetch` to its resource out.

Start it with `ensure screen-example`. Players need the Microsoft Edge WebView2 Runtime and SixM's overlay
(`SIXM_OVERLAY=1`). The screen shows through walls: see [the guide](../../docs/sixm/nui.md#in-world-pages).
