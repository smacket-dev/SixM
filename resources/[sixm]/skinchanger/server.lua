-- SixM stock stand-in for ESX's skinchanger, server side: gives a player the ped model the operator set for its
-- character's sex. A player can only choose between those two.

RegisterNetEvent('skinchanger:model', function(sex)
    local name = sex == 1 and 'skinchanger_female' or 'skinchanger_male'
    local model = GetConvar(name, '')
    if model ~= '' then SetPlayerModel(source, tonumber(model) or model) end
end)
