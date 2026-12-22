# Your first offline server resource

Start from a SixM checkout with the repository's Rust toolchain already usable and its locked
dependencies cached. These steps don't install tools, fetch a client, or publish a resource.
Choose a **fresh** scratch directory outside your existing server and create an empty
`resources` folder inside it. Run these commands from the checkout, replacing the scratch
path and choosing `lua` or `js`:

```text
cargo run --locked --offline -p sixm-resources --example new_server_resource -- /path/to/scratch/resources hello lua
cargo run --locked --offline -p sixm-resources --example check -- /path/to/scratch/resources --target hello
cargo build --locked --offline -p revived-server
```

The generator refuses existing names and never overwrites a file. The validator exits zero when
`hello` is in the activation plan and nonzero when it is blocked or missing. Unrelated
problems remain visible; this checks only the selected target, not the whole folder or
whether script code runs.

To check that the same file will not be loaded by both the shared and server
entrypoint lists of one resource, opt in before starting it:

```text
cargo run --locked --offline -p sixm-resources --example check -- /path/to/scratch/resources --target hello --check-server-entrypoints
```

This compares resolved relative paths only within the exact selected resource.
An overlap exits nonzero and reports a count; remove the extra declaration,
keeping the path in `shared_script` only if it should also run on the client.
Repeated declarations within one role already deduplicate and do not count;
client-only and unrelated entrypoints are not compared. The check reads no
script contents and does not compile, execute or package a resource.

This opt-in mode uses bounded offline discovery for the containing manifest and
dependency graph. Use a stable, plain directory you control. For example, a
glob or linked input anywhere in that graph may make the layout unsupported,
even outside the selected resource. Missing and blocked targets do not pass.
The ordinary checker above still supports its usual discovery behavior.

To catch a Lua syntax typo before any resource starts, use the optional
compile-only checker:

```text
cargo run --locked --offline -p sixm-lua-core --example check_server_lua -- /path/to/scratch/resources --target hello
```

It uses the same vendored Lua 5.4 parser as the server. Only the exact target's
distinct, literal shared and server Lua entries are read, in shared-then-server
order. A syntax refusal identifies the entry by its one-based position without
printing filenames or parser excerpts. The checker does not run chunks, load
modules, check JavaScript or client-only scripts, or read dependency script
bytes. No selected Lua input is an error, not a pass. Syntax alone does not
prove startup, supported APIs, or script behavior.

The containing manifest graph still uses bounded literal offline discovery,
including necessary unrelated declarations. Use a stable, plain root you
control; missing, blocked or unsupported layouts are refused. This checker
limits selected inputs to 32 entries, 240 bytes per relative path, 1 MiB per
source and 4 MiB total, with a 16 MiB Lua allocator limit. These are work and
allocation limits, not a hard wall-clock guarantee.

When a handoff calls for an exact version label on one declared direct
dependency, check that label separately from activation eligibility:

```text
cargo run --locked --offline -p sixm-resources --example check -- /path/to/scratch/resources --target hello --expect-dependency-version helper V2.0+Local
```

This opt-in uses the same bounded literal offline graph. Both the target and
its exact direct dependency must be eligible. A different resource or a
transitive dependency cannot substitute. The label is compared byte for byte,
including case, against the dependency's manifest `version` value. Supply
1 to 64 ASCII letters, digits, dots, underscores, hyphens or plus signs,
starting with a letter or digit. No version ranges are interpreted. A missing,
blocked, undeclared, unversioned or mismatched dependency does not pass;
the two optional checks cannot be combined. This checks metadata only,
not dependency behavior, source identity, runtime compatibility or deployment.
It does not read script contents or change ordinary discovery.

In scratch, create a fresh `starter.toml` with:

```toml
bind = "127.0.0.1"
port = 0
resources = "resources"
assets = false
directory = ""
health_port = 0
dashboard_port = 0
```

From **scratch** start the checkout's `target/debug/revived-server` (on Windows,
`revived-server.exe`) with `--config starter.toml`. Port 0 asks the OS to pick a local port;
nothing needs to connect. After server readiness, type these into its console:

```text
ensure hello
hello_hello
```

The handler prints `starter version-one` tagged `[hello]`. Edit just the generated
`server.lua` or `server.js` string to `starter version-two`, then enter `restart hello` and
`hello_hello` again. You should see exactly one new version-two line and no version-one line.
Finish with `stop hello`, check that `hello_hello` is no longer registered, then enter `quit`.
This checks a valid local edit and isolated restart; it is not a release or client test.

The templates use the existing restricted `RegisterCommand` API with an operator-source
check. See the [scripting guide](scripting.md) for supported functions and
[resource guide](resources.md) for manifest fields and restart limits.

## Repeatable smoke

Build the two examples (`check` and `new_server_resource`) and the server with Cargo, all
`--locked --offline`. Then run from the checkout with Python 3 (standard library only):

```text
python3 tools/sixm/Test-ResourceStarter.py --starter target/debug/examples/new_server_resource --check target/debug/examples/check --server target/debug/revived-server
```

The smoke uses only fresh temporary folders and a child server on IPv4 loopback; it executes
both language templates, checks ordinary bad names and duplicate creation, validates each
manifest, and observes the command before and after restart and after stop.

## Compare a declared server-resource handoff

In two trusted, stable folders, a resource author and a host can compare the
declared bytes for one exact server resource and its dependencies:

```text
cargo run --locked --offline -p sixm-assets --example resource_handoff -- /path/to/author/resources hello
cargo run --locked --offline -p sixm-assets --example resource_handoff -- /path/to/host/resources hello --expect SHA256_FROM_AUTHOR
```

The first command prints a versioned SHA-256, resource count and file count.
The second exits nonzero if the host's declared handoff differs or cannot be
inspected. Compare the digest obtained independently from the author; a digest
does not establish who produced the files or whether they are safe to run.
The fingerprint includes relative category/resource placement, manifest bytes,
the declared direct server Lua/JavaScript entries and literal declared JSON,
TOML, CSV or text data, for the selected resource and its required dependencies
in activation order.

This Unix-only check uses bounded ordinary manifest discovery, which may read
other literal manifests to build the dependency graph, but reads and hashes no
unrelated script or data bytes. Use a plain resource root with no links or
aliases and do not edit it during checking. It refuses globbed layouts, selected
client/shared scripts, UI pages, and any selected implicit `stream` directory;
it limits the selected closure to 16 resources, 256 dependency edges, 128 files,
16 MiB total and 4 MiB per script/data file (1 MiB for each manifest).
It does not read undeclared inputs that scripts might load at runtime, create
or copy a package, run code, connect anywhere, or prove that the resource starts
or can be redistributed.

### Make a private local copy of that declared handoff

On Linux, compare against a fingerprint obtained independently and copy only those
declared bytes into a new private directory:

```sh
cargo run --locked --offline -p sixm-assets --example resource_handoff -- /path/to/author/resources hello --copy /path/to/private/restore-root --expect SHA256_FROM_AUTHOR
```

Use a trusted, stable source root and an existing plain parent outside that root.
The destination must be a new absolute path; its spelling must match the canonical
parent. The tool rejects links in that path, but cannot detect aliases made with
bind mounts. Use alias-free roots and don't edit either tree or its parents during
the operation. The command checks the expected
digest before creating the destination, retains only the bounded selected files,
preserves their relative layout, and verifies the copy before reporting success.
It requires directories to be created owner-only (0700) and regular files owner-only
(0600); it neither changes existing permissions nor overwrites existing files.

If it reports an incomplete destination, don't use that directory. A failed or
interrupted copy can leave a private partial directory; there is no automatic
cleanup, atomic publication, or durability guarantee. Only a successful final
verification indicates a complete copy. Treat both trees as sensitive: the digest
does not authenticate the source. The copy does not automatically include host
configuration or persisted state. Declared files are copied verbatim and may contain
sensitive data. Undeclared runtime inputs and client assets remain outside the
copy; the command does not run, install or distribute resources.

### Generated Lua handoff drill

The [Linux handoff fixture](../../tools/sixm/Test-StarterHandoff.py) links the
starter, manifest checker, compile-only Lua check, private resource copy and
private headless staging in one disposable author-to-host run. It scaffolds a
new Lua resource, verifies that a deliberately unfinished line is rejected
before any staging, corrects it, and independently verifies the declared
fingerprint on the fresh host. Unlisted and unrelated files stay with the
author. After staging it starts only the dedicated server on IPv4 loopback
from the standalone host folder, runs the resource's trusted console command,
and quits. The fixture never runs the bot binary.

Build all six binaries from the same trusted locked checkout. Follow the
[private staging guide](../../tools/sixm/HEADLESS-STAGING.md) for the two
plain, single-link server and bot binary inputs. Pass the actual source commit
from that same checkout:

```sh
python3 tools/sixm/Test-StarterHandoff.py \
  --starter /path/to/new_server_resource --check /path/to/check \
  --lua-check /path/to/check_server_lua --resource-handoff /path/to/resource_handoff \
  --server /path/to/revived-server --bot /path/to/revived-bot --source-commit SOURCE_SHA
```

This is a local Lua developer workflow, not a deployment, installer,
JavaScript syntax test, Windows or game test, or check of binary provenance.
