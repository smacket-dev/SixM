# Vehicles: engine, lights, sirens, boats, aircraft and trains

SixM v0.2, wire protocols 11 and 25. Road vehicles already synced their transform, seats, colours and damage; every
vehicle now also syncs its engine, headlights, indicators and siren. Boats,
helicopters, planes, blimps and trains now also sync what makes them that kind of vehicle: landing gear, rotor
and propeller speed, VTOL nozzles, the engine, a boat's anchor, and a train's track, direction, cruise speed,
station stops and carriages. Behaviour follows FiveM's public docs for OneSync vehicles and the server natives
named below, not its source. Wire details are in [protocol.md](../protocol.md) ("Vehicle classes").

## What syncs

| Vehicle | State | Where it comes from |
| --- | --- | --- |
| Any vehicle | Engine on or off, headlights, high beams, indicators, siren and whether it makes a sound (protocol 25) | The engine and siren as the driver's game reads them; headlights, indicators and a muted siren as a script there set them (GTA VI names no reader for those) |
| Plane | Landing gear (deployed, closing, opening, retracted, broken), engine, propeller speed, VTOL nozzle position | `GET_LANDING_GEAR_STATE`, `GET_IS_VEHICLE_ENGINE_RUNNING` on the owner's game |
| Helicopter, blimp | Rotor speed, engine, main and tail rotor health, tail boom | Engine reader; rotor speed is sent as full while the engine runs (no rotor reader is named for GTA VI yet) |
| Boat | Anchor, engine | The anchor as the owner's scripts last set it (no anchor reader is named yet) |
| Train | Track, carriage index, its engine, direction, cruise speed, station stops | The owner's scripts and reports; carriages link to their engine by network ID |

- **A player's own vehicle** carries this in its `PlayerState` (13 more bytes, flag bit 12), so passengers and
  everyone in range see the pilot's gear and rotors with the same interpolation as the vehicle itself.
- **Network vehicles** (made by scripts or networked by a game) carry it in the `NetVehicle` event. Only the
  current owner may report it, under its ownership epoch. The server keeps the newest copy, sends it on at most
  once a tick to everyone else in the routing bucket, gives it to late joiners right after the entity's spawn
  (engines before carriages), and keeps it through an owner change, so the next owner of a helicopter in the air
  carries on with its rotors turning. A delayed report from a previous owner is refused.
- **Trains.** A carriage names its engine; the server drops a link to anything that isn't another live vehicle
  of the same bucket, and carriages lose their link when the engine is deleted or moved to another bucket.
  Receivers rebuild the train front to back (`NetView::train`).

## Engine, lights and siren

- **Engine.** A car whose driver turned the engine off stands with its engine off for everyone. A copy that moves faster
  than 3 m/s keeps its engine on, because the game brakes a car whose engine is off.
- **Siren.** A siren that flashes without sound is a silent siren, whether a script muted it or the driver did. Only
  vehicles that have a siren show one.
- **Headlights** left to the game (`SetVehicleLights(vehicle, 0)`) follow each player's own game, so a driver's own
  headlight switch isn't seen by others yet. Lights set by a script are.
- **The next driver** of a vehicle keeps the lights the last one had until something changes them.

Players use them through the stock [`vehiclecontrols`](stock-resources.md#vehiclecontrols) resource, or through your own.

## Who owns an aircraft

The driver of any [network vehicle](entity-sync.md#who-owns-an-entity) becomes its owner. For aircraft the server looks further.

A networked aircraft belongs to whoever flies it, as an aircraft moves too fast for anyone else's game to simulate. When
a player takes the pilot's seat, the server gives them the nearest network aircraft of that model within 15 m. It looks for
5 seconds, so flying past a parked one takes nothing. The server must know that the vehicle is an aircraft, from its
owner's game or from the type in `CreateVehicleServerSetter`. Passengers never get it, and a second player who claims the same seat doesn't take it from the
first. `NetworkGetEntityOwner` names the pilot, and the state in the table above carries over. The aircraft stays with
its last pilot after landing, until someone else flies it or they leave. A pilot's game
can't delete an aircraft a server script made. A script that gives it to someone else during a
flight wins until the next one.

## Righting a tipped-over vehicle

`SetVehicleOnGroundProperly(vehicle)` puts a vehicle back on its wheels where it is, facing the same way.
`GetEntityUprightValue`, `IsEntityUpsidedown` and `IsEntityUpright(entity, angle)` tell whether it needs it. Only the
player who drives a vehicle, or was the last to, can right it: a copy of another player's vehicle follows its driver.
The stock `/flip` command does this with checks for distance, speed and time.

## Fast movement

Aircraft go faster than road vehicles, so cheat detection has its own limit for them: `ac_aircraft_speed`
(default 250 m/s), for players whose state says they're in a plane, helicopter or blimp and for 8 s after they
leave one (a pilot who bails out keeps the plane's speed for a while). The class is the player's own report:
a lie buys the aircraft limit and no more, and the teleport check still applies. See [anticheat.md](anticheat.md).

## Script functions

Server (Lua and JavaScript), from FiveM's server native reference:

- `CreateVehicleServerSetter(model, type, x, y, z, heading)`: `type` is `automobile`, `bike`, `boat`, `heli`,
  `plane`, `submarine`, `trailer` or `train`, and now names the vehicle's class for every player (the server
  can't tell it from a model, as FiveM's docs note for `CreateAutomobile`). An unknown type is an error.
- `GetVehicleType`, `GetLandingGearState`, `GetIsVehicleEngineRunning`, `GetHeliMainRotorHealth`,
  `GetHeliTailRotorHealth`, `GetHeliRearRotorHealth`, `IsHeliTailBoomBroken`, `GetTrainCarriageEngine`,
  `GetTrainCarriageIndex`, `GetTrainTrackIndex`, `GetTrainDirection`, `GetTrainCruiseSpeed`,
  `DoesTrainStopAtStations`, `GetTrainForwardCarriage`, `GetTrainBackwardCarriage`, `IsTrainCaboose`.
- Lights and siren (protocol 25): `IsVehicleSirenOn`, `IsVehicleSirenAudioOn`, `GetVehicleLightsState` (whether the
  vehicle is known, then lights and high beams as 1 or 0) and `GetVehicleIndicatorLights` (0 none, 1 left, 2 right,
  3 both).
- SixM's own: `GetHeliBladesSpeed` (0..1), `GetVehicleFlightNozzlePosition`, `IsBoatAnchored`.

They read what the vehicle's owner (or `CreateVehicleServerSetter`) reported: before that a vehicle has no type
(`GetVehicleType` returns nil) and the readers return FiveM's defaults.

Client (Lua and JavaScript): `ControlLandingGear`, `GetLandingGearState`, `SetHeliBladesFullSpeed`,
`SetHeliBladesSpeed`, `SetVehicleFlightNozzlePosition`, `GetVehicleFlightNozzlePosition`, `SetBoatAnchor`,
`IsBoatAnchored`, `SetVehicleEngineOn`, `GetIsVehicleEngineRunning`, `SetTrainSpeed`, `SetTrainCruiseSpeed`,
`SetTrainStopsForStations`, `GetTrainCarriageIndex`, `IsThisModelAPlane`, `IsThisModelAHeli`,
`IsThisModelABoat`, `IsThisModelATrain`; for lights and sirens (protocol 25) `SetVehicleSiren`, `IsVehicleSirenOn`,
`SetVehicleHasMutedSirens`, `IsVehicleSirenAudioOn`, `SetVehicleLights` (0 up to the game, 1 off, 2 on),
`SetVehicleFullbeam`, `GetVehicleLightsState`, `SetVehicleIndicatorLights` (1 left, 0 right) and
`GetVehicleIndicatorLights`; and the righting functions above. They work on vehicles scripts made and on any vehicle this
player was in: `GetVehiclePedIsIn` gives those a handle too, up to 16 of them, which scripts can't delete. A vehicle
another player drives refuses changes. Five native groups (`aircraft`, `boats`, `trains`, `sirens`, `vehicle-lights`) turn
off with a logged reason when this game's native table lacks what they call. `CreateMissionTrain` is not available yet (GTA VI's train creation natives aren't named); it logs once and
returns 0. Trains the game itself runs, or that another player networks, still sync.

## On the game client

`client/src/game/vehicle_class.rs` reads the local vehicle each game tick and applies other players' state to
the copies of their vehicles, calling only what changed. It uses GTA VI natives named in the ScriptHookVI SDK
list (`tools/shvi/shvi_native_names.json`) with GTA V's argument shapes, called only when the running game has
them. **Not verified in game:** the argument shapes (those of
`SET_VEHICLE_ON_GROUND_PROPERLY` past the vehicle are a guess), sirens, headlights and indicators on a copy, whether a
high `/flip` drop damages the vehicle, whether `CONTROL_LANDING_GEAR` animates on a copy driven by
SixM, rotor speed on a remote helicopter, and boats and trains generally.

## Testing

- `cargo test -p revived-proto` (encoding, limits), `cargo test -p revived-server --lib netid` (owner rules,
  train links), `cargo test -p revived-server --test session vehicles` (a 220 m/s plane at 15% loss with
  reordering, a helicopter handed to a new owner mid-air and seen by a late joiner, a four-car train for a late
  joiner and its break-up, sixteen aircraft packing), `script_world::scripts_*` (the server natives),
  `cargo test -p sixm-lua-client --test game boats` (the client natives against the mock game).
- One PC, bots only: start a server, then
  `revived-bot --name pilot --circle 0,0,400 --speed 200 --vehicle 1a7e --drive-from 0 --drive-to 60 --vehicle-class plane`,
  `revived-bot --name heli --circle 300,0,50 --speed 30 --vehicle 4e11 --drive-from 0 --drive-to 60 --vehicle-class heli`
  and a third bot with `--loss 0.2 --latency-ms 60`. The third bot logs the plane's gear going 0, 1, 3 and the
  helicopter's rotors spinning up; the server logs no speed finding.
- Lights, sirens and pilots (protocol 25): the same session filter covers a car's engine, lights and siren at 20% loss and
  a helicopter changing hands between pilots; `cargo test -p sixm-lua-client --test game sirens` and `--test stock vehicle`
  cover the natives and the stock commands. With bots:
  `revived-bot --name cop --vehicle ca2 --drive-from 0 --drive-to 60 --siren silent --lights high --indicators hazard`
  (and `--engine off`); other bots log what they see and every owner change.
- In game (open): fly a plane and a helicopter with a bot watching, raise the gear, and check another game's copy.
