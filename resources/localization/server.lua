-- Opt-in server localization. The bundles and the lookup are in shared.lua.
for _, name in ipairs(Locales.load()) do
    print('Ignored missing or invalid locale bundle: ' .. name)
end

local configured = Locales.default()

local function translate(key, preferred, fallback)
    return Locales.translate(key, preferred, configured, fallback)
end

exports('translate', translate)

-- Local console or an authorized dashboard host (both source 0). No player access.
RegisterCommand('sixm_translation_preview', function(source, args)
    if source ~= 0 then return end
    local key = args[2] or 'welcome'
    if not Locales.key_ok(key) then
        print('Usage: sixm_translation_preview [locale] [lowercase_key]')
        return
    end
    print(translate(key, args[1]))
end, true)
