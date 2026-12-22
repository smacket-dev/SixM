-- Opt-in server localization; only these shipped files are ever read.
local files = {
    en = 'locales/en.json',
    es = 'locales/es.json',
    ['es-mx'] = 'locales/es-mx.json',
}
local names = { 'en', 'es', 'es-mx' }
local MAX_BUNDLE, MAX_KEYS, MAX_TEXT = 8192, 128, 256

local function locale_of(value)
    if type(value) ~= 'string' or (#value ~= 2 and #value ~= 5) then return nil end
    value = value:lower()
    if value:match('^[a-z][a-z]$') or value:match('^[a-z][a-z]%-[a-z][a-z]$') then
        return value
    end
end

local function key_ok(value)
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
        if count > MAX_KEYS or not key_ok(key) or not text_ok(value) then return nil end
    end
    return bundle
end

local bundles = {}
local resource = GetCurrentResourceName()
for _, name in ipairs(names) do
    local bundle = load_bundle(resource, name)
    if not bundle then print('Ignored missing or invalid locale bundle: ' .. name) end
    bundles[name] = bundle
end

local configured = locale_of(GetConvar('sixm_localeDefault', 'en'))
if not files[configured] then configured = 'en' end

local function lookup(key, name)
    if not name then return nil end
    local exact = bundles[name]
    if exact and exact[key] then return exact[key] end
    local base = #name == 5 and bundles[name:sub(1, 2)]
    if base then return base[key] end
end

local function translate(key, preferred, fallback)
    local fallback_text = text_ok(fallback) and fallback or nil
    if not key_ok(key) then return fallback_text end
    return lookup(key, locale_of(preferred)) or lookup(key, configured) or fallback_text or key
end

exports('translate', translate)

-- Local console or an authorized dashboard host (both source 0). No player access.
RegisterCommand('sixm_translation_preview', function(source, args)
    if source ~= 0 then return end
    local key = args[2] or 'welcome'
    if not key_ok(key) then
        print('Usage: sixm_translation_preview [locale] [lowercase_key]')
        return
    end
    print(translate(key, args[1]))
end, true)
