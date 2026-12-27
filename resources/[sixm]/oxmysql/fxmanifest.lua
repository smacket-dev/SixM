-- SixM stock database access. Original SixM code; answers to oxmysql's name, whose scripts use its functions.
fx_version 'cerulean'
game 'gta6'
author 'SixM'
description 'MySQL and MariaDB for server scripts, with the functions oxmysql documents (docs/sixm/database.md)'
version '1.0.0'

server_script 'server.lua'
files { 'lib/MySQL.lua', 'lib/MySQL.js' }
