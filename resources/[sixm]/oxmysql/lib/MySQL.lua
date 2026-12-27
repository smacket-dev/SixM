-- SixM's MySQL library for server scripts: server_script '@oxmysql/lib/MySQL.lua' in a resource's manifest.
-- Original SixM code, with the functions oxmysql documents:
--   MySQL.query(sql, params, function(rows) end)
--   local rows = MySQL.query.await(sql, params)
-- and the same for single, scalar, insert, update, prepare, rawExecute and transaction.

MySQL = {}

local function callable(f)
    if type(f) == 'function' then return true end
    local meta = type(f) == 'table' and getmetatable(f)
    return type(meta) == 'table' and meta.__call ~= nil
end

-- Without waiting. An error goes to the log and cb doesn't run, but a transaction's cb gets false.
local function ask(kind, sql, params, cb)
    if cb == nil and callable(params) then params, cb = nil, params end
    if cb ~= nil and not callable(cb) then error(('MySQL.%s: the callback is not a function'):format(kind), 3) end
    SixM.DatabaseQuery(kind, sql, params, cb and function(value, err)
        if kind == 'transaction' then
            cb(value == true)
        elseif err == nil then
            cb(value)
        end
    end, true)
end

-- Waits in the calling thread. An error is raised there, but a transaction gives false and logs it.
local function await(kind, sql, params)
    local p = promise.new()
    local failed
    SixM.DatabaseQuery(kind, sql, params, function(value, err)
        failed = err
        p:resolve(value)
    end, kind == 'transaction')
    local value = Citizen.Await(p)
    if kind == 'transaction' then return value == true end
    if failed ~= nil then error(failed, 3) end
    return value
end

for _, kind in ipairs({ 'query', 'single', 'scalar', 'insert', 'update', 'prepare', 'rawExecute', 'transaction' }) do
    MySQL[kind] = setmetatable({
        await = function(sql, params) return await(kind, sql, params) end,
    }, {
        __call = function(_, sql, params, cb) ask(kind, sql, params, cb) end,
    })
end

local function wait_ready()
    local told = false
    while true do
        local state = SixM.DatabaseState()
        if state == 'ready' then return end
        if state == 'off' and not told then
            told = true
            print('waiting for a database: set mysql_connection_string in server.cfg (docs/sixm/database.md)')
        end
        Wait(50)
    end
end

-- MySQL.ready(function() end) runs it once the database answers; MySQL.ready.await() waits for that.
MySQL.ready = setmetatable({ await = wait_ready }, {
    __call = function(_, cb)
        Citizen.CreateThread(function()
            wait_ready()
            cb()
        end)
    end,
})

-- mysql-async's names.
MySQL.Async, MySQL.Sync = {}, {}
for old, kind in pairs({
    fetchAll = 'query', fetchSingle = 'single', fetchScalar = 'scalar', execute = 'update',
    insert = 'insert', prepare = 'prepare', transaction = 'transaction',
}) do
    MySQL.Async[old] = function(sql, params, cb) ask(kind, sql, params, cb) end
    MySQL.Sync[old] = MySQL[kind].await
end
function MySQL.Async.store(sql, cb) cb(sql) end
function MySQL.Sync.store(sql) return sql end

function MySQL.startTransaction()
    error('MySQL.startTransaction is not in SixM yet: use MySQL.transaction with a list of queries', 2)
end
