-- The player's side: the same bundles, in the language the game (or Windows) is set to. English for the rest.
-- GetCurrentLanguage's numbers, in order from 0.
local tags = { 'en-us', 'fr-fr', 'de-de', 'it-it', 'es-es', 'pt-br', 'pl-pl', 'ru-ru', 'ko-kr', 'zh-tw', 'ja-jp', 'es-mx', 'zh-cn' }

-- A player's files may arrive a moment after the scripts, so missing bundles are looked for again, once a second.
local complete, next_try = false, 0

exports('language', function()
    return tags[GetCurrentLanguage() + 1] or 'en-us'
end)

exports('translate', function(key, fallback)
    if not complete and GetGameTimer() >= next_try then
        complete, next_try = #Locales.load() == 0, GetGameTimer() + 1000
    end
    return Locales.translate(key, tags[GetCurrentLanguage() + 1], Locales.default(), fallback)
end)
