-- SixM stock chat, server side.
--
-- Players' typed lines arrive as `_chat:messageEntered` (the SixM server hands them here while this
-- resource runs). Hooks may change, reroute or cancel a line, then `chatMessage` runs for other resources,
-- and a line nobody canceled goes to players as `chat:addMessage`.

local MAX_TEXT = 512
local MAX_HOOKS = 64

local hooks = {}  -- { resource = name, fn = function(source, message, hookRef) }
local modes = {}  -- name -> { displayName, color, seObject, cb, resource }

local function trimmed(text)
    text = tostring(text or '')
    if #text > MAX_TEXT then text = text:sub(1, MAX_TEXT) end
    return text
end

local function copy(t)
    if type(t) ~= 'table' then return t end
    local out = {}
    for k, v in pairs(t) do out[k] = copy(v) end
    return out
end

-- A message as players get it: a table with args, and optionally color, template and multiline.
local function normalize(message)
    if type(message) == 'string' then return { args = { trimmed(message) } } end
    if type(message) ~= 'table' then return nil end
    local m = copy(message)
    if type(m.args) ~= 'table' then m.args = {} end
    for i, a in ipairs(m.args) do m.args[i] = trimmed(a) end
    if m.template ~= nil then m.template = trimmed(m.template) end
    return m
end

local function targets(routing)
    if routing == nil or routing == -1 then return { -1 } end
    if type(routing) == 'number' or type(routing) == 'string' then return { tonumber(routing) } end
    local out, seen = {}, {}
    for _, id in pairs(routing) do
        id = tonumber(id)
        if id and not seen[id] then
            seen[id] = true
            out[#out + 1] = id
        end
    end
    return out
end

-- With a security object, only to those of them who have it.
local function deliver(routing, message, seObject)
    local ids = targets(routing)
    if seObject ~= nil then
        local all, asked = false, {}
        for _, id in ipairs(ids) do
            if id == -1 then all = true end
            asked[id] = true
        end
        ids = {}
        for _, id in ipairs(GetPlayers()) do
            id = tonumber(id)
            if (all or asked[id]) and IsPlayerAceAllowed(id, tostring(seObject)) then ids[#ids + 1] = id end
        end
    end
    for _, id in ipairs(ids) do
        if id == -1 or GetPlayerName(id) then
            TriggerClientEvent('chat:addMessage', id, message)
        end
    end
end

-- exports.chat:addMessage(target, message): target is a player's server ID or -1 for everyone.
exports('addMessage', function(target, message)
    local m = normalize(message)
    if not m then error('addMessage(target, message): message must be a string or a table', 2) end
    deliver(target, m)
end)

-- exports.chat:registerMessageHook(function(source, outMessage, hookRef) ... end)
exports('registerMessageHook', function(fn)
    if type(fn) ~= 'function' then error('registerMessageHook needs a function', 2) end
    if #hooks >= MAX_HOOKS then error(('at most %d message hooks'):format(MAX_HOOKS), 2) end
    hooks[#hooks + 1] = { resource = GetInvokingResource() or GetCurrentResourceName(), fn = fn }
end)

-- exports.chat:registerMode({ name, displayName, color, seObject, cb = function(source, message, cbs) end })
-- The game's chat box has no mode picker yet, so a mode is used by a client script that sends a line with
-- `TriggerServerEvent('chat:sendInMode', name, text)`. Its callback runs like a message hook. With a `seObject`,
-- only players who have that ACE object may use the mode and read its lines.
exports('registerMode', function(mode)
    if type(mode) ~= 'table' or type(mode.name) ~= 'string' or mode.name == '' then
        error('registerMode needs a table with a name', 2)
    end
    modes[mode.name] = {
        displayName = mode.displayName, color = mode.color, seObject = mode.seObject, cb = mode.cb,
        resource = GetInvokingResource() or GetCurrentResourceName(),
    }
    return true
end)

exports('unregisterMode', function(name)
    modes[tostring(name)] = nil
end)

-- Hooks and modes go away with the resource that registered them.
AddEventHandler('onResourceStop', function(name)
    for i = #hooks, 1, -1 do
        if hooks[i].resource == name then table.remove(hooks, i) end
    end
    for k, m in pairs(modes) do
        if m.resource == name then modes[k] = nil end
    end
end)

local function route(src, author, color, text, mode)
    local message = { color = color, multiline = true, args = { author, text } }
    local state = { canceled = false, routing = -1, seObject = mode and mode.seObject }
    local ref = {
        updateMessage = function(m)
            if type(m) ~= 'table' then return end
            for k, v in pairs(m) do message[k] = copy(v) end
        end,
        cancel = function() state.canceled = true end,
        setSeObject = function(o) state.seObject = o end,
        setRouting = function(r) state.routing = r end,
    }
    if mode and mode.cb then
        local ok, err = pcall(mode.cb, src, message, ref)
        if not ok then print(('mode %s failed: %s'):format(tostring(mode.displayName), err)) end
        if state.canceled then return end
    end
    for _, h in ipairs(hooks) do
        local ok, err = pcall(h.fn, src, message, ref)
        if not ok then print(('message hook from %s failed: %s'):format(h.resource, err)) end
        if state.canceled then return end
    end
    if TriggerEvent('chatMessage', src, author, text) then return end -- a handler called CancelEvent
    local m = normalize(message)
    if m then deliver(state.routing, m, state.seObject) end
end

-- A typed line, as FiveM's chat client sends it: (author, color, message).
RegisterNetEvent('_chat:messageEntered', function(author, color, text)
    local src = source
    if type(text) ~= 'string' or text == '' then return end
    -- The author is the player's own name, whatever the client claims.
    author = GetPlayerName(src) or tostring(author)
    if type(color) ~= 'table' then color = { 255, 255, 255 } end
    route(src, author, color, trimmed(text), nil)
end)

-- SixM: a client script may send a line in a registered mode.
RegisterNetEvent('chat:sendInMode', function(modeName, text)
    local src = source
    local mode = modes[tostring(modeName)]
    if not mode or type(text) ~= 'string' or text == '' then return end
    if mode.seObject ~= nil and not IsPlayerAceAllowed(src, tostring(mode.seObject)) then return end
    route(src, GetPlayerName(src) or '?', { 255, 255, 255 }, trimmed(text), mode)
end)

-- `say Hi, everybody!` in the server console speaks in the chat as "console". A player needs command.say.
RegisterCommand('say', function(_, _, raw)
    local text = trimmed(raw:gsub('^%s*%S+%s*', '', 1))
    if text ~= '' then deliver(-1, { args = { 'console', text } }) end
end, true)
