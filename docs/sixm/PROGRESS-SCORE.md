# Full-scope progress score

One number for how far SixM is from the full v1.0 scope in the [roadmap](ROADMAP.md).
It is computed from documents already kept up to date, so anyone can repeat it:

```
python3 tools/sixm/progress_score.py                       # score HEAD
python3 tools/sixm/progress_score.py --ref main --base main~1   # what a merge changed
python3 tools/sixm/progress_score.py --readme                  # refresh the README bar
```

The progress bar under the [README](../../README.md) banner shows this score. It sits
between `sixm-progress` markers, draws `branding/progress.svg`, and is refreshed by a PR
whenever the score changes.

## Check the progress bar

Run from the repository root. The scorer reads the parity table and ledger from
`--ref` (default `HEAD`). Staged and unstaged edits are invisible to `HEAD`.
`--check` reads both outputs from that same snapshot without writing files.
It exits nonzero for missing, duplicate or reversed markers, unreadable files,
or a stale README block or SVG. It checks rendering only. Review the evidence
separately.

To prepare a PR, stage the intended edits first. Keep unrelated changes out of
the two output files. In a shell, render from the index, stage the outputs and
check the resulting tree before committing.

```sh
set -e
tree=$(git write-tree)
python3 tools/sixm/progress_score.py --ref "$tree" --readme
git add -- README.md docs/sixm/branding/progress.svg
tree=$(git write-tree)
python3 tools/sixm/progress_score.py --ref "$tree" --check
```

`--readme` writes working files and cannot be combined with `--check`.
After committing, run `python3 tools/sixm/progress_score.py --ref HEAD --check`
on the final merge candidate. Repeat if the candidate changes.

## Method

**Score = 80% parity + 20% acceptance ledger.**

- **Parity (80%).** Every capability row in [FEATURE-PARITY](FEATURE-PARITY.md) has equal
  weight. Its credit comes from the first word of the evidence column:

  | Level | Credit | Meaning |
  | --- | --- | --- |
  | Open | 0 | No working equivalent |
  | Partial | 0.2 | Some of the behavior exists |
  | Code | 0.4 | Implemented and tested in code, end-to-end proof open |
  | Local | 0.6 | Observed working in game on one VODKA PC |
  | Verified | 0.8 | Row's remaining proof done on one PC (bots, in game) |
  | Done | 1.0 | Row closed with separate-PC or release evidence |

- **Ledger (20%).** Each of the 25 gates in the [v1.0 acceptance ledger](ROADMAP.md#v100--stable-acceptance-ledger)
  has equal weight. A gate counts once its row gains a third column starting with
  `Closed`, `Passed` or `Done` and a link to dated evidence. Local links resolve
  relative to `ROADMAP.md` and must name a regular tracked file in the scored Git
  tree. The scorer ignores query strings and fragments and decodes URL escapes
  in the path. It recognizes simple HTTPS report links offline without fetching them.
  Reviewers verify the report
  date, build and result. Today every gate is open.

Equal row weights keep the method simple to audit. Rows already scale with how much of
FiveM an area covers (joining and the shared world have more rows than the SDK).
Production readiness needs proof, not only code, so code alone earns at most 40% of a row
and the last 20% of the total needs release evidence.

## Limits

The score moves only when FEATURE-PARITY or the ledger changes. A merge that adds code
without updating its parity row does not count until the row is updated, which keeps the
comparison honest. An unknown evidence word stops the script so a new level gets a weight
here first.
