# Example loading screen (browser UI)

An original loading screen shown while a player joins: a download progress bar fed by FiveM-style
`loadProgress` messages, rotating tips, and a message from the resource's own client script.

- `loadscreen 'html/index.html'` and `loadscreen_manual_shutdown 'yes'` in [fxmanifest.lua](fxmanifest.lua).
- [client.lua](client.lua) sends `SendLoadingScreenMessage(json.encode({ eventName = 'scriptsStarted' }))` and
  closes the screen with `ShutdownLoadingScreenNui()` two seconds after the page loads. On SixM,
  `SixMIsLoadingScreenReady()` returns false while loading, true when ready and nil when the page is gone.
- Without `loadscreen_manual_shutdown`, the screen closes by itself once every resource has started.
  SixM closes any loading screen after five minutes, so nobody is left on it.

Start it with `ensure loading-example`. SixM shows one loading screen: the first started resource that has one.
