-- Optional server-only example. No player command or network event is registered.
local prefix = 'profile:visits:'
local max_profiles = 1024
local max_visits = 1000

local function record(key)
    local previous = GetResourceKvpInt(key)
    if previous < 0 or previous > max_visits then return nil end
    if previous == max_visits then return previous, true end
    if previous == 0 then
        local handle = StartFindKvp(prefix)
        if handle == -1 then return nil end
        local ok, room = pcall(function()
            for _ = 1, max_profiles do
                if FindKvp(handle) == nil then return true end
            end
            return false
        end)
        EndFindKvp(handle)
        if not ok or not room then return nil end
    end
    local visits = previous + 1
    SetResourceKvpInt(key, visits)
    return visits, previous > 0
end

AddEventHandler('playerJoining', function()
    local id = tonumber(source)
    if not id or id % 1 ~= 0 or id < 1 or id > 255 then return end
    local principal = GetPlayerIdentifierByType(id, 'sixm')
    if type(principal) ~= 'string' or #principal ~= 45 or not principal:match('^sixm:[0-9a-f]+$') then
        return
    end
    local ok, visits, returning = pcall(record, prefix .. principal)
    if not ok or visits == nil then
        print('returning-profile: visit not recorded (storage unavailable or limit reached)')
        return
    end
    TriggerEvent('sixm:profile:visit', id, visits, returning)
end)
