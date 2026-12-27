-- SixM server-side entity, player and routing bucket functions (world.rs). Runs after the prelude,
-- with the same native table. Names and arguments follow FiveM's public native reference
-- (docs.fivem.net/natives, server/CFX); behaviour notes are in docs/sixm/scripting.md.
local N = ...

local tostring, tonumber, type, setmetatable, error, sqrt = tostring, tonumber, H.type, setmetatable, error, math.sqrt
local fmt = string.format
local VEHICLE, PED, OBJECT = 1, 2, 3
-- vector3 comes from the shared engine prelude (sixm-lua-core).

GetHashKey = N.hash

-- Convars. Each stands for a console command (set, setr, sets) and follows its rules: the last one decides who reads
-- the convar. A refused write is logged, and scripts read the old value again.
function SetConvar(name, value) N.set_convar('set', tostring(name), tostring(value)) end
function SetConvarReplicated(name, value) N.set_convar('setr', tostring(name), tostring(value)) end
function SetConvarServerInfo(name, value) N.set_convar('sets', tostring(name), tostring(value)) end

-- Creation. isNetwork and the mission flags are accepted and ignored: every server-made entity
-- is networked and kept until deleted or its resource stops.
function CreateVehicle(model, x, y, z, heading, _isNetwork, _netMissionEntity)
    return N.create(VEHICLE, model, x, y, z, heading)
end

-- FiveM's server-side setter for vehicles. SixM v0.2 (protocol 11): the type ('automobile', 'bike', 'boat',
-- 'heli', 'plane', 'submarine', 'trailer', 'train') names the vehicle's class for everyone, which the
-- server can't tell from a model.
function CreateVehicleServerSetter(model, vtype, x, y, z, heading)
    local e = N.create(VEHICLE, model, x, y, z, heading)
    if vtype ~= nil then N.vehicle_class(e, tostring(vtype)) end
    return e
end

function CreatePed(_pedType, model, x, y, z, heading, _isNetwork, _bScriptHostPed)
    return N.create(PED, model, x, y, z, heading)
end

function CreateObject(model, x, y, z, _isNetwork, _netMissionEntity, _doorFlag)
    return N.create(OBJECT, model, x, y, z, 0.0)
end
CreateObjectNoOffset = CreateObject

DeleteEntity = N.delete
DoesEntityExist = N.exists

-- Every vehicle, ped (players' included) or object the server's scripts know. Traffic and pedestrians that players'
-- games make are not among them.
function GetAllVehicles() return N.all(VEHICLE) end
function GetAllPeds() return N.all(PED) end
function GetAllObjects() return N.all(OBJECT) end

-- Reads. An unknown handle reads as FiveM's defaults (zeros).
function GetEntityCoords(e)
    local _, _, x, y, z = N.info(e)
    return vector3(x or 0.0, y or 0.0, z or 0.0)
end

function GetEntityHeading(e)
    local _, _, _, _, _, h = N.info(e)
    return h or 0.0
end

function GetEntityModel(e)
    local _, m = N.info(e)
    return m or 0
end

-- 0 none, 1 ped, 2 vehicle, 3 object.
function GetEntityType(e)
    local kind = N.info(e)
    if kind == PED then return 1 elseif kind == VEHICLE then return 2 elseif kind == OBJECT then return 3 end
    return 0
end

function NetworkGetNetworkIdFromEntity(e)
    local _, _, _, _, _, _, _, net = N.info(e)
    return net or 0
end

-- The owning player's server ID, or -1 while the server holds it.
function NetworkGetEntityOwner(e)
    local _, _, _, _, _, _, _, _, owner = N.info(e)
    if owner == nil or owner == 0 then return -1 end
    return owner
end

-- Writes. The alive, dead, ragdoll and clear-area flags have no SixM meaning yet.
function SetEntityCoords(e, x, y, z, _alive, _deadFlag, _ragdollFlag, _clearArea)
    N.move(e, x, y, z, nil)
end

function SetEntityHeading(e, heading)
    N.move(e, nil, nil, nil, heading)
end

-- SixM v0.4 (protocol 31): what a player's own game does for the server (docs/sixm/player-control.md). These and
-- SetEntityCoords and SetEntityHeading on a player's ped go to that player's game; when it can't, the server's log
-- says why.
function FreezeEntityPosition(ped, toggle) N.ped_order('FreezeEntityPosition', ped, toggle) end
function SetEntityVelocity(ped, x, y, z)
    N.ped_order('SetEntityVelocity', ped, x, y, z)
end
function IsEntityPositionFrozen(ped)
    local frozen = N.ped_control(ped)
    return frozen
end
-- What players wear (docs/sixm/clothing.md). The server holds an outfit: everyone sees it until a script changes it.
SixM.GetPlayerOutfit = N.player_outfit
SixM.SetPlayerOutfit = N.set_player_outfit
SixM.ResetPlayerOutfit = N.reset_player_outfit
SixM.RegisterClothing = N.register_clothing
-- On players' peds, by the entries of SixM.RegisterClothing.
function SetPedComponentVariation(ped, componentId, drawableId, textureId, _paletteId)
    N.wear('SetPedComponentVariation', ped, false, componentId or -1, drawableId, textureId)
end
function SetPedPropIndex(ped, componentId, drawableId, textureId, _attach)
    N.wear('SetPedPropIndex', ped, true, componentId or -1, drawableId, textureId)
end
function ClearPedProp(ped, propId) N.wear('ClearPedProp', ped, true, propId or -1, -1) end
function SetPedDefaultComponentVariation(ped) N.wear('SetPedDefaultComponentVariation', ped, false) end
SetPlayerModel = N.player_model
SetPlayerControl = N.player_control
function TaskWarpPedIntoVehicle(ped, vehicle, seat) N.ped_warp('TaskWarpPedIntoVehicle', ped, vehicle, seat) end
function SetPedIntoVehicle(ped, vehicle, seat) N.ped_warp('SetPedIntoVehicle', ped, vehicle, seat) end
function TaskLeaveVehicle(ped, vehicle, flags) N.ped_order('TaskLeaveVehicle', ped, vehicle, flags) end
-- The script-made vehicle a player sits in, or with lastVehicle the last one it sat in. 0: none.
function GetVehiclePedIsIn(ped, lastVehicle)
    local _, now, last = N.ped_control(ped)
    if now == 0 and lastVehicle and lastVehicle ~= 0 then return last end
    return now
end

GetPlayerPed = N.player_ped
NetworkGetEntityFromNetworkId = N.from_net

-- Routing buckets.
GetPlayerRoutingBucket = N.player_bucket
GetPlayerPositionObservation = N.player_observation
SetPlayerRoutingBucket = N.set_player_bucket

function GetEntityRoutingBucket(e)
    local _, _, _, _, _, _, b = N.info(e)
    return b or 0
end
SetEntityRoutingBucket = N.set_entity_bucket
SetRoutingBucketEntityLockdownMode = N.set_lockdown
-- SixM v0.2: turning a bucket's population off stops every player's game there from making NPCs and traffic.
SetRoutingBucketPopulationEnabled = N.set_population
GetEntityPopulationType = N.population

-- SixM v0.2 (protocol 13): animations, scenarios and attachments on a player's ped (GetPlayerPed) or an entity
-- this server made. Everyone in the routing bucket sees them, the ped's own player too; players who arrive later
-- see what still plays or hangs. Bone indexes are the game's (GetPedBoneIndex on a client).
function TaskPlayAnim(ped, dict, name, blendIn, blendOut, duration, flag, playbackRate, _lockX, _lockY, _lockZ)
    N.anim('play', ped, dict, name, blendIn, blendOut, duration, flag, playbackRate)
end
function StopAnimTask(ped, dict, name, blendOut) N.anim('stop', ped, dict, name, blendOut) end
function ClearPedTasks(ped) N.anim('clear', ped, 0) end
function ClearPedTasksImmediately(ped) N.anim('clear', ped, 1) end
function ClearPedSecondaryTask(ped) N.anim('clear', ped, 2) end
function TaskStartScenarioInPlace(ped, name, _timeToLeave, playEnterAnim)
    N.anim('scenario', ped, name, nil, nil, nil, nil, playEnterAnim)
end
function TaskStartScenarioAtPosition(ped, name, x, y, z, heading, _duration, _sittingScenario, _teleport)
    N.anim('scenario', ped, name, x, y, z, heading)
end
function AttachEntityToEntity(entity1, entity2, boneIndex, x, y, z, xRot, yRot, zRot, _p9, useSoftPinning, collision, isPed, _vertexIndex, fixedRot)
    N.anim('attach', entity1, entity2, boneIndex, x, y, z, xRot, yRot, zRot, nil, useSoftPinning, collision, isPed, nil, fixedRot)
end
function DetachEntity(entity, dynamic, collision) N.anim('detach', entity, dynamic, collision) end
-- SixM v0.2 (protocol 12): interiors and map state per routing bucket. FiveM leaves these to each client's
-- scripts (RequestIpl, ActivateInteriorEntitySet, DoorSystemSetDoorState); SixM's server holds them per bucket
-- and gives them to every player of it, late joiners and players moving in included. Each setter returns true
-- if the server takes it (false: the bucket holds as many as it may, or no such door).
local MAP_CLEAR, MAP_ACTIVE, MAP_REMOVED = 0, 1, 2

function SetRoutingBucketIpl(bucket, iplName, active)
    return N.map_ipl(bucket, iplName, active and MAP_ACTIVE or MAP_REMOVED)
end

-- The bucket stops holding a state for the IPL: each player's game goes back to what it had.
function ClearRoutingBucketIpl(bucket, iplName)
    return N.map_ipl(bucket, iplName, MAP_CLEAR)
end

function IsRoutingBucketIplActive(bucket, iplName)
    return N.map_get('ipl', bucket, iplName) == MAP_ACTIVE
end

-- { [iplName] = true (requested) or false (removed) } for every IPL the bucket holds.
function GetRoutingBucketIpls(bucket)
    return N.map_get('ipls', bucket)
end

-- The interior is the one at (x, y, z), as each client's GetInteriorAtCoords finds it.
function SetRoutingBucketInteriorEntitySet(bucket, x, y, z, entitySetName, active)
    return N.map_entity_set(bucket, x, y, z, entitySetName, active and MAP_ACTIVE or MAP_REMOVED)
end

function ClearRoutingBucketInteriorEntitySet(bucket, x, y, z, entitySetName)
    return N.map_entity_set(bucket, x, y, z, entitySetName, MAP_CLEAR)
end

function IsRoutingBucketInteriorEntitySetActive(bucket, x, y, z, entitySetName)
    return N.map_get('set', bucket, x, y, z, entitySetName) == MAP_ACTIVE
end

-- Doors: doorHash is the script's own name for the door (a number, or a name hashed like GetHashKey), as in
-- AddDoorToSystem. States are DoorSystemSetDoorState's: 0 unlocked, 1 locked, 2 locked until out of area,
-- 3 to 6 force unlocked, locked, open or closed this frame.
AddRoutingBucketDoor = N.map_door_add
RemoveRoutingBucketDoor = N.map_door_remove
SetRoutingBucketDoorState = N.map_door_state
SetRoutingBucketDoorOpenRatio = N.map_door_ratio

function IsRoutingBucketDoorRegistered(bucket, doorHash)
    return N.map_get('door', bucket, doorHash) ~= nil
end

-- -1 if the bucket has no such door.
function GetRoutingBucketDoorState(bucket, doorHash)
    return N.map_get('door', bucket, doorHash) or -1
end

-- 0.0 when no ratio is held.
function GetRoutingBucketDoorOpenRatio(bucket, doorHash)
    local state, ratio = N.map_get('door', bucket, doorHash)
    if state == nil then return 0.0 end
    return ratio or 0.0
end

-- SixM v0.2 (protocol 26): pickups. FiveM's names and arguments, but the server holds them: it decides who collects
-- one by where the players are, and gives the weapon, ammo, health or armour itself. New ones are in routing bucket 0.
-- A type SixM doesn't know is a custom pickup: it gives nothing, scripts handle its event. value 0 or less: the
-- type's default. modelHash 0: no prop.
function CreatePickup(pickupHash, x, y, z, _p4, value, _p6, modelHash)
    return N.pickup_create(pickupHash, x, y, z, 0.0, value, modelHash, false)
end

-- Only rotZ shows; the flags (place on the ground, spin) do nothing yet.
function CreatePickupRotate(pickupHash, x, y, z, _rotX, _rotY, rotZ, _flag, amount, _p9, _p10, modelHash)
    return N.pickup_create(pickupHash, x, y, z, rotZ, amount, modelHash, false)
end

-- Gone for good once collected.
function CreateAmbientPickup(pickupHash, x, y, z, _flags, value, modelHash, _returnHandle, _p8)
    return N.pickup_create(pickupHash, x, y, z, 0.0, value, modelHash, true)
end

function RemovePickup(pickup) N.pickup_set('remove', pickup) end
RemoveAllPickupsOfType = N.pickup_remove_type
function DoesPickupExist(pickup) return N.pickup_get(pickup) ~= nil end

-- True from the moment a player has it until it comes back.
function HasPickupBeenCollected(pickup)
    local _, _, _, _, collected = N.pickup_get(pickup)
    return collected == true
end

function GetPickupCoords(pickup)
    local _, x, y, z = N.pickup_get(pickup)
    return vector3(x or 0.0, y or 0.0, z or 0.0)
end

-- Milliseconds after it was collected; 0 or less: it stays away (the default).
function SetPickupRegenerationTime(pickup, duration) N.pickup_set('regen', pickup, duration) end
function ForcePickupRegenerate(pickup) N.pickup_set('regenerate', pickup) end
GetWeaponTypeFromPickupType = N.pickup_weapon

-- SixM's own: what it gives ('weapon', 'ammo', 'health', 'armour' or 'custom'; ammo without a weapon is for the one
-- in hand), how near a player must come (2 metres), and its routing bucket. True if the server takes it.
function SetPickupReward(pickup, reward, amount, weaponHash) return N.pickup_set('reward', pickup, reward, amount, weaponHash) end
function SetPickupCollectionRadius(pickup, radius) return N.pickup_set('radius', pickup, radius) end
function SetPickupRoutingBucket(pickup, bucket) return N.pickup_set('bucket', pickup, bucket) end

function GetPickupRoutingBucket(pickup)
    local _, _, _, _, _, bucket = N.pickup_get(pickup)
    return bucket or 0
end

-- SixM v0.2 (protocol 17): wanted levels and police. The server holds every player's wanted level; a level is
-- capped at the player's routing bucket's maximum. SetMaxWantedLevel and SetDispatchServiceActive set a routing
-- bucket's rules for every player in it (an optional last argument names the bucket; 0 when left out).
function SetPlayerWantedLevel(player, wantedLevel, _delayedResponse) N.set_wanted(player, wantedLevel) end
function ClearPlayerWantedLevel(player) N.set_wanted(player, 0) end
function GetPlayerWantedLevel(player) return N.wanted(player) end
function IsPlayerWantedLevelGreater(player, wantedLevel) return N.wanted(player) > (tonumber(wantedLevel) or 0) end
function SetMaxWantedLevel(maxWantedLevel, bucket) N.set_max_wanted(maxWantedLevel, bucket) end
function GetMaxWantedLevel(bucket) return N.max_wanted(bucket) end
-- FiveM's name is EnableDispatchService; SetDispatchServiceActive is kept as an alias. The bucket argument, the
-- server-side form and IsDispatchServiceActive are SixM extras.
function EnableDispatchService(dispatchService, toggle, bucket) N.set_dispatch(dispatchService, toggle, bucket) end
SetDispatchServiceActive = EnableDispatchService
function IsDispatchServiceActive(dispatchService, bucket) return N.dispatch_active(dispatchService, bucket) end

-- SixM v0.2 (protocol 7): weapons, health and armor of players' peds. Weapon hashes are GTA VI's own (or a
-- name, hashed like GetHashKey). Other handles read as FiveM's defaults and can't be changed.
function GiveWeaponToPed(ped, weaponHash, ammoCount, _isHidden, bForceInHand)
    N.weapon_op(ped, 'give', weaponHash, ammoCount, bForceInHand)
end

function RemoveWeaponFromPed(ped, weaponHash)
    N.weapon_op(ped, 'remove', weaponHash)
end

function RemoveAllPedWeapons(ped, _p1)
    N.weapon_op(ped, 'remove_all')
end

function SetPedAmmo(ped, weaponHash, ammo)
    N.weapon_op(ped, 'ammo', weaponHash, ammo)
end

function SetPedArmour(ped, amount)
    N.weapon_op(ped, 'armor', amount)
end

function GetEntityHealth(e)
    local h = N.ped_combat(e)
    return h or 0
end

function GetEntityMaxHealth(e)
    local _, m = N.ped_combat(e)
    return m or 0
end

function GetPedArmour(ped)
    local _, _, a = N.ped_combat(ped)
    return a or 0
end

function GetSelectedPedWeapon(ped)
    local _, _, _, _, w = N.ped_combat(ped)
    return w or 0
end

-- The killer's ped (0: no player) and the weapon of the ped's last death.
function GetPedSourceOfDeath(ped)
    local _, _, _, _, _, k = N.ped_combat(ped)
    return k or 0
end

function GetPedCauseOfDeath(ped)
    local _, _, _, _, _, _, c = N.ped_combat(ped)
    return c or 0
end

-- SixM v0.3 (protocol 9): voice. The server owns channels (docs.fivem.net "Voice", the server-side API):
-- members of a non-spatial channel hear each other anywhere in their routing bucket, members of a spatial
-- one within its distance. Muted members can hear but not speak; deaf ones can speak but not hear.
function CreateVoiceChannel(mode, maxDistance) return N.voice_create(mode, maxDistance) end
function DeleteVoiceChannel(channel) return N.voice_delete(channel) end
function AddPlayerToVoiceChannel(channel, player) return N.voice_add(channel, player) end
function RemovePlayerFromVoiceChannel(channel, player) return N.voice_remove(channel, player) end
function SetPlayerMutedInVoiceChannel(channel, player, muted) return N.voice_member(channel, player, 'muted', muted) end
function SetPlayerDeafInVoiceChannel(channel, player, deaf) return N.voice_member(channel, player, 'deaf', deaf) end
-- Legacy server natives: mute a player for everyone, and ask.
function MumbleSetPlayerMuted(player, toggle) N.voice_mute(player, toggle) end
function MumbleIsPlayerMuted(player) return N.voice_muted(player) end
-- Legacy channels need no creation in SixM (a client's channel exists while someone is in it).
function MumbleCreateChannel(_id) end
-- SixM v0.6: the server holds players' health, so server scripts heal and revive. SetEntityHealth takes
-- 1..200 on a living player's ped; SixM.RevivePlayer brings a dead player back where it is, at full health.
function SetEntityHealth(ped, health)
    N.weapon_op(ped, 'health', health)
end

SixM.RevivePlayer = function(src)
    N.weapon_op(N.player_ped(src), 'revive')
end

-- SixM v0.6: the cheat detection's speed and teleport checks leave the player alone for `seconds` (at most
-- 60; 0 ends it), for a script that moves the player on purpose. Returns false for an unknown player.
SixM.ExemptPlayerMovement = N.exempt_movement

-- SixM: entities that come back after a server restart (docs/sixm/saved-entities.md).
SixM.SaveEntity = N.save_entity
SixM.GetSavedEntity = N.saved_entity
SixM.GetSavedEntities = N.saved_entities
SixM.ForgetEntity = N.forget_entity

-- SixM v0.2 (protocol 18): explosions and fires from the server (docs/sixm/effects.md). FiveM has these only as
-- client natives; on SixM's server they take the same arguments, act in routing bucket 0 (an owned explosion:
-- the owner's bucket), and every player there sees them. Explosion types are GTA VI's own numbers.
function AddExplosion(x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake)
    N.add_explosion(x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake)
end

-- `ped` must be a player's ped (GetPlayerPed): explosionEvent-style ownerNetId and blame go to that player.
function AddOwnedExplosion(ped, x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake)
    N.add_explosion(x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake, ped)
end

-- Returns a fire handle for RemoveScriptFire. The fire burns for everyone in the bucket, also players who
-- arrive later, until removed, cleared, its resource stops, or 10 minutes pass.
function StartScriptFire(x, y, z, maxChildren, isGasFire)
    return N.start_fire(x, y, z, maxChildren, isGasFire)
end

function RemoveScriptFire(fireHandle)
    N.remove_fire(fireHandle)
end

-- Every fire within `radius` metres (at most 500), the game's own fires included, in every player's game.
function StopFireInRange(x, y, z, radius)
    N.stop_fire_in_range(x, y, z, radius)
end

-- SixM v0.2 (protocol 25): the hashes of the long guns a player shows on its back.
SixM.GetPlayerBackWeapons = function(player) return N.back_weapons(player) end

SixM.AddExplosionInBucket = function(bucket, x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake)
    N.add_explosion(x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake, nil, bucket)
end
SixM.StartScriptFireInBucket = function(bucket, x, y, z, maxChildren, isGasFire)
    return N.start_fire(x, y, z, maxChildren, isGasFire, bucket)
end
SixM.StopFireInRangeInBucket = function(bucket, x, y, z, radius)
    N.stop_fire_in_range(x, y, z, radius, bucket)
end

-- SixM v0.2 (protocol 11): boats, aircraft and trains, as the vehicle's owner (or CreateVehicleServerSetter)
-- reported them. Unknown handles and vehicles whose owner hasn't said read as FiveM's defaults.
local function veh(v) return N.vehicle(v) end

function GetVehicleType(v)
    local s = veh(v)
    return s and s.type or nil
end

-- 0 deployed, 1 closing, 2 opening, 3 retracted, 4 broken; 0 when not known.
function GetLandingGearState(v)
    local s = veh(v)
    if s == nil or s.gear < 0 then return 0 end
    return s.gear
end

function GetIsVehicleEngineRunning(v)
    local s = veh(v)
    return s ~= nil and s.engineOn
end

-- SixM v0.2 (protocol 25): siren and lights. Headlights and indicators read as a script on the owner's game set
-- them (GTA VI names no reader for them): headlights left to the game read as off.
function IsVehicleSirenOn(v)
    local s = veh(v)
    return s ~= nil and s.siren
end

function IsVehicleSirenAudioOn(v)
    local s = veh(v)
    return s ~= nil and s.siren and not s.sirenMuted
end

-- FiveM's shape: whether the vehicle is known, then lights and high beams as 1 or 0.
function GetVehicleLightsState(v)
    local s = veh(v)
    if s == nil then return false, 0, 0 end
    return true, s.headlights == 2 and 1 or 0, s.fullbeam and 1 or 0
end

-- 0 none, 1 left, 2 right, 3 both (hazard lights).
function GetVehicleIndicatorLights(v)
    local s = veh(v)
    return s and (s.left and 1 or 0) + (s.right and 2 or 0) or 0
end

function GetHeliMainRotorHealth(v)
    local s = veh(v)
    return s and s.mainRotor or 0.0
end

function GetHeliTailRotorHealth(v)
    local s = veh(v)
    return s and s.tailRotor or 0.0
end
GetHeliRearRotorHealth = GetHeliTailRotorHealth

function IsHeliTailBoomBroken(v)
    local s = veh(v)
    return s ~= nil and s.tailBoomBroken
end

-- SixM: rotor or propeller speed, 0.0 (still) to 1.0 (full speed).
function GetHeliBladesSpeed(v)
    local s = veh(v)
    return s and s.rotor or 0.0
end

function GetVehicleFlightNozzlePosition(v)
    local s = veh(v)
    return s and s.nozzle or 0.0
end

-- SixM: whether a boat is anchored.
function IsBoatAnchored(v)
    local s = veh(v)
    return s ~= nil and s.anchored
end

-- The engine of the train a carriage belongs to (the engine itself for the engine), 0 for anything else.
function GetTrainCarriageEngine(train)
    local s = veh(train)
    if s == nil or s.carriage < 0 then return 0 end
    if s.carriage == 0 then return train end
    return s.engine
end

-- Its place in its train: 0 the engine, then 1, 2, ... ; -1 when not a train carriage.
function GetTrainCarriageIndex(train)
    local s = veh(train)
    return s and s.carriage or -1
end

function GetTrainTrackIndex(train)
    local s = veh(train)
    return s and s.track or -1
end

function GetTrainDirection(train)
    local s = veh(train)
    return s ~= nil and s.forward
end

function GetTrainCruiseSpeed(train)
    local s = veh(train)
    return s and s.cruise or 0.0
end

function DoesTrainStopAtStations(train)
    local s = veh(train)
    return s ~= nil and s.stops
end

function GetTrainForwardCarriage(train)
    local s = veh(train)
    return s and s.ahead or 0
end

function GetTrainBackwardCarriage(train)
    local s = veh(train)
    return s and s.behind or 0
end

function IsTrainCaboose(train)
    local s = veh(train)
    return s ~= nil and s.carriage ~= nil and s.carriage >= 0 and (s.behind or 0) == 0
end

-- A vector may stand for the coordinates these take.
H.flatten(_G, [[
    CreateVehicle CreateVehicleServerSetter CreatePed CreateObject SetEntityCoords SetEntityVelocity
    TaskStartScenarioAtPosition AttachEntityToEntity SetRoutingBucketInteriorEntitySet
    ClearRoutingBucketInteriorEntitySet IsRoutingBucketInteriorEntitySetActive CreatePickup CreatePickupRotate
    CreateAmbientPickup AddExplosion AddOwnedExplosion StartScriptFire StopFireInRange
]])
H.flatten(SixM, 'AddExplosionInBucket StartScriptFireInBucket StopFireInRangeInBucket')
