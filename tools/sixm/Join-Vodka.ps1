# SixM: joins a SixM session on VODKA. SixM's version of upstream's Join-Larp.ps1.
# Differences from Join-Larp: the folder holds vodka.exe and vodka-launcher.exe; other multiplayer mods
# (larp_online.*) are moved to mods-off too; saves live in VODKA's data folder (launcher-config.json
# paths.dataDir, default %APPDATA%\app.skuza.vodka\data); and the game starts through VODKA's own launcher,
# which passes the SIXM_* settings on to vodka.exe (the DLL copies them onto REVIVED_*).
# What you typed last time is offered again (Enter takes it): %APPDATA%\SixM\join.json (older kits: ReVIved\join.json). The password is never saved.
$ErrorActionPreference = 'Stop'
$settingsFile = Join-Path $env:APPDATA 'SixM\join.json'
$oldSettings = Join-Path $env:APPDATA 'ReVIved\join.json'
if (!(Test-Path -LiteralPath $settingsFile) -and (Test-Path -LiteralPath $oldSettings)) { $settingsFile = $oldSettings }
$saved = @{}
if (Test-Path -LiteralPath $settingsFile) {
    try { (Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $saved[$_.Name] = [string]$_.Value } } catch { $saved = @{} }
}
function Ask([string]$text, [string]$key) {
    $old = $saved[$key]
    $answer = (Read-Host $(if ($old) { "$text [Enter = $old]" } else { $text })).Trim().Trim('"')
    if (!$answer -and $old) { $answer = $old }
    $answer
}
function Save-Answers {
    $script:settingsFile = Join-Path $env:APPDATA 'SixM\join.json'
    New-Item -ItemType Directory -Force (Split-Path -Parent $settingsFile) | Out-Null
    $saved | ConvertTo-Json | Set-Content -LiteralPath $settingsFile -Encoding UTF8
}

$vodka = Ask 'Path to your VODKA folder (the one with vodka.exe)' 'vodka'
$launcher = Join-Path $vodka 'vodka-launcher.exe'
if (!(Test-Path -LiteralPath (Join-Path $vodka 'vodka.exe') -PathType Leaf) -or !(Test-Path -LiteralPath $launcher -PathType Leaf)) {
    throw 'Select the VODKA folder that contains vodka.exe and vodka-launcher.exe.'
}
$saved['vodka'] = $vodka; Save-Answers
if (Get-Process vodka -ErrorAction SilentlyContinue) { throw 'Close the game (vodka.exe) before starting.' }
# A launcher that is already open was started without these settings, and Play there would start the game without SixM.
if (Get-Process vodka-launcher -ErrorAction SilentlyContinue) { throw "Close VODKA's launcher first; this script opens it again with SixM's settings." }

$source = Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'mods') -Filter 'sixm-*.dll' -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
if (!$source) { throw 'Extract the whole SixM ZIP before starting.' }
$mods = Join-Path $vodka 'mods'
$vodkaConfig = Join-Path $env:APPDATA 'app.skuza.vodka\launcher-config.json'
$paths = $null
if (Test-Path -LiteralPath $vodkaConfig) {
    $paths = (Get-Content -LiteralPath $vodkaConfig -Raw -Encoding UTF8 | ConvertFrom-Json).paths
    if ($paths.modsDir -and [IO.Path]::GetFullPath($paths.modsDir).TrimEnd('\') -ne [IO.Path]::GetFullPath($mods).TrimEnd('\')) {
        throw 'Reset the VODKA mods folder to the default before joining.'
    }
}
$off = Join-Path $vodka 'mods-off'
$destination = Join-Path $mods (Split-Path -Leaf $source)
New-Item -ItemType Directory -Force $mods | Out-Null
# Other client DLLs (sixm-*, and ReVIvedMP's revived*) and other multiplayer mods are moved (never deleted) to mods-off, so only this build
# loads and nothing else hooks the same code. Move them back by hand to play without SixM.
foreach ($old in @(Get-ChildItem -LiteralPath $mods -File | Where-Object {
    ($_.Extension -eq '.dll' -and $_.Name -match '^(?:revived|sixm)(?:\.|-)' -and $_.Name -notlike 'revived-probe-*' -and $_.FullName -ne $destination) -or
    $_.Name -match '^larp_online\.(dll|ini)$'
})) {
    New-Item -ItemType Directory -Force $off | Out-Null
    $parked = Join-Path $off $old.Name
    if (Test-Path -LiteralPath $parked) { $parked = Join-Path $off ("$([guid]::NewGuid())-" + $old.Name) }
    Move-Item -LiteralPath $old.FullName -Destination $parked
    Write-Host "Moved $($old.Name) to mods-off"
}
if (!(Test-Path -LiteralPath $destination)) { Copy-Item -LiteralPath $source -Destination $destination }
if ((Get-FileHash -LiteralPath $source).Hash -ne (Get-FileHash -LiteralPath $destination).Hash) {
    throw 'The SixM DLL already in mods differs from this ZIP. Move it aside and run this again.'
}

# VODKA's data folder (its saves are in <data>\7952987A\saves).
$data = $paths.dataDir
if (!$data) { $data = Join-Path $env:APPDATA 'app.skuza.vodka\data' }

# Optional: start from a free-roam save (the story prologue locks the player into scripted scenes).
# The current save is copied to <VODKA folder>\save-backups\<time> first (nothing is deleted).
$prompt = 'Free-roam save to use: folder or .zip holding 0009000000000001 (Enter = keep your current save)'
if ($saved['vodka_save']) { $prompt = "Free-roam save to use (Enter = same as last time: $($saved['vodka_save']); '-' = keep your current save)" }
$saveIn = (Read-Host $prompt).Trim().Trim('"')
if (!$saveIn -and $saved['vodka_save']) { $saveIn = $saved['vodka_save'] }
$saved['vodka_save'] = if ($saveIn) { $saveIn } else { '-' }; Save-Answers
if ($saveIn -and $saveIn -ne '-') {
    $saves = Join-Path $data '7952987A\saves'
    $tmp = $null
    if ($saveIn -match '\.zip$') {
        if (!(Test-Path -LiteralPath $saveIn -PathType Leaf)) { throw "No such file: $saveIn" }
        $tmp = Join-Path $env:TEMP ('sixm-save-' + [Guid]::NewGuid().ToString('N'))
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory($saveIn, $tmp)
        $saveIn = $tmp
    }
    $src = if ((Split-Path -Leaf $saveIn) -eq '0009000000000001') { $saveIn } else { Join-Path $saveIn '0009000000000001' }
    if (!(Test-Path -LiteralPath $src -PathType Container)) {
        $found = Get-ChildItem -LiteralPath $saveIn -Directory -Recurse -Depth 2 -Filter '0009000000000001' -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($found) { $src = $found.FullName }
    }
    if (!(Test-Path -LiteralPath $src -PathType Container)) { throw "That save has no 0009000000000001 folder: $saveIn" }
    $current = Join-Path $saves '0009000000000001'
    if (Test-Path -LiteralPath $current) {
        $backup = Join-Path $vodka ('save-backups\{0:yyyyMMdd-HHmmss}' -f (Get-Date))
        New-Item -ItemType Directory -Force $backup | Out-Null
        Copy-Item -LiteralPath $current -Destination $backup -Recurse -Force
        Write-Host "Your current save was copied to $backup"
        Remove-Item -LiteralPath $current -Recurse -Force
    }
    New-Item -ItemType Directory -Force $saves | Out-Null
    Copy-Item -LiteralPath $src -Destination $saves -Recurse -Force
    if ($tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
    Write-Host "Using the save from $src"
}

$hostAddress = Ask 'Host address: VPN IPv4 (ask the host), or 127.0.0.1 if the server runs on this PC' 'host'
$parsed = $null
if (![Net.IPAddress]::TryParse($hostAddress, [ref]$parsed) -or $parsed.AddressFamily -ne [Net.Sockets.AddressFamily]::InterNetwork -or $parsed.ToString() -ne $hostAddress -or $hostAddress -eq '0.0.0.0') { throw 'Enter the host IPv4, without a port.' }
$player = Ask 'Your player name' 'name'
if (!$player -or [Text.Encoding]::UTF8.GetByteCount($player) -gt 24 -or $player -match '[\p{Cc}]') { throw 'Player name must be 1 to 24 UTF-8 bytes.' }
$saved['host'] = $hostAddress; $saved['name'] = $player; Save-Answers
$secret = Read-Host 'Server password (Enter when none)' -AsSecureString

$env:SIXM_PASSWORD = [Net.NetworkCredential]::new('', $secret).Password
$env:SIXM_SERVER = "${hostAddress}:7777"
$env:SIXM_NAME = $player
$env:SIXM_ENABLED = '1'
$env:SIXM_PUPPETS = '1'
$env:SIXM_DEDICATED = '1'
$env:SIXM_OVERLAY = '0'
# VODKA hooks look_pull (the frame hook) itself: keep the mod's off (docs/sixm/vodka-facts.md).
$env:SIXM_GAME_THREAD = '0'
# World sync: on here always; it only does anything when the host's server has it switched on.
$env:SIXM_AMBIENT = '1'
$env:SIXM_AMBIENT_PEDS = '1'
$presets = Join-Path $PSScriptRoot 'presets\locations.tsv'
if (Test-Path -LiteralPath $presets) { $env:SIXM_PRESETS = $presets }
$env:SIXM_LOG = Join-Path $mods 'sixm-lan-client.log'
$env:SIXM_CLIENT_STATUS = Join-Path $mods 'sixm-lan-status.json'

# The client log is replaced at every start. The last session's is kept first (a crash is in it):
# <VODKA folder>\sixm-logs\<when that session ended>, the ten newest. Send-Logs-Vodka.cmd zips them.
$keep = Join-Path $vodka 'sixm-logs'
$last = @($env:SIXM_LOG, $env:SIXM_CLIENT_STATUS) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf }
if ($last) {
    $when = ($last | ForEach-Object { (Get-Item -LiteralPath $_).LastWriteTime } | Sort-Object | Select-Object -Last 1)
    $dir = Join-Path $keep ('{0:yyyyMMdd-HHmmss}' -f $when)
    if (!(Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Force $dir | Out-Null
        $last | ForEach-Object { Copy-Item -LiteralPath $_ -Destination $dir -Force }
    }
    Get-ChildItem -LiteralPath $keep -Directory | Sort-Object Name -Descending | Select-Object -Skip 10 | ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force }
}

Write-Host ''
Write-Host "Opening VODKA's launcher as $player -> ${hostAddress}:7777. Press Play there."
Write-Host "Check VODKA's Console page for: Mod sixm-... loaded. Client log: $env:SIXM_LOG"
try { Start-Process -WorkingDirectory $vodka $launcher } finally { Remove-Item Env:SIXM_PASSWORD -ErrorAction SilentlyContinue }
