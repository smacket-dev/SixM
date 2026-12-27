-- /outfit: writes what you wear to the log, as clothing.lua and SixM.SetPedOutfit take it.
RegisterCommand('outfit', function()
    local worn = SixM.GetPedOutfit(PlayerPedId())
    if not worn then return SixM.ChatLine('Your clothes haven\'t been read yet. Try again in a moment.') end
    for i = 1, #worn do
        print(('{ item = 0x%08X, variant = 0x%08X },'):format(worn[i].item, worn[i].variant))
    end
    SixM.ChatLine(('The %d items you wear are in the log.'):format(#worn))
end, false)
