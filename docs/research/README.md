# Research notes

How GTA VI build 1.0.2.1 and its PC host behave, as far as SixM depends on it. These notes hold
addresses, hashes, layouts and measurements in the project's own words. They contain no game code or files.

| Note | Covers |
| --- | --- |
| [Game build facts](game-facts.md) | Addresses for the player, pools, camera, UI and map |
| [Host integration](larp-host.md) | When mods load, which thread to hook, sites the host already uses |
| [Player state and camera](player-and-camera.md) | Position, heading, velocity and view |
| [Ped pool](ped-pool.md) | Pool layout, and why borrowed peds don't work |
| [NPC tasks](npc-tasks.md) | Reading what an NPC is doing |
| [Native handlers](native-handlers.md) | Calling convention, aiming, density, police, vehicles, weather |
| [ScriptHookVI](scripthookvi.md) | Names and conventions documented by the third-party SDK |
| [Vehicle paint](vehicle-paint.md) | What is ruled out so far |
| [Network-object layer](network-layer.md) | Why the engine's own sync can't be used |
| [Pending-creation overflow](pending-set-overflow.md) | A vehicle-spawn freeze and its fix |

`tools/analysis/natdis.py` disassembles native handlers from your own copy of the game.
