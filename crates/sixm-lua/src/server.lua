-- SixM server-side Lua prelude: what only server scripts have. Runs after the shared prelude
-- (crates/sixm-lua-core/src/prelude.lua). Written from FiveM's public documentation only.
local N, H = ...
local tostring, tonumber, type = tostring, tonumber, H.type

RegisterServerEvent = RegisterNetEvent

-- The full path of a resource's folder, with `/`; nil if there is no such resource. `io` is in luaio.rs.
function GetResourcePath(resource) return N.resource_path(tostring(resource)) end

-- Network events to players: one player's server ID, or -1 for everyone (protocol 5).
function TriggerClientEvent(name, target, ...)
    N.trigger_client(tostring(name), target, ...)
end

-- Up to 4 MiB, sent bps bytes a second (0 or less: 25000) behind everything else (protocol 21). Returns
-- the event's id, for SixM.GetLatentEventProgress and SixM.CancelLatentEvent.
function TriggerLatentClientEvent(name, target, bps, ...)
    return N.trigger_latent_client(tostring(name), target, bps, ...)
end

-- The same with arguments packed before (msgpack.pack_args).
function TriggerClientEventInternal(name, target, data, length)
    N.trigger_client(tostring(name), target, H.packed(data, length))
end
function TriggerLatentClientEventInternal(name, target, data, length, bps)
    return N.trigger_latent_client(tostring(name), target, bps, H.packed(data, length))
end

-- Players.
GetPlayers = N.players
GetPlayerName = N.player_name
-- SixM v0.5: identifiers (sixm:<hex>, then ip:<address>) and removing a player.
GetPlayerIdentifiers = N.player_identifiers
function GetNumPlayerIdentifiers(src) return #N.player_identifiers(src) end
function GetPlayerIdentifier(src, i)
    return N.player_identifiers(src)[(tonumber(i) or -1) + 1]
end
function GetPlayerIdentifierByType(src, kind)
    local prefix = tostring(kind) .. ':'
    local ids = N.player_identifiers(src)
    for i = 1, #ids do
        if ids[i]:sub(1, #prefix) == prefix then return ids[i] end
    end
    return nil
end
-- Whole seconds since the player joined; 0 for nobody.
function GetPlayerTimeOnline(src) return N.player_online(src) end
function DropPlayer(src, reason)
    N.drop(src, reason ~= nil and tostring(reason) or nil)
end

-- SixM v0.6: the server's access list (docs/sixm/permissions.md), as FiveM's IsPlayerAceAllowed.
function IsPlayerAceAllowed(src, object)
    return N.ace_allowed(src, object)
end

-- Whether a principal is allowed an object ('group.admin', 'identifier.sixm:...', 'player.3', 'resource.shop').
function IsPrincipalAceAllowed(principal, object)
    return N.principal_allowed(principal, object)
end

-- The same for this resource's own principal.
function IsAceAllowed(object)
    return N.principal_allowed(nil, object)
end

-- Player(id).state: the server's copy of a connected player's state bag.
function Player(id)
    return { state = H.bag('player:' .. tostring(id)) }
end

-- Entity(handle).state uses a server script handle, not a wire network ID.
function Entity(handle)
    return { state = H.bag('entity:' .. tostring(N.entity_bag_handle(handle))) }
end

-- SixM v0.4: HTTP (crates/sixm-lua/src/http.rs, docs/sixm/http.md). The natives sit in table SixM so
-- JavaScript scripts share them; results arrive as the runtime's own events, for this resource only.
SixM = SixM or {}
SixM.TriggerBucketClientEvent = N.trigger_bucket_client
-- { sent, total, players } while latent event id is on its way, else nil; cancelling answers whether it was.
SixM.GetLatentEventProgress = N.latent_progress
SixM.CancelLatentEvent = N.latent_cancel
-- SixM v0.6: SixM.AuditLog(player, action, outcome ('ok', 'denied' or 'failed'), detail): one record in the
-- server's audit log (sixm-audit.log, the dashboard's Audit page), under this resource's name.
SixM.AuditLog = N.audit

-- SixM v0.6: player records (docs/sixm/player-records.md). `player` is a server ID or a sixm: (license:) identifier.
-- Each needs the ACE of the console command it is like; without it the readers give nil and the others false. What
-- changes something happens once the script yields.
SixM.FindPlayers = N.records_find
function SixM.GetPlayerRecord(player) return N.records_get(tostring(player)) end
SixM.GetAllowlistRequests = N.records_requests
function SixM.AddPlayerNote(player, text, author)
    return N.moderate('command.player.note', author, 'player', 'note', tostring(player), tostring(text))
end
function SixM.WarnPlayer(player, reason, author)
    return N.moderate('command.player.warn', author, 'player', 'warn', tostring(player), tostring(reason))
end
function SixM.KickPlayer(player, reason, author)
    return N.moderate('command.clientkick', author, 'clientkick', tostring(player), tostring(reason or ''))
end
function SixM.BanPlayer(player, length, reason, author)
    return N.moderate('command.ban', author, 'ban', tostring(player), tostring(length), tostring(reason or ''))
end
function SixM.UndoPlayerAction(actionId, author)
    return N.moderate('command.player.undo', author, 'player', 'undo', tostring(actionId))
end
function SixM.AnswerAllowlistRequest(code, accept, author)
    return N.moderate('command.allowlist.requests', author, 'allowlist', accept and 'accept' or 'refuse', tostring(code))
end

SixM.HttpRequest = N.http_request
SixM.HttpHandler = N.http_handler
SixM.HttpRespond = N.http_respond

local httpCallbacks, httpListening = {}, false

-- PerformHttpRequest(url, cb(status, body, headers, errorData), method, data, headers, options).
-- Runs in the background; cb runs on a later server tick. Status 0 means no answer (refused, timed
-- out, unreachable), with the reason in errorData. options: followLocation (default true) and, in
-- SixM, timeout in milliseconds (default 15000, at most 30000).
function PerformHttpRequest(url, cb, method, data, headers, options)
    if cb ~= nil and type(cb) ~= 'function' and not (type(cb) == 'table' and getmetatable(cb) and getmetatable(cb).__call) then
        error('PerformHttpRequest: the callback must be a function', 2)
    end
    if type(headers) ~= 'table' then headers = nil end
    if type(options) ~= 'table' then options = {} end
    if not httpListening then
        httpListening = true
        N.add_handler('__sixm_internal:httpResponse', function(id, status, body, rheaders, err)
            local f = httpCallbacks[id]
            httpCallbacks[id] = nil
            if f then f(status, body, rheaders, err) end
        end)
    end
    local follow = options.followLocation
    if follow == nil then follow = true end
    local id = N.http_request({
        url = tostring(url),
        method = method ~= nil and tostring(method) or 'GET',
        data = data ~= nil and tostring(data) or nil,
        headers = headers,
        followLocation = follow and true or false,
        timeout = tonumber(options.timeout),
    })
    httpCallbacks[id] = cb or false
    return id
end

-- PerformHttpRequestAwait(url, method, data, headers, options) -> status, body, headers, errorData.
-- Waits inside the calling thread.
function PerformHttpRequestAwait(url, method, data, headers, options)
    local out
    PerformHttpRequest(url, function(...) out = table.pack(...) end, method, data, headers, options)
    while not out do Wait(0) end
    return table.unpack(out, 1, 4)
end

-- SixM v0.4: the database (crates/sixm-lua/src/db.rs, docs/sixm/database.md), for the stock resource oxmysql.
-- SixM.DatabaseQuery(kind, sql, params, cb(value, err), loud, caller): cb runs on a later tick. loud: an error goes
-- to the log. caller: the resource it is for, in the log.
-- SixM.DatabaseState(): 'ready', 'connecting' or 'off'.
SixM.DatabaseSubmit = N.db_submit
SixM.DatabaseState = N.db_state

local dbCallbacks, dbListening = {}, false
function SixM.DatabaseQuery(kind, sql, params, cb, loud, caller)
    if not dbListening then
        dbListening = true
        N.add_handler('__sixm_internal:dbResult', function(id, value, err)
            local f = dbCallbacks[id]
            dbCallbacks[id] = nil
            if f then f(value, err) end
        end)
    end
    local id = N.db_submit(kind, sql, params, loud and true or false, caller)
    dbCallbacks[id] = cb
    return id
end

-- SetHttpHandler(function(req, res)): requests to http://127.0.0.1:<health_port>/<resource>/...
-- when the server's http_handlers setting is on. req: method, path, headers, address, body and
-- setDataHandler(cb); res: writeHead(status, headers), write(data), send(data). Answer within 30 s.
local httpHandler
local httpHandlerBound = false
function SetHttpHandler(fn)
    if fn ~= nil and type(fn) ~= 'function' then error('SetHttpHandler needs a function', 2) end
    -- Unregistering the route leaves this resource's internal bridge installed.
    if not httpHandlerBound and fn ~= nil then
        N.add_handler('__sixm_internal:httpRequest', function(id, method, path, rheaders, body, address)
            local handler = httpHandler
            if not handler then N.http_respond(id, 404, nil, 'no handler\n') return end
            local status, outHeaders, parts, sent = 200, {}, {}, false
            local req = { method = method, path = path, headers = rheaders, address = address, body = body }
            function req.setDataHandler(cb)
                if type(cb) ~= 'function' then error('setDataHandler needs a function', 2) end
                Citizen.CreateThread(function() cb(body) end)
            end
            local res = {}
            function res.writeHead(code, h)
                status = tonumber(code) or 200
                if type(h) == 'table' then for k, v in pairs(h) do outHeaders[k] = v end end
            end
            function res.setHeader(k, v) outHeaders[tostring(k)] = v end
            function res.setStatus(code) status = tonumber(code) or status end
            function res.write(d) if d ~= nil then parts[#parts + 1] = tostring(d) end end
            function res.send(d)
                if sent then return end
                sent = true
                if d ~= nil then parts[#parts + 1] = tostring(d) end
                N.http_respond(id, status, outHeaders, table.concat(parts))
            end
            res['end'] = res.send
            handler(req, res)
        end)
        httpHandlerBound = true
    end
    httpHandler = fn
    N.http_handler(fn ~= nil)
end

-- SixM v0.3 (protocol 8): playerConnecting with deferrals (docs.fivem.net "playerConnecting"). The host dispatches
-- registered callbacks for each join; each resource's playerConnecting handler gets its own
-- setKickReason and deferrals, bound to the join's temporary id. CancelEvent() refuses the join with the kick
-- reason; deferrals.defer() makes the join wait for this resource's deferrals.done([reason]).
-- presentCard shows a card's text for now: every "text" (and "title") of an Adaptive Card, as a table or JSON.
local function cardText(card)
    local parts = {}
    local function walk(t, depth)
        if depth > 8 or #parts >= 20 then return end
        for k, v in pairs(t) do
            if (k == 'text' or k == 'title') and type(v) == 'string' then
                parts[#parts + 1] = v
            elseif type(v) == 'table' then
                walk(v, depth + 1)
            end
        end
    end
    if type(card) == 'table' then
        walk(card, 1)
    elseif type(card) == 'string' then
        for key, s in card:gmatch('"(%a+)"%s*:%s*"([^"]*)"') do
            if #parts >= 20 then break end
            if key == 'text' or key == 'title' then parts[#parts + 1] = s end
        end
        if #parts == 0 then parts[1] = card end
    end
    return table.concat(parts, ' | ')
end

local addHandler = AddEventHandler
function AddEventHandler(name, fn)
    if name ~= 'playerConnecting' then
        return addHandler(name, fn)
    end
    if type(fn) ~= 'function' then error('AddEventHandler needs a function', 2) end
    local key = N.add_connecting_handler(function(playerName)
        local temp = source
        if type(temp) ~= 'number' then return end
        local function setKickReason(reason)
            N.connect_kick_reason(temp, tostring(reason))
        end
        local deferrals = {
            defer = function() N.connect_defer(temp) end,
            update = function(message) N.connect_update(temp, tostring(message)) end,
            presentCard = function(card, cb) N.connect_update(temp, cardText(card)) end,
            done = function(reason) N.connect_done(temp, reason ~= nil and tostring(reason) or nil) end,
            handover = function(data)
                if type(data) ~= 'table' then error('deferrals.handover needs a table', 2) end
                N.connect_handover(temp, data)
            end,
        }
        local ok, err = pcall(fn, playerName, setKickReason, deferrals)
        if not ok then
            N.connect_error(temp)
            error(err, 0)
        end
    end)
    return { key = key, name = name }
end
-- SixM's own: the data scripts handed over with deferrals.handover while player `src` connected (FiveM only gives
-- it to the loading screen).
GetPlayerHandoverData = N.player_handover

-- Which side a shared script runs on, and the game's name there, with FiveM's answers.
function IsDuplicityVersion() return true end
function GetGameName() return 'fxserver' end

-- What the server says it plays: public details, as `sets gametype` and `sets mapname`.
function SetGameType(name) SetConvarServerInfo('gametype', tostring(name)) end
function SetMapName(name) SetConvarServerInfo('mapname', tostring(name)) end

-- What a server script makes stays until something deletes it: FiveM's KeepEntity (2).
do
    local told = false
    function SetEntityOrphanMode(_entity, mode)
        if mode == 2 or told then return end
        told = true
        print('SetEntityOrphanMode: in SixM an entity made by the server always stays until it is deleted (mode 2)')
    end
    function GetEntityOrphanMode(_entity) return 2 end
end

-- As the console's `start` and `stop`, right after the script yields. False for what is no resource.
local function resource_command(start, name)
    name = tostring(name)
    if not name:find('^[%w_%-%.]+$') or GetResourceState(name) == 'missing' then return false end
    N.resource_command(start, name)
    return true
end
function StartResource(name) return resource_command(true, name) end
function StopResource(name) return resource_command(false, name) end
