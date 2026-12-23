# SixM architecture

## From launcher to session

The standalone launcher discovers a VODKA or larp install, prepares the mod directory and
passes settings to it. With VODKA the player starts the game there. The client accepts
SixM environment names and legacy fallbacks. Follow the [host notes](vodka-facts.md)
for the supported build, idle pause filter, thread choice and shutdown behavior.

The DLL separates UDP work in [net.rs](../../client/src/core/net.rs) from the
[session tick](../../client/src/core/session.rs). Channels carry events and state.
The tick reads through GameApi, samples interpolation buffers and publishes desired
peers to the game integration. A requested body can still be waiting for its model.
The bot shares ClientLink but exercises no game memory, rendering or human input.

## Wire and identity

The protocol crate encodes packets. The network crate handles sequence windows,
ordered reliable events, clock estimates and interpolation. A Hello may require a
password challenge. Welcome establishes a session and initial roster. Player IDs
are reusable slots. A reliable Leave suppresses movement until Join, then the
receiver compares extended packet indices to exclude the prior occupant even
across u16 wrap. Other players in a delayed batch remain eligible. The server
sends movement snapshots as deltas from acknowledged states, in batches and holds reliable events until acknowledged.
This is a compatibility fix without a wire change. Incompatible future changes need
a negotiated version or explicit refusal with mixed-version tests.

## Server authority and limits

The UDP loop drives the server at 20 Hz. The router shares capacity across worlds
and dispatches to a world before local handling. Each world owns its session state,
history, queues and ambient host selection. Client-reported poses are inputs to a
relay. This does not establish server-authoritative physics or persistent identity.
See [routing](routing-buckets.md) and [visibility](scoped-sync.md) for opt-in behavior.
Voice is in [voice.md](voice.md). Remaining work is [planned](ROADMAP.md).
