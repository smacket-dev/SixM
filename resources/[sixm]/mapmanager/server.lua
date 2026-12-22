-- SixM stock map and game type manager, server side.
--
-- A game type is a resource whose manifest says `resource_type 'gametype' { name = 'Race' }`, and a map
-- one that says `resource_type 'map' { gameTypes = { race = true } }`. A map lists spawn points in its
-- manifest (`spawnpoint 'model' { x = 1.0, y = 2.0, z = 3.0, heading = 90.0 }`) or in files named with
-- `map 'map.lua'` that hold the same lines. Map files are read, never run.
--
-- Starting a map makes it the current map and stops the previous one; game types work the same way.
-- SixM can only read the manifests of running resources, so a map counts for getMaps() once it has run
-- while this resource was running: ensure mapmanager before your maps.

local MAX_SPAWNS = 256

local currentMap, currentGameType = nil, nil
local maps = {}       -- name -> { gameTypes = { [type] = true }, spawns = { ... } }
local gameTypes = {}  -- name -> { name = display name }
local me = GetCurrentResourceName()

local function extra(resource, key, i)
    local raw = GetResourceMetadata(resource, key .. '_extra', i or 0)
    if not raw then return nil end
    local ok, v = pcall(json.decode, raw)
    if ok and type(v) == 'table' then return v end
    return nil
end

local function resourceType(resource)
    return GetResourceMetadata(resource, 'resource_type', 0)
end

local function spawnFrom(model, fields)
    local x, y, z = tonumber(fields.x), tonumber(fields.y), tonumber(fields.z)
    if not (x and y and z) then return nil end
    return { x = x, y = y, z = z, heading = tonumber(fields.heading) or 0.0,
        model = (model ~= nil and model ~= '') and model or nil }
end

-- Reads `spawnpoint 'model' { x = ..., y = ..., z = ..., heading = ... }` lines out of a map file.
local function parseMapFile(text, into)
    text = text:gsub('%-%-%[%[.-%]%]', ''):gsub('%-%-[^\n]*', '')
    for model, body in text:gmatch("spawnpoint%s*%(?%s*['\"]?([%w_%-]*)['\"]?%s*%)?%s*(%b{})") do
        local fields = {}
        for k, v in body:gmatch('([%a_][%w_]*)%s*=%s*([-+]?[%d%.]+[eE]?[-+]?%d*)') do fields[k] = v end
        local s = spawnFrom(model, fields)
        if s and #into < MAX_SPAWNS then into[#into + 1] = s end
    end
end

local function readMap(resource)
    local info = { gameTypes = {}, spawns = {} }
    local t = extra(resource, 'resource_type')
    if t and type(t.gameTypes) == 'table' then
        for k, v in pairs(t.gameTypes) do
            if v then info.gameTypes[tostring(k)] = true end
        end
    end
    for i = 0, GetNumResourceMetadata(resource, 'spawnpoint') - 1 do
        local s = spawnFrom(GetResourceMetadata(resource, 'spawnpoint', i), extra(resource, 'spawnpoint', i) or {})
        if s and #info.spawns < MAX_SPAWNS then info.spawns[#info.spawns + 1] = s end
    end
    for i = 0, GetNumResourceMetadata(resource, 'map') - 1 do
        local file = GetResourceMetadata(resource, 'map', i)
        local text = file and LoadResourceFile(resource, file)
        if text then
            parseMapFile(text, info.spawns)
        else
            print(('map %s: can\'t read map file %s'):format(resource, tostring(file)))
        end
    end
    return info
end

local function supports(gameType, map)
    local m = maps[map]
    return m ~= nil and gameType ~= nil and m.gameTypes[gameType] == true
end

local function spawnsOf(map)
    return map and maps[map] and maps[map].spawns or {}
end

local function broadcast(target)
    TriggerClientEvent('mapmanager:state', target or -1, currentGameType, currentMap, spawnsOf(currentMap))
end

AddEventHandler('onResourceStart', function(name)
    if name == me then return end
    local kind = resourceType(name)
    if kind == 'map' then
        maps[name] = readMap(name)
        local old = currentMap
        currentMap = name
        if old and old ~= name then ExecuteCommand('stop ' .. old) end
        if currentGameType and not supports(currentGameType, name) then
            print(('map %s does not list game type %s'):format(name, currentGameType))
        end
        print(('map %s started with %d spawn points'):format(name, #maps[name].spawns))
        TriggerEvent('onMapStart', name)
        broadcast()
    elseif kind == 'gametype' then
        local t = extra(name, 'resource_type') or {}
        gameTypes[name] = { name = tostring(t.name or name) }
        local old = currentGameType
        currentGameType = name
        if old and old ~= name then ExecuteCommand('stop ' .. old) end
        TriggerEvent('onGameTypeStart', name)
        broadcast()
    end
end)

AddEventHandler('onResourceStop', function(name)
    if name == currentMap then
        currentMap = nil
        TriggerEvent('onMapStop', name)
        broadcast()
    elseif name == currentGameType then
        currentGameType = nil
        TriggerEvent('onGameTypeStop', name)
        broadcast()
    end
end)

RegisterNetEvent('mapmanager:hello', function()
    broadcast(source)
end)

local function changeMap(map)
    map = tostring(map)
    if currentMap and currentMap ~= map then ExecuteCommand('stop ' .. currentMap) end
    if currentMap == map then
        ExecuteCommand('restart ' .. map)
    else
        ExecuteCommand('start ' .. map)
    end
end

local function changeGameType(gameType)
    gameType = tostring(gameType)
    if currentMap and not supports(gameType, currentMap) then ExecuteCommand('stop ' .. currentMap) end
    if currentGameType and currentGameType ~= gameType then ExecuteCommand('stop ' .. currentGameType) end
    ExecuteCommand('start ' .. gameType)
end

-- The next map for the current game type, in name order after the current one.
local function handleRoundEnd()
    local candidates = {}
    for name in pairs(maps) do
        if supports(currentGameType, name) then candidates[#candidates + 1] = name end
    end
    table.sort(candidates)
    TriggerEvent('mapmanager:roundEnded')
    if #candidates == 0 then
        if currentMap then changeMap(currentMap) end
        return
    end
    local nextMap = candidates[1]
    for i, name in ipairs(candidates) do
        if name == currentMap then nextMap = candidates[i % #candidates + 1] end
    end
    changeMap(nextMap)
end

exports('getCurrentGameType', function() return currentGameType end)
exports('getCurrentMap', function() return currentMap end)
exports('changeMap', changeMap)
exports('changeGameType', changeGameType)
exports('doesMapSupportGameType', function(gameType, map) return supports(gameType, map) end)
exports('getMaps', function()
    local out = {}
    for name, m in pairs(maps) do
        local types = {}
        for t in pairs(m.gameTypes) do types[t] = true end
        out[name] = { gameTypes = types }
    end
    return out
end)
exports('roundEnded', function() SetTimeout(50, handleRoundEnd) end)
