AddEventHandler('playerJoining', function()
    Player(source).state:set('garage', { AB12 = { model = Config.Garage.model, plate = 'AB12', stored = true } }, true)
end)

local function setStored(src, plate, stored)
    local cars = Player(src).state.garage
    if not cars or not cars[plate] or cars[plate].stored == stored then return end
    cars[plate].stored = stored
    Player(src).state.garage = cars
    return cars[plate]
end

RegisterNetEvent('garage:take', function(plate)
    local car = setStored(source, plate, false)
    if car then TriggerClientEvent('garage:spawn', source, car, Config.Garage.coords) end
end)

RegisterNetEvent('garage:store', function(plate) setStored(source, plate, true) end)
