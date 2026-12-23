# Pickups

SixM v0.2, protocol 26. Code: `server/src/pickups.rs`, `crates/sixm-lua/src/world/pickups.rs` (server functions),
`crates/revived-proto/src/pickup.rs` and `crates/sixm-lua-client/src/game/pickup.rs` (props in the game). Written from
FiveM's public native reference only.

## What FiveM does and what SixM does

In FiveM, `CreatePickup` is a client function: one player's game makes the pickup and the games decide who collected
it. In SixM **the server holds pickups**, in a routing bucket like everything else. Server scripts make them with
FiveM's names and arguments, the server decides who collects one and gives the reward, and the games only show a prop.
Players' games can't make, claim or remove one.

```lua
local gun = CreatePickup('PICKUP_WEAPON_PISTOL', 25.0, -10.0, 30.0, 0, 24, false, 'prop_example')
SetPickupRegenerationTime(gun, 60000)

AddEventHandler('sixm:pickupCollecting', function(sender, data)
    if IsPlayerAceAllowed(sender, 'no.guns') then CancelEvent() end
end)

AddEventHandler('sixm:pickupCollected', function(sender, data)
    print(GetPlayerName(sender), 'got', data.reward, data.amount)
end)
```

[pickup-example](../../resources/pickup-example/README.md) is a complete resource.

## Who collects one

A player collects a pickup when its own position report puts it within the pickup's radius (2 metres unless a script says
otherwise) and it is alive, on foot and has a use for it:

| Reward | Of no use when |
| --- | --- |
| Weapon, custom | never |
| Ammo | the player doesn't hold the weapon, or can't hold more ammo |
| Health, armour | it is full already |

The first report to reach the server wins. While scripts decide about one player, nobody else can claim the pickup. The
reward goes through the server's own [health and weapons](weapons.md), so late reports from the player's game
don't undo it, and the player gets it once however bad the connection is.

## Server functions (Lua, JavaScript and C#)

| Function | Does |
| --- | --- |
| `CreatePickup(pickupHash, x, y, z, p4, value, p6, modelHash)` | Makes a pickup in routing bucket 0 and returns its handle, 0 when the bucket is full. `modelHash` 0: nothing shows |
| `CreatePickupRotate(pickupHash, x, y, z, rotX, rotY, rotZ, flag, amount, p9, p10, modelHash)` | The same, turned by `rotZ` |
| `CreateAmbientPickup(pickupHash, x, y, z, flags, value, modelHash, returnHandle, p8)` | The same, gone for good once collected |
| `RemovePickup(pickup)`, `RemoveAllPickupsOfType(pickupHash)` | Takes it away |
| `DoesPickupExist(pickup)` | True until it is removed, also while it is collected |
| `HasPickupBeenCollected(pickup)` | True from when a player has it until it comes back |
| `GetPickupCoords(pickup)` | Where it lies |
| `SetPickupRegenerationTime(pickup, duration)` | It comes back this many milliseconds after it was collected (at most a day). 0, the default: it doesn't |
| `ForcePickupRegenerate(pickup)` | It comes back now |
| `GetWeaponTypeFromPickupType(pickupHash)` | The weapon a type gives, or 0 |

SixM's own:

| Function | Does |
| --- | --- |
| `SetPickupReward(pickup, reward, amount, weaponHash)` | What it gives: `weapon`, `ammo`, `health`, `armour` or `custom`. `ammo` without a weapon is for the one in hand |
| `SetPickupCollectionRadius(pickup, radius)` | 0.1 to 50 metres |
| `SetPickupRoutingBucket(pickup, bucket)`, `GetPickupRoutingBucket(pickup)` | Its [routing bucket](routing-buckets.md) |

**Types.** `PICKUP_WEAPON_<NAME>` gives `WEAPON_<NAME>` with `value` rounds (30 without one), `PICKUP_AMMO_*` ammo for the
weapon in hand (30), `PICKUP_HEALTH_*` health (100 points of 200) and `PICKUP_ARMOUR_*` armour (100). Pass the type as a name
or a hash. GTA V's types are known by their hash, so other weapons need the name. Any other type is **custom**: the
server gives nothing and scripts do the rest in `sixm:pickupCollected`.

A resource's pickups go when it stops. A routing bucket holds at most 512, collected ones included. A new one starts in
bucket 0, so that needs room too. Joiners receive pickups a few at a time: hundreds of them take several seconds on a slow
connection.

## Events

Both have the arguments `(sender, data)`. `data` has `pickup` (the handle), `pickupHash`, `reward`, `weaponHash` (for ammo,
the weapon that gets it), `amount`, `posX`, `posY` and `posZ`.

- **`sixm:pickupCollecting`** runs before a player gets one. `CancelEvent()` leaves it there, and that player isn't asked
  about again for a second. A pickup a handler removes or moves to another bucket isn't given either. A new
  `SetPickupReward` counts from the next collection.
- **`sixm:pickupCollected`** runs once the player has the reward. The handle of a `CreateAmbientPickup` no longer exists
  by then.

## On the wire and in the game

The server sends event 112 when a pickup can be collected and 113 when it can't any more, to every player of the bucket (see
"Pickups" in [protocol.md](../protocol.md)). A late joiner, or a player moving into the bucket, gets the ones lying there.

**The game doesn't take the reward yet.** GTA VI clients show pickups and collect them, but SixM's game client doesn't
apply the server's weapons, health and armour ([weapons.md](weapons.md#not-yet)), for `GiveWeaponToPed` just as
for pickups. Until it does:

- a weapon, health or armour pickup counts on the server, for scripts and other players, and the player's own game doesn't
  show it;
- the server doesn't know the game's own weapons, so an ammo pickup is only collected with a weapon in hand that the
  server gave too;
- health lost to falls doesn't reach the server, so a health pickup is only collected after another player's hit.

Custom pickups work in full: `sixm:pickupCollected` can do anything a script can.

The game makes a local prop for each pickup within 100 metres, the 64 nearest at most, frozen in place without a pickup
glow or spin. It uses the functions client scripts use for props. If a build check turns those off, the log says so once,
nothing shows, and the player still collects.

## What differs from FiveM

- These are server functions. Client scripts have none of them yet, so a FiveM resource that makes pickups in a client
  script must do so on the server.
- Placement and spin flags, `CreatePortablePickup`, `CreateMoneyPickups`, `GetPickupObject` and collection from a
  vehicle aren't there.
- Collection uses the position each player's game reports, like all player movement. The [anticheat](anticheat.md)
  watches for teleports, and a script can refuse in `sixm:pickupCollecting`.
- Pickups aren't kept across server restarts.

## Status

- **Tested:** [session tests](../../server/tests/session/pickups.rs) over the encoded wire (two players on one pickup at 20%
  loss with reordering, late joiners, buckets, timers, forged events), [script tests](../../server/tests/session/script_world.rs)
  in Lua and JavaScript, a C# call, and [props against a mock game](../../crates/sixm-lua-client/tests/pickup.rs). A
  live UDP run on one PC with three bots at 20% loss and 60 ms latency ran the example:

  ```
  server  [pickup-example] 5 pickups placed
  server  [pickup-example] Bob collected weapon 30
  Ann     pickups: 5 to collect: [3, 4, 5, 6, 7], then 4 to collect: [4, 5, 6, 7]
  Bob     Loadout { rev: 1, current: 0, weapons: [(453432689, 30)] }, then the same 4
  Late    the same 4
  ```

- **Not verified in game.** To check: the prop appears at the right place and height and stays put, it goes as someone
  collects it and comes back on time, and two players see the same pickups.
