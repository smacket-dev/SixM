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

## Tests

[server/tests/session/weapons.rs](../../server/tests/session/weapons.rs) drives the server with real links:
protocol 5 and 6 builds refused by name; hits under 20% loss with reordering landing exactly once with the server,
the target and an onlooker agreeing (four seeds), a fall reported by the target; kills, death credit within and past
10 s, the dead refused, early respawns refused; loadout gating and a stale report not undoing a script; a canceled
`weaponDamageEvent`, canceled and relayed explosions, a projectile, `sixm:playerDied`, the readers, and
`GiveWeaponToPed`/`RemoveWeaponFromPed`/`SetPedArmour` reaching the player. The bot follows the server's health,
logs deaths and respawns, and asks to respawn after `--respawn-after S`.

## Not yet

- The game client: applying Loadout, so weapons from scripts and [pickups](pickups.md) reach the player's hands, sending Loadout, Projectile and Explosion, applying Health and Respawn, and sending the weapon of
  its hits. Until then it applies Hit damage itself and others see the server's health.
- Damage to vehicles and the game's own peds through the server, and validating hits beyond range, rate and life
  (the cheat detection row).
- Verified in game.
