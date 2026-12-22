# Manual server resource handoff on Linux

On 2026-12-17 UTC, the resource checker and server built from
`4c87f010c103e5767f971fd68d1a7e1d32ef2a64` (tree
`0263fadf355ffc35a4e0f6cf06e47dbeb3fd26d3`) ran separately from their
build checkout. The author and host were separate temporary directories
on the same Linux machine.

```sh
cargo build --locked --offline -p sixm-resources --example check
cargo build --locked --offline -p revived-server
```

In a fresh author directory, create plain folders `handoff_lib` and
`handoff_app`, each with `fxmanifest.lua` and `server.lua`. Use exactly
the following content, one LF at the end of each file:

```lua
-- handoff_lib/fxmanifest.lua (omit this comment)
fx_version 'cerulean'
game 'gta6'
server_script 'server.lua'
```

```lua
-- handoff_lib/server.lua (omit this comment)
print('HANDOFF_LIB_STARTED')
exports('tag', function() return 'dependency-ready' end)
```

```lua
-- handoff_app/fxmanifest.lua (omit this comment)
fx_version 'cerulean'
game 'gta6'
dependency 'handoff_lib'
server_script 'server.lua'
```

```lua
-- handoff_app/server.lua (omit this comment)
print('HANDOFF_APP:' .. exports['handoff_lib']:tag())
```

Create a separate, freshly owned host directory with no checkout. Copy
the server binary to it as `sixm-server`. Copy only the four files into
the corresponding subfolders of the host's `resources/`. Compare SHA-256
at both ends. An unrelated author marker was not copied.

```text
f3d7ef1451bb4e7f9718f0fdfaafebd1b780e0f499304580978e837291522f6d  handoff_lib/fxmanifest.lua
7cfe7619af5129c9b71d946c383bb805431dae1859cc5721c2a315f4dad3fdc9  handoff_lib/server.lua
29eab36ed7ef27ca723c838a5b615793a6f6798ecdb5802a8bbd855a96f0c239  handoff_app/fxmanifest.lua
623935e4e0e6fcc2c3ef6fd5c7697d3a3e08d54e2106c9e15a6c4f5913a92629  handoff_app/server.lua
```

The locked example checker, `check /path/to/host/resources --target handoff_app`,
exited 0 and listed `handoff_lib` then `handoff_app` in the activation plan.
Write a host-only `local.toml`:

```toml
bind = "127.0.0.1"
port = 0
assets = false
directory = ""
lobby = "local"
health_port = 0
dashboard_port = 0
resources = "resources"
```

From the host directory, run `./sixm-server --config local.toml`. Wait for
the local listener; enter `ensure handoff_app`. The server started the
dependency first, printed its marker, then printed
`HANDOFF_APP:dependency-ready` from the real export call. Enter
`stop handoff_app` and wait for the stop receipt before entering `quit`.
The server stopped the remaining dependency and exited 0.

This is a manual handoff of four known fixture files. It does not verify
an installer, arbitrary dynamic resource layouts, remote deployment, a
first-time operator, a release archive, or a native client. No acceptance
gate was closed.
