# Hosting behind a home router

Most home routers drop datagrams that nobody inside asked for, so players outside can't reach a
server on a home PC until its game port is forwarded. SixM offers three ways around that, from
the cheapest to the most involved. None needs an outside service: there is no SixM-operated relay
network. You turn each one on yourself, and you can use them together.

| Way | What it needs | Config |
| --- | --- | --- |
| [Automatic port opening](#automatic-port-opening) | A router with UPnP or NAT-PMP turned on (most are) | `upnp = true` |
| [Hole punching](#hole-punching) | A relay (below) to introduce players, and a router that keeps one public port per socket | `relay = "host:port"` |
| [A relay](#running-a-relay) | `sixm-relay` running on a machine players can reach: a cheap VPS, or a friend's server with an open port | `relay = "host:port"` |

FiveM hosts forward their port by hand ([server setup](https://docs.fivem.net/docs/server-manual/setting-up-a-server/))
and players join through Cfx.re's `cfx.re/join` links. SixM aims at the same ease without the
Cfx.re service: players still join by address, join code or invitation.

The code is [`server/src/portmap.rs`](../../server/src/portmap.rs) (UPnP and NAT-PMP),
[`crates/sixm-relay`](../../crates/sixm-relay) (the relay, its wire format and the server's side),
[`crates/revived-net/src/udp.rs`](../../crates/revived-net/src/udp.rs) (relayed players on the game socket) and
[`crates/revived-net/src/route.rs`](../../crates/revived-net/src/route.rs) (the player's choice of path).

## How many players your line carries

The server sends every player what the others do, so a full server needs upload that grows faster than its
players: about 4 Mbit/s for 16, 16 Mbit/s for 48 and 60 Mbit/s for 128 with everyone in one place. The table is in
[capacity](CAPACITY.md#what-uplink-each-size-needs). Those numbers come from bots on one PC, not from real players.

- Leave `max_players` at 16 on a home line unless a speed test shows the upload for more. Above 48, rent a server.
- `scoped_sync = true` cuts it when players are spread over the map ([scoped sync](scoped-sync.md)).
- `movement_rate` (32 KiB a second for each player) caps what each player gets of the others' movement. Lower it if
  the line is full: players past the nearest 12 then move less often on screen.
- `perf_every = 10` logs what the server sends, by kind, every 10 seconds.

## Automatic port opening

```toml
upnp = true
```

On start the server asks the router to forward its game port to this PC: UDP, and TCP too while
[asset delivery](assets.md) is on, since assets are served on TCP at the same port number. It tries
UPnP IGD first (SSDP discovery, then the router's WANIPConnection or WANPPPConnection service),
then NAT-PMP (RFC 6886). The forward is renewed every 30 minutes while the server runs and removed
when it stops (`quit`). A planned restart leaves it in place for the next run.

The log says what happened, once:

```
upnp: router forwards udp 25.1.2.3:7777 to 192.168.1.20:7777 (UPnP)
upnp: players outside your network can join at 25.1.2.3:7777
```

or why it didn't, for example:

```
upnp: couldn't open the port automatically (UPnP: no UPnP router answered (UPnP may be off in the
router's settings); NAT-PMP: no NAT-PMP answer from 192.168.1.1). Forward udp and tcp 7777 on your
router, or use a relay
```

When the router's own address is private (behind another router, or the provider's carrier-grade
NAT), the server says so: a forward on your router alone can't make you reachable, so use a relay.
`upnp` is off by default. The UPnP and NAT-PMP code is SixM's own, written from the
specifications with the standard library only, so no third-party licence applies. A router's
answers are treated as untrusted: a description must come from the device that answered
discovery, control URLs must stay on that device, and malformed answers fail cleanly.

## Running a relay

```
sixm-relay [--bind ADDR:PORT] [--ports FIRST-LAST] (--secret-file FILE | --open) [--max-servers N]
           [--max-sessions N] [--sessions-per-ip N] [--packets-per-ip N]
```

| Option | Default | Meaning |
| --- | --- | --- |
| `--bind` | `0.0.0.0:7800` | UDP control port servers register on |
| `--ports` | `7801-7864` | Public UDP ports, one per registered server. Players join `relay-host:port`. |
| `--secret-file` | | A file with one line: the shared secret servers must know. |
| `--open` | | Let any server register, up to the limits, instead. One of the two is required, so a relay is never open by accident. |
| `--max-servers` | 32 | Servers registered at once |
| `--max-sessions` | 512 | Players across all servers |
| `--sessions-per-ip` | 8 | Players from one address (IPv6: one /64) |
| `--packets-per-ip` | 400 | Datagrams a second one player address may send (bursts of twice that) |

The release archive ships it as `server/sixm-relay.exe`; it builds and runs on Linux too. Open
the control port and the public port range for UDP. A relay needs little: it forwards datagrams
without reading them.

On the game server:

```toml
relay = "relay.example:7800"
relay_secret = "the secret, if the relay has one"
```

The server registers from its game socket, so the relay learns the address the router gives that
socket and can reach it without any forward. Keepalives every 5 seconds hold the router's mapping
open. The log shows where players can join:

```
relay: registered; players can join through relay.example:7801 (the relay sees this server as 25.1.2.3:41234)
```

If the relay restarts or stops answering for 20 seconds, the server registers again and asks for
the same public port, so join codes and addresses keep working. A refusal (wrong secret, clock more
than 5 minutes off, relay full) is logged and retried every 30 seconds.

With a [directory](directory.md), each heartbeat names the relay, so join codes and invitations
lead to it automatically (below). Players can also type the relay address (`relay.example:7801`)
into a game that knows it as the relay (`SIXM_RELAY=relay.example:7801` beside the server address).
A game that sends to the relay port without knowing it is a relay can't prove its address (below),
so the relay passes it only about three times what it sent: enough for a status answer or a slow
join, not for play.

### What a relay can and can't do

- **The server sees players' real addresses.** The relay passes each player's own address with
  their datagrams, so `ip:` identifiers, bans and the allowlist keep working. That means the relay
  vouches for those addresses: only use a relay you trust. A relay you don't trust could claim any
  address; `sixm:` identifiers are signed by the player and can't be faked by a relay.
- **It can't read or change the game's traffic**, or pose as your server: sessions are encrypted to the
  [server's key](server-identity.md), which players check on this path too. Only a first join with neither a remembered nor a listed key takes it on trust.
- **It forwards only UDP.** Resource files and streamed assets come over TCP from the server
  itself ([assets](assets.md)), so a server that relies on them still needs its TCP port reachable
  (`upnp` or a forward).
- **Abuse limits.** A registration gets a port only after it echoes a cookie the relay sent to its
  source address, so a forged source can't register or aim a port at someone else. Nothing the
  relay sends an unverified address is bigger than what arrived from it. A server can send a player
  only about three times what arrived from a player's address until the player proves it receives
  datagrams there, by echoing a cookie from the relay's answer to its punch request. A forged source
  address gains an attacker almost nothing. A proven player may receive 32 bytes per byte it sent
  (plus a 16 KiB start), since game snapshots are bigger than inputs. Punch answers echo a random
  nonce from the request, so a forged answer can't redirect a player. At most 8,192 new addresses
  are tracked a minute, so forged sources can't fill the relay's tables and lock players out.
- **Players learn the host's public address.** The punch answer gives every player who asks the
  server's address as the relay sees it, as a direct join would. A relay-only mode that keeps the
  host's address private isn't there yet. Players are limited per address (datagrams a second, new
  sessions a minute, sessions at once), and the relay holds at most 65,536 tracked addresses.
- **Its own version.** The relay protocol (`SXRL` datagrams, version 1) is separate from the game
  protocol. A relay answers a registration of another version with a refusal that names its own.

## Hole punching

A server with a relay also tries to let players in directly. When a player joins by a code or
invitation whose listing names a relay, the game:

1. asks the relay for an introduction, from its game socket. The relay answers with the server's
   public address and tells the server, which sends a few small datagrams to the player. That opens
   the server's router towards the player.
2. tries the direct path for 3 seconds.
3. if the server hasn't answered by then, joins through the relay. It does so only if the relay
   answered the introduction, so a wrong or hostile listing never gets game traffic.

The chosen path stays for the session. The client log says which: `net: path: direct` or
`net: path: through the relay relay.example:7801`. Hole punching works through most home routers,
which keep one public port per socket. It can't work through a symmetric NAT (a new port per
destination, common on mobile networks and some corporate ones); those players use the relay.

## Testing on one PC

All of this runs on one machine. `SIXM_TEST_NAT=restricted` or `SIXM_TEST_NAT=symmetric` makes the
game server drop every datagram from an address it hasn't sent to, as a home router does
(`restricted` lets punch datagrams open the way, `symmetric` doesn't). It prints a warning and is
for testing only.

```sh
cargo build --release -p revived-server -p revived-bot -p sixm-relay
echo s3cret > secret.txt
target/release/sixm-relay --bind 127.0.0.1:47800 --ports 47801-47810 --secret-file secret.txt &
printf 'port = 47777\nbind = "127.0.0.1"\nrelay = "127.0.0.1:47800"\nrelay_secret = "s3cret"\n' > srv.toml
SIXM_TEST_NAT=restricted target/release/revived-server --config srv.toml &
target/release/revived-bot --server 127.0.0.1:47777 --relay 127.0.0.1:47801 --seconds 10
```

With `restricted` the bot logs `path: direct`; with `symmetric`, `path: through the relay`. Without
`--relay`, the bot can't join at all. The automated versions are `cargo test -p revived-server --test hosting`
(a player on another loopback address, so the server provably records the player's own),
`cargo test -p sixm-relay` (cookies, secrets, replays, reply sizes, unproven and proven send credit, caps, rate limits,
relay restarts) and the fake routers in `server/src/portmap.rs`'s tests (UPnP, permanent-only
leases, NAT-PMP, nothing answering).

Not yet verified: a real router's UPnP and NAT-PMP, hole punching between two real networks, and
joining through a relay in game.
