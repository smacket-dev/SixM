# SixM Windows headless tests

The Windows headless job
passed on 2026-12-17 UTC. The workflow verified and checked out
`93133d90e39b10b667d2ba09df44c9a466854584` (tree
`02702000cfeecc87d3bff3a7d07bae0e0539c5f7`).

```powershell
cargo +stable test --locked --workspace --exclude revived --exclude revived-server -- --skip refuses_internal_targets_without_connecting
cargo +stable test --locked -p revived-server --lib --test session -- --skip serves_over_tcp_on_loopback_only
```

- Shared crates and headless bot: 291 passed.
- Server library: 162 passed; encoded sessions: 132 passed.
- Total: 585 passed, zero failed. The workflow selectors filtered three tests:
  one shared-crate resolver test and two server interface-discovery variants.

This is hosted Windows evidence for the selected headless tests only. The job did
not build or test the native `revived` client, run the other server targets
(including the full supervisor suite), or verify the Windows game adapter, rendered
HUD, gameplay, or a fresh install. It does not close an acceptance gate.
