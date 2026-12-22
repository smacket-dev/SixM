# Command-mediated supply pickup

This optional server-only example stages one fictional supply prop and one
in-memory token. It does not spawn on its own. Run `ensure supply-pickup`, then
`supply_arm` from a trusted server-side console and check `supply_status`.
The arm message confirms a request, not a live entity. A round is ready only
after the server accepts the resource's prop and assigns a network ID.

Grant the existing ACE `command.claim_supply` to the players you intend to
participate. This resource grants no permissions itself. Eligible players use
`/claim_supply` with no arguments over the ordinary server chat command path.
The first command the server accepts while the prop is ready wins the round.
The award is one private server-side token attached to the accepted transient
player source for that round. The resource consumes the round before queuing
removal of the prop. It cannot issue a second token even while removal is in
flight. There is no grant reply or inventory/economy integration.

`supply_status` reports only readiness and the aggregate award count. The
setup and status commands require a console-class source, not a player, but
are not exclusive to physical stdin: other trusted server code and the
dashboard can use ordinary server console commands as allowed by the host.
A restart discards this in-memory state; an operator must explicitly arm
another round. If a requested prop never becomes ready, no award is possible.

This is an explicit server-command demo, not automatic in-game collection,
proximity verification, a routing-bucket policy, a durable reward, network
receipt, or native client acceptance. It accepts no player-provided identity,
position, prop ID or reward. The operator should use it only for an opt-in
session where an arbitrary permitted player may claim the ready token.
