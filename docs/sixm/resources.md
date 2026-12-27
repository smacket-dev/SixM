# Resources and manifests

SixM reads resources the way FiveM's public
[introduction to resources](https://docs.fivem.net/docs/scripting-manual/introduction/introduction-to-resources/)
and [resource manifest reference](https://docs.fivem.net/docs/scripting-reference/resource-manifest/resource-manifest/)
describe them. The [`sixm-resources`](../../crates/sixm-resources) crate was written from those
two pages only and has no third-party dependencies.

Roadmap v0.4 item 1 is discovery and checking, and item 2 is starting and stopping
(see [Starting and stopping](#starting-and-stopping)). Item 3 runs server-side Lua: starting a
resource loads its `shared_scripts` and `server_scripts` (see [scripting.md](scripting.md)).
Client scripts and the JavaScript runtime come later.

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

Manifests are read declaratively, not run as Lua. A manifest is a list of
directives, each a name followed by Lua call arguments:

```lua
fx_version 'cerulean'
game 'gta6'
client_scripts { 'client/*.lua', 'ui.js' }
data_value('a', 2, true)          -- parenthesised calls work too
my_data 'one' { two = 42 }        -- chained calls add arguments
```

Values are strings (all Lua quote and long-bracket forms and escapes), numbers, `true`,
`false`, `nil` and tables. Comments work as in Lua. Anything that needs Lua to run is
refused with the line number: `local`, `if`, functions, assignments, variables,
concatenation and other operators, and `exports.x` style access. Manifests over 1 MiB and
tables nested more than 32 deep are refused.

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
| `this_is_a_map` | `'yes'` or `'no'`. Accepted for FiveM resources; map files load with the rest of `stream/` ([add-ons](addons.md)). |
| `dependency`, `dependencies` | Resource names. Missing dependencies and cycles block the resource and everything that needs it. |
| `lua54` | Warning only. It is deprecated in FiveM, and all Lua is 5.4. |
| `use_experimental_fxv2_oal` | Accepted; there is nothing to switch. |
| Any other key | Custom metadata, as in FiveM: `pizza_topping 'pineapple'`. A table argument is stored as JSON under `<key>_extra`. |

All values are also kept as metadata in source order, with plural keys stored under the
singular name (`client_scripts` becomes `client_script`), ready for a later
`GetResourceMetadata` equivalent.

### Paths and globs

Paths are relative to the resource folder; `\` is treated as `/`. Absolute paths and `..`
are refused, and `@resource/file` references to other resources work in script lines only. Files must exist and stay
inside the resource folder after links are followed. Globs follow the manifest page:
`*.lua` matches the resource folder only, `dir/*.lua` matches `dir` only, and `**/*.lua`
or `**.lua` match recursively. A glob that matches nothing is a warning. Globs do not
enter linked folders.

## Refused directives

These are FiveM directives SixM cannot honor yet. They are errors, not ignored, so a
resource never starts with part of its behaviour silently missing.

| Directive | Why |
| --- | --- |
| `provide` | Resource aliasing is not supported yet. |
| `data_file(s)`, `replace_level_meta`, `before_level_meta`, `after_level_meta` | The game can't add data files or level metadata. [Add-on files](addons.md) in `stream/` need none. |
| `server_only` | Not supported yet. |
| `escrow_ignore` | Asset escrow does not exist in SixM. |
| `node_version`, `clr_disable_task_scheduler` | FiveM runtime options with no SixM equivalent yet. |
| `convar_category` | Not supported yet. |
| `resource_manifest_version` | Deprecated in FiveM. Use `fx_version`. |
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
(`set`, `setr`, `sets`), ACE lines and `exec`; see [console.md](console.md). A failed line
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
- **What a failed reload preserves.** After `refresh`, `restart` and `ensure` refuse changes
  that fail resource discovery or dependency checks before stopping the running copy. If startup
  itself returns an error after teardown, the manager tries the previous manifest and restarts
  its dependents; it still reads script files from disk, so this is not a backup of edited source.
  A Lua or JavaScript script error is logged, but it does not fail resource startup. A malformed
  edit can therefore report `started` while leaving its handlers unavailable. Restore valid source
  and restart the affected resource. This starts fresh script state.
  **Remaining work:** validate JavaScript in its exact global-script mode without executing it.
- **Restart entry preparation.** Before stopping a directly restarted resource, the server reads
  the declared shared and server Lua and JavaScript entries for the target and the dependencies
  that its activation will have to start. Dependencies that will stay running are not reread.
  Preparation is bounded to 32 resources (including the target), 4,096 dependency edges, 256
  entries, 16 MiB per entry, and the smaller of 32 MiB or half the configured runtime memory budget
  in total. An isolated compiler checks Lua syntax; JavaScript is staged, not syntax-checked or run.
  A preparation failure leaves the live target and its dependents untouched. Host stdin
  `restart --check <name>` shares this check and shows the planned stop order without stopping
  or running scripts; it does not retain the preview's bytes. `ensure` of a running resource uses
  the same guard. Actual target activation uses the exact ordered entries prepared by that command.
  The same resource, entry and byte limits also cover already-running dependents that will
  stop and have a startable declaration in the latest scan. The guard checks their direct
  Lua entries before teardown, but discards those prepared bytes: dependent starts still
  read from disk normally. It does not prepare newly needed dependencies of those
  dependents or change fallback for blocked or removed declarations. Client entries,
  dynamically read files, modules and assets are not snapshotted. Startup and
  previous-copy fallback can still fail; this is not an atomic restart or source rollback.
- **Shutdown.** `quit` stops every resource, newest first, after players get the Bye.

For tests and tools, the crate's `Manager` runs the same commands. Its `Runtime` trait is
where a script runtime loads resources and releases their timers, handlers, exports,
commands and state bag handlers when a resource stops. The server uses the Lua runtime in
[`sixm-lua`](../../crates/sixm-lua) (see [scripting.md](scripting.md)).
