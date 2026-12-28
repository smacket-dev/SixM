-- SixM stock playernames, client side. While it runs, SixM's own name tags are off.
--
-- Settings in server.cfg:
--   setr playernames_template "{{name}}"     what a tag says; {{id}} is the server ID
--   setr playernames_distance 60             in metres, at most 300
-- Exports (players by server ID):
--   exports.playernames:setTemplate(id, '[{{id}}] {{name}}')    nil goes back to the setting
--   exports.playernames:setColour(id, 255, 134, 88)             no colour: white again
--   exports.playernames:setVisible(id, false)

-- Parts of a gamer tag.
local NAME, TALKING = 0, 4
local own = {} -- server ID -> { template, colour, hidden }
local tags = {} -- server ID -> { its gamer tag, the text on it }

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
        SetMpGamerTagsVisibleDistance(math.max(5.0, math.min(300.0, GetConvarFloat('playernames_distance', 60.0))))
        local template = GetConvar('playernames_template', '{{name}}')
        local here = {}
        for _, player in ipairs(GetActivePlayers()) do
            local id = GetPlayerServerId(player)
            local how = own[id] or {}
            local ped = player ~= PlayerId() and not how.hidden and GetPlayerPed(player) or 0
            if ped ~= 0 and DoesEntityExist(ped) then
                here[id] = true
                local text = tag(id, GetPlayerName(player) or '?', how, template)
                local t = tags[id]
                if not t then
                    t = { CreateFakeMpGamerTag(ped, text, false, false, '', 0), text }
                    tags[id] = t
                elseif t[2] ~= text then
                    SetMpGamerTagName(t[1], text)
                    t[2] = text
                end
                local c = how.colour or { 255, 255, 255 }
                SixM.SetMpGamerTagRgb(t[1], NAME, c[1], c[2], c[3])
                SetMpGamerTagVisibility(t[1], TALKING, NetworkIsPlayerTalking(player))
            end
        end
        for id, t in pairs(tags) do
            if not here[id] then
                RemoveMpGamerTag(t[1])
                tags[id] = nil
            end
        end
        Wait(100)
    end
end)
