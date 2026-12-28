-- Who is on which frequency, who talks there, and who is on the phone with whom. The server knows all of it and tells
-- each player what concerns them; their games choose who hears them and how others sound.

local radio = {} -- player -> { frequency, on } (on: talks to the frequency, not to who is near)
local calls = {} -- player -> the other one
local ringing = {} -- called player -> caller

local function tell(player)
    local mine = radio[player]
    local state = { frequency = mine and mine.frequency, on = mine ~= nil and mine.on, call = calls[player], members = {}, speakers = {} }
    for other, r in pairs(radio) do
        if mine and other ~= player and r.frequency == mine.frequency then
            state.members[#state.members + 1] = other
            if r.on then state.speakers[#state.speakers + 1] = other end
        end
    end
    TriggerClientEvent('radio-example:state', player, state)
end

local function tellFrequency(frequency)
    for player, r in pairs(radio) do
        if r.frequency == frequency then tell(player) end
    end
end

local function say(player, text) TriggerClientEvent('radio-example:say', player, text) end

local function leaveRadio(player)
    local was = radio[player]
    radio[player] = nil
    if was then tellFrequency(was.frequency) end
end

local function hangUp(player, gone)
    ringing[player] = nil
    for called, caller in pairs(ringing) do
        if caller == player then ringing[called] = nil end
    end
    local other = calls[player]
    if not other then return end
    calls[player], calls[other] = nil, nil
    if not gone then tell(player) end
    tell(other)
    say(other, 'The call has ended.')
end

RegisterCommand('radio', function(player, args)
    if player == 0 then return end
    local frequency = math.tointeger(tonumber(args[1] or ''))
    leaveRadio(player)
    if frequency and frequency >= 1 and frequency <= 999 then
        radio[player] = { frequency = frequency, on = false }
        tellFrequency(frequency)
        say(player, 'Radio: frequency ' .. frequency .. '.')
    else
        tell(player)
        say(player, 'The radio is off. /radio 1 to 999 turns it on.')
    end
end, false)

RegisterNetEvent('radio-example:talk', function(on)
    local r = radio[source]
    if not r then return say(source, 'Turn a radio on first: /radio 1') end
    r.on = on == true
    tellFrequency(r.frequency)
end)

RegisterCommand('call', function(player, args)
    local other = math.tointeger(tonumber(args[1] or ''))
    if player == 0 then return end
    if not other or other == player or not GetPlayerName(other) then return say(player, 'Usage: /call <server ID>') end
    if calls[player] or calls[other] or ringing[other] then return say(player, 'The line is busy.') end
    ringing[other] = player
    say(player, 'Calling ' .. GetPlayerName(other) .. '...')
    say(other, GetPlayerName(player) .. ' is calling: /answer or /hangup')
end, false)

RegisterCommand('answer', function(player)
    local caller = ringing[player]
    if not caller or calls[caller] then return end
    -- Whoever else either of them was calling isn't called any more.
    hangUp(player)
    hangUp(caller)
    calls[player], calls[caller] = caller, player
    tell(player)
    tell(caller)
end, false)

RegisterCommand('hangup', function(player)
    local caller = ringing[player]
    if caller then say(caller, 'No answer.') end
    hangUp(player)
end, false)

AddEventHandler('playerDropped', function()
    local player = source
    hangUp(player, true)
    leaveRadio(player)
end)
