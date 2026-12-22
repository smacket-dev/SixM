# Vehicle paint

What is known about how GTA VI 1.0.2.1 stores a car's paint. Open: no source of the body colour has been found.

## What the sources say (no game run yet)
- **No colour natives we can name.** The 816 ScriptHookVI SDK names (`tools/shvi/shvi_native_names.json`)
  have no `GET/SET_VEHICLE_COLOURS` or `..._EXTRA_COLOURS`. GTA VI hashes differ from GTA V's (e.g.
  SET_VEHICLE_ENGINE_ON is `0x3465D18749B305EB` here), so V's hashes can't be reused.
- **VIper (pinned `e056381`) models a car's look as two things:**
  1. **Customisation items**: hashes, each with a slot id, listed as "allowed" on the vehicle's appearance
     component and "installed" in a container on it (`engine::vehicle_custom_items` / `vehicle_installed_custom_items`).
     VIper's doc calls them "paint, mod, or variation item". The SDK calls the same natives "recipes".
  2. **A tint RGB** in the drawable's shader parameters (`+0x154`, f32 x3), written by `0xF572D40E6E37C972`
     (VIper: SET_VEHICLE_TINT_RGB; SDK: `_SET_ENTITY_MATERIAL_TINT_RGB`). VIper: "which painted surface it colours is
     not confirmed yet".
- **Name conflict to settle:** VIper says `0xBAF45734DD937C4E` = ADD_VEHICLE_CUSTOM_ITEM and `0xF8D9720AB9633C40` =
  REMOVE; the SDK says `0xF8D9…` = ADD_VEHICLE_RECIPE and `0xBAF4…` = REMOVE_VEHICLE_RECIPE. Opposite.
  Related SDK names: IS_VEHICLE_RECIPE_SET `0x49332DB0E89E355E`, IS_RECIPE_AVAILABLE_FOR_VEHICLE `0x2A3EF9B7C56C783A`.

## So the 4 paint indices probably don't exist as such
A car's paint is most likely one or more installed items in a paint slot, maybe plus the tint. Then the wire needs
**item hashes** (u32 each) and possibly the tint RGB, not 4 indices. Until the probe below says which, real clients
keep sending `colours: None` (the receiver keeps the car's own paint, nothing breaks).

## Probe (in the client, off by default)
`REVIVED_PAINT_PROBE=1` logs, every 2 s, for the local player's car or the nearest car within 15 m:
model, tint RGB, installed items with their slot, and the allowed items per slot, as ` paint=[...]` on the
dedicated report line. `=2` also, once per car after 4 s, sets the tint to 255,32,32 and installs the first allowed
item that isn't installed using VIper's ADD hash, then reads back after 3 s (`write: tint_readback=… add_0xBAF4=…`).
Source: `client/src/game/paint.rs`.

## Results
### Item hashes on a spawned car
- Spawned car: appearance component yes, **installed items 0**, 131 allowed items in 12 slots
  (`0:3, 1:28, 2:57, 3:8, 4:17, 5:3, 6:9, 8:2, 15:1, 19:1, 36:1, 86:1`).
- Tint before any write: **255,0,143** (likely a default/unused value). `SET_VEHICLE_TINT_RGB` 255,32,32: read back
  exactly. Screenshots don't show the body, so the visual effect is still unconfirmed.
- `0xBAF45734DD937C4E` with allowed item `8599923f` (slot 86): **not installed, and the allowed list lost it**
  (131 -> 130, slot 86 gone). So VIper's "ADD" hash removes; the SDK's name (REMOVE_VEHICLE_RECIPE) is right.
- The local player ended up in the spawned car (own=true): the cpt3 spawn point is the car's spot.

### Test 2: the SDK's ADD `0xF8D9720AB9633C40` on a parked car
- Parked car d1978a5c (not ours): installed 0, 162 allowed in 12 slots; the save's own car bc7992d1 also installed 0.
- **Every car reads tint 255,0,143 before a write**, parked or spawned: the tint looks like an unused/default
  material parameter, not the body colour.
- `0xF8D9…` with slot-2 item `1448f05f`: not installed, allowed list unchanged (162).
- So neither VIper's installed-items reader nor the tint shows a car's paint. Real paint lives elsewhere.

### Test 3: shader parameters (+0..0x200 as f32) of 8 cars, 5 models (3 of model 916c3935, 2 of efc40711)
Fields that differ between cars (all others equal on all 8):
- `+0x4c..+0x60` (6 small floats, 0..0.26) and `+0x68` (0.55..0.97): per car, also within one model. Wear/dirt-like.
- `+0x140` = `+0x1cc` = `+0x1d0` = `+0x1d4` (one value 0.37..0.76, repeated 4x): per car. A grey level (paint
  brightness?) or dirt.
- `+0x124..+0x12c`: 0.122/0.118/0.114 on 7 cars, 0.200/0.165/0.133 on the save's own car: an RGB.
- `+0x198` (2.07..3.23), `+0x19c`/`+0x1a0` (small integers 0, 1, 2), `+0x1a4` (0.08..0.17): per car.
- `+0x1e4..+0x1ec` and `+0x1f0..+0x1f8`: **two RGB triples** set on 3 cars (e.g. 0.594,0.594,0.402 then
  0.128,0.128,0.128), zero on the rest. The best candidate for primary/secondary paint colours.
- `+0x1fc`: 0.13/0.196 on two cars.
Nothing is proven yet: the screenshots didn't show the cars. Next: a close-up job that copies one car's
`+0x124..+0x200` onto the spawned car and screenshots it before and after.
If these are paint, `VehicleState.colours` as 4 indices doesn't fit; the wire would carry two RGB triples
(6 bytes) plus maybe the brightness value.

### Test 4: writing +0x1e4..+0x1f8 on the player's car (spawned bc7992d1)
- 22 writes (red, then blue), every one `write_ok`, but **each read 2 s later was back to all zeros**: the game
  rebuilds this block itself (per frame or per draw), so it's derived state, not where paint is kept.
- The car is plainly red in the screenshots while its +0x1e4/+0x1f0 triples read zero (a86-03 and a86-04), so those
  triples aren't the body colour either.
- Left as candidates for an index-style paint: `+0x19c`/`+0x1a0` (0, 1, 2 per car) and `+0x198`. The block being
  rebuilt means the real source is upstream (the vehicle's own instance data or its recipe set).

## Status
Real clients keep sending `colours: None`; the receiver keeps each car's own paint. Paint sync needs more RE
(find what fills this block, e.g. a write breakpoint in a debugger). Parked as
low priority after the gameplay sync work.
