-- SixM stock session manager, server side.
--
-- The SixM server owns the session, so no player's game has to host it. Resources written for FiveM's
-- session host handshake still get answers: the first player to ask with `hostingSession` hears 'go',
-- others hear 'wait' until the host confirms with `hostedSession` (or leaves, or 5 seconds pass), and
-- then 'free'.

local HOST_TIMEOUT_MS = 5000

local host, hosted = nil, false
local waiting = {}
local attempt = 0

local function release()
    for id in pairs(waiting) do
        if GetPlayerName(id) then TriggerClientEvent('sessionHostResult', id, 'free') end
    end
    waiting = {}
end

RegisterNetEvent('hostingSession', function()
    local src = source
    if host and host ~= src and GetPlayerName(host) and not hosted then
        waiting[src] = true
        TriggerClientEvent('sessionHostResult', src, 'wait')
        return
    end
    if hosted and host ~= src then
        TriggerClientEvent('sessionHostResult', src, 'free')
        return
    end
    host, hosted = src, false
    attempt = attempt + 1
    local mine = attempt
    TriggerClientEvent('sessionHostResult', src, 'go')
    SetTimeout(HOST_TIMEOUT_MS, function()
        if attempt == mine and not hosted then
            host = nil
            release()
        end
    end)
end)

RegisterNetEvent('hostedSession', function()
    if source ~= host then return end
    hosted = true
    release()
end)

AddEventHandler('playerDropped', function()
    if source == host then
        host, hosted = nil, false
        release()
    end
    waiting[source] = nil
end)

exports('getSessionHost', function() return host end)
