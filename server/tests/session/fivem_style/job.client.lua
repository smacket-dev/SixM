-- A delivery job: the server says where, the client marks it and reports there.
local job, blip

AddStateBagChangeHandler('job', nil, function(bagName, key, value)
    if GetPlayerFromStateBagName(bagName) ~= PlayerId() then return end
    if blip then RemoveBlip(blip) blip = nil end
    job = value
    if job then
        blip = AddBlipForCoord(job.pos.x, job.pos.y, job.pos.z)
        SetBlipRoute(blip, true)
        print('next stop: ' .. job.label .. ' ' .. type(job.pos))
    end
end)

CreateThread(function()
    while true do
        Wait(job and 0 or 500)
        if job then
            local ped = PlayerPedId()
            DrawMarker(1, job.pos, vector3(0, 0, 0), vector3(0, 0, 0), vec3(2.0, 2.0, 1.0), 255, 200, 0, 120)
            if Vdist2(GetEntityCoords(ped), job.pos) < 3.0 ^ 2 then
                TriggerServerEvent('job:arrived', job.id)
                job = nil
            end
        end
    end
end)

RegisterNetEvent('job:paid', function(amount, total) print(('paid %d, now %d'):format(amount, total)) end)
