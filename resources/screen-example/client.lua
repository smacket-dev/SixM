-- SixM example: a web page on a screen that stands in the world.
-- Uses only the natives FiveM documents for this (CreateDui and friends, DrawSpritePoly).

local WIDTH, HEIGHT = 1280, 720          -- the page, in pixels
local SCREEN_W, SCREEN_H = 3.2, 1.8      -- the screen, in metres
local SHOW_WITHIN = 40.0                 -- metres; a page nobody draws stops rendering

local dui, corners, centre

local function removeScreen()
    if dui then DestroyDui(dui) end
    dui, corners = nil, nil
end

-- Puts the screen four metres in front of the player, facing them.
local function placeScreen()
    local ped = PlayerPedId()
    local at, turn = GetEntityCoords(ped), math.rad(GetEntityHeading(ped))
    local ahead = vector3(-math.sin(turn), math.cos(turn), 0.0)
    local right = vector3(math.cos(turn), math.sin(turn), 0.0)
    centre = at + ahead * 4.0
    local half, low, high = right * (SCREEN_W / 2), vector3(0.0, 0.0, -0.4), vector3(0.0, 0.0, SCREEN_H - 0.4)
    corners = { bl = centre - half + low, br = centre + half + low, tr = centre + half + high, tl = centre - half + high }
end

local function drawScreen(c)
    -- Two triangles, corners counter-clockwise as the player sees them. u goes right on the page, v down.
    DrawSpritePoly(c.bl.x, c.bl.y, c.bl.z, c.br.x, c.br.y, c.br.z, c.tr.x, c.tr.y, c.tr.z, 255, 255, 255, 255,
        'screen_example', 'page', 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0, 1.0)
    DrawSpritePoly(c.bl.x, c.bl.y, c.bl.z, c.tr.x, c.tr.y, c.tr.z, c.tl.x, c.tl.y, c.tl.z, 255, 255, 255, 255,
        'screen_example', 'page', 0.0, 1.0, 1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0)
end

RegisterCommand('screen', function()
    if dui then return removeScreen() end
    local page = CreateDui(('nui://%s/html/screen.html'):format(GetCurrentResourceName()), WIDTH, HEIGHT)
    if page == 0 then return end -- the log says why
    dui = page
    local txd = CreateRuntimeTxd('screen_example')
    CreateRuntimeTextureFromDuiHandle(txd, 'page', GetDuiHandle(dui))
    placeScreen()
    CreateThread(function()
        while dui == page do
            local near = #(GetEntityCoords(PlayerPedId()) - centre) < SHOW_WITHIN
            if near then drawScreen(corners) end
            Wait(near and 0 or 500)
        end
    end)
end, false)

RegisterCommand('screensay', function(_, args)
    if dui then SendDuiMessage(dui, json.encode({ type = 'say', text = table.concat(args, ' ') })) end
end, false)

-- Presses the page's button: mouse input goes to the page, not to the game.
RegisterCommand('screenpress', function()
    if not dui then return end
    SendDuiMouseMove(dui, WIDTH // 2, 560)
    SendDuiMouseDown(dui, 'left')
    SendDuiMouseUp(dui, 'left')
end, false)
RegisterKeyMapping('screenpress', 'Press the button on the screen', 'keyboard', 'F6')

-- The page tells the script, as any page does.
RegisterNUICallback('pressed', function(data, cb)
    cb({ text = ('Pressed %d times'):format(data.count) })
end)
