# Stock session roster

This original SixM server resource is opt-in. Put it in the configured resources directory
and run `ensure session` in the server console or the operator's server configuration.
It never starts another resource, registers a network endpoint or stores player data.

A server JavaScript resource can call `exports.session.getBucketRoster(0)` to get a
snapshot of the current routing bucket's server slot numbers, sorted numerically.
A bucket must be an integer from 0 through 255; an empty bucket returns an empty list.
The slot numbers are transient: a transport restart can retain the slot, and a later
connection can reuse it. Do not use a row as an identity or authorization check. Changes
become visible when the server's script runtime has processed the applicable lifecycle or
bucket update. Stopping `session` removes the export; ensuring it again reads current
state, not a retained snapshot.

This resource does not implement admission, persistence, spawning, maps, base events,
the HUD, or native game integration.
