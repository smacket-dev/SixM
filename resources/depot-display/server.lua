-- Optional server-only example: one authored depot display and one anonymous mode.
-- The KVP record is not populated from an entity bag, a player or an observation.
local key = 'depot-display:mode'
local field = 'depot_mode'
local phase, live, live_mode = 'idle', nil, nil

local function valid_mode(mode)
    return mode == 'open' or mode == 'closed'
end

local function read_mode()
    local value = GetResourceKvpString(key)
    if value == '1:open' then return 'open' end
    if value == '1:closed' then return 'closed' end
    if value ~= nil then return nil, 'invalid_record' end
    -- An exact prefix hit sorts first; do not replace a wrong-type value.
    local find = StartFindKvp(key)
    if find < 0 then return nil, 'storage_unavailable' end
    local ok, found = pcall(FindKvp, find)
    EndFindKvp(find)
    if not ok then return nil, 'storage_unavailable' end
    if found == key then return nil, 'invalid_record' end
    return nil, 'not_saved'
end

local function stored_mode()
    local ok, mode, reason = pcall(read_mode)
    if not ok then return nil, 'storage_unavailable' end
    return mode, reason
end

function SaveDepotDisplayMode(mode)
    if not valid_mode(mode) then return false, 'invalid_mode' end
    local _, reason = stored_mode()
    if reason and reason ~= 'not_saved' then return false, reason end
    if not pcall(SetResourceKvp, key, '1:' .. mode) then return false, 'storage_unavailable' end
    return true
end

local function is_current(handle, mode)
    return DoesEntityExist(handle) and GetEntityRoutingBucket(handle) == 0
        and Entity(handle).state[field] == mode
end

-- No task can be dropped between a Wait and cleanup: a request lives here,
-- outside the caller. Calls make progress or expire it in server game time.
local pending

local function finish(request, ready)
    if pending ~= request then return end
    pending = nil
    if request.listener then RemoveStateBagChangeHandler(request.listener) end
    if ready then
        live, live_mode, phase = request.handle, request.mode, 'ready'
    else
        if request.handle then DeleteEntity(request.handle) end
        phase = 'failed'
    end
end

local function current_request()
    local request = pending
    if request and GetGameTimer() >= request.deadline then
        finish(request, false)
        return nil
    end
    return request
end

function RestoreDepotDisplay()
    if current_request() then return 'pending' end
    if live and DoesEntityExist(live) then return 'already_present' end
    local mode, reason = stored_mode()
    if not mode then return nil, reason end
    local request = { mode = mode, deadline = GetGameTimer() + 4000, stage = 'entity' }
    pending, live, live_mode, phase = request, nil, nil, 'pending'
    local ok = pcall(function()
        request.handle = CreateObject('prop_box', 0.0, 0.0, 10.0, true, false, false)
    end)
    if not ok or not request.handle then
        finish(request, false)
        return nil, 'restore_unavailable'
    end
    return 'pending'
end

function GetDepotDisplayStatus()
    local request = current_request()
    if request then
        local ok, ready = pcall(function()
            if request.stage == 'entity' then
                if not DoesEntityExist(request.handle) then return false end
                assert(GetEntityRoutingBucket(request.handle) == 0)
                local bag_name = 'entity:' .. tostring(request.handle)
                request.listener = AddStateBagChangeHandler(field, bag_name, function(bag, changed, value, _, replicated)
                    if pending == request and bag == bag_name and changed == field and value == request.mode and replicated then
                        request.accepted = true
                    end
                end)
                request.stage = 'state'
                Entity(request.handle).state[field] = request.mode
                return false
            end
            -- A local proxy may already reflect a queued write. Require the
            -- host's accepted-change signal as well as live state readback.
            return request.accepted and is_current(request.handle, request.mode)
        end)
        if not ok or ready then finish(request, ok and ready) end
    end
    if phase ~= 'ready' then return phase end
    local ok, current = pcall(is_current, live, live_mode)
    if not ok or not current then return 'unavailable' end
    return 'ready', live, live_mode
end
