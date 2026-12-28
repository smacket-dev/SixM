-- SixM stock admin menu, client side.
--
-- Shows the menu page and carries out what the server tells this game to do. It never decides who may do
-- what: every button asks the server (server.lua), which checks the access list and audits the request.

local open = false
local noclip = false
local frozenHeld = false     -- FreezeEntityPosition is on (for noclip or the menu's freeze)
local spectating = nil
local applied = { weather = nil, time = nil }
local keys = { fwd = false, back = false, left = false, right = false, up = false, down = false, fast = false }

local function notify(text)
    BeginTextCommandThefeedPost('STRING')
    AddTextComponentSubstringPlayerName(text)
    EndTextCommandThefeedPostTicker(false, true)
end

local function setOpen(on)
    open = on
    SetNuiFocus(on, on)
    SendNUIMessage({ type = on and 'show' or 'hide' })
end

-- The ped is held while noclip is on or the server froze this player.
local function applyHold()
    local want = noclip or LocalPlayer.state.adminFrozen == true
    if want ~= frozenHeld then
        frozenHeld = want
        FreezeEntityPosition(PlayerPedId(), want)
    end
end

local function stopSpectating()
    if spectating then
        SixM.StopSpectating()
        spectating = nil
    end
end

RegisterCommand('adminmenu', function()
    if open then setOpen(false) else TriggerServerEvent('adminmenu:open') end
end, false)
RegisterKeyMapping('adminmenu', 'Open the admin menu', 'keyboard', 'F2')

RegisterNetEvent('adminmenu:opened', function(data)
    SendNUIMessage({ type = 'data', rights = data.rights, players = data.players, world = data.world, me = data.me, noclip = noclip, spectating = spectating })
    setOpen(true)
end)

RegisterNetEvent('adminmenu:players', function(list)
    if open then SendNUIMessage({ type = 'players', players = list }) end
end)

RegisterNetEvent('adminmenu:result', function(r)
    if open then
        SendNUIMessage({ type = 'result', ok = r.ok, message = r.message, players = r.players, world = r.world, noclip = noclip, spectating = spectating })
    else
        notify(r.message)
    end
end)

-- The page's buttons.
RegisterNUICallback('close', function(_, cb)
    setOpen(false)
    cb({})
end)

RegisterNUICallback('refresh', function(_, cb)
    TriggerServerEvent('adminmenu:players')
    cb({})
end)

RegisterNUICallback('action', function(data, cb)
    if type(data) == 'table' and type(data.action) == 'string' then
        if data.action == 'spectate' and spectating and tonumber(data.target) == spectating then
            stopSpectating()
            SendNUIMessage({ type = 'result', ok = true, message = 'Stopped spectating.', spectating = nil })
        else
            TriggerServerEvent('adminmenu:action', data.action, data.target, type(data.args) == 'table' and data.args or {})
        end
    end
    cb({})
end)

-- The Records page: a search, and one player's record.
RegisterNUICallback('find', function(data, cb)
    TriggerServerEvent('adminmenu:find', type(data) == 'table' and tostring(data.query or '') or '')
    cb({})
end)

RegisterNUICallback('show', function(data, cb)
    if type(data) == 'table' and data.player then TriggerServerEvent('adminmenu:show', data.player) end
    cb({})
end)

RegisterNetEvent('adminmenu:records', function(found)
    if open then SendNUIMessage({ type = 'records', query = found.query, players = found.players, requests = found.requests }) end
end)

RegisterNetEvent('adminmenu:record', function(record)
    if open then SendNUIMessage({ type = 'record', record = record }) end
end)

-- What the server tells this game to do.
RegisterNetEvent('adminmenu:teleport', function(x, y, z)
    stopSpectating()
    SetEntityCoords(PlayerPedId(), x + 0.0, y + 0.0, z + 0.0, false, false, false, false)
end)

RegisterNetEvent('adminmenu:spectate', function(target, who)
    if SixM.SpectatePlayer(target) then
        spectating = target
        notify(('Spectating %s. Press the button again to stop.'):format(who))
    else
        SendNUIMessage({ type = 'result', ok = false, message = 'Spectating isn\'t available in this game build yet. Use Go to instead.' })
    end
end)

RegisterNetEvent('adminmenu:noclip', function(on)
    noclip = on == true
    applyHold()
end)

RegisterNetEvent('adminmenu:healed', function(by)
    local ped = PlayerPedId()
    SetEntityHealth(ped, GetEntityMaxHealth(ped))
    notify(('%s healed you.'):format(by))
end)

RegisterNetEvent('adminmenu:revived', function(by)
    notify(('%s revived you.'):format(by))
end)

RegisterNetEvent('adminmenu:notice', function(text)
    notify(text)
end)

RegisterNetEvent('adminmenu:announce', function(by, text)
    SendNUIMessage({ type = 'announce', by = by, text = text })
    SixM.ChatLine(('Announcement from %s: %s'):format(by, text))
end)

-- Noclip keys (players can rebind them in F8 > Settings > Server key bindings).
for key, def in pairs({ fwd = 'W', back = 'S', left = 'A', right = 'D', up = 'SPACE', down = 'LCONTROL', fast = 'LSHIFT' }) do
    RegisterCommand('+adminmenu_' .. key, function() keys[key] = true end, false)
    RegisterCommand('-adminmenu_' .. key, function() keys[key] = false end, false)
    RegisterKeyMapping('+adminmenu_' .. key, 'Admin menu noclip: ' .. key, 'keyboard', def)
end

-- Noclip: the ped is held, and moved along its heading every frame.
CreateThread(function()
    local last = GetGameTimer()
    while true do
        Wait(0)
        local now = GetGameTimer()
        local dt = math.min((now - last) / 1000.0, 0.1)
        last = now
        if noclip and not open then
            local ped = PlayerPedId()
            if ped ~= 0 then
                local h = GetEntityHeading(ped)
                local turn = (keys.left and 1 or 0) - (keys.right and 1 or 0)
                if turn ~= 0 then
                    h = (h + turn * 90.0 * dt) % 360.0
                    SetEntityHeading(ped, h)
                end
                local speed = (keys.fast and 40.0 or 10.0) * dt
                local f = (keys.fwd and 1 or 0) - (keys.back and 1 or 0)
                local u = (keys.up and 1 or 0) - (keys.down and 1 or 0)
                if f ~= 0 or u ~= 0 then
                    local r = math.rad(h)
                    local p = GetEntityCoords(ped)
                    SetEntityCoordsNoOffset(ped, p.x - math.sin(r) * f * speed, p.y + math.cos(r) * f * speed, p.z + u * speed, false, false, false)
                end
            end
        end
    end
end)

-- Freeze, weather and time follow the server's state.
CreateThread(function()
    while PlayerPedId() == 0 do Wait(500) end
    TriggerServerEvent('adminmenu:hello')
    while true do
        applyHold()
        local w = GlobalState.adminWeather
        if w ~= applied.weather then
            applied.weather = w
            if w then
                SetWeatherTypeNowPersist(w)
            else
                ClearOverrideWeather()
                ClearWeatherTypePersist()
            end
        end
        local t = GlobalState.adminTime
        if t ~= applied.time then
            applied.time = t
            local h, m = tostring(t or ''):match('^(%d+):(%d+)$')
            if h then
                NetworkOverrideClockTime(tonumber(h), tonumber(m), 0)
            else
                NetworkClearClockTimeOverride()
            end
        end
        Wait(500)
    end
end)

AddEventHandler('onClientResourceStop', function(res)
    if res ~= GetCurrentResourceName() then return end
    if frozenHeld then FreezeEntityPosition(PlayerPedId(), false) end
    stopSpectating()
    if applied.weather then ClearOverrideWeather() ClearWeatherTypePersist() end
    if applied.time then NetworkClearClockTimeOverride() end
end)
