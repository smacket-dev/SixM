# Boats, aircraft and trains

SixM v0.2, wire protocol 11. Road vehicles already synced their transform, seats, colours and damage. Boats,
helicopters, planes, blimps and trains now also sync what makes them that kind of vehicle: landing gear, rotor
and propeller speed, VTOL nozzles, the engine, a boat's anchor, and a train's track, direction, cruise speed,
station stops and carriages. Behaviour follows FiveM's public docs for OneSync vehicles and the server natives
named below, not its source. Wire details are in [protocol.md](../protocol.md) ("Vehicle classes").

## What syncs

| Vehicle | State | Where it comes from |
| --- | --- | --- |
| Plane | Landing gear (deployed, closing, opening, retracted, broken), engine, propeller speed, VTOL nozzle position | `GET_LANDING_GEAR_STATE`, `GET_IS_VEHICLE_ENGINE_RUNNING` on the owner's game |
| Helicopter, blimp | Rotor speed, engine, main and tail rotor health, tail boom | Engine reader; rotor speed is sent as full while the engine runs (no rotor reader is named for GTA VI yet) |
| Boat | Anchor, engine | The anchor as the owner's scripts last set it (no anchor reader is named yet) |
| Train | Track, carriage index, its engine, direction, cruise speed, station stops | The owner's scripts and reports; carriages link to their engine by network ID |

- **A player's own vehicle** carries this in its `PlayerState` (12 more bytes, flag bit 12), so passengers and
  everyone in range see the pilot's gear and rotors with the same interpolation as the vehicle itself.
- **Network vehicles** (made by scripts or networked by a game) carry it in the `NetVehicle` event. Only the
  current owner may report it, under its ownership epoch. The server keeps the newest copy, sends it on at most
  once a tick to everyone else in the routing bucket, gives it to late joiners right after the entity's spawn
  (engines before carriages), and keeps it through an owner change, so the next owner of a helicopter in the air
  carries on with its rotors turning. A delayed report from a previous owner is refused.
- **Trains.** A carriage names its engine; the server drops a link to anything that isn't another live vehicle
  of the same bucket, and carriages lose their link when the engine is deleted or moved to another bucket.
  Receivers rebuild the train front to back (`NetView::train`).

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
- SixM's own: `GetHeliBladesSpeed` (0..1), `GetVehicleFlightNozzlePosition`, `IsBoatAnchored`.

They read what the vehicle's owner (or `CreateVehicleServerSetter`) reported: before that a vehicle has no type
(`GetVehicleType` returns nil) and the readers return FiveM's defaults.

Client (Lua and JavaScript): `ControlLandingGear`, `GetLandingGearState`, `SetHeliBladesFullSpeed`,
`SetHeliBladesSpeed`, `SetVehicleFlightNozzlePosition`, `GetVehicleFlightNozzlePosition`, `SetBoatAnchor`,
`IsBoatAnchored`, `SetVehicleEngineOn`, `GetIsVehicleEngineRunning`, `SetTrainSpeed`, `SetTrainCruiseSpeed`,
`SetTrainStopsForStations`, `GetTrainCarriageIndex`, `IsThisModelAPlane`, `IsThisModelAHeli`,
`IsThisModelABoat`, `IsThisModelATrain`. They work on vehicles the script made, through three native groups
(`aircraft`, `boats`, `trains`) that turn off with a logged reason when this game's native table lacks what they
call. `CreateMissionTrain` is not available yet (GTA VI's train creation natives aren't named); it logs once and
returns 0. Trains the game itself runs, or that another player networks, still sync.

## On the game client

`client/src/game/vehicle_class.rs` reads the local vehicle each game tick and applies other players' state to
the copies of their vehicles, calling only what changed. It uses GTA VI natives named in the ScriptHookVI SDK
list (`tools/shvi/shvi_native_names.json`) with GTA V's argument shapes, called only when the running game has
them. **Not verified in game:** the argument shapes, whether `CONTROL_LANDING_GEAR` animates on a copy driven by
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
- In game (open): fly a plane and a helicopter with a bot watching, raise the gear, and check another game's copy.
