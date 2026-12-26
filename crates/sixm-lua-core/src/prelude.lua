-- SixM Lua prelude, shared by the server and the client. Runs once in every resource's own Lua state,
-- before the side's own prelude and the resource's scripts. Written from FiveM's public scripting
-- documentation (docs.fivem.net) only. `N` holds the runtime's native functions; it is not left
-- reachable from scripts. Returns helpers for the side's prelude.
local N = ...

local resname = N.resource_name
local yield, running = coroutine.yield, coroutine.running
local select, tostring, tonumber, type, error, setmetatable, rawequal = select, tostring, tonumber, type, error, setmetatable, rawequal
local concat, floor, tointeger = table.concat, math.floor, math.tointeger

-- Output goes to the host's log, prefixed with the resource name.
function print(...)
    local n = select('#', ...)
    local parts = {}
    for i = 1, n do
        parts[i] = tostring((select(i, ...)))
    end
    N.log(concat(parts, '\t'))
end

-- Only text chunks: precompiled bytecode can break out of the sandbox.
do
    local raw_load = load
    function load(chunk, name, _mode, ...)
        if select('#', ...) > 0 then
            return raw_load(chunk, name, 't', (...))
        end
        return raw_load(chunk, name, 't')
    end
end

-- Vectors: vector2, vector3 and vector4 with .x .y .z .w (also [1]..[4]), + - * / between vectors
-- and numbers, unary -, ==, tostring and table.unpack(v). #v is the number of components (so
-- table.unpack works), not the length as in FiveM: use vector_length(v). Plain Lua tables underneath,
-- so they copy between resources and over the network as { x = .., y = .., ... }.
do
    local sqrt, rawget, getmetatable = math.sqrt, rawget, getmetatable
    local names = { 'x', 'y', 'z', 'w' }
    local metas = {}
    local function make(n, ...)
        local v = {}
        for i = 1, n do
            local c = tonumber((select(i, ...)))
            if c == nil then error(('vector%d needs %d numbers'):format(n, n), 3) end
            v[names[i]] = c + 0.0
        end
        return setmetatable(v, metas[n])
    end
    local function dims(v) local m = getmetatable(v); return m and m.__dims end
    local function op(f)
        return function(a, b)
            local n = dims(a) or dims(b)
            local out = {}
            for i = 1, n do
                local k = names[i]
                local x = type(a) == 'number' and a or a[k]
                local y = type(b) == 'number' and b or b[k]
                out[i] = f(x, y)
            end
            return make(n, table.unpack(out, 1, n))
        end
    end
    for n = 2, 4 do
        local m = { __dims = n }
        m.__index = function(v, k)
            if type(k) == 'number' then return rawget(v, names[k]) end
        end
        m.__add = op(function(x, y) return x + y end)
        m.__sub = op(function(x, y) return x - y end)
        m.__mul = op(function(x, y) return x * y end)
        m.__div = op(function(x, y) return x / y end)
        m.__unm = function(v) return v * -1 end
        m.__eq = function(a, b)
            if dims(a) ~= dims(b) then return false end
            for i = 1, n do if a[names[i]] ~= b[names[i]] then return false end end
            return true
        end
        m.__len = function() return n end
        m.__tostring = function(v)
            local parts = {}
            for i = 1, n do parts[i] = tostring(v[names[i]]) end
            return ('vector%d(%s)'):format(n, concat(parts, ', '))
        end
        metas[n] = m
    end
    function vector2(...) return make(2, ...) end
    function vector3(...) return make(3, ...) end
    function vector4(...) return make(4, ...) end
    vec2, vec3, vec4 = vector2, vector3, vector4
    function vector_length(v)
        local n = dims(v)
        if not n then error('vector_length needs a vector', 2) end
        local s = 0.0
        for i = 1, n do s = s + v[names[i]] ^ 2 end
        return sqrt(s)
    end
end

-- Threads. Every script file, event handler, command handler and timeout runs as a thread, so
-- Wait works in all of them.
Citizen = {}

function Citizen.Wait(ms)
    local _, main = running()
    if main then
        error('Wait can only be called inside a thread (Citizen.CreateThread, an event or command handler)', 2)
    end
    yield(tonumber(ms) or 0)
end

function Citizen.CreateThread(fn)
    if type(fn) ~= 'function' then error('CreateThread needs a function', 2) end
    N.schedule(fn, 0)
end

function Citizen.SetTimeout(ms, fn)
    if type(fn) ~= 'function' then error('SetTimeout needs a function', 2) end
    N.schedule(fn, tonumber(ms) or 0)
end

function Citizen.Trace(s)
    N.log(tostring(s))
end

CreateThread, Wait, SetTimeout = Citizen.CreateThread, Citizen.Wait, Citizen.SetTimeout

-- Events.
function AddEventHandler(name, fn)
    if type(fn) ~= 'function' then error('AddEventHandler needs a function', 2) end
    return { key = N.add_handler(tostring(name), fn), name = name }
end

function RemoveEventHandler(handler)
    if type(handler) == 'table' and handler.key then
        N.remove_handler(handler.key)
    end
end

function RegisterNetEvent(name, fn)
    N.register_net(tostring(name))
    if fn ~= nil then
        return AddEventHandler(name, fn)
    end
end

-- SixM: returns true if a handler called CancelEvent (an addition to FiveM's TriggerEvent).
function TriggerEvent(name, ...)
    return N.trigger(tostring(name), ...)
end

CancelEvent = N.cancel
WasEventCanceled = N.was_canceled

-- Commands and convars.
function RegisterCommand(name, fn, restricted)
    if type(fn) ~= 'function' then error('RegisterCommand needs a function', 2) end
    N.register_command(tostring(name), fn, restricted and true or false)
end

function ExecuteCommand(line)
    N.execute(tostring(line))
end

function GetConvar(name, default)
    local v = N.convar(tostring(name))
    if v == nil then return default end
    return v
end

function GetConvarInt(name, default)
    local v = tonumber(N.convar(tostring(name)))
    if v == nil then return default end
    return tointeger(v) or floor(v)
end

function GetConvarFloat(name, default)
    local v = tonumber(N.convar(tostring(name)))
    if v == nil then return default end
    return v + 0.0
end

-- 'true' and '1', or 'false' and '0'. Anything else reads as the default.
function GetConvarBool(name, default)
    local v = N.convar(tostring(name))
    v = v and v:lower()
    if v == 'true' or v == '1' then return true end
    if v == 'false' or v == '0' then return false end
    return default
end

-- fn(name, reserved) runs when the convar's value changes, or when this side may no longer read it. The filter is a
-- name, a pattern such as 'hud:*', or nil for every convar. Returns a cookie.
function AddConvarChangeListener(filter, fn)
    if type(fn) ~= 'function' then error('AddConvarChangeListener needs a function', 2) end
    return N.add_convar_handler(filter ~= nil and tostring(filter) or nil, fn)
end
RemoveConvarChangeListener = N.remove_convar_handler

-- Resources.
GetGameTimer = N.now
GetInvokingResource = N.invoking
GetResourceState = N.resource_state
-- The running resources in the order of their names, counted from 0. Stopped ones aren't listed.
function GetNumResources() return #N.resource_names() end
function GetResourceByFindIndex(index) return N.resource_names()[(math.tointeger(tonumber(index)) or -1) + 1] end
GetNumResourceMetadata = N.resource_metadata_count
GetResourceMetadata = N.resource_metadata
function GetCurrentResourceName() return resname end

-- State bags. Reads see the value this side holds; writes replicate unless `:set(key, value, false)`
-- says otherwise. The side's prelude decides which bags scripts get (GlobalState, Player(id).state,
-- LocalPlayer.state) and the side's runtime which of them scripts may write.
local function bag(bag_name)
    local proxy = {}
    local function set(self, key, value, replicated)
        if not rawequal(self, proxy) then error('use bag:set(key, value, replicated)', 2) end
        N.state_set(bag_name, tostring(key), value, replicated ~= false)
    end
    return setmetatable(proxy, {
        __index = function(_, key)
            if key == 'set' then return set end
            return N.state_get(bag_name, tostring(key))
        end,
        __newindex = function(_, key, value)
            N.state_set(bag_name, tostring(key), value, true)
        end,
    })
end

GlobalState = bag('global')

function AddStateBagChangeHandler(key, bag_name, fn)
    if type(fn) ~= 'function' then error('AddStateBagChangeHandler needs a function', 2) end
    return N.add_state_handler(key, bag_name, fn)
end
RemoveStateBagChangeHandler = N.remove_state_handler

-- Exports. `exports('name', fn)` offers a function to other resources;
-- `exports.other:name(...)` (or `exports['other'].name(...)`) calls one.
exports = setmetatable({}, {
    __call = function(_, name, fn)
        if type(fn) ~= 'function' then error('exports(name, fn) needs a function', 2) end
        N.export(tostring(name), fn)
    end,
    __index = function(_, res)
        res = tostring(res)
        local target = {}
        return setmetatable(target, {
            __index = function(_, fname)
                return function(...)
                    if select('#', ...) > 0 and rawequal((...), target) then
                        return N.call_export(res, fname, select(2, ...))
                    end
                    return N.call_export(res, fname, ...)
                end
            end,
        })
    end,
})

-- Resource KVP: this resource's own key-value store, kept on disk across restarts.
-- Plain writes return once the value is on disk; _NoSync writes are written by the next flush
-- (FlushResourceKvp, a plain write, about once a second, or the resource stopping).
if N.kvp_batch then
    function SixMCommitResourceKvpBatch(changes) return N.kvp_batch(changes) end
end

function SetResourceKvp(key, value) N.kvp_set(key, 's', value, true) end
function SetResourceKvpInt(key, value) N.kvp_set(key, 'i', value, true) end
function SetResourceKvpFloat(key, value) N.kvp_set(key, 'f', value, true) end
function SetResourceKvpNoSync(key, value) N.kvp_set(key, 's', value, false) end
function SetResourceKvpIntNoSync(key, value) N.kvp_set(key, 'i', value, false) end
function SetResourceKvpFloatNoSync(key, value) N.kvp_set(key, 'f', value, false) end
function GetResourceKvpString(key) return N.kvp_get(key, 's') end
function GetResourceKvpInt(key) return N.kvp_get(key, 'i') end
function GetResourceKvpFloat(key) return N.kvp_get(key, 'f') end
function DeleteResourceKvp(key) N.kvp_delete(key, true) end
function DeleteResourceKvpNoSync(key) N.kvp_delete(key, false) end
FlushResourceKvp = N.kvp_flush
StartFindKvp = N.kvp_find_start
FindKvp = N.kvp_find_next
EndFindKvp = N.kvp_find_end

-- SixM v0.4: resource files. FiveM returns nil for a missing file; SixM also returns nil for a path
-- that leaves the resource (and logs why). Saving is server-only and into the calling resource only.
function LoadResourceFile(resource, file) return N.load_file(tostring(resource), tostring(file)) end
function SaveResourceFile(resource, file, data, length)
    return N.save_file(tostring(resource), tostring(file), tostring(data), length and math.tointeger(length) or -1)
end

return { bag = bag }
