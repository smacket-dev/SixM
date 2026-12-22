-- SixM stock admin menu, server side.
--
-- The server decides everything: the menu on a player's screen only asks. Every request is checked against
-- the server's access list (IsPlayerAceAllowed, `adminmenu.<action>`), checked again for its target and
-- arguments, and written to the audit log (SixM.AuditLog, the dashboard's Audit page), allowed or not.
-- The roles grant these objects by default (docs/sixm/admin-menu.md): moderators look, move, freeze, warn,
-- kick, ban and take screenshots; admins and the host do everything. Only moves made here are exempt from the cheat checks
-- (SixM.ExemptPlayerMovement), and only for as long as they take.

local RES = GetCurrentResourceName()

-- Every action, and whether it acts on another player.
local ACTIONS = {
    spectate = true, ['goto'] = true, bring = true, heal = true, revive = true, freeze = true,
    warn = true, kick = true, ban = true, screenshot = true,
    noclip = false, announce = false, weather = false, time = false,
}
local ORDER = { 'spectate', 'goto', 'bring', 'heal', 'revive', 'freeze', 'noclip', 'warn', 'kick', 'ban', 'screenshot', 'announce', 'weather', 'time' }

-- Weather names the menu offers (GTA VI names; the game ignores ones it doesn't have and says so).
local WEATHER = { 'CLEAR', 'EXTRASUNNY', 'CLOUDS', 'OVERCAST', 'RAIN', 'THUNDER', 'FOGGY', 'SMOG', 'CLEARING' }
local WEATHER_OK = {}
for _, w in ipairs(WEATHER) do WEATHER_OK[w] = true end

local MAX_TEXT = 200          -- reasons and announcements, in bytes
local TELEPORT_GRACE = 10     -- seconds the cheat checks leave a teleported player alone
local NOCLIP_GRACE = 10       -- seconds per noclip renewal (renewed every NOCLIP_RENEW_MS)
local NOCLIP_RENEW_MS = 4000
local RATE_WINDOW_MS, RATE_MAX = 10000, 20  -- requests per admin

local noclip = {}   -- server ID -> true while that admin flies
local frozen = {}   -- server ID -> true while frozen by the menu
local spent = {}    -- server ID -> { since, count }

local function name(id)
    return GetPlayerName(id) or ('#' .. tostring(id))
end

local function exists(id)
    return id ~= nil and GetPlayerName(id) ~= nil
end

local function allowed(src, what)
    return IsPlayerAceAllowed(src, 'adminmenu.' .. what)
end

-- Plain one-line text: no control characters or quotes (it may end up in a console line), at most MAX_TEXT.
local function clean(text)
    text = tostring(text or ''):gsub('[%c"]', ' '):gsub('%s+', ' ')
    text = text:match('^%s*(.-)%s*$')
    if #text > MAX_TEXT then text = text:sub(1, MAX_TEXT) end
    return text
end

local function audit(src, action, outcome, detail)
    SixM.AuditLog(src, action, outcome, detail)
end

local function reply(src, ok, message, extra)
    local r = extra or {}
    r.ok, r.message = ok, message
    TriggerClientEvent('adminmenu:result', src, r)
end

local function rights(src)
    local r = {}
    for _, a in ipairs(ORDER) do r[a] = allowed(src, a) end
    return r
end

local function sixmId(id)
    return GetPlayerIdentifierByType(id, 'sixm')
end

local function warnings(id)
    local key = sixmId(id)
    return key and GetResourceKvpInt('warns:' .. key) or 0
end

-- What the player list shows. Addresses never leave the server.
local function players()
    local out = {}
    for _, s in ipairs(GetPlayers()) do
        local id = tonumber(s)
        local ped = GetPlayerPed(id)
        local p = GetEntityCoords(ped)
        local health = GetEntityHealth(ped)
        local key = sixmId(id) or ''
        out[#out + 1] = {
            id = id, name = name(id), health = health, armour = GetPedArmour(ped), dead = health <= 0,
            bucket = GetPlayerRoutingBucket(id), x = p.x, y = p.y, z = p.z,
            identifier = key, warnings = warnings(id), frozen = frozen[id] == true, noclip = noclip[id] == true,
        }
    end
    table.sort(out, function(a, b) return a.id < b.id end)
    return out
end

local function world()
    return { weather = GlobalState.adminWeather, time = GlobalState.adminTime, weathers = WEATHER }
end

-- At most RATE_MAX requests in RATE_WINDOW_MS per admin; refusals beyond that aren't audited one by one.
local function rate(src)
    local now = GetGameTimer()
    local r = spent[src]
    if not r or now - r.since >= RATE_WINDOW_MS then
        r = { since = now, count = 0 }
        spent[src] = r
    end
    r.count = r.count + 1
    if r.count == RATE_MAX + 1 then
        audit(src, 'rate-limited', 'denied', ('more than %d menu requests in %d s'):format(RATE_MAX, RATE_WINDOW_MS // 1000))
    end
    return r.count <= RATE_MAX
end

local function setNoclip(src, on)
    noclip[src] = on or nil
    SixM.ExemptPlayerMovement(src, on and NOCLIP_GRACE or 0)
    TriggerClientEvent('adminmenu:noclip', src, on)
end

local function setFrozen(id, on)
    frozen[id] = on or nil
    Player(id).state:set('adminFrozen', on or nil, true)
end

local function teleport(who, to)
    local p = GetEntityCoords(GetPlayerPed(to))
    local bucket = GetPlayerRoutingBucket(to)
    if GetPlayerRoutingBucket(who) ~= bucket then SetPlayerRoutingBucket(who, bucket) end
    SixM.ExemptPlayerMovement(who, TELEPORT_GRACE)
    TriggerClientEvent('adminmenu:teleport', who, p.x, p.y, p.z)
    return p
end

-- action -> function(src, target, args): ok, message, detail for the audit log.
local run = {}

function run.spectate(src, target)
    if target == src then return false, 'You can\'t spectate yourself.' end
    TriggerClientEvent('adminmenu:spectate', src, target, name(target))
    return true, ('Spectating %s.'):format(name(target)), ('spectate #%d %q'):format(target, name(target))
end

run['goto'] = function(src, target)
    local p = teleport(src, target)
    return true, ('Went to %s.'):format(name(target)), ('to #%d %q at %.0f %.0f %.0f'):format(target, name(target), p.x, p.y, p.z)
end

function run.bring(src, target)
    local p = teleport(target, src)
    TriggerClientEvent('adminmenu:notice', target, ('%s brought you to them.'):format(name(src)))
    return true, ('Brought %s.'):format(name(target)), ('#%d %q to %.0f %.0f %.0f'):format(target, name(target), p.x, p.y, p.z)
end

function run.heal(src, target)
    local ped = GetPlayerPed(target)
    if GetEntityHealth(ped) <= 0 then return false, ('%s is dead: revive them instead.'):format(name(target)) end
    SetEntityHealth(ped, 200)
    TriggerClientEvent('adminmenu:healed', target, name(src))
    return true, ('Healed %s.'):format(name(target)), ('#%d %q'):format(target, name(target))
end

function run.revive(src, target)
    if GetEntityHealth(GetPlayerPed(target)) > 0 then return false, ('%s is alive.'):format(name(target)) end
    SixM.RevivePlayer(target)
    TriggerClientEvent('adminmenu:revived', target, name(src))
    return true, ('Revived %s.'):format(name(target)), ('#%d %q'):format(target, name(target))
end

function run.freeze(src, target, args)
    local on = args.on
    if on == nil then on = not frozen[target] end
    on = on == true
    setFrozen(target, on)
    TriggerClientEvent('adminmenu:notice', target, on and ('%s froze you.'):format(name(src)) or 'You can move again.')
    return true, ('%s %s.'):format(on and 'Froze' or 'Unfroze', name(target)), ('%s #%d %q'):format(on and 'on' or 'off', target, name(target))
end

function run.noclip(src, _, args)
    local on = args.on
    if on == nil then on = not noclip[src] end
    on = on == true
    setNoclip(src, on)
    return true, on and 'Noclip on. W/S move, A/D turn, Space/Ctrl up and down, Shift faster.' or 'Noclip off.', on and 'on' or 'off'
end

function run.warn(src, target, args)
    local reason = clean(args.reason)
    if reason == '' then return false, 'Give a reason for the warning.' end
    local key = sixmId(target)
    local count = 0
    if key then
        count = GetResourceKvpInt('warns:' .. key) + 1
        SetResourceKvpInt('warns:' .. key, count)
        SetResourceKvp(('warn:%s:%d'):format(key, count), ('%d\t%s\t%s'):format(os.time(), name(src), reason))
    end
    TriggerClientEvent('adminmenu:warned', target, name(src), reason)
    return true, ('Warned %s (%d warnings).'):format(name(target), count), ('#%d %q %s: %s (warning %d)'):format(target, name(target), key or '', reason, count)
end

function run.kick(src, target, args)
    local reason = clean(args.reason)
    local tell = reason ~= '' and ('Kicked by %s: %s'):format(name(src), reason) or ('Kicked by %s'):format(name(src))
    local who = name(target)
    DropPlayer(target, tell)
    return true, ('Kicked %s.'):format(who), ('#%d %q %s: %s'):format(target, who, sixmId(target) or '', reason)
end

function run.ban(src, target, args)
    local length = tostring(args.length or ''):lower()
    if not (length == 'perm' or length:match('^%d+[mhdw]$')) then
        return false, 'The length is perm or a number with m, h, d or w (30m, 12h, 7d, 2w).'
    end
    local reason = clean(args.reason)
    if reason == '' then return false, 'Give a reason for the ban.' end
    local who, key = name(target), sixmId(target) or ''
    -- The server's own ban list (docs/sixm/admin.md): by the player's sixm: identifier, enforced at admission.
    ExecuteCommand(('ban %d %s "%s (by %s)"'):format(target, length, reason, clean(name(src))))
    return true, ('Banned %s (%s).'):format(who, length), ('#%d %q %s %s: %s'):format(target, who, key, length, reason)
end

-- SixM v0.6: the server's own screenshot command (docs/sixm/screenshots.md): the player's game shows a notice,
-- sends the picture, and it appears on the dashboard's Screenshots page with its own audit record.
function run.screenshot(src, target, args)
    local reason = clean(args.reason)
    local who = name(target)
    local by = clean(name(src))
    ExecuteCommand(('screenshot %d "%s(by %s)"'):format(target, reason ~= '' and (reason .. ' ') or '', by))
    return true, ('Asked %s for a screenshot; see the dashboard\'s Screenshots page.'):format(who), ('#%d %q %s: %s'):format(target, who, sixmId(target) or '', reason)
end

function run.announce(src, _, args)
    local text = clean(args.text)
    if text == '' then return false, 'The announcement is empty.' end
    TriggerClientEvent('adminmenu:announce', -1, name(src), text)
    return true, 'Announced.', text
end

function run.weather(_, _, args)
    local w = tostring(args.weather or ''):upper()
    if w == 'RESET' then
        GlobalState:set('adminWeather', nil, true)
        return true, 'Weather back to normal.', 'reset'
    end
    if not WEATHER_OK[w] then return false, ('%s is not a weather the menu offers.'):format(w) end
    GlobalState:set('adminWeather', w, true)
    return true, ('Weather set to %s for everyone.'):format(w), w
end

function run.time(_, _, args)
    if args.reset == true then
        GlobalState:set('adminTime', nil, true)
        return true, 'Time back to normal.', 'reset'
    end
    local h, m = math.tointeger(tonumber(args.hour)), math.tointeger(tonumber(args.minute or 0))
    if not h or not m or h < 0 or h > 23 or m < 0 or m > 59 then return false, 'The time is an hour 0-23 and a minute 0-59.' end
    local t = ('%02d:%02d'):format(h, m)
    GlobalState:set('adminTime', t, true)
    return true, ('Time set to %s for everyone.'):format(t), t
end

RegisterNetEvent('adminmenu:open', function()
    local src = source
    if not allowed(src, 'open') then
        audit(src, 'open', 'denied', 'needs adminmenu.open')
        reply(src, false, 'You may not use the admin menu.')
        return
    end
    audit(src, 'open', 'ok', '')
    TriggerClientEvent('adminmenu:opened', src, { rights = rights(src), players = players(), world = world(), me = src })
end)

RegisterNetEvent('adminmenu:players', function()
    local src = source
    if not allowed(src, 'open') or not rate(src) then return end
    TriggerClientEvent('adminmenu:players', src, players())
end)

RegisterNetEvent('adminmenu:action', function(action, target, args)
    local src = source
    action = type(action) == 'string' and action or ''
    if ACTIONS[action] == nil then
        audit(src, 'unknown', 'denied', ('asked for %q'):format(clean(action)))
        return
    end
    if not rate(src) then
        reply(src, false, 'Too many requests: wait a few seconds.')
        return
    end
    if type(args) ~= 'table' then args = {} end
    local tid = math.tointeger(tonumber(target))
    local what = ACTIONS[action] and ('#%s %q'):format(tostring(tid), tid and name(tid) or '?') or ''
    if not allowed(src, 'open') or not allowed(src, action) then
        audit(src, action, 'denied', ('needs adminmenu.%s %s'):format(action, what))
        reply(src, false, ('You may not %s.'):format(action == 'goto' and 'go to players' or action))
        return
    end
    if ACTIONS[action] and not exists(tid) then
        audit(src, action, 'failed', ('no player %s'):format(tostring(target)))
        reply(src, false, 'That player has left.')
        return
    end
    local ok, message, detail = run[action](src, tid, args)
    audit(src, action, ok and 'ok' or 'failed', detail or (ok and '' or message))
    reply(src, ok, message, { action = action, players = players(), world = world() })
end)

-- A player whose client script (re)started hears its frozen state and noclip again.
RegisterNetEvent('adminmenu:hello', function()
    local src = source
    if noclip[src] and allowed(src, 'noclip') then
        setNoclip(src, true)
    end
end)

-- Noclip lasts only while the admin still holds the right; the exemption is renewed a little at a time.
CreateThread(function()
    while true do
        Wait(NOCLIP_RENEW_MS)
        for id in pairs(noclip) do
            if not exists(id) then
                noclip[id] = nil
            elseif not allowed(id, 'noclip') then
                audit(id, 'noclip', 'denied', 'right taken away while flying: noclip off')
                setNoclip(id, false)
            else
                SixM.ExemptPlayerMovement(id, NOCLIP_GRACE)
            end
        end
    end
end)

AddEventHandler('playerDropped', function()
    local src = source
    noclip[src], frozen[src], spent[src] = nil, nil, nil
end)

AddEventHandler('onResourceStop', function(res)
    if res ~= RES then return end
    for id in pairs(frozen) do Player(id).state:set('adminFrozen', nil, true) end
    for id in pairs(noclip) do SixM.ExemptPlayerMovement(id, 0) end
end)
