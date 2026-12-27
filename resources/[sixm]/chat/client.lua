-- SixM stock chat, client side.
--
-- The game's chat list shows plain text, so messages are rendered here: a template's {0}, {1}... take the
-- message's args, HTML tags and ^0-^9 colour codes are dropped, and a multiline message keeps its lines.

local MAX_LINES = 8
local DEFAULT_TEMPLATE = '{0}: {1}'
local templates = {}   -- id -> template text (chat:addTemplate)
local suggestions = {} -- name -> { name, help, params }

local entities = { ['&lt;'] = '<', ['&gt;'] = '>', ['&quot;'] = '"', ['&#39;'] = "'", ['&nbsp;'] = ' ', ['&amp;'] = '&' }

local function plain(text)
    text = tostring(text or '')
    text = text:gsub('<[Bb][Rr]%s*/?>', '\n')
    text = text:gsub('<[^>]*>', '')
    text = text:gsub('&[#%w]+;', function(e) return entities[e] or e end)
    text = text:gsub('%^%d', '')
    return text
end

-- Renders a message table into the text lines a player sees.
local function render(message)
    local args = message.args or {}
    local template = message.template
    if template and templates[template] then template = templates[template] end
    if template == nil then
        if #args <= 1 then template = '{0}' else template = DEFAULT_TEMPLATE end
        if #args > 1 and (args[1] == nil or args[1] == '') then template = '{1}' end
    end
    local text = tostring(template):gsub('{(%d+)}', function(i)
        local v = args[tonumber(i) + 1]
        if v == nil then return '' end
        return tostring(v)
    end)
    text = plain(text)
    local lines = {}
    if message.multiline then
        for line in (text .. '\n'):gmatch('([^\n]*)\n') do
            if line ~= '' then lines[#lines + 1] = line end
            if #lines >= MAX_LINES then break end
        end
    else
        lines[1] = (text:gsub('\n', ' '))
    end
    return lines
end

local function show(message)
    if type(message) == 'string' then message = { args = { message } } end
    if type(message) ~= 'table' then return end
    for _, line in ipairs(render(message)) do
        SixM.ChatLine(line)
    end
end

RegisterNetEvent('chat:addMessage', function(message)
    show(message)
end)

-- Deprecated in FiveM, still used by many resources: (author, color, text).
RegisterNetEvent('chatMessage', function(author, color, text)
    if text == nil then
        show({ args = { author } })
    else
        show({ color = color, args = { author, text } })
    end
end)

RegisterNetEvent('chat:addTemplate', function(id, html)
    if type(id) == 'string' and id ~= '' then templates[id] = tostring(html or '') end
end)

local function addSuggestion(name, help, params)
    if type(name) ~= 'string' or name == '' then return end
    if name:sub(1, 1) ~= '/' then name = '/' .. name end
    suggestions[name] = { name = name, help = tostring(help or ''), params = type(params) == 'table' and params or {} }
end

RegisterNetEvent('chat:addSuggestion', addSuggestion)

RegisterNetEvent('chat:addSuggestions', function(list)
    if type(list) ~= 'table' then return end
    for _, s in ipairs(list) do
        if type(s) == 'table' then addSuggestion(s.name, s.help, s.params) end
    end
end)

RegisterNetEvent('chat:removeSuggestion', function(name)
    if type(name) ~= 'string' then return end
    if name:sub(1, 1) ~= '/' then name = '/' .. name end
    suggestions[name] = nil
end)

-- The game's chat list can't be emptied by scripts yet; SixM logs the request instead.
RegisterNetEvent('chat:clear', function()
    print('chat:clear: the game chat list keeps its lines (not supported yet)')
end)

exports('addMessage', show)
exports('addSuggestion', addSuggestion)
-- SixM: the suggestions resources gave, for a resource that draws its own help.
exports('getSuggestions', function()
    local out = {}
    for _, s in pairs(suggestions) do out[#out + 1] = s end
    table.sort(out, function(a, b) return a.name < b.name end)
    return out
end)

-- SixM: `/help` lists the suggestions (the game's chat has no suggestion popup).
RegisterCommand('help', function(_, args)
    local filter = args[1] and ('/' .. args[1]:gsub('^/', '')) or nil
    local n = 0
    local names = {}
    for name in pairs(suggestions) do names[#names + 1] = name end
    table.sort(names)
    for _, name in ipairs(names) do
        local s = suggestions[name]
        if not filter or name == filter then
            local params = {}
            for _, p in ipairs(s.params) do params[#params + 1] = '[' .. tostring(p.name or '?') .. ']' end
            SixM.ChatLine(name .. (#params > 0 and (' ' .. table.concat(params, ' ')) or '') .. (s.help ~= '' and (' - ' .. s.help) or ''))
            n = n + 1
            if n >= 20 then break end
        end
    end
    if n == 0 then SixM.ChatLine('no commands to show') end
end, false)

-- Typing: T (rebind it in F8 > Settings > Server key bindings) opens SixM's text box. A line that starts with / runs
-- as a command, here if a client script has it, else on the server.
local typing = false
RegisterCommand('chat', function()
    if typing then return end
    typing = true
    DisplayOnscreenKeyboard(1, 'Chat: a message, or /command', '', '', '', '', '', 256)
    CreateThread(function()
        while UpdateOnscreenKeyboard() == 0 do Wait(0) end
        local text = UpdateOnscreenKeyboard() == 1 and GetOnscreenKeyboardResult() or ''
        typing = false
        text = text:match('^%s*(.-)%s*$')
        if text:sub(1, 1) == '/' then
            if #text > 1 then ExecuteCommand(text:sub(2)) end
        elseif text ~= '' then
            TriggerServerEvent('_chat:messageEntered', GetPlayerName(PlayerId()), { 255, 255, 255 }, text)
        end
    end)
end, false)
RegisterKeyMapping('chat', 'Chat', 'keyboard', 'T')
