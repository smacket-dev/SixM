# Windows game session with two automated peers

On 2026-12-23 the packaged SixM 0.0.92-sixm.7 client ran under VODKA 0.9.2, game 1.0.2.1, with the matching packaged server on IPv4 loopback, protocol 30. The bot reported 0.0.92. Its source revision is unverified. This used the installed VODKA launcher, independently of the local SixM launcher source changes.

The installed host SHA-256 was `286FD48DE30C2EE1638CFD88CF37002E3E44A0B69317090CFB2F46845283426D`. The client SHA-256 was `CD5FE25ECB363E5D439350700E8F5A158F2D22C3D6419E0A1AE1289B1794B485`. See [server and bot hashes](2026-12-23-windows-session.md).

The server allowed 16 slots and enabled ambient sync. The client enabled puppets, dedicated mode, ambient traffic and pedestrians. The optional overlay and frame hook were off. The existing Series S graphics profile used 1920 by 1080 and DLSS Ultra Performance on an RTX 2070.

## Observations

The first client timed out after ten seconds against the sandboxed server. A Windows bot also received no join in three seconds. Starting the server in the same Windows environment as the game resolved this for the repeated run. Verify a bot join before loading the game.

| Server elapsed seconds | Observed result |
| --- | --- |
| 33.835 | Walking bot joined slot 1 for 300 seconds. |
| 54.423 | Game client joined slot 2. The bot later reported this peer alive with health 200. |
| 185.589 | Second bot joined slot 3 for 90 seconds. |
| 205.635 and 215.615 | Server recorded death and respawn. The client counted one of each. |
| 275.526 and 333.865 | Both bots left cleanly. Client body count fell from two to one to zero. |
| 357.012 and 360.118 | Game left cleanly. Server reported zero players, zero bad datagrams and zero unrelayed events. |

The HUD showed 3/16 players and 3 ms with labels for both bots. At client time 301.28 seconds, 5,740 snapshots had arrived and 3,418 updates had been sent. Four bodies had been created and four removed, with zero bodies or tags remaining. The game window reported 13 FPS during one observation. No baseline comparison was made.

This is a five-minute connection including loading. It does not establish smooth movement, correct visual death animations, sustained performance, the full 30-minute scenario, fresh installation or separate-PC play. The temporary client copy was removed. All 27 save file hashes matched the pre-run backup.

## Performance follow-up

With the client DLL disabled, 32 roughly one-second title samples showed 11 to 14 FPS, median 13, on the same PC and graphics profile. A separate overlapping 40-sample counter run averaged 56% GPU utilization, 6,343 MiB GPU memory and 12 logical cores of game CPU time on a Ryzen 7 2700X. Scene load was uncontrolled and the enabled run had no equivalent counter series. The 13 FPS observation alone cannot establish a SixM regression or identify the bottleneck.

The tested server used protocol 30. These observations do not validate the protocol 31 release candidate even though the package labels overlap.
