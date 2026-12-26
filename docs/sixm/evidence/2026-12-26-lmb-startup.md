# LarpMoreBetter startup with browser resources, 2026-12-26

The Windows GNU x64 build combined main at `88032af` with `df2334c` from PR #18.
Client SHA-256 was `170DAA0BE78C976B74458B82572AFCA6E9C70BE74BAB41D6A964E163694F1614`.
Both runs used an isolated LarpMoreBetter 0.8.1 copy with game build 1.0.2.1,
the same local protocol 31 server, ambient sync and browser UI enabled.
The launcher started the host with its native play option. The server ran
`loading-example` and `hud-example`.

| Marker overlay | Last snapshot count | States sent | Client scripts started after |
| --- | ---: | ---: | ---: |
| On | 5,319 | 0 | 2.151 s |
| Off | 4,368 | 0 | 0.083 s |

Both games stayed at the Player prompt. Neither reported world entry or
browser startup. A VODKA-profile bot joined the second session at client
time 199.703 s and left at 214.703 s. Both game clients left cleanly.
Both disabled dedicated bodies at the mapped title check for `LOCK_ENTER`.

The [Windows WebView2 run](2026-12-26-webview.md) verified browser behavior
with simulated player entry. The [previous game session](2026-12-24-lmb.md)
used another build with the browser disabled. Neither comparison isolates
the cause of the stalled entry. Repeat with a player at the controls to
verify the loading page, HUD, focus and return of input in game. These
runs do not count as a v0.1 in-game acceptance pass.
