# Rehearse an optional Lua-to-JavaScript named export

In a disposable, trusted Linux localhost session, start
`catalog-display-consumer` and run `catalog-display-status` from the trusted
server console. With no provider, it reports `catalog unavailable`. Start
`catalog-display-provider` and repeat to see the fictional Workshop display
and its interval. Stop the provider while the consumer remains running; it
reports unavailable again. No resource is enabled by default.

The Lua provider registers one synchronous named export, `GetDisplayCatalog`.
The JavaScript consumer calls it by name each time, validates the version and
complete three-field shape, and uses only that returned copy. An incompatible
shape reports `catalog unsupported`, not a cached old value. This is a
display-only contract, not an authorization decision. The command needs an
existing trusted console-class source (not necessarily physical stdin);
neither resource grants permissions or handles players or network events.

The provider is deliberately optional, so the consumer does not declare a
hard manifest dependency. This is not callback registration, a function
reference, a promise, or a compatibility guarantee for other runtimes.
See [server scripting](../../docs/sixm/scripting.md#javascript) for the copy
boundary and the unsupported features. To exercise both runtimes and the
provider lifecycle on an owned synthetic Linux host:

```sh
python3 tools/sixm/Test-OptionalDisplayCatalog.py --server /absolute/path/to/sixm-server
```
