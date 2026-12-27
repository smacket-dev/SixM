# The player's console, key binds and client figures

Players have a console in the game: it shows what scripts, the server and SixM say, and runs typed commands. The
command names are FiveM's, from its public [console command list](https://docs.fivem.net/docs/client-manual/console-commands/).
**Not verified in game.** The window has run on its own over a stand-in for the game's.

Open it with **Shift+F8**, or F8 > **Console**. F8 alone stays the SixM menu. Esc or F8 closes it.

## In the window

| Key | What it does |
| --- | --- |
| Enter | Runs the line. `;` separates commands, except inside `"quotes"`. |
| Up, Down | Earlier lines (the last 100 of this game session) |
| Page Up, Page Down, mouse wheel | Scroll |
| Ctrl+F | Search: only lines with that text are shown. Esc ends it. |
| Ctrl+C | Copies the lines marked with the mouse, or the marked text of the line you type |
| Ctrl+Shift+C | Copies everything the console shows |

The game and scripts get no keys while it is open; a [browser page](nui.md) that asks for them gets them when it closes. It holds the newest 2,000 lines, in memory only.

## Commands

| Command | What it does |
| --- | --- |
| `help`, `cmdlist` | SixM's commands; every command that runs in this game, scripts' too |
| `connect <address[:port]> [password]` | Leaves this server and joins another. The port is 7777 without one. |
| `disconnect` | Leaves the server and stays in the game |
| `quit [reason]` | Leaves the server and closes the game. The server's log and `playerDropped` get the reason. |
| `say <text>` | Writes in the chat |
| `bind`, `rbind`, `unbind` | [Key binds](#key-binds) |
| `wait <ms>` | Pauses before the next command of the line, up to a minute: `say hi; wait 250; say bye` |
| `resmon`, `cl_drawfps`, `cl_drawperf`, `netgraph` | [Client figures](#client-figures) |
| `profiler` | Records what client scripts spend their time on: [profiler.md](profiler.md) |
| `clear`, `con_copyall` | Empties the console; copies everything in it |

Any other command runs the client script's command of that name. If there is none, it goes to the server, which checks it
against the player's own [permissions](permissions.md), as it does a `/` command in the chat. The rest of the server sees
nothing of it, and the answer comes back to the console. A leading `/` is optional.

- `connect` must be the last command of its line, and nothing runs after `disconnect` or `quit`. `connect` takes an address, not an invite code. A server whose key changed is refused, as in the launcher. If the new
  server refuses you, you are on none: `connect` again.
- [Add-ons](addons.md) load only when the game starts. A server that needs others than the ones loaded needs a restart of the
  game through the launcher.

## Key binds

```text
bind keyboard F9 "say hi; wait 250; say bye"
rbind race keyboard F10 "respawn"
bind
unbind keyboard F9
```

- `bind` works everywhere. `rbind` works only while that resource runs. `bind` alone lists them.
- Mappers and key names are those of [`RegisterKeyMapping`](scripting.md#key-mappings). A command that starts with `+` runs its `-`
  twin when the key is let go.
- A key can have a bind and a server's key mapping: both run, and `bind` says so. F8 > Settings > Server key bindings shows the
  clash too.
- Up to 256 binds of 500 characters, saved with the server key bindings in `%APPDATA%\SixM\key-bindings.tsv`. A bind can't hold
  a password.
- They work only while the game is in front and neither the menu, the console nor a text box is open.

## Client figures

Each command switches a small panel in the corner on or off (`resmon`, `resmon true`, `resmon false`). All are off when the
game starts.

| Command | What it shows |
| --- | --- |
| `cl_drawfps` | Frames a second |
| `cl_drawperf` | Frames, average and longest frame time, ping, packet loss |
| `netgraph` | Ping, packet loss, and packets and bytes a second in and out |
| `resmon` | The ten busiest client resources and the total: script time per tick and memory. One over the budget is highlighted. |

Packet loss counts what is lost on the way to the player. What is lost on the way to the server isn't measured.
FiveM's page inspector `nui_devtools` isn't there.

**Cost**, measured on a build machine, not in the game (`cargo test --release -p revived --lib frame_cost -- --ignored --nocapture`):
under 1 ns a frame while everything is off, and about 35 ns a frame with every panel on. The overlay draws the panel on a thread of
its own.

## What servers and scripts can't do

- **Run these commands.** `connect`, `disconnect`, `quit`, `bind` and the rest of SixM's own run only when the player types them
  here or presses a key bound to them. A script's `ExecuteCommand`, a key mapping, a chat line or an event from the server never
  reaches them: `ExecuteCommand('quit')` looks for a script's command called `quit`.
- **Read the console.** No script function gives out its lines, the typed lines or the binds.
- **Flood it.** Scripts and the server together may print 200 lines a second (400 at once after a pause), each up to 1,000
  characters. The console says how many were left out.
- **Show secrets.** IP addresses, logins in links and values named like a password, token or API key are hidden in what scripts and the
  server print. This goes by how the text looks, so it isn't a guarantee. The password after `connect` is hidden when shown,
  and such a line isn't kept for the Up key.

Windows 10 version 2004 and later leave the console out of screenshots and streams. Where Windows can't, a moderation
[screenshot](screenshots.md) is refused while the console is open.

Commands go to the server at a pace: four at once, then four a second.

## To check in game

1. Shift+F8 opens the console over the game, also in borderless fullscreen. Typing moves nothing in the game, and Esc doesn't open
   the pause menu.
2. A client script's `print` and an error show up. `status` without the permission is refused.
3. `bind keyboard F9 "say hi"`, press F9, restart the game, press it again.
4. `disconnect`, then `connect` to the same server: other players and props go away and come back once each.
5. `quit see you` closes the game, and the server's log has the reason.
6. `cl_drawperf` and `netgraph`: the figures are plausible, and the frame rate is the same with them on.

## In the code

[`console/`](../../client/src/sixm/console) runs commands, [`overlay/console.rs`](../../client/src/overlay/console.rs) and
[`console_win.rs`](../../client/src/overlay/console_win.rs) are the window, [`perf.rs`](../../client/src/sixm/perf.rs) gathers the
figures, and [`keys.rs`](../../crates/sixm-lua-client/src/keys.rs) holds the binds. The two events on the wire are in
[protocol.md](../protocol.md#the-players-console-sixm-v04-protocol-36).
