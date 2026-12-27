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
-- They may use FiveM's additions to Lua, like the resource's files (dialect.rs).
do
    local raw_load, plain = load, N.plain
    function load(chunk, name, _mode, ...)
        if type(chunk) == 'string' then
            if name == nil then name = chunk end
            chunk = plain(chunk)
        end
        if select('#', ...) > 0 then
            return raw_load(chunk, name, 't', (...))
        end
        return raw_load(chunk, name, 't')
    end
end

-- What FiveM adds to Lua's own functions: the hash of a name (as GetHashKey), a shallow copy, a table emptied in place,
-- one with room for more, and what kind of list a table is.
joaat = N.joaat
-- MessagePack, as events carry it. FiveM's libraries pack an event's arguments once and send them to many players with
-- the ...Internal functions (server.lua, client.lua).
msgpack = {
    pack = function(value) return N.pack(true, value) end,
    pack_args = function(...) return N.pack(false, ...) end,
    unpack = function(data) return N.unpack(true, data) end,
}
local function packed(data, length)
    return N.unpack(false, length and data:sub(1, length) or data)
end
function TriggerEventInternal(name, data, length) return TriggerEvent(name, packed(data, length)) end
do
    local rawtype, next, rawget, getmetatable, mathtype = type, next, rawget, getmetatable, math.type
    local function need(t, what)
        if rawtype(t) ~= 'table' then error(what .. ' needs a table', 3) end
    end
    function table.clone(t)
        need(t, 'table.clone')
        local out = {}
        for k, v in next, t do out[k] = v end
        return setmetatable(out, getmetatable(t))
    end
    function table.wipe(t)
        need(t, 'table.wipe')
        for k in next, t do t[k] = nil end
        return t
    end
    function table.create(_items, _pairs) return {} end
    -- 'empty', 'array', 'hash' or 'mixed'; nil for what is no table.
    function table.type(t)
        if rawtype(t) ~= 'table' then return nil end
        local items, others = 0, false
        for k in next, t do
            if mathtype(k) == 'integer' and k > 0 then items = items + 1 else others = true end
        end
        if items == 0 then return others and 'hash' or 'empty' end
        for i = 1, items do
            if rawget(t, i) == nil then others = true break end
        end
        return others and (rawget(t, 1) == nil and 'hash' or 'mixed') or 'array'
    end
end

-- Vectors and quaternions, as in FiveM: vector2, vector3, vector4 and quat values with .x .y .z .w, swizzles
-- (v.xy), v[1] to v[4], + - * / // % between vectors of one size and with numbers, unary -, == and tostring.
-- #v is the length, so #(a - b) is the distance; type(v) is 'vector2', 'vector3', 'vector4' or 'quat', and
-- table.unpack(v) gives the components. A quaternion's w comes first: quat(w, x, y, z) or quat(degrees, axis).
-- Underneath they are Lua tables whose metatable carries __sixm_vec (their size, or 5 for quat), which is how
-- the runtime recognizes them when they cross to another resource, language or the network (value.rs).
local rawtype = type
local vector_metas = {}
do
    local sqrt, sin, cos, rad, deg, atan = math.sqrt, math.sin, math.cos, math.rad, math.deg, math.atan
    local rawget, getmetatable, byte, raw_unpack = rawget, getmetatable, string.byte, table.unpack
    local kinds, sizes = {}, {}
    local QUAT = 5
    -- The names of components 1 to 4.
    local vector_names, quat_names = { 'x', 'y', 'z', 'w' }, { 'w', 'x', 'y', 'z' }
    local letters = { [byte('x')] = 'x', [byte('y')] = 'y', [byte('z')] = 'z', [byte('w')] = 'w' }

    type = function(v)
        local t = rawtype(v)
        if t == 'table' then return kinds[getmetatable(v)] or t end
        return t
    end
    _G.type = type

    local m2, m3, m4, mq = {}, {}, {}, {}
    local function new2(x, y) return setmetatable({ x = x, y = y }, m2) end
    local function new3(x, y, z) return setmetatable({ x = x, y = y, z = z }, m3) end
    local function new4(x, y, z, w) return setmetatable({ x = x, y = y, z = z, w = w }, m4) end
    local function newq(w, x, y, z) return setmetatable({ x = x, y = y, z = z, w = w }, mq) end
    local makers = { [2] = new2, [3] = new3, [4] = new4, [QUAT] = newq }

    -- The arguments as floats, vectors among them taken apart.
    local function flatten(...)
        local out, n = {}, 0
        for i = 1, select('#', ...) do
            local a = select(i, ...)
            local size = rawtype(a) == 'table' and sizes[getmetatable(a)]
            if size then
                for j = 1, size do out[n + j] = a[j] end
                n = n + size
            else
                local c = tonumber(a)
                if c == nil then return nil end
                n = n + 1
                out[n] = c + 0.0
            end
        end
        return out, n
    end

    local function maker(n)
        local new, name = makers[n], 'vector' .. n
        return function(...)
            local out, count = flatten(...)
            if count ~= n then error(name .. ' needs ' .. n .. ' numbers', 2) end
            return new(raw_unpack(out, 1, n))
        end
    end

    -- What turning by a quaternion comes to: degrees about an axis. No rotation has any axis; this one is z.
    local turn = {
        angle = function(q) return deg(2 * atan(sqrt(q.x * q.x + q.y * q.y + q.z * q.z), q.w)) end,
        axis = function(q)
            local len = sqrt(q.x * q.x + q.y * q.y + q.z * q.z)
            if len == 0.0 then return new3(0.0, 0.0, 1.0) end
            return new3(q.x / len, q.y / len, q.z / len)
        end,
    }

    for n, m in pairs({ [2] = m2, [3] = m3, [4] = m4, [QUAT] = mq }) do
        local new = makers[n]
        local size = n == QUAT and 4 or n
        local name = n == QUAT and 'quat' or 'vector' .. n
        local names = n == QUAT and quat_names or vector_names
        kinds[m], sizes[m], vector_metas[n] = name, size, m
        m.__sixm_vec = n
        m.__index = function(v, k)
            if rawtype(k) == 'number' then return rawget(v, names[k]) end
            if rawtype(k) ~= 'string' then return nil end
            if n == QUAT and turn[k] then return turn[k](v) end
            if #k < 2 or #k > 4 then return nil end
            local a, b, c, d = byte(k, 1, 4)
            a, b = rawget(v, letters[a]), rawget(v, letters[b])
            if a == nil or b == nil then return nil end
            if #k == 2 then return new2(a, b) end
            c = rawget(v, letters[c])
            if c == nil then return nil end
            if #k == 3 then return new3(a, b, c) end
            d = rawget(v, letters[d])
            return d ~= nil and new4(a, b, c, d) or nil
        end
        -- The other operand's components: a number stands for all of them.
        local function parts(o)
            if rawtype(o) == 'number' then return o, o, o, o end
            if rawtype(o) == 'table' and getmetatable(o) == m then
                if n == QUAT then return o.w, o.x, o.y, o.z end
                return o.x, o.y, rawget(o, 'z') or 0.0, rawget(o, 'w') or 0.0
            end
            return nil
        end
        local function op(f)
            return function(a, b)
                local ax, ay, az, aw = parts(a)
                local bx, by, bz, bw = parts(b)
                if ax == nil or bx == nil then error('arithmetic between ' .. type(a) .. ' and ' .. type(b), 2) end
                if n == 2 then return new(f(ax, bx) + 0.0, f(ay, by) + 0.0) end
                if n == 3 then return new(f(ax, bx) + 0.0, f(ay, by) + 0.0, f(az, bz) + 0.0) end
                return new(f(ax, bx) + 0.0, f(ay, by) + 0.0, f(az, bz) + 0.0, f(aw, bw) + 0.0)
            end
        end
        m.__add = op(function(x, y) return x + y end)
        m.__sub = op(function(x, y) return x - y end)
        m.__mul = op(function(x, y) return x * y end)
        m.__div = op(function(x, y) return x / y end)
        if n ~= QUAT then
            m.__idiv = op(function(x, y) return x // (y + 0.0) end)
            m.__mod = op(function(x, y) return x % (y + 0.0) end)
        end
        m.__unm = function(v) return v * -1 end
        m.__eq = function(a, b)
            if getmetatable(a) ~= getmetatable(b) then return false end
            return a.x == b.x and a.y == b.y and rawget(a, 'z') == rawget(b, 'z') and rawget(a, 'w') == rawget(b, 'w')
        end
        m.__len = function(v)
            local x, y, z, w = v.x, v.y, rawget(v, 'z') or 0.0, rawget(v, 'w') or 0.0
            return sqrt(x * x + y * y + z * z + w * w)
        end
        m.__tostring = function(v)
            local out = {}
            for i = 1, size do out[i] = tostring(v[i]) end
            return name .. '(' .. concat(out, ', ') .. ')'
        end
    end

    local function cross3(a, b)
        return new3(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x)
    end
    -- One rotation after another (b first), or a rotated vector.
    local scale = mq.__mul
    mq.__mul = function(a, b)
        local ka, kb = type(a), type(b)
        if ka == 'quat' and kb == 'quat' then
            return newq(
                a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
                a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
                a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
                a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w)
        elseif ka == 'quat' and kb == 'vector3' then
            local t = cross3(a, b) * 2.0
            return b + t * a.w + cross3(a, t)
        end
        return scale(a, b)
    end

    vector2, vector3, vector4 = maker(2), maker(3), maker(4)
    vec2, vec3, vec4 = vector2, vector3, vector4
    function vec(...)
        local out, n = flatten(...)
        if n == nil or n < 1 or n > 4 then error('vec needs 1 to 4 numbers', 2) end
        if n == 1 then return out[1] end
        return makers[n](raw_unpack(out, 1, n))
    end
    vector = vec
    -- A "vector" of one number is the number.
    function vector1(x)
        x = tonumber(x)
        if x == nil then error('vector1 needs a number', 2) end
        return x + 0.0
    end
    vec1 = vector1

    -- The shortest rotation that turns one vector's direction into the other's.
    local function between(a, b)
        local la, lb = #a, #b
        if la == 0.0 or lb == 0.0 then error('quat needs two vectors with a length', 2) end
        a, b = a / la, b / lb
        local d = a.x * b.x + a.y * b.y + a.z * b.z
        if d < -1.0 + 1e-12 then
            -- Opposite: half a turn about any axis across it.
            local axis = cross3(a, math.abs(a.x) < 0.9 and new3(1.0, 0.0, 0.0) or new3(0.0, 1.0, 0.0))
            axis = axis / #axis
            return newq(0.0, axis.x, axis.y, axis.z)
        end
        local c = cross3(a, b)
        local q = newq(1.0 + d, c.x, c.y, c.z)
        return q / #q
    end
    function quat(w, x, y, z)
        if type(w) == 'vector3' and type(x) == 'vector3' and y == nil then return between(w, x) end
        if type(x) == 'vector3' and tonumber(w) and y == nil then
            local len = #x
            if len == 0.0 then error('quat needs an axis with a length', 2) end
            local half = rad(w) / 2
            local s = sin(half) / len
            return newq(cos(half), x.x * s, x.y * s, x.z * s)
        end
        w, x, y, z = tonumber(w), tonumber(x), tonumber(y), tonumber(z)
        if not (w and x and y and z) then error('quat needs four numbers (w, x, y, z), degrees and an axis, or two vectors', 2) end
        return newq(w + 0.0, x + 0.0, y + 0.0, z + 0.0)
    end

    function dot(a, b)
        local size = rawtype(a) == 'table' and sizes[getmetatable(a)]
        if not size or type(a) ~= type(b) then error('dot needs two vectors of one size', 2) end
        local s = a.x * b.x + a.y * b.y
        if size > 2 then s = s + a.z * b.z end
        if size > 3 then s = s + a.w * b.w end
        return s
    end
    -- The opposite rotation.
    function inv(q)
        if type(q) ~= 'quat' then error('inv needs a quat', 2) end
        local d = q.w * q.w + q.x * q.x + q.y * q.y + q.z * q.z
        -- A rotation's length is 1 but for rounding: dividing would only add more of that.
        if d == 0.0 or (d > 1.0 - 1e-12 and d < 1.0 + 1e-12) then d = 1.0 end
        return newq(q.w / d, -q.x / d, -q.y / d, -q.z / d)
    end
    -- From x (a = 0) to y (a = 1) at an even turning speed; quaternions take the shorter way round.
    function slerp(x, y, a)
        local kind, size = type(x), rawtype(x) == 'table' and sizes[getmetatable(x)]
        a = tonumber(a)
        if not size or kind ~= type(y) or a == nil then
            error('slerp needs two vectors of one size, or two quats, and a number', 2)
        end
        if a == 0 then return x elseif a == 1 then return y end
        local lx, ly = #x, #y
        if lx == 0.0 or ly == 0.0 then return x + (y - x) * a end
        local c = dot(x, y) / (lx * ly)
        if kind == 'quat' and c < 0.0 then y, c = y * -1, -c end
        -- The directions turn, the length goes evenly from one to the other.
        local dx, dy = x / lx, y / ly
        local angle = atan(sqrt(math.max(0.0, 1.0 - c * c)), c)
        local s = sin(angle)
        -- The same direction, or opposite ones, which have no one way between them: a straight line.
        if s < 1e-9 then return x + (y - x) * a end
        return (dx * (sin((1 - a) * angle) / s) + dy * (sin(a * angle) / s)) * (lx + (ly - lx) * a)
    end
    -- The rotation of both for quaternions, as FiveM's cross. A quaternion turns the vector after it, and turns the
    -- one before it back.
    function cross(a, b)
        local ka, kb = type(a), type(b)
        if ka == 'vector3' and kb == 'vector3' then return cross3(a, b) end
        if ka == 'vector2' and kb == 'vector2' then return a.x * b.y - a.y * b.x end
        if ka == 'quat' and (kb == 'quat' or kb == 'vector3') then return a * b end
        if ka == 'vector3' and kb == 'quat' then return inv(b) * a end
        error('cross needs two vector3, vector2 or quat values, or a vector3 and a quat', 2)
    end
    -- A zero vector stays as it is.
    function norm(v)
        if not (rawtype(v) == 'table' and sizes[getmetatable(v)]) then error('norm needs a vector', 2) end
        local len = #v
        return len == 0.0 and v or v / len
    end
    -- What #v gives; kept from before #v was the length.
    function vector_length(v)
        if not (rawtype(v) == 'table' and sizes[getmetatable(v)]) then error('vector_length needs a vector', 2) end
        return #v
    end

    -- #v isn't a count, so the last component is.
    function table.unpack(t, i, j)
        local size = rawtype(t) == 'table' and sizes[getmetatable(t)]
        if size then return raw_unpack(t, i or 1, j or size) end
        if j == nil then return raw_unpack(t, i) end
        return raw_unpack(t, i, j)
    end
end

-- Vector arguments, for the sides' preludes. In FiveM a vector given to a native stands for its components, so
-- SetEntityCoords(ped, coords) and CreateVehicle(model, spawn.xyz, spawn.w, true, false) work. `flat(...)` takes
-- vectors apart (and tables with x, y and z, which is what JSON and older scripts have); `flatten(names)` makes the
-- named global functions do it.
local flat, flatten
do
    local raw_unpack, rawget, getmetatable = table.unpack, rawget, getmetatable
    local function is_coords(v)
        return rawtype(v) == 'table' and rawget(v, 'x') ~= nil and rawget(v, 'y') ~= nil
            and (rawget(v, 'z') ~= nil or type(v) == 'vector2')
    end
    function flat(...)
        local out, n = {}, 0
        for i = 1, select('#', ...) do
            local v = select(i, ...)
            if is_coords(v) then
                out[n + 1], out[n + 2] = v.x, v.y
                n = n + 2
                if v.z ~= nil then
                    n = n + 1
                    out[n] = v.z
                end
                if type(v) == 'vector4' then
                    n = n + 1
                    out[n] = v.w
                end
            else
                n = n + 1
                out[n] = v
            end
        end
        return raw_unpack(out, 1, n)
    end
    -- Coordinates come among the first arguments, so those say whether there is anything to take apart.
    local function wrap(f)
        return function(...)
            local a, b, c, d, e = ...
            if rawtype(a) == 'table' or rawtype(b) == 'table' or rawtype(c) == 'table' or rawtype(d) == 'table' or rawtype(e) == 'table' then
                return f(flat(...))
            end
            return f(...)
        end
    end
    function flatten(owner, names)
        for name in names:gmatch('%S+') do
            owner[name] = wrap(owner[name])
        end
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

-- The same, but the thread runs up to its first Wait before this returns.
function Citizen.CreateThreadNow(fn)
    if type(fn) ~= 'function' then error('CreateThreadNow needs a function', 2) end
    N.run_now(fn)
end

-- Returns an id for ClearTimeout.
function Citizen.SetTimeout(ms, fn)
    if type(fn) ~= 'function' then error('SetTimeout needs a function', 2) end
    return N.schedule(fn, tonumber(ms) or 0)
end

function Citizen.ClearTimeout(id)
    id = tointeger(tonumber(id))
    if id and id > 0 then N.unschedule(id) end
end

function Citizen.Trace(s)
    N.log(tostring(s))
end

CreateThread, Wait, CreateThreadNow = Citizen.CreateThread, Citizen.Wait, Citizen.CreateThreadNow
SetTimeout, ClearTimeout = Citizen.SetTimeout, Citizen.ClearTimeout

-- Promises. `promise.new()` makes one; `p:resolve(value)` and `p:reject(reason)` settle it, once. `p:next(done,
-- failed)` runs one of them with the outcome and returns a promise of what that returns. `Citizen.Await(p)` waits
-- for the outcome inside a thread. p.state is 0 until it is settled, then 3 (resolved) or 4 (rejected), and p.value
-- the outcome.
promise = {}
local promise_meta = { __index = {} }
local PENDING, RESOLVED, REJECTED = 0, 3, 4
do
    local pcall, rawget, getmetatable = pcall, rawget, getmetatable
    local methods = promise_meta.__index

    local function thenable(v)
        return rawtype(v) == 'table' and (getmetatable(v) == promise_meta or type(rawget(v, 'next')) == 'function')
    end

    local function settle(p, state, value)
        p.state, p.value = state, value
        local waiting = p.waiting
        p.waiting = nil
        for i = 1, #waiting do waiting[i](state, value) end
    end

    local function resolve(p, value)
        if rawequal(p, value) then return settle(p, REJECTED, "a promise can't wait for itself") end
        if thenable(value) then
            value:next(function(v) resolve(p, v) end, function(e) settle(p, REJECTED, e) end)
        else
            settle(p, RESOLVED, value)
        end
    end

    function promise.new(executor)
        local p = setmetatable({ state = PENDING, waiting = {} }, promise_meta)
        if type(executor) == 'function' then executor(p) end
        return p
    end

    function methods:resolve(value)
        if self.state == PENDING and not self.decided then
            self.decided = true
            resolve(self, value)
        end
        return self
    end

    function methods:reject(reason)
        if self.state == PENDING and not self.decided then
            self.decided = true
            settle(self, REJECTED, reason)
        end
        return self
    end

    methods.next = function(self, done, failed)
        local out = promise.new()
        local function run(state, value)
            local f = done
            if state == REJECTED then f = failed end
            if type(f) ~= 'function' then
                if state == REJECTED then return out:reject(value) end
                return out:resolve(value)
            end
            local ok, r = pcall(f, value)
            if ok then out:resolve(r) else out:reject(r) end
        end
        if self.state == PENDING then
            self.waiting[#self.waiting + 1] = run
        else
            run(self.state, self.value)
        end
        return out
    end

    -- All of a list's outcomes, in its order, or the first failure.
    function promise.all(list)
        local out, results, left = promise.new(), {}, #list
        if left == 0 then return out:resolve(results) end
        for i = 1, #list do
            list[i]:next(function(v)
                results[i] = v
                left = left - 1
                if left == 0 then out:resolve(results) end
            end, function(e) out:reject(e) end)
        end
        return out
    end

    -- The first of a list to be settled.
    function promise.first(list)
        local out = promise.new()
        for i = 1, #list do
            list[i]:next(function(v) out:resolve(v) end, function(e) out:reject(e) end)
        end
        return out
    end

    -- fn, which returns a promise, over a list's items one after the other.
    function promise.map(list, fn)
        local out, results = promise.new(), {}
        local function from(i)
            -- Items that are settled at once go on in this loop, so a long list doesn't call itself deeper and deeper.
            while i <= #list do
                local ok, p = pcall(fn, list[i])
                if not ok then return out:reject(p) end
                local here, settled = true, false
                if thenable(p) then
                    p:next(function(v)
                        results[i] = v
                        if here then settled = true else from(i + 1) end
                    end, function(e) out:reject(e) end)
                else
                    results[i], settled = p, true
                end
                here = false
                if not settled then return end
                i = i + 1
            end
            out:resolve(results)
        end
        from(1)
        return out
    end

    -- Waits until p is settled. Returns its value, or raises its reason.
    function Citizen.Await(p)
        if not thenable(p) then error('Await needs a promise', 2) end
        local me, main = running()
        if main then
            error('Await can only be called inside a thread (Citizen.CreateThread, an event or command handler)', 2)
        end
        local state, value = PENDING, nil
        p:next(function(v)
            state, value = RESOLVED, v
            N.wake(me)
        end, function(e)
            state, value = REJECTED, e
            N.wake(me)
        end)
        while state == PENDING do yield(math.maxinteger) end
        if state == REJECTED then error(value, 0) end
        return value
    end
end

-- Functions of the other side of the network (netref.rs). `pending` gives a call its promise and what settles it;
-- `answer` runs a function the other side called and hands `reply` its outcome.
local remote = {}
do
    local pcall = pcall
    function remote.pending()
        local p = promise.new()
        return p, function(ok, value)
            if ok then p:resolve(value) else p:reject(value) end
        end
    end
    function remote.answer(fn, reply, ...)
        reply(pcall(fn, ...))
    end

    -- Calls into other resources whose function waits: the calling thread waits for it, as in FiveM. `waiting` gives a
    -- call its box and what fills it.
    local unpack, isyieldable = table.unpack, coroutine.isyieldable
    function remote.waiting()
        local box = {}
        return box, function(...)
            box.n, box.out = select('#', ...), { ... }
            if box.thread then N.wake(box.thread) end
        end
    end
    -- How a call stands (lib.rs, CALL_DONE and the others), then what it has.
    local function own(fn, ...) return fn(...) end
    local function finish(stands, ...)
        if stands == 0 then return ... end
        if stands == 2 then return own(...) end
        local box = ...
        box.thread = running()
        while not box.out do yield(math.maxinteger) end
        if not box.out[1] then error(box.out[2], 0) end
        return unpack(box.out, 2, box.n)
    end
    function remote.export(res, name, ...)
        return finish(N.call_export(res, name, isyieldable(), ...))
    end
    function remote.caller(call)
        return function(...) return finish(call(isyieldable(), ...)) end
    end
end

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

-- Commands and convars. RegisterCommand returns an id for UnregisterCommand.
function RegisterCommand(name, fn, restricted)
    if type(fn) ~= 'function' then error('RegisterCommand needs a function', 2) end
    return N.register_command(tostring(name), fn, restricted and true or false)
end

function UnregisterCommand(id)
    id = tointeger(tonumber(id))
    if id and id > 0 then N.unregister_command(id) end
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

-- A part of a script as its own entry in a `profiler` recording. Entries end with the call or thread step they began in.
function ProfilerEnterScope(name)
    N.profiler_enter(tostring(name))
end
ProfilerExitScope = N.profiler_exit
ProfilerIsRecording = N.profiler_on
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
                -- FiveM always leaves the first argument out, so its scripts also write `exports.other[name](nil, ...)`.
                return function(...)
                    if select('#', ...) > 0 and (rawequal((...), target) or (...) == nil) then
                        return remote.export(res, fname, select(2, ...))
                    end
                    return remote.export(res, fname, ...)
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

-- `type` for the sides' preludes is Lua's own: to them a vector is a table with x, y and z.
return { bag = bag, type = rawtype, vector_metas = vector_metas, remote = remote, flat = flat, packed = packed, flatten = flatten }
