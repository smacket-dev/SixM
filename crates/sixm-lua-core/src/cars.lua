-- SixM v0.2 (protocol 38): cars' locks, damage, parts, plates and fuel, in client and in server scripts
-- (docs/sixm/vehicles.md "Damage, parts, plates and fuel"). Written from FiveM's public documentation only. Doors,
-- windows and tyres count from 0. A client's changes reach others when this player owns the vehicle.
do
local N = ...
local ipairs = ipairs

local function has(native, vehicle, list, index)
    local s = N.car(native, vehicle)
    for _, i in ipairs(s and s[list] or {}) do
        if i == index then return true end
    end
    return false
end
local function value(native, vehicle, key, none)
    local s = N.car(native, vehicle)
    if s == nil or s[key] == nil then return none end
    return s[key]
end

function SetVehicleDoorsLocked(vehicle, doorLockStatus) N.car_edit('SetVehicleDoorsLocked', vehicle, 'lock', doorLockStatus) end
function GetVehicleDoorLockStatus(vehicle) return value('GetVehicleDoorLockStatus', vehicle, 'lockStatus', 0) end
function SetVehicleDoorOpen(vehicle, doorIndex, _loose, _openInstantly) N.car_edit('SetVehicleDoorOpen', vehicle, 'door', doorIndex, true) end
function SetVehicleDoorShut(vehicle, doorIndex, _closeInstantly) N.car_edit('SetVehicleDoorShut', vehicle, 'door', doorIndex, false) end
function SetVehicleDoorBroken(vehicle, doorIndex, _deleteDoor) N.car_edit('SetVehicleDoorBroken', vehicle, 'door_broken', doorIndex) end
-- FiveM: how far it is open, 0 to 7. Here it is one or the other.
function GetVehicleDoorStatus(vehicle, doorIndex) return has('GetVehicleDoorStatus', vehicle, 'doorsOpen', doorIndex) and 7 or 0 end
function IsVehicleDoorDamaged(vehicle, doorIndex) return has('IsVehicleDoorDamaged', vehicle, 'doorsBroken', doorIndex) end

function RollDownWindow(vehicle, windowIndex) N.car_edit('RollDownWindow', vehicle, 'window', windowIndex, true) end
function RollUpWindow(vehicle, windowIndex) N.car_edit('RollUpWindow', vehicle, 'window', windowIndex, false) end
function SmashVehicleWindow(vehicle, windowIndex) N.car_edit('SmashVehicleWindow', vehicle, 'window_gone', windowIndex) end
function RemoveVehicleWindow(vehicle, windowIndex) N.car_edit('RemoveVehicleWindow', vehicle, 'window_gone', windowIndex) end
function IsVehicleWindowIntact(vehicle, windowIndex)
    return N.car('IsVehicleWindowIntact', vehicle) ~= nil and not has('IsVehicleWindowIntact', vehicle, 'windowsBroken', windowIndex)
end

function SetVehicleTyreBurst(vehicle, index, _onRim, _damage) N.car_edit('SetVehicleTyreBurst', vehicle, 'tyre', index, true) end
function SetVehicleTyreFixed(vehicle, tyreIndex) N.car_edit('SetVehicleTyreFixed', vehicle, 'tyre', tyreIndex, false) end
function IsVehicleTyreBurst(vehicle, wheelID, _completely) return has('IsVehicleTyreBurst', vehicle, 'tyresBurst', wheelID) end
function SetVehicleTyresCanBurst(vehicle, toggle) N.car_edit('SetVehicleTyresCanBurst', vehicle, 'tyres_proof', not toggle or toggle == 0) end
function GetVehicleTyresCanBurst(vehicle) return value('GetVehicleTyresCanBurst', vehicle, 'tyresCanBurst', false) end

function SetVehicleBodyHealth(vehicle, value) N.car_edit('SetVehicleBodyHealth', vehicle, 'body', value) end
function GetVehicleBodyHealth(vehicle) return value('GetVehicleBodyHealth', vehicle, 'bodyHealth', 0.0) end
function SetVehicleEngineHealth(vehicle, health) N.car_edit('SetVehicleEngineHealth', vehicle, 'engine', health) end
function GetVehicleEngineHealth(vehicle) return value('GetVehicleEngineHealth', vehicle, 'engineHealth', 0.0) end
function SetVehiclePetrolTankHealth(vehicle, health) N.car_edit('SetVehiclePetrolTankHealth', vehicle, 'tank', health) end
function GetVehiclePetrolTankHealth(vehicle) return value('GetVehiclePetrolTankHealth', vehicle, 'tankHealth', 0.0) end
function SetVehicleDirtLevel(vehicle, dirtLevel) N.car_edit('SetVehicleDirtLevel', vehicle, 'dirt', dirtLevel) end
function GetVehicleDirtLevel(vehicle) return value('GetVehicleDirtLevel', vehicle, 'dirtLevel', 0.0) end
function SetVehicleFixed(vehicle) N.car_edit('SetVehicleFixed', vehicle, 'fix') end
function SetVehicleDeformationFixed(vehicle) N.car_edit('SetVehicleDeformationFixed', vehicle, 'smooth') end

function SetVehicleNumberPlateText(vehicle, plateText) N.car_edit('SetVehicleNumberPlateText', vehicle, 'plate', plateText) end
-- Eight characters, with the spaces, as in FiveM.
function GetVehicleNumberPlateText(vehicle) return value('GetVehicleNumberPlateText', vehicle, 'plate', nil) end

function SetVehicleFuelLevel(vehicle, level) N.car_edit('SetVehicleFuelLevel', vehicle, 'fuel', level) end
function GetVehicleFuelLevel(vehicle) return value('GetVehicleFuelLevel', vehicle, 'fuelLevel', 0.0) end

-- SixM: the parts fitted to a vehicle, as a list of the game's hashes, and all of them at once.
function SixM.GetVehicleParts(vehicle) return value('SixM.GetVehicleParts', vehicle, 'parts', nil) end
function SixM.SetVehicleParts(vehicle, parts) N.car_edit('SixM.SetVehicleParts', vehicle, 'parts', parts) end
-- SixM: all of the above as one plain table, which JSON and state bags take, and back. What a table leaves out stays.
function SixM.GetVehicleProperties(vehicle)
    local s = N.car('SixM.GetVehicleProperties', vehicle)
    if s == nil then return nil end
    s.model, s.dents = GetEntityModel(vehicle), N.car_dents(vehicle)
    return s
end
function SixM.SetVehicleProperties(vehicle, properties) N.car_edit('SixM.SetVehicleProperties', vehicle, 'all', properties) end
end
