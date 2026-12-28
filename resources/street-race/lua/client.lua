-- What a driver sees: race markers, the next checkpoint, the HUD page. The server decides the race; nothing here
-- counts for it.

local routes, routeBlips = {}, {}
local race = nil      -- { checkpoints, laps, passed, blip, shown }
local lobby = false
local car, held = 0, false     -- the network ID of the driver's car; whether it stands on the grid
local frozen = 0               -- the vehicle FreezeEntityPosition holds here
local spawnWas = nil           -- spawnmanager's auto-spawn before the race
local page = {}                -- the last message of each kind, for a page that loads late

-- GetCurrentLanguage: 4 es-ES, 11 es-MX.
local LANGUAGES = { [4] = 'es', [11] = 'es' }
local language = 'en'
local words = nil              -- what this player reads, from the server

-- A line with its values filled in.
local function L(key, ...)
    local text = words and words[key] or tostring(key)
    if select('#', ...) == 0 then return text end
    local ok, out = pcall(string.format, text, ...)
    return ok and out or text
end

local function say(text)
    BeginTextCommandThefeedPost('STRING')
    AddTextComponentSubstringPlayerName(text)
    EndTextCommandThefeedPostTicker(false, true)
end

-- The player's own key for a command, as help text shows it.
local function key(command) return ('~INPUT_%08X~'):format((GetHashKey(command) & 0xFFFFFFFF) | 0x80000000) end

local function help(text, ms)
    BeginTextCommandDisplayHelp('STRING')
    AddTextComponentSubstringPlayerName(text)
    EndTextCommandDisplayHelp(0, false, false, ms or -1)
end

local function show(kind, message)
    message.type = kind
    page[kind] = message
    SendNUIMessage(message)
end

local function blipAt(p, sprite, colour, name)
    local b = AddBlipForCoord(p.x, p.y, p.z)
    SetBlipSprite(b, sprite)
    SetBlipColour(b, colour)
    BeginTextCommandSetBlipName('STRING')
    AddTextComponentSubstringPlayerName(name)
    EndTextCommandSetBlipName(b)
    return b
end

-- spawnmanager would move a driver who died to a spawn point. Its setting comes back after the race. A host may run
-- another spawnmanager, which can't say what the setting was (getAutoSpawn is SixM's own), or none.
local function autoSpawn(off)
    pcall(function()
        local sm = exports.spawnmanager
        if off and spawnWas == nil then
            local ok, was = pcall(function() return sm:getAutoSpawn() end)
            sm:setAutoSpawn(false)
            spawnWas = not ok or was -- on, as it starts
        elseif not off and spawnWas ~= nil then
            local was = spawnWas
            spawnWas = nil
            sm:setAutoSpawn(was)
        end
    end)
end

local function letGo()
    if frozen ~= 0 and DoesEntityExist(frozen) then FreezeEntityPosition(frozen, false) end
    frozen = 0
end

local function target(ahead)
    local n = race.passed + ahead
    if n > #race.checkpoints * race.laps then return nil end
    return race.checkpoints[(n - 1) % #race.checkpoints + 1], n == #race.checkpoints * race.laps
end

local function dropNext()
    if not race then return end
    if race.blip then RemoveBlip(race.blip) race.blip = nil end
    for _, checkpoint in ipairs(race.shown or {}) do DeleteCheckpoint(checkpoint) end
    race.shown = nil
end

local function checkpoint(kind, p, to, height, r, g, b, alpha)
    local cp = CreateCheckpoint(kind, p.x, p.y, p.z - 1.0, to.x, to.y, to.z - 1.0, p.radius * 2.0, r, g, b, alpha, 0)
    SetCheckpointCylinderHeight(cp, height, height, p.radius)
    SetCheckpointIconHeight(cp, 1.5)
    race.shown[#race.shown + 1] = cp
end

-- The next checkpoint points at the one after it, which already shows without an arrow. The finish has a flag.
local function pointToNext()
    dropNext()
    local at, last = target(1)
    race.shown = {}
    if at and last then
        checkpoint(4, at, at, 4.0, 111, 227, 193, 200)
    elseif at then
        local after = target(2)
        checkpoint(0, at, after, 4.0, 255, 134, 88, 200)
        checkpoint(47, after, after, 2.0, 189, 193, 209, 60)
    end
    if at then
        race.blip = blipAt(at, 1, 5, L(last and 'finishBlip' or 'checkpointBlip'))
        SetBlipFlashes(race.blip, true)
    end
end

local function progress()
    show('progress', { passed = race.passed, checkpoints = #race.checkpoints, laps = race.laps })
end

local function over()
    letGo()
    held, car, lobby = false, 0, false
    dropNext()
    race = nil
    page = {}
    -- spawnmanager forgets a death only while its auto-spawn is off and the player is up again. On sooner, it would
    -- take the player to a spawn point instead of back.
    CreateThread(function()
        local up = 0
        while up < 3 do
            Wait(300)
            up = IsEntityDead(PlayerPedId()) and 0 or up + 1
        end
        if not race then autoSpawn(false) end
    end)
    SendNUIMessage({ type = 'over' })
end

RegisterNetEvent('race:line', function(name, args)
    if words then say(L(name, table.unpack(args or {}))) end
end)
-- Comes first, in answer to `race:hello`.
RegisterNetEvent('race:texts', function(lines, lang)
    words, language = lines, lang
    RegisterKeyMapping('racejoin', L('keyJoin'), 'keyboard', 'E')
    RegisterKeyMapping('racereset', L('keyReset'), 'keyboard', 'HOME')
    SendNUIMessage({ type = 'words', words = words, language = language })
end)
RegisterNetEvent('race:text', function(text) say(tostring(text)) end)

RegisterNetEvent('race:routes', function(list)
    if not words then return end -- they come again with the words
    for _, b in ipairs(routeBlips) do RemoveBlip(b) end
    routes, routeBlips = list, {}
    for i, r in ipairs(list) do
        routeBlips[i] = blipAt(r, 38, 5, L('blip', r.label))
        SetBlipAsShortRange(routeBlips[i], true)
    end
end)

RegisterNetEvent('race:lobby', function(l)
    lobby = true
    show('lobby', { label = l.label, names = l.names, ms = l.ms, grid = l.grid, need = l.need })
end)

RegisterNetEvent('race:begin', function(r)
    dropNext()
    lobby, page = false, {}
    race = { checkpoints = r.checkpoints, laps = r.laps, passed = r.passed }
    autoSpawn(true)
    show('begin', { label = r.label, drivers = r.drivers, me = GetPlayerServerId(PlayerId()) })
    progress()
    pointToNext()
end)

RegisterNetEvent('race:car', function(net, hold)
    letGo()
    car, held = net, hold
end)

RegisterNetEvent('race:countdown', function(ms) show('countdown', { ms = ms }) end)

RegisterNetEvent('race:go', function(elapsed)
    held = false
    letGo()
    page.countdown = nil
    show('go', { ms = elapsed })
end)

RegisterNetEvent('race:passed', function(p)
    if not race then return end
    race.passed = p.passed
    pointToNext()
    progress()
    if p.lap or p.time then show('lap', { lap = p.lap, best = p.best, time = p.time }) end
end)

RegisterNetEvent('race:standings', function(s)
    if race then show('standings', { ms = s.ms, rows = s.rows }) end
end)

RegisterNetEvent('race:onFoot', function(on)
    if race and on then help(L('getIn', key('racereset')), 6000) end
end)

RegisterNetEvent('race:results', function(r)
    dropNext()
    show('results', { label = r.label, rows = r.rows, record = r.record, ms = r.ms })
end)

RegisterNetEvent('race:over', over)

-- The page says when it is ready, and gets its words and what it missed.
RegisterNUICallback('ready', function(_, cb)
    local missed = {}
    for _, kind in ipairs({ 'lobby', 'begin', 'progress', 'countdown', 'go', 'lap', 'standings', 'results' }) do
        if page[kind] then missed[#missed + 1] = page[kind] end
    end
    cb({ words = words, language = language, missed = missed })
end)

local function nearestRoute()
    local ped = PlayerPedId()
    if race or lobby or ped == 0 then return nil end
    local at = GetEntityCoords(ped)
    for _, r in ipairs(routes) do
        local d = vector_length(at - vector3(r.x, r.y, r.z))
        if d < 60.0 then return r, d end
    end
end

RegisterCommand('racejoin', function()
    local r, d = nearestRoute()
    if r and d < 5.0 then TriggerServerEvent('race:join', r.id) end
end, false)

RegisterCommand('racereset', function()
    if race then TriggerServerEvent('race:reset') end
end, false)

-- Where a race starts: a marker, every frame while the player is near.
CreateThread(function()
    local helped = false
    while true do
        local r, d = nearestRoute()
        if r then
            DrawMarker(1, r.x, r.y, r.z - 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 4.0, 4.0, 1.0,
                255, 134, 88, 180, false, false, 2, false, nil, nil, false)
        end
        if r and d < 5.0 then
            if not helped then help(L('joinHelp', key('racejoin'), r.label), 5000) end
            helped = true
        else
            helped = false
        end
        Wait(r and 0 or 500)
    end
end)

-- On the grid the car stands still until the start.
CreateThread(function()
    while true do
        if held and frozen == 0 then
            local v = NetworkGetEntityFromNetworkId(car)
            if v ~= 0 and GetVehiclePedIsIn(PlayerPedId(), false) == v then
                FreezeEntityPosition(v, true)
                frozen = v
            end
        end
        Wait(held and 0 or 250)
    end
end)

-- A car that burned out is swapped for a new one, as if the driver had pressed the key.
CreateThread(function()
    local since
    while true do
        Wait(500)
        local v = race and not held and car ~= 0 and NetworkGetEntityFromNetworkId(car) or 0
        if v ~= 0 and IsEntityDead(v) and not IsEntityDead(PlayerPedId()) then
            since = since or GetGameTimer()
            if GetGameTimer() - since > 3000 then
                since = nil
                TriggerServerEvent('race:reset')
                Wait(5000)
            end
        else
            since = nil
        end
    end
end)

CreateThread(function()
    while PlayerPedId() == 0 do Wait(250) end
    TriggerServerEvent('race:hello', LANGUAGES[GetCurrentLanguage()] or 'en')
end)

AddEventHandler('onClientResourceStop', function(name)
    if name ~= GetCurrentResourceName() then return end
    letGo()
    autoSpawn(false)
end)
