# Files for server scripts

Server scripts read and write files in their own resource's folder: Lua with `io` and `os`, JavaScript with
[`fs`](nodejs.md#files), both with `LoadResourceFile` and `SaveResourceFile`. One layer does the work for all of them, so the same
rules hold everywhere. The behavior follows FiveM's public [sandbox page](https://docs.fivem.net/docs/developers/sandbox/).
Client scripts have none of this. Not verified in game.

```lua
local f = assert(io.open('data/visits.txt', 'a+'))
f:write(os.date(), '\n')
f:close()

for name in io.readdir('@' .. GetCurrentResourceName() .. '/data'):lines() do print(name) end
```

## Paths

| Path | Where it leads |
| --- | --- |
| `data/x.txt` | This resource's folder |
| `@shop/data/x.txt` | The folder of the resource `shop` |
| `GetResourcePath('shop') .. '/data/x.txt'` | The same. `GetResourcePath` gives the full path of a resource's folder, or nil |

Everything else is refused with "Permission denied" (code 13): other folders, `..`, drive letters, network paths and, on Windows,
device names such as `NUL` and names that end in a dot or a space. JavaScript works out `folder/../file` first and then asks for
what is left. A link (or junction) in a resource's folder works while it leads to a place inside the folder. One that leads out is refused,
also when it is swapped in while a script is opening the file: each step is opened from the folder before it. Scripts can't make links.

Two more things are never reached, even if a resource's folder holds them: the server's own working folder, with its keys, config and
saves, and the file `server_cfg` names. Scripts also can't make or change `.dll` files, because C# runs outside the sandbox.

## Other resources' files

```cfg
# server.cfg
add_filesystem_permission shop read garage
add_filesystem_permission shop write garage
```

`write` is FiveM's. It lets `shop` read and change `garage`'s files, also with `SaveResourceFile`. `read` is SixM's addition and allows only
reading. Only the operator can run the command, not a script, and it holds until the server stops.

**Stricter than FiveM:** without a permission, `io` and `fs` don't read other resources' files either, where FiveM only refuses
writing. `LoadResourceFile` still reads any started resource.

## Lua

- `io.open` (modes `r`, `w`, `a`, with `+` and `b`), `io.lines`, `io.type`, `io.close`, and files with `read`, `write`, `lines`, `seek`,
  `flush`, `setvbuf` and `close`, as in Lua 5.4.
- `io.readdir(path)` gives a file whose lines are the names in the folder.
- `io.popen` runs nothing. `ls <folder>` and `dir <folder>` (with `/b` and `/ad`) are answered from the folder's list, as in FiveM. Any other
  command gives nil and code 13.
- `io.write`, `io.stdout` and `io.stderr` go to the server's log, one line at a time. There is no standard input.
- `os.remove`, `os.rename`; `os.nanotime`, `os.microtime`, `os.deltatime`, `os.rdtsc` and `os.rdtscp` for measuring time.
- `os.getenv` knows only `os` (`Windows` or `Linux`). `os.execute`, `os.tmpname` and `io.tmpfile` are refused.

## Limits

For each resource, and a restart doesn't reset them:

| What | Limit |
| --- | --- |
| Operations | 2,000 a second, 20,000 at once |
| Reading | 32 MiB a second, 256 MiB at once |
| Writing | 8 MiB a second, 64 MiB at once |
| Growth of the folders | 1 GiB while the server runs; every new file or folder counts as 4 KiB, and removing gives it back |
| Open files | 64 |
| One file | 64 MiB written piece by piece, 16 MiB read or written as a whole |
| One folder's list | 20,000 names |

Past a rate the call fails with "Resource temporarily unavailable" (`EAGAIN`). Files are read and written on the server's own thread:
keep large ones out of hot code. What a script reads counts against its [memory](resource-limits.md).

Code: [`folder.rs`](../../crates/sixm-lua-core/src/folder.rs) (one folder, on [cap-std](https://github.com/bytecodealliance/cap-std)),
[`files.rs`](../../crates/sixm-lua-core/src/files.rs) (who may use what, and limits),
[`luaio.rs`](../../crates/sixm-lua-core/src/luaio.rs) (Lua). Tests: `cargo test -p sixm-lua --test files` and `--test node`.
