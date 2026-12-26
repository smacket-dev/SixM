-- SixM example loading screen: tells the page the resources are running, then closes it.
-- With `loadscreen_manual_shutdown 'yes'` the screen stays until ShutdownLoadingScreenNui is called.
SendLoadingScreenMessage(json.encode({ eventName = 'scriptsStarted' }))

CreateThread(function()
    -- WebView2 can start minutes after the scripts. Leave if our page closed.
    if SixMIsLoadingScreenReady then
        while SixMIsLoadingScreenReady() == false do Wait(100) end
        if not SixMIsLoadingScreenReady() then return end
    end
    Wait(2000) -- long enough to read the last tip
    ShutdownLoadingScreenNui()
end)
