# Crouching, cover, sitting, drive-bys and weapon attachments

SixM v0.2, wire protocol 24. What a player does with their body and gun shows on the other players' screens. Wire
details are in [protocol.md](../protocol.md) ("Stance").

**Not verified in game.** The decisions and the network side have tests; the calls into GTA VI were only compiled for
Windows. See [What to check in game](#what-to-check-in-game).

## What syncs

| | How it travels | On the other players' screens |
| --- | --- | --- |
| Crouching | flag in every state | The body ducks while it stands, as soon as the flag changes |
| Cover | flag in every state | The body is put in cover at the player's spot. If it starts no cover task there or strays from the spot, it ducks |
| Sitting, leaning | `Sit`, the scenario type | The body starts the same scenario at the player's spot. If it doesn't start there, it stands |
| Drive-by | flag and aim in every state | The body draws the gun and aims out of the vehicle; shots start outside the door |
| Weapon attachments | `WeaponLook`, item hashes | The same items are given to the body once its gun is drawn |

Late joiners, players moved to another routing bucket and players whose game restarted get the current seat and
attachments from the server. The dead and players in vehicles never sit. A scenario a client script starts is synced
as a [script scenario](animations.md) and isn't reported a second time.

## Reading the local player

- **Cover.** GTA VI names "going into cover" and "aiming from cover" but nothing for simply being in cover. SixM
  remembers which of the player's tasks appeared on the way in, and cover lasts while one of them runs. If the task list
  can't be read, cover ends when the player walks off (over 1.8 m/s for 0.4 s).
- **Sitting** is the scenario the player's ped uses, once it has been the same for 0.3 s.
- **Attachments** are the inventory items that name the held weapon's key. This layout is an assumption from how
  weapon items are stored, not something the game documents. A wrong guess reports no attachments.

## Switches

`SIXM_POSTURES=0` turns off cover, seats and drive-bys on other players' bodies (in cover they duck). `SIXM_WEAPON_LOOKS=0`
neither reads nor applies attachments. A native this game build doesn't have turns off only what needs it, and attachments are off if the game's inventory routines differ from build 1.0.2.1.

## Known gaps

- A crouched player who walks shows upright: no native to walk crouched is known.
- A player in cover who aims stands up to aim on other screens, instead of leaning out.
- Blind fire from cover plays the shot without its animation.
- A body is given any item another player reports as fitted, if this game's item table has it and it is no weapon.
  Which item types are attachments isn't known, so nothing narrower is checked.
- No script natives for weapon components yet (`GiveWeaponComponentToPed` and the like).

## Tests

- `cargo test -p revived-server --test session stance::`: relay under 20% loss and reordering, late joiners, bucket
  moves, death, vehicles and floods, over the encoded wire.
- `cargo test -p revived --lib game::stance` and `game::handoff`: every decision that needs no game call.
- Bots: `revived-bot --stance crouch|cover|sit:HEX|drive-by --weapon HEX --weapon-look HEX,...`. Every bot logs what it hears
  of the others.

## What to check in game

One PC is enough: run bots as the other player, and read the local side from a bot's log.

1. Go into cover, stay 10 s, creep along the wall, aim out, walk off. The bot's log shows `in cover on` once and
   `off` within half a second of walking off.
2. `--stance cover` next to a wall: does the body press against it, facing the right way? In the open it should duck.
3. Sit on a bench and get up: the log shows `sits in scenario` and `got up`. Put that hash in `--stance sit:HEX` with
   the bot's `--circle` centre on the bench and `--speed 0`.
4. `--vehicle HEX --drive-from 5 --drive-to 60 --stance drive-by --weapon HEX --shoot-every 2`: gun out of the window,
   the body stays in its seat before, during and after.
5. Draw a gun with a suppressor and scope: the log shows `has [...]` with two hashes. Give those hashes to a bot
   with `--weapon-look` and look at its gun.
6. Change the area's host with NPCs around (two games): no crash, `outfit_state` shows `kept_ticks=` above 0.
