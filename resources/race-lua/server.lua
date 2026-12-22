-- Opt-in server Lua example. Receipt metadata is not physical authority.
local max_age_us = 250000

local function finite(n)
    return type(n) == 'number' and n == n and math.abs(n) < math.huge
end

local function xyz(p)
    return type(p) == 'table' and #p == 3 and finite(p[1]) and finite(p[2]) and finite(p[3])
end

local function inside(point, gate)
    local dx, dy, dz = (point[1] - gate[1]) / gate[4],
        (point[2] - gate[2]) / gate[4], (point[3] - gate[3]) / gate[4]
    return dx * dx + dy * dy + dz * dz <= 1
end

local function integer(n, low, high)
    return type(n) == 'number' and math.type(n) == 'integer' and n >= low and n <= high
end

local function route_label_ok(label)
    return type(label) == 'string' and #label >= 1 and #label <= 48 and label:match('^[a-z0-9_-]+$') ~= nil
end

local function result_key(bucket)
    return ('race-lua:last:v1:%03d'):format(bucket)
end

local function encode_result(bucket, label, checkpoints, entrants, finishers)
    return ('1|%d|%s|%d|%d|%d'):format(bucket, label, checkpoints, entrants, finishers)
end

local function read_result(bucket)
    local key = result_key(bucket)
    local raw = GetResourceKvpString(key)
    if raw == nil then
        -- A non-string and a missing key both read nil. The exact key sorts
        -- first in this prefix, before any longer key, so only one read is needed.
        local handle = StartFindKvp(key)
        if handle < 0 then return nil, 'storage_unavailable' end
        local ok, found = pcall(FindKvp, handle)
        EndFindKvp(handle)
        if not ok then return nil, 'storage_unavailable' end
        if found == key then return nil, 'invalid_record' end
        return nil, 'not_found'
    end
    if #raw > 96 then return nil, 'invalid_record' end
    local b, label, checkpoints, entrants, finishers = raw:match('^1|(%d+)|([a-z0-9_-]+)|(%d+)|(%d+)|(%d+)$')
    b, checkpoints, entrants, finishers = tonumber(b), tonumber(checkpoints), tonumber(entrants), tonumber(finishers)
    if b ~= bucket or not route_label_ok(label)
        or not integer(checkpoints, 1, 128) or not integer(entrants, 1, 255) or finishers ~= entrants
        or raw ~= encode_result(bucket, label, checkpoints, entrants, finishers) then
        return nil, 'invalid_record'
    end
    return { schema = 1, bucket = bucket, routeLabel = label, checkpoints = checkpoints, entrants = entrants, finishers = finishers }
end

function GetObservedLuaRaceResult(bucket)
    if not integer(bucket, 0, 255) then return nil, 'invalid_bucket' end
    local ok, result, reason = pcall(read_result, bucket)
    if not ok then return nil, 'storage_unavailable' end
    return result, reason
end

function StartObservedLuaBucketRound(route, capacity, bucket)
    assert(type(route) == 'table' and #route >= 1 and #route <= 128, 'expected 1 to 128 checkpoints')
    assert(integer(capacity, 1, 255), 'invalid capacity')
    assert(integer(bucket, 0, 255), 'invalid bucket')
    local gates = {}
    for i = 1, #route do
        local g = route[i]
        assert(type(g) == 'table' and xyz(g.center) and finite(g.radius) and g.radius > 0,
            'invalid checkpoint')
        gates[i] = { g.center[1], g.center[2], g.center[3], g.radius }
    end

    local ids, grid, count = {}, {}, 0
    for _, id in ipairs(GetPlayers()) do ids[#ids + 1] = tonumber(id) end
    table.sort(ids)
    for _, id in ipairs(ids) do
        local o = GetPlayerPositionObservation(id)
        if o and o.bucket == bucket and type(o.epoch) == 'string' then
            grid[id] = { epoch = o.epoch, score = 0, seq = 0, at = 0 }
            count = count + 1
            if count == capacity then break end
        end
    end

    local saved = false
    return {
        tick = function()
            for id, m in pairs(grid) do
                local o = GetPlayerPositionObservation(id)
                if not o or o.epoch ~= m.epoch or o.bucket ~= bucket then
                    grid[id] = nil
                elseif not integer(o.ageUs, 0, max_age_us)
                    or not integer(o.receiptSeq, 1, math.maxinteger)
                    or not integer(o.receivedAtUs, m.at, math.maxinteger) then
                    m.previous = nil
                elseif o.receiptSeq > m.seq then
                    if m.seq ~= 0 and (o.receiptSeq - m.seq ~= 1 or o.receivedAtUs - m.at > max_age_us) then
                        m.previous = nil
                    end
                    m.seq, m.at = o.receiptSeq, o.receivedAtUs
                    if not xyz(o.position) then
                        m.previous = nil
                    elseif m.score < #gates then
                        local gate, point = gates[m.score + 1], o.position
                        if m.previous and not inside(m.previous, gate) and inside(point, gate) then
                            m.score = m.score + 1
                        end
                        m.previous = point
                    end
                end
            end
        end,
        standings = function()
            local rows = {}
            for _, id in ipairs(ids) do
                local m = grid[id]
                if m then rows[#rows + 1] = { id = id, score = m.score, finished = m.score == #gates } end
            end
            return rows
        end,
        saveResult = function(label)
            if not route_label_ok(label) then return false, 'invalid_label' end
            if saved then return false, 'already_saved' end
            if count == 0 then return false, 'not_complete' end
            for id, member in pairs(grid) do
                local current = GetPlayerPositionObservation(id)
                if not current or current.bucket ~= bucket or current.epoch ~= member.epoch then
                    return false, 'invalidated'
                end
            end
            local finished = 0
            for _, member in pairs(grid) do
                if member.score == #gates then finished = finished + 1 end
            end
            if finished ~= count then return false, 'not_complete' end

            local _, reason = GetObservedLuaRaceResult(bucket)
            if reason and reason ~= 'not_found' then return false, reason end
            local value = encode_result(bucket, label, #gates, count, finished)
            if not pcall(SetResourceKvp, result_key(bucket), value) then return false, 'storage_unavailable' end
            saved = true
            return true
        end,
        reset = function() grid = {} end
    }
end

-- Explicitly start a new observed round from the currently selected, deployed
-- descriptor. The round owns a copy; it never starts resources or revisits it.
function StartSelectedObservedLuaRound(bucket, capacity)
    if not integer(bucket, 0, 255) or not integer(capacity, 1, 255) then
        return nil, 'invalid_round'
    end
    if GetResourceState('map-selection') ~= 'started' then return nil, 'selection_unavailable' end
    local ok, selected = pcall(function()
        return exports['map-selection']:getSelection(bucket)
    end)
    if not ok then return nil, 'selection_unavailable' end
    if selected == nil then return nil, 'no_selection' end
    if type(selected) ~= 'table' or selected.gameType ~= 'race'
        or selected.gameResource ~= GetCurrentResourceName() or type(selected.mapResource) ~= 'string' then
        return nil, 'incompatible_selection'
    end
    local map = selected.mapResource
    if GetResourceState(map) ~= 'started' then return nil, 'no_selection' end
    local key = 'sixm_race_checkpoint'
    local count = GetNumResourceMetadata(map, key)
    if not integer(count, 1, 128) then return nil, 'invalid_checkpoints' end
    local route = {}
    for i = 0, count - 1 do
        local raw = GetResourceMetadata(map, key, i)
        if type(raw) ~= 'string' or #raw > 128 then return nil, 'invalid_checkpoints' end
        local decoded, entry = pcall(json.decode, raw)
        if not decoded or type(entry) ~= 'table' or #entry ~= 4 then return nil, 'invalid_checkpoints' end
        for k, v in pairs(entry) do
            if not integer(k, 1, 4) or not finite(v) then return nil, 'invalid_checkpoints' end
        end
        local center, radius = { entry[1], entry[2], entry[3] }, entry[4]
        if not xyz(center) or not finite(radius) or radius < 0.1 or radius > 10000 then
            return nil, 'invalid_checkpoints'
        end
        for axis = 1, 3 do
            if math.abs(center[axis]) > 100000 then return nil, 'invalid_checkpoints' end
        end
        route[#route + 1] = { center = center, radius = radius }
    end
    return StartObservedLuaBucketRound(route, capacity, bucket)
end
