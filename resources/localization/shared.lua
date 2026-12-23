-- What the server and client parts share: the bundles and the lookup. Only these shipped files are ever read.
local files = {
    en = 'locales/en.json',
    es = 'locales/es.json',
    ['es-mx'] = 'locales/es-mx.json',
}
local names = { 'en', 'es', 'es-mx' }
local MAX_BUNDLE, MAX_KEYS, MAX_TEXT = 8192, 128, 256

Locales = {}

function Locales.tag(value)
    if type(value) ~= 'string' or (#value ~= 2 and #value ~= 5) then return nil end
    value = value:lower()
    if value:match('^[a-z][a-z]$') or value:match('^[a-z][a-z]%-[a-z][a-z]$') then
        return value
    end
end

function Locales.key_ok(value)
    return type(value) == 'string' and #value <= 64 and value:match('^[a-z][a-z0-9_]*$') ~= nil
end

local function text_ok(value)
    return type(value) == 'string' and #value > 0 and #value <= MAX_TEXT and not value:find('%c') and utf8.len(value) ~= nil
end

local function load_bundle(resource, name)
    local data = LoadResourceFile(resource, files[name])
    if type(data) ~= 'string' or #data > MAX_BUNDLE or not data:match('^%s*{') then return nil end
    local ok, bundle = pcall(json.decode, data)
    if not ok or type(bundle) ~= 'table' then return nil end
    local count = 0
    for key, value in pairs(bundle) do
        count = count + 1
        if count > MAX_KEYS or not Locales.key_ok(key) or not text_ok(value) then return nil end
    end
    return bundle
end

local bundles = {}

-- Reads the bundles. Returns the names of those missing or broken.
function Locales.load()
    local resource, missing = GetCurrentResourceName(), {}
    for _, name in ipairs(names) do
        bundles[name] = load_bundle(resource, name)
        if not bundles[name] then missing[#missing + 1] = name end
    end
    return missing
end

local function lookup(key, name)
    if not name then return nil end
    local exact = bundles[name]
    if exact and exact[key] then return exact[key] end
    local base = #name == 5 and bundles[name:sub(1, 2)]
    if base then return base[key] end
end

-- sixm_localeDefault, or English when it names no shipped bundle.
function Locales.default()
    local configured = Locales.tag(GetConvar('sixm_localeDefault', 'en'))
    return files[configured] and configured or 'en'
end

function Locales.translate(key, preferred, default, fallback)
    local fallback_text = text_ok(fallback) and fallback or nil
    if not Locales.key_ok(key) then return fallback_text end
    return lookup(key, Locales.tag(preferred)) or lookup(key, default) or fallback_text or key
end
