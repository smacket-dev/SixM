-- SixM stock vehicle controls. Every command works from the chat or F8, and on a key: players bind them in
-- F8 > Settings > Server key bindings. Only the indicators have default keys, since the game has its own keys
-- for the others. Other players see the change when this player drives the vehicle.

local FLIP_REACH = 6.0        -- metres from the last vehicle
local FLIP_MAX_SPEED = 2.0    -- m/s: not while it still rolls
local FLIP_COOLDOWN = 5000    -- ms
local TIPPED = 60.0           -- degrees off upright
local WATCH_EVERY = 250       -- ms

local last = 0                -- the vehicle this player was in last
local lastPos, speed = nil, 0.0
local flippedAt = -FLIP_COOLDOWN

local function say(text) SixM.ChatLine(text) end

CreateThread(function()
    while true do
        local vehicle = GetVehiclePedIsIn(PlayerPedId(), false)
        if vehicle ~= 0 and vehicle ~= last then last, lastPos, speed = vehicle, nil, 0.0 end
        if last ~= 0 then
            if DoesEntityExist(last) then
                local pos = GetEntityCoords(last)
                if lastPos then speed = vector_length(pos - lastPos) * 1000.0 / WATCH_EVERY end
                lastPos = pos
            else
                last, lastPos, speed = 0, nil, 0.0
            end
        end
        Wait(WATCH_EVERY)
    end
end)

-- Runs `use` on the vehicle the player is in, or says there is none.
local function command(name, description, key, use)
    RegisterCommand(name, function()
        local vehicle = GetVehiclePedIsIn(PlayerPedId(), false)
        if vehicle == 0 then say('You are not in a vehicle.') else use(vehicle) end
    end, false)
    RegisterKeyMapping(name, description, 'keyboard', key)
end

command('engine', 'Vehicle: engine on or off', '', function(vehicle)
    SetVehicleEngineOn(vehicle, not GetIsVehicleEngineRunning(vehicle), false, true)
end)

-- Up to the game, then low beams, high beams, and off. The game can't say which of these a vehicle is on, so this
-- remembers it for the vehicle it was last used on.
local STEPS = {
    { lights = 0, high = false, text = 'Headlights: automatic' },
    { lights = 2, high = false, text = 'Headlights: low beams' },
    { lights = 2, high = true, text = 'Headlights: high beams' },
    { lights = 1, high = false, text = 'Headlights: off' },
}
local step, stepOf = 1, 0
command('headlights', 'Vehicle: headlights auto, low, high, off', '', function(vehicle)
    if vehicle ~= stepOf then step, stepOf = 1, vehicle end
    step = step % #STEPS + 1
    SetVehicleLights(vehicle, STEPS[step].lights)
    SetVehicleFullbeam(vehicle, STEPS[step].high)
    say(STEPS[step].text)
end)

local NONE, LEFT, RIGHT, BOTH = 0, 1, 2, 3
local function indicate(vehicle, want)
    if GetVehicleIndicatorLights(vehicle) == want then want = NONE end
    SetVehicleIndicatorLights(vehicle, 1, want == LEFT or want == BOTH)
    SetVehicleIndicatorLights(vehicle, 0, want == RIGHT or want == BOTH)
end
command('indicateleft', 'Vehicle: left indicator', 'MINUS', function(vehicle) indicate(vehicle, LEFT) end)
command('indicateright', 'Vehicle: right indicator', 'EQUALS', function(vehicle) indicate(vehicle, RIGHT) end)
command('hazards', 'Vehicle: hazard lights', 'BACK', function(vehicle) indicate(vehicle, BOTH) end)

command('siren', 'Vehicle: siren on or off', '', function(vehicle)
    SetVehicleSiren(vehicle, not IsVehicleSirenOn(vehicle))
end)

-- The siren's lights without its sound. The game tells only while the siren is on, so this remembers it for when it
-- is off.
local silent = {}
command('silentsiren', 'Vehicle: siren sound on or off', '', function(vehicle)
    if IsVehicleSirenOn(vehicle) then silent[vehicle] = not IsVehicleSirenAudioOn(vehicle) or nil end
    silent[vehicle] = not silent[vehicle] or nil
    SetVehicleHasMutedSirens(vehicle, silent[vehicle] == true)
    say(silent[vehicle] and 'Siren: lights only' or 'Siren: lights and sound')
end)

-- Puts the vehicle this player is in, or was in last and stands next to, back on its wheels.
RegisterCommand('flip', function()
    local ped = PlayerPedId()
    if last == 0 or not DoesEntityExist(last) or vector_length(GetEntityCoords(ped) - GetEntityCoords(last)) > FLIP_REACH then
        return say('Stand next to the vehicle you were in last.')
    end
    if IsEntityUpright(last, TIPPED) then return say('That vehicle is not tipped over.') end
    if speed > FLIP_MAX_SPEED then return say('Wait until the vehicle stops.') end
    if GetGameTimer() - flippedAt < FLIP_COOLDOWN then return say('Wait a few seconds before you do that again.') end
    flippedAt = GetGameTimer()
    SetVehicleOnGroundProperly(last)
end, false)
RegisterKeyMapping('flip', 'Vehicle: put it back on its wheels', 'keyboard', '')
