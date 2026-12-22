-- SixM stock interior and map variant loader, server side. It ships no map data: other resources bring lists.
--
-- A resource lists interiors in JSON files its manifest names (`interior_list 'interiors.json'`), or passes the
-- same tables to exports.interiors:registerInteriors(list). Loading an interior sets its IPLs and entity sets
-- on a routing bucket, and the server gives them to every player of the bucket (docs/sixm/map-state.md).
--
-- Two loaded interiors can want the same IPL or entity set: the one loaded last decides, and unloading it puts
-- the other's choice back. The bucket stops holding a state nobody wants any more.
--
-- SixM can only read the manifests of running resources: ensure interiors before the resources with lists.

local MAX_INTERIORS = 2048
local MAX_NAMES = 512 -- IPLs, and entity sets, of one interior: as many as a routing bucket holds
local MAX_NAME_BYTES = 64

local me = GetCurrentResourceName()
local interiors = {} -- id -> { id, label, category, x, y, z, ipls = { [name] = on }, sets = { [name] = on }, owner }
local count = 0
local buckets = {}   -- bucket -> { loaded = { [id] = true }, claims = { [key] = { apply = f, clear = f, { id, on }, ... } } }

local function isName(v)
    return type(v) == 'string' and #v >= 1 and #v <= MAX_NAME_BYTES and utf8.len(v) ~= nil
        and not v:find('%c') and not v:find('\xC2[\x80-\x9F]')
end

local function isCoordinate(v)
    return type(v) == 'number' and v == v and math.abs(v) <= 100000
end

-- Adds the names of `list` to `into` as `on`; returns what is wrong with it, if anything.
local function addIpls(list, on, into, field)
    if list == nil then return nil end
    if type(list) ~= 'table' then return field .. ' must be a list of names' end
    local n = 0
    for k, name in pairs(list) do
        n = n + 1
        if math.type(k) ~= 'integer' or not isName(name) then return field .. ' must be a list of names' end
        if n > MAX_NAMES then return ('%s has more than %d names'):format(field, MAX_NAMES) end
        name = name:lower()
        if into[name] == not on then return ('IPL %s is in both ipls and removeIpls'):format(name) end
        into[name] = on
    end
end

local function readInterior(raw, owner)
    if type(raw) ~= 'table' then return nil, 'an interior must be a table' end
    local fields = {}
    for k, v in pairs(raw) do
        if v ~= json.null then fields[k] = v end
    end
    raw = fields
    local id = raw.id
    if type(id) ~= 'string' or #id > MAX_NAME_BYTES or not id:find('^[%w_%-%.:]+$') then
        return nil, 'id must be 1 to 64 letters, digits, _ - . or :'
    end
    if interiors[id] then return nil, ('%s: resource %s already lists it'):format(id, interiors[id].owner) end
    local it = { id = id, owner = owner, label = tostring(raw.label or id), ipls = {}, sets = {},
        category = raw.category ~= nil and tostring(raw.category) or nil }
    if raw.x ~= nil or raw.y ~= nil or raw.z ~= nil then
        if not (isCoordinate(raw.x) and isCoordinate(raw.y) and isCoordinate(raw.z)) then
            return nil, id .. ': x, y and z must all be numbers on the map'
        end
        it.x, it.y, it.z = raw.x + 0.0, raw.y + 0.0, raw.z + 0.0
    end
    local bad = addIpls(raw.ipls, true, it.ipls, 'ipls') or addIpls(raw.removeIpls, false, it.ipls, 'removeIpls')
    if bad then return nil, id .. ': ' .. bad end
    if raw.entitySets ~= nil then
        if type(raw.entitySets) ~= 'table' then return nil, id .. ': entitySets must map names to true or false' end
        local n = 0
        for name, on in pairs(raw.entitySets) do
            n = n + 1
            if not isName(name) or type(on) ~= 'boolean' then
                return nil, id .. ': entitySets must map names to true or false'
            end
            if n > MAX_NAMES then return nil, ('%s: entitySets has more than %d names'):format(id, MAX_NAMES) end
            name = name:lower()
            if it.sets[name] == not on then
                return nil, ('%s: entity set %s is both true and false'):format(id, name)
            end
            it.sets[name] = on
        end
        if n > 0 and not it.x then return nil, id .. ': entitySets need the interior\'s x, y and z' end
    end
    if not next(it.ipls) and not next(it.sets) then return nil, id .. ': it has no IPLs or entity sets' end
    return it
end

-- Adds a list's interiors. Bad entries are logged and skipped. Returns how many were added.
local function register(list, owner)
    if type(list) ~= 'table' then
        print(('%s: an interior list must be a list of interiors'):format(owner))
        return 0
    end
    local added = 0
    local entries, inOrder = 0, 0
    for _ in pairs(list) do entries = entries + 1 end
    for _ in ipairs(list) do inOrder = inOrder + 1 end
    if entries ~= inOrder then
        print(('%s: an interior list must be a list of interiors without gaps or named fields'):format(owner))
        return 0
    end
    for _, raw in ipairs(list) do
        if count >= MAX_INTERIORS then
            print(('%s: only %d interiors can be listed, the rest are skipped'):format(owner, MAX_INTERIORS))
            break
        end
        local it, why = readInterior(raw, owner)
        if it then
            interiors[it.id] = it
            count, added = count + 1, added + 1
        else
            print(('%s: skipped an interior: %s'):format(owner, why))
        end
    end
    return added
end

local function bucketOf(bucket)
    if bucket == nil then return 0 end
    local b = math.tointeger(tonumber(bucket))
    if not b or b < 0 or b > 255 then error('SixM\'s routing buckets are 0 to 255', 0) end
    return b
end

local function stateOf(bucket)
    local s = buckets[bucket]
    if not s then
        s = { loaded = {}, claims = {} }
        buckets[bucket] = s
    end
    return s
end

-- Each IPL and entity set of `it` as key, wanted state, and functions that set and clear it on `bucket`.
local function eachPart(it, bucket, fn)
    for name, on in pairs(it.ipls) do
        if fn('ipl:' .. name, on, function(v) return SetRoutingBucketIpl(bucket, name, v) end,
            function() ClearRoutingBucketIpl(bucket, name) end) == false then return false end
    end
    -- The server tells interior points apart as 32-bit floats.
    local at = it.x and string.pack('<fff', it.x, it.y, it.z)
    for name, on in pairs(it.sets) do
        if fn('set:' .. at .. name, on,
            function(v) return SetRoutingBucketInteriorEntitySet(bucket, it.x, it.y, it.z, name, v) end,
            function() ClearRoutingBucketInteriorEntitySet(bucket, it.x, it.y, it.z, name) end) == false then
            return false
        end
    end
    return true
end

local function release(s, key, id)
    local c = s.claims[key]
    if not c then return end
    for i = #c, 1, -1 do
        if c[i].id == id then
            local was = c[#c].on
            table.remove(c, i)
            if #c == 0 then
                s.claims[key] = nil
                c.clear()
            elseif c[#c].on ~= was then
                c.apply(c[#c].on)
            end
            return
        end
    end
end

local function unload(id, bucket)
    local s = buckets[bucket]
    if not s or not s.loaded[id] then return false end
    s.loaded[id] = nil
    eachPart(interiors[id], bucket, function(key) release(s, key, id) end)
    if not next(s.loaded) then buckets[bucket] = nil end
    return true
end

-- All of the interior or none of it: a bucket that can't hold it all is left as it was.
local function load(id, bucket)
    local it = id ~= nil and interiors[id]
    if not it then return false end
    local s = stateOf(bucket)
    if s.loaded[id] then return true end
    s.loaded[id] = true
    local done = eachPart(it, bucket, function(key, on, apply, clear)
        local c = s.claims[key]
        if not c or c[#c].on ~= on then
            if not apply(on) then return false end
        end
        if not c then
            c = { apply = apply, clear = clear }
            s.claims[key] = c
        end
        c[#c + 1] = { id = id, on = on }
    end)
    if not done then
        unload(id, bucket)
        print(('%s doesn\'t fit in routing bucket %d: it holds as many IPLs or entity sets as it may'):format(id, bucket))
    end
    return done
end

local function copy(it)
    local out = { id = it.id, label = it.label, category = it.category, resource = it.owner,
        x = it.x, y = it.y, z = it.z, ipls = {}, removeIpls = {}, entitySets = {} }
    for name, on in pairs(it.ipls) do
        local list = on and out.ipls or out.removeIpls
        list[#list + 1] = name
    end
    table.sort(out.ipls)
    table.sort(out.removeIpls)
    for name, on in pairs(it.sets) do out.entitySets[name] = on end
    return out
end

local function sortedIds(from, keep)
    local out = {}
    for id in pairs(from) do
        if not keep or keep(id) then out[#out + 1] = id end
    end
    table.sort(out)
    return out
end

AddEventHandler('onResourceStart', function(name)
    if name == me then return end
    local files = GetNumResourceMetadata(name, 'interior_list')
    if files == 0 then return end
    local added = 0
    for i = 0, files - 1 do
        local file = GetResourceMetadata(name, 'interior_list', i)
        local text = file and LoadResourceFile(name, file)
        local ok, list = pcall(json.decode, text or '')
        if not text then
            print(('%s: can\'t read interior list %s'):format(name, tostring(file)))
        elseif not ok then
            print(('%s: can\'t use interior list %s: %s'):format(name, file, tostring(list):match('[^\n]*')))
        else
            added = added + register(list, name)
        end
    end
    print(('%s lists %d interiors'):format(name, added))
end)

-- Drops the interiors `gone(id)` names from `bucket` in one pass, with at most one change per IPL or entity
-- set, so a stop with many of them loaded stays within a handler's time.
local function dropAll(bucket, s, gone)
    for key, c in pairs(s.claims) do
        local was, kept = c[#c].on, {}
        for _, claim in ipairs(c) do
            if not gone(claim.id) then kept[#kept + 1] = claim end
        end
        if #kept == 0 then
            s.claims[key] = nil
            c.clear()
        elseif #kept < #c then
            kept.apply, kept.clear = c.apply, c.clear
            s.claims[key] = kept
            if kept[#kept].on ~= was then kept.apply(kept[#kept].on) end
        end
    end
    for id in pairs(s.loaded) do
        if gone(id) then s.loaded[id] = nil end
    end
    if not next(s.loaded) then buckets[bucket] = nil end
end

AddEventHandler('onResourceStop', function(name)
    -- The server keeps map state when the resource that set it stops, so this one cleans up after itself.
    local dropped = {}
    for id, it in pairs(interiors) do
        if name == me or it.owner == name then
            dropped[id] = true
            interiors[id] = nil
            count = count - 1
        end
    end
    if not next(dropped) then return end
    for bucket, s in pairs(buckets) do
        dropAll(bucket, s, function(id) return dropped[id] end)
    end
end)

exports('registerInteriors', function(list) return register(list, GetInvokingResource() or me) end)
exports('getInteriors', function(category)
    return sortedIds(interiors, category ~= nil and function(id) return interiors[id].category == category end or nil)
end)
exports('getInterior', function(id) return interiors[id] and copy(interiors[id]) or nil end)
exports('loadInterior', function(id, bucket) return load(id, bucketOf(bucket)) end)
exports('unloadInterior', function(id, bucket) return unload(id, bucketOf(bucket)) end)
exports('isInteriorLoaded', function(id, bucket)
    local s = buckets[bucketOf(bucket)]
    return s ~= nil and s.loaded[id] == true
end)
exports('getLoadedInteriors', function(bucket)
    local s = buckets[bucketOf(bucket)]
    return s and sortedIds(s.loaded) or {}
end)
