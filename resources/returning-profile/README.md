# Returning-player profile example

Opt in with `ensure returning-profile` on the server. On a newly accepted join, the
resource records one visit in its own server KVP store using the verified,
server-scoped SixM identity already bound to that join. It ignores client-supplied
names and IP addresses, and a same-slot transport restart is not a new visit.

A trusted server resource can subscribe to `sixm:profile:visit(playerId, visits,
returning)`. The event is server-local and contains only the current transient
slot, count and first/return status, never the identity key. Consume the slot at
the time of the event rather than storing it as identity. For example:

```lua
AddEventHandler('sixm:profile:visit', function(playerId, visits, returning)
    print(returning and 'Returning player joined' or 'First visit')
end)
```

The resource writes synchronously before emitting success. It stores no more than
1,024 keys and caps counts at 1,000 visits. An unavailable store or a full profile
limit does not block joins; the resource logs a generic diagnostic without an
identifier and sends no successful visit event for that case. There is no player
command, client event, game UI, or new permission surface.

The data is a pseudonymous server-specific key and visit counter in the resource's
file under the configured server KVP directory (`sixm-kvp/` by default). It has
no expiry. The server's identity scope and the player's key must stay the same
to recognize a returning player after restart. To disable future collection,
remove `ensure returning-profile` and stop the resource. To erase its stored
profiles, stop the server and remove only this resource's KVP file; check backups
for copies you also need to remove. Do not share that data directory between
running server processes.
