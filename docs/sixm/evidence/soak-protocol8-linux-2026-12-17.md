# Protocol-8 Linux loopback soak — 2026-12-17

The server and bot were built from `62a6548774ffab00090a5bd00a03107105048abc`
(tree `c67bc164b72ccd20fb5c2b2be6c0a570315fcca0`). All 171 scoped build
inputs were checked against their Git blob hashes. The locked offline Linux
development build completed successfully; the matching binaries were staged
in the relative location expected by the soak harness. These were not release
binaries.

```sh
CARGO_PROFILE_DEV_DEBUG=0 cargo +stable build --locked --offline -j 2 \
  -p revived-server -p revived-bot
python3 bot/soak/soak.py --loopback-source --minutes 30 --bots 16 \
  --port 40521 --seed 1 --churn 3 --bad-links 0.4 --out "$scratch"
```

The owned scratch output directory contained this `sixm-server.toml`:

```toml
bind = "127.0.0.1"
max_players = 16
lobby = "local"
directory = ""
assets = false
http_handlers = false
health_port = 0
dashboard_port = 0
resources = ""
record = ""
```

The server confirmed protocol 8 on IPv4 loopback. The unmodified harness used
its normal seeded churn and simulated link impairment. The completed foreground
run started at 07:57:28 UTC and ended at 08:27:33 UTC (30 minutes 5 seconds
wall time); the server logged `stopped` at 1801.408 seconds. The harness
exited 0 with **zero reported problems**. It does not print a separate numeric
server exit status. An earlier launch interrupted by command teardown is
not counted.

| Metric | Observed |
| --- | ---: |
| Server joins | 432 |
| Same-identity restarts | 224 |
| Timeouts | 103 |
| Normal Bye departures | 89 |
| Full refusals | 691 |
| Regular bot runs | 1055 |
| Extra joiner attempts | 72 |
| Bot exits: harness-killed / code 3 / code 0 | 347 / 691 / 89 |
| Worst reported state age | 10038 ms |

State age is server-received state age, not network latency. The aggregate
harness summary SHA-256 was
`443580c0e6682d64d9b8f820c3212a7ad6dfb1698a8d58f6871e8ea06364de79`.

This is Linux headless loopback evidence only. It does not establish supported
capacity, remote networking, a Windows or native gameplay session, the
one-PC Part A exit test, or release acceptance. No gate or score changes.
