# Profiler

Records every call into a script, with its time: event handlers, thread steps, commands, exports, timers. It works for Lua,
JavaScript and C#, on the server and in the game, under the command names of FiveM's
[profiler](https://docs.fivem.net/docs/scripting-manual/debugging/using-profiler/). **Not verified in game.**

Type the commands into the server's console, or into the [player's console](player-console.md) for that player's client
scripts. On the server only the operator can use them, never players or scripts.

| Command | What it does |
| --- | --- |
| `profiler record 500` | Records 500 frames (up to 36,000). On the server a frame is a tick. |
| `profiler record 10s` | Records for 10 seconds (up to 300) |
| `profiler stop` | Ends the recording early |
| `profiler status` | What it is doing |
| `profiler view` | Sums up the last recording in the console |
| `profiler save <name>` | Saves it as a file. `profiler saveJSON` does the same. |

`profiler view` lists the calls that took the most time of their own, how often they ran, and what the profiler itself cost.

**Files** go to the `profiles` folder in the server's data folder, or `%APPDATA%\SixM\profiles` on a player's PC. They open in
`chrome://tracing`, [ui.perfetto.dev](https://ui.perfetto.dev) and [speedscope](https://www.speedscope.app). An existing file is
never overwritten. They hold resource, event and command names, not arguments.

## A script's own parts

```lua
ProfilerEnterScope('find a parking spot')
-- ...
ProfilerExitScope()
```

The part shows up inside the call that ran it. `ProfilerIsRecording()` says whether a recording runs. Up to 64 parts may be open
in each other, and any left open end with the call. All three functions do nothing while nothing records.

## Limits and cost

- A file holds the first 200,000 calls. Later ones still count in the summary, which says how many the file lacks.
- While nothing records, each call into a script costs one check.
- While it records, it measures its own time, leaves it out of the scripts' figures and reports it. In the worst case, a resource
  that does nothing but receive events with empty handlers, a call took 1.9 µs instead of 1.4 µs
  (`cargo test --release -p sixm-lua profiler_cost -- --ignored --nocapture`).
- A C# resource runs in a process of its own, so its figures include the way there and back.
- FiveM's `profiler saveJSON` formats and its built-in viewer page aren't offered, and native calls aren't listed one by one.

The code is [`profiler.rs`](../../crates/sixm-lua-core/src/profiler.rs).
