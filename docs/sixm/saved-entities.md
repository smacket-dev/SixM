# Entities that survive a restart

A server script can have a vehicle, ped or prop it made saved. After the server stops, restarts or crashes, the entity is back with
its model, place, heading, routing bucket and [state bag](entity-sync.md#client-functions). This is a SixM extra: FiveM has no
function for it. **Not verified in game.**

Nothing is saved unless a script asks.

## Use it

```lua
local function parkedCar(key, model, x, y, z, heading)
    local car = SixM.GetSavedEntity(key)
    if car ~= 0 then return car end -- back from before the restart

    car = CreateVehicle(model, x, y, z, heading, true, true)
    while not DoesEntityExist(car) do Wait(0) end
    Entity(car).state:set('fuel', 65, true)
    SixM.SaveEntity(car, key)
    return car
end

CreateThread(function()
    parkedCar('garage:1', 'my_model', 100.0, 200.0, 30.0, 90.0)
end)
```

Always ask for the saved entity before making a new one. That is what keeps a restarted resource from making it twice.

| Function | What it does |
| --- | --- |
| `SixM.SaveEntity(entity, key)` | Saves the entity under a name of the resource's own. Returns false when it can't, and the log says why. |
| `SixM.GetSavedEntity(key)` | The entity saved under that name, or 0 |
| `SixM.GetSavedEntities()` | All of this resource's saved entities, as a table from key to entity |
| `SixM.ForgetEntity(entityOrKey)` | Stops saving it. The entity itself stays until the resource stops. |

They work in Lua, JavaScript and C#.

- The entities are there before the resource's scripts run, so `GetSavedEntity` works on the first line. As with a new entity, wait
  for `DoesEntityExist` before you read its place or state.
- A key belongs to one resource. Another resource can't see, change or take it, and only entities the resource made itself can be
  saved.
- A key names one entity. Saving another entity under it deletes the one it named before. If the server refuses to make the new
  one, what was stored under the key stays stored.
- State handlers on the server (`AddStateBagChangeHandler`) run with the values that came back.

## When an entity is saved

At once when you call `SaveEntity`, with the state set before and right after it, and then within 10 seconds of a change. The server also saves when the resource stops,
after its `onResourceStop` handlers, and when the server stops. After a crash or a power cut you can lose up to about 10 seconds of
changes.

| What happens | The saved entity |
| --- | --- |
| The resource or server stops, restarts or crashes | Comes back when the resource starts |
| A script deletes it, or its owner's game does | Is forgotten and doesn't come back |
| `SixM.ForgetEntity` | Is forgotten |
| The resource isn't there any more | Stays in the file until you clear it |

## What isn't saved

- What an entity plays, wears or hangs on: [animations and attachments](animations.md), and links between train cars.
- A vehicle's engine, lights and sirens. Its [damage, parts, plate, dents and fuel](vehicles.md#damage-parts-plates-and-fuel) are
  kept. Keep what matters in the state bag and apply it again.
- State set with replication off is saved too, but only the server ever sees it.
- Players, their peds, and entities that players' games made.

## Limits

| Limit | Value |
| --- | --- |
| Entities per resource | 256 |
| Entities on the server | 1024 |
| Length of a key | 64 bytes |
| Stored for one entity | 256 KiB |
| Stored for one resource | 4 MiB |
| Stored in total | 16 MiB |

## The file

All of it is in `sixm-kvp/sixm%2Fentities.kvp`, next to what resources save with [KVP](scripting.md#resource-kvp) and written the same
way: a change is added at the end with a checksum. If a save is cut short, by a crash or a full disk, the save before it counts. The
file is in every [backup](backups.md).

If the file is damaged, the server brings back every entity whose record is whole, says so in the log and keeps a copy of the damaged
file. The first is named `sixm%2Fentities.kvp.damaged`, and later ones end in `.damaged.2` to `.damaged.9`. If the disk is full, the server goes on, logs it and tries again.

The server console shows and clears what is stored:

```text
saved_entities                    how many each resource has
saved_entities clear my_resource  forgets a resource's saved entities
```

Don't let two servers use one `sixm-kvp` folder.

## Tests

`cargo test -p revived-server saved_entities` covers restarts, crashes, saves that are cut short, damaged files, and limits.
`cargo test -p revived-server --test session entity_scope` covers what late joiners get at 20% loss with reordering. `bot/soak/saved_entities.py` kills a busy server and starts it again
([results](evidence/2026-12-27-saved-entities.md)).

To check in the game: save a car with a state value, drive it somewhere, wait 10 seconds, restart the server and rejoin. One car should
stand where you left it, facing the same way, with its value.
