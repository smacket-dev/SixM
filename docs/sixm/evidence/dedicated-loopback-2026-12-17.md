# SixM Linux dedicated server: clean-directory loopback

On 2026-12-17 UTC, a Linux server built from
`e54c63fa9066637aeed706b49975b63118567dcf` (tree
`7a42d6dc5e81ba73aac102bb095768e84f2a4678`) ran outside the checkout.
The matching protocol-8 bot included the opt-in `--local-bind` change;
its only changed file was `bot/src/main.rs` (blob
`7c3f21e9dc8e5797ac9852314018c8325e1cf4fa`). The server was unchanged.

```sh
cargo build --locked --offline -p revived-server -p revived-bot
cargo test --locked --offline -p revived-bot --bin revived-bot
```

Stage `target/debug/revived-server` as `server/sixm-server` in a fresh
directory, with `tools/sixm/sixm-server.example.toml` beside it. Stage
`target/debug/revived-bot` as `probe/revived-bot`. In a copy of the example
named `server/local.toml`, keep `bind = "127.0.0.1"`, set `port = 0`,
`assets = false`, `lobby = "local"`, and `directory = ""`; leave health,
dashboard and HTTP handlers off. In a second copy, `server/invalid.toml`,
replace the numeric port with the string `"not-a-port"`.

```sh
# Run these from the fresh folder root; the first should exit 2.
./server/sixm-server --config server/invalid.toml
./server/sixm-server --config server/local.toml
# In a second terminal at the same folder root, set PORT to the printed UDP port.
./probe/revived-bot --server "127.0.0.1:$PORT" --local-bind 127.0.0.1 --name dedicated-smoke --seconds 2
# Type quit at the server console after the bot exits.
```

The invalid config exited 2 with a port diagnostic and did not listen.
The valid server started on loopback UDP and printed its assigned port.
The bot joined, the server logged a loopback peer and normal Bye, and the
bot exited 0. The server accepted the console quit and exited 0. The bot
unit suite passed 15 tests, including explicit numeric IPv4 and IPv6
source addresses and rejection of mismatched address families. The option
uses an OS-assigned source port and applies to initial and later binds;
omitting it preserves the prior wildcard bind.

This was a staged binary and config smoke, not a release installation.
There was no remote deployment, Windows server run, first-time owner,
native client, game, or publication. Gates 02 and 18 remain open.
