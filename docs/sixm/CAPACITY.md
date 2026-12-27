# SixM capacity measurements

These are the baselines from the [roadmap's measurement plan](ROADMAP.md): clustered and
dispersed players, with and without scoped sync, packet loss, latency and jitter, reliable
resends, and eight-hour runs.
The player limit is 128 since protocol 30 (48 since protocol 22, 16 before), backed by the
[2026-12-23 bot soak at 128](#2026-12-23-bot-soak-at-128). The [release archives](#2026-12-27-release-archives-under-load)
ran 64 bots, and 32 with entity and resource churn, on Windows and Linux. Before raising `max_players`, see
[what uplink each size needs](#what-uplink-each-size-needs). These numbers do not establish capacity
for real players, who run the game, send varied states and use real networks.

## How to repeat

```powershell
cargo run --release -p revived-server --example scale
cargo build --release -p revived-server -p revived-bot
.\tools\sixm\Measure-BotScale.ps1
```

Both accept 2 to 128 clients (`--clients 2,4` and `-Clients 2,4`) and a scoped mode
(`--scoped` and `-Scoped`), plus the layouts and loss described below. Only the simulation
takes `--latency-ms`, `--jitter-ms`, `--chat S` (a reliable chat line from every client every
S seconds) and `--long-minutes M --window-minutes W` (one row per window of a long run). A server with `perf_every = N` in its configuration logs one
`perf:` line every N seconds: ticks, tick time (mean, p99 and max), late ticks and UDP
payload traffic in each direction. The appended `window p50` and `p95` values and the existing
`p99` use nearest-rank tick work in microseconds from that report window only. A zero-tick
report has no percentile samples (its numeric fields are zero). These are not pooled across
windows; the bot table's p99 is the maximum of the individual window p99 values.
Reporting selects the same exact ranks in place instead of sorting the whole
window. It still retains one sample per tick, with no change to cadence or
output fields; no field performance gain has been measured.

- **Encoded simulation** ([scale.rs](../../server/examples/scale.rs)). One process, no sockets,
  simulated time. Every packet is encoded and decoded and its size counted. Only
  `Server::tick` and `Server::handle` are timed; "server busy" adds encoding what the server
  sends, as a share of one core. Recovery is in simulated time; without `--latency-ms` it
  shows the server's turnaround only. Live heap comes from a counting allocator in the example
  and covers the server and every simulated client; resident memory is read on Linux only.
  A reliable event rides in every packet on its link until a packet carrying it is acked:
  "reliable first" counts each event's bytes the first time its link sends it, and "reliable
  resent" counts every later copy, whether or not the earlier one was lost.
- **Real UDP** ([Measure-BotScale.ps1](../../tools/sixm/Measure-BotScale.ps1)). One server
  process and N bot processes on loopback. Tick time includes sending the tick's datagrams.
  The 10 s steady window is reported in 1 s lines. The last bot goes silent for 3 s and
  returns from a new port under the same name. The two recovery columns measure from its
  return to its Welcome and to its first snapshot of every other player.

In the first baseline all clients walk within 20 m of each other, so every player is in
range of every other one.
That is the worst case for relay traffic. With every client in range, `scoped_sync` changes nothing.

## In-process 16/32 comparison

`cargo run --locked --release -p revived-server --example scale -- --simulate-32`
runs a fixed comparison: 16, 32 and 48 simulated clients in one unscoped
cluster, then the same with dispersed scoped sync (48 since protocol 22; the
tables below were taken at 16 and 32 on protocol 8). It takes no other
arguments and opens no sockets. Each row uses the ordinary encoded link lifecycle,
distinct synthetic identities and 24-byte names, and checks every expected peer.
It checks the full initial and replacement Welcome, including the actual encoded
datagram sizes and each exact name and ID; since protocol 22 the roster is the
Welcome's list plus the session's first reliable Joins, and the row checks both. Replacing the same identity requires
a new session, the same slot, no extra connected player and drained queues.

Each steady window is 30 simulated seconds (600 ticks at 20 Hz) after convergence.
Receive gaps include the start-to-first and last-to-end intervals; outage and
takeover probes happen separately afterward and use simulated milliseconds.
Queue counts are sampled once per measured tick. Datagram maxima cover encoded
warm-up and steady traffic or the whole row including recovery, as labeled. Byte
counts are encoded datagram payloads, not physical network measurements. This is
not a real-client, real-UDP, native, or supported 32-player capacity result.

### Why this did not extend past 45 before protocol 22

Protocol 8 sent the initial roster in one `Welcome`. With 24-byte names a
bare packet uses 31 fixed bytes plus 26 per existing peer; 45 peers alone
need 1,201 bytes, exceeding the 1,200-byte budget before reliable events.
The current client treats `Welcome` as joined and initializes names from its
roster. Existing reliable `Join` updates can describe later changes, but do
not provide a complete-initial-roster signal. Shorter names or omitting peers
would not establish the required scenario. Protocol 22 is that bootstrap
change: the Welcome lists peers within a 900-byte roster budget, says how many
more there are, and the rest arrive as the session's first reliable Joins, so
the client knows when its roster is complete. Protocol 30 took
the limit from 48 to 128 ([what changed](#2026-12-23-bot-soak-at-128)).

## Impaired 16/32 in-process pair

`cargo run --locked --release -p revived-server --example scale -- --simulate-32-impaired`
uses two fixed clustered rows, 16 and 32 clients. After clean authenticated convergence
and fullest-roster checks, it applies seed 1, 5% simulated random loss in each direction,
and 30 ms one-way simulated delay plus 0–120 ms jitter. Each 30-second steady window
uses ordinary movement and a staggered chat from each sender every five simulated
seconds. Clean convergence takes at least two simulated seconds and must finish
within 20. A transport inversion is an arrival older than a prior delivered datagram
on the same endpoint and direction; the run requires actual drops and inversions in
both directions, not just impairment settings.

Each tag must reach exactly its expected non-sender recipients once. A five simulated
second drain retains the impairment and sends no new tags, and is outside the steady
traffic, queue and receive-gap metrics. The later three-second interruption and
separate same-slot takeover after a two-second pause use their own recovery clocks and
require fresh observations from every expected peer in both directions within ten
simulated seconds each. The fixture checks that the old endpoint has no queued frames
when replacement starts. Delayed frames are address-bound in this mode; the fixture
does not supply a stale old-endpoint datagram after takeover.
These ordinary encoded fixtures open no sockets, exercise no combat or native client,
and do not change the production 16-player limit. This is one fixed synthetic profile,
not a supported capacity or latency claim.

## Local queue pressure

With the existing `perf_every = N` (seconds, default `0` off), the server prints a
separate `perf queues:` line after the unchanged tick and traffic report. It samples
once per server tick, after the relay and script pump:

- **Reliable** counts connection events not yet acknowledged, both waiting and in
  flight. The protocol's in-flight window is eight; this count is not that window
  and may be higher.
- **Replay** counts entries still staged in the player's replay backlog, including
  join/world data and updates waiting behind them. An entry transferred to the
  connection is removed from replay first, so it is counted in only one of these
  queues. Other producer queues, such as pending asset deliveries outside the
  connection, are not counted.
- **Admissions waiting** counts joins in the waiting-for-a-slot stage across all
  worlds, subject to the existing global `queue_size`. It excludes identity proof
  and active script deferrals.

`total` counts entries across the root and routed worlds, and `max-one` is the
largest per-player count. Every pair is latest sampled tick / independent peak
since the previous report; peaks need not occur on the same tick. An unsampled
window has no queue line. These are sampled counts, not deduplicated logical
events across recipients, hard capacity limits, time waiting, network latency,
or memory usage. No player identifiers or additional network metrics are exposed.

## Snapshot datagram budget (encoded simulation)

```sh
cargo run --locked --release -p revived-server --example scale -- --clients 8 --seconds 10 --layout groups --seed 1 --loss 0.05 --snapshot-budget
```

Repeat with `--scoped` appended to compare the same seeded workload. Each
measurement row (or long-run window) also reports raw server-send packet and
byte counts. Snapshot datagrams include empty snapshots, protocol headers and
any piggybacked events. The other category is the rest of server output, not
reliable events alone. The two categories sum to the existing attempted encoded
UDP payload traffic before simulated drops; they exclude IP/UDP overhead. The
ordinary tick timing and server busy metrics retain their existing definitions.
These are not compression savings, real UDP measurements or a capacity claim.

## 2026-12-14 baseline

Build: 49f828a plus the measurement changes, release profile. Windows 11, Intel Core Ultra 9
275HX (24 logical processors), every process on the same PC. 20 Hz ticks (50 ms budget).

**Encoded simulation**, 30 s per row:

| Clients | Tick mean (µs) | Tick p99 (µs) | Tick max (µs) | Server out (B/s) | Out (pkt/s) | Server in (B/s) | Down per client (B/s) | Outage recovery | Restart recovery |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 2 | 0.5 | 0.9 | 3.1 | 3,474 | 42 | 3,296 | 1,737 | 50 ms | 50 ms |
| 4 | 1.0 | 1.6 | 4.2 | 15,909 | 84 | 6,592 | 3,977 | 50 ms | 50 ms |
| 8 | 3.0 | 4.8 | 8.0 | 67,658 | 168 | 13,184 | 8,457 | 50 ms | 50 ms |
| 16 | 23.3 | 34.9 | 5,440 | 297,244 | 977 | 26,368 | 18,578 | 50 ms | 50 ms |

The 16-client maximum is a single outlier. The scoped run had a maximum of 106.5 µs and the same traffic.

**Real UDP over loopback**, steady window 4–14 s:

| Clients | Ticks/s | Tick mean (µs) | Worst p99 (µs) | Tick max (µs) | Late ticks | Server out (B/s) | Out (pkt/s) | Server in (B/s) | Rejoin handshake | Restart to full view |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 2 | 20 | 44 | 86 | 86 | 0 | 3,469 | 42 | 3,221 | 4 ms | 37 ms |
| 4 | 20 | 49 | 163 | 163 | 0 | 15,894 | 84 | 6,462 | 3 ms | 17 ms |
| 8 | 20 | 65 | 126 | 126 | 0 | 67,611 | 168 | 12,889 | 4 ms | 41 ms |
| 16 | 20 | 226 | 315 | 315 | 0 | 296,984 | 975 | 26,042 | 4 ms | 24 ms |

## Findings

- **CPU is not the limit at 16.** The worst tick used 315 µs of the 50 ms budget (0.6%),
  with no late ticks. Most of it is sending datagrams: the server logic alone took 23 µs.
- **Bandwidth grows with the square of the player count.** Every client receives every other
  client's state 20 times a second, about 60 bytes per state. At 16 clients the server sends
  297 KB/s (about 2.4 Mbit/s plus IP and UDP headers), and each client receives 18.6 KB/s.
  Upload, not CPU, is what limits a home-hosted server first.
- **Packets per client step up at 8 and 15 other players.** Snapshots carry at most seven
  players, so 16 clients get three snapshot datagrams per tick each.
- **The simulation predicts the real traffic within 1%**, so it can size larger counts before
  bots run. Doubling to 32 clients in range would mean about 4.1 times the traffic
  (32 × 31 against 16 × 15), about 1.2 MB/s. That is an extrapolation and was not measured.
- **Recovery is bounded by the tick.** A client that returns after 3 s of silence sees
  everyone again within one or two ticks, and a restarted client within 50 ms on loopback.
  Real networks add their round trip.

## 2026-12-14 dispersed layouts and loss

Same PC and profile. The scale example gained `--layout clustered|dispersed|groups`, `--loss`
and `--seed`, and the script gained `-Layout` and `-Loss`. `dispersed` puts every client 2 km
from the next, beyond the 1 km focus radius of [scoped sync](scoped-sync.md). `groups` puts
clients in fours 2 km apart. Loss drops packets at random in both directions. The new worst
snapshot gap column is the longest any client waited for a snapshot of any other: in the
simulation over the whole window, and for bots over each bot's 5–10 s status period.

**Encoded simulation**, 16 clients, 30 s, seed 1 (all counts: run the example):

| Layout | Scoped | Loss | Server out (B/s) | Out (pkt/s) | Down per client (B/s) | Worst snapshot gap | Outage recovery | Restart recovery |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| clustered | no | 0% | 297,244 | 977 | 18,578 | 50 ms | 50 ms | 50 ms |
| dispersed | no | 0% | 297,244 | 977 | 18,578 | 50 ms | 50 ms | 50 ms |
| dispersed | yes | 0% | 81,715 | 497 | 5,107 | 200 ms | 200 ms | 50 ms |
| groups | yes | 0% | 122,035 | 497 | 7,627 | 200 ms | 200 ms | 50 ms |
| clustered | no | 5% | 297,213 | 976 | 18,576 | 200 ms | 100 ms | 100 ms |
| dispersed | yes | 5% | 81,688 | 496 | 5,105 | 600 ms | 400 ms | 50 ms |
| clustered | no | 20% | 297,123 | 973 | 18,570 | 350 ms | 150 ms | 100 ms |
| dispersed | yes | 20% | 79,577 | 424 | 4,974 | 1,200 ms | 600 ms | 750 ms |

Scoped dispersed sessions at 2, 4 and 8 clients sent 1,794, 5,829 and 20,618 B/s, against
3,474, 15,909 and 67,658 unscoped. With seed 7 at 20% loss the 16-client gap was also 1,200 ms.

**Real UDP over loopback**, after the scheduling fix below:

| Layout | Scoped | Bot loss | Clients | Server out (B/s) | Out (pkt/s) | Worst tick (µs) | Worst snapshot gap | Restart to full view |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| clustered | no | 0% | 2 / 4 / 8 / 16 | 3,470 / 15,897 / 67,599 / 297,063 | 42 / 84 / 168 / 976 | 362 | 52 ms | 4–50 ms |
| dispersed | yes | 0% | 2 / 4 / 8 / 16 | 1,791 / 5,821 / 20,596 / 78,604 | 42 / 84 / 168 / 391 | 224 | 202–218 ms | 38–69 ms |
| groups | yes | 0% | 2 / 4 / 8 / 16 | 3,470 / 15,892 / 40,734 / 121,509 | 42 / 84 / 168 / 481 | 838 | 52 ms at 2–4, 202 ms at 8–16 | 24–52 ms |
| dispersed | yes | 5% | 2 / 4 / 8 / 16 | 1,774 / 5,807 / 20,573 / 79,447 | 42 / 84 / 167 / 420 | 270 | 201 / 403 / 601 / 799 ms | 21–520 ms |

No run had a late tick. The 520 ms restart at 4 clients with loss is a lost Hello, which the
client resends every 500 ms.

### Scheduling fix

Before the fix, real dispersed runs sent 12% less than the simulation, and the bots' worst gap
was 251 ms at every count. Real ticks start up to a few milliseconds late. A distant peer sent
on a late tick was not yet due on the tick 200 ms later, so it waited another tick, 250 ms in
all. That equals the client's default extrapolation limit, so a distant player could freeze
on any delay. The server now treats a distant peer as due half a tick early
([scope.rs](../../server/src/scope.rs)), with a test that uses late ticks. The worst real gap
dropped to 202–218 ms and the traffic agrees with the simulation again.

## 2026-12-14 latency, jitter, reliable resends and long runs

Encoded simulation only. Build: 1a51f67 (after the scheduling fix) plus the simulation
changes, release profile, Rust 1.97.0. Cloud Linux container, Intel Xeon at 2.30 GHz (4 shared
vCPUs), so tick times are not comparable with the Windows tables above. The traffic columns
are: without latency, jitter or chat, every layout and loss setting reproduces the tables above
to the byte. 16 clients, seed 1, 120 s per row.

**Latency and jitter**, no loss, no chat:

| Layout | Scoped | One-way delay | Server out (B/s) | Worst snapshot gap | Outage recovery | Restart recovery |
| --- | --- | --- | --- | --- | --- | --- |
| clustered | no | none | 297,244 | 50 ms | 50 ms | 50 ms |
| clustered | no | 30 ms | 297,271 | 50 ms | 100 ms | 150 ms |
| clustered | no | 30 ms + 0–20 ms | 297,271 | 50 ms | 100 ms | 200 ms |
| clustered | no | 60 ms + 0–40 ms | 297,327 | 50 ms | 150 ms | 250 ms |
| dispersed | yes | none | 81,715 | 200 ms | 200 ms | 50 ms |
| dispersed | yes | 30 ms + 0–20 ms | 81,743 | 200 ms | 200 ms | 250 ms |
| dispersed | yes | 60 ms + 0–40 ms | 81,781 | 200 ms | 200 ms | 300 ms |

**Loss with reliable traffic**: 30 ms plus 0–20 ms each way, and a chat line from every
client every 5 s:

| Layout | Scoped | Loss | Server out (B/s) | Out (pkt/s) | Worst snapshot gap | Reliable first (B/s) | Reliable resent (B/s) | Resent share | Chats delivered |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| clustered | no | 0% | 311,776 | 1,030 | 50 ms | 1,768 | 11,716 | 87% | 5,760 of 5,760 |
| clustered | no | 1% | 311,843 | 1,030 | 150 ms | 1,768 | 11,786 | 87% | 5,760 of 5,760 |
| clustered | no | 5% | 312,103 | 1,029 | 250 ms | 1,768 | 12,072 | 87% | 5,760 of 5,760 |
| clustered | no | 10% | 312,450 | 1,029 | 250 ms | 1,768 | 12,431 | 88% | 5,760 of 5,760 |
| clustered | no | 20% | 313,257 | 1,027 | 400 ms | 1,768 | 13,275 | 88% | 5,760 of 5,760 |
| dispersed | yes | 0% | 91,203 | 550 | 200 ms | 1,768 | 6,746 | 79% | 5,760 of 5,760 |
| dispersed | yes | 5% | 88,436 | 474 | 800 ms | 1,768 | 6,187 | 78% | 5,760 of 5,760 |
| dispersed | yes | 20% | 89,162 | 472 | 1,200 ms | 1,768 | 6,986 | 80% | 5,760 of 5,760 |

With the same chat and no latency, clustered runs resent 4,974 B/s at 0% loss and 5,260 B/s
at 5%. With 4 clients, 30 ms plus 0–20 ms, resends went from 276 B/s at 0% loss to 297 B/s
at 10%. The dispersed packet rate fell from 550 to 472–474 per second under loss; the cause was not
traced.

**Eight-hour runs**: 16 clients, 5% loss, 30 ms plus 0–20 ms, chat every 5 s, one window
per simulated hour (selected hours):

| Layout | Hour | Tick mean (µs) | Tick p99 (µs) | Server busy | Server out (B/s) | Resent (B/s) | Worst snapshot gap | Live heap (MB) | Resident (MB) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| clustered | 1 | 16.0 | 36.0 | 0.049% | 312,731 | 12,622 | 300 ms | 1.45 | 4.3 |
| clustered | 4 | 16.5 | 39.1 | 0.051% | 313,242 | 13,074 | 250 ms | 1.45 | 4.8 |
| clustered | 8 | 17.1 | 44.9 | 0.052% | 313,236 | 13,067 | 250 ms | 1.45 | 4.8 |
| dispersed, scoped | 1 | 10.3 | 31.3 | 0.031% | 88,783 | 6,463 | 1,200 ms | 1.43 | 4.2 |
| dispersed, scoped | 4 | 10.0 | 29.8 | 0.030% | 89,075 | 6,697 | 1,000 ms | 1.43 | 4.4 |
| dispersed, scoped | 8 | 9.9 | 29.1 | 0.030% | 89,072 | 6,692 | 1,000 ms | 1.43 | 4.4 |

In the other hours, traffic, heap and resident memory stayed within 1% of these rows except
that resident memory rose by 0.2–0.5 MB in the first two hours and then held. Clustered gaps
were 250–300 ms and dispersed gaps 1.0–1.2 s. Tick maxima of 0.15–2.9 ms are scheduling noise
on the shared virtual machine. The live heap includes about 0.55 MB of the example's own tick
buffer. Each link carried more than 65,536 reliable events, so reliable sequence numbers
wrapped, and no chat line was lost or stalled.

## Findings

- **CPU is not the limit at 16.** The worst tick used 315 µs of the 50 ms budget (0.6%),
  with no late ticks. Most of it is sending datagrams: the server logic alone took 23 µs.
  Dispersed and lossy runs stayed under 1 ms.
- **Bandwidth grows with the square of the number of players in range.** Every client
  receives every other in-range client's state 20 times a second, about 60 bytes per state.
  At 16 clustered clients the server sends 297 KB/s (about 2.4 Mbit/s plus IP and UDP
  headers), and each client receives 18.6 KB/s. Upload, not CPU, limits a home-hosted server first.
- **Scoped sync cuts traffic by 72% when 16 players are spread out**, 297 KB/s to 79–82 KB/s,
  and by 59% in groups of four. Distant players still cost a quarter of a near one. It saves
  nothing when everyone is together, and empty snapshot heartbeats keep the packet rate at one
  per client per tick below 8 clients.
- **Distant players freeze under loss.** A distant player is sent every 200 ms, so one lost
  snapshot leaves a 400 ms gap, beyond the client's 250 ms extrapolation limit. At 5% loss
  distant gaps reached 400–800 ms; at 20%, 1.2 s. Near players reached 200 ms at 5% and
  350 ms at 20%. With `stream_players` a distant body is released anyway, so the visible effect
  is mostly on the map. Without it, a distant body can pause.
- **Packets per client step up at 8 and 15 other players.** Snapshots carry at most seven
  players, so 16 clustered clients get three snapshot datagrams per tick each.
- **The simulation predicts the real traffic within 1% once ticks are scheduled the same
  way**, so it can size larger counts before bots run. Doubling to 32 clients in range would
  mean about 4.1 times the traffic (32 × 31 against 16 × 15), about 1.2 MB/s. That is an
  extrapolation and was not measured.
- **Recovery is bounded by the tick and the loss.** A client returning after 3 s of silence
  sees everyone again within one or two ticks clustered, or one distant interval (200 ms)
  scoped. Loss adds lost retries: up to 750 ms at 20%. A lost Hello costs 500 ms.
- **Loss adds almost no server traffic.** Reliable events ride on regular packets. A pending
  event gets one extra `Events` datagram per tick until acked, but at 20% loss with chat the
  server sent only 0.5% more bytes than at 0%.
- **Most reliable resends happen without loss.** An event rides in every packet until a
  packet carrying it is acked, so it is copied about once per datagram during a round trip.
  At 16 clustered clients with 30–50 ms delay, 87% of reliable bytes were repeat copies at 0%
  loss; 20% loss raised resent bytes by 13%. Resends were about 4% of the server's output.
- **Latency and jitter move recovery, not steady traffic.** Up to 60 ms plus 0–40 ms each way
  changed server output by under 0.1% and left the worst snapshot gap at one tick near and
  one distant interval far. Restart recovery grew to 250–300 ms because the handshake and the
  first snapshots each take a round trip.
- **Longer runs find longer gaps.** Scoped distant players at 5% loss had a worst gap of
  800 ms in 120 s runs, but 1.0–1.2 s in every hour of the eight-hour run. That strengthens
  the case for sending distant players more often under loss, or extrapolating them longer.
- **Nothing grew over eight hours.** Heap, resident memory, tick time and traffic stayed
  flat in both long runs, and the server's own work was under 0.06% of one core.

## 2026-12-22 snapshot deltas

Protocol 18 sends each player's movement as the change from the last state the receiver acknowledged
([protocol](../protocol.md)). Encoded simulation, main b905db2 against the same commit plus deltas,
release profile, cloud Linux container (4 shared vCPUs), 16 clients, 30 s per row, seed 1. Sizes are
encoded UDP payloads and include reliable events. `--motion circle` is the workload of every table
above: constant speed, on foot, no velocity sent. It flatters deltas. `--motion busy` is meant to be hard on them:
half the clients drive at 30 to 45 m/s, and velocity, turn rate, steering, throttle and height change every tick with
noise. Neither is recorded play.

```sh
cargo run --locked --release -p revived-server --example scale -- --clients 16 --motion busy --latency-ms 30 --jitter-ms 20
```

| Motion | Layout | One-way delay | Loss | Whole states (B/s) | Deltas (B/s) | Saved | Down per client (B/s) | Packets/s | Tick mean (µs) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| circle | clustered | none | 0% | 278,675 | 64,847 | 77% | 17,417 → 4,053 | 337 → 337 | 15 → 63 |
| circle | clustered | 30 ms + 0–20 ms | 0% | 278,694 | 66,214 | 76% | 17,418 → 4,138 | 337 → 337 | 13 → 65 |
| circle | clustered | 30 ms + 0–20 ms | 20% | 278,651 | 65,415 | 77% | 17,416 → 4,088 | 335 → 335 | 13 → 67 |
| circle | clustered | 100 ms + 0–40 ms | 5% | 278,948 | 67,334 | 76% | 17,434 → 4,208 | 340 → 340 | 14 → 79 |
| circle | dispersed, scoped | 30 ms + 0–20 ms | 5% | 77,066 | 24,114 | 69% | 4,817 → 1,507 | 336 → 336 | 10 → 23 |
| circle | groups, scoped | none | 0% | 117,395 | 32,263 | 73% | 7,337 → 2,016 | 337 → 337 | 11 → 33 |
| busy | clustered | none | 0% | 487,159 | 143,221 | 71% | 30,447 → 8,951 | 657 → 337 | 17 → 107 |
| busy | clustered | 30 ms + 0–20 ms | 0% | 487,183 | 151,697 | 69% | 30,449 → 9,481 | 657 → 337 | 25 → 100 |
| busy | clustered | 30 ms + 0–20 ms | 20% | 487,115 | 149,385 | 69% | 30,445 → 9,337 | 654 → 335 | 17 → 94 |
| busy | clustered | 100 ms + 0–40 ms | 5% | 487,510 | 164,030 | 66% | 30,469 → 10,252 | 660 → 340 | 18 → 95 |
| busy | dispersed, scoped | 30 ms + 0–20 ms | 5% | 129,183 | 46,725 | 64% | 8,074 → 2,920 | 416 → 336 | 12 → 35 |
| busy | groups, scoped | none | 0% | 199,395 | 65,900 | 67% | 12,462 → 4,119 | 417 → 337 | 14 → 43 |

- **Server output falls by 64 to 77%**, and drivers no longer need a second datagram per tick.
- **Loss and delay cost little.** An older baseline means larger steps: 200 to 280 ms of round trip added 4 to 15%.
  Nothing is resent. Worst snapshot gaps were the same as with whole states on every circle row, and within 100 ms
  either way on the busy rows, whose random losses differ because they send different numbers of packets.
- **It costs CPU:** 13 to 90 µs more per tick at 16 clients, about 0.25% of one core at most in all. The work grows with the
  number of player pairs, like the traffic.
- Bytes in the older tables above are whole-state figures from earlier protocols.

## 2026-12-22 bot soaks at 32 and 48

Real UDP over loopback with [soak.py](../../bot/soak/soak.py), 30 minutes per row, seed 1, release profile, a cloud
Linux container (4 shared vCPUs, Intel Xeon at 2.3 GHz) running the server and every bot. 20 Hz ticks (50 ms
budget). The server gets `max_players` = the bot count and `perf_every = 10`; tick and traffic figures pool its
180 ten-second perf windows. `--long-names` pads every name to 24 bytes, so at 48 the Welcome roster splits: 464
bot sessions logged "N more players already in follow as Joins", and no bot saw a Join or Leave that doesn't fit its
roster. The usual churn runs throughout: bots crash with no Bye, leave, come back under the same name or a new
one, 40% sit on 5 to 30% loss with 20 to 200 ms delay and jitter, and extra joiners past the limit try every few
seconds. Each row first ran on protocol 16 (whole-state snapshots, this PR before merging main), then again on
protocol 22 (main's [snapshot deltas](#2026-12-22-snapshot-deltas) plus this PR, 48c9be9).

```sh
python3 bot/soak/soak.py --bots 48 --minutes 30 --long-names
```

| Bots | Snapshots | Players (mean) | Tick mean (µs) | Worst window p99 (µs) | Tick max (µs) | Late ticks | Server out (B/s) | Out (pkt/s) | Server in (B/s) | Server CPU | RSS start → end (MB) | Problems |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 32 | whole states | 31.8 | 948 | 4,712 | 9,766 | 0 | 2,042,594 | 2,606 | 75,865 | 4.0% | 6.4 → 7.0 | 0 |
| 48 | whole states | 47.9 | 1,464 | 3,641 | 7,743 | 0 | 4,643,922 | 5,717 | 110,716 | 5.0% | 7.0 → 11.6 | 0 |
| 32 | deltas | 31.8 | 1,375 | 3,925 | 15,769 | 0 | 724,000 | 1,441 | 76,742 | 5.1% | 8.5 → 11.4 | 0 |
| 48 | deltas | 47.8 | 2,806 | 7,599 | 9,338 | 0 | 1,347,100 | 2,243 | 112,272 | 8.2% | 10.5 → 17.3 | 0 |

"Problems" counts panics, send and receive errors, unexpected bot exits, roster errors, refusals other than Full
for extra joiners, and anticheat findings (bots play legitimately; every row had 0). Refusals are all Full: a crashed
bot's slot stays taken until its 10 s timeout, so its replacement is refused until then, as at 16. That timeout is
also every row's worst state age (about 10 s).

- **CPU holds.** The worst tick of any row was 15.8 ms, a third of the 50 ms budget, with no late tick in 36,000
  per row. The 48-bot delta row averaged 2.8 ms a tick, 5.6% of the budget, with 48 bot processes on the same four
  shared cores. Deltas roughly double tick time at 48 (1.5 to 2.8 ms): their work grows with player pairs.
- **Bandwidth is the limit, as at 16.** With deltas a full 48-player server sends about 1.35 MB/s (about 11 Mbit/s
  plus IP and UDP headers), 28 KB/s down per player, and 32 players about 0.72 MB/s. Whole states needed 4.6 and
  2.0 MB/s. Every bot is within range of every other, the worst case; scoped sync and dispersed players cost less.
  A home host needs an uplink of at least 12 Mbit/s for 48 clustered players, 6 Mbit/s for 32.
- **Traffic grows a little slower than the pairs.** From 32 to 48 the pairs grow 2.3 times (48 × 47 against 32 × 31);
  output grew 2.3 times with whole states and 1.9 times with deltas.
- **Memory grows slowly at 48.** Resident memory went from 10.5 to 17.3 MB over the 30 minutes at 48 with deltas
  (7.0 to 11.6 MB with whole states), more than at 32. It is small, but a longer soak should show whether it
  levels off.

Logs and per-window perf lines for all four rows are in the project files under `capacity/soak-2026-12-22/`.
These are bots on one machine over loopback, not players, games or real uplinks.

## 2026-12-22 bulk lane throughput

Protocol 23 moves client script downloads and latent events into the [bulk lane](../protocol.md). Real UDP over
loopback, release profile, one server and two bots per link, several links at a time on a cloud Linux container
(4 shared vCPUs), server ticks at 20 Hz. The measured bot simulates its link in both directions; the delay is one way and random
within the ±. It downloads a client script, gets a latent event with no rate of its own, then sends one, while a small
event goes to the server and back every 200 ms. "Before" is 833d6d9 (protocol 22).

```sh
cargo build --release -p revived-server -p revived-bot
python3 bot/soak/throughput.py
```

| Link: delay, loss | Script download (KiB/s) | Latent to client (KiB/s) | Latent to server (KiB/s) | Small event round trip during the download, mean / worst (ms) |
| --- | --- | --- | --- | --- |
| 0 ± 0 ms, 0% | 19 → 241 | 19 → 238 | 19 → 66 | 481 / 547 → 53 / 82 |
| 30 ± 5 ms, 0% | 9 → 239 | 9 → 237 | 8 → 65 | 989 / 1262 → 109 / 147 |
| 30 ± 5 ms, 1% | 9 → 234 | 9 → 236 | 9 → 65 | 1000 / 1342 → 105 / 140 |
| 30 ± 5 ms, 5% | 9 → 226 | 9 → 226 | 8 → 64 | 1016 / 1305 → 113 / 164 |
| 80 ± 20 ms, 0% | 5 → 234 | 5 → 235 | 5 → 64 | 1613 / 2203 → 210 / 247 |
| 80 ± 20 ms, 2% | 5 → 225 | 5 → 230 | 4 → 65 | 1602 / 2293 → 205 / 268 |
| 80 ± 20 ms, 5% | 4 → 220 | 5 → 213 | 5 → 63 | 1638 / 2358 → 197 / 256 |
| 150 ± 20 ms, 2% | 3 → 221 | 3 → 227 | under 1 → 62 | 2235 / 4025 → 337 / 392 |

Before: 256 KiB each to the client and 128 KiB to the server; after: 2 MiB and 512 KiB. The last "to server" cell of
the old build had not finished when the 200 s limit for the whole run was up.

**Narrow links**, the same `download_rate`. Each direction carries the given rate, headers included, and queues packets for at most
the given time before it drops them:

| Link: delay, loss, rate, queue | Script download (KiB/s) | Latent to client (KiB/s) | Small event round trip, mean / worst (ms) | Worst snapshot gap (ms) |
| --- | --- | --- | --- | --- |
| 30 ± 5 ms, 0%, 1 Mbit/s, 100 ms | 113 | 111 | 136 / 192 | 97 |
| 30 ± 5 ms, 0%, 1 Mbit/s, 30 ms | 72 | 70 | 110 / 157 | 59 |
| 30 ± 5 ms, 0%, 1 Mbit/s, 400 ms | 113 | 111 | 129 / 225 | 124 |
| 30 ± 5 ms, 2%, 1.5 Mbit/s, 50 ms | 133 | 127 | 114 / 137 | 150 |
| 80 ± 20 ms, 0%, 0.5 Mbit/s, 100 ms | 51 | 50 | 235 / 335 | 129 |
| 10 ± 2 ms, 0%, 2 Mbit/s, 20 ms | 94 | 96 | 72 / 111 | 54 |

**`download_rate = 2048`**, 4,000 KiB each way down:

| Link: delay, loss | Script download (KiB/s) | Latent to client (KiB/s) | Worst snapshot gap (ms) |
| --- | --- | --- | --- |
| 0 ± 0 ms, 0% | 1855 | 1909 | 64 |
| 30 ± 5 ms, 0% | 1625 | 1862 | 59 |
| 80 ± 20 ms, 0% | 1198 | 1096 | 80 |
| 80 ± 20 ms, 2% | 706 | 889 | 113 |

- **Ping no longer sets the speed.** The old window of 8 events went out about once per round trip and tick. The new one
  grows until the rate, the line or its queue stops it. To the server, the client's own budget for latent events
  (64 KiB/s) is the limit.
- **Ordinary events don't wait.** During a download their round trip was 0.5 to 2.2 s on average; now it is the link's
  own plus a tick or two.
- **A download leaves room.** On a 1 Mbit/s link with an ordinary or an oversized queue it takes about 90% of the line
  and keeps the queue short. On a queue shorter than a server tick (30 ms or less) it reaches 40 to 60% of the line,
  because the server sends in bursts, one a tick. In a simulation of a 60 ms queue about 15% of its packets were dropped
  (`the_window_fits_itself_to_a_narrow_link`). Spreading a tick's packets out would help there.
- **Many at once.** 16 bots that joined together and each downloaded 2 MiB (30 ± 5 ms) all had it within 9.1 s. The
  server sent 4.1 MB/s with a mean tick of 1.1 to 1.4 ms, a worst tick of 28.7 ms and none late. A home uplink can't
  carry that: each player's window finds its share, and a lower `download_rate` keeps more of the line free.
- **Through a relay**, a player that proved its address gets the full rate with nothing dropped for lack of credit
  (`a_download_through_the_relay_earns_its_credit`). One that joins the relay's port directly, without the proof, stays
  at the relay's 3 bytes for each byte sent, too little for a large script.

These are simulated links, not real ones, and no game client took part.

## 2026-12-23 bot soak at 128

Real UDP over loopback with [soak.py](../../bot/soak/soak.py), protocol 30, release profile, seed 1, on a cloud Linux
container (4 shared vCPUs) running the server and every bot. The usual churn runs throughout: bots crash, leave, come
back and are refused while the server is full, and 40% sit on 5 to 30% loss with 20 to 200 ms delay. One bot hosts
traffic and pedestrians, and others drive, shoot and die. These are bots, not players, games or real uplinks.

```sh
python3 bot/soak/soak.py --bots 128 --minutes 30 --long-names --layout clustered
python3 bot/soak/soak.py --bots 128 --minutes 5 --long-names --layout spread --config 'scoped_sync = true'
```

`clustered` puts everyone in one crowd, the worst case. `spread` puts them in 8 groups, 1.5 km apart.

| Run | Minutes | Players (mean) | Tick mean (ms) | Worst window p99 (ms) | Tick max (ms) | Late ticks | Out, median (MB/s) | Out, peak (MB/s) | Out (pkt/s) | Server CPU | RSS start → end (MB) | Problems |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 16 clustered | 1 | 15.7 | 0.8 | 1.6 | 1.9 | 0 | 0.34 | 0.37 | 567 | 5% | 7.9 → 8.9 | 0 |
| 32 clustered | 1 | 31.8 | 2.0 | 3.5 | 4.3 | 0 | 0.84 | 0.87 | 1,140 | 8% | 9.5 → 11.4 | 0 |
| 48 clustered | 1 | 47.8 | 4.0 | 6.6 | 7.2 | 0 | 1.59 | 1.63 | 1,967 | 12% | 11.8 → 15.2 | 0 |
| 64 clustered | 1 | 64.0 | 6.8 | 11.3 | 16.0 | 0 | 2.61 | 2.70 | 3,108 | 18% | 14.7 → 21.0 | 0 |
| 96 clustered | 1 | 96.0 | 12.1 | 19.2 | 21.5 | 0 | 4.79 | 4.80 | 5,138 | 30% | 24.0 → 32.5 | 0 |
| **128 clustered** | **30** | 127.8 | 17.1 | 29.0 | 49.8 | 0 | 6.64 | 6.95 | 7,278 | 37% | 37.6 → 50.9 | 0 |
| 128 spread, scoped sync | 5 | 127.6 | 9.0 | 14.2 | 20.3 | 0 | 2.85 | 2.90 | 3,688 | 22% | 35.1 → 44.8 | 0 |

- **128 holds, with less room than 48 had.** An average tick took a third of the 50 ms budget. Two of the 36,000 ticks
  came within 1 ms of it (49.8 and 49.2 ms), while the next longest took 42 ms. The server shared four cores with
  128 bot processes, which may explain them. Resources with heavy scripts have less room at this size.
- **What broke above 48.** At 96 and 128 bots joining at once, joins pushed each other out of a 64-place waiting list and never
  finished. Past that, 8 reliable events in flight were too few, so a player's queue grew without end (1,693 after a
  minute at 128), and the server sent 8.6 MB/s. Now up to 32 events are in flight, each rides at most once a tick, and
  far shots are dropped for players who are behind. A player's queue peaked at 470 events over the 30 minutes and did
  not keep growing.
- **Distant players in a crowd update less often.** Each player gets at most `movement_rate` (32 KiB a second) of the others'
  movement: the nearest 12 every tick, the rest in turns. How that looks in game is not checked.
- **Memory** grew by 13 MB over the 30 minutes at 128. A longer run should show whether it levels off.

### What uplink each size needs

With everyone in one place. "Measured" is the busiest 10 seconds of the runs above plus 28 bytes of IP and UDP headers
for each packet. "Ask for" leaves some room, and is what the launcher shows.

| Players | Measured (Mbit/s) | Ask for (Mbit/s) | Per player, down (KB/s) |
| --- | --- | --- | --- |
| 16 | 3.1 | 4 | 24 |
| 32 | 7.2 | 9 | 28 |
| 48 | 13.5 | 16 | 35 |
| 64 | 22.3 | 25 | 44 |
| 96 | 39.6 | 45 | 52 |
| 128 | 57 | 60 | 56 |

Spread over the map with `scoped_sync = true`, 128 bots took 24 Mbit/s. The upload comes on top of voice, script
downloads and assets, which these runs don't have. Most home lines carry 16 to 48 players at best, so host more
on a rented server.

## Not measured yet

Latency, jitter, chat and long runs over real UDP (the bot script covers layouts and loss
only), separate machines, real home uplinks and real players above 16. Do not
recommend 32 or more to hosts from bot numbers alone. Whether distant players should be sent more often under loss, or whether the
client should extrapolate distant players for longer, needs in-game observation first.

## 2026-12-27 release archives under load

The Windows and Linux archives of `0.0.92-sixm.7` (`2c8a9be`, protocol 33), [soak.py](../../bot/soak/soak.py) for 30 minutes
a row, seed 1, in the [hosting proof](TESTING.md#hosting-proof-on-two-machines) workflow
([run](https://github.com/smacket-dev/SixM/actions/runs/52083045545)). Each row had a GitHub machine with
4 logical CPUs to itself, which ran the server and all bots over loopback. The usual churn runs throughout: crashes, leaves,
rejoins, joiners past the limit, and 40% of the bots on links with 5 to 30% loss and 20 to 200 ms delay. In the entity rows a
script keeps 300 vehicles, peds and props alive, replaces 20 a second, moves 150 a second and writes their state. A
second resource with 20 vehicles, timers and handlers restarts every 30 s.

```sh
python3 bot/soak/soak.py --server sixm-server --bot revived-bot --minutes 30 --layout clustered --loopback-source --bots 64
python3 bot/soak/soak.py --server sixm-server --bot revived-bot --minutes 30 --layout clustered --loopback-source --bots 32 --entities 300 --restart-every 30
```

| Load | System, processor | Players (mean) | Tick mean (µs) | p95 median / worst (µs) | p99 median / worst (µs) | Tick max (µs) | Late ticks | Server CPU | Server out (B/s) | Server in (B/s) | Problems |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 64 bots | Windows Server 2025, EPYC 9V74 | 63.9 | 4,923 | 6,005 / 7,919 | 6,707 / 14,089 | 26,313 | 0 | 10.3% | 2,470,830 | 168,299 | 0 |
| 64 bots | Ubuntu 24.04, EPYC 7763 | 63.8 | 6,278 | 7,791 / 8,248 | 8,065 / 8,822 | 12,240 | 0 | 15.6% | 2,540,841 | 170,324 | 0 |
| 32 bots, entities | Windows Server 2025, EPYC 7763 | 31.9 | 2,546 | 3,896 / 4,951 | 4,340 / 13,779 | 55,848 | 0 | 13.4% | 1,396,105 | 86,842 | 0 |
| 32 bots, entities | Ubuntu 24.04, Xeon Platinum 8573C | 31.8 | 2,618 | 3,765 / 4,047 | 4,150 / 5,229 | 8,311 | 0 | 16.7% | 1,414,017 | 86,940 | 0 |

The p95 and p99 of each 10 s window are taken first; the table has the median and the worst of the 180 windows. "Problems" is
counted as in the [soaks at 32 and 48](#2026-12-22-bot-soaks-at-32-and-48). The processors differ, so the rows don't compare
Windows with Linux.

| Load | System | Resident memory, mean of each fifth of the run (MB) | Peak (MB) | Most events waiting, one player: first / last third |
| --- | --- | --- | --- | --- |
| 64 bots | Windows | 21.2, 21.0, 20.6, 19.7, 19.4 | 25.6 | 176 / 178 |
| 64 bots | Linux | 22.0, 21.9, 22.0, 22.0, 21.8 | 22.3 | 194 / 179 |
| 32 bots, entities | Windows | 16.5, 16.9, 16.6, 16.4, 16.2 | 20.6 | 457 / 478 |
| 32 bots, entities | Linux | 19.1, 19.5, 19.4, 19.6, 19.5 | 19.7 | 516 / 486 |

- **No late tick in 36,000 per row**, where late means starting more than 50 ms behind schedule. One tick in the Windows entity
  row took 56 ms, over the 50 ms budget, so the next one started a few milliseconds behind. No more than two ticks in any 10 s
  window of that row took longer than 14 ms. The cause wasn't looked into. The longest tick of the other rows took 26 ms.
- **Memory doesn't keep growing** after the first minutes: the last fifth is within 0.4 MB of the first on Linux and lower than it
  on Windows, through about 32,000 entities made and 58 or 59 resource restarts. The restarting resource used 0.5 MiB after every
  start.
- **Queues don't grow** over the run, but stay long for the slowest links. The first try-outs of the entity load found two faults, both fixed in this build: a late joiner could
  wait for the world without end, and changes piled up without end for a player on a slow link
  ([evidence](evidence/2026-12-27-hosting-release-archives.md)).
- **Upload:** 64 clustered bots need about 2.5 MB/s (20 Mbit/s before IP and UDP headers). 32 with the entity load need 1.4 MB/s.

The build is from before [protocol 34](protocol.md), which changed resource restarts and permissions. These are bots on one machine, not players. Entity and resource load above 32 bots wasn't measured. No session with real players has been measured, so these rows don't set a supported
player count.
