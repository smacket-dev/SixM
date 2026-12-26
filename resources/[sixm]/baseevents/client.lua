-- SixM stock baseevents, client side. Written from FiveM's public documentation of the events.

local function say(name, ...)
    TriggerEvent('baseevents:' .. name, ...)
    TriggerServerEvent('baseevents:' .. name, ...)
end

-- A script's handle for a vehicle means nothing on another machine, so its network ID goes along last.
local function sayVehicle(name, at)
    local net = at.vehicle ~= 0 and NetworkGetEntityIsNetworked(at.vehicle) and NetworkGetNetworkIdFromEntity(at.vehicle) or 0
    say(name, at.vehicle, at.seat or -1, at.name, net)
end

local function modelName(model) return ('0x%08X'):format((model or 0) & 0xFFFFFFFF) end

RegisterNetEvent('sixm:baseevents:died', function(killer, weapon)
    local p = GetEntityCoords(PlayerPedId())
    local coords = { p.x, p.y, p.z }
    if killer ~= 0 and killer ~= GetPlayerServerId(PlayerId()) then
        local player = GetPlayerFromServerId(killer)
        local ped = player ~= -1 and GetPlayerPed(player) or 0
        local sits = ped ~= 0 and SixM.GetPedSeat(ped) or nil
        local at = ped ~= 0 and GetEntityCoords(ped) or nil
        local kind, name = 2, sits and modelName(sits.model) or ''
        local seat = sits and sits.seat or (sits and -1 or 0)
        local where = at and { at.x, at.y, at.z } or coords
        -- FiveM's documentation and its scripts spell these fields in two ways: both are there.
        say('onPlayerKilled', killer, {
            killerType = kind, weaponHash = weapon, killerInVeh = sits ~= nil, killerVehSeat = seat, killerVehName = name, deathCoords = coords,
            killertype = kind, weaponhash = weapon, killerinveh = sits ~= nil, killervehseat = seat, killervehname = name, killerpos = where,
        })
    else
        say('onPlayerDied', killer ~= 0 and 2 or -1, coords)
    end
    say('onPlayerWasted', coords)
end)

CreateThread(function()
    local was
    while true do
        local ped = PlayerPedId()
        local now = ped ~= 0 and SixM.GetPedSeat(ped) or nil
        if now then now.name = modelName(now.model) end
        local same = was and now and was.vehicle == now.vehicle and was.model == now.model
        if was and not same then sayVehicle('leftVehicle', was) end
        if now and not same then sayVehicle('enteredVehicle', now) end
        was = now
        Wait(100)
    end
end)
