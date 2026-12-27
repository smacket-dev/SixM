# Native data

Names, hashes and argument types of GTA VI's script natives (build 1.0.2.1), and names of FiveM's functions to
compare with. [`tools/sixm/Import-Natives.py`](../../../tools/sixm/Import-Natives.py) writes both files;
[the parity list](../../../docs/sixm/natives.md) is made from them.

## Sources

| Source | Commit | Licence | Used for |
| --- | --- | --- | --- |
| GTA VI NativeDB from ScriptHook VI (`github.com/modpapi/scripthook-vi`, no longer online), as carried by [ViceHook](https://github.com/0x000NULL/vicehook) in `data/natives-1794606036.json` | `bcca2d1` | [CC BY 4.0](LICENSE-CC-BY-4.0.txt) | Names, hashes, types, confidence |
| [ViceHook](https://github.com/0x000NULL/vicehook)'s own names, `data/native-names.json` | `bcca2d1` | [MIT](LICENSE-MIT.txt), Copyright (c) 2026 Ethan Aldrich | Names the NativeDB lacks |
| [VI:MP](https://github.com/VI-MP/VI-MP): `tools/natives_vimp_names.json`, `tools/vimp_api_docs.json`, `tools/compat_report.py`, `docs/FIVEM-NATIVES.md` | `20f8e41` | GPL-3.0-or-later | Corrections and names it found itself; FiveM's function names |
| [argonz-dev/gtavi-natives-db](https://github.com/argonz-dev/gtavi-natives-db) | `720aec0` | [MIT](LICENSE-MIT.txt), Copyright (c) 2026 ARGONZ Dev | Comparison, and which controls exist (below) |
| ScriptHookVI SDK names, [`tools/shvi`](../../../tools/shvi) | | Its own terms | Comparison, and names no other source has |

`gta6-natives.json` is adapted from the NativeDB and stays under CC BY 4.0, apart from the names marked with another
`source`. That licence covers the database, not GTA VI or anything of Rockstar Games or Take-Two Interactive.

## Controls

Which of FiveM's control names GTA VI 1.0.2.1 has as `INPUT_<name>` comes from `docs/CONTROLS.md` in
[argonz-dev/gtavi-natives-db](https://github.com/argonz-dev/gtavi-natives-db) (MIT, as above). The names and numbers themselves are from FiveM's
public documentation. `ACTIONS` in [controls.rs](../../sixm-lua-client/src/controls.rs) holds the result. Not verified in game.

## Changes from the NativeDB

- Unnamed natives and all addresses (RVAs) are left out. Addresses belong to one build of the game. SixM finds
  natives by hash in the running game, behind its host build checks, and never needs them.
- VI:MP's corrections are applied, and names from ViceHook, VI:MP and the SDK are added where the NativeDB has none.
- `GET_VEHICLE_COLOURS` is left out: SixM's [own research](../../../docs/research/native-handlers.md) found that name wrong.
- `agree` and `differ` record what the other sources call the native. Agreement is weak evidence: VI:MP and argonz both
  started from the NativeDB.
- VI:MP's community-collected names are left out, because one of their origins states no licence.

`confidence` is the source's own grade. Only `verified-*` names were checked against the game's behaviour, by the
NativeDB's authors. SixM has checked none.
