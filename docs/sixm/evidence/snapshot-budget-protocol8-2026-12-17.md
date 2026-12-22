# Protocol-8 encoded snapshot budget — 2026-12-17

Release-profile example built on Linux with Rust 1.100.1 from
`37051e082a978b4c716a8bbf37bc0a50c5c1be09` (tree
`53ed2ddbdfb313061ea260932e06acb47de32316`). Verified 123 scoped build input
blobs against Git. The binary SHA-256 was
`1d8188435de3261a3a914ce61fa8872e2620529e87879286688d02a3de6c2f70`.
The example banner's “protocol 4 client” describes its default rendering
behavior, not the wire version: this build's server and ClientLink use
the same current protocol-8 codec.

```sh
cargo +stable build --locked --offline --release -j 2 -p revived-server --example scale
for layout in clustered dispersed; do
  for loss in 0 0.05; do
    target/release/examples/scale --clients 2,8,16 --seconds 30 \
      --layout "$layout" --seed 1 --loss "$loss" --snapshot-budget
    target/release/examples/scale --clients 2,8,16 --seconds 30 \
      --layout "$layout" --seed 1 --loss "$loss" --snapshot-budget --scoped
  done
done
```

Eight serial invocations, 24 measured rows. All exited 0, and every
snapshot-bearing and other packet/byte subtotal added to its aggregate.
All displayed packet and byte rates matched the per-window totals after
rounding. Each row uses a 30-second simulated window, zero configured
delay/jitter, and no periodic chat. Loss models independent drops in both
directions; equal seeds need not give identical packet masks when output
order or count changes. Build ran from 09:23:16 to 09:24:41 UTC; the eight
invocations ran between 09:24:41 and 09:24:42 UTC. Concatenated
raw stdout in filename order, named `{layout}_{loss}_{mode}.raw`, had SHA-256
`68c2739331e5766ca24427c395bc1efbcb1606a2f57daab25dbd786dc7ed3950`.

Each cell is **unscoped / scoped**. Bytes are attempted server payload over
the measured window, before modeled drops; snapshot-bearing datagrams include
their headers and any included events. Other bytes cover all other datagrams.
Gap is the worst within-window interval between snapshots received for a
peer, including the tail up to the window end. Recovery is measured separately,
in simulated time, from link restoration after a three-second interruption
or from restart on a new port until peers again see fresh expected snapshots.

| Layout | Loss | Clients | Snapshot-bearing bytes | Other bytes | Gap (ms) | Outage recovery (ms) | Restart recovery (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| clustered | 0% | 2 | 102016 / 102016 | 2216 / 2216 | 50 / 50 | 50 / 50 | 50 / 50 |
| clustered | 0% | 8 | 2020864 / 2020864 | 8864 / 8864 | 50 / 50 | 50 / 50 | 50 / 50 |
| clustered | 0% | 16 | 8899584 / 8899584 | 17728 / 17728 | 50 / 50 | 50 / 50 | 50 / 50 |
| clustered | 5% | 2 | 102016 / 102016 | 2108 / 2108 | 150 / 150 | 150 / 150 | 50 / 50 |
| clustered | 5% | 8 | 2020864 / 2020864 | 8396 / 8396 | 150 / 150 | 150 / 150 | 50 / 50 |
| clustered | 5% | 16 | 8899584 / 8899584 | 17008 / 17008 | 200 / 200 | 50 / 50 | 50 / 50 |
| dispersed | 0% | 2 | 102016 / 51616 | 2216 / 2216 | 50 / 200 | 50 / 200 | 50 / 50 |
| dispersed | 0% | 8 | 2020864 / 609664 | 8864 / 8864 | 50 / 200 | 50 / 200 | 50 / 50 |
| dispersed | 0% | 16 | 8899584 / 2433728 | 17728 / 17728 | 50 / 200 | 50 / 200 | 50 / 50 |
| dispersed | 5% | 2 | 102016 / 51616 | 2108 / 2108 | 150 / 600 | 150 / 200 | 50 / 50 |
| dispersed | 5% | 8 | 2020864 / 609664 | 8396 / 8468 | 150 / 600 | 150 / 300 | 50 / 50 |
| dispersed | 5% | 16 | 8899584 / 2372828 | 17008 / 16972 | 200 / 800 | 50 / 400 | 50 / 300 |

Clustered scoped sync made no change to these measured quantities. At 16
dispersed clients without loss, it sent 6,465,856 fewer snapshot-bearing
bytes per window, while the worst receive gap and outage recovery increased
from 50 to 200 ms. At 5% loss the dispersed worst gap grew from 200 to
800 ms with scoped sync. These are encoded simulation tradeoffs, not
compression, wall-clock throughput or CPU, UDP, supported capacity, native
gameplay or release acceptance results. No score or gate changes.
