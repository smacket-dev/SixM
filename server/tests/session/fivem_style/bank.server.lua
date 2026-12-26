-- Accounts other resources and files get as an object with functions.
local accounts = {}

AddEventHandler('bank:getAccount', function(src, cb)
    accounts[src] = accounts[src] or { money = 100 }
    local account = accounts[src]
    account.remove = function(amount) account.money = account.money - amount end
    account.add = function(amount) account.money = account.money + amount end
    cb(account)
end)

exports('addMoney', function(src, amount, cb)
    TriggerEvent('bank:getAccount', src, function(account)
        account.add(amount)
        cb(account.money)
    end)
end)
