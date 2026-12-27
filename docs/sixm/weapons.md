# Weapons and damage

SixM v0.2, protocol 7. Code: [weapons.rs](../../server/src/weapons.rs) (rules and server wiring),
[scripting.rs](../../server/src/scripting.rs) (script events), [world.rs](../../crates/sixm-lua/src/world.rs) and
[natives.lua](../../crates/sixm-lua/src/natives.lua) (Lua functions). Wire format:
[protocol.md](../protocol.md#weapons-and-damage-sixm-v02-protocol-7-serversrcweaponsrs-docssixmweaponsmd).

Behaviour follows FiveM's public documentation (the server events page, the OneSync game events cookbook and the
native reference), never its source. Weapon, projectile and explosion numbers are GTA VI's own: SixM keeps no weapon
list and passes them through. A name given to a Lua function is hashed like `GetHashKey`.

## What the server decides

| | Who decides | Notes |
| --- | --- | --- |
| Health and armor | Server | A full bar is 200, armor up to 100. Hits from players change them on the server only (armor first). The player's game reports damage the server didn't see (falls, cars, the game's own peds); its healing is believed unless `health_strict = true`, which allows regeneration to 100 and corrects the rest. |
| Death | Server | A hit to 0 is a kill by the shooter. A death the game reports is credited to whoever hurt the player in the last 10 s, else to nobody. The dead take and deal no damage. |
| Respawn | Server | The dead player asks with where its game puts it; the server agrees after `respawn_delay_ms` (default 5000), at full health and no armor. |
| Weapons and ammo | Player's game, changed by scripts | The game reports its weapons; scripts change them and the server sends the player the new list. A stale report doesn't undo a script's change. Shots with a weapon the player doesn't hold are dropped; ammo is counted down per shot. Until a game has reported its weapons, only shots with weapons a script took away are dropped. |
| Shots, projectiles, explosions | Shooter's game, checked by the server | Range, rate and sanity checks, then scripts, then relayed to players near them. |

Players see the server's health, armor and life of everyone (in snapshots, and Health and Death events).

## Server settings

```toml
respawn_delay_ms = 5000   # 0..600000
health_strict = false     # true: players' own healing stops at natural regeneration
```

## Scripts

```lua
-- No friendly fire with the stun gun, and no explosions near the hospital.
AddEventHandler('weaponDamageEvent', function(sender, data)
    if data.weaponType == GetHashKey('weapon_stungun') and GetPlayerRoutingBucket(sender) == 0 then
        CancelEvent()
    end
end)

AddEventHandler('explosionEvent', function(sender, ev)
    if vector_length(vector3(ev.posX, ev.posY, ev.posZ) - vector3(300.0, -580.0, 43.0)) < 100.0 then CancelEvent() end
end)

AddEventHandler('sixm:playerDied', function(killer, weapon)
    local victim = source
    if killer ~= 0 then print(GetPlayerName(killer) .. ' killed ' .. GetPlayerName(victim)) end
end)

RegisterCommand('loadout', function(src)
    local ped = GetPlayerPed(src)
    GiveWeaponToPed(ped, GetHashKey('weapon_pistol'), 60, false, true)
    SetPedArmour(ped, 50)
end, true)
```

- **`weaponDamageEvent(sender, data)`** runs for every player-on-player hit before it lands; `CancelEvent()` drops it
  (no damage, no reaction in the target's game). `source` is the sender. `data` carries FiveM's field names:
  `weaponType` (signed hash), `weaponDamage`, `overrideDefaultDamage` (always true: the shooter's game sends the
  amount), `willKill`, `silenced`, `hitComponent` (the game's own number for the part hit), `damageTime` (the
  shooter's estimate of the server clock in ms), `hitGlobalId` and `hitGlobalIds` (the victim's ped network ID, which
  for a player's ped is the player's server ID: `NetworkGetEntityFromNetworkId(data.hitGlobalId)` gives its ped),
  and `damageType`, `damageFlags`, `hitEntityWeapon`, `hitWeaponAmmoAttachment` as 0 or false. FiveM's other,
  undocumented fields are left out.
- **`explosionEvent(sender, ev)`**: `explosionType`, `posX`, `posY`, `posZ`, `damageScale`, `cameraShake`,
  `isAudible`, `isInvisible`, `ownerNetId`. Canceled explosions are not relayed.
- **`startProjectileEvent(sender, ev)`**: `ownerId` (the sender), `weaponHash`, `projectileHash`,
  `initialPosition{X,Y,Z}` and `firePosition{X,Y,Z}` (both the launch point), `commandFireSingleBullet` (false).
  Cancelable.
- Each waits for the handlers until the next pass of the server loop; nothing else is delayed.
- **`sixm:playerDied(killer, weapon)`** is SixM's own (FiveM's `baseevents` resource reports deaths from players'
  games; it will run as-is once client scripts do). `killer` is 0 for no player.
- **Functions** work on players' peds (`GetPlayerPed`). `GetEntityHealth` and the other readers return the server's
  values as of the start of the pass, plus the script's own changes; other handles read as 0.
  `GiveWeaponToPed(ped, hash, ammo, isHidden, forceInHand)` adds ammo to a weapon already held; `isHidden` is
  ignored. `SetPedArmour` does nothing to the dead. `GetPedSourceOfDeath` returns the killer's ped, 0 for none.

## Guns on the back

SixM v0.2, protocol 25. Players see each other's long guns: rifles, shotguns, sniper rifles, machine guns, launchers. The
player's game says which of its weapons those are, since the server keeps no weapon list, and sends up to two when they
change. Once a game has reported its loadout, the server shows only guns in it. It tells the others in the routing bucket, gives
the list to late joiners, and takes a gun off when a script removes it, until a script gives
it back or the player finds another. Other games put the guns in the player's body's
inventory without drawing them, and GTA VI shows them on the body. The one in the player's hands isn't shown twice.

- Client scripts: `SixM.ShowBackWeapons(false)` takes this player's guns off its back for everyone until it is called
  with `true` or the resource stops. Guns stay hidden while any resource hides them.
- Server scripts: `SixM.GetPlayerBackWeapons(player)` returns the hashes.
- The game tells long guns by weapon group or English name; in another language a gun with an unknown group isn't shown.
- Code: [carry.rs](../../server/src/carry.rs), [back.rs](../../client/src/game/back.rs). Test with
  `revived-bot --back-weapons HEX,HEX`. Not verified in game.

## Grenades and rockets

The game client asks the game every frame whether the player launched a projectile, and sends its weapon, model, place and
speed (Projectile, protocol 7), so `startProjectileEvent` runs. Other games show it as a stand-in: an object of the same
model without collision that can't go off. It flies the same way, comes to rest on the ground, and goes when an explosion is
shown near it, or after 8 s in the air or 15 s on the ground. The explosion itself is told by the game that had it
([effects](effects.md#the-game-windows-client)).

- The message has no fall in it. What leaves slower than 40 m/s falls like a thrown thing, anything faster flies straight. A
  slow rocket or a fast launched grenade is drawn on the wrong path; where it explodes is still right.
- A projectile that another player's body launches in this game by itself is deleted.
- A thrown grenade also arrives as a shot. Other games don't play shots of a weapon that launched a projectile, as that
  could make a live grenade nobody owns. So a weapon's first shot by another player is drawn up to 250 ms late.
- What our grenade does to another player's body counts as our hit, also seconds after the throw.
- If the game's command for this is missing or names something that is no object, projectiles are off with one log line.
- At most 8 stand-ins fly at once. Other players' bodies don't play the throw.
- Code: [throws.rs](../../client/src/sixm/throws.rs) (tested without the game), [boom_game.rs](../../client/src/game/boom_game.rs),
  both ported from VI:MP. Not verified in game.

## In the game

The Windows client applies what the server decides and answers only once the game shows it. The decisions are in
[fighter.rs](../../crates/sixm-lua-client/src/fighter.rs), without any game call, so a mock game tests them. The calls are
the ones client scripts use ([script_game.rs](../../client/src/game/script_game.rs)). This runs with or without client
scripts.

- **Health.** The server's newest health is written once. Its revision counts as applied when the game reads that value
  back, and only then does the server believe the player's own health again. A hit is not taken off a second time in the
  game: its damage comes with the next health. The same or an older revision, as after a move to another routing bucket,
  changes nothing.
- **Armor** goes along, but never holds health up. If the game doesn't show it after three tries, it stays off, and the
  server's armor still protects the player.
- **Death and respawn.** A death the server decides is carried out in the game. When GTA VI brings the player back, the
  client asks the server for the respawn once a second, and reports the player dead until the server agrees.
  `SixM.RevivePlayer` gets the player up where it lies.
- **Weapons.** The game reports its weapons, their ammo and the one in hand when they change, at most every 300 ms (ammo
  alone once a second). A list from the server is compared with that report: what a script gave or took changes, and what
  the player found or fired since stays. Weapons given while the player is dead arrive with its next life.
- **Before the game's first report** the server sends no list. What scripts gave or took until then joins that report. After
  a restart of the game, the server's list wins.
- **Build checks.** Each group (health, armor, weapons, ammo, revive) is off when the game's code for it isn't what SixM
  knows. The log says so once, and the rest works. With health off, the game takes hits off by itself, as before.

Limits:

- A weapon or ammo the player finds at the same moment a script changes its weapons can be overruled by the server's list.
  An ammo gift no bigger than the shots of the last 300 ms can be taken for those shots, and any other can come with the
  shots that were still on their way.
- GTA VI keeps ammo by type, so two weapons of one type share it, and changing one changes the other.
- The game may refuse a weapon or cap its ammo. The next report then tells the server what the player really has.

**Not verified in game.** To check, on a server with `resources/pickup-example`:

1. `GiveWeaponToPed` and a weapon pickup put the weapon and its ammo in the player's inventory; `RemoveWeaponFromPed` and
   `RemoveAllPedWeapons` take it away.
2. `SetPedAmmo` shows in the game, up and down.
3. Health and armor pickups and `SetPedArmour` move the bars, and nothing else changes. The armor call was corrected
   without the game ([natives](natives.md)).
4. A hit by another player takes the same off in both games, once. A fall reaches the server.
5. A kill, GTA VI's own respawn and `SixM.RevivePlayer` leave the player alive in every game.
6. The log has no line that starts with `server health and weapons:`.

## Tests

[crates/sixm-lua-client/tests/fighter.rs](../../crates/sixm-lua-client/tests/fighter.rs) runs the client's side against the
mock game, also with each group off or without effect. [server/tests/session/fighter.rs](../../server/tests/session/fighter.rs)
connects mock games to the real server at 20% loss with reordering: every pickup reward, hits and falls, a kill, respawn and
revive, a gift during a death, scripts on both sides at once, changes before the first report, a bucket move, and a
restarted or reconnected game. Each ends with the server and the game holding the same. The mock game is simpler than GTA
VI: its weapons don't share ammo, and it takes a weapon at once.

[server/tests/session/weapons.rs](../../server/tests/session/weapons.rs) drives the server with real links:
protocol 5 and 6 builds refused by name; hits under 20% loss with reordering landing exactly once with the server,
the target and an onlooker agreeing (four seeds), a fall reported by the target; kills, death credit within and past
10 s, the dead refused, early respawns refused; loadout gating and a stale report not undoing a script; a canceled
`weaponDamageEvent`, canceled and relayed explosions, a projectile, `sixm:playerDied`, the readers, and
`GiveWeaponToPed`/`RemoveWeaponFromPed`/`SetPedArmour` reaching the player. The bot follows the server's health,
logs deaths and respawns, and asks to respawn after `--respawn-after S`.

## Not yet

- A projectile's fall and another player's throwing arm: see [projectiles](#grenades-and-rockets).
- Damage to vehicles and the game's own peds through the server, and validating hits beyond range, rate and life
  (the cheat detection row).
- Verified in game.
