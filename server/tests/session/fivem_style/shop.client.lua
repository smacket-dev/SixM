-- A shop: a marker, a help text, E to buy, and the answer in a callback.
local callbacks, nextId = {}, 0

local function TriggerServerCallback(name, cb, ...)
    nextId = nextId + 1
    callbacks[nextId] = cb
    TriggerServerEvent('core:callback', name, nextId, ...)
end

RegisterNetEvent('core:callback')
AddEventHandler('core:callback', function(id, ...)
    local cb = callbacks[id]
    callbacks[id] = nil
    if cb then cb(...) end
end)

local function ShowHelp(text)
    SetTextComponentFormat('STRING')
    AddTextComponentString(text)
    DisplayHelpTextFromStringLabel(0, 0, 1, -1)
end

Citizen.CreateThread(function()
    for _, shop in ipairs(Config.Shops) do
        local blip = AddBlipForCoord(shop.coords)
        SetBlipSprite(blip, 52)
        SetBlipAsShortRange(blip, true)
        BeginTextCommandSetBlipName('STRING')
        AddTextComponentString(shop.name)
        EndTextCommandSetBlipName(blip)
    end
    while true do
        local sleep = 500
        local coords = GetEntityCoords(PlayerPedId())
        for i, shop in ipairs(Config.Shops) do
            local distance = #(coords - shop.coords)
            if distance < 20.0 then
                sleep = 0
                DrawMarker(1, shop.coords.x, shop.coords.y, shop.coords.z - 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.5, 1.5, 1.0, 0, 120, 255, 100, false, true, 2, false, nil, nil, false)
                if distance < 1.5 then
                    ShowHelp('Press ~INPUT_CONTEXT~ to buy water')
                    if IsControlJustReleased(0, 38) then
                        TriggerServerCallback('shop:buy', function(ok, money, inventory)
                            print(('bought %s, %d left, %d water, at %s'):format(tostring(ok), money, inventory.water or 0, type(inventory.at)))
                        end, i, { item = 'water', count = 2 }, coords)
                    end
                end
            end
        end
        Citizen.Wait(sleep)
    end
end)
