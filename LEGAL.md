# Legal notices and disclaimers

Please read this before using, copying or sharing SixM. It says what SixM is and isn't, what this repository
holds and doesn't, and what you are responsible for. It is a plain description, not legal advice, and laws differ
from country to country.

## 1. Unofficial fan project, no affiliation

SixM is an unofficial, non-commercial fan project made by volunteers. It is **not affiliated with, endorsed,
sponsored, approved or supported by** Rockstar Games, Take-Two Interactive Software, Inc., Microsoft, Xbox or any of
their companies. Nothing here is official, and none of those companies is responsible for it. Please don't ask them
for help with it.

Several other GTA VI multiplayer projects use the name SixM, including sixm.win and getsixm.com. This project is
separate from all of them. They don't make, endorse or support it.

## 2. Trademarks

*Grand Theft Auto*, *GTA*, *Grand Theft Auto VI*, *Rockstar Games* and their logos are trademarks or registered
trademarks of Take-Two Interactive Software, Inc. *Xbox* and *Xbox Series X|S* are trademarks of Microsoft. Other
names are the property of their owners.

They appear here only to say which game and platform SixM works with (nominative use). The split 6, the SixM
wordmark and the README and social banners are original project artwork. See section 10 for code origins.

## 3. What this repository contains, and what it doesn't

The project includes source code (Rust, plus small Python, PowerShell and shell tools),
documentation, the launcher's artwork, and screenshots of SixM's own launcher and dashboard made with made-up
sample data.

**It does not contain, link to, or tell you where to find:**
- any game files: no executables, packages, scripts, models, textures, audio, video, text or save files from the game;
- any game code, in source, binary, decompiled or disassembled form;
- any leaked, pre-release, stolen or pirated material;
- any keys, licences, accounts, decryption or unpacking tools, or anything made to get around copy protection or
  access controls on a game or a console;
- gameplay recordings or screenshots.

**Information about the game.** To make two copies of the game agree, the documentation records facts observed while
the game runs: memory addresses and data layouts in one game version, numeric identifiers (hashes), the names of 816
script functions as published in the third-party ScriptHookVI SDK, the names, identifiers and argument types of about 4,100
script functions from public community databases ([sources](crates/sixm-natives/data/README.md); no addresses), and 1,112 map place names with coordinates for the
launcher's teleport presets. These are short factual references written in the project's own words and numbers. They
are not copies of the game's code or assets, and they are useless without the game.

## 4. What SixM does and doesn't do

- SixM is a **mod**: a DLL that the separate open-source program *VODKA* (or *larp*, the build it is forked from) loads, plus SixM's own server, test bot
  and launcher. It changes nothing on disk that belongs to the game. It only lets players' games exchange positions
  and events with each other.
- SixM's code was written independently by the project, for interoperability between players' games. It does not
  copy, decompile, decrypt, unpack or redistribute the game or any part of it.
- **It is not a way to get the game.** SixM does not provide, sell, share or help anyone obtain any copy of any
  game. Requests for game files, builds, dumps, keys or download links are not answered and are deleted.
- **It stays offline from official services.** SixM never connects the game to Rockstar Games, GTA Online, the
  Rockstar Games Launcher, Xbox network or any other official service, and it does not touch their servers, accounts
  or anti-cheat. Sessions run only on a server one of the players hosts.
- **It is not a cheat.** It doesn't work in, and isn't made for, any official online mode, and gives no advantage
  over players who don't use it.

## 5. Your responsibility

- Use SixM only with a copy of the game you have the legal right to use. **Do not use it with a pirated, leaked,
  stolen or otherwise unlawful copy.**
- You are responsible for following the laws where you live and any agreements you have accepted, including
  Rockstar Games' and Microsoft's terms of service. Some of those terms restrict modifying, reverse engineering or
  running a game outside the platform it was sold for. Read them and decide for yourself whether you may use SixM.
- If you host a session, you are responsible for who you let in and for the server's logs (see section 8).

## 6. Licence

SixM is free software: you can redistribute it and/or modify it under the terms of the **GNU General Public
License, version 3 or (at your option) any later version**, as published by the Free Software Foundation. The full
text is in [LICENSE](LICENSE). The licence covers SixM's own code and docs only. It gives no rights in the game or
in anyone's trademarks.

## 7. No warranty, no liability

SixM is provided **"as is", without warranty of any kind**, express or implied, including the implied warranties
of merchantability and fitness for a particular purpose (GPL-3.0, sections 15 and 16). It is unfinished test
software. It can crash, desync, damage or lose save files, or behave in ways nobody expected.

To the extent the law allows, the authors and contributors are **not liable** for any damage, loss or claim arising
from using, misusing or being unable to use SixM, including lost saves, data or time. Use it at your own risk, and
back up your saves first (the launcher's Saves page does this).

## 8. Privacy

- The launcher keeps its settings on your own PC (`%APPDATA%\SixM`; older installs: `%APPDATA%\ReVIved`). It never saves passwords.
- SixM has **no telemetry**. Nothing is sent to the project or to anyone else. Data goes only to the server you
  choose to join.
- The launcher's server list asks the servers you've joined or saved, and the ones on your own network, for their
  name and player count. A server answering sees your network address, as it would when you join.
- The launcher's update check (Settings > Updates, on by default, can be turned off) downloads the public release
  list of the SixM repository from GitHub (`api.github.com`), and a release's zip when you install it. GitHub
  sees your network address as with any download; the launcher sends nothing about you or your PC.
- SixM v0.5: a server's browser UI pages run in Microsoft Edge WebView2 on your PC, with their own profile folder
  (`%LOCALAPPDATA%\SixM\nui-profile`). A page can load pictures, fonts or scripts from the internet like any web
  page, and those sites see your network address. Pages can't reach services on your own PC (`localhost`), other
  resources' files or callbacks, your camera, microphone or location, or start downloads. WebView2 itself may
  send Microsoft diagnostic data under Windows' own settings.
- SixM v0.6: a server's moderators can ask your game for a screenshot of what you see. Your game shows a notice
  each time, and the picture goes only to that server, which keeps it on its host's PC for moderation
  ([docs/sixm/screenshots.md](docs/sixm/screenshots.md)). If SixM crashes, it writes a report next to its DLL with
  file paths, addresses, identifiers and tokens removed. It sends reports to a server only if you agree
  (`crash_reports = "ask"` by default: you type `/sixm_crash send`; `never` keeps them on your PC).
- A session server sees each player's chosen name, network address and in-game state. It can write these to its own
  log, and to a recording folder if its host turns that on. Those files stay on the host's PC.

## 9. Free, non-commercial

SixM is free. Nobody is paid for it, and it has no donations, ads, paid features, in-game purchases or
monetisation of any kind. Please don't sell it or put it behind a paywall.

## 10. Third-party work and credits

| Work | Licence | How SixM uses it |
|---|---|---|
| *ReVIvedMP* ([ReVIvedMP/ReVIved-MP](https://github.com/ReVIvedMP/ReVIved-MP)) | GPL-3.0-or-later | Original client, server, bot and launcher code from version 0.0.91 (commit `60ea182`). SixM is independently maintained. |
| *VODKA* (skuza-oss/vodka, a fork of larp) | GPL-3.0-or-later | The separate program that runs the game and loads SixM. Not included here. |
| *larp* (a fork of Marvisak's VIctory) | GPL-3.0-or-later | The program VODKA is forked from, and what ReVIvedMP ran on. Not included here, apart from a few small pieces of its data-reading code that were ported into ReVIvedMP (and so SixM) under the same licence. |
| An earlier GPL project of the same team (snotyep/team-workspace) | GPL-3.0-or-later | The loader's call-hook code was ported from it. |
| *xVIce* | GPL-3.0 | Its teleport code's method of finding position copies was ported (`client/src/game/trace.rs`), and it is the source of many recorded addresses. It credits the ProjectLeonida/mandy mod menu (GPL-3.0) for part of that work. |
| Darner / TrustNo1 | GPL-3.0 | Origin of the vehicle reads and call-hook code that larp ported and SixM ported from larp (`client/src/game/vehicle.rs`, `client/src/core/hook.rs`). |
| Kelvaroq launcher (Stellarr Studio) | GPL-3.0-or-later | Inspired the launcher's window layout. No code taken. |
| ScriptHookVI SDK | its own terms | Script function names referenced in the docs (section 3). No SDK code included. |
| GTA VI NativeDB from ScriptHook VI (`github.com/modpapi/scripthook-vi`, no longer online), via [ViceHook](https://github.com/0x000NULL/vicehook) (commit `bcca2d1`) | [CC BY 4.0](crates/sixm-natives/data/LICENSE-CC-BY-4.0.txt) | Names, hashes and argument types of script functions, changed and without addresses, in `crates/sixm-natives/data` and [docs/sixm/natives.md](docs/sixm/natives.md). The [data notes](crates/sixm-natives/data/README.md) list the changes. |
| [ViceHook](https://github.com/0x000NULL/vicehook) (Copyright (c) 2026 Ethan Aldrich, commit `bcca2d1`) | MIT ([notice](crates/sixm-natives/data/LICENSE-MIT.txt)) | Names it found for script functions the NativeDB lacks. How a clip is played: `client/src/sixm/anim_clip.rs`, ported from `menu/pages/animations.cpp` and `docs/research/animation-clips.md`. What the game's animation, task, scenario, attachment and rotation functions take, in `client/src/game/script_game.rs` and `net_game.rs`. |
| [VI:MP](https://github.com/VI-MP/VI-MP) (Copyright (c) the VI:MP contributors) | GPL-3.0-or-later | How games tell each other their explosions and projectiles, ported from commit `20f8e41`: `client/src/sixm/boom.rs` (from `client/boom.h`, `boomshield.h` and its test), `client/src/sixm/throws.rs` (from `client/throwsync.h` and its test), `client/src/game/boom_game.rs` (from `client/boom.h`, `polishsync.h` and `vimp.cpp`), the rule that tells one explosion once in `server/src/weapons.rs` (from `server/src/world.rs`), and the filter and blend times of a clip in `client/src/sixm/anim_clip.rs` (from `client/gear.h`). Each file says what was changed. Also corrections to script function names, and the list of FiveM functions the parity list compares with. The form a server shows while a player joins, `crates/sixm-nui/src/card.html`, ported from `client/joincard.html` at the same commit. |
| [VI:MP](https://github.com/VI-MP/VI-MP) (Copyright (C) 2026 the VI:MP contributors, commit `20f8e410`) | GPL-3.0-or-later | How a vehicle's dents are read and put on another (`client/dentsample.h`, `dentrestore.h`, `dentpacket.h`), its number plate (`client/localplate.h`) and the parts that fit it (`client/vehicle_shop.h`), in `client/src/game/car_parts.rs`, `client/src/sixm/dents.rs` and the limits in `crates/revived-proto/src/car.rs`. Each file says what was changed. |
| VISE (letilav0, commit `1aba18c`), through VI:MP | MIT ([notice](docs/sixm/licenses/vehicle-parts-MIT.txt)) | The number plate's layout and the game functions that write it, in `client/src/game/car_parts.rs`. |
| ViceHook's `src/vehparts.cpp` (Copyright (c) 2026 Ethan Aldrich, commit `a91d045`), through VI:MP | MIT ([notice](docs/sixm/licenses/vehicle-parts-MIT.txt)) | Asking the game which parts fit a vehicle, in `client/src/game/car_parts.rs`. |
| Kerosene's `src/vehmods.cpp` (Copyright (c) 2026 ACDevkit and Kerosene contributors, commit `317a47d`), through VI:MP | MIT ([notice](docs/sixm/licenses/vehicle-parts-MIT.txt)) | The layout of a vehicle's parts component, in `client/src/game/car_parts.rs`. |
| [vimp](https://github.com/Geckomacabre/vimp) (gecko-vimp, commit `c4a47fe`, Copyright (c) the vimp contributors) | GPL-3.0-or-later | The pointing gesture's settings (`point_params` in `crates/vimp-asi/src/game.rs`), which VI:MP ported and `client/src/sixm/anim_clip.rs` takes its upper-body filter from. |
| [gtavi-natives-db](https://github.com/argonz-dev/gtavi-natives-db) (Copyright (c) 2026 ARGONZ Dev, commit `720aec0`) | MIT ([notice](crates/sixm-natives/data/LICENSE-MIT.txt)) | Compared with the names above, and consulted for which controls the game has. No code or addresses taken. |
| DejaVu fonts | DejaVu font licence ([client/src/overlay/nametags/DejaVu-LICENSE](client/src/overlay/nametags/DejaVu-LICENSE)) | Font in the name-tag overlay. |
| [VIper runtime and layout](https://github.com/viper-community/viper/tree/e05638128b3624caecafd74a8b3d2145ba6bb59a) | GPL-3.0-or-later | Windows client integration, pinned in Cargo.lock. |
| [Lua 5.4](https://www.lua.org/license.html) (PUC-Rio) and [mlua](https://github.com/mlua-rs/mlua) | MIT | The server's Lua runtime for resources. Lua's source is fetched by Cargo (the `lua-src` crate) and built into the server. |
| [QuickJS-ng](https://github.com/quickjs-ng/quickjs) (Fabrice Bellard, Charlie Gordon, Ben Noordhuis, Saúl Ibarra Corretgé) and [rquickjs](https://github.com/DelSkayn/rquickjs) | MIT | The JavaScript runtime for resources (server and game client). QuickJS-ng's source ships in the `rquickjs-sys` crate, fetched by Cargo and built into the server and the client DLL. |
| [.NET](https://github.com/dotnet/runtime) (.NET Foundation and contributors) | MIT | The C# runtime for server resources (`crates/sixm-dotnet`, `dotnet/`). SixM's managed host and `SixM.Core.dll` use only the runtime's own libraries, no NuGet packages. Server operators install the .NET 10 runtime themselves; release archives carry only SixM's own assemblies. |
| [ureq](https://github.com/algesten/ureq), [rustls](https://github.com/rustls/rustls), [ring](https://github.com/briansmith/ring), [webpki-roots](https://github.com/rustls/webpki-roots) and [url](https://github.com/servo/rust-url) | MIT OR Apache-2.0 (ureq, url); Apache-2.0 OR ISC OR MIT (rustls); Apache-2.0 AND ISC (ring); CDLA-Permissive-2.0 (webpki-roots' root certificate data); Unicode-3.0 (ICU crates used by url); BSD-3-Clause (subtle) | Server scripts' outgoing HTTP and HTTPS requests (`crates/sixm-http`) and server update downloads. Fetched by Cargo and built into the server. rustls, ring and webpki-roots are also in the game client, the launcher and the bot, for files over HTTPS (`crates/sixm-assets/src/http.rs`). |
| [cap-std](https://github.com/bytecodealliance/cap-std) and its helper crates (Bytecode Alliance) | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | Keeps server scripts' files inside their resource's folder (`crates/sixm-lua-core/src/folder.rs`). Fetched by Cargo and built into the server and the client DLL. |
| [RustCrypto](https://github.com/RustCrypto) hashes and hmac (md-5, sha1, sha2, hmac) | MIT OR Apache-2.0 | Hashes for server JavaScript's `crypto` (`crates/sixm-js/src/node.rs`). Fetched by Cargo. |
| [Node.js](https://nodejs.org) | MIT | **No code taken or included.** The modules in `crates/sixm-js/src/node` answer to the names of Node.js's own and were written from its public documentation. |
| [mysql](https://github.com/blackbeam/rust-mysql-simple) and [mysql_common](https://github.com/blackbeam/rust_mysql_common) (Anatoly Ikorsky and contributors), [chrono](https://github.com/chronotope/chrono)'s clock, and [webpki](https://github.com/briansmith/webpki) (Brian Smith) | MIT OR Apache-2.0; ISC-style (webpki) | Server scripts' MySQL and MariaDB database (`crates/sixm-db`), with the TLS crates named above. Fetched by Cargo and built into the server. |
| [oxmysql](https://github.com/CommunityOx/oxmysql) | LGPL-3.0-or-later | **No code taken, read or included.** `resources/[sixm]/oxmysql` answers to its name and offers the functions its public documentation describes. |
| [webview2-com](https://github.com/wravery/webview2-rs) and [windows](https://github.com/microsoft/windows-rs) with windows-numerics (Rust) | MIT (webview2-com); MIT OR Apache-2.0 (windows, windows-numerics) | Bindings for the game client's browser UI (SixM v0.5, `client/src/sixm/nui/`), fetched by Cargo and built into the client DLL. |
| Microsoft WebView2 SDK loader (`WebView2Loader`, shipped inside the `webview2-com-sys` crate) | BSD-3-Clause (Microsoft Corporation) | Finds the installed WebView2 runtime. Linked statically into the client DLL on MSVC builds (as a DLL on GNU builds). A binary release must carry the SDK's `LICENSE.txt` notice; see [docs/sixm/nui.md](docs/sixm/nui.md#licence-and-redistribution). |
| [vicerpf mod loader](https://github.com/0x000NULL/vicerpf-modloader) and [format notes](https://github.com/0x000NULL/vicerpf) (Ethan Aldrich) | MIT | **Not bundled, downloaded or linked into SixM.** The launcher only opens the loader's releases page; players may install it themselves for servers' [add-ons](docs/sixm/addons.md). SixM follows the published file layout and calls the loader's documented function; no code was taken. |
| Microsoft Edge WebView2 Runtime (Evergreen) | Microsoft Software License Terms | Draws resources' browser UI pages. **Not bundled or redistributed:** SixM uses the copy that comes with Windows 11 and nearly every Windows 10 PC, and turns the browser UI off with a log line where it's missing. SmartScreen reputation checks are turned off for these pages, so page addresses aren't sent to Microsoft. |
| [jpeg-encoder](https://github.com/vstroebel/jpeg-encoder) (Volker Ströbel) | (MIT OR Apache-2.0) AND IJG | Encodes moderation screenshots in the game client (SixM v0.6, `crates/sixm-lua-client/src/captures.rs`), fetched by Cargo and built into the client DLL. Its forward DCT is ported from mozjpeg and the IJG JPEG library: **this software is based in part on the work of the Independent JPEG Group.** The IJG code is copyright (C) 1991-2020 Thomas G. Lane and Guido Vollbeding. |
| Rust crates (egui/eframe, serde, toml, zip, image, rfd, windows-sys, argon2, sha2, chacha20poly1305, getrandom and others) | MIT and/or Apache-2.0 (see each crate) | Libraries the programs are built with, fetched by Cargo. Not included here. |
| [opus-rs](https://github.com/restsend/opus-rs) (a pure-Rust port of the [Opus](https://opus-codec.org/) reference implementation, libopus) | BSD-3-Clause | Voice encoding and decoding (`crates/sixm-voice`, SixM v0.3) in the game client and the bot. Fetched by Cargo. Not included here. |
| [cpal](https://github.com/RustAudio/cpal), dasp_sample and the `windows` crates | Apache-2.0 (cpal); MIT OR Apache-2.0 (the others) | Microphone and speakers for voice (WASAPI) in the game client. Fetched by Cargo. Not included here. |
| Rust crates ed25519-dalek, x25519-dalek and curve25519-dalek ([dalek-cryptography](https://github.com/dalek-cryptography/curve25519-dalek)) | BSD-3-Clause | Player identity keys and join signatures, server keys and encrypted sessions (SixM v0.3), and server update signatures (SixM v0.6), fetched by Cargo. Not included here. |
| Rust crates [zlib-rs](https://github.com/trifectatechfoundation/zlib-rs), [constant_time_eq](https://github.com/cesarb/constant_time_eq) and [zopfli](https://github.com/zopfli-rs/zopfli) | Zlib (zlib-rs); CC0-1.0 OR MIT-0 OR Apache-2.0 (constant_time_eq); Apache-2.0 (zopfli) | Used by the zip crate for server update archives (SixM v0.6) and in the launcher, fetched by Cargo. Not included here. |

The launcher's notices are in [launcher/NOTICE.md](launcher/NOTICE.md).

## 11. Rights holders

If you hold rights in something and believe it appears here without permission, **tell us and it will be taken down
promptly. No formal notice is needed.** Open an issue titled **"Rights holder request"** saying what it is and where
it is (a file, a line or a commit is enough). We will remove it and, where needed, from the history too. You can
also use GitHub's own DMCA process.

---

*Last reviewed 2026-12-13 (SixM). These notices describe the project in good faith. They are not legal advice, and they do
not guarantee that using SixM is lawful everywhere or for everyone.*
