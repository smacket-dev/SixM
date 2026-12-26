local stops = {
    { id = 1, label = 'Docks', pos = vector3(300.0, 200.0, 5.0), pay = 40 },
    { id = 2, label = 'Airport', pos = vector3(400.0, 210.0, 5.0), pay = 60 },
}
GlobalState.jobStops = stops

RegisterNetEvent('job:arrived', function(id)
    local src = source
    local state = Player(src).state
    local stop = state.job
    if not stop or stop.id ~= id then return end
    if #(GetEntityCoords(GetPlayerPed(src)) - stop.pos) > 10.0 then return end
    exports[GetCurrentResourceName()]:addMoney(src, stop.pay, function(total)
        TriggerClientEvent('job:paid', src, stop.pay, total)
    end)
    state.job = stops[id + 1]
end)

AddEventHandler('job:begin', function(src) Player(src).state.job = stops[1] end)
