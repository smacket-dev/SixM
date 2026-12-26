-- SixM stock playernames, client side. While it runs, SixM's own name tags are off.
--
-- Settings in server.cfg:
--   setr playernames_template "{{name}}"     what a tag says; {{id}} is the server ID
--   setr playernames_distance 60             in metres, at most 300
-- Exports (players by server ID):
--   exports.playernames:setTemplate(id, '[{{id}}] {{name}}')    nil goes back to the setting
--   exports.playernames:setColour(id, 255, 134, 88)             no colour: white again
--   exports.playernames:setVisible(id, false)

local HEAD_M = 1.15
local own = {} -- server ID -> { template, colour, hidden }

local function of(id)
    id = math.tointeger(tonumber(id))
    if not id then error('playernames: a player\'s server ID is a whole number', 3) end
    own[id] = own[id] or {}
    return own[id]
end

exports('setTemplate', function(id, text) of(id).template = text ~= nil and tostring(text):sub(1, 128) or nil end)
exports('setColour', function(id, r, g, b)
    r, g, b = tonumber(r), tonumber(g), tonumber(b)
    of(id).colour = r and g and b and { math.floor(r), math.floor(g), math.floor(b) } or nil
end)
exports('setVisible', function(id, on) of(id).hidden = on == false end)

-- The next player with this ID starts without them.
RegisterNetEvent('sixm:playernames:left', function(id) own[id] = nil end)

local function tag(id, name, how, template)
    -- A function as the replacement: a name with % in it is no pattern.
    local values = { id = tostring(id), name = name }
    return ((how.template or template):gsub('{{(%w+)}}', function(k) return values[k] end))
end

SixM.ShowNameTags(false)

CreateThread(function()
    while true do
        local me, drawn = PlayerId(), false
        local ped = PlayerPedId()
        if ped ~= 0 then
            local eye = GetEntityCoords(ped)
            local reach = math.max(5.0, math.min(300.0, GetConvarFloat('playernames_distance', 60.0)))
            local template = GetConvar('playernames_template', '{{name}}')
            for _, player in ipairs(GetActivePlayers()) do
                local id = GetPlayerServerId(player)
                local how = own[id] or {}
                local other = player ~= me and not how.hidden and GetPlayerPed(player) or 0
                if other ~= 0 and DoesEntityExist(other) then
                    local at = GetEntityCoords(other)
                    local far = vector_length(at - eye)
                    if far <= reach then
                        drawn = true
                        local c = how.colour or { 255, 255, 255 }
                        -- Fades over the last third.
                        local alpha = math.floor(230 * math.min(1.0, 3.0 * (1.0 - far / reach) + 0.15))
                        SetTextFont(4)
                        SetTextScale(0.0, math.max(0.24, 0.42 - far * 0.004))
                        SetTextColour(c[1], c[2], c[3], alpha)
                        SetTextOutline()
                        SetTextCentre(true)
                        BeginTextCommandDisplayText('STRING')
                        AddTextComponentSubstringPlayerName(tag(id, GetPlayerName(player) or '?', how, template))
                        SetDrawOrigin(at.x, at.y, at.z + HEAD_M, 0)
                        EndTextCommandDisplayText(0.0, 0.0)
                        ClearDrawOrigin()
                    end
                end
            end
        end
        Wait(drawn and 0 or 250)
    end
end)
