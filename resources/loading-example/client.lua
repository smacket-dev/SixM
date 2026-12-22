-- SixM example loading screen: tells the page the resources are running, then closes it.
-- With `loadscreen_manual_shutdown 'yes'` the screen stays until ShutdownLoadingScreenNui is called.
SendLoadingScreenMessage(json.encode({ eventName = 'scriptsStarted' }))

CreateThread(function()
    Wait(2000) -- long enough to read the last tip
    ShutdownLoadingScreenNui()
end)
