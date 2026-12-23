# Client mod policy

SixM v0.5, protocol 19. A server can say which mods players may have loaded: allowed, warned about or refused.
Joining players are checked before scripts see the join and before they can queue or take a slot. Code:
[mods.rs](../../server/src/mods.rs) (the rules), [connecting.rs](../../server/src/connecting.rs) (the join),
[the client's list](../../client/src/sixm/mods.rs), tests in [session::mods](../../server/tests/session/mods.rs).

FiveM's nearest feature is [pure mode](https://docs.fivem.net/docs/server-manual/server-commands/) (`sv_pureLevel`),
which blocks modified game files. VODKA and larp have no loader for replaced game files
([add-on policy](assets-policy.md)), so SixM checks what they do load: `.dll` and `.asi` mods.

## For hosts

In `sixm-server.toml`:

```toml
mods_default = "allow"                          # mods no list names: "allow", "warn" or "refuse"
mods_allow = "my-hud.dll"
mods_warn = "shader*.dll"
mods_refuse = "trainer*.asi, sha256:<64 hex digits>"
```

- An entry is a file name (any case, `*` stands for any characters) or `sha256:` and the file's checksum. Entries
  are separated by commas. The same entry in two lists stops the server at startup.
- **Which rule wins:** a checksum beats a name. Among checksums, or among names, the strictest wins. A mod no entry
  matches gets `mods_default`.
- **Only listed files:** set `mods_default = "refuse"` and list checksums in `mods_allow`. A name alone is easy to
  borrow by renaming a file.
- **Finding checksums:** the server log lists each checked player's mods with their verdict and checksum, for example
  `mods of "Ari" from 25.1.2.3:50000: warned hud.dll sha256:<hex>`. At most 32 are listed per join. Start with
  `mods_default = "warn"` to see what your players use.
- Changes need a server restart. All routing buckets share one policy.
- With the defaults (nothing that warns or refuses) players aren't asked for their mods at all.

| Verdict | What the player sees |
| --- | --- |
| Allowed | Nothing. |
| Warned | They join, and chat says `Warning: this server advises against your mod shaderpack.dll.` |
| Refused | They don't join: `This server doesn't allow your mod trainer.asi. Take it out of your game's mods folder and restart the game.` |

A game that hasn't reported within 30 seconds, or that has more than 128 mods, is refused with that reason.

## For players

A server with a policy asks your game for its mods, and only then does SixM send them: the file name and SHA-256
checksum of everything the game has loaded from VODKA's `mods`
folder (or larp's `mods` and `bin\mods`), `%LOCALAPPDATA%\larp\mods`, the folder SixM is in and `LARP_MODS_DIR`
(subfolders included). SixM itself and the files beside `vodka.exe` or `larp.exe` are left out. Folder names, other programs and files that aren't loaded are never sent. The game says "The
server is checking your mods..." while you join, and `sixm.log` lists what was sent.
A file name can itself be personal (say, one with your name in it), and the server keeps it in its log. Rename such a
file before joining.

## Limits

- **This is not cheat protection.** The list comes from the player's own game, so a modified client can leave a mod
  out, and a mod loaded some other way (injected, or a proxy DLL beside `vodka.exe`) isn't listed. Use the
  server-side [cheat detection](anticheat.md) for that.
- Mods are checked when a player joins, not while they play. A restarted game is checked again.
- A restarted game that rejoins from the same address gives up its slot for the check, so on a full server it queues
  or is refused like anyone else.
- File names over 80 bytes are reported with their middle cut out (`start...end.asi`).
- A mod whose file can't be read is reported without a checksum, so only names and the default apply to it.
- [Add-on vehicles, maps and clothing](addons.md) from servers aren't part of this policy, but the mod loader they need,
  `vicerpf_mods.dll`, is: a server that sends add-ons must not refuse it.
- At most 8 players from one address (one /64 network on IPv6) can be in the check at the same time. More are told to
  try again in a minute.
- Scripts can't read a player's mod list yet.

## Verification

Session tests cover each level, defaults, checksums, 30% loss with reordering, timeouts, forged reports, restarts,
routing buckets and the queue. A Linux client test runs the real net thread against a server with a policy. On
2026-12-22 a server and three bots (`revived-bot --mods hud.dll,trainer.asi`) ran over loopback UDP with 10% loss: one
joined, one joined with the warning, one was refused. The Windows module list is checked only by a cross-build.
**Not verified in game.**
