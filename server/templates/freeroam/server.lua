-- Free roam: greets players and tells everyone who comes and goes. Start your own game from here.
-- Save this file, then type `restart freeroam` in the server console (or press Restart on the dashboard).

local WELCOME = 'Welcome! Explore together. Type /players to see who is on.'

local function say(target, text)
    TriggerClientEvent('chat:addMessage', target, { args = { text } })
end

AddEventHandler('playerJoining', function()
    local player = source
    say(player, WELCOME)
    say(-1, ('%s joined.'):format(GetPlayerName(player)))
end)

AddEventHandler('playerDropped', function()
    say(-1, ('%s left.'):format(GetPlayerName(source) or 'A player'))
end)

RegisterCommand('players', function(source)
    local names = {}
    for _, id in ipairs(GetPlayers()) do
        names[#names + 1] = ('%s (%s)'):format(GetPlayerName(id), id)
    end
    local text = #names .. ' on: ' .. table.concat(names, ', ')
    if source == 0 then print(text) else say(source, text) end
end, false)
