# Resource limits and resmon

One bad script shouldn't take the server down with it. SixM measures the time and memory every running server
resource uses, whatever it is written in (Lua, JavaScript, C#), shows them, warns about a resource that stays over
its limits, and then stops it. No protocol change.

The code is [`sixm-lua-core/src/budget.rs`](../../crates/sixm-lua-core/src/budget.rs); the server's side is
`enforce_limits` in [`server/src/scripting.rs`](../../server/src/scripting.rs).

## What is limited

| Setting | Default | Meaning |
| --- | --- | --- |
| `tick` | 10 ms | Average time the resource may take per server tick (50 ms), over a second. 50 or more is never exceeded. |
| `memory` | 64 MiB | What each of its runtimes may hold, and what all of them may hold together. |
| `action` | `stop` | `stop` warns and then stops it, `warn` only warns, `off` only measures. |
| `after` | 30 s | How long it may stay over before it is stopped. |

- **Warning.** After 5 seconds over a limit the server log says which resource, how much it uses and what is allowed.
- **Stop.** After `after` seconds it is stopped like the `stop` command does it, so resources that depend on it stop
  first. The log and the audit log say why. It stays stopped until the operator starts it with
  `ensure <name>`: scripts can't, not even by starting a resource that depends on it.
- **Short peaks are fine.** Seconds under the limit count back down, so a busy moment now and then is never punished,
  while a resource that is over most of the time is caught. The first load of a resource doesn't count.
  Restarting keeps the count, and loading again counts, so a resource can't escape by restarting itself.
- **Long ticks** caused by one resource don't count against the others: work per second is what matters, not per tick.
- **Required resources** (`required_resource`, `required_resources`) are never stopped this way, nor is anything they
  depend on. Their warnings repeat.
- **Memory** is over its limit when 90% is in use after a garbage collection (which runs only when a warning or a stop
  is due), or when a script failed because it ran out of memory in that second (an error that Lua or C# code caught itself doesn't count; JavaScript can't catch this one).
  C# collects in the background, so its memory is judged once the collection has finished, usually a second later.

This works on top of the [budgets of a single call](scripting.md#sandbox-and-budgets): a call still ends after 250 ms, and
memory past the limit is still refused at once. When a resource's threads and timers have taken 250 ms of one tick, the rest
of its due ones wait for the next tick, in order, so many slow threads can't add up to one long freeze.

## Changing limits

In `server.cfg`, the server console or a host's dashboard Console:

```cfg
resource_limit * tick=8 memory=96          # every resource without its own setting
resource_limit race tick=20 after=60       # one resource; the rest comes from *
resource_limit leaderboard action=warn
resource_limit race default                # back to *
resource_limit                             # list the settings
```

`tick` is 0.1 to 1000 (milliseconds, fractions allowed), `memory` 8 to 4096 (MiB), `after` 10 to 3600 (seconds). Changes apply
at once, except that a C# process keeps its memory limit until its resource restarts. The .NET heap never gets less than 16 MiB.
Settings made in the console last until the server stops; put them in `server.cfg` to keep them.

Only the operator can change limits: players can't, whatever their ACEs, and `ExecuteCommand` refuses `resource_limit`, so a
resource can't lift its own. Commands a resource runs from a file with `exec` are refused the same way.

## Seeing usage

To see which handlers and threads the time goes to, use the [profiler](profiler.md). Players see their client scripts with `resmon` in
[their own console](player-console.md#client-figures).

`resmon` in the server console lists running resources, the busiest first; `resmon <name>` shows one. Players need the ACE
`command.resmon`.

```text
resource                      ms/tick   max ms  budget       MiB   limit  state
heist-ai                        18.14    18.45      10       0.1      64  over its budget
leaderboard                      4.03     4.07      10      50.5      64  ok
chat                             0.00     0.00      10       0.2      64  ok
total (3)                       22.17                       50.8
```

`ms/tick` and `max ms` are the average and the longest tick of the last second. The [dashboard](dashboard.md)'s Resources page
shows the same numbers as bars against the limits.

**What time means.** It is wall time while the resource's code runs, natives included. When one resource calls another (an
event or an export), the time inside the call belongs to the resource that was called. On a machine that is itself overloaded,
time spent waiting for a processor counts too. For C# it is the time the server waits for the resource's process; threads the
C# code starts itself, and memory outside the .NET heap, aren't seen.

## Limits of this version

- Client scripts are measured by the same code but not shown, warned about or stopped yet.
- Memory that natives hold for a resource (HTTP bodies, key-value stores) isn't counted.
- Tested with real Lua, JavaScript and C# resources and the server binary, without the game. Not verified in game.
