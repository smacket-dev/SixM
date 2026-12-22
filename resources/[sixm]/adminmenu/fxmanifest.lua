-- SixM stock admin menu. Original SixM code: an in-game moderation menu in the spirit of txAdmin's,
-- written for SixM from public descriptions of what such menus do. No txAdmin code or assets.
fx_version 'cerulean'
game 'gta6'
author 'SixM'
description 'In-game admin menu: players, spectate, teleport, heal, revive, freeze, noclip, warn, kick, ban, announcements, weather and time'
version '1.0.0'

client_script 'client.lua'
server_script 'server.lua'
files {
    'html/index.html',
    'html/menu.css',
    'html/menu.js',
}
ui_page 'html/index.html'
