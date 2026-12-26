# First GTA VI session with a sixm.7 test build, 2026-12-23

One Windows PC (RTX 2070), VODKA 0.9.1 (`sha-b9df5fb8`), game 1.0.2.1, loopback server with 32 slots.
Client, server and launcher from commit 36cded1, bots from 26976b8, all protocol 30. The game was watched on
screen. [A later session the same day](2026-12-23-vodka-loopback.md) used VODKA 0.9.2.

## Crash at start with the browser UI

The game stopped during its system start in both launches with the browser UI on, about 10 seconds after the client
loaded: exception 0x80000003 after `XMemVirtualAlloc: failed size=193986560`. The one launch with `SIXM_NUI=0`
reached the world, and so did the game without SixM. The likely cause is WebView2 starting while the game reserves
its memory. The client now starts the browser only once the game runs. **That fix hasn't been seen in game yet.**

## Seen in game

All with `SIXM_NUI=0` and the overlay off.

| Check | Result |
| --- | --- |
| Launcher finds VODKA, lists the server, JOIN installs the client and starts VODKA | Works |
| Host check | `runs on vodka`, game 1.0.2.1, on the client and the server |
| A client script prints a `setr` value on its first line | Works |
| Spawn, walk, player bar (host, 3/32, ping) | Works. The bar goes away when nobody else is on the server |
| F8 menu and its Players page | Open and close. VODKA's own FPS display covers the menu's header |
| Bots as bodies | Both stand under their name tags in the local player's model and clothes, with idle movement, blips on the minimap and the right distances |
| Bots that leave and return | Bodies, tags and blips go and come back without duplicates |

The client counted 8 bodies made and 6 removed for the 2 shown, with no body errors. The bots sent the local
player's model or none, so another player's own model and clothes weren't tested. Their path led through walls and
fences, so walking on uneven ground wasn't judged either.

The game showed about 30 FPS (14 to 16 without frame generation), with and without SixM. This isn't a controlled
comparison.

## Not tested

Browser UI, loading page, weapons, health, armor, server-made vehicles and peds, player control, the text box, a
clean leave and larger crowds. No second PC took part.
