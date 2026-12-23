# Add-on vehicles, maps and clothing

SixM v0.5, no protocol change. A resource's `stream/` folder can hold content in GTA VI's own formats. Players get it
before their game starts, it loads with the game, and it is taken out when the game closes. FiveM's equivalent is
[streaming](https://docs.fivem.net/docs/scripting-manual/introduction/introduction-to-resources/).

Code: [`addons.rs`](../../crates/sixm-assets/src/addons.rs) (types, checks, conflicts, placing files),
[the launcher](../../launcher/src/addons.rs) (before and after the game), [the game client](../../client/src/sixm/addons.rs)
(what the player is told). Downloads are the ordinary [asset delivery](assets.md). What may be shipped is in the
[policy](assets-policy.md).

**Not verified in game.** Bots and tests cover everything up to the files the game would read.

## What works

| Content | State |
| --- | --- |
| A new look for a vehicle, clothing item, weapon or prop the game has | Files with the game's names replace the game's while you play |
| New props and map pieces | A model (`.zdr`) with its archetype file (`.ztyp`), as the mod loader's notes describe. Whether a new map file (`.zmap`) shows up by itself is untested |
| New interiors | The same files; untested. The [interiors resource](stock-resources.md) loads and unloads the game's own |
| A vehicle or clothing item under a **new** name | Its models load, but the game also needs an entry in its own data files, and there is no way to add one yet. `data_file` is refused for that reason |
| Custom audio | Not yet. Play sounds from the [UI page](nui.md) |

The game's own number and name for each file type, and how loose files are laid out, come from the public
[vicerpf format notes](https://github.com/0x000NULL/vicerpf/blob/main/docs/FORMAT.md).

## For players

1. Get the [mod loader](https://github.com/0x000NULL/vicerpf-modloader/releases), version 0.2.5 or newer, and put
   `vicerpf_mods.dll` in the `mods` folder beside `vodka.exe`. VODKA can't load added files without it. It is a separate
   project under the MIT licence; SixM doesn't include or download it.
2. In the SixM launcher, open **Settings > Game** and turn on **Load servers' add-ons**. It is off by default: the game
   reads these files directly, outside SixM's script sandbox, so a harmful file could attack your PC.
3. Join from the launcher. The first time a server has add-ons, it says what they are and asks before it downloads
   them. **Load them** is remembered for that address; **Forget** in Settings undoes it. The launcher then puts them in
   `mods\loose\!sixm` and starts VODKA. **Join without add-ons** skips them, also halfway through a download.

Only say yes to a server you trust. The server signs its file list, and a yes also remembers the server's key. If the
address later answers with another key, the launcher shows the old and the new one and asks twice before it downloads
anything; a list with
no signature or a wrong one is never used. So nobody on the network between you can swap the files later. The first time
is the one it can't check for you: compare the server key it shows with the one in the host's log.

- When the game closes, the launcher takes the files out. If you closed the launcher first, it does so the next time
  it opens or joins. Until then, a game started from VODKA itself still has them. If it can't take them out, it doesn't
  start the game and says why.
- Without the setting or the loader you can still join; the server's content is missing for you, and the chat says so.
- If the server's add-ons change while you play, the chat asks you to join again. The game can't change them while it runs.
- Files in your own `mods\loose` folders with the same name as one of the server's aren't used on that server. The
  launcher names them. Nothing of yours is changed. It also names files it had to leave out, such as those with too long
  a path for the mod loader.
- A server with a [client mod policy](client-mods.md) sees `vicerpf_mods.dll` as one of your mods.

## For server owners

Put the files anywhere under a resource's `stream/` folder. They don't need to be in `files`, and it does no harm if
they are:

```
resources/
  mycar/
    fxmanifest.lua
    stream/banshee.zft      the vehicle
    stream/banshee.ztd      its textures
  island/
    fxmanifest.lua          this_is_a_map 'yes' is accepted and changes nothing
    stream/island.zdr
    stream/island.ztyp
    stream/island.zmap
```

| Files | Types |
| --- | --- |
| Models | `.zdr` `.zft` `.zdd` `.zbdr` `.zbdd` `.zbft` `.zvert` |
| Textures | `.ztd` |
| Maps, collision, navigation | `.zmap` `.ztyp` `.zbn` `.znv` `.zcov` |
| Animations | `.zcd` `.zpm` `.zad` `.zas` |
| Other | `.zpt` `.zsm` `.zsp` `.zfid` `.zascd` `.zkit` |

- Each file must be a **loose resource**: a 16-byte `RSC8` header, then the unpacked data. The server checks that the
  header matches the file, because a packed one can crash the game.
- Names may have letters, digits, `_`, `-`, `+`, `@` and `.`, up to 128 characters. Case and folders don't matter.
- At most 4096 add-on files load.
- If your server has `mods_default = "refuse"`, allow `vicerpf_mods.dll` in `mods_allow`.
- Ship only work you may share. Files taken from GTA VI, changed or not, are [not allowed](assets-policy.md).

The log says what players will get and what was left out:

```
[morecars] not delivered to players: stream/banshee.zft: conflict: cars/stream/banshee.zft has the same name and came first
[island] not delivered to players: stream/old.ymap: it is a GTA V file, which GTA VI can't load; convert it to GTA VI's format
add-ons: 2 models, 1 texture file, 2 map files for the game to load, from cars, clothes, island
```

### The server's key

`assets: signed; server key 1a2b ...` in the log names the key players see. The secret is in `sixm-server.key` in the
server's folder, made on the first start. Keep it private and back it up (the server limits the file
to your account, and logs a warning when it can't): with a new one, every player is warned and
asked again. If it can't be read, the log says so and launchers don't load the add-ons.

### Conflicts

The game knows a file only by its name and type, so it can hold one `banshee.zft`. When two running resources have
different ones, the resource that started first keeps it, and the other's file is reported and not sent. If the first
resource stops, the other's file is used from then on. Restarting the first puts it behind the other: start order
decides. The same bytes under one name are not a conflict.

Two files with different names that define the same thing inside (say, one archetype in two `.ztyp` files) are not
noticed: SixM doesn't read the files' contents. A file with a name of the game's own is meant to replace it; the
client log counts those.

## How it is put in place

The launcher and the game share the [asset cache](assets.md#the-client-cache), so nothing is downloaded twice. The
files are prepared in `mods\sixm-cache`, with a list of names and checksums (`sixm-addons.txt`), and appear in
`mods\loose` with one rename. They are hard links to the cached files where the disk allows it, and copies (so twice the space)
where it doesn't. The launcher only
removes a `!sixm` folder that has its own list in it, and only changes it while the game is closed.

In the game, `sixm.log` has `add-ons: 5 of 5 files registered with the game (2 in place of its own)` once the mod loader
reports them. That comes from the loader's documented `vicerpf_stream_files` function.

## Testing

`cargo test -p revived-server --test addons` runs a real server with four resources and two players.
`revived-bot --addons <mods folder>` does what the launcher and the game do, without the game. In a live run on 2026-12-23
three bots joined one server with 10% packet loss on the game connection:

| Step | Seen |
| --- | --- |
| Two clean bots join | Each gets the same 5 files (13.2 MB); the server reports one conflict |
| One leaves | Its files are taken out; the other's stay |
| `stop cars` | The bot still playing says a restart is needed, and its files don't change |
| A third bot joins | It gets the 4 files in use now, with the other resource's `banshee.zft` |
| All leave | No files left in either mods folder |

The launcher window was driven on Linux against the same server the same day: it asked first and downloaded nothing until
**Load them**, placed the 5 files, took them out again when the game couldn't start (there is no VODKA there), and didn't
ask a second time. After the server's key was replaced, it warned and asked again.

To check in game: a replaced vehicle texture, a new prop with its `.ztyp`, a `.zmap`, replaced clothing, that all of it is
gone after leaving, and joining a second server with other add-ons.
