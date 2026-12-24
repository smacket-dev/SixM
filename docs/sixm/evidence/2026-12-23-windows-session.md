# Windows loopback sessions with SixM 0.0.92-sixm.7

The packaged server and a locally staged bot passed all four session scenarios over IPv4 loopback. Their exact source revisions were unverified. These results cover headless clients on one PC only.

| Test-BotSession.ps1 options | Result |
| --- | --- |
| Default scenario | Four bots, two isolated worlds, rosters, snapshots, chat, five clean departures and a rejoin passed. |
| -TimeoutTest | After guest process loss, the observer saw the departure. Same-name slot reuse, chat and two-way snapshots passed. |
| -RestartTest | Both bots saw the shutdown reason. Same-port restart, observer rejoin, late guest, chat and snapshots passed. |
| -MoveTest | Lua moved Bea from bucket 1 to 0 and back. Ari saw two visits and Cam saw one, all under the same ID. Bea saw live peer updates for Ari, Cam and Ari in order. |

Run from a disposable working directory with the script and binary directories supplied as absolute paths. For new runs use a bot built from the server revision.

```powershell
& $scriptPath -BinDir $bots -ReleaseServerDir $serverDir
& $scriptPath -BinDir $bots -ReleaseServerDir $serverDir -TimeoutTest
& $scriptPath -BinDir $bots -ReleaseServerDir $serverDir -RestartTest
& $scriptPath -BinDir $bots -ReleaseServerDir $serverDir -MoveTest
```

The default scenario also passed without -ReleaseServerDir using the same binaries copied into one folder with the server named revived-server.exe. This checks path compatibility only.

## SHA-256

- sixm-server.exe `DED87709056466EFC2CD89D52E2B6FA2524FC7903ACC3AAC61ED9C300DC69605`
- revived-bot.exe `AF1B450A04BC7BC05B4D52F02BC767F3E956F611DDE11652055D1494F3911270`
