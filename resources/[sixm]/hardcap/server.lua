-- SixM stock player cap: a join is refused with a clear reason once `sv_maxClients` players are in.
-- Without this resource SixM's own join queue holds extra players until a slot frees up instead.

AddEventHandler('playerConnecting', function(name, setKickReason)
    -- Script convars keep the case they were set with; server.cfg usually says sv_maxClients.
    local max = GetConvarInt('sv_maxClients', GetConvarInt('sv_maxclients', 16))
    local players = #GetPlayers()
    if players >= max then
        print(('hardcap: refused %s, the server is full (%d/%d)'):format(tostring(name), players, max))
        setKickReason(('This server is full (%d/%d players). Try again later.'):format(players, max))
        CancelEvent()
    end
end)
