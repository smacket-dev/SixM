<p align="center">
  <img src="docs/sixm/branding/banner.png" alt="SixM: multiplayer for GTA VI on PC" width="100%">
</p>

<!-- sixm-progress:start -->
<p align="center">
  <b>Progress to v1.0: 26.4%</b><br>
  <img src="docs/sixm/branding/progress.svg" alt="26.4% complete" width="100%">
</p>
<!-- sixm-progress:end -->

<p align="center">
  <img alt="Windows 10 / 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-BA401C?style=for-the-badge&labelColor=11131E">
  <img alt="Runs on VODKA and larp" src="https://img.shields.io/badge/runs%20on-VODKA%20%7C%20larp-BA401C?style=for-the-badge&labelColor=11131E">
  <img alt="Written in Rust" src="https://img.shields.io/badge/written%20in-Rust-BA401C?style=for-the-badge&labelColor=11131E&logo=rust&logoColor=white">
  <img alt="License: GPL-3.0-or-later" src="https://img.shields.io/badge/license-GPL--3.0--or--later-35394D?style=for-the-badge&labelColor=11131E">
</p>

<p align="center">
  <b><a href="https://smacket-dev.github.io/SixM/">Website</a></b> &nbsp;·&nbsp;
  <b><a href="https://github.com/smacket-dev/SixM/releases">Releases</a></b> &nbsp;·&nbsp;
  <b><a href="docs/README.md">Documentation</a></b> &nbsp;·&nbsp;
  <b><a href="docs/sixm/PLAN.md">Roadmap</a></b> &nbsp;·&nbsp;
  <b><a href="CONTRIBUTING.md">Contributing</a></b> &nbsp;·&nbsp;
  <b><a href="LEGAL.md">Legal</a></b>
</p>

**SixM** is an open-source multiplayer framework for GTA VI on PC. Run your own server, script it in Lua,
JavaScript or C#, and build custom game modes the way you would on FiveM.

> [!WARNING]
> SixM is experimental. The features below describe the development version on `main`. Most are tested with automated clients and have not yet been verified in game.
> The [feature comparison](docs/sixm/FEATURE-PARITY.md) shows the evidence for each one, and
> [known issues](docs/sixm/KNOWN-ISSUES.md) lists the current limits.

## Features

| | |
| --- | --- |
| **Shared world** | Players, vehicles, NPCs, weapons, animations, interiors, weather and time, with separate worlds on one server |
| **Scripting** | FiveM-style resources with server scripts in Lua, JavaScript and C#, client scripts in Lua and JavaScript, state bags, events and exports |
| **Interfaces** | Browser-based UI, map blips, markers, key mappings and loading screens |
| **Server tools** | Web dashboard, in-game admin menu, permissions, bans, allowlist, join queue, cheat detection and scheduled restarts |
| **Launcher** | Server browser, favorites, invite codes, hosting, save backups, updates and rollback |
| **Voice** | Proximity voice, channels and per-player volume |

| Launcher | Server dashboard |
| :---: | :---: |
| ![The SixM launcher's Quick Join screen](docs/sixm/branding/screenshots/launcher.png) | ![The SixM server dashboard's player list](docs/sixm/branding/screenshots/dashboard.png) |

## Get started

**Play or host.** Download the latest test build from [Releases](https://github.com/smacket-dev/SixM/releases) and
follow the [setup guide](tools/sixm/START-HERE.md).
You need [VODKA](https://github.com/skuza-oss/vodka) or larp, and your own copy of the game. Players on
[both can share a server](docs/sixm/hosts.md). Every player and the server must use the same SixM build.

**Write scripts.** Read the [scripting guide](docs/sixm/scripting.md), then start from an example in
[`resources/`](resources).

**Build from source.** Install [Rust](https://rustup.rs). The game client builds on Windows only; the server and
test clients also build on Linux.

```sh
cargo build --release -p revived-server -p revived-bot      # server and test client
cargo test --workspace --exclude revived                    # tests without the game client
```

The [test guide](docs/sixm/TESTING.md) covers Windows builds, packaging and in-game checks.

## Repository layout

| Path | Contents |
| --- | --- |
| [`client/`](client) | Game client and overlay |
| [`server/`](server) | Dedicated server and web dashboard |
| [`launcher/`](launcher) | Windows launcher (its own Cargo workspace) |
| [`crates/`](crates) | Networking, protocol, script runtimes, voice, assets and directory |
| [`dotnet/`](dotnet) | C# script runtime |
| [`resources/`](resources) | Stock resources and examples |
| [`bot/`](bot) | Automated test client |
| [`tools/`](tools) | Packaging, test and analysis scripts |
| [`docs/`](docs/README.md) | Guides, references and roadmap |
| [`site/`](site) | Project website |

Some packages keep the `revived` prefix from the project SixM is based on.

## License and credits

SixM is licensed under [GPL-3.0-or-later](LICENSE). It is based on
[ReVIvedMP](https://github.com/ReVIvedMP/ReVIved-MP) 0.0.91 and maintained independently. See
[LEGAL.md](LEGAL.md) for credits and third-party notices.

SixM is an unofficial fan project. It is not affiliated with Rockstar Games, Take-Two Interactive, Microsoft or
Cfx.re, contains no FiveM code and never connects to official game services. It provides no game files, keys or
download links.
It is also separate from other GTA VI multiplayer projects named SixM, including sixm.win and getsixm.com.
