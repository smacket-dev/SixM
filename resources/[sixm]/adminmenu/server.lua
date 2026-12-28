-- SixM stock admin menu, server side.
--
-- The server decides everything: the menu on a player's screen only asks. Every request is checked against
-- the server's access list (IsPlayerAceAllowed, `adminmenu.<action>`), checked again for its target and
-- arguments, and written to the audit log (SixM.AuditLog, the dashboard's Audit page), allowed or not.
-- The roles grant these objects by default (docs/sixm/admin-menu.md): moderators look, move, freeze, warn,
-- kick, ban, take screenshots, use the players' records and answer who asks for the allowlist; admins and the host
-- do everything. Notes, warnings, kicks and bans go on the server's player records (docs/sixm/player-records.md),
-- under the name of the moderator. Only moves made here are exempt from the cheat checks
-- (SixM.ExemptPlayerMovement), and only for as long as they take.

local RES = GetCurrentResourceName()

-- Every action, and whom it acts on: 'here' is a player on the server, 'record' anyone the server has a record of.
local ACTIONS = {
    spectate = 'here', ['goto'] = 'here', bring = 'here', heal = 'here', revive = 'here', freeze = 'here',
    kick = 'here', screenshot = 'here', warn = 'record', ban = 'record', note = 'record',
    noclip = false, announce = false, weather = false, time = false, undo = false, allowlist = false,
}
local ORDER = { 'records', 'note', 'undo', 'allowlist', 'spectate', 'goto', 'bring', 'heal', 'revive', 'freeze', 'noclip', 'warn', 'kick', 'ban', 'screenshot', 'announce', 'weather', 'time' }

-- Weather names the menu offers (GTA VI names; the game ignores ones it doesn't have and says so).
local WEATHER = { 'CLEAR', 'EXTRASUNNY', 'CLOUDS', 'OVERCAST', 'RAIN', 'THUNDER', 'FOGGY', 'SMOG', 'CLEARING' }
local WEATHER_OK = {}
for _, w in ipairs(WEATHER) do WEATHER_OK[w] = true end

local MAX_TEXT = 200          -- reasons and announcements, in bytes
local MAX_NOTE = 500          -- notes, in bytes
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

-- Plain one-line text: no control characters or quotes (it may end up in a console line), at most `max` bytes, cut
-- between characters.
local function clean(text, max)
    max = max or MAX_TEXT
    text = tostring(text or ''):gsub('[%c"]', ' '):gsub('%s+', ' ')
    text = text:match('^%s*(.-)%s*$')
    if #text > max then
        while max > 0 and (text:byte(max + 1) or 0) & 0xC0 == 0x80 do max = max - 1 end
        text = text:sub(1, max)
    end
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

-- Whom a request names: a server ID, or the identifier of someone who may be away. `id` is nil for one who is.
local function person(target)
    local id = math.tointeger(tonumber(target))
    if id then
        return exists(id) and { id = id, key = sixmId(id) or '', name = name(id) } or nil
    end
    if type(target) ~= 'string' or not target:match('^sixm:%x+$') or #target ~= 45 then return nil end
    local r = SixM.GetPlayerRecord(target)
    return r and { id = r.source, key = r.identifier, name = r.name, warnings = r.warnings } or nil
end

-- What the server says when this resource lost the access it needs (docs/sixm/admin-menu.md).
local REFUSED = 'The server doesn\'t let the admin menu do that. Its owner can: see resource.adminmenu in the admin menu guide.'

local NO_KEY = 'That player has no proven identifier, so nothing can be kept about them.'

-- What the player list shows. Addresses never leave the server.
local function players()
    local out = {}
    local here = GetPlayers()
    local warned = {}
    for _, r in ipairs(SixM.FindPlayers('', math.max(#here, 1)) or {}) do
        if r.source then warned[r.source] = r.warnings end
    end
    for _, s in ipairs(here) do
        local id = tonumber(s)
        local ped = GetPlayerPed(id)
        local p = GetEntityCoords(ped)
        local health = GetEntityHealth(ped)
        local key = sixmId(id) or ''
        out[#out + 1] = {
            id = id, name = name(id), health = health, armour = GetPedArmour(ped), dead = health <= 0,
            bucket = GetPlayerRoutingBucket(id), x = p.x, y = p.y, z = p.z,
            identifier = key, warnings = warned[id] or 0, frozen = frozen[id] == true, noclip = noclip[id] == true,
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

-- What a refusal calls an action, where its name isn't the words for it.
local MAY_NOT = { ['goto'] = 'go to players', note = 'add notes', undo = 'undo entries', allowlist = 'answer allowlist requests' }

-- action -> function(src, target, args, who): ok, message, detail for the audit log.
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

-- `who` is what person() found.
function run.warn(src, _, args, who)
    local reason = clean(args.reason)
    if reason == '' then return false, 'Give a reason for the warning.' end
    if who.key == '' then return false, NO_KEY end
    local r = SixM.GetPlayerRecord(who.key)
    local count = (r and r.warnings or 0) + 1
    if not SixM.WarnPlayer(who.id or who.key, reason, name(src)) then return false, REFUSED end
    -- The server shows it in the player's game until they confirm it, now or at their next visit.
    return true, ('Warned %s (%d warnings).%s'):format(who.name, count, who.id and '' or ' They see it when they next join.'),
        ('%q %s: %s (warning %d)'):format(who.name, who.key, reason, count)
end

function run.kick(src, target, args, who)
    local reason = clean(args.reason)
    if not SixM.KickPlayer(target, reason, name(src)) then return false, REFUSED end
    return true, ('Kicked %s.'):format(who.name), ('#%d %q %s: %s'):format(target, who.name, who.key, reason)
end

function run.ban(src, _, args, who)
    local length = tostring(args.length or ''):lower()
    if not (length == 'perm' or length:match('^%d+[mhdw]$')) then
        return false, 'The length is perm or a number with m, h, d or w (30m, 12h, 7d, 2w).'
    end
    local reason = clean(args.reason)
    if reason == '' then return false, 'Give a reason for the ban.' end
    -- The server's own ban list (docs/sixm/admin.md): by the player's sixm: identifier, enforced at admission.
    if not SixM.BanPlayer(who.id or who.key, length, reason, name(src)) then return false, REFUSED end
    return true, ('Banned %s (%s).'):format(who.name, length), ('%q %s %s: %s'):format(who.name, who.key, length, reason)
end

function run.note(src, _, args, who)
    local text = clean(args.reason, MAX_NOTE)
    if text == '' then return false, 'The note is empty.' end
    if who.key == '' then return false, NO_KEY end
    if not SixM.AddPlayerNote(who.key, text, name(src)) then return false, REFUSED end
    return true, ('Noted on %s.'):format(who.name), ('%q %s: %s'):format(who.name, who.key, text)
end

-- Takes back an entry of a record by its ID. Undoing a ban lifts it.
function run.undo(src, _, args)
    local id = clean(args.id):upper()
    if not id:match('^[NWKB]%-%w+$') then return false, 'There is no such entry.' end
    local found = SixM.FindPlayers(id, 1)
    local r = found and found[1] and SixM.GetPlayerRecord(found[1].identifier)
    local entry
    for _, a in ipairs(r and r.actions or {}) do
        if a.id == id then entry = a end
    end
    if not entry then return false, 'There is no such entry.' end
    if entry.revoked then return false, ('%s is undone already.'):format(id) end
    -- Taking away a ban is for who may ban.
    if entry.type == 'ban' and not allowed(src, 'ban') then return false, 'You may not lift bans.' end
    if not SixM.UndoPlayerAction(id, name(src)) then return false, REFUSED end
    return true, (entry.type == 'ban' and 'Lifted the ban on %s.' or 'Undone for %s.'):format(r.name), ('%s of %q %s'):format(id, r.name, r.identifier)
end

function run.allowlist(src, _, args)
    local code = clean(args.code):upper()
    local asked
    for _, r in ipairs(SixM.GetAllowlistRequests() or {}) do
        if r.code == code then asked = r end
    end
    if not asked then return false, 'That request is gone.' end
    local accept = args.accept == true
    if not SixM.AnswerAllowlistRequest(code, accept, name(src)) then return false, REFUSED end
    return true, (accept and '%s is on the allowlist now.' or 'Refused %s.'):format(asked.name),
        ('%s %q %s'):format(accept and 'accepted' or 'refused', asked.name, asked.identifier)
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

-- What the Records page asks for can be larger than an ordinary event may be.
local FULL_SPEED = 1000000 -- bytes per second

-- What the Records page shows: who a search finds and, for those who may answer them, who asks for the allowlist (the 50
-- who asked first).
local function records(src, query)
    local requests = {}
    for i, r in ipairs(allowed(src, 'allowlist') and SixM.GetAllowlistRequests() or {}) do
        if i > 50 then break end
        requests[i] = r
    end
    TriggerLatentClientEvent('adminmenu:records', src, FULL_SPEED, { query = query, players = SixM.FindPlayers(query, 50), requests = requests })
end

local function record(src, key)
    TriggerLatentClientEvent('adminmenu:record', src, FULL_SPEED, SixM.GetPlayerRecord(key) or { identifier = key, gone = true })
end

local function mayRead(src, action, detail)
    if not rate(src) then
        reply(src, false, 'Too many requests: wait a few seconds.')
        return false
    end
    if not allowed(src, 'open') or not allowed(src, 'records') then
        audit(src, action, 'denied', 'needs adminmenu.records')
        reply(src, false, 'You may not see player records.')
        return false
    end
    audit(src, action, 'ok', detail)
    return true
end

RegisterNetEvent('adminmenu:find', function(query)
    local src = source
    query = clean(type(query) == 'string' and query or '')
    if mayRead(src, 'find', query) then records(src, query) end
end)

RegisterNetEvent('adminmenu:show', function(key)
    local src = source
    local who = person(key)
    if mayRead(src, 'show', who and ('%q %s'):format(who.name, who.key) or 'nobody') and who then record(src, who.key) end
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
    local who = ACTIONS[action] and person(target)
    local tid = who and who.id
    local what = ACTIONS[action] and (who and ('%s %q'):format(tid and '#' .. tid or who.key, who.name) or ('#%s'):format(clean(target))) or ''
    if not allowed(src, 'open') or not allowed(src, action) then
        audit(src, action, 'denied', ('needs adminmenu.%s %s'):format(action, what))
        reply(src, false, ('You may not %s.'):format(MAY_NOT[action] or action))
        return
    end
    if ACTIONS[action] and not who or ACTIONS[action] == 'here' and not tid then
        audit(src, action, 'failed', ('no player %s'):format(clean(target)))
        reply(src, false, 'That player has left.')
        return
    end
    local ok, message, detail = run[action](src, tid, args, who)
    audit(src, action, ok and 'ok' or 'failed', detail or (ok and '' or message))
    reply(src, ok, message, { action = action, players = players(), world = world() })
    -- The server does what goes on a record after this event: then the page that asked shows it.
    if ok and allowed(src, 'records') and type(args.page) == 'string' then
        Wait(0)
        if args.page:match('^sixm:%x+$') then record(src, args.page) else records(src, clean(args.query)) end
    end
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
