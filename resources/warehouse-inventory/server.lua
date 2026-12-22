-- Optional data-only example. No player, network event, export, or entity data.
local SKUS = { 'notebooks', 'bolts', 'crates' }
local BINS = { 'shelf', 'reserve' }
local INITIAL = {
    notebooks = { shelf = 12, reserve = 8 },
    bolts = { shelf = 30, reserve = 20 },
    crates = { shelf = 6, reserve = 4 },
}
local PREFIX, HEAD, MAX_SEQUENCE = 'warehouse:', 'warehouse:v1:head', 1000000
local function stock_key(sku, bin)
    return PREFIX .. 'v1:' .. sku .. ':' .. bin
end

local KNOWN = { [HEAD] = true }
local KEY_COUNT = 1
for _, sku in ipairs(SKUS) do
    for _, bin in ipairs(BINS) do
        KNOWN[stock_key(sku, bin)] = true
        KEY_COUNT = KEY_COUNT + 1
    end
end

local function canonical_int(raw, max)
    if type(raw) ~= 'string' or #raw > 7 or not raw:match('^[0-9]+$') then return nil end
    local n = tonumber(raw)
    if not n or n > max or tostring(n) ~= raw then return nil end
    return n
end

local function bins_ok(from, to)
    return (from == 'shelf' and to == 'reserve') or (from == 'reserve' and to == 'shelf')
end

local function receipt(seq, sku, from, to, qty)
    return ('1|%d|%s|%s|%s|%d'):format(seq, sku, from, to, qty)
end

local function read_snapshot()
    -- This ordinary call opens the store before a batch. Read only known own-resource
    -- keys, rejecting unknown versions and partial/wrong-typed images rather than reseeding.
    local handle = StartFindKvp(PREFIX)
    if handle < 0 then return nil, 'storage unavailable' end
    local ok, count = pcall(function()
        for n = 0, KEY_COUNT do
            local key = FindKvp(handle)
            if not key then return n end
            if not KNOWN[key] then return nil end
        end
        return nil
    end)
    EndFindKvp(handle)
    if not ok then return nil, 'storage unavailable' end
    if count == 0 then return nil, 'not initialized' end
    if count ~= KEY_COUNT then return nil, 'invalid state' end

    local stock = {}
    for _, sku in ipairs(SKUS) do
        local initial = INITIAL[sku]
        local total = initial.shelf + initial.reserve
        local shelf = canonical_int(GetResourceKvpString(stock_key(sku, 'shelf')), total)
        local reserve = canonical_int(GetResourceKvpString(stock_key(sku, 'reserve')), total)
        if not shelf or not reserve or shelf + reserve ~= total then return nil, 'invalid state' end
        stock[sku] = { shelf = shelf, reserve = reserve }
    end

    local head = GetResourceKvpString(HEAD)
    if head == '1|0' then
        for _, sku in ipairs(SKUS) do
            if stock[sku].shelf ~= INITIAL[sku].shelf then return nil, 'invalid state' end
        end
        return { seq = 0, stock = stock, head = head }
    end
    if not head or #head > 64 then return nil, 'invalid state' end
    local seq, sku, from, to, qty = head:match('^1|([0-9]+)|([a-z]+)|([a-z]+)|([a-z]+)|([0-9]+)$')
    seq, qty = canonical_int(seq, MAX_SEQUENCE), canonical_int(qty, 99)
    if not seq or seq < 1 or not qty or qty < 1 or not stock[sku] or not bins_ok(from, to)
        or stock[sku][to] < qty or head ~= receipt(seq, sku, from, to, qty) then
        return nil, 'invalid state'
    end
    return { seq = seq, stock = stock, head = head }
end

local function snapshot()
    local ok, data, why = pcall(read_snapshot)
    if not ok then return nil, 'storage unavailable' end
    return data, why
end

local function say(message)
    print('warehouse: ' .. message)
end

local function commit(updates)
    local ok, written = pcall(SixMCommitResourceKvpBatch, updates)
    if not ok or written ~= true then
        say('storage unavailable')
        return false
    end
    return true
end

local function init(args)
    if #args ~= 0 then return say('usage: warehouse-stock-init') end
    local present, why = snapshot()
    if present then return say('already initialized') end
    if why ~= 'not initialized' then return say(why) end
    local updates = { { HEAD, '1|0' } }
    for _, sku in ipairs(SKUS) do
        for _, bin in ipairs(BINS) do
            updates[#updates + 1] = { stock_key(sku, bin), tostring(INITIAL[sku][bin]) }
        end
    end
    if commit(updates) then say('initialized') end
end

local function status(args)
    if #args ~= 0 then return say('usage: warehouse-stock-status') end
    local view, why = snapshot()
    if not view then return say(why) end
    local fields = { ('seq=%d'):format(view.seq) }
    for _, sku in ipairs(SKUS) do
        local bin = view.stock[sku]
        fields[#fields + 1] = ('%s=%d/%d'):format(sku, bin.shelf, bin.reserve)
    end
    say(table.concat(fields, ' '))
end

local function move(args)
    local seq, sku, from, to, qty = canonical_int(args[1], MAX_SEQUENCE), args[2], args[3], args[4], canonical_int(args[5], 99)
    if #args ~= 5 or not seq or seq < 1 or not qty or qty < 1 or not INITIAL[sku] or not bins_ok(from, to) then
        return say('usage: warehouse-stock-move <seq> <item> <from> <to> <qty>')
    end
    local view, why = snapshot()
    if not view then return say(why) end
    local next_receipt = receipt(seq, sku, from, to, qty)
    if seq == view.seq then
        return say(next_receipt == view.head and 'already applied' or 'sequence conflict')
    end
    if seq < view.seq then return say('stale sequence') end
    if seq ~= view.seq + 1 then return say('sequence gap') end
    local current = view.stock[sku]
    if qty > current[from] then return say('insufficient stock') end
    if commit({
        { stock_key(sku, from), tostring(current[from] - qty) },
        { stock_key(sku, to), tostring(current[to] + qty) },
        { HEAD, next_receipt },
    }) then say('applied') end
end

local function trusted_command(name, command)
    -- Restricted registration preserves ordinary ACE checks, and even authorized
    -- player sources cannot use this data-only example's mutation or status commands.
    RegisterCommand(name, function(source, args)
        if source == 0 then command(args) end
    end, true)
end

trusted_command('warehouse-stock-init', init)
trusted_command('warehouse-stock-status', status)
trusted_command('warehouse-stock-move', move)
