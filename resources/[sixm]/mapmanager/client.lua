-- SixM stock map and game type manager, client side: follows the server's current map and game type,
-- fires FiveM's client map events and hands the map's spawn points to spawnmanager.

local currentMap, currentGameType, spawns = nil, nil, {}

RegisterNetEvent('mapmanager:state', function(gameType, map, list)
    if gameType ~= currentGameType then
        if currentGameType then TriggerEvent('onClientGameTypeStop', currentGameType) end
        currentGameType = gameType
        if gameType then TriggerEvent('onClientGameTypeStart', gameType) end
    end
    if map ~= currentMap then
        if currentMap then
            TriggerEvent('sixm:mapSpawnpoints', currentMap, nil)
            TriggerEvent('onClientMapStop', currentMap)
        end
        currentMap = map
        spawns = type(list) == 'table' and list or {}
        if map then
            TriggerEvent('sixm:mapSpawnpoints', map, spawns)
            TriggerEvent('onClientMapStart', map)
        end
    end
end)

AddEventHandler('sixm:requestMapSpawnpoints', function()
    if currentMap then TriggerEvent('sixm:mapSpawnpoints', currentMap, spawns) end
end)

exports('getCurrentMap', function() return currentMap end)
exports('getCurrentGameType', function() return currentGameType end)

TriggerServerEvent('mapmanager:hello')
