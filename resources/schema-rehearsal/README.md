# Rehearse an application KVP schema upgrade

This optional server-side Lua example converts fictional venue state. It is
not a KVP file-format migration, a production upgrade tool, or a client
feature. Use one disposable Linux host and an empty, operator-controlled
KVP folder. Never use an existing player or deployment store.

1. Before starting the scratch server, copy this resource under the name
   `schema-rehearsal`. Keep the supplied manifest. In that copy only,
   put the contents of `legacy-v1.lua` in `server.lua`.
2. Start your trusted server on localhost, `ensure schema-rehearsal`, then
   run `schema-rehearsal-v1-seed` in the trusted console. It stores and reads
   back a fictional venue open for seven minutes. Stop the server cleanly.
3. Keep the same scratch KVP folder and resource name. With the server
   stopped, restore the current `server.lua` from this directory to the
   scratch resource. Start again and run `schema-rehearsal-status`. It
   reports the old shape without converting it.
4. Run `schema-rehearsal-migrate` explicitly. A successful readback reports
   v2 accepting for 420 seconds. Run it again to see the no-write result;
   after a clean restart, status still reads v2.

The shipped manifest does not load the old script. The current resource
does not migrate automatically at load. Both commands need an existing
trusted console-class source, which can include authorized server-side
dispatch as well as stdin; the resource grants no permissions. The
version marker, mapped values, and legacy deletions are committed using
one [own-resource KVP batch](../../docs/sixm/scripting.md#atomic-own-resource-batches-sixm-extension).
A partial, mixed, unfamiliar, or invalid application layout is refused;
if storage refuses the transaction, inspect the stopped scratch host.
Batch limits apply, including private single-link Unix journals, no
buffered writes, and no concurrent external edits. There is no power-loss or
downgrade guarantee, and Windows is not covered.

To test the shipped pattern against a trusted Linux build:

```sh
python3 tools/sixm/Test-ResourceSchemaRehearsal.py --server /absolute/path/to/sixm-server
```
