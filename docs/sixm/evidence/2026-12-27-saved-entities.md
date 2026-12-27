# Saved entities and entity scope under load

2026-12-27, Linux, 4 shared cores, release build, bots over loopback, no game.

```sh
cargo build --release -p revived-server -p revived-bot
python3 bot/soak/saved_entities.py
```

Two servers run at the same time, one with `scoped_sync` and one without. Each has 32 bots at 5% loss with jitter, and a script with 200
[saved cars](../saved-entities.md) of which 5 jump to another place on a 6 km road and change their state every 50 ms. That is far more coming and going than in
play. Each server is killed twice (`SIGKILL`) while busy, then
stopped in order, and started again every time with bots joining.

| | `scoped_sync` on | `scoped_sync` off |
| --- | --- | --- |
| Cars missing, doubled or with torn state, in 4 starts | 0 | 0 |
| Newest changes lost at the two kills | 53 and 17 | 15 and 23 |
| Lost at the orderly stop | 0 | 0 |
| Server output, last seconds before each stop | 499 to 528 kB/s | 798 to 840 kB/s |
| Of it entities | 236 to 252 kB/s | 384 to 401 kB/s |
| Of it events, state bags among them | 143 to 160 kB/s | 204 to 230 kB/s |
| Mean tick | 1.5 to 1.7 ms | 1.8 to 2.0 ms |

- The changes lost at a kill are those since the last round of saving, which comes every 10 seconds.
- Output and tick time after each restart are the same as before the first kill.

This is a short run, about a minute. It doesn't show long-term growth, a real network, or how the game shows cars that come and go.
