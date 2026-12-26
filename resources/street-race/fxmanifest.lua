-- A playable race made only of resource scripts. Original SixM code. Guide: docs/sixm/race.md.
fx_version 'cerulean'
game 'gta6'
author 'SixM'
description 'Street race: server-made cars, checkpoints decided by the server, a live HUD, several races at once'
version '1.0.0'

shared_script 'locales.lua'
server_scripts { 'routes.lua', 'server.lua', 'recorder.lua' }
client_script 'client.lua'

-- Routes are data. Add lines here, or `race_route 'my-route.json'` to a resource of your own that starts after this one.
race_route 'routes/hamlet-sprint.json'

files { 'html/index.html', 'html/race.css', 'html/race.js' }
ui_page 'html/index.html'
