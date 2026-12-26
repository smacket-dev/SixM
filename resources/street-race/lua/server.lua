-- The race itself. The server decides everything that counts: who races, who is where, checkpoints, laps, times and
-- places. A player's game only shows it, and asks (join, leave, reset).
--
-- Each race ("heat") runs in a routing bucket of its own, so any number of races can use the same streets.
-- States: lobby (waiting for drivers), grid (everyone is put in a car), countdown, racing, results.

local COUNTDOWN_MS = 5000
local SEAT_MS = 25000        -- a teleport may take 20 s when a place loads slowly
local SEAT_TRIES = 2
local GRID_MS = 60000        -- the others don't wait longer than this
local OPENED_MS = 30000      -- between two "opened a race" lines caused by one player
local DOWN_MS = 3000         -- lying dead, before the driver is brought back
local RESET_MS = 4000        -- between two resets a driver asks for
local RESULTS_MS = 10000
local FOOT_MS = 1000
local STANDINGS_MS = 500
local MAX_STEP_M = 150.0     -- a longer jump between two reports isn't driving
local HEIGHT_M = 15.0        -- a bridge above a checkpoint isn't the checkpoint
local OWN_CAR_M = 20.0       -- a car's own reports can be this far behind its driver's
local MARKER_M = 12.0
local KEPT_RESULTS = 20

local me = GetCurrentResourceName()
local heats = {}             -- id -> heat
local racing = {}            -- player -> heat
local nextHeat = 1
local openedAt = {}          -- player -> when it last told everyone

-- Oldest first.
local function heatList()
    local list = {}
    for _, h in pairs(heats) do list[#list + 1] = h end
    table.sort(list, function(a, b) return a.id < b.id end)
    return list
end

local function distance(a, b) return math.sqrt((a.x - b.x) ^ 2 + (a.y - b.y) ^ 2) end

local function tell(player, key, ...) TriggerClientEvent('race:line', player, key, { ... }) end

-- In the order they joined. fn may take drivers out.
local function each(h, fn)
    for _, src in ipairs({ table.unpack(h.order) }) do
        local r = h.racers[src]
        if r then fn(r) end
    end
end

local function tellAll(h, key, ...)
    local args = { ... }
    each(h, function(r) tell(r.src, key, table.unpack(args)) end)
end

local function count(h)
    local n = 0
    for _ in pairs(h.racers) do n = n + 1 end
    return n
end

-- Where a driver is put: its grid place, or the last checkpoint facing the next one.
local function spotOf(h, r)
    local cps = h.route.checkpoints
    if r.passed == 0 then return h.route.grid[r.slot] end
    local at = cps[(r.passed - 1) % #cps + 1]
    local to = cps[r.passed % #cps + 1]
    local dx, dy = to.x - at.x, to.y - at.y
    local len = math.sqrt(dx * dx + dy * dy)
    if len < 0.01 then dx, dy, len = 0.0, 1.0, 1.0 end
    -- Side by side, so two drivers brought back together don't land in each other.
    local side = ((r.slot - 1) % 3 - 1) * math.min(4.0, at.radius / 3)
    return { x = at.x + dy / len * side, y = at.y - dx / len * side, z = at.z, heading = math.deg(math.atan(-dx, dy)) % 360.0 }
end

local function dropCar(r)
    if r.car and DoesEntityExist(r.car) then DeleteEntity(r.car) end
    r.car = nil
end

-- The driver leaves the race and goes back to where it was before.
local function release(h, r)
    h.racers[r.src] = nil
    if r.time then h.done[#h.done + 1] = r end -- a result stays, also when its driver doesn't
    racing[r.src] = nil
    r.turn = r.turn + 1 -- ends a place() under way
    dropCar(r)
    if not r.home or GetPlayerName(r.src) == nil then return end
    TriggerClientEvent('race:over', r.src)
    -- Another script took the player elsewhere: it stays there.
    if GetPlayerRoutingBucket(r.src) ~= h.bucket then return end
    local ped = GetPlayerPed(r.src)
    if GetEntityHealth(ped) <= 0 then SixM.RevivePlayer(r.src) else TaskLeaveVehicle(ped, 0, 16) end
    SetPlayerRoutingBucket(r.src, r.home.bucket)
    SetEntityCoords(ped, r.home.x, r.home.y, r.home.z, false, false, false, false)
    SetEntityHeading(ped, r.home.heading)
end

local standings, save

local function close(h, key)
    if not heats[h.id] then return end
    -- Everyone left, some of them after they had finished.
    if h.state == 'racing' and next(h.racers) == nil and h.done[1] then save(h, standings(h)) end
    each(h, function(r)
        if key then tell(r.src, key) end
        if not r.home then TriggerClientEvent('race:over', r.src) end
        release(h, r)
    end)
    if h.bucket then SetRoutingBucketPopulationEnabled(h.bucket, true) end
    heats[h.id] = nil
end

local function lobbyNews(h, only)
    local names = {}
    each(h, function(r) names[#names + 1] = r.name end)
    local left = math.max(0, h.startsAt - GetGameTimer())
    each(h, function(r)
        if only and r.src ~= only then return end
        TriggerClientEvent('race:lobby', r.src, { label = h.route.label, names = names, ms = left, grid = #h.route.grid, need = h.route.minPlayers })
    end)
end

local function remove(h, r, key)
    release(h, r)
    if key then tell(r.src, key) end
    tellAll(h, 'left', r.name)
    if next(h.racers) == nil then
        close(h)
    elseif h.state == 'lobby' then
        lobbyNews(h)
    end
end

-- Puts a driver in a new car at spotOf(). Runs beside the race; r.ready says when it sits at the wheel.
local function place(h, r)
    r.turn = r.turn + 1
    r.ready, r.prev = false, nil
    dropCar(r)
    local turn = r.turn
    local function current() return r.turn == turn and h.racers[r.src] == r end
    local function seat()
        for _ = 1, SEAT_TRIES do
            if not current() then return end
            local at, ped = spotOf(h, r), GetPlayerPed(r.src)
            TaskLeaveVehicle(ped, 0, 16)
            SetEntityCoords(ped, at.x, at.y, at.z, false, false, false, false)
            local car = CreateVehicle(h.route.vehicle, at.x, at.y, at.z, at.heading, true, true)
            r.car = car
            SetEntityRoutingBucket(car, h.bucket)
            local give_up = GetGameTimer() + SEAT_MS
            while current() and not DoesEntityExist(car) and GetGameTimer() < give_up do Wait(0) end
            if current() and DoesEntityExist(car) then
                TriggerClientEvent('race:car', r.src, NetworkGetNetworkIdFromEntity(car), h.state ~= 'racing')
                TaskWarpPedIntoVehicle(ped, car, -1)
            end
            while current() and GetVehiclePedIsIn(ped, false) ~= car and GetGameTimer() < give_up do Wait(50) end
            if not current() then
                if DoesEntityExist(car) then DeleteEntity(car) end
                return
            end
            if GetVehiclePedIsIn(ped, false) == car then
                r.ready, r.prev = true, nil
                -- Placed while the others were already let go: the event for that may have come before the car.
                if h.state == 'racing' then TriggerClientEvent('race:go', r.src, GetGameTimer() - h.wentAt) end
                return
            end
            dropCar(r)
        end
        print(('%s (%d) never got into the car (model 0x%X): is it in the game, and does the place have ground?'):format(r.name, r.src, h.route.vehicle & 0xFFFFFFFF))
        remove(h, r, 'noCar')
    end
    CreateThread(function()
        local ok, why = pcall(seat)
        if not ok then
            print(('%s (%d) couldn\'t be put in a car: %s'):format(r.name, r.src, why))
            if current() then remove(h, r, 'noCar') end
        end
    end)
end

local function begin(h, r)
    TriggerClientEvent('race:begin', r.src, {
        label = h.route.label, laps = h.route.laps, checkpoints = h.route.checkpoints, passed = r.passed, drivers = count(h),
    })
end

-- Best first: finished by time, the others by how far they are.
function standings(h)
    local cps, list = h.route.checkpoints, {}
    local function add(r)
        local to = cps[r.passed % #cps + 1]
        list[#list + 1] = { r = r, left = r.prev and distance(r.prev, to) or math.huge }
    end
    each(h, add)
    for _, r in ipairs(h.done) do add(r) end
    table.sort(list, function(a, b)
        if (a.r.time ~= nil) ~= (b.r.time ~= nil) then return a.r.time ~= nil end
        if a.r.time and a.r.time ~= b.r.time then return a.r.time < b.r.time end
        if a.r.passed ~= b.r.passed then return a.r.passed > b.r.passed end
        if a.left ~= b.left then return a.left < b.left end
        return a.r.slot < b.r.slot
    end)
    local rows = {}
    for i, e in ipairs(list) do
        rows[i] = { id = e.r.src, name = e.r.name, passed = e.r.passed, lap = math.min(e.r.passed // #cps + 1, h.route.laps),
            time = e.r.time, best = e.r.best }
    end
    return rows
end

local function stored(key)
    local ok, text = pcall(GetResourceKvpString, key)
    if not ok or not text then return nil end
    local fine, value = pcall(json.decode, text)
    return fine and type(value) == 'table' and value or nil
end

local function store(key, value)
    local ok, why = pcall(SetResourceKvp, key, json.encode(value))
    if not ok then print(('results weren\'t saved: %s'):format(why)) end
end

-- Saves the result and posts it to `race_results_url` if the operator set one.
function save(h, rows)
    local result = { route = h.route.id, laps = h.route.laps, endedAt = os.time and os.time() or nil, drivers = {} }
    local best = stored('best:' .. h.route.id)
    local record = false
    for i, row in ipairs(rows) do
        result.drivers[i] = { place = row.time and i or nil, name = row.name, time = row.time, best = row.best }
        if row.best and (not best or row.best < best.time) then
            best, record = { time = row.best, name = row.name }, true
        end
    end
    if rows[1] and rows[1].time then
        local list = stored('results:' .. h.route.id) or {}
        table.insert(list, 1, result)
        while #list > KEPT_RESULTS do list[#list] = nil end
        store('results:' .. h.route.id, list)
    end
    if record then store('best:' .. h.route.id, best) end
    local url = GetConvar('race_results_url', '')
    if url ~= '' then
        PerformHttpRequest(url, function(status, _, _, err)
            if status < 200 or status > 299 then print(('race_results_url answered %d %s'):format(status, tostring(err or ''))) end
        end, 'POST', json.encode(result), { ['Content-Type'] = 'application/json' })
    end
    TriggerEvent('race:ended', result)
    return best
end

local function finish(h, now)
    local rows = standings(h)
    h.state, h.until_ = 'results', now + RESULTS_MS
    local best = save(h, rows)
    each(h, function(r)
        TriggerClientEvent('race:results', r.src, { label = h.route.label, rows = rows, you = r.src, record = best, ms = RESULTS_MS })
    end)
end

-- Where on the way from `a` to `b` a car drives into `gate` from outside: 0 to 1, or nil.
local function entry(a, b, gate, from)
    if math.abs(b.z - gate.z) > HEIGHT_M then return nil end
    local ax, ay = a.x - gate.x, a.y - gate.y
    local dx, dy = b.x - a.x, b.y - a.y
    local rr = gate.radius * gate.radius
    local len = dx * dx + dy * dy
    if ax * ax + ay * ay <= rr or len == 0 then return nil end
    local half, c = ax * dx + ay * dy, ax * ax + ay * ay - rr
    local d = half * half - len * c
    if d < 0 then return nil end
    local t = (-half - math.sqrt(d)) / len
    return t >= from and t <= 1 and t or nil
end

-- Counts every checkpoint between a driver's last place and this one, in order. The time is worked out along the way,
-- so two cars in the same server tick still finish in the right order.
local function advance(h, r, at, now)
    local cps = h.route.checkpoints
    local from = 0
    while r.prev and not r.time and distance(r.prev, at) <= MAX_STEP_M do
        local t = entry(r.prev, at, cps[r.passed % #cps + 1], from)
        if not t then break end
        from = t
        local when = r.prevAt + t * (now - r.prevAt)
        r.passed = r.passed + 1
        local lap
        if r.passed % #cps == 0 then
            lap = math.floor(when - r.lapAt + 0.5)
            r.lapAt = when
            if not r.best or lap < r.best then r.best = lap end
        end
        if r.passed == #cps * h.route.laps then r.time = math.floor(when - h.wentAt + 0.5) end
        TriggerClientEvent('race:passed', r.src, { passed = r.passed, lap = lap, best = r.best, time = r.time })
    end
    r.prev, r.prevAt = at, now
end

local function reset(h, r, now)
    r.resetAt = now
    local ped = GetPlayerPed(r.src)
    SetEntityHealth(ped, GetEntityMaxHealth(ped))
    place(h, r)
end

-- One driver, one tick: dead or without a car it is brought back, else its way is counted.
local function watch(h, r, now)
    local ped = GetPlayerPed(r.src)
    if GetPlayerRoutingBucket(r.src) ~= h.bucket then
        release(h, r)
        tellAll(h, 'left', r.name)
        return
    end
    if GetEntityHealth(ped) <= 0 then
        if not r.downAt then
            r.downAt, r.revived = now, false
            r.turn, r.ready, r.prev = r.turn + 1, false, nil
        elseif not r.revived and now - r.downAt >= DOWN_MS then
            r.revived = true
            SixM.RevivePlayer(r.src)
        end
        return
    end
    if r.downAt then
        r.downAt = nil
        if not r.time then reset(h, r, now) end
        return
    end
    if r.time or not r.ready then return end
    if not DoesEntityExist(r.car) then
        reset(h, r, now) -- the wreck is gone
        return
    end
    if h.state ~= 'racing' then return end
    local p = GetEntityCoords(ped)
    if GetVehiclePedIsIn(ped, false) == 0 or distance(GetEntityCoords(r.car), p) > OWN_CAR_M then
        -- On foot, or in someone else's car: nothing counts. A fast car's own reports can be a moment behind its
        -- driver's, so it takes a second to believe.
        r.footAt = r.footAt or now
        if now - r.footAt >= FOOT_MS then
            r.prev = nil
            if not r.onFoot then
                r.onFoot = true
                TriggerClientEvent('race:onFoot', r.src, true)
            end
            return
        end
    else
        r.footAt = nil
        if r.onFoot then
            r.onFoot = nil
            TriggerClientEvent('race:onFoot', r.src, false)
        end
    end
    advance(h, r, { x = p.x, y = p.y, z = p.z }, now)
end

-- Once everyone's way is counted, so that two who finish in one tick get the right places.
local function announce(h, now)
    local going, news = false, false
    for _, r in pairs(h.racers) do
        if not r.time then going = true elseif not r.announced then news = true end
    end
    if not news then return end
    for place, row in ipairs(standings(h)) do
        local r = h.racers[row.id]
        if row.time and r and r.time == row.time and not r.announced then
            r.announced = true
            tellAll(h, 'finishedAs', r.name, place)
            if not h.lastCall and going then
                h.lastCall = now + h.route.finishSeconds * 1000
                tellAll(h, 'lastCall', h.route.finishSeconds)
            end
        end
    end
end

local function freeBucket()
    local used = {}
    for _, h in pairs(heats) do if h.bucket then used[h.bucket] = true end end
    for _, id in ipairs(GetPlayers()) do used[GetPlayerRoutingBucket(id)] = true end
    local first = math.max(1, math.min(255, GetConvarInt('race_first_bucket', 100)))
    for b = first, math.min(255, first + 63) do
        if not used[b] then return b end
    end
end

local function toGrid(h, now)
    each(h, function(r)
        if GetEntityHealth(GetPlayerPed(r.src)) <= 0 then
            TriggerClientEvent('race:over', r.src)
            remove(h, r, 'dead')
        end
    end)
    if not heats[h.id] then return end
    if count(h) < h.route.minPlayers then
        h.startsAt = now + h.route.lobbySeconds * 1000
        tellAll(h, 'needMore', h.route.minPlayers)
        lobbyNews(h)
        return
    end
    local bucket = freeBucket()
    if not bucket then
        h.startsAt = now + 5000
        return
    end
    h.bucket, h.state, h.gridUntil = bucket, 'grid', now + GRID_MS
    SetRoutingBucketPopulationEnabled(bucket, false) -- no traffic on the course
    local slot = 0
    each(h, function(r)
        slot = slot + 1
        r.slot = slot
        local ped = GetPlayerPed(r.src)
        local p = GetEntityCoords(ped)
        r.home = { x = p.x, y = p.y, z = p.z, heading = GetEntityHeading(ped), bucket = GetPlayerRoutingBucket(r.src) }
        SetPlayerRoutingBucket(r.src, bucket)
        begin(h, r)
        place(h, r)
    end)
end

local function step(h, now)
    if h.state == 'lobby' then
        if now >= h.startsAt then toGrid(h, now) end
        return
    end
    if h.state == 'results' then
        if now >= h.until_ then close(h) end
        return
    end
    each(h, function(r) watch(h, r, now) end)
    if next(h.racers) == nil then close(h) return end
    if h.state == 'grid' then
        if now >= h.gridUntil then
            each(h, function(r) if not r.ready then remove(h, r, 'noCar') end end)
            if not heats[h.id] then return end
        end
        for _, r in pairs(h.racers) do if not r.ready then return end end
        h.state, h.goAt = 'countdown', now + COUNTDOWN_MS
        each(h, function(r) TriggerClientEvent('race:countdown', r.src, COUNTDOWN_MS) end)
    elseif h.state == 'countdown' and now >= h.goAt then
        h.state, h.wentAt = 'racing', now
        each(h, function(r)
            r.lapAt, r.prev = now, nil
            local slot, ped = h.route.grid[r.slot], GetPlayerPed(r.src)
            if r.ready and distance(GetEntityCoords(ped), slot) > 8.0 then -- a false start
                SetEntityCoords(ped, slot.x, slot.y, slot.z, false, false, false, false)
            end
            TriggerClientEvent('race:go', r.src, 0)
        end)
    elseif h.state == 'racing' then
        announce(h, now)
        local going = false
        for _, r in pairs(h.racers) do if not r.time then going = true end end
        if not going or (h.lastCall and now >= h.lastCall) or now - h.wentAt >= h.route.maxMinutes * 60000 then
            finish(h, now)
        elseif now >= (h.newsAt or 0) then
            h.newsAt = now + STANDINGS_MS
            local rows = standings(h)
            each(h, function(r) TriggerClientEvent('race:standings', r.src, { ms = now - h.wentAt, rows = rows, you = r.src }) end)
        end
    end
end

CreateThread(function()
    while true do
        Wait(0)
        local now = GetGameTimer()
        for _, h in ipairs(heatList()) do
            -- A fault in one race ends that race, not the others.
            local ok, why = pcall(step, h, now)
            if not ok then
                print(('race %d on %s was stopped: %s'):format(h.id, h.route.id, why))
                close(h, 'stopped')
            end
        end
    end
end)

local function join(src, id, atMarker)
    if racing[src] then return tell(src, 'already') end
    local route = Routes[id or RouteOrder[1]]
    if not route then return tell(src, 'noRoute', tostring(id), table.concat(RouteOrder, ', ')) end
    local ped = GetPlayerPed(src)
    if GetEntityHealth(ped) <= 0 then return tell(src, 'dead') end
    local p = GetEntityCoords(ped)
    if atMarker or not GetConvarBool('race_join_anywhere', true) then
        if distance(p, route.start) > MARKER_M or math.abs(p.z - route.start.z) > HEIGHT_M then return tell(src, 'tooFar') end
    end
    local h
    for _, o in ipairs(heatList()) do
        if o.state == 'lobby' and o.route.id == route.id and count(o) < #o.route.grid then h = o break end
    end
    local opened = h == nil
    if opened then
        if #heatList() >= math.max(1, GetConvarInt('race_max_races', 4)) then return tell(src, 'busy') end
        h = { id = nextHeat, route = route, state = 'lobby', racers = {}, order = {}, done = {}, startsAt = GetGameTimer() + route.lobbySeconds * 1000 }
        nextHeat = nextHeat + 1
        heats[h.id] = h
    end
    h.racers[src] = { src = src, name = GetPlayerName(src) or ('#' .. src), slot = 0, passed = 0, turn = 0, ready = false }
    for i, o in ipairs(h.order) do if o == src then table.remove(h.order, i) break end end
    h.order[#h.order + 1] = src
    racing[src] = h
    if count(h) == #route.grid then h.startsAt = math.min(h.startsAt, GetGameTimer() + 3000) end
    tell(src, 'joined', route.label, math.ceil(math.max(0, h.startsAt - GetGameTimer()) / 1000))
    lobbyNews(h)
    if opened and GetGameTimer() - (openedAt[src] or -OPENED_MS) >= OPENED_MS then
        openedAt[src] = GetGameTimer()
        for _, other in ipairs(GetPlayers()) do
            other = tonumber(other)
            if not racing[other] and GetPlayerRoutingBucket(other) == GetPlayerRoutingBucket(src) then
                tell(other, 'opened', GetPlayerName(src) or '?', route.label, route.id)
            end
        end
    end
    return true
end

local function leave(src)
    local h = racing[src]
    if not h then return tell(src, 'notRacing') end
    local r = h.racers[src]
    if not r.home then TriggerClientEvent('race:over', src) end
    remove(h, r)
    return true
end

-- A driver who is stuck, upside down or in a wreck asks for a new car. It costs the way since the last checkpoint.
local function askReset(src)
    local h = racing[src]
    local r = h and h.racers[src]
    if not r or h.state ~= 'racing' or r.time then return tell(src, 'notRacing') end
    if r.downAt or not r.ready then return end
    local now = GetGameTimer()
    if r.resetAt and now - r.resetAt < RESET_MS then return tell(src, 'resetWait') end
    reset(h, r, now)
    tell(src, 'reset')
end

-- What players read, by language (locales.json). A player gets its own language, with English for what isn't translated.
local texts = json.decode(LoadResourceFile(me, 'locales.json') or '{}')

local function textsFor(language)
    local words = {}
    for _, from in ipairs({ texts.en or {}, texts[language] or {} }) do
        for key, line in pairs(from) do words[key] = line end
    end
    return words
end

local function routeNews(player)
    local list = {}
    for i, id in ipairs(RouteOrder) do
        local r = Routes[id]
        list[i] = { id = id, label = r.label, x = r.start.x, y = r.start.y, z = r.start.z }
    end
    TriggerClientEvent('race:routes', player, list)
end

RegisterNetEvent('race:hello', function(language)
    local src = source
    language = type(language) == 'string' and texts[language] and language or 'en'
    TriggerClientEvent('race:texts', src, textsFor(language), language)
    routeNews(src)
    -- A game that restarted in the middle of a race goes on from the last checkpoint.
    local h = racing[src]
    local r = h and h.racers[src]
    if not r then return end
    if h.state == 'lobby' then return lobbyNews(h, src) end
    begin(h, r)
    local now = GetGameTimer()
    if h.state == 'results' or r.time or (r.resetAt and now - r.resetAt < RESET_MS) then return end
    r.resetAt = now
    place(h, r)
end)
AddEventHandler('race:routesChanged', function() routeNews(-1) end)
RegisterNetEvent('race:join', function(id) if type(id) == 'string' then join(source, id, true) end end)
RegisterNetEvent('race:reset', function() askReset(source) end)

RegisterCommand('race', function(src, args)
    if src == 0 then
        for _, h in ipairs(heatList()) do
            print(('race %d: %s, %s, bucket %s, %d drivers'):format(h.id, h.route.id, h.state, h.bucket or '-', count(h)))
        end
        print('routes: ' .. table.concat(RouteOrder, ', '))
    elseif args[1] == 'leave' then
        leave(src)
    elseif args[1] == 'reset' then
        askReset(src)
    elseif args[1] == 'help' then
        tell(src, 'usage')
    else
        join(src, args[1], false)
    end
end, false)

AddEventHandler('playerDropped', function()
    local src = tonumber(source)
    openedAt[src] = nil
    local h = racing[src]
    if h then remove(h, h.racers[src]) end
end)

-- Routes of this resource and of others that start after it.
AddEventHandler('onResourceStart', function(name)
    if name == me then
        ReadRoutes(me)
        -- After a restart the others are there already.
        for i = 0, GetNumResources() - 1 do
            local other = GetResourceByFindIndex(i)
            if other and other ~= me and GetResourceState(other) == 'started' then ReadRoutes(other) end
        end
    elseif GetNumResourceMetadata(name, 'race_route') > 0 then
        ReadRoutes(name)
    else
        return
    end
    routeNews(-1)
end)

AddEventHandler('onResourceStop', function(name)
    if name ~= me then
        -- A race that already runs keeps its own copy of the route.
        if DropRoutes(name) then
            for _, h in ipairs(heatList()) do
                if h.state == 'lobby' and not Routes[h.route.id] then close(h, 'stopped') end
            end
            routeNews(-1)
        end
        return
    end
    -- Nobody is left behind on the course, not even when the resource restarts in the middle of a race.
    for _, h in ipairs(heatList()) do close(h, 'stopped') end
end)

exports('getRoutes', function()
    local out = {}
    for i, id in ipairs(RouteOrder) do out[i] = { id = id, label = Routes[id].label, laps = Routes[id].laps, grid = #Routes[id].grid } end
    return out
end)
exports('getRaces', function()
    local out = {}
    for i, h in ipairs(heatList()) do out[i] = { id = h.id, route = h.route.id, state = h.state, bucket = h.bucket, standings = standings(h) } end
    return out
end)
-- The last 20 results of a route, newest first, and its lap record.
exports('getResults', function(id) return stored('results:' .. tostring(id)) or {} end)
exports('getRecord', function(id) return stored('best:' .. tostring(id)) end)
exports('joinRace', function(player, id) return join(tonumber(player), id, false) == true end)
exports('leaveRace', function(player) return leave(tonumber(player)) == true end)
