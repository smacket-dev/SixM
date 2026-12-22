-- Optional server-only example. Startup registers commands but does not open or write KVP.
local PREFIX = 'venue-schema:'
local VERSION = PREFIX .. 'version'
local MODE = PREFIX .. 'mode'
local MINUTES = PREFIX .. 'minutes'
local STATUS = PREFIX .. 'status'
local SECONDS = PREFIX .. 'seconds'
local ALLOWED = { [VERSION] = true, [MODE] = true, [MINUTES] = true, [STATUS] = true, [SECONDS] = true }
local TO_STATUS = { open = 'accepting', closed = 'paused' }

local function canonical_count(s, limit)
    if not s or #s > 4 then return nil end
    if s ~= '0' and not s:match('^[1-9][0-9]*$') then return nil end
    local n = tonumber(s)
    if n > limit then return nil end
    return n
end

local function keys()
    local handle = StartFindKvp(PREFIX)
    if handle < 0 then return nil end
    local ok, seen, count = pcall(function()
        local found = {}
        -- Both layouts have exactly three keys; the fourth read detects extras.
        for n = 0, 3 do
            local key = FindKvp(handle)
            if key == nil then return found, n end
            if not ALLOWED[key] or found[key] then return {}, -1 end
            found[key] = true
        end
        return {}, -1
    end)
    EndFindKvp(handle)
    if ok then return seen, count end
end

local function read()
    local seen, count = keys()
    if not seen then return nil, 'storage unavailable' end
    if count == 0 then return nil, 'no rehearsal state' end
    if count ~= 3 or not seen[VERSION] then return nil, 'invalid state' end
    local version = GetResourceKvpString(VERSION)
    if version == '1' then
        if not (seen[MODE] and seen[MINUTES]) then return nil, 'invalid v1 shape' end
        local mode = GetResourceKvpString(MODE)
        local status = TO_STATUS[mode]
        local minutes = canonical_count(GetResourceKvpString(MINUTES), 60)
        if not status or not minutes then return nil, 'invalid v1 values' end
        return { version = 1, status = status, seconds = minutes * 60 }
    end
    if version == '2' then
        if not (seen[STATUS] and seen[SECONDS]) then return nil, 'invalid v2 shape' end
        local status = GetResourceKvpString(STATUS)
        local seconds = canonical_count(GetResourceKvpString(SECONDS), 3600)
        if (status ~= 'accepting' and status ~= 'paused') or not seconds then
            return nil, 'invalid v2 values'
        end
        return { version = 2, status = status, seconds = seconds }
    end
    return nil, 'unsupported or invalid schema version'
end

local function status()
    local view, reason = read()
    if not view then return reason end
    if view.version == 1 then return 'v1 state valid; migration not applied' end
    return ('v2 %s for %d seconds'):format(view.status, view.seconds)
end

local function migrate()
    local before, reason = read()
    if not before then return reason end
    if before.version == 2 then return 'already current; no write' end
    if not SixMCommitResourceKvpBatch({
        { VERSION, '2' },
        { STATUS, before.status },
        { SECONDS, tostring(before.seconds) },
        { MODE, false },
        { MINUTES, false },
    }) then return 'storage unavailable' end
    local after = read()
    if not after or after.version ~= 2 or after.status ~= before.status or after.seconds ~= before.seconds then
        return 'migration not verified; inspect the stopped rehearsal store'
    end
    return ('migrated and verified: v2 %s for %d seconds'):format(after.status, after.seconds)
end

local function command(name, handler)
    RegisterCommand(name, function(source, args)
        if source ~= 0 or #args ~= 0 then return end
        local ok, result = pcall(handler)
        print('schema rehearsal: ' .. (ok and result or 'storage unavailable'))
    end, true)
end

command('schema-rehearsal-status', status)
command('schema-rehearsal-migrate', migrate)
