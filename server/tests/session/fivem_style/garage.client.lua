-- A garage: take the car out, put it back, and remember the last one on this PC.
local out

local function SpawnVehicle(model, spawn, cb)
    local hash = GetHashKey(model)
    RequestModel(hash)
    while not HasModelLoaded(hash) do Citizen.Wait(0) end
    local vehicle = CreateVehicle(hash, spawn.x, spawn.y, spawn.z, spawn.w, true, false)
    SetModelAsNoLongerNeeded(hash)
    cb(vehicle)
end

RegisterNetEvent('garage:spawn', function(car, spawn)
    SpawnVehicle(car.model, spawn, function(vehicle)
        out = vehicle
        SetPedIntoVehicle(PlayerPedId(), vehicle, -1)
        SetResourceKvp('garage:last', json.encode({ plate = car.plate, at = { x = spawn.x, y = spawn.y } }))
        local last = json.decode(GetResourceKvpString('garage:last'))
        print(('out: %s %s, heading %.0f'):format(last.plate, last.at.x, spawn.w))
    end)
end)

RegisterCommand('garage', function(source, args)
    local coords = GetEntityCoords(PlayerPedId())
    if GetDistanceBetweenCoords(coords, Config.Garage.coords.xyz, true) > 10.0 then
        print('too far: ' .. math.floor(#(coords - Config.Garage.coords.xyz)))
        return
    end
    if out and DoesEntityExist(out) then
        DeleteVehicle(out)
        out = nil
        TriggerServerEvent('garage:store', args[1])
    else
        TriggerServerEvent('garage:take', args[1])
    end
end, false)
