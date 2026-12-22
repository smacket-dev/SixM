# Optional fictional warehouse inventory

This server-only Lua example moves notebooks, bolts, and crates between a shared
shelf and reserve. It doesn't run by default, associate stock with players,
render anything, or grant permissions. No client UI or game is needed.

Run it with a separate, operator-controlled KVP folder on a supported Unix
server. For a new scratch host, copy this resource into its `resources/` directory
and run `ensure warehouse-inventory`. Its `warehouse-stock-*` command names must
be free; rename or stop a conflicting example before enabling it. From the
server console:

```text
warehouse-stock-status
warehouse-stock-init
warehouse-stock-move 1 bolts shelf reserve 7
warehouse-stock-status
```

The example starts with `notebooks=12/8 bolts=30/20 crates=6/4`. Each pair is
shelf/reserve, so the move reports `bolts=23/27` and leaves the other items
unchanged. Stock is conserved for each item. The restricted commands additionally
require server source 0; this includes existing trusted server-side command
dispatch, not just stdin. Player commands cannot use them, even with the command
ACE. No grants need to be added.

An explicit initialization is allowed only if this resource's `warehouse:`
prefix is empty. Each transfer atomically changes its two stock entries and a
versioned receipt using [the existing resource KVP batch extension](../../docs/sixm/scripting.md#atomic-own-resource-batches-sixm-extension).
Amounts are 1–99 and the sequence is the next canonical integer, starting at 1
and capped at 1,000,000; it never wraps. An exact retry of the latest successful
move reports `already applied` without writing, including after a resource or
server restart. A different move with that sequence, an older or skipped
sequence, and an unavailable amount are refused. The example stores just the
latest receipt, not a history or a recovery mechanism for old requests.

The runtime's ordinary KVP open/recovery rules still apply. This example doesn't
repair a journal, reset partial or unfamiliar records, change permissions, or
add crash or power-loss guarantees. Existing batch limits apply (including a
private `0600` journal, no buffered `NoSync` writes and no concurrent external
edits). Use a fresh store if you're only trying the example; the example does not
initialize or change unrelated KVP keys. No Windows or native gameplay behavior
is established.

The [owned Linux fixture](../../tools/sixm/Test-WarehouseInventory.py) exercises
these steps using the real server, synthetic stock, and separate temporary
journals. Use a server built from this checkout:

```sh
python3 tools/sixm/Test-WarehouseInventory.py --server /absolute/path/to/revived-server
```
