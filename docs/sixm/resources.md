# Resources and manifests

SixM reads resources the way FiveM's public
[introduction to resources](https://docs.fivem.net/docs/scripting-manual/introduction/introduction-to-resources/)
and [resource manifest reference](https://docs.fivem.net/docs/scripting-reference/resource-manifest/resource-manifest/)
describe them. The [`sixm-resources`](../../crates/sixm-resources) crate was written from those
two pages only. The server builds it with Lua 5.4 (through `mlua`, MIT) for manifests that use the language; without that
feature it has no third-party dependencies.

Roadmap v0.4 item 1 is discovery and checking, and item 2 is starting and stopping
(see [Starting and stopping](#starting-and-stopping)). Item 3 runs server-side Lua: starting a
resource loads its `shared_scripts` and `server_scripts` and sends its client scripts to players (see
[scripting.md](scripting.md)).

## Checking a resources folder

```
cargo run -p sixm-resources --example check -- path/to/resources
```

It prints every problem, the start order and the blocked resources, and exits with
status 1 if there is any error.

## Folder layout

- Every folder under `resources/` is a resource, named after the folder, except folders
  named in `[brackets]`, which are categories. Categories can hold resources and other
  categories.
- A resource needs `fxmanifest.lua`. A folder without one is skipped with a warning.
  A folder with only the old `__resource.lua` is an error: rename it and add
  `fx_version` and `game`.
- Folders are visited in byte order of their names, so the result never depends on the
  file system. Folders starting with `.` (such as `.git`) are skipped.
- Resource names must be unique, ignoring ASCII case. Every copy of a duplicated name is
  blocked, since SixM cannot know which one was meant.
- Links that lead outside the resources folder are refused, and a link to a folder that
  was already loaded is not loaded twice.

## Manifest syntax

Most manifests are a list of directives, each a name followed by Lua call arguments:

```lua
fx_version 'cerulean'
game 'gta6'
client_scripts { 'client/*.lua', 'ui.js' }
data_value('a', 2, true)          -- parenthesised calls work too
my_data 'one' { two = 42 }        -- chained calls add arguments
```

Such a file is read without running anything. Values are strings (all Lua quote and long-bracket forms and escapes),
numbers, `true`, `false`, `nil` and tables. Comments work as in Lua. Manifests over 1 MiB and tables nested more than 32
deep are refused.

A manifest that uses the language, with variables, conditions, loops, functions or operators, runs as Lua 5.4:

```lua
fx_version 'cerulean'
game 'gta6'
for _, part in ipairs { 'core', 'jobs', 'shop' } do
    server_script('server/' .. part .. '.lua')
end
```

It runs in a sandbox of its own that is gone afterwards:

- It has Lua's own functions and `string`, `table`, `math` and `utf8`. It has no files, network, other code, environment,
  clock or random numbers, and no script functions such as `GetConvar`: using one is an error that names it. So the same
  manifest always means the same thing.
- It stops after 5 million instructions, half a second, 16 MiB of memory, 4,096 directives, 65,536 values or 4 MiB of text,
  and the resource is refused.
- What it lists is checked exactly like a plain manifest, paths included, and errors name the line that called the directive.

## Supported directives

| Directive | Rules |
| --- | --- |
| `fx_version` | Required, once. `cerulean`, `bodacious` or `adamant`. |
| `game`, `games` | Required. `gta6`, or `common` for resources that only use framework APIs. `gta5` and `rdr3` are refused with a hint. |
| `author`, `description`, `version` | One string each. Setting one twice is a warning; the last value wins. |
| `client_script(s)`, `server_script(s)`, `shared_script(s)` | `.lua` or `.js` files or globs. `@other/file.lua` runs a script of another resource, which becomes a dependency. |
| `export(s)`, `server_export(s)` | Global functions of the client or server scripts that other resources may call, up to 256. `exports('name', fn)` in a script wins. |
| `file`, `files` | Files or globs sent to players with the resource's `stream/` folder (see [assets.md](assets.md)). |
| `ui_page` | One file, which must also be listed in `files`, or an `http://` or `https://` URL. See [Browser UI](nui.md). |
| `loadscreen` | SixM v0.5: the same forms as `ui_page`; shown while the player joins ([Browser UI](nui.md)). |
| `loadscreen_manual_shutdown` | `'yes'` keeps the loading screen until `ShutdownLoadingScreenNui()`. |
| `loadscreen_cursor` | `'yes'` shows the mouse cursor over the [loading screen](nui.md#loading-screens). |
| `this_is_a_map` | Any value. Accepted for FiveM resources; map files load with the rest of `stream/` ([add-ons](addons.md)). |
| `dependency`, `dependencies` | Resource names. Missing dependencies and cycles block the resource and everything that needs it. |
| `provide`, `provides` | Names this resource stands in for, up to 32. Dependencies, exports, `GetResourceState` and `@name/file.lua` for a provided name reach this resource. A real resource of that name wins, and so does the first by name when several provide it. |
| `server_only` | Any value but `'no'` and `'false'` keeps everything of the resource on the server: players get neither its files nor its name. |
| `permission(s)` | ACE objects its scripts need, such as `command.ensure`. They are never given by the manifest: the console warns at the start about each one that `resource.<name>` doesn't hold, with the line that [grants it](permissions.md#resources). |
| `convar_category` | FiveM's settings page data. Checked and kept as metadata; SixM has no page for it. |
| `node_version` | Accepted with a warning: SixM has one JavaScript engine, with [its own versions of Node.js's modules](nodejs.md). |
| `escrow_ignore`, `clr_disable_task_scheduler`, `resource_manifest_version` | Accepted, sometimes with a warning, and without effect: nothing in SixM depends on them. |
| `lua54` | Warning only. It is deprecated in FiveM, and all Lua is 5.4. |
| `use_experimental_fxv2_oal` | Accepted; there is nothing to switch. |
| Any other key | Custom metadata, as in FiveM: `pizza_topping 'pineapple'`. A table argument is stored as JSON under `<key>_extra`. |

All values are also kept as metadata in source order, with plural keys stored under the
singular name (`client_scripts` becomes `client_script`), ready for a later
`GetResourceMetadata` equivalent.

### Paths and globs

Paths are relative to the resource folder; `\` is treated as `/`. Absolute paths and `..`
are refused, also when Lua put them together, and `@resource/file` references to other resources work in script lines only. Files must exist and stay
inside the resource folder after links are followed. Globs follow the manifest page:
`*.lua` matches the resource folder only, `dir/*.lua` matches `dir` only, and `**/*.lua`
or `**.lua` match recursively. A glob that matches nothing is a warning. Globs do not
enter linked folders.

## Refused directives

These are FiveM directives SixM cannot honor yet. They are errors, not ignored, so a
resource never starts with part of its behaviour silently missing.

| Directive | Why |
| --- | --- |
| `data_file(s)`, `replace_level_meta`, `before_level_meta`, `after_level_meta` | The game can't add data files or level metadata. [Add-on files](addons.md) in `stream/` need none. |
| Dependency constraints such as `/gameBuild:h4` | Only resource names are supported. `/onesync`, `/server:...` and `/native:...` are a warning: they say nothing about SixM. |
| `@other/file` in `files` or `ui_page`, or with a pattern | Only script lines may name another resource's file, one at a time. |

## Activation plan

A resource is blocked if it has an error, needs a missing or blocked dependency, or is part
of a dependency cycle (reported as `a -> b -> a`). The others get a start order in which
every dependency comes first, and ties are broken by name.

## Starting and stopping

The server reads resources when `sixm-server.toml` names a folder:

```toml
resources = "resources"     # "" (the default) turns resources off
server_cfg = "server.cfg"   # optional: console commands to run at boot (see console.md)
```

The commands are those on FiveM's
[server commands](https://docs.fivem.net/docs/server-manual/server-commands/) page. Type
them into the server console (its standard input) or put them in `server.cfg`, one per line:

| Command | What it does |
| --- | --- |
| `start <name>` | Starts the resource if it is stopped. |
| `stop <name>` | Stops the resource if it is started. |
| `restart <name>` | Restarts the resource if it is started. |
| `ensure <name>` | Restarts the resource if it is started, or starts it. |
| `refresh` | Rescans the resources folder so new and changed resources can be started. |

`start`, `stop`, `restart` and `ensure` also accept a category, such as `start [cars]`,
meaning every resource in that category folder at any depth. Command words ignore case.
`server.cfg` lines starting with `#` or `//` are comments. `server.cfg` also takes convars
(`set`, `seta`, `setr`, `sets`), ACE lines and `exec`; see [console.md](console.md). A failed line
is reported with its line number and does not stop the lines after it. Players can run these
commands from chat (`/ensure race`) when they hold `command.<name>`.

SixM rules, decided where FiveM's page says nothing:

- **Dependencies first.** Starting a resource starts its dependencies first, in the start
  order shown by the check example.
- **Dependents stop first.** Stopping a resource first stops every running resource that
  depends on it, newest first. Restarting does the same and then starts those dependents
  again.
- **Refresh changes nothing that runs.** A running resource keeps the copy it was started
  with until it is restarted. A resource deleted from the folder keeps running until it is
  stopped. A changed `fxmanifest.lua` takes effect after `refresh` and then `restart`.
- **All or nothing.** If a resource or a dependency started for it fails, every resource
  that command started is stopped again, and the command reports why.
- **A failed restart brings the working copy back.** Before `restart` or `ensure` stops anything, the server reads the
  new scripts of the resource, of the dependencies it will start and of the dependents that stop with it, and checks their Lua
  and JavaScript for syntax errors. A mistake refuses the restart, and what runs goes on untouched. If the new copy fails
  while it starts, everything it made is removed and the copy from before starts again **from the sources it was started
  with**, not from the edited files, and so do its dependents. The preparation is limited to 32 resources, 4,096
  dependency links, 256 scripts, 16 MiB per script, and in total the smaller of 32 MiB or half the runtime's memory budget.
- **What a restart doesn't undo.** A script that raises an error while it loads is logged and doesn't fail the
  resource, as in FiveM. A copy that came back starts with fresh script state. Files it sends to players or streams come from
  disk, so they are the edited ones until you restore them. Rows in a database and files written by scripts stay.
- **Nothing is left behind.** A stopped resource leaves no event handlers, exports, commands, threads, timers, pages, blips,
  entities, pickups or database calls. A test restarts one 500 times and watches the memory
  ([results](evidence/2026-12-27-resource-restarts.md)).
- **Looking first.** `restart --check <name>` on the server's own stdin runs the same checks and shows the stop order without
  stopping or running anything.
- **Shutdown.** `quit` stops every resource, newest first, after players get the Bye.

For tests and tools, the crate's `Manager` runs the same commands. Its `Runtime` trait is
where a script runtime loads resources and releases their timers, handlers, exports,
commands and state bag handlers when a resource stops. The server uses the Lua runtime in
[`sixm-lua`](../../crates/sixm-lua) (see [scripting.md](scripting.md)).
