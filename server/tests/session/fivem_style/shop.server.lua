local callbacks = {}

local function RegisterServerCallback(name, cb) callbacks[name] = cb end

RegisterServerEvent('core:callback')
AddEventHandler('core:callback', function(name, id, ...)
    local src = source
    if callbacks[name] then
        callbacks[name](src, function(...) TriggerClientEvent('core:callback', src, id, ...) end, ...)
    end
end)

RegisterServerCallback('shop:buy', function(src, cb, index, order, coords)
    local shop = Config.Shops[index]
    local ped = GetPlayerPed(src)
    if not shop or #(GetEntityCoords(ped) - shop.coords) > 5.0 or #(coords - shop.coords) > 5.0 then
        return cb(false)
    end
    local state = Player(src).state
    local price = shop.items[order.item] * order.count
    TriggerEvent('bank:getAccount', src, function(account)
        if account.money < price then return cb(false, account.money, {}) end
        account.remove(price)
        local inventory = state.inventory or {}
        inventory[order.item] = (inventory[order.item] or 0) + order.count
        inventory.at = coords
        state:set('inventory', inventory, true)
        cb(true, account.money, inventory)
    end)
end)
