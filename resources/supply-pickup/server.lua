-- Opt-in example: one server-side supply token, no native pickup or persistence.
local round

local function is_ready()
    if not round or round.winner or not DoesEntityExist(round.prop) then return false end
    local net = NetworkGetNetworkIdFromEntity(round.prop)
    return type(net) == 'number' and net > 0
end

RegisterCommand('supply_arm', function(source, args)
    if source ~= 0 or #args ~= 0 then return end
    if round then
        print('Supply pickup already initialized; restart the resource before arming a new round')
        return
    end

    local prop = CreateObject('prop_box', 0.0, 0.0, 10.0, true, false, false)
    if not prop or prop == 0 then
        print('Supply pickup could not queue its prop')
        return
    end
    round = {prop = prop}
    print('Supply pickup requested; check supply_status for server acceptance')
end, true)

RegisterCommand('claim_supply', function(source, args)
    if source <= 0 or #args ~= 0 or not is_ready() then return end

    -- The accepted player source comes from the existing console dispatcher.
    -- No yield or callback occurs between the ready check and the single award.
    -- The winner record itself IS the private, in-memory supply token.
    round.winner = source

    -- The entity disappears once normal server removal is processed. Even if
    -- removal is still pending, the winner record prevents another award.
    DeleteEntity(round.prop)
end, true)

RegisterCommand('supply_status', function(source, args)
    if source ~= 0 or #args ~= 0 then return end
    if not round then
        print('Supply pickup unarmed; tokens awarded: 0')
    elseif round.winner then
        print('Supply pickup claimed; tokens awarded: 1')
    elseif is_ready() then
        print('Supply pickup ready; tokens awarded: 0')
    else
        print('Supply pickup not ready; tokens awarded: 0')
    end
end, true)
