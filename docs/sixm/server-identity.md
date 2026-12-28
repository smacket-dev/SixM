# Server identity

A server proves who it is before a player says who they are. The launcher and the game remember each server's key on the
first join and warn when it changes. Everything after that is encrypted to the key, so nobody in between can read a
session, change it, take it over or use the player's identity elsewhere. Protocol 27. The wire format is in
[protocol.md](../protocol.md#encrypted-channel-sixm-v03-protocol-27).

SixM has no central service to vouch for servers. It works like SSH: the first join is taken on trust, unless a
[directory](directory.md) or the host gives you the key.

## For players

**First join.** The key is remembered. If you joined with a join code or from the server list, the directory lists the
key too, and a server with another one is treated as changed.

**Later joins.** The same key: nothing to see. Another key: LAUNCH stops and shows the old and the new one, 20 digits
each:

- Ask the host whether they replaced `sixm-server.key`, and compare the new key with the one in their server log.
- To go on, press **Accept the new key** and confirm. The new key is then the one remembered.
- If the host didn't change it, don't join. Someone may be posing as the server.

Until you accept, the server has received your network address and nothing else about you: no name, password, identity
or game version details beyond the SixM version.

**Without the launcher** the game checks by itself and refuses to join a server whose key changed. The message shows
both keys. Accept the new one in the launcher, or delete the server's line in `%APPDATA%\SixM\known-servers.txt`. The
launcher asks only when the server itself has just shown another key.

If that file is damaged, SixM refuses to join instead of trusting everyone again. Fix it, or start
over with **Forget them all** in the launcher's Settings.

## What identifies a server

The address you joined by, as `host:port`: `play.example:7777` and `25.1.2.3:7777` are remembered apart, even if they
are one server. When a new address shows a key you already know, the launcher says which server it is. A join code
stands for the address the directory returns.

A key you remember beats the directory's, so a directory can't replace it. Servers on your own PC (`127.0.0.1`) aren't
checked or remembered.

## For hosts

The key comes from the secret seed in `sixm-server.key`, made in the server's folder on the first start. The log shows
the public part on every start:

```
server key 1a2b 3c4d 5e6f 7a8b 9c0d (...)
```

- **Post it** where players can compare it, such as your website or chat server.
- **Back up `sixm-server.key`** and keep it private. Whoever has it can pose as your server. Take it along when you move
  to another machine, and players notice nothing.
- **Replacing it.** SixM has no automatic rotation. If the file leaked or is lost, stop the server, delete it and start
  again, then post the new key. Each player is warned once and has to accept it. The server also gets a new join code, and players' `sixm:` identifiers stay the same (they come from `sixm-server.identity`).
- **If it can't be read**, the server doesn't start. It never makes a new key over a damaged file.
- Several servers on one address and different ports have different keys, unless they share a folder's key file.

The same key signs the list of [streamed files](assets.md#signature). The directory key is separate but comes from the
same file.

## Relays and hole punching

A [relay](hosting.md#running-a-relay) passes encrypted datagrams on. It can't read or change them, and it can't pose as a
server whose key the player remembers or the directory lists: the key is the server's own, whichever path the player
takes. The launcher and the game ask for it over the
direct path first, then through the relay. The relay still vouches for players' addresses, and can still drop traffic.

## What this doesn't cover

- **The first join without a directory** is only as safe as the network, unless you compare the key.
- **A key from a directory** is only as safe as the way to it. The directory speaks plain HTTP and doesn't sign its
  answers, so someone on that way can list another key. An operator can put it behind a TLS proxy.
- **Weak passwords.** An impostor you accept, or meet on a first join, gets a hash of the password that is useless on
  another server. They can still try passwords against it on their own machine, so use a long one.
- **Floods.** Enough traffic can keep new players from joining. One machine that forges its address is enough. It can't remove those already in.
- **A dishonest directory** can list its own server and key for a code you never used.
- **A malicious server you accept** still runs its scripts in your game's sandbox and sees what you do there. It can also
  claim another server's identity scope and so learn your public `sixm:` identifier there, but can't use it.
- **Files over TCP** ([assets](assets.md)) aren't encrypted unless they come through [a web proxy](proxies.md#a-web-proxy), so others on the way can read them. They can't swap them: the
  launcher and the game take only lists of files and pages signed with the server's key, and check each file's checksum.
  The game asks for them after the server proved its key.
- **The server list** (names, player counts) is sent in the clear and isn't proof of anything.

## Tests

`server/tests/secure.rs` runs real sockets with someone in between: a proof and a password passed on to another server, a
session replayed, changed and taken over, first join, changed key, accepted key, reconnect, one datagram in three lost,
and builds of other protocols. `server/tests/hosting.rs` joins through a relay, with the right key and with another.
`cargo test --manifest-path launcher/Cargo.toml trust` covers the launcher. `revived-bot --server-key HEX` checks a live
server's key and exits with code 5 when it is another. Not verified in game.
