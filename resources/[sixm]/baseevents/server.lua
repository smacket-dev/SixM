-- SixM stock baseevents, server side. The server knows who died and who did it; the player's own game adds where, and
-- what the killer sat in, and says it under FiveM's names, on both sides.
--
-- What arrives here from a game is that game's word: a changed game can make it up. Scripts that pay or score deaths
-- should listen to `sixm:playerDied(killer, weapon)`, which only the server can raise.

for _, name in ipairs({ 'onPlayerDied', 'onPlayerKilled', 'onPlayerWasted', 'enteredVehicle', 'leftVehicle' }) do
    RegisterNetEvent('baseevents:' .. name)
end

AddEventHandler('sixm:playerDied', function(killer, weapon)
    TriggerClientEvent('sixm:baseevents:died', source, killer, weapon)
end)
