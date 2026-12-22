-- SixM example HUD: sends the player's health and armour to the page and opens a settings panel.
-- Uses only the browser UI natives FiveM documents (SendNUIMessage, RegisterNUICallback, SetNuiFocus).

local panelOpen = false
local settings = { visible = true, compact = false }

local function setPanel(open)
    panelOpen = open
    SendNUIMessage({ type = 'panel', open = open, settings = settings })
    SetNuiFocus(open, open)
end

-- The page asks for the current settings once it has loaded.
RegisterNUICallback('ready', function(_, cb)
    cb({ settings = settings, name = GetPlayerName(PlayerId()) or '' })
end)

-- Buttons on the panel.
RegisterNUICallback('settings', function(data, cb)
    if type(data.visible) == 'boolean' then settings.visible = data.visible end
    if type(data.compact) == 'boolean' then settings.compact = data.compact end
    cb({ settings = settings })
end)

RegisterNUICallback('close', function(_, cb)
    setPanel(false)
    cb({})
end)

RegisterCommand('hud', function()
    setPanel(not panelOpen)
end, false)
RegisterKeyMapping('hud', 'Open the HUD settings', 'keyboard', 'F7')

-- Stats a few times a second; only changes are sent.
CreateThread(function()
    local last = {}
    while true do
        local ped = PlayerPedId()
        local health, maxHealth, armour = 0, 0, 0
        if ped ~= 0 then
            health, maxHealth, armour = GetEntityHealth(ped), GetEntityMaxHealth(ped), GetPedArmour(ped)
        end
        local h, m = GetClockHours(), GetClockMinutes()
        if health ~= last.health or armour ~= last.armour or maxHealth ~= last.maxHealth or m ~= last.minutes then
            last = { health = health, armour = armour, maxHealth = maxHealth, minutes = m }
            SendNUIMessage({ type = 'stats', health = health, maxHealth = maxHealth, armour = armour, clock = string.format('%02d:%02d', h, m) })
        end
        Wait(250)
    end
end)
