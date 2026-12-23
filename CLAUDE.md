# Working on SixM

SixM is an independent GTA VI multiplayer framework for PC targeting VODKA and larp ([game hosts](docs/sixm/hosts.md)).
Read [the roadmap](docs/sixm/PLAN.md) and [host notes](docs/sixm/vodka-facts.md).
The goal is FiveM parity as close to 1:1 as GTA VI allows (see the parity target in the plan).
Implement from FiveM's public docs and behavior, never its source. Check dependency licenses.

## Repository

- Use `origin` (smacket-dev/SixM) and `main`. SixM controls its own releases, protocol and priorities.
  There is no external sync workflow.
- Keep the repository free of task boards, agent logs and session notes. Record plans in the roadmap and
  dated test results in `docs/sixm/evidence/`. New guides go in `docs/sixm/` and the [docs index](docs/README.md).
- Preserve authorship, license notices, safety comments and test history. See [LEGAL.md](LEGAL.md).
  Use SixM names in player-facing output. Keep legacy crate names, file detection and
  environment fallbacks working until a migration is tested.

## Engineering

- Check host build assumptions before reading game state. Document unsafe operations and
  their safety conditions. Disable unsupported features safely on mismatches.
- Version protocol changes and test compatibility or explicit rejection of mismatched builds.
- Run `cargo test --workspace` for core changes and `cargo test --manifest-path launcher/Cargo.toml`
  for launcher changes. Distinguish bot tests from verified play on separate PCs.
- Release archives use `SixM-<workspace version>-sixm.<revision>.zip`. The launcher has
  its own version. See `tools/sixm/Build-Release.ps1`.

## Never commit

Game files, game code, keys, saves, links to obtain the game, personal paths, real IPs,
tokens or webhook URLs. Use `C:\Users\<user>` and `25.1.2.3` in examples.
