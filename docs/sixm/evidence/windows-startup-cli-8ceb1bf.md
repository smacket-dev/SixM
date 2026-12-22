# SixM Windows startup CLI tests

The Windows startup CLI job
passed on 2026-12-17 UTC on its first attempt. The manual workflow selected
`startup-cli` on `main`; the exact-revision guard and checkout succeeded
for `8ceb1bfb3b47d1fcb9f9b3c299630a350489c416` (tree
`12255185fe7a321ee1676dd0e37d155a6b9d943c`).

```powershell
cargo +stable test --locked -p revived-server --test config_check --test startup_required_resource
```

- `config_check`: 1 passed, covering offline static validation without
  starting the server or echoing fixture values.
- `startup_required_resource`: 1 passed, covering the one-time required
  resource check on a real loopback server.
- Total: 2 passed, zero failed, ignored, or filtered. The workflow skipped
  the shared-crate/bot and server library/encoded-session steps.

This is hosted Windows evidence for the two server CLI tests only. It does
not verify the native client, game adapter, HUD, gameplay, or installation,
and it closes no acceptance gate.
