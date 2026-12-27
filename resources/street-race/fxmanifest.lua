-- A playable race made only of resource scripts. Original SixM code. Guide: docs/sixm/race.md.
fx_version 'cerulean'
game 'gta6'
author 'SixM'
description 'Street race: server-made cars, checkpoints decided by the server, a live HUD, several races at once'
version '1.0.0'

-- The same race written twice, in Lua and in JavaScript. Everything else here is shared. Keep one pair of lines: to run
-- the JavaScript race, move the -- to the Lua pair.
server_scripts { 'lua/routes.lua', 'lua/server.lua', 'lua/recorder.lua' }
client_script 'lua/client.lua'
-- server_scripts { 'js/routes.js', 'js/server.js', 'js/recorder.js' }
-- client_script 'js/client.js'

-- Routes are data. Add lines here, or `race_route 'my-route.json'` to a resource of your own that starts after this one.
race_route 'routes/hamlet-sprint.json'

files { 'html/index.html', 'html/race.css', 'html/race.js' }
ui_page 'html/index.html'
