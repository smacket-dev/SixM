-- SixM stock stand-in for ESX's skinchanger, client side. Original SixM code; the names of its events, exports and
-- looks are the ones ESX scripts use.
--
-- GTA V's freemode characters, which ESX dresses, don't exist in GTA VI. So this keeps the looks a script loads and
-- gives them back, which is what an ESX login waits for, and shows the player's own character. Clothes are put on where
-- the server's owner said what their numbers stand for (docs/sixm/clothing.md), and what the player wears is kept with
-- the look as `outfit`. With skinchanger_male and skinchanger_female (docs/sixm/stock-resources.md) `sex` picks a ped
-- model.

local skin = { sex = 0 }
local shown -- the sex whose model was asked for
local outfit -- what the player wore last that wasn't put on by a server script

-- What belongs to the body and not to the clothes, by the start of its name.
local body = {
    'sex', 'mom', 'dad', 'face', 'skin', 'nose', 'cheeks', 'lip', 'jaw', 'chin', 'neck', 'age', 'eye', 'beard',
    'hair', 'makeup', 'blemishes', 'blush', 'complexion', 'sun', 'moles', 'chest', 'bodyb',
}

-- Clothes by ESX's names: the component or prop each stands for.
local components = {
    mask = 1, arms = 3, pants = 4, bags = 5, shoes = 6, chain = 7, tshirt = 8, bproof = 9, decals = 10, torso = 11,
}
local props = { helmet = 0, glasses = 1, ears = 2, watches = 6, bracelets = 7 }

-- Puts on the clothes that `names` (a look, or part of one) speaks of, with the numbers in `skin`.
local function wear(names)
    local ped = PlayerPedId()
    local function numbers(name)
        -- ESX calls the arms' drawable `arms`, and every other one `<name>_1`.
        local first = name == 'arms' and 'arms' or name .. '_1'
        if names[first] == nil and names[name .. '_2'] == nil then return nil end
        return tonumber(skin[first]), tonumber(skin[name .. '_2']) or 0
    end
    for name, id in pairs(components) do
        local drawable, texture = numbers(name)
        if drawable then SetPedComponentVariation(ped, id, drawable, texture, 0) end
    end
    for name, id in pairs(props) do
        local drawable, texture = numbers(name)
        if drawable and drawable < 0 then
            ClearPedProp(ped, id)
        elseif drawable then
            SetPedPropIndex(ped, id, drawable, texture, true)
        end
    end
end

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

-- `clothes`: numbers that go over the outfit saved with the look.
local function load(new, cb, clothes)
    new = type(new) == 'table' and new or {}
    for k, v in pairs(new) do
        if type(k) == 'string' and k ~= 'outfit' then skin[k] = v end
    end
    show()
    if type(new.outfit) == 'table' then outfit = new.outfit end
    -- A saved outfit is what the look's numbers looked like. A bad one must not keep a login from finishing.
    local saved = type(new.outfit) == 'table' and pcall(SixM.SetPedOutfit, PlayerPedId(), new.outfit)
    if clothes or not saved then wear(clothes or new) end
    if cb then cb() end
end

local function get()
    local out = copy(skin)
    local ped = PlayerPedId()
    -- A uniform from the server isn't the player's own look.
    if not SixM.IsPedOutfitHeld(ped) then outfit = SixM.GetPedOutfit(ped) or outfit end
    out.outfit = outfit
    return out
end

local function change(name, value)
    if type(name) ~= 'string' then return end
    if name == 'outfit' then return end
    skin[name] = value
    if name == 'sex' then show() else wear({ [name] = value }) end
end

-- What a menu can offer: each look with its range. Only the sex, as nothing else would show.
local function data()
    return { { name = 'sex', label = 'Sex', value = tonumber(skin.sex) or 0, min = 0, zoomOffset = 0.6, camOffset = 0.6 } }, { sex = 1 }
end

RegisterNetEvent('skinchanger:loadSkin', function(new, cb) load(new, cb) end)
RegisterNetEvent('skinchanger:loadClothes', function(mine, clothes)
    local new, over = type(mine) == 'table' and copy(mine) or {}, {}
    for k, v in pairs(type(clothes) == 'table' and clothes or {}) do
        if type(k) == 'string' and k ~= 'outfit' and not is_body(k) then new[k], over[k] = v, v end
    end
    load(new, nil, over)
end)
AddEventHandler('skinchanger:loadDefaultModel', function(male, cb) load({ sex = male and 0 or 1 }, cb) end)
AddEventHandler('skinchanger:change', change)
AddEventHandler('skinchanger:getSkin', function(cb) cb(get()) end)
AddEventHandler('skinchanger:getData', function(cb) cb(data()) end)

exports('GetSkin', get)
exports('LoadSkin', function(new) load(new) end)
exports('GetData', data)
exports('Change', change)
