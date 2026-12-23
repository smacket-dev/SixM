-- /pickups [prop] puts five pickups in a row in front of you, or takes them away. From the server console:
-- pickups <x> <y> <z> [prop]. The first player to walk into one gets it; each comes back after 20 seconds.
local REGENERATE_MS = 20000

local TYPES = {
    'PICKUP_WEAPON_PISTOL',
    'PICKUP_AMMO_PISTOL',
    'PICKUP_HEALTH_STANDARD',
    'PICKUP_ARMOUR_STANDARD',
    'PICKUP_MONEY_CASE', -- not a type SixM rewards: the handler below pays
}
local MONEY = GetHashKey('PICKUP_MONEY_CASE')

local placed, money = {}, {}

local function clear()
    for _, pickup in ipairs(placed) do RemovePickup(pickup) end
    placed = {}
end

RegisterCommand('pickups', function(source, args)
    if #placed > 0 then
        clear()
        print('pickups removed')
        return
    end
    local x, y, z, prop, bucket
    if source == 0 then
        x, y, z, prop, bucket = tonumber(args[1]), tonumber(args[2]), tonumber(args[3]), args[4], 0
        if not (x and y and z) then
            print('usage: pickups <x> <y> <z> [prop]')
            return
        end
    else
        local at = GetEntityCoords(GetPlayerPed(source))
        x, y, z, prop, bucket = at.x, at.y + 4.0, at.z, args[1], GetPlayerRoutingBucket(source)
    end
    for i, name in ipairs(TYPES) do
        local pickup = CreatePickup(name, x + (i - 3) * 3.0, y, z, 0, 0, false, prop or 0)
        if pickup ~= 0 then
            SetPickupRegenerationTime(pickup, REGENERATE_MS)
            SetPickupRoutingBucket(pickup, bucket)
            placed[#placed + 1] = pickup
        end
    end
    print(('%d pickups placed'):format(#placed))
end, true)

-- Before a player gets one: CancelEvent() leaves it there. This one keeps a second money case from the same player.
AddEventHandler('sixm:pickupCollecting', function(sender, data)
    if data.pickupHash == MONEY and money[sender] then CancelEvent() end
end)

-- After: the server has given the weapon, ammo, health or armour already.
AddEventHandler('sixm:pickupCollected', function(sender, data)
    if data.pickupHash == MONEY then money[sender] = 500 end
    print(('%s collected %s %d'):format(GetPlayerName(sender), data.reward, data.amount))
end)

AddEventHandler('playerDropped', function()
    money[source] = nil
end)
