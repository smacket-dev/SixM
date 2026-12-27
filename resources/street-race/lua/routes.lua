-- Reads and checks race routes (JSON files named with `race_route` in a manifest). Fields: docs/sixm/race.md.

Routes = {}       -- id -> route
RouteOrder = {}   -- ids in the order they came

local function finite(v) return type(v) == 'number' and v == v and math.abs(v) <= 100000 end

local function spot(v)
    if type(v) ~= 'table' or not (finite(v.x) and finite(v.y) and finite(v.z)) then return nil end
    return { x = v.x + 0.0, y = v.y + 0.0, z = v.z + 0.0 }
end

local function whole(v, default, low, high)
    if v == nil then return default end
    v = type(v) == 'number' and math.tointeger(v)
    return v and v >= low and v <= high and v or nil
end

local function flat(a, b) return math.sqrt((a.x - b.x) ^ 2 + (a.y - b.y) ^ 2) end

-- An object without its null fields. Anything else as it is.
local function present(v)
    if type(v) ~= 'table' then return v end
    local fields = {}
    for k, f in pairs(v) do
        if f ~= json.null then fields[k] = f end
    end
    return fields
end

-- A list's own length, or nil if it isn't a list of 1 to `most` entries.
local function count(list, most)
    if type(list) ~= 'table' then return nil end
    local n = 0
    for _ in pairs(list) do n = n + 1 end
    return n == #list and n >= 1 and n <= most and n or nil
end

-- A checked copy of a route, or nil and what is wrong with it.
function CheckRoute(raw)
    if type(raw) ~= 'table' then return nil, 'a route must be an object' end
    raw = present(raw)
    if type(raw.id) ~= 'string' or #raw.id > 32 or not raw.id:find('^[%w_%-]+$') or raw.id == 'leave' or raw.id == 'reset' or raw.id == 'help' then
        return nil, 'id must be 1 to 32 letters, digits, _ or -, and not leave, reset or help'
    end
    local label = raw.label == nil and raw.id or tostring(raw.label)
    local r = { id = raw.id, label = label:sub(1, (utf8.offset(label, 65) or #label + 1) - 1) }
    r.laps = whole(raw.laps, 1, 1, 50)
    r.lobbySeconds = whole(raw.lobbySeconds, 30, 0, 600)
    r.minPlayers = whole(raw.minPlayers, 1, 1, 32)
    r.finishSeconds = whole(raw.finishSeconds, 60, 5, 600)
    r.maxMinutes = whole(raw.maxMinutes, 15, 1, 120)
    if not r.laps then return nil, 'laps must be 1 to 50' end
    if not (r.lobbySeconds and r.minPlayers and r.finishSeconds and r.maxMinutes) then
        return nil, 'lobbySeconds must be 0 to 600, minPlayers 1 to 32, finishSeconds 5 to 600 and maxMinutes 1 to 120'
    end
    r.vehicle = math.tointeger(tonumber(raw.vehicle))
    if not r.vehicle or r.vehicle == 0 or r.vehicle < -0x80000000 or r.vehicle > 0xFFFFFFFF then return nil, 'vehicle must be a model hash such as "0xBC7992D1"' end
    if not count(raw.grid, 32) then return nil, 'grid must list 1 to 32 places' end
    if r.minPlayers > #raw.grid then return nil, 'minPlayers is more than the grid holds' end
    if not count(raw.checkpoints, 128) then return nil, 'checkpoints must list 1 to 128 places' end
    r.grid, r.checkpoints = {}, {}
    for i, v in ipairs(raw.grid) do
        v = present(v)
        local s = spot(v)
        if not s or not finite(v.heading or 0) then return nil, ('grid place %d needs numbers x, y, z and heading'):format(i) end
        s.heading = (v.heading or 0) % 360.0
        r.grid[i] = s
    end
    for i, v in ipairs(raw.checkpoints) do
        v = present(v)
        local s = spot(v)
        local radius = s and (v.radius or 12.0)
        if not s or not finite(radius) or radius < 3 or radius > 100 then
            return nil, ('checkpoint %d needs numbers x, y, z and a radius of 3 to 100'):format(i)
        end
        s.radius = radius + 0.0
        r.checkpoints[i] = s
    end
    -- A car must drive out of one checkpoint before it can drive into the next.
    local n = #r.checkpoints
    for i, c in ipairs(r.checkpoints) do
        local after = r.checkpoints[i + 1] or (r.laps > 1 and r.checkpoints[1]) or nil
        if after and flat(c, after) <= c.radius + after.radius then
            return nil, ('checkpoints %d and %d overlap'):format(i, i % n + 1)
        end
    end
    for i, g in ipairs(r.grid) do
        if flat(g, r.checkpoints[1]) <= r.checkpoints[1].radius then return nil, ('grid place %d is inside the first checkpoint'):format(i) end
    end
    r.start = spot(raw.start) or spot(raw.grid[1])
    return r
end

-- Adds or replaces a route. Returns whether it did.
function AddRoute(raw, owner)
    local r, why = CheckRoute(raw)
    if not r then
        print(('%s: skipped a route: %s'):format(owner, why))
        return false
    end
    local old = Routes[r.id]
    if old and old.owner ~= owner then
        print(('%s: route %s is already listed by %s'):format(owner, r.id, old.owner))
        return false
    end
    r.owner = owner
    Routes[r.id] = r
    if not old then RouteOrder[#RouteOrder + 1] = r.id end
    return true
end

function ReadRoutes(resource)
    for i = 0, GetNumResourceMetadata(resource, 'race_route') - 1 do
        local file = GetResourceMetadata(resource, 'race_route', i)
        local text = LoadResourceFile(resource, file)
        local ok, raw = pcall(json.decode, text or '')
        if text and ok then
            AddRoute(raw, resource)
        else
            print(('%s: can\'t read route file %s'):format(resource, tostring(file)))
        end
    end
end

-- Forgets a stopped resource's routes. Returns whether there were any.
function DropRoutes(owner)
    local kept = {}
    for _, id in ipairs(RouteOrder) do
        if Routes[id].owner == owner then Routes[id] = nil else kept[#kept + 1] = id end
    end
    local changed = #kept ~= #RouteOrder
    RouteOrder = kept
    return changed
end
