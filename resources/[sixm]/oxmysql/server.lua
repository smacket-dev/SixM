-- SixM stock database access: exports.oxmysql:query(sql, params, cb), :query_async(sql, params) and so on, after
-- oxmysql's public documentation. Queries run in the server itself (SixM.DatabaseQuery, docs/sixm/database.md).
-- Lua and JavaScript scripts are quicker with '@oxmysql/lib/MySQL.lua' or '.js', which ask it directly.

local kinds = { 'query', 'single', 'scalar', 'insert', 'update', 'prepare', 'rawExecute', 'transaction' }
-- Names of older libraries, and what they are here.
local aliases = { execute = 'query', fetch = 'query' }

local function callable(f)
    if type(f) == 'function' then return true end
    local meta = type(f) == 'table' and getmetatable(f)
    return type(meta) == 'table' and meta.__call ~= nil
end

local function ask(kind, sql, params, cb)
    if cb == nil and callable(params) then params, cb = nil, params end
    SixM.DatabaseQuery(kind, sql, params, function(value, err)
        if kind == 'transaction' then value, err = value == true, nil end
        if cb and err == nil then cb(value) end
    end, true, GetInvokingResource())
end

local function await(kind, sql, params)
    local p = promise.new()
    SixM.DatabaseQuery(kind, sql, params, function(value, err)
        if kind == 'transaction' then value, err = value == true, nil end
        if err ~= nil then p:reject(err) else p:resolve(value) end
    end, kind == 'transaction', GetInvokingResource())
    return Citizen.Await(p)
end

local function offer(name, kind)
    exports(name, function(sql, params, cb) ask(kind, sql, params, cb) end)
    local function waits(sql, params) return await(kind, sql, params) end
    exports(name .. '_async', waits)
    exports(name .. 'Sync', waits)
end
for _, kind in ipairs(kinds) do offer(kind, kind) end
for name, kind in pairs(aliases) do offer(name, kind) end

-- The SQL itself stands for a stored query: every query is prepared once per connection anyway.
exports('store', function(sql, cb)
    if cb then cb(sql) end
    return sql
end)

exports('isReady', function() return SixM.DatabaseState() == 'ready' end)
exports('awaitConnection', function()
    while SixM.DatabaseState() ~= 'ready' do Wait(50) end
    return true
end)

exports('startTransaction', function()
    error('startTransaction is not in SixM yet: use transaction with a list of queries', 0)
end)

if SixM.DatabaseState() == 'off' then
    print('no database: set mysql_connection_string in server.cfg, above "ensure oxmysql" (docs/sixm/database.md)')
end
