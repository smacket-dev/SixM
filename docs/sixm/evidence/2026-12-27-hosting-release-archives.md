# Hosting from the release archives, 2026-12-27

GitHub built the Windows and Linux archives of `0.0.92-sixm.7` (protocol 33) from
`2c8a9be` with the [SixM release](../../../.github/workflows/sixm-release.yml) workflow
([run](https://github.com/smacket-dev/SixM/actions/runs/52076338808), not published). The
[SixM hosting proof](../TESTING.md#hosting-proof-on-two-machines) workflow took them to fresh GitHub
machines: Windows Server 2025 and Ubuntu 24.04. The jobs that install and run the server have no
checkout. They run the commands of the [server guide](../dedicated-server.md) as it is written there.
Test bots stood in for games. No game ran and nobody tried it by hand.

## Following the guide

Everything below comes from [one run](https://github.com/smacket-dev/SixM/actions/runs/52078824235).

| Step | Windows | Linux |
| --- | --- | --- |
| Unpack, set up in the browser wizard's own requests, restart with the chosen settings, 10 stock resources and free roam | Passed | Passed |
| Join over the machine's network address: a wrong password is refused, the right one gets in and runs the scripts | Passed | Passed |
| Kill the server: the supervisor starts it again, writes a crash report, and a player joins again | Passed | Passed |
| A moderator on the dashboard: 13 host-only actions refused; banning and unbanning a connected player works; the audit log has all of it; a revoked session ends | Passed | Passed |
| Install a resource and start it live. A broken manifest is refused by name, and the repaired resource restarts | Passed | Passed |
| Restore a backup on an empty host: settings, resources, their saved data and the server key are back, and a player joins | Passed | Passed |
| Nine wrong settings, each answered with the reason: a misspelled key, a port and a player limit out of range, a missing quote, an address the machine doesn't have, a missing `server.cfg`, `lobby` without a directory, a missing resources folder, a port in use | Passed | Passed |
| The firewall rules, then the background service: a systemd unit on Linux, a scheduled task as `LOCAL SERVICE` on Windows | Passed | Passed |
| The service comes back after a kill, and stopping it says goodbye to the players | Not a feature of the task | Passed |
| The archive's server in an empty container (`windows/servercore:ltsc2025`, `debian:bookworm-slim`), a player joins | Passed | Passed |

## Joining from another network

A Windows and a Linux machine each ran a released server and sent a bot to the other's server for 90 s, both at the same
time.

| Check | Bot on Windows, server on Linux | Bot on Linux, server on Windows |
| --- | --- | --- |
| Joins from a public address with the password | Passed | Passed |
| Gets the server's scripts, sends a chat line, stays 90 s, leaves | Passed | Passed |

GitHub's machines accept no incoming traffic, so this isn't a player who types the address of a server with an open port.
[udp_meet.py](../../../tools/sixm/udp_meet.py) first opened a way from both sides, and the bot's datagrams went through a
small forwarder on its own machine. Eight machines looked for a way. Two of the four Linux ones and all four Windows ones
had a network that allows it, and the first of each kind played.

## Public HTTPS

The Linux machine ran a released server behind Caddy, set up as [http.md](../http.md#behind-a-reverse-proxy) says, with a
temporary Cloudflare tunnel giving it a public `https` address with a valid certificate. The first four rows ran from both machines.

| Check | Result |
| --- | --- |
| `GET`, and `POST` with body, query and header; the answer's status, header and body. A `POST` without the secret gets 401 | Passed |
| `/health`, `/metrics` and other resources through the public address | Not reachable |
| A 1 MB body; one over the 1 MiB limit | Whole; 413 |
| 200 POSTs, 16 at a time | Each got its own answer |
| The script sees the `X-Forwarded-For` header the proxy adds | Passed |
| The resource stopped, then the server down, then both back | 404, then 502, then answers again |
| A JavaScript resource on the Windows server delivers a webhook to the Linux server | Received by its Lua handler |
| `PerformHttpRequest` from both to public services: `GET`, `POST`, a redirect, a 404 | Passed |
| An expired certificate, one for another name, and the machine's own address | Refused |

An earlier run failed here because the public site with the wrong-name certificate didn't answer in 15 s. The test now
asks up to three times.

## What went wrong and was fixed

- The Linux archive didn't build on `main`: its Docker build left out the pictures the dashboard shows.
- The Windows server needed `VCRUNTIME140.dll`, which a clean Windows doesn't have, and ended without a word. The release
  build now has it built in and checks that no program asks for it.
- The guide's Windows task couldn't read `sixm-server.key`, which only the account that did the setup may read. The guide now
  gives the task's account that right.
- Through a reverse proxy, a body over the limit was answered 502 instead of 413.
- On a busy server a late joiner's copy of the world stopped arriving. In a load run one bot waited for 145 events for as
  long as the run lasted.
- With that fixed, one bot on a slow link had 7,409 changes waiting after a minute, and more every second. Under the same
  load the longest queue is now about 500 and doesn't grow.

## Load

Both archives ran 30 minutes with 64 bots and 30 minutes with 32 bots and changing entities, in
[a second run](https://github.com/smacket-dev/SixM/actions/runs/52083045545). No tick started late and queues didn't grow. The numbers
are in [CAPACITY.md](../CAPACITY.md#2026-12-27-release-archives-under-load).

## What the v1.0 gates still lack

This moves no [gate](../ROADMAP.md#v100--stable-acceptance-ledger). Each needs its evidence against the v1.0 release
build, which doesn't exist yet. Repeating the workflow on that build covers the parts marked "repeatable".

| Gate | Shown here (repeatable) | Still missing |
| --- | --- | --- |
| 02 New owner deploys from the guide | The whole guide on clean Windows and Linux machines, and a join from another network | A person who hasn't done it before, a home router's port forwarding, and a game as the player |
| 09 Owners install, manage and recover resources | Installing, breaking, repairing, restarting and restoring resources with their data from the dashboard | Bringing the working copy back after a failed restart, which has [its own test](2026-12-27-resource-restarts.md) but came after this build |
| 13 Administrators within assigned permissions | A moderator's allowed and refused actions, bans, audit and revoking a session on the dashboard | The [in-game admin menu](../admin-menu.md), and more than one administrator at a time |
| 15 Benchmarks and limits by test type | p95 and p99 tick time, CPU, memory and traffic for bots with churn, entities and restarting resources on both systems | Sessions with real players, reported on their own, and a supported limit chosen from them |
| 19 Parity matrix reviewed | The hosting and HTTP rows | A dated review of every row against FiveM's current documentation |
