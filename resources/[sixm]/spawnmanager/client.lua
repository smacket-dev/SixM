-- SixM stock spawn manager, client side.
--
-- GTA VI notes: the player's ped moves by the game's long teleport (it lands on the ground near the height
-- asked for), the game respawns a dead player itself, and scripts can't change the player's model or fade
-- the screen yet. So a spawn here waits until the player is alive and in the world, moves them to the spawn
-- point, turns them to its heading, restores health and fires `playerSpawned`. A spawn point's `model` is
-- kept and passed on, and logged once as not applied.

local spawnPoints = {}  -- idx -> spawn
local nextIdx = 1
local fromMap = {}      -- map name -> list of idx it added
local autoSpawn = false
local autoSpawnCallback = nil
local respawnForced = false
local spawning = false
local firstSpawn = true
local warnedModel = false
local RESPAWN_DELAY_MS = 2000

local function number(v)
    v = tonumber(v)
    if v == nil or v ~= v or v == math.huge or v == -math.huge then return nil end
    return v
end

local function checked(spawn)
    if type(spawn) ~= 'table' then return nil, 'a spawn point is a table with x, y and z' end
    local x, y, z = number(spawn.x), number(spawn.y), number(spawn.z)
    if not (x and y and z) then return nil, 'a spawn point needs numbers x, y and z' end
    return {
        x = x + 0.0, y = y + 0.0, z = z + 0.0,
        heading = (number(spawn.heading) or 0.0) + 0.0,
        model = spawn.model,
        skipFade = spawn.skipFade == true,
    }
end

-- exports.spawnmanager:addSpawnPoint({ x, y, z, heading, model, skipFade }) -> idx
local function addSpawnPoint(spawn)
    local s, why = checked(spawn)
    if not s then error('addSpawnPoint: ' .. why, 2) end
    s.idx = nextIdx
    spawnPoints[nextIdx] = s
    nextIdx = nextIdx + 1
    return s.idx
end

local function removeSpawnPoint(idx)
    spawnPoints[tonumber(idx) or -1] = nil
end

-- A small JSON reader for loadSpawns (client scripts have no json table).
local function decodeJson(text)
    local pos = 1
    local function ws() pos = text:find('[^ \t\r\n]', pos) or (#text + 1) end
    local value
    local function str()
        local out = {}
        pos = pos + 1
        while true do
            local c = text:sub(pos, pos)
            if c == '' then error('unfinished string') end
            if c == '"' then pos = pos + 1 break end
            if c == '\\' then
                local e = text:sub(pos + 1, pos + 1)
                local map = { b = '\b', f = '\f', n = '\n', r = '\r', t = '\t' }
                if e == 'u' then
                    local hex = text:sub(pos + 2, pos + 5)
                    local cp = tonumber(hex, 16) or 63
                    out[#out + 1] = cp < 128 and string.char(cp) or (utf8 and utf8.char(cp) or '?')
                    pos = pos + 6
                else
                    out[#out + 1] = map[e] or e
                    pos = pos + 2
                end
            else
                out[#out + 1] = c
                pos = pos + 1
            end
        end
        return table.concat(out)
    end
    function value(depth)
        if depth > 16 then error('too deeply nested') end
        ws()
        local c = text:sub(pos, pos)
        if c == '{' then
            local t = {}
            pos = pos + 1
            ws()
            if text:sub(pos, pos) == '}' then pos = pos + 1 return t end
            while true do
                ws()
                if text:sub(pos, pos) ~= '"' then error('expected a name at ' .. pos) end
                local k = str()
                ws()
                if text:sub(pos, pos) ~= ':' then error('expected : at ' .. pos) end
                pos = pos + 1
                t[k] = value(depth + 1)
                ws()
                local d = text:sub(pos, pos)
                pos = pos + 1
                if d == '}' then return t end
                if d ~= ',' then error('expected , or } at ' .. (pos - 1)) end
            end
        elseif c == '[' then
            local t = {}
            pos = pos + 1
            ws()
            if text:sub(pos, pos) == ']' then pos = pos + 1 return t end
            while true do
                t[#t + 1] = value(depth + 1)
                ws()
                local d = text:sub(pos, pos)
                pos = pos + 1
                if d == ']' then return t end
                if d ~= ',' then error('expected , or ] at ' .. (pos - 1)) end
            end
        elseif c == '"' then
            return str()
        elseif text:sub(pos, pos + 3) == 'true' then pos = pos + 4 return true
        elseif text:sub(pos, pos + 4) == 'false' then pos = pos + 5 return false
        elseif text:sub(pos, pos + 3) == 'null' then pos = pos + 4 return nil
        else
            local num = text:match('^-?%d+%.?%d*[eE]?[-+]?%d*', pos)
            if not num or num == '' then error('unexpected character at ' .. pos) end
            pos = pos + #num
            return tonumber(num) or error('bad number ' .. num)
        end
    end
    local v = value(0)
    ws()
    if pos <= #text then error('extra text at ' .. pos) end
    return v
end

-- exports.spawnmanager:loadSpawns(json): `{"spawns": [ {x, y, z, heading, model}, ... ]}` or a bare array.
local function loadSpawns(text)
    local ok, data = pcall(decodeJson, tostring(text))
    if not ok then error('loadSpawns: not JSON: ' .. tostring(data), 2) end
    local list = type(data) == 'table' and (data.spawns or data) or nil
    if type(list) ~= 'table' then error('loadSpawns: expected {"spawns": [...]} or an array', 2) end
    local added = 0
    for _, spawn in ipairs(list) do
        if checked(spawn) then
            addSpawnPoint(spawn)
            added = added + 1
        else
            print('loadSpawns: skipped a spawn without numbers x, y and z')
        end
    end
    return added
end

local function pick(spawnIdx)
    if type(spawnIdx) == 'table' then return checked(spawnIdx) end
    if spawnIdx ~= nil then return spawnPoints[tonumber(spawnIdx) or -1] end
    local keys = {}
    for idx in pairs(spawnPoints) do keys[#keys + 1] = idx end
    if #keys == 0 then return nil end
    table.sort(keys)
    return spawnPoints[keys[math.random(#keys)]]
end

-- exports.spawnmanager:spawnPlayer(spawnIdx, cb): an index, a spawn table, or nil for a random point.
local function spawnPlayer(spawnIdx, cb)
    if spawning then return end
    local spawn = pick(spawnIdx)
    if not spawn then
        print('spawnPlayer: no such spawn point, and no spawn points to choose from')
        return
    end
    spawning = true
    CreateThread(function()
        while PlayerPedId() == 0 or IsEntityDead(PlayerPedId()) do Wait(100) end
        local ped = PlayerPedId()
        if spawn.model ~= nil and not warnedModel then
            warnedModel = true
            print('spawnPlayer: SixM keeps the player model; spawn point models are not applied yet')
        end
        SetEntityCoordsNoOffset(ped, spawn.x, spawn.y, spawn.z, false, false, false)
        SetEntityHeading(ped, spawn.heading)
        local max = GetEntityMaxHealth(ped)
        if max and max > 0 then SetEntityHealth(ped, max) end
        local info = { x = spawn.x, y = spawn.y, z = spawn.z, heading = spawn.heading, idx = spawn.idx,
            model = spawn.model, skipFade = spawn.skipFade }
        spawning = false
        firstSpawn = false
        TriggerEvent('playerSpawned', info)
        if cb then
            local ok, err = pcall(cb, info)
            if not ok then print('spawnPlayer callback failed: ' .. tostring(err)) end
        end
    end)
end

local function setAutoSpawn(on) autoSpawn = on == true end
local function setAutoSpawnCallback(cb) autoSpawnCallback = cb end
local function forceRespawn()
    spawning = false
    respawnForced = true
end

exports('spawnPlayer', spawnPlayer)
exports('addSpawnPoint', addSpawnPoint)
exports('removeSpawnPoint', removeSpawnPoint)
exports('loadSpawns', loadSpawns)
exports('setAutoSpawn', setAutoSpawn)
exports('getAutoSpawn', function() return autoSpawn end) -- SixM's own
exports('setAutoSpawnCallback', setAutoSpawnCallback)
exports('forceRespawn', forceRespawn)

-- Map resources' spawn points (mapmanager sends them when a map starts and stops).
AddEventHandler('sixm:mapSpawnpoints', function(map, list)
    for _, idx in ipairs(fromMap[map] or {}) do spawnPoints[idx] = nil end
    fromMap[map] = nil
    if type(list) ~= 'table' then return end
    local added = {}
    for _, spawn in ipairs(list) do
        if checked(spawn) then added[#added + 1] = addSpawnPoint(spawn) end
    end
    fromMap[map] = added
end)

local warnedEmpty = false
local function autoSpawnNow()
    if not autoSpawnCallback and next(spawnPoints) == nil then
        if not warnedEmpty then
            warnedEmpty = true
            print('auto-spawn: waiting for a spawn point (start a map, or call addSpawnPoint)')
        end
        return false
    end
    warnedEmpty = false
    if autoSpawnCallback then
        firstSpawn = false
        local ok, err = pcall(autoSpawnCallback)
        if not ok then print('auto-spawn callback failed: ' .. tostring(err)) end
    else
        spawnPlayer()
    end
    return true
end

-- Auto-spawn: on the first chance once the player is in the world, and again after each death.
CreateThread(function()
    local diedAt = nil
    while true do
        Wait(250)
        local ped = PlayerPedId()
        if ped ~= 0 and not spawning then
            local dead = IsEntityDead(ped)
            if dead and not diedAt then diedAt = GetGameTimer() end
            if respawnForced then
                respawnForced = false
                diedAt = nil
                autoSpawnNow()
            elseif autoSpawn and firstSpawn then
                autoSpawnNow()
            elseif autoSpawn and diedAt and GetGameTimer() - diedAt >= RESPAWN_DELAY_MS then
                if autoSpawnNow() then diedAt = nil end
            elseif not dead and diedAt and not autoSpawn then
                diedAt = nil
            end
        end
    end
end)

-- Ask mapmanager for the current map's spawn points, in case it started first.
TriggerEvent('sixm:requestMapSpawnpoints')
