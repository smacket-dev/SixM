-- /racerecord makes a route by driving it. Restricted: it needs the ACE command.racerecord.
--   /racerecord start my-route 2      a new route with 2 laps, whose join marker is where you stand
--   /racerecord grid                  a grid place here, facing the way you face
--   /racerecord point 15              a checkpoint here with a radius of 15 m
--   /racerecord undo                  takes the last checkpoint back
--   /racerecord save                  writes routes/my-route.json and makes it playable

local drafts = {} -- player -> route

local function round(v) return math.floor(v * 100 + 0.5) / 100 end

RegisterCommand('racerecord', function(src, args)
    local function say(text)
        if src == 0 then print(text) else TriggerClientEvent('race:text', src, text) end
    end
    if src == 0 then return say('racerecord works in the game, from the chat') end
    local what, d = args[1], drafts[src]
    local ped = GetPlayerPed(src)
    local p = GetEntityCoords(ped)
    local here = { x = round(p.x), y = round(p.y), z = round(p.z) }
    if what == 'start' then
        local model = GetVehiclePedIsIn(ped, false) ~= 0 and GetEntityModel(GetVehiclePedIsIn(ped, false)) or nil
        local default = Routes[RouteOrder[1]]
        model = model or (default and default.vehicle) or 0xBC7992D1
        drafts[src] = { id = args[2], label = args[2], laps = math.tointeger(tonumber(args[3])) or 1,
            vehicle = ('0x%X'):format(model & 0xFFFFFFFF), start = here, grid = {}, checkpoints = {} }
        return say(('Recording %s. Next: /racerecord grid for each car, then /racerecord point along the way.'):format(tostring(args[2])))
    elseif not d then
        return say('First: /racerecord start <name> [laps]')
    elseif what == 'grid' then
        here.heading = round(GetEntityHeading(ped))
        d.grid[#d.grid + 1] = here
        return say(('Grid place %d'):format(#d.grid))
    elseif what == 'point' then
        here.radius = tonumber(args[2]) or 12.0
        d.checkpoints[#d.checkpoints + 1] = here
        return say(('Checkpoint %d'):format(#d.checkpoints))
    elseif what == 'undo' then
        d.checkpoints[#d.checkpoints] = nil
        return say(('%d checkpoints left'):format(#d.checkpoints))
    elseif what == 'save' then
        local route, why = CheckRoute(d)
        if not route then return say('Not saved: ' .. why) end
        local owner = GetCurrentResourceName()
        if Routes[route.id] and Routes[route.id].owner ~= owner then return say('Not saved: another resource has a route of that name') end
        local file = ('routes/%s.json'):format(route.id)
        if not SaveResourceFile(owner, file, json.encode(d), -1) then return say('Not saved: the server log says why') end
        AddRoute(d, owner)
        drafts[src] = nil
        TriggerEvent('race:routesChanged')
        return say(('Saved. It works now. To keep it after a restart, add this line to fxmanifest.lua: race_route \'%s\''):format(file))
    end
    say('/racerecord start <name> [laps], grid, point [radius], undo, save')
end, true)

AddEventHandler('playerDropped', function() drafts[tonumber(source)] = nil end)
