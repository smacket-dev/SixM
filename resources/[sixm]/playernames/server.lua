-- SixM stock playernames, server side: players' games forget the settings of who left.
AddEventHandler('playerDropped', function() TriggerClientEvent('sixm:playernames:left', -1, tonumber(source)) end)
