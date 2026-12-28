-- SixM client-side Lua prelude: what only client scripts have. Runs after the shared prelude
-- (crates/sixm-lua-core/src/prelude.lua). Written from FiveM's public documentation only.
--
-- Players are named by their server ID: SixM's PlayerId() and GetPlayerServerId(PlayerId()) are the
-- same number.
local N, H = ...
local tostring, error, type = tostring, error, H.type

-- Network events to the server (protocol 5).
function TriggerServerEvent(name, ...)
    N.trigger_server(tostring(name), ...)
end

-- Up to 4 MiB, sent bps bytes a second (0 or less: 25000; at most 64 KiB) behind everything else (protocol
-- 20). Returns the event's id, for SixM.GetLatentEventProgress and SixM.CancelLatentEvent.
function TriggerLatentServerEvent(name, bps, ...)
    return N.trigger_latent_server(tostring(name), bps, ...)
end

-- The same with arguments packed before (msgpack.pack_args).
function TriggerServerEventInternal(name, data, length) N.trigger_server(tostring(name), H.packed(data, length)) end
function TriggerLatentServerEventInternal(name, data, length, bps)
    return N.trigger_latent_server(tostring(name), bps, H.packed(data, length))
end

-- Players.
function PlayerId() return N.me() end
function GetPlayerServerId(player) return N.server_id(player) end
function GetPlayerFromServerId(id) return N.from_server_id(id) end
GetActivePlayers = N.active_players
function GetPlayerName(player) return N.player_name(player) end
function NetworkIsPlayerActive(player) return N.from_server_id(player) ~= -1 end

-- Game control (crates/sixm-lua-client/src/game.rs). GTA VI semantics with FiveM's names: models are 64-bit
-- hashes (a 32-bit value is matched to the low half of one), weapons and weather types are 32-bit name hashes
-- (GetHashKey), headings are degrees. A native the game build can't serve does nothing, returns FiveM's
-- "nothing" value and logs why once per resource.
local PED, VEHICLE, OBJECT = 1, 2, 3
GetHashKey = N.hash
joaat = N.hash
local function hash(v) if type(v) == 'string' then return N.hash(v) end return v end

-- Entities.
PlayerPedId = N.ped
function GetPlayerPed(player)
    if player == -1 or player == N.me() then return N.ped() end
    -- SixM v0.2: another player's ped, for attachments and IsEntityPlayingAnim.
    return N.remote_ped(player)
end
function DoesEntityExist(entity) return N.exists(entity) end
function GetEntityCoords(entity, _alive)
    return vector3(N.coords(entity))
end
function SetEntityCoords(entity, x, y, z, _xAxis, _yAxis, _zAxis, _clearArea)
    N.set_coords('SetEntityCoords', entity, x, y, z)
end
function SetEntityCoordsNoOffset(entity, x, y, z, _xAxis, _yAxis, _zAxis)
    N.set_coords('SetEntityCoordsNoOffset', entity, x, y, z)
end
GetEntityHeading = N.heading
function SetEntityHeading(entity, heading) N.set_heading(entity, heading) end
-- SixM v0.6: hold an entity where it is. While held, SetEntityCoords moves it there at once.
function FreezeEntityPosition(entity, toggle) N.freeze(entity, toggle) end
function IsEntityPositionFrozen(entity) return N.frozen(entity) end

-- SixM v0.2 (protocol 17): wanted levels and police. The server's rules for this player's routing bucket come
-- first: SetMaxWantedLevel and SetDispatchServiceActive can only lower the maximum or turn services off on top of
-- them. Only the local player's level can be set here (a server script sets anyone's).
function GetPlayerWantedLevel(player) return N.wanted(player) end
function IsPlayerWantedLevelGreater(player, wantedLevel) return N.wanted(player) > (tonumber(wantedLevel) or 0) end
function SetPlayerWantedLevel(player, wantedLevel, _delayedResponse) N.set_wanted('SetPlayerWantedLevel', player, wantedLevel) end
function SetPlayerWantedLevelNoDrop(player, wantedLevel, _delayedResponse)
    if (tonumber(wantedLevel) or 0) > N.wanted(player) then N.set_wanted('SetPlayerWantedLevelNoDrop', player, wantedLevel) end
end
-- GTA VI gives a new wanted level at once: there is nothing to apply later.
function SetPlayerWantedLevelNow(_player, _delayedResponse) end
function ClearPlayerWantedLevel(player) N.set_wanted('ClearPlayerWantedLevel', player, 0) end
function SetMaxWantedLevel(maxWantedLevel) N.set_max_wanted(maxWantedLevel) end
GetMaxWantedLevel = N.max_wanted
-- FiveM's name is EnableDispatchService; SetDispatchServiceActive is an alias and IsDispatchServiceActive a SixM extra.
function EnableDispatchService(dispatchService, toggle) N.set_dispatch(dispatchService, toggle) end
SetDispatchServiceActive = EnableDispatchService
function IsDispatchServiceActive(dispatchService) return N.dispatch_active(dispatchService) end

-- SixM v0.2 (protocol 11): boats, aircraft and trains. Changes reach other players through the vehicle's owner.
function ControlLandingGear(vehicle, state) N.vehicle_control('ControlLandingGear', vehicle, 'gear', state) end
function GetLandingGearState(vehicle)
    local s = N.vehicle_state('GetLandingGearState', vehicle)
    if s == nil or s.gear < 0 then return 0 end
    return s.gear
end
function SetHeliBladesFullSpeed(vehicle) N.vehicle_control('SetHeliBladesFullSpeed', vehicle, 'rotor', 1.0) end
function SetHeliBladesSpeed(vehicle, speed) N.vehicle_control('SetHeliBladesSpeed', vehicle, 'rotor', speed) end
function SetVehicleFlightNozzlePosition(vehicle, angle) N.vehicle_control('SetVehicleFlightNozzlePosition', vehicle, 'nozzle', angle) end
function GetVehicleFlightNozzlePosition(vehicle)
    local s = N.vehicle_state('GetVehicleFlightNozzlePosition', vehicle)
    return s and s.nozzle or 0.0
end
function SetBoatAnchor(vehicle, toggle) N.vehicle_control('SetBoatAnchor', vehicle, 'anchor', toggle) end
function IsBoatAnchored(vehicle)
    local s = N.vehicle_state('IsBoatAnchored', vehicle)
    return s ~= nil and s.anchored
end
function SetVehicleEngineOn(vehicle, value, instantly, _disableAutoStart)
    N.vehicle_control('SetVehicleEngineOn', vehicle, 'engine', value, instantly)
end
function GetIsVehicleEngineRunning(vehicle)
    local s = N.vehicle_state('GetIsVehicleEngineRunning', vehicle)
    return s ~= nil and s.engineOn
end
-- SixM v0.2 (protocol 25): siren, headlights and indicators, seen by everyone when this player drives the vehicle.
-- GTA VI names no reader for headlights, indicators or a muted siren: those read as a script here set them.
function SetVehicleSiren(vehicle, toggle) N.vehicle_control('SetVehicleSiren', vehicle, 'siren', toggle) end
function IsVehicleSirenOn(vehicle)
    local s = N.vehicle_state('IsVehicleSirenOn', vehicle)
    return s ~= nil and s.siren
end
function SetVehicleHasMutedSirens(vehicle, toggle) N.vehicle_control('SetVehicleHasMutedSirens', vehicle, 'siren_muted', toggle) end
function IsVehicleSirenAudioOn(vehicle)
    local s = N.vehicle_state('IsVehicleSirenAudioOn', vehicle)
    return s ~= nil and s.siren and not s.sirenMuted
end
function SetVehicleLights(vehicle, state) N.vehicle_control('SetVehicleLights', vehicle, 'headlights', state) end
function SetVehicleFullbeam(vehicle, toggle) N.vehicle_control('SetVehicleFullbeam', vehicle, 'fullbeam', toggle) end
function GetVehicleLightsState(vehicle)
    local s = N.vehicle_state('GetVehicleLightsState', vehicle)
    if s == nil then return false, 0, 0 end
    return true, s.headlights == 2 and 1 or 0, s.fullbeam and 1 or 0
end
-- turnSignal: 1 left, 0 right. Both on are the hazard lights.
function SetVehicleIndicatorLights(vehicle, turnSignal, toggle) N.vehicle_control('SetVehicleIndicatorLights', vehicle, 'indicator', turnSignal, toggle) end
function GetVehicleIndicatorLights(vehicle)
    local s = N.vehicle_state('GetVehicleIndicatorLights', vehicle)
    return s and (s.left and 1 or 0) + (s.right and 2 or 0) or 0
end
-- SixM v0.2 (protocol 38): parts by slot. FiveM's mod types are GTA V's; here a slot is the game's own hash for it
-- (SixM.GetVehicleModSlots), and a number that is none of the car's slots has no mods. Options count from 0, -1 is none.
-- The game has no mod kits: every car takes what fits it.
function SetVehicleModKit(_vehicle, _modKit) end
function GetVehicleModKit(_vehicle) return 0 end
local function mod_options(native, vehicle, modType)
    local slot = hash(modType)
    for _, s in ipairs(N.car_slots(native, vehicle) or {}) do
        if s.slot == slot then return s.options end
    end
    return {}
end
local function fitted(vehicle, options)
    local parts = SixM.GetVehicleParts(vehicle) or {}
    for i, option in ipairs(options) do
        for _, p in ipairs(parts) do
            if p == option then return i - 1, parts end
        end
    end
    return -1, parts
end
function GetNumVehicleMods(vehicle, modType) return #mod_options('GetNumVehicleMods', vehicle, modType) end
function GetVehicleMod(vehicle, modType) return (fitted(vehicle, mod_options('GetVehicleMod', vehicle, modType))) end
local function fit(native, vehicle, modType, index)
    local options = mod_options(native, vehicle, modType)
    if index >= #options then return end
    local now, parts = fitted(vehicle, options)
    if index == now or index < 0 and now < 0 then return end
    local list = {}
    for _, p in ipairs(parts) do
        if p ~= options[now + 1] then list[#list + 1] = p end
    end
    if index >= 0 then list[#list + 1] = options[index + 1] end
    N.car_edit(native, vehicle, 'parts', list)
end
function SetVehicleMod(vehicle, modType, modIndex, _customTires) fit('SetVehicleMod', vehicle, modType, tonumber(modIndex) or -1) end
function RemoveVehicleMod(vehicle, modType) fit('RemoveVehicleMod', vehicle, modType, -1) end
-- SixM: a list of { slot = , options = { ... } }, or nil while the game hasn't read them.
SixM = SixM or {}
function SixM.GetVehicleModSlots(vehicle) return N.car_slots('SixM.GetVehicleModSlots', vehicle) end

-- Fuel. The game burns it; these say how fast (this player's car only), and FiveM's default of not burning any isn't
-- GTA VI's: until a script says otherwise the state is on.
function SetFuelConsumptionState(state) N.burn(state and state ~= 0 and true or false) end
function GetFuelConsumptionState() return (N.burn()) end
function SetFuelConsumptionRateMultiplier(multiplier) N.burn(nil, tonumber(multiplier)) end
function GetFuelConsumptionRateMultiplier()
    local _, rate = N.burn()
    return rate
end
function DoesVehicleUseFuel(vehicle) return N.car_capacity('DoesVehicleUseFuel', vehicle) > 0 end
-- Only the size of the tank: GTA VI's other handling figures aren't known.
function GetVehicleHandlingFloat(vehicle, _class, fieldName)
    if fieldName ~= 'fPetrolTankVolume' then return 0.0 end
    return N.car_capacity('GetVehicleHandlingFloat', vehicle)
end
function SetVehicleOnGroundProperly(vehicle) return N.vehicle_control('SetVehicleOnGroundProperly', vehicle, 'on_ground') end
-- 1.0 upright, 0.0 on its side, -1.0 upside down.
function GetEntityUprightValue(entity) return N.upright('GetEntityUprightValue', entity) or 0.0 end
function IsEntityUpsidedown(entity) return (N.upright('IsEntityUpsidedown', entity) or 1.0) < 0.0 end
function IsEntityUpright(entity, angle)
    local up = N.upright('IsEntityUpright', entity)
    return up ~= nil and up >= math.cos(math.rad(tonumber(angle) or 90.0))
end
function SetTrainSpeed(train, speed) N.vehicle_control('SetTrainSpeed', train, 'train_speed', speed) end
function SetTrainCruiseSpeed(train, speed) N.vehicle_control('SetTrainCruiseSpeed', train, 'train_cruise', speed) end
function SetTrainStopsForStations(train, toggle) N.vehicle_control('SetTrainStopsForStations', train, 'train_stops', toggle) end
function GetTrainCarriageIndex(train)
    local s = N.vehicle_state('GetTrainCarriageIndex', train)
    return s and s.carriage or -1
end
local function model_is(native, model, test)
    local c = N.model_class(native, model)
    return c >= 0 and test(c)
end
function IsThisModelAPlane(model) return model_is('IsThisModelAPlane', model, function(c) return c == 1 end) end
function IsThisModelAHeli(model) return model_is('IsThisModelAHeli', model, function(c) return c == 5 or c == 6 end) end
function IsThisModelABoat(model) return model_is('IsThisModelABoat', model, function(c) return c >= 9 and c <= 11 end) end
function IsThisModelATrain(model) return model_is('IsThisModelATrain', model, function(c) return c == 12 or c == 13 end) end
-- CreateMissionTrain needs train natives this game build doesn't name yet: it logs once and returns 0.
function CreateMissionTrain(_variation, _x, _y, _z, _direction)
    N.vehicle_control('CreateMissionTrain', 0, 'create_train')
    return 0
end
GetEntityHealth = N.health
GetEntityMaxHealth = N.max_health
function SetEntityHealth(entity, health) N.set_health(entity, health) end
GetPedArmour = N.armour
function SetPedArmour(ped, amount) N.set_armour('SetPedArmour', ped, amount) end
function AddArmourToPed(ped, amount) N.set_armour('AddArmourToPed', ped, N.armour(ped) + (amount or 0)) end
GetEntityModel = N.model
GetEntityType = N.kind
function IsEntityAPed(entity) return N.kind(entity) == PED end
function IsEntityAVehicle(entity) return N.kind(entity) == VEHICLE end
function IsEntityAnObject(entity) return N.kind(entity) == OBJECT end
function IsEntityDead(entity) return N.exists(entity) and N.health(entity) <= 0 end
function IsPedDeadOrDying(ped, _p1) return IsEntityDead(ped) end
function IsPedFatallyInjured(ped) return IsEntityDead(ped) end
function IsPedInAnyVehicle(ped, _atGetIn)
    local sits = N.seat_of(ped)
    return sits
end
function IsPedInVehicle(ped, vehicle, _atGetIn) return vehicle ~= 0 and N.vehicle_of(ped) == vehicle end
function GetVehiclePedIsIn(ped, _lastVehicle) return N.vehicle_of(ped) end
function GetVehiclePedIsUsing(ped) return N.vehicle_of(ped) end
function IsPedOnFoot(ped) return N.exists(ped) and not IsPedInAnyVehicle(ped, false) end
-- The player in that seat (-1 is the driver's), or 0: NPCs' seats aren't known.
function GetPedInVehicleSeat(vehicle, seat)
    if vehicle == 0 then return 0 end
    for _, player in ipairs(GetActivePlayers()) do
        local ped = GetPlayerPed(player)
        local _, inside, at = N.seat_of(ped)
        if inside == vehicle and at == seat then return ped end
    end
    return 0
end
-- SixM hears of a vehicle once the ped sits in it, so nobody is ever seen on the way in.
function GetVehiclePedIsTryingToEnter(_ped) return 0 end
function GetSeatPedIsTryingToEnter(_ped) return -3 end
function SetEntityAsMissionEntity(_entity, _p1, _p2) end
function SetEntityAsNoLongerNeeded(_entity) end

-- Weapons (32-bit name hashes, or names).
function GiveWeaponToPed(ped, weapon, ammo, _isHidden, forceInHand)
    N.give_weapon(ped, weapon, ammo or 0, forceInHand == true)
end
function RemoveWeaponFromPed(ped, weapon) N.remove_weapon(ped, weapon) end
function RemoveAllPedWeapons(ped, _p1) N.remove_all_weapons(ped) end
function HasPedGotWeapon(ped, weapon, _p2) return N.has_weapon(ped, weapon) end
GetSelectedPedWeapon = N.weapon
-- This player's own; 0 for other peds.
function GetAmmoInPedWeapon(ped, weapon) return N.ammo(ped, weapon) end
function GetCurrentPedWeapon(ped, _p1)
    local w = N.weapon(ped)
    return w ~= N.hash('WEAPON_UNARMED'), w
end
function SetCurrentPedWeapon(ped, weapon, _bForceInHand) N.select_weapon(ped, weapon) end

-- Models.
function RequestModel(model) N.request_model(model) end
function HasModelLoaded(model) local _, loaded = N.model_info('HasModelLoaded', model) return loaded end
function IsModelValid(model) return N.model_info('IsModelValid', model) ~= 0 end
function IsModelInCdimage(model) return N.model_info('IsModelInCdimage', model) ~= 0 end
function IsModelAVehicle(model) return N.model_info('IsModelAVehicle', model) == VEHICLE end
function IsModelAPed(model) return N.model_info('IsModelAPed', model) == PED end
function SetModelAsNoLongerNeeded(model) N.release_model(model) end

-- Spawning. The handle is valid at once; DoesEntityExist turns true once the game has made it (a frame or
-- two). Entities a resource made are deleted when it stops.
function CreateVehicle(model, x, y, z, heading, _isNetwork, _netMissionEntity)
    return N.create(VEHICLE, model, x, y, z, heading)
end
function CreatePed(_pedType, model, x, y, z, heading, _isNetwork, _bScriptHostPed)
    return N.create(PED, model, x, y, z, heading)
end
-- SixM v0.2: props. One attached to the player's ped (or to another prop on it, or to another player's ped)
-- appears on every other player's screen while it hangs there.
function CreateObject(model, x, y, z, _isNetwork, _netMissionEntity, _doorFlag)
    return N.create(OBJECT, model, x, y, z, 0.0)
end
CreateObjectNoOffset = CreateObject
function DeleteEntity(entity) N.delete('DeleteEntity', entity) end
function DeleteObject(object) N.delete('DeleteObject', object) end
function DeleteVehicle(vehicle) N.delete('DeleteVehicle', vehicle) end
function DeletePed(ped) N.delete('DeletePed', ped) end

-- SixM v0.2: network entities (docs/sixm/entity-sync.md). What server scripts create appears here near the player;
-- these translate between a network ID and this game's handle. 0: not here (too far away, still loading, or gone).
NetworkGetEntityFromNetworkId = N.net_entity
NetworkGetNetworkIdFromEntity = N.net_id
NetToVeh, NetToPed, NetToObj, NetToEnt = N.net_entity, N.net_entity, N.net_entity, N.net_entity
VehToNet, PedToNet, ObjToNet = N.net_id, N.net_id, N.net_id
NetworkDoesNetworkIdExist = N.net_known
function NetworkDoesEntityExistWithNetworkId(netId) return N.net_entity(netId) ~= 0 end
function NetworkGetEntityIsNetworked(entity) return N.net_id(entity) ~= 0 end
function NetworkGetEntityIsLocal(entity) return N.net_id(entity) == 0 end
-- The owner's player (its server ID). An entity only this game has is this player's; -1 for no entity.
function NetworkGetEntityOwner(entity)
    local id = N.net_id(entity)
    if id ~= 0 then return N.net_owner(id) end
    return N.exists(entity) and N.me() or -1
end
function NetworkHasControlOfEntity(entity) return NetworkGetEntityOwner(entity) == N.me() and N.me() >= 0 end
function NetworkHasControlOfNetworkId(netId) return N.net_owner(netId) == N.me() and N.me() >= 0 end
-- The server alone gives control: to who drives a vehicle, and to a player near it when its owner is far away or
-- gone. Asking answers whether this player has it now.
NetworkRequestControlOfEntity = NetworkHasControlOfEntity
NetworkRequestControlOfNetworkId = NetworkHasControlOfNetworkId

-- Getting into vehicles. Seats: -1 driver, 0 front passenger, 1 and up the rest.
function SetPedIntoVehicle(ped, vehicle, seat) N.enter_vehicle('SetPedIntoVehicle', ped, vehicle, seat or -1, true) end
function TaskWarpPedIntoVehicle(ped, vehicle, seat) N.enter_vehicle('TaskWarpPedIntoVehicle', ped, vehicle, seat or -1, true) end
function TaskEnterVehicle(ped, vehicle, _timeout, seat, _speed, flag, _p6)
    -- Flag 16 warps the ped in at once, as FiveM documents.
    N.enter_vehicle('TaskEnterVehicle', ped, vehicle, seat or -1, ((math.tointeger(flag) or 0) & 16) ~= 0)
end

-- Clock. Setting it holds it against the server's clock until NetworkClearClockTimeOverride.
function GetClockHours() local h = N.clock() return h end
function GetClockMinutes() local _, m = N.clock() return m end
function GetClockSeconds() local _, _, s = N.clock() return s end
function SetClockTime(h, m, s) N.set_clock('SetClockTime', h, m, s) end
function NetworkOverrideClockTime(h, m, s) N.set_clock('NetworkOverrideClockTime', h, m, s) end
NetworkClearClockTimeOverride = N.release_clock

-- Weather: GTA VI weather type names (RAIN, CLOUDS, THUNDER ...), hashed as GetHashKey. Setting it holds it
-- against the server's weather sync until ClearOverrideWeather or ClearWeatherTypePersist.
function SetWeatherTypeNow(name) N.set_weather('SetWeatherTypeNow', name, 0) end
function SetWeatherTypeNowPersist(name) N.set_weather('SetWeatherTypeNowPersist', name, 0) end
function SetWeatherTypePersist(name) N.set_weather('SetWeatherTypePersist', name, 0) end
function SetOverrideWeather(name) N.set_weather('SetOverrideWeather', name, 0) end
function SetWeatherTypeOverTime(name, time) N.set_weather('SetWeatherTypeOverTime', name, time or 0) end
ClearOverrideWeather = N.release_weather
ClearWeatherTypePersist = N.release_weather
function GetPrevWeatherTypeHashName() local from = N.weather('GetPrevWeatherTypeHashName') return from end
function GetNextWeatherTypeHashName() local _, to = N.weather('GetNextWeatherTypeHashName') return to end
function GetWeatherTypeTransition() return N.weather('GetWeatherTypeTransition') end

-- SixM v0.2: population. The density multipliers last one frame (call them every frame, in a Wait(0) loop);
-- values above 1 count as 1. Clearing removes the game's own NPCs and cars only. Scenario types are names
-- (WORLD_HUMAN_SMOKING ...) or their GetHashKey; scenario groups aren't mapped on this build.
function SetPedDensityMultiplierThisFrame(m) N.density('SetPedDensityMultiplierThisFrame', 'p', m) end
function SetScenarioPedDensityMultiplierThisFrame(m, m2)
    N.density('SetScenarioPedDensityMultiplierThisFrame', 's', math.min(m or 1.0, m2 or m or 1.0))
end
function SetVehicleDensityMultiplierThisFrame(m) N.density('SetVehicleDensityMultiplierThisFrame', 'vk', m) end
function SetRandomVehicleDensityMultiplierThisFrame(m) N.density('SetRandomVehicleDensityMultiplierThisFrame', 'v', m) end
function SetParkedVehicleDensityMultiplierThisFrame(m) N.density('SetParkedVehicleDensityMultiplierThisFrame', 'k', m) end
function ClearArea(x, y, z, r) N.clear_area('ClearArea', x, y, z, r, true, true) end
function ClearAreaOfEverything(x, y, z, r) N.clear_area('ClearAreaOfEverything', x, y, z, r, true, true) end
function ClearAreaOfPeds(x, y, z, r) N.clear_area('ClearAreaOfPeds', x, y, z, r, true, false) end
function ClearAreaOfVehicles(x, y, z, r) N.clear_area('ClearAreaOfVehicles', x, y, z, r, false, true) end
function SetScenarioTypeEnabled(name, on) N.set_scenario_type('SetScenarioTypeEnabled', name, on and true or false) end
IsScenarioTypeEnabled = N.scenario_type_on
function ResetScenarioTypesEnabled() N.reset_scenario_types('ResetScenarioTypesEnabled') end
function SetScenarioGroupEnabled(name, on) N.set_scenario_group('SetScenarioGroupEnabled', name, on and true or false) end
function IsScenarioGroupEnabled(_name) return true end

-- Text commands: notifications and help text, built as FiveM builds them. AddTextEntry labels are local to
-- this resource. Colour codes are dropped; ~n~ is a line break; ~INPUT_...~ shows the key's name.
local labels = {}
local cmd = nil
local inputs = {
    INPUT_CONTEXT = 'E', INPUT_PICKUP = 'E', INPUT_ENTER = 'F', INPUT_VEH_EXIT = 'F', INPUT_SPRINT = 'Shift',
    INPUT_JUMP = 'Space', INPUT_ATTACK = 'Left mouse', INPUT_AIM = 'Right mouse', INPUT_RELOAD = 'R',
    INPUT_DETONATE = 'G', INPUT_COVER = 'Q', INPUT_DUCK = 'Ctrl', INPUT_FRONTEND_ACCEPT = 'Enter',
    INPUT_FRONTEND_CANCEL = 'Backspace', INPUT_CELLPHONE_UP = 'Up', INPUT_CELLPHONE_DOWN = 'Down',
    INPUT_MOVE_UP_ONLY = 'W', INPUT_MOVE_DOWN_ONLY = 'S', INPUT_MOVE_LEFT_ONLY = 'A', INPUT_MOVE_RIGHT_ONLY = 'D',
}
function AddTextEntry(key, text) labels[tostring(key)] = tostring(text) end
function AddTextEntryByHash(hashKey, text) labels[hashKey] = tostring(text) end
function GetLabelText(key) return labels[key] or 'NULL' end
local function begin(fmt) cmd = { fmt = fmt, parts = {} } end
local function part(s) if cmd then cmd.parts[#cmd.parts + 1] = s end end
local function render()
    local c = cmd or { fmt = '', parts = {} }
    cmd = nil
    local template = labels[c.fmt] or labels[hash(c.fmt)]
    if not template then
        if c.fmt == 'STRING' or c.fmt == '' then template = '~a~'
        elseif c.fmt == 'CELL_EMAIL_BCON' then template = ('~a~'):rep(#c.parts)
        else template = tostring(c.fmt) end
    end
    local i = 0
    local filled = template:gsub('~([%w_]+)~', function(code)
        if code == 'a' or code == '1' then i = i + 1 return c.parts[i] or '' end
    end)
    local out = filled:gsub('~([%w_]+)~', function(code)
        if code == 'n' then return '\n' end
        if code:sub(1, 6) == 'INPUT_' then
            -- A mapped command: ~INPUT_<hex of GetHashKey(command) | 0x80000000>~ shows the player's key.
            local hex = code:sub(7)
            if #hex >= 8 and #hex <= 16 and hex:match('^%x+$') then
                -- A sign-extended 64-bit hex (GetHashKey is signed) counts by its low 32 bits.
                return '[' .. (N.key_label(tonumber(hex:sub(-8), 16)) or 'unbound') .. ']'
            end
            return '[' .. (inputs[code] or code:sub(7):lower():gsub('_', ' ')) .. ']'
        end
        return ''
    end)
    return out
end
BeginTextCommandThefeedPost = begin
SetNotificationTextEntry = begin
BeginTextCommandDisplayHelp = begin
SetTextComponentFormat = begin
BeginTextCommandPrint = begin
SetTextEntry_2 = begin
BeginTextCommandDisplayText = begin
SetTextEntry = begin
BeginTextCommandSetBlipName = begin
function AddTextComponentSubstringPlayerName(s) part(tostring(s)) end
AddTextComponentString = AddTextComponentSubstringPlayerName
AddTextComponentSubstringKeyboardDisplay = AddTextComponentSubstringPlayerName
AddTextComponentSubstringWebsite = AddTextComponentSubstringPlayerName
function AddTextComponentSubstringTextLabel(label) part(labels[label] or tostring(label)) end
function AddTextComponentInteger(n) part(('%d'):format(math.tointeger(n) or math.floor((tonumber(n) or 0) + 0.5))) end
function AddTextComponentFloat(n, decimals) part(('%.' .. (math.tointeger(decimals) or 2) .. 'f'):format(tonumber(n) or 0)) end
local feed_id = 0
function EndTextCommandThefeedPostTicker(_blink, _showInBrief)
    N.notify(render())
    feed_id = feed_id + 1
    return feed_id
end
DrawNotification = EndTextCommandThefeedPostTicker
function ThefeedRemoveItem(_id) end
function EndTextCommandDisplayHelp(_p0, _loop, _beep, duration) N.help(render(), duration or -1) end
function DisplayHelpTextFromStringLabel(_p0, _loop, _beep, _shape) N.help(render(), -1) end
function DisplayHelpTextThisFrame(message, _p1) begin(message) N.help(render(), 0) end

-- Subtitles: one line at the bottom of the screen; a new one replaces it.
function EndTextCommandPrint(duration, _drawImmediately) N.subtitle(render(), duration or 2500) end
function DrawSubtitleTimed(duration, _p1) N.subtitle(render(), duration or 2500) end
function ClearPrints() N.subtitle('', 0) end

-- SixM v0.5: the on-screen text box (crates/sixm-lua-client/src/textbox.rs). One box at a time; only the resource
-- that asked reads its status and text. The title is a label from AddTextEntry, or the text itself. GTA V's own
-- labels (FMMC_KEY_TIP8 ...) aren't in GTA VI: those show 'Enter text'.
local function box_title(title)
    title = title == nil and '' or title
    local text = labels[title] or labels[hash(title)]
    if text then return text end
    text = tostring(text or title)
    if text == '' or (text:find('_', 1, true) and not text:find('[^A-Z0-9_]')) then return 'Enter text' end
    return text
end
local function open_box(long, kind, title, max, ...)
    local text = {}
    for i = 1, select('#', ...) do
        local s = select(i, ...)
        if s ~= nil then text[#text + 1] = tostring(s) end
    end
    N.textbox_open(kind, box_title(title):gsub('~[%w_]+~', ''), table.concat(text), max, long)
end
function DisplayOnscreenKeyboard(keyboardType, windowTitle, _description, defaultText, concat1, concat2, concat3, maxInputLength)
    open_box(false, keyboardType, windowTitle, maxInputLength, defaultText, concat1, concat2, concat3)
end
function DisplayOnscreenKeyboardWithLongerInitialString(keyboardType, windowTitle, _description, defaultText, concat1, concat2, concat3, concat4, concat5, concat6, concat7, maxInputLength)
    open_box(true, keyboardType, windowTitle, maxInputLength, defaultText, concat1, concat2, concat3, concat4, concat5, concat6, concat7)
end
-- -1 never asked, 0 typing, 1 accepted, 2 cancelled, 3 refused.
UpdateOnscreenKeyboard = N.textbox_status
GetOnscreenKeyboardResult = N.textbox_result
CancelOnscreenKeyboard = N.textbox_cancel
ForceCloseTextInputBox = N.textbox_cancel

-- SixM v0.5: the game's language by GTA's numbers: 0 en-US, 1 fr-FR, 2 de-DE, 3 it-IT, 4 es-ES, 5 pt-BR, 6 pl-PL,
-- 7 ru-RU, 8 ko-KR, 9 zh-TW, 10 ja-JP, 11 es-MX, 12 zh-CN. Windows' own language while the game's isn't known.
function GetCurrentLanguage() return N.language(false) end
function LocalizationGetSystemLanguage() return N.language(true) end

-- SixM v0.2 (protocol 15): game sounds (crates/sixm-lua-client/src/game/sound.rs). Ids come from GetSoundId
-- (or -1: freed when the sound ends). A coordinate or entity sound with isNetwork set is heard by the players of
-- this routing bucket within its range (0 = 60 m, at most 500 m); it stops for them when StopSound or
-- ReleaseSoundId is called, when it finishes, and when its resource stops.
GetSoundId = N.sound_id
ReleaseSoundId = N.sound_release
StopSound = N.sound_stop
HasSoundFinished = N.sound_finished
function SetVariableOnSound(soundId, variable, value) N.sound_var(soundId, variable, value) end
function PlaySound(soundId, audioName, audioRef, _p3, _p4, _p5)
    N.sound_play('PlaySound', soundId, audioName, audioRef, 'frontend', nil, nil, nil, false, 0)
end
function PlaySoundFrontend(soundId, audioName, audioRef, _p3)
    N.sound_play('PlaySoundFrontend', soundId, audioName, audioRef, 'frontend', nil, nil, nil, false, 0)
end
function PlaySoundFromCoord(soundId, audioName, x, y, z, audioRef, isNetwork, range, _p8)
    N.sound_play('PlaySoundFromCoord', soundId, audioName, audioRef, 'coord', x, y, z, isNetwork, range or 0)
end
function PlaySoundFromEntity(soundId, audioName, entity, audioRef, isNetwork, _p5)
    N.sound_play('PlaySoundFromEntity', soundId, audioName, audioRef, 'entity', entity, nil, nil, isNetwork, 0)
end

-- Map blips (crates/sixm-lua-client/src/game/screen.rs). Handles are numbers from 65536 up. Sprites and
-- colours are FiveM's numbers; GTA VI draws them with its own blip types and colour styles (see
-- docs/sixm/scripting.md). Blips a resource made go when it stops.
function AddBlipForCoord(x, y, z) return N.blip_add('AddBlipForCoord', 'coord', x, y, z) end
function AddBlipForEntity(entity) return N.blip_add('AddBlipForEntity', 'entity', entity) end
function AddBlipForRadius(x, y, z, radius)
    return N.blip_add('AddBlipForRadius', 'radius', x, y, z, radius)
end
RemoveBlip = N.blip_remove

-- SixM v0.2 (protocol 12): IPLs, interiors and the door system, on this player's game only (as in FiveM). The
-- server's SetRoutingBucketIpl and the other routing bucket map natives reach every player of a bucket instead.
function RequestIpl(iplName) N.ipl_set('RequestIpl', iplName, true) end
function RemoveIpl(iplName) N.ipl_set('RemoveIpl', iplName, false) end
function IsIplActive(iplName) return N.ipl_active(iplName) end
function GetInteriorAtCoords(x, y, z) return N.interior_at(x, y, z) end
function ActivateInteriorEntitySet(interior, entitySetName) N.entity_set('ActivateInteriorEntitySet', interior, entitySetName, true) end
function DeactivateInteriorEntitySet(interior, entitySetName) N.entity_set('DeactivateInteriorEntitySet', interior, entitySetName, false) end
function IsInteriorEntitySetActive(interior, entitySetName) return N.entity_set_active(interior, entitySetName) end
function RefreshInterior(interior) N.refresh_interior(interior) end
function AddDoorToSystem(doorHash, modelHash, x, y, z, _p5, _scriptDoor, _isLocal) N.door_add(doorHash, modelHash, x, y, z) end
function RemoveDoorFromSystem(doorHash, _p1) N.door_remove(doorHash) end
function DoorSystemSetDoorState(doorHash, state, _requestDoor, _forceUpdate) N.door_state(doorHash, state) end
function DoorSystemSetOpenRatio(doorHash, ajar, _requestDoor, _forceUpdate) N.door_ratio(doorHash, ajar) end
function DoorSystemGetDoorState(doorHash) return N.door_get('DoorSystemGetDoorState', doorHash) or 0 end
function DoorSystemGetOpenRatio(doorHash) local _, r = N.door_get('DoorSystemGetOpenRatio', doorHash) return r or 0.0 end
function IsDoorRegisteredWithSystem(doorHash) return N.door_get('IsDoorRegisteredWithSystem', doorHash) ~= nil end
DoesBlipExist = N.blip_exists
GetBlipFromEntity = N.blip_of_entity
function SetBlipSprite(blip, sprite) N.blip_set('SetBlipSprite', blip, 'sprite', sprite) end
function GetBlipSprite(blip) return N.blip_get(blip, 'sprite') end
function SetBlipColour(blip, colour) N.blip_set('SetBlipColour', blip, 'colour', colour) end
function GetBlipColour(blip) return N.blip_get(blip, 'colour') end
function SetBlipScale(blip, scale) N.blip_set('SetBlipScale', blip, 'scale', scale) end
function SetBlipAlpha(blip, alpha) N.blip_set('SetBlipAlpha', blip, 'alpha', alpha) end
function GetBlipAlpha(blip) return N.blip_get(blip, 'alpha') end
function SetBlipAsShortRange(blip, toggle) N.blip_set('SetBlipAsShortRange', blip, 'short_range', toggle) end
function SetBlipRoute(blip, enabled) N.blip_set('SetBlipRoute', blip, 'route', enabled) end
function SetBlipRouteColour(blip, colour) N.blip_set('SetBlipRouteColour', blip, 'route_colour', colour) end
function DoesBlipHaveGpsRoute(blip) return N.blip_get(blip, 'route') end
function SetBlipFlashes(blip, toggle) N.blip_set('SetBlipFlashes', blip, 'flashes', toggle) end
function IsBlipFlashing(blip) return N.blip_get(blip, 'flashes') end
function SetBlipDisplay(blip, displayId) N.blip_set('SetBlipDisplay', blip, 'display', displayId) end
function IsBlipShortRange(blip) return N.blip_get(blip, 'short_range') end
function SetBlipCoords(blip, x, y, z) N.blip_set('SetBlipCoords', blip, 'coords', x, y, z) end
function GetBlipCoords(blip) return vector3(N.blip_get(blip, 'coords')) end
GetBlipInfoIdCoord = GetBlipCoords
function EndTextCommandSetBlipName(blip) N.blip_set('EndTextCommandSetBlipName', blip, 'name', render()) end
function SetBlipHighDetail(_blip, _toggle) end
function SetBlipCategory(_blip, _index) end
function SetBlipPriority(_blip, _priority) end

-- Drawing: everything below lasts one frame, so draw it from a thread that waits 0 between frames.
-- Text style is set before each text and reset after it, as in FiveM.
local style, draw_origin
local function reset_style()
    style = { font = 0, scale = 0.35, r = 255, g = 255, b = 255, a = 255, align = 1, wl = 0.0, wr = 1.0, outline = false, shadow = false }
end
reset_style()
function SetTextFont(font) style.font = font end
function SetTextScale(_scale, size) style.scale = size or _scale end
function SetTextColour(r, g, b, a) style.r, style.g, style.b, style.a = r, g, b, a end
SetTextColor = SetTextColour
function SetTextCentre(toggle) if toggle then style.align = 0 elseif style.align == 0 then style.align = 1 end end
function SetTextRightJustify(toggle) if toggle then style.align = 2 elseif style.align == 2 then style.align = 1 end end
function SetTextJustification(justify) style.align = math.tointeger(justify) or 1 end
function SetTextWrap(left, right) style.wl, style.wr = left, right end
function SetTextOutline() style.outline = true end
function SetTextDropShadow() style.shadow = true end
function SetTextDropshadow(distance, _r, _g, _b, _a) style.shadow = (distance or 1) ~= 0 end
function SetTextEdge(_p0, _r, _g, _b, _a) style.outline = true end
function SetTextProportional(_p0) end
function SetTextLeading(_p0) end
function EndTextCommandDisplayText(x, y, _p2)
    N.draw_text(render(), x, y, style, draw_origin)
    reset_style()
end
DrawText = EndTextCommandDisplayText
function SetDrawOrigin(x, y, z, _p3) draw_origin = { x = x, y = y, z = z } end
function ClearDrawOrigin() draw_origin = nil end
function DrawRect(x, y, width, height, r, g, b, a) N.draw_rect(x, y, width, height, r, g, b, a, draw_origin) end
function DrawMarker(markerType, posX, posY, posZ, dirX, dirY, dirZ, rotX, rotY, rotZ, scaleX, scaleY, scaleZ, red, green, blue, alpha, bobUpAndDown, faceCamera, p19, rotate, _textureDict, _textureName, _drawOnEnts)
    N.draw_marker(markerType, posX, posY, posZ, dirX, dirY, dirZ, rotX, rotY, rotZ, scaleX, scaleY, scaleZ, red, green, blue, alpha, bobUpAndDown, faceCamera, p19, rotate)
end

-- Checkpoints: drawn by SixM until they are deleted. The reserved number is what types 44 to 46 show.
function CreateCheckpoint(checkpointType, posX1, posY1, posZ1, posX2, posY2, posZ2, diameter, red, green, blue, alpha, reserved)
    return N.checkpoint_add(checkpointType, posX1, posY1, posZ1, posX2, posY2, posZ2, diameter, red, green, blue, alpha, reserved)
end
function DeleteCheckpoint(checkpoint) N.checkpoint_remove(checkpoint) end
function SetCheckpointCylinderHeight(checkpoint, nearHeight, farHeight, radius) N.checkpoint_set(checkpoint, 'height', nearHeight, farHeight, radius) end
function SetCheckpointRgba(checkpoint, red, green, blue, alpha) N.checkpoint_set(checkpoint, 'rgba', red, green, blue, alpha) end
function SetCheckpointIconRgba(checkpoint, red, green, blue, alpha) N.checkpoint_set(checkpoint, 'icon_rgba', red, green, blue, alpha) end
SetCheckpointRgba2 = SetCheckpointIconRgba
function SetCheckpointIconHeight(checkpoint, multiplier) N.checkpoint_set(checkpoint, 'icon_height', multiplier) end
SetCheckpointScale = SetCheckpointIconHeight
function SetCheckpointIconScale(checkpoint, scale) N.checkpoint_set(checkpoint, 'icon_scale', scale) end

-- Gamer tags: names, health bars and icons over peds, drawn by SixM until they are removed.
function CreateFakeMpGamerTag(ped, username, _crewIsPrivate, _crewIsRockstar, crewName, crewRank)
    return N.tag_add('CreateFakeMpGamerTag', false, ped, username, crewName, crewRank)
end
CreateMpGamerTag = CreateFakeMpGamerTag
function CreateMpGamerTagWithCrewColor(player, username, _crewIsPrivate, _crewIsRockstar, crewName, crewRank, crewR, crewG, crewB)
    return N.tag_add('CreateMpGamerTagWithCrewColor', true, player, username, crewName, crewRank, crewR, crewG, crewB)
end
CreateMpGamerTagColor = CreateMpGamerTagWithCrewColor
SetMpGamerTagColor = CreateMpGamerTagWithCrewColor
CreateMpGamerTagForNetPlayer = CreateMpGamerTagWithCrewColor
function RemoveMpGamerTag(tag) N.tag_remove(tag) end
function IsMpGamerTagActive(tag) return N.tag_active(tag) end
function IsMpGamerTagFree(tag) return not N.tag_active(tag) end
function IsMpGamerTagMovieActive() return true end
function IsUpdatingMpGamerTagNameAndCrewDetails(_player) return false end
function SetMpGamerTagName(tag, name) N.tag_set(tag, 'name', name) end
function SetMpGamerTagBigText(tag, text) N.tag_set(tag, 'big_text', text) end
SetMpGamerTagChatting = SetMpGamerTagBigText
function SetMpGamerTagColour(tag, component, hudColour) N.tag_set(tag, 'colour', component, hudColour) end
function SetMpGamerTagAlpha(tag, component, alpha) N.tag_set(tag, 'alpha', component, alpha) end
function SetMpGamerTagVisibility(tag, component, toggle) N.tag_set(tag, 'visible', component, toggle) end
function SetMpGamerTagVisibilityAll(tag, toggle) N.tag_set(tag, 'visible_all', toggle) end
function SetMpGamerTagHealthBarColour(tag, hudColour) N.tag_set(tag, 'health_colour', hudColour) end
SetMpGamerTagHealthBarColor = SetMpGamerTagHealthBarColour
function SetMpGamerTagDisablePlayerHealthSync(tag, toggle) N.tag_set(tag, 'own_health', toggle) end
function SetMpGamerTagOverridePlayerHealth(tag, health, maximumHealth) N.tag_set(tag, 'health', health, maximumHealth) end
function SetMpGamerTagUseVehicleHealth(tag, toggle) N.tag_set(tag, 'vehicle_health', toggle) end
function SetMpGamerTagWantedLevel(tag, level) N.tag_set(tag, 'wanted', level) end
function SetMpGamerTagMpBagLargeCount(tag, count) N.tag_set(tag, 'bags', count) end
function SetMpGamerTagsVisibleDistance(distance) N.tag_distance(distance) end
function SetMpGamerTagsUseVehicleBehavior(_enabled) end
function GetScreenCoordFromWorldCoord(x, y, z) return N.world_to_screen('GetScreenCoordFromWorldCoord', x, y, z) end
function World3dToScreen2d(x, y, z) return N.world_to_screen('World3dToScreen2d', x, y, z) end

-- Key mappings: the player can rebind them in SixM's settings (F8 > Settings > Server key bindings); a
-- '+command' runs '-command' when the key is let go.
function RegisterKeyMapping(commandString, description, defaultMapper, defaultParameter)
    N.key_mapping(tostring(commandString), description, tostring(defaultMapper), defaultParameter)
end

-- FiveM's numbered controls, by the key each has on a PC keyboard (crates/sixm-lua-client/src/controls.rs). One turned
-- off in this frame counts as up; the "Disabled" ones read the key all the same.
function IsDisabledControlPressed(_, control) return (N.control(control)) end
function IsDisabledControlJustPressed(_, control)
    local now, before = N.control(control)
    return now and not before
end
function IsDisabledControlReleased(_, control) return not N.control(control) end
function IsDisabledControlJustReleased(_, control)
    local now, before = N.control(control)
    return before and not now
end
function IsControlPressed(_, control) return not N.control_off(control) and (N.control(control)) end
function IsControlJustPressed(_, control) return not N.control_off(control) and IsDisabledControlJustPressed(0, control) end
function IsControlReleased(_, control) return N.control_off(control) or not N.control(control) end
function IsControlJustReleased(_, control) return not N.control_off(control) and IsDisabledControlJustReleased(0, control) end
function IsControlEnabled(_, control) return not N.control_off(control) end

-- Off for this frame only, as in FiveM: call them every frame for as long as the control is to stay off.
function DisableControlAction(padIndex, control, disableRelatedActions)
    N.disable_control(padIndex or 0, control, true, disableRelatedActions ~= false)
end
function EnableControlAction(padIndex, control, _enableRelatedActions) N.disable_control(padIndex or 0, control, false, true) end
function DisableAllControlActions(padIndex) N.disable_all_controls(padIndex or 0) end

-- The screen to black and back over some milliseconds; drawn by SixM.
function DoScreenFadeOut(duration) N.fade(true, duration) end
function DoScreenFadeIn(duration) N.fade(false, duration) end
function IsScreenFadedOut() local out, done = N.fade_state() return out and done end
function IsScreenFadingOut() local out, done = N.fade_state() return out and not done end
function IsScreenFadedIn() local out, done = N.fade_state() return not out and done end
function IsScreenFadingIn() local out, done = N.fade_state() return not out and not done end

-- SixM: a line in the game's chat box, seen by this player only.
SixM = SixM or {}
function SixM.ChatLine(text) N.chat_line(tostring(text)) end
function SixM.ClearChat() N.clear_chat() end
-- { sent, total, players } while latent event id is on its way, else nil; cancelling answers whether it was.
SixM.GetLatentEventProgress = N.latent_progress
SixM.CancelLatentEvent = N.latent_cancel
-- SixM v0.6: watch another player through the camera (a server ID), and back (nil).
function SixM.SpectatePlayer(serverId) return N.spectate(serverId) end
function SixM.StopSpectating() return N.spectate(nil) end
function SixM.SpectatedPlayer() return N.spectating() end
-- SixM v0.2 (protocol 25): long guns carried on this player's back, for everyone (on unless a resource hides them).
function SixM.ShowBackWeapons(toggle) N.show_back(toggle) end
-- SixM v0.4: what a player's ped sits in: nil on foot, else { vehicle, seat, model }. vehicle is 0 for a car scripts
-- have no handle for; seat is -1 for the driver, nil where it isn't known.
function SixM.GetPedSeat(ped)
    local sits, vehicle, seat, model = N.seat_of(ped)
    if not sits then return nil end
    return { vehicle = vehicle, seat = seat, model = model ~= 0 and model or N.model(vehicle) }
end
-- SixM v0.4: what a ped wears (docs/sixm/clothing.md), as plain data: { { item = , variant = }, ... }.
SixM.GetPedOutfit = N.outfit
SixM.SetPedOutfit = N.set_outfit
-- Whether a server script's outfit is on the ped: client scripts can't change it then.
SixM.IsPedOutfitHeld = N.outfit_held
function SixM.AddPedOutfitItem(ped, item, variant) return N.outfit_item(ped, item, variant, true) end
function SixM.RemovePedOutfitItem(ped, item) return N.outfit_item(ped, item, nil, false) end
function SixM.ResetPedOutfit(ped) return N.reset_outfit('SixM.ResetPedOutfit', ped) end
-- What FiveM's component, prop, drawable and texture numbers stand for: this resource's entries, in place of its last.
SixM.RegisterClothing = N.register_clothing
-- SixM v0.4: SixM's own name tags over other players (on unless a resource hides them).
function SixM.ShowNameTags(toggle) N.show_tags(toggle) end
function NetworkSetInSpectatorMode(toggle, _ped)
    if not toggle then N.spectate(nil) return end
    error('NetworkSetInSpectatorMode: other players\' peds have no handles in SixM yet; use SixM.SpectatePlayer(serverId)', 2)
end
function NetworkIsInSpectatorMode() return N.spectating() ~= 0 end

-- Clothes by FiveM's numbers: what the entries of SixM.RegisterClothing say. A number without one changes nothing and is
-- logged once. Palettes mean nothing here.
function SetPedComponentVariation(ped, componentId, drawableId, textureId, _paletteId)
    N.wear('SetPedComponentVariation', ped, false, componentId, drawableId, textureId)
end
function GetPedDrawableVariation(ped, componentId) return (N.wears(ped, false, componentId)) or 0 end
function GetPedTextureVariation(ped, componentId)
    local _, texture = N.wears(ped, false, componentId)
    return texture or 0
end
function GetPedPaletteVariation(_ped, _componentId) return 0 end
function SetPedPropIndex(ped, componentId, drawableId, textureId, _attach)
    N.wear('SetPedPropIndex', ped, true, componentId, drawableId, textureId)
end
function GetPedPropIndex(ped, componentId) return (N.wears(ped, true, componentId)) or -1 end
function GetPedPropTextureIndex(ped, componentId)
    local _, texture = N.wears(ped, true, componentId)
    return texture or -1
end
function ClearPedProp(ped, propId) N.wear('ClearPedProp', ped, true, propId, -1) end
function ClearAllPedProps(ped) N.clear_props('ClearAllPedProps', ped) end
-- The clothes the ped had before scripts dressed it.
function SetPedDefaultComponentVariation(ped) N.reset_outfit('SetPedDefaultComponentVariation', ped) end
function GetNumberOfPedDrawableVariations(ped, componentId) return N.clothing_count(ped, false, componentId) end
function GetNumberOfPedTextureVariations(ped, componentId, drawableId) return N.clothing_count(ped, false, componentId, drawableId or 0) end
function GetNumberOfPedPropDrawableVariations(ped, propId) return N.clothing_count(ped, true, propId) end
function GetNumberOfPedPropTextureVariations(ped, propId, drawableId) return N.clothing_count(ped, true, propId, drawableId or 0) end
function IsPedComponentVariationValid(ped, componentId, drawableId, textureId)
    return N.clothing_valid(ped, componentId, drawableId, textureId or 0)
end

-- State bags: LocalPlayer.state (writable; replicated writes go to the server), Player(serverId).state
-- and GlobalState (read-only here).
LocalPlayer = { state = H.bag('player:' .. tostring(N.me())) }
function Player(id)
    return { state = H.bag('player:' .. tostring(id)) }
end

-- SixM v0.2: Entity(handle).state of a network entity. Its owner may write it for everyone;
-- state:set(key, value, false) keeps a value in this game. Bags are named 'entity:<network ID>'.
function Entity(entity)
    local id = N.net_id(entity)
    if id < 256 then
        error(id == 0 and 'Entity: only a network entity has a state bag' or 'Entity: use Player(serverId).state for a player', 2)
    end
    return { state = H.bag('entity:' .. id) }
end
function GetEntityFromStateBagName(name)
    local id = tostring(name):match('^entity:(%d+)$')
    return id and N.net_entity(math.tointeger(id)) or 0
end
function GetPlayerFromStateBagName(name)
    local id = tostring(name):match('^player:(%d+)$')
    return id and N.net_known(math.tointeger(id)) and math.tointeger(id) or 0
end

-- SixM v0.3 (protocol 9): voice. Names follow FiveM's native reference; players are server IDs. The server
-- decides who hears whom: targets reach players in this routing bucket, and channels chosen here count only
-- where the server allows client channels (FiveM's sv_mumble).
function MumbleSetVoiceTarget(id) N.voice('set_target', id) end
function MumbleGetVoiceTarget() return N.voice('get_target') end
function MumbleClearVoiceTarget(id) N.voice('clear_target', id) end
function MumbleAddVoiceTargetPlayer(id, player) N.voice('add_target_player', id, player) end
MumbleAddVoiceTargetPlayerByServerId = MumbleAddVoiceTargetPlayer
function MumbleRemoveVoiceTargetPlayer(id, player) N.voice('remove_target_player', id, player) end
MumbleRemoveVoiceTargetPlayerByServerId = MumbleRemoveVoiceTargetPlayer
function MumbleAddVoiceTargetChannel(id, channel) N.voice('add_target_channel', id, channel) end
function MumbleRemoveVoiceTargetChannel(id, channel) N.voice('remove_target_channel', id, channel) end
function MumbleClearVoiceTargetPlayers(id) N.voice('clear_target_players', id) end
function MumbleClearVoiceTargetChannels(id) N.voice('clear_target_channels', id) end
function MumbleSetVoiceChannel(channel) N.voice('set_channel', channel) end
function MumbleClearVoiceChannel() N.voice('set_channel', 0) end
function MumbleGetVoiceChannelFromServerId(serverId) return N.voice('channel_of', serverId) end
function MumbleAddVoiceChannelListen(channel) N.voice('listen', channel, true) end
function MumbleRemoveVoiceChannelListen(channel) N.voice('listen', channel, false) end
function MumbleDoesChannelExist(_channel) return true end
function MumbleIsVoiceChannelListen(channel) return N.voice('is_listening', channel) end
function MumbleSetTalkerProximity(distance) N.voice('set_range', distance) end
function MumbleGetTalkerProximity() return N.voice('get_range') end
MumbleSetAudioInputDistance = MumbleSetTalkerProximity
function MumbleSetAudioOutputDistance(distance) N.voice('set_output_distance', distance) end
function MumbleGetAudioOutputDistance() return N.voice('get_output_distance') end
function MumbleSetVolumeOverride(player, volume) N.voice('set_volume', player, volume) end
MumbleSetVolumeOverrideByServerId = MumbleSetVolumeOverride
function MumbleIsPlayerTalking(player) return N.voice('talking', player) end
NetworkIsPlayerTalking = MumbleIsPlayerTalking
function MumbleIsConnected() return N.voice('connected') end
function MumbleSetActive(state) N.voice('set_active', state) end
function MumbleIsActive() return N.voice('active') end
function NetworkSetVoiceActive(state) N.voice('set_active', state) end
NetworkSetTalkerProximity = MumbleSetTalkerProximity
NetworkGetTalkerProximity = MumbleGetTalkerProximity
NetworkSetVoiceChannel = MumbleSetVoiceChannel
NetworkClearVoiceChannel = MumbleClearVoiceChannel
-- Accepted for compatibility; SixM has one voice server (the game server).
function MumbleSetAudioInputIntent(_intent) end
function MumbleSetServerAddress(_address, _port) end

-- Submixes: buses voices go through, with a radio effect, connections and a volume for each ear. -1 is no submix.
function CreateAudioSubmix(name) return N.submix('create', 'CreateAudioSubmix', name) end
function SetAudioSubmixEffectRadioFx(submix, slot) N.submix('radio', 'SetAudioSubmixEffectRadioFx', submix, slot) end
function SetAudioSubmixEffectParamInt(submix, slot, param, value) N.submix('param', 'SetAudioSubmixEffectParamInt', submix, slot, param, value) end
function SetAudioSubmixEffectParamFloat(submix, slot, param, value) N.submix('param', 'SetAudioSubmixEffectParamFloat', submix, slot, param, value) end
function AddAudioSubmixOutput(submix, output) N.submix('connect', 'AddAudioSubmixOutput', submix, output) end
-- Voices play on two channels, so only the front volumes count.
function SetAudioSubmixOutputVolumes(submix, outputSlot, frontLeft, frontRight, _rearLeft, _rearRight, _channel5, _channel6)
    N.submix('volumes', 'SetAudioSubmixOutputVolumes', submix, outputSlot, frontLeft, frontRight)
end
function MumbleSetSubmixForServerId(serverId, submix) N.submix('player', 'MumbleSetSubmixForServerId', submix, serverId) end
function SixM.SetMpGamerTagRgb(tag, component, red, green, blue) N.tag_set(tag, 'rgb', component, red, green, blue) end
function SixM.SetSubmixForEveryone(submix) N.submix('everyone', 'SixM.SetSubmixForEveryone', submix) end
-- SixM v0.5: browser UI, as FiveM's NUI (crates/sixm-lua-client/src/nui.rs, crates/sixm-nui). The resource's
-- `ui_page` opens when it starts; messages arrive on the page as `message` events with the table in
-- `event.data`; the page calls back with fetch(`https://${GetParentResourceName()}/name`, { method: 'POST',
-- body: JSON.stringify(data) }), answered by cb(result).
local nui_prefix = '__cfx_nui:'
function SendNUIMessage(message) return N.nui_send(message) end
function SendNuiMessage(jsonString) return N.nui_send_raw('SendNuiMessage', tostring(jsonString)) end
function RegisterNuiCallbackType(callbackType) N.nui_register(tostring(callbackType)) end
-- A handler of '__cfx_nui:<name>' gets FiveM's (data, cb): the request's JSON decoded, and a function that
-- answers the page (once) with a table, string, number or boolean.
local shared_add_handler = AddEventHandler
function AddEventHandler(name, fn)
    if type(name) == 'string' and name:sub(1, #nui_prefix) == nui_prefix and type(fn) == 'function' then
        local handler = fn
        fn = function(body, request)
            local answered = false
            return handler(N.nui_decode(body), function(result)
                if answered then return end
                answered = true
                N.nui_reply(request, result)
            end)
        end
    end
    return shared_add_handler(name, fn)
end
function RegisterNUICallback(callbackType, callback)
    RegisterNuiCallbackType(callbackType)
    return AddEventHandler(nui_prefix .. tostring(callbackType), callback)
end
RegisterNuiCallback = RegisterNUICallback
function SetNuiFocus(hasFocus, hasCursor) N.nui_focus(hasFocus == true, hasCursor == true) end
function SetNuiFocusKeepInput(keepInput) N.nui_keep_input(keepInput == true) end
function IsNuiFocused() return N.nui_focused() end
function IsNuiFocusKeepingInput() return N.nui_keeping_input() end
function GetNuiCursorPosition() return N.nui_cursor() end
function SendLoadingScreenMessage(jsonString) return N.nui_send_raw('SendLoadingScreenMessage', tostring(jsonString)) end
-- SixM extension. nil when this resource has no active loading page.
function SixMIsLoadingScreenReady() return N.nui_loadscreen_ready() end
function ShutdownLoadingScreenNui() N.nui_loadscreen_done() end
-- The game's own loading screen is over before scripts run.
function ShutdownLoadingScreen() end

-- Nothing to ask for: SetEntityCoords moves the player by the game's long teleport, which loads the place itself.
function RequestCollisionAtCoord(_x, _y, _z) end
function HasCollisionLoadedAroundEntity(entity) return N.exists(entity) end
function HaveAllStreamingRequestsCompleted(ped) return N.exists(ped) end
function NetworkSetLocalPlayerSyncLookAt(_toggle) end
-- Moves the player there. The game brings a dead player back by itself (docs/sixm/stock-resources.md).
function NetworkResurrectLocalPlayer(x, y, z, heading, ...)
    local ped = PlayerPedId()
    SetEntityCoordsNoOffset(ped, x, y, z, false, false, false)
    SetEntityHeading(ped, heading or 0.0)
end
-- Without control: every control of the player is off (DisableAllControlActions) until it is given back, or until the
-- resource stops.
do
    local off, running = false, false
    function SetPlayerControl(_player, toggle, _flags)
        off = not toggle
        if not off or running then return end
        running = true
        CreateThread(function()
            while off do
                DisableAllControlActions(0)
                Wait(0)
            end
            running = false
        end)
    end
    function IsPlayerControlOn(_player) return not off end
end
-- Not read from the game yet: never in the pause menu, never under a parachute.
function IsPauseMenuActive() return false end
function GetPedParachuteState(_ped) return -1 end

-- Settings the big frameworks make as they load, with no known counterpart in GTA VI or none used yet: here so that
-- the rest of their code runs. Each says once that it does nothing.
for _, name in ipairs({
    'SetEntityCollision', 'SetHudComponentSize', 'SetHudComponentPosition', 'DisplayAmmoThisFrame', 'SetAudioFlag',
    'SetUserRadioControlEnabled', 'SetVehRadioStation', 'SetPlayerTargetingMode', 'SetPlayerHealthRechargeMultiplier',
    'SetPedConfigFlag', 'ToggleUsePickupsForPlayer', 'DisablePlayerVehicleRewards',
    'SetDefaultVehicleNumberPlateTextPattern', 'SetAmbientVehicleRangeMultiplierThisFrame', 'SetRichPresence',
    'SetDiscordAppId', 'SetDiscordRichPresenceAsset', 'SetDiscordRichPresenceAssetText', 'SetDiscordRichPresenceAction',
}) do
    local told = false
    _G[name] = function()
        if told then return end
        told = true
        print(name .. ' does nothing in SixM yet')
    end
end
-- In-world pages, as FiveM's DUI (crates/sixm-nui/src/dui.rs): a page of its own size that shows on a runtime
-- texture. They close when the resource stops. 0 and '' stand for a page that couldn't open (it's in the log).
function CreateDui(url, width, height) return N.dui_create(tostring(url), width, height) end
function DestroyDui(duiObject) N.dui_destroy(duiObject) end
function IsDuiAvailable(duiObject) return N.dui_available(duiObject) end
function GetDuiHandle(duiObject) return N.dui_handle(duiObject) end
function SetDuiUrl(duiObject, url) N.dui_set_url(duiObject, tostring(url)) end
function SendDuiMessage(duiObject, jsonString) N.dui_send(duiObject, tostring(jsonString)) end
function SendDuiMouseMove(duiObject, x, y) N.dui_mouse(duiObject, 'move', x, y) end
function SendDuiMouseDown(duiObject, button) N.dui_mouse(duiObject, 'down', button) end
function SendDuiMouseUp(duiObject, button) N.dui_mouse(duiObject, 'up', button) end
function SendDuiMouseWheel(duiObject, deltaY, deltaX) N.dui_mouse(duiObject, 'wheel', deltaY, deltaX) end
function CreateRuntimeTxd(name) return N.txd_create(tostring(name)) end
function CreateRuntimeTextureFromDuiHandle(txd, txn, duiHandle) return N.dui_texture(txd, tostring(txn), tostring(duiHandle)) end
-- Runtime dictionaries are always loaded; the game's own aren't reachable yet.
function RequestStreamedTextureDict(_textureDict, _p1) end
function HasStreamedTextureDictLoaded(textureDict) return N.txd_has(tostring(textureDict)) end
function SetStreamedTextureDictAsNoLongerNeeded(_textureDict) end
function AddReplaceTexture(_origTxd, _origTxn, _newTxd, _newTxn) N.texture_replace_note('AddReplaceTexture') end
function RemoveReplaceTexture(_origTxd, _origTxn) end
function DrawSprite(textureDict, textureName, screenX, screenY, width, height, heading, red, green, blue, alpha)
    N.draw_sprite(tostring(textureDict), tostring(textureName), draw_origin, screenX, screenY, width, height, heading, red, green, blue, alpha)
end
-- One triangle in the world. It shows from the side its corners go round counter-clockwise.
function DrawSpritePoly(x1, y1, z1, x2, y2, z2, x3, y3, z3, red, green, blue, alpha, textureDict, textureName, u1, v1, w1, u2, v2, w2, u3, v3, w3)
    N.draw_sprite_poly(tostring(textureDict), tostring(textureName), x1, y1, z1, x2, y2, z2, x3, y3, z3, red, green, blue, alpha, u1, v1, w1, u2, v2, w2, u3, v3, w3)
end
DrawTexturedPoly = DrawSpritePoly
-- For JavaScript scripts (prelude.js): answer a callback with JSON text.
function SixMNuiReplyJson(request, jsonText) return N.nui_reply_raw(request, tostring(jsonText)) end

-- SixM v0.2 (protocol 18): explosions, fires and particle effects (crates/sixm-lua-client/src/effects.rs).
-- The game shows them at once; the server checks them, runs explosionEvent, fireEvent and ptFxEvent, and relays
-- them. Explosion types are GTA VI's own numbers; asset and effect names are hashed like GetHashKey. As in FiveM,
-- a vector3 may stand for three coordinates.
local flat = H.flat
function AddExplosion(...)
    local x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake, noDamage = flat(...)
    N.fx_explode(x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake, noDamage)
end
function AddOwnedExplosion(ped, ...)
    local x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake = flat(...)
    N.fx_explode(x, y, z, explosionType, damageScale, isAudible, isInvisible, cameraShake, false, ped or 0)
end
function StartScriptFire(...) return N.fx_fire(flat(...)) end
function RemoveScriptFire(fireHandle) N.fx_fire_out(fireHandle) end
function StopFireInRange(...) N.fx_fire_clear(flat(...)) end
-- Script fires SixM knows of (started here, by other players or by the server), not the game's own.
function GetNumberOfFiresInRange(...) return N.fx_fires_near(flat(...)) end
function GetClosestFirePos(...)
    local found, fx, fy, fz = N.fx_closest_fire(flat(...))
    return found, vector3(fx, fy, fz)
end
function RequestNamedPtfxAsset(fxName) N.fx_asset('RequestNamedPtfxAsset', fxName) end
function HasNamedPtfxAssetLoaded(fxName) return N.fx_asset('HasNamedPtfxAssetLoaded', fxName) end
function RemoveNamedPtfxAsset(fxName) N.fx_asset('RemoveNamedPtfxAsset', fxName) end
function UseParticleFxAsset(name) N.fx_asset('UseParticleFxAsset', name) end
UseParticleFxAssetNextCall = UseParticleFxAsset
local function at(native, networked, looped, effectName, ...)
    local x, y, z, xRot, yRot, zRot, scale, xAxis, yAxis, zAxis = flat(...)
    return N.fx_start(native, networked, looped, false, effectName, 0, x, y, z, xRot, yRot, zRot, scale, xAxis, yAxis, zAxis)
end
local function on(native, networked, looped, effectName, entity, ...)
    local ox, oy, oz, xRot, yRot, zRot, scale, xAxis, yAxis, zAxis = flat(...)
    return N.fx_start(native, networked, looped, true, effectName, entity, ox, oy, oz, xRot, yRot, zRot, scale, xAxis, yAxis, zAxis)
end
-- On a bone: bones aren't mapped for GTA VI yet, so these play on the ped itself, at the offset.
local function bone(native, networked, looped, effectName, ped, ...)
    local ox, oy, oz, xRot, yRot, zRot, _boneIndex, scale, xAxis, yAxis, zAxis = flat(...)
    return N.fx_start(native, networked, looped, true, effectName, ped, ox, oy, oz, xRot, yRot, zRot, scale, xAxis, yAxis, zAxis)
end
function StartParticleFxNonLoopedAtCoord(...) return at('StartParticleFxNonLoopedAtCoord', false, false, ...) end
function StartNetworkedParticleFxNonLoopedAtCoord(...) return at('StartNetworkedParticleFxNonLoopedAtCoord', true, false, ...) end
function StartParticleFxLoopedAtCoord(...) return at('StartParticleFxLoopedAtCoord', false, true, ...) end
function StartNetworkedParticleFxLoopedAtCoord(...) return at('StartNetworkedParticleFxLoopedAtCoord', true, true, ...) end
function StartParticleFxNonLoopedOnEntity(...) return on('StartParticleFxNonLoopedOnEntity', false, false, ...) end
function StartNetworkedParticleFxNonLoopedOnEntity(...) return on('StartNetworkedParticleFxNonLoopedOnEntity', true, false, ...) end
function StartParticleFxLoopedOnEntity(...) return on('StartParticleFxLoopedOnEntity', false, true, ...) end
function StartNetworkedParticleFxLoopedOnEntity(...) return on('StartNetworkedParticleFxLoopedOnEntity', true, true, ...) end
function StartParticleFxNonLoopedOnPedBone(...) return bone('StartParticleFxNonLoopedOnPedBone', false, false, ...) end
function StartNetworkedParticleFxNonLoopedOnPedBone(...) return bone('StartNetworkedParticleFxNonLoopedOnPedBone', true, false, ...) end
function StartParticleFxLoopedOnPedBone(...) return bone('StartParticleFxLoopedOnPedBone', false, true, ...) end
function StartNetworkedParticleFxLoopedOnEntityBone(...) return bone('StartNetworkedParticleFxLoopedOnEntityBone', true, true, ...) end
function StopParticleFxLooped(ptfxHandle, _p1) N.fx_stop(ptfxHandle) end
function RemoveParticleFx(ptfxHandle, _p1) N.fx_stop(ptfxHandle) end
function DoesParticleFxLoopedExist(ptfxHandle) return N.fx_exists(ptfxHandle) end
-- Colour, alpha, scale and evolution of effects aren't mapped for GTA VI yet: accepted and ignored.
function SetParticleFxNonLoopedColour(_r, _g, _b) end
function SetParticleFxNonLoopedAlpha(_alpha) end
function SetParticleFxLoopedColour(_handle, _r, _g, _b, _p4) end
function SetParticleFxLoopedAlpha(_handle, _alpha) end
function SetParticleFxLoopedScale(_handle, _scale) end
function SetParticleFxLoopedEvolution(_handle, _name, _value, _p3) end

-- SixM v0.2 (protocol 13): animations, scenarios and attachments (crates/sixm-lua-client/src/game/anim.rs). What
-- a script does to the player's own ped, and props attached to it, every other player sees too, and players who
-- arrive later. Load a dictionary with RequestAnimDict and wait for HasAnimDictLoaded before TaskPlayAnim.
function RequestAnimDict(dict) N.anim_dict('request', dict) end
function HasAnimDictLoaded(dict) return N.anim_dict('loaded', dict) end
function RemoveAnimDict(dict) N.anim_dict('remove', dict) end
function DoesAnimDictExist(dict) return N.anim_dict('exists', dict) end
function TaskPlayAnim(ped, dict, name, blendIn, blendOut, duration, flag, playbackRate, _lockX, _lockY, _lockZ)
    N.play(ped, dict, name, blendIn, blendOut, duration, flag, playbackRate)
end
function TaskPlayAnimAdvanced(ped, dict, name, _x, _y, _z, _rx, _ry, _rz, blendIn, blendOut, duration, flag, _animTime, _p14, _p15)
    N.play(ped, dict, name, blendIn, blendOut, duration, flag, 0)
end
function StopAnimTask(ped, dict, name, blendOut) N.stop(ped, dict, name, blendOut) end
function IsEntityPlayingAnim(entity, dict, name, _taskFlag) return N.playing(entity, dict, name) end
function ClearPedTasks(ped) N.clear(ped, 0) end
function ClearPedTasksImmediately(ped) N.clear(ped, 1) end
function ClearPedSecondaryTask(ped) N.clear(ped, 2) end
function TaskStartScenarioInPlace(ped, name, _timeToLeave, playEnterAnim)
    N.scenario(ped, name, nil, nil, nil, nil, playEnterAnim)
end
function TaskStartScenarioAtPosition(ped, name, x, y, z, heading, _duration, _sittingScenario, _teleport)
    N.scenario(ped, name, x, y, z, heading, false)
end
function IsPedUsingScenario(ped, name) return N.using_scenario(ped, name) end
function IsPedUsingAnyScenario(ped) return N.using_scenario(ped, nil) end
function GetPedBoneIndex(ped, boneId) return N.bone(ped, boneId) end
function AttachEntityToEntity(entity1, entity2, boneIndex, x, y, z, xRot, yRot, zRot, p9, useSoftPinning, collision, isPed, vertexIndex, fixedRot)
    N.attach(entity1, entity2, boneIndex, x, y, z, xRot, yRot, zRot, p9, useSoftPinning, collision, isPed, vertexIndex, fixedRot)
end
function DetachEntity(entity, dynamic, collision) N.detach(entity, dynamic, collision) end
function GetEntityAttachedTo(entity) return N.attached_to(entity) end
function IsEntityAttached(entity) return N.attached_to(entity) ~= 0 end
function IsEntityAttachedToEntity(from, to) return to ~= 0 and N.attached_to(from) == to end

-- A vector may stand for the coordinates these take (the effects above do it themselves).
function Vdist2(x1, y1, z1, x2, y2, z2) return (x1 - x2) ^ 2 + (y1 - y2) ^ 2 + (z1 - z2) ^ 2 end
function Vdist(...) return Vdist2(...) ^ 0.5 end
function GetDistanceBetweenCoords(x1, y1, z1, x2, y2, z2, useZ)
    return Vdist2(x1, y1, useZ and z1 or 0.0, x2, y2, useZ and z2 or 0.0) ^ 0.5
end

H.flatten(_G, [[
    GetDistanceBetweenCoords Vdist Vdist2
    SetEntityCoords SetEntityCoordsNoOffset CreateVehicle CreatePed CreateObject CreateObjectNoOffset
    ClearArea ClearAreaOfEverything ClearAreaOfPeds ClearAreaOfVehicles PlaySoundFromCoord AddBlipForCoord
    AddBlipForRadius SetBlipCoords GetInteriorAtCoords AddDoorToSystem SetDrawOrigin DrawMarker CreateCheckpoint
    GetScreenCoordFromWorldCoord World3dToScreen2d TaskStartScenarioAtPosition AttachEntityToEntity DrawSpritePoly DrawTexturedPoly
]])

-- Which side a shared script runs on, and the game's name.
function IsDuplicityVersion() return false end
function GetGameName() return 'gta6' end

-- In SixM the server decides who can hurt whom (docs/sixm/routing-buckets.md), so these leave it as it is.
do
    local told = false
    local function server_decides(name)
        if told then return end
        told = true
        print(name .. ' does nothing in SixM: the server decides whether players can hurt each other')
    end
    function NetworkSetFriendlyFireOption(_toggle) server_decides('NetworkSetFriendlyFireOption') end
    function SetCanAttackFriendly(_ped, _toggle, _p2) server_decides('SetCanAttackFriendly') end
end
