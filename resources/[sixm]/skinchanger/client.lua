-- SixM stock stand-in for ESX's skinchanger, client side. Original SixM code; the names of its events, exports and
-- looks are the ones ESX scripts use.
--
-- GTA V's freemode characters, which ESX dresses, don't exist in GTA VI, and SixM can't dress a ped yet. So this
-- keeps the looks a script loads and gives them back, which is what an ESX login waits for, and shows the player's
-- own character. With skinchanger_male and skinchanger_female (docs/sixm/stock-resources.md) `sex` picks a ped model.

local skin = { sex = 0 }
local shown -- the sex whose model was asked for

-- What belongs to the body and not to the clothes, by the start of its name.
local body = {
    'sex', 'mom', 'dad', 'face', 'skin', 'nose', 'cheeks', 'lip', 'jaw', 'chin', 'neck', 'age', 'eye', 'beard',
    'hair', 'makeup', 'blemishes', 'blush', 'complexion', 'sun', 'moles', 'chest', 'bodyb',
}

local function is_body(name)
    for i = 1, #body do
        if name:sub(1, #body[i]) == body[i] then return true end
    end
    return false
end

local function copy(t)
    local out = {}
    for k, v in pairs(t) do out[k] = v end
    return out
end

-- Asks the server for the model of `skin.sex`, and waits a moment for it.
local function show()
    local sex = tonumber(skin.sex) == 1 and 1 or 0
    if shown == sex then return end
    shown = sex
    if GetConvar(sex == 1 and 'skinchanger_female' or 'skinchanger_male', '') ~= '' then
        local before, start = GetEntityModel(PlayerPedId()), GetGameTimer()
        TriggerServerEvent('skinchanger:model', sex)
        while GetEntityModel(PlayerPedId()) == before and GetGameTimer() - start < 3000 do Wait(50) end
    end
    TriggerEvent('skinchanger:modelLoaded')
end

local function load(new, cb)
    if type(new) == 'table' then
        for k, v in pairs(new) do
            if type(k) == 'string' then skin[k] = v end
        end
    end
    show()
    if cb then cb() end
end

local function change(name, value)
    if type(name) ~= 'string' then return end
    skin[name] = value
    if name == 'sex' then show() end
end

-- What a menu can offer: each look with its range. Only the sex, as nothing else would show.
local function data()
    return { { name = 'sex', label = 'Sex', value = tonumber(skin.sex) or 0, min = 0, zoomOffset = 0.6, camOffset = 0.6 } }, { sex = 1 }
end

RegisterNetEvent('skinchanger:loadSkin', function(new, cb) load(new, cb) end)
RegisterNetEvent('skinchanger:loadClothes', function(mine, clothes)
    local new = type(mine) == 'table' and copy(mine) or {}
    for k, v in pairs(type(clothes) == 'table' and clothes or {}) do
        if type(k) == 'string' and not is_body(k) then new[k] = v end
    end
    load(new)
end)
AddEventHandler('skinchanger:loadDefaultModel', function(male, cb) load({ sex = male and 0 or 1 }, cb) end)
AddEventHandler('skinchanger:change', change)
AddEventHandler('skinchanger:getSkin', function(cb) cb(copy(skin)) end)
AddEventHandler('skinchanger:getData', function(cb) cb(data()) end)

exports('GetSkin', function() return copy(skin) end)
exports('LoadSkin', function(new) load(new) end)
exports('GetData', data)
exports('Change', change)
