# Contributing to SixM

Read the [plan](docs/sixm/PLAN.md) for scope and the [test guide](docs/sixm/TESTING.md) before you start.

## Ground rules

- **No game material.** Never commit game files or code, keys, saves, raw logs, or links to obtain the game.
- **No FiveM source.** Implement from FiveM's public documentation and observed behavior only.
- **No personal data.** Use `C:\Users\<user>` and `25.1.2.3` in examples. Keep tokens and webhook URLs out.
- Check the license of every new dependency and add it to [LEGAL.md](LEGAL.md).

## Pull requests

1. Keep each pull request to one change.
2. Add tests, then run `cargo test --workspace` and, for launcher changes,
   `cargo test --manifest-path launcher/Cargo.toml`. On Linux, add `--exclude revived` to skip the Windows client.
3. A wire change bumps `PROTO` and updates [the protocol reference](docs/protocol.md) in the same commit.
4. Update the feature's row in the [feature comparison](docs/sixm/FEATURE-PARITY.md) and
   [refresh the progress bar](docs/sixm/PROGRESS-SCORE.md).
5. Say what you checked in game. Write "Not verified in game" if you didn't.

Contributions are licensed under [GPL-3.0-or-later](LICENSE).
