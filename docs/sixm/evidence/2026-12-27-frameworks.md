# QBCore and ESX on a SixM server, 2026-12-27

Linux, protocol 33, `revived-server` and one `revived-bot --client-scripts` on the same PC. **No game was involved**: the bot runs
client scripts against a mock world. Not verified in game.

Both frameworks were downloaded from their public repositories into a scratch folder and removed afterwards. None of
their code is in SixM. Changes to them: `game 'gta5'` became `gta6` in their manifests. A stand-in written for the test
answered their `MySQL` calls from memory, and for ESX another took the place of `skinchanger`.

| | `qb-core` 1.3.0 (GPL-3.0) | `es_extended` 1.16.3 (GPL-3.0) with `esx_lib` |
| --- | --- | --- |
| Starts on server and client without script errors | yes | yes |
| Player logs in with starting money | yes | yes |
| Money, job and metadata changes reach the client | yes | yes |
| Callbacks with functions, server to client and back | yes | yes |
| Items and usable items | yes | yes |
| Player saved when they leave | yes | yes |

Not tried: a real database (`oxmysql`), `esx_multicharacter` past its schema change, and any resource built on top of
these cores. What they lack in SixM: [Running a FiveM resource](../scripting.md#running-a-fivem-resource).
