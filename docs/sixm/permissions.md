# Permissions (ACE and principals)

SixM checks permissions the way FiveM's public
[server commands](https://docs.fivem.net/docs/server-manual/server-commands/) page describes
access control: entries (`add_ace`, `remove_ace`), principals and inheritance
(`add_principal`, `remove_principal`) and `test_ace`. The code is
[`server/src/ace.rs`](../../server/src/ace.rs), written from that public page only, and
[`server/src/perms.rs`](../../server/src/perms.rs), which maps SixM's roles onto it.

This is roadmap v0.3 item "ACE permissions". Player identifiers come from the protocol 3
identity proofs (see Identity). The live server
checks `command.<name>` for players' chat commands (see [console.md](console.md)) and for what resources run with
`ExecuteCommand`, and scripts ask it with [their own functions](#from-scripts).

## Rules

- An entry is `principal object allow|deny`.
- Principals: `group.<name>`, `builtin.everyone` (every player, always), `system.console`,
  `name.<player name>` (SixM, see Identity), `player.<server ID>` for a player who is online,
  `identifier.<type>:<value>` and `resource.<name>` for a resource's scripts.
- `add_principal child parent` makes `child` inherit every entry of `parent`, and of the
  parent's parents. A loop is refused. Chains are limited to 32 principals.
- Objects are dotted names. An entry on `trainer.vehicle` covers `trainer.vehicle` and
  everything under it, such as `trainer.vehicle.spawn`, but not `trainer.vehicles`.
- **Deny wins.** A player is allowed an object when an entry for one of its principals, their
  ancestors or `builtin.everyone` allows the object or a dotted parent of it, and no such
  entry denies it. With no matching entry the answer is no.
- Principals and objects ignore case. Each is at most 96 characters of letters, digits,
  `_`, `-` and `:` in dot-separated parts. A list holds at most 4096 entries and 4096
  inheritance links.

These semantics follow the public docs and common FiveM server configs. Where the public
docs are silent (case, limits, loops), SixM chose the strict option.

## Configuration

Existing `sixm-server.toml` (or `revived-server.toml`) role settings keep working unchanged:

```toml
host = "Peyton"
admins = "Choccy, Sam"
moderators = "Kim"
default_role = "player"
nodes.player = "-trainer.vehicle.*, +trainer.self.god"
```

They become an access list: each role's nodes are `allow` entries on `group.<role>`
(`trainer.*` becomes the object `trainer`, `*` every top-level object), each named player's
`name.<name>` inherits its role's group, and a player with no role group holds
`group.<default_role>`. Role groups do not inherit from each other, because each role's
node list already includes the roles below it, and a `nodes.<role>` removal must not reach
the roles above.

Add FiveM-style lines with `ace`. The key may repeat and the lines run in order after the
roles. A bad line is a config error with its line number.

```toml
ace = "add_ace group.vip trainer.self.god allow"
ace = "add_principal name.vera group.vip"
ace = "add_ace group.admin world.weather deny"        # deny beats the admin role's world.*
ace = "add_principal group.staff group.moderator"     # a role can come through a group
```

A player's role (for `/role`, rate limits and the host's exemption) is the highest
`group.<role>` its name or one of its identifiers inherits, directly or through other groups,
otherwise the default.

## Resources

A resource's scripts run commands with `ExecuteCommand` under the principal `resource.<name>`, as in FiveM. A command built
into the server, or one another resource registered as restricted, needs `command.<name>` on it:

```cfg
add_ace resource.adminpanel command.kick allow
add_ace resource.permissions command.add_principal allow
add_ace resource.permissions command.remove_principal allow
```

- Without the entry the command is refused, and the log has the exact line that would allow it. A manifest can say what it
  needs with [`permission`](resources.md#supported-directives); the operator still has to grant it.
- The principal `resource.<name>` inherits like any other, so `add_principal resource.adminpanel group.admin` works. A deny wins.
- A resource that may use `add_ace` can give itself anything else. Grant it only to code you trust with the whole server.
- Some things stay the operator's whatever a resource holds: `resource_limit`, and the convars for HTTP, the database
  and the [remote console](console.md#remote-console).
- `StartResource`, `StopResource` and commands other resources left open to everyone need nothing.
- SixM's own admin menu and map manager get the few commands they use before `server.cfg` runs. `remove_ace` or a deny takes
  them away.

## From scripts

| Function | Answers |
| --- | --- |
| `IsPlayerAceAllowed(player, object)` | Whether the player holds the object, through names, identifiers, roles and groups. Unknown players don't. |
| `IsPrincipalAceAllowed(principal, object)` | The same for any principal, such as `group.moderator` or `resource.shop`. |
| `IsAceAllowed(object)` | The same for the resource that asks. |

They read the server's live list, and see what the script itself changed with `ExecuteCommand('add_ace ...')` or
`add_principal` right away. `add_principal player.<ID> group.<name>` lasts until that player leaves, so the next one with that
number starts without it.

## Assert one group permission before startup

Use a trusted, explicitly selected regular TOML file (UTF-8, at most 64 KiB,
not a symlink) and keep it and its parent paths stable while checking:

```sh
sixm-server --check-config-ace sixm-server.toml group.staff command.ensure allow
```

Supply one hypothetical `group.NAME`, one literal ACE object (no wildcard) and
exactly `allow` or `deny`. The check uses the same ACL built from roles and
ordered `ace` lines in that TOML. The group inherits configured principals
and sees `builtin.everyone` entries. A matching deny wins over allow, and
parent object entries apply to dotted descendants. With no matching allow
the result is denied, even for a group that's not defined. This does not
apply the default player role or infer the groups of any actual player.

Exit 0 means the expectation matched, 1 means it did not match, and 2 means
usage, file or static config validation failed. In particular, a missing or
invalid file does not satisfy a deny expectation. The command prints fixed
outcomes without config contents or query values. It doesn't start the
server, read `server.cfg`, execute scripts, apply live roles or authenticate
anyone.

## At runtime

The server console, `server.cfg` and files run with `exec` take `add_ace`, `remove_ace`,
`add_principal`, `remove_principal`, `test_ace`, `list_aces` and `list_principals`
(`Perms::console`, through the dispatcher in [console.md](console.md)). Resources may too, [when granted](#resources). Changes apply at once
and last until restart. `ace` lines in `sixm-server.toml` run first, then `server.cfg`. A player reads their
role and what it allows with `/role` and `/perms`, and `/role NAME ROLE` from someone who holds `players.role` gives a player who
is online another role until they leave: a name is anyone's after that. For a role that lasts, use `add_principal` with their identifier.
It refuses a player whose role comes through another group and points to the console.

## Identity

Since protocol 3 (SixM v0.3) every player proves a key when joining (see
[Player identity](../protocol.md#player-identity-sixm-v03-protocol-3)). A player then holds,
besides `name.<name>`:

- `identifier.sixm:<40 hex digits>`: derived from the player's key for this server. It stays
  the same across reconnects, restarts and name changes as long as the player keeps their
  identity file and the server keeps its `sixm-server.identity` (or `identity_scope`). It is
  different on every server.
- `identifier.ip:<address>`: the address the player joined from. Server-side only, and shared
  by everyone behind one router, so don't grant anything to it alone.

Each player's `sixm:` identifier is in the server's join line
(`join  #3 "Sam" from 25.1.2.3:51234 as sixm:...`) and in the player's own log
(`this server knows you as sixm:...`). Bind roles to it:

```toml
ace = "add_principal identifier.sixm:0123456789abcdef0123456789abcdef01234567 group.admin"
```

or from the console or `server.cfg`:
`add_principal identifier.sixm:0123456789abcdef0123456789abcdef01234567 group.admin`.

The server lets one identity play once (across routing buckets too), so a second game with the
same identity file is refused until the first leaves or goes silent for 1 s.

**Names still work, with a warning.** `host`, `admins`, `moderators`, `guests` and `name.`
lines are kept, but a name is whatever a player types. The server keeps names unique only while
their player is online, so someone else can join under an admin's name while the admin is away.
At start-up the server warns about every grant to a `name.` principal.

ACE commands are refused from chat (`/add_ace` and the rest), whatever
`command.*` a player holds. The server console, `server.cfg`, the config and resources that were granted it can change
the list. Identifier-bound admins can kick, ban and edit the allowlist from chat
([admin.md](admin.md)).

A player's role is the highest `group.<role>` that its name or one of its identifiers
inherits.
