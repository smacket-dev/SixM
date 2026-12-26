# LarpMoreBetter automatic recovery on Windows

On 2026-12-26 an isolated LarpMoreBetter 0.8.1 session (game 1.0.2.1)
ran the optimized protocol 32 client from PR #18 at a2e9a0b combined
with main 2bf33e4. The server and bots ran on loopback. Each restart
kept the same server identity, address and port. The game stayed open.
Times are seconds from the client log.

| Event | Observation |
| --- | --- |
| Initial join | Player 1 received both bots' chat and recorded both leaves. |
| Graceful stop at 76.163 | The client reported shutdown. Both example scripts stopped and started again by 79.018. Snapshots increased from 1,525 to 1,625 over five seconds. |
| Abrupt server loss | Snapshots stalled at 1,758. At 101.916 the client reported ten seconds of silence. It retried at 110.754, restarted both scripts and reached 1,851 snapshots by 115.382. A late bot saw one player and its chat reached the game client. |
| Graceful stop at 167.797 | A bot claimed slot 1 before the client rejoined. The client reported slot 2 and 2,979 snapshots at 180.529. A third participant reported exactly the bot in slot 1 and the game client in slot 2. Its chat arrived once. |

The first four server logs recorded the same game client identity. The first
three joins used slot 1 and the last used slot 2. Identifiers and paths
are omitted.

This covers recovery at player selection. No local player state was sent
during these checks. The mapped title check at LOCK_ENTER disabled
dedicated bodies. Script starts alone do not confirm browser rendering.
Mid-drive recovery, scene cleanup and a second PC remain open.

## Live scripts and scheduled restart

With the same game process connected, a small Lua resource used
`shared_script` to define a function returning three times its input plus
one. A client thread waited 1.5 seconds and sent the result for 7 (22)
via `TriggerServerEvent`. The server checked for 22 and applied the same
function, targeting the reply to the sender. At 246.360 the client
received 67. Only that value triggered an acknowledgement, which the
server logged for peer 1.

In the next run the server used a second resource's Lua export
`exports.mathcheck.answer(value)` for the calculation. The game logged
67 at 314.407. Running `restart probe` from the server console stopped
and started the client resource at 320.061. It received 67 again at
322.407. Server acknowledgements arrived once per run at server times
36.288 and 44.294.

With `--supervise`, issuing `restart_server 8s local-check` produced a
chat warning in the game client log at 329.057. The session closed at
337.141. The server exited with code 3 and the supervisor started a
replacement. The warning's appearance on screen was not checked.

## Recovery in the world and browser UI

The game reached the world during the retry delay. Two bots took the
first slots. The client rejoined as player 3, received the Lua reply at
372.699 and sent 1,172 states by 441.132. The server recorded the
acknowledgement from peer 3. The HUD was visible in the lower left over
the game scene. It showed HP 0, armour 0 and 00:00. Three Lua samples
two seconds apart reported a valid ped, health 0 of 100, armour 0 and
clock 00:00. The display matched those samples. Accuracy against game
state is unresolved. Both browser resources requested an undeclared
favicon and the file checks refused it. Loading page visibility and
interactive focus remain open.

A second scheduled restart began with a warning at 434.249 while the
game was in the world. At 450.787 the Lua reply returned. At 451.154
the same game was back as player 1 with 1,226 states sent and 6,379
snapshots received. The status file showed no old ghosts. The server
logged the acknowledgement from peer 1.

The performance display showed about 15 source frames per second and
30 with frame generation, with 6.1 of 6.1 GB VRAM in use. This was
one sample during concurrent Windows testing. The client exceeded its
tick budget during startup and recovery. No isolated benchmark was run.

## Two nearby bots over UDP

Both bots circled the player's location for 55 seconds. One used
`--latency-ms 90 --jitter-ms 60 --loss 0.2 --seed 32`. At 30 seconds
that bot recorded 226 simulated drops, 411 snapshots and a worst
snapshot gap of 232 ms. The baseline recorded no simulated drops, 600
snapshots and a 53 ms worst gap. These timings are bot observations.
The game client logged the impaired peer as interpolated in all 11
five-second samples. This does not measure visual smoothness.

The baseline bot's death and respawn reached the game at 496.285 and
504.268. Both peers left by 539.184 and the client status listed zero
ghosts. The last five-second sample before normal exit showed 2,828
states sent and 8,284 snapshots. The server received the client's Bye.
No game files, screenshots or raw logs are included.
