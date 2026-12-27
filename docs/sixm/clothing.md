# Clothing from scripts

Scripts can read what a player wears, dress them, and save an outfit. **Not verified in game.** All of it needs protocol 35.

GTA VI doesn't have FiveM's component, drawable and texture numbers. What a ped wears is a list of **items**, each with a
**variant** (its colour or pattern), and both are hashes. SixM's own functions work with those items. FiveM's functions work too,
once you say [what their numbers stand for](#fivems-numbers).

## Outfits

An outfit is plain data, so it fits in an event, a state bag, KVP, JSON or a database:

```lua
{
    { item = 0x1234ABCD, variant = 0x44E21C90 },
    { item = 0x2345ABCD }, -- without a variant: the plain one
}
```

`item` and `variant` are numbers, names to hash, or text such as `"0x1234ABCD"`. An outfit has 1 to 64 items and is the **whole** set of
clothes: what isn't in it comes off.

SixM has no list of the game's items. To find them, start the stock resource [`clothing-table`](stock-resources.md#clothing-table),
dress your character in the game and type `/outfit`. The items are then in the client's log.

## From the server

```lua
RegisterCommand('uniform', function(source)
    SixM.SetPlayerOutfit(source, { { item = 0x1234ABCD }, { item = 0x2345ABCD } })
end, false)
```

| Function | What it does |
| --- | --- |
| `SixM.SetPlayerOutfit(player, outfit)` | Dresses the player. Returns false if the player isn't there. |
| `SixM.GetPlayerOutfit(player)` | Returns the outfit, or nil while the game hasn't said, and whether a server script put it on. In JavaScript it is an array of the two. |
| `SixM.ResetPlayerOutfit(player)` | Takes it off. The player gets their own clothes back. |

They work in Lua, JavaScript and C#.

- **The server holds the outfit.** Everyone in the bucket sees it, also players who join later. It moves along to another routing
  bucket, and is put on again after a respawn, a new model or a reconnect in the same session.
- Another script's outfit takes its place: the last one counts. It stays when the resource that set it stops.
- **Items the game doesn't take** come off for everyone, and the server's log says which. If no item is left, or the player's game
  can't change clothes, the player keeps their own and the log says why. This is decided on the body the player has when the outfit
  is set. A later model may take fewer of the items, which is not reported.
- A player's game gets at most four outfits a second and the others see at most two, after three at once. In between only the newest counts.
- Leaving the server ends it. Save the outfit yourself to give it back at the next visit.

## From client scripts

For the player's own ped (`PlayerPedId()`) and peds that client scripts made:

| Function | What it does |
| --- | --- |
| `SixM.GetPedOutfit(ped)` | The outfit, or nil while it hasn't been read. Also works for other players' peds. |
| `SixM.SetPedOutfit(ped, outfit)` | Puts it on |
| `SixM.AddPedOutfitItem(ped, item, variant)` | Puts one item on. The same item in another variant is replaced. |
| `SixM.RemovePedOutfitItem(ped, item)` | Takes one item off |
| `SixM.ResetPedOutfit(ped)` | Gives back the clothes from before |
| `SixM.IsPedOutfitHeld(ped)` | Whether a server script's outfit is on the player |

The four that change something return true, or false when it can't be done. The log then says why.

- Other players see what a client script puts on the player.
- Client scripts can't change an outfit the server holds: the functions return false.
- It comes back after a respawn. After a new model it is gone, and so it is when the resource that changed it last stops.
- An item doesn't push off another one of its kind: take the old shirt off when you put a new one on.

## Save and load

```lua
-- client
RegisterCommand('saveoutfit', function()
    local worn = SixM.GetPedOutfit(PlayerPedId())
    if worn then SetResourceKvp('outfit', json.encode(worn)) end
end, false)

RegisterCommand('loadoutfit', function()
    local saved = GetResourceKvpString('outfit')
    if saved then SixM.SetPedOutfit(PlayerPedId(), json.decode(saved)) end
end, false)
```

A server that saves outfits players send should put a limit on their size. `SixM.SetPlayerOutfit` checks the form of what it is given and fails with an
error if it is wrong. The [`skinchanger` stand-in](stock-resources.md#skinchanger) for ESX saves the outfit with the character's looks,
but not one the server holds.

## FiveM's numbers

`SetPedComponentVariation(ped, 11, 5, 0, 0)` means "jacket 5" in GTA V's files and nothing in GTA VI. SixM doesn't guess. You say what
the numbers stand for, in `clothing-table/clothing.lua` or in any resource:

```lua
SixM.RegisterClothing({
    { component = 11, drawable = 15, items = {} },                          -- nothing worn there
    { component = 11, drawable = 5, items = { { item = 0x1234ABCD } } },    -- any texture
    { component = 11, drawable = 5, texture = 1, items = { { item = 0x1234ABCD, variant = 0x5678ABCD } } },
    { prop = 0, drawable = 2, model = 'my_ped', items = { { item = 0x2345ABCD } } },
})
```

- Components are 0 to 11 and props 0 to 13. An entry with the texture or the ped model wins over one without. A resource can have
  up to 50,000 entries with 16 items each, and calling the function again replaces them.
- Setting a number puts its items on and takes off what the other entries of that component put on.
- **A number without an entry changes nothing** and is written to the log once.
- Client and server each have their own table. A `shared_script` fills both, as `clothing-table` does.

| Side | Functions that use the table |
| --- | --- |
| Client | `SetPedComponentVariation`, `GetPedDrawableVariation`, `GetPedTextureVariation`, `SetPedPropIndex`, `GetPedPropIndex`, `GetPedPropTextureIndex`, `ClearPedProp`, `ClearAllPedProps`, `GetNumberOfPedDrawableVariations`, `GetNumberOfPedTextureVariations`, `GetNumberOfPedPropDrawableVariations`, `GetNumberOfPedPropTextureVariations`, `IsPedComponentVariationValid` |
| Server, on players' peds | `SetPedComponentVariation`, `SetPedPropIndex`, `ClearPedProp` |

`SetPedDefaultComponentVariation` gives the ped its own clothes back. `GetPedPaletteVariation` is always 0. Readers give what the worn
items match in the table: without a match, drawable 0 and prop -1.

## Clothes of new peds

The game makes a ped without clothes. When a script or the admin menu gives the player another model, and when a script makes a ped,
SixM asks the game for that model's usual outfit and puts it on a moment later.

## Not offered

- FiveM's collection functions and `SetPedRandomComponentVariation`: there is nothing in GTA VI for them to pick from.
- Hair, faces, make-up and tattoos.
- Clothes on [peds the server made](entity-sync.md).

## Tests

`cargo test -p sixm-lua-client --test outfit --test stock` runs the client side against a mock game.
`cargo test -p revived-server --test session outfits` runs the server side with several players at 20% loss with reordering: late
joiners, bucket moves, respawns, new models, two scripts at once, and forged and too many outfits. The game itself wasn't part of either.

## To check in game

1. `/outfit` with `clothing-table` started: the log lists items.
2. `SixM.SetPlayerOutfit` with some of them: the clothes change, and a second game sees it. `SixM.ResetPlayerOutfit` gives back all of the old ones.
3. Die and respawn, then change model with an outfit on: it comes back.
4. An outfit with a made-up item: the rest goes on, and the server's log names the item.
5. Change model with an outfit on, then go back to your own character: it wears its own clothes.
6. `SetPlayerModel` and `CreatePed` without any outfit: the ped is drawn with clothes, and no backpack is left in the air.
