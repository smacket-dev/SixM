$ErrorActionPreference = 'Stop'
# Hosts a ReVIved session on this PC's Radmin VPN / Hamachi address (UDP 7777).
$exe = Join-Path $PSScriptRoot 'server\revived-server.exe'
if (!(Test-Path -LiteralPath $exe)) { throw 'Extract the whole tester ZIP before starting.' }
$vpn = @(Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object {
    $_.InterfaceAlias -match 'Radmin|Hamachi' } | Select-Object -ExpandProperty IPAddress)
if ($vpn.Count -gt 0) { Write-Host "VPN address(es) found: $($vpn -join ', ')" }
$bind = (Read-Host "Your VPN IPv4 to host on$(if ($vpn.Count -gt 0) { " [Enter = $($vpn[0])]" })").Trim()
if (!$bind -and $vpn.Count -gt 0) { $bind = $vpn[0] }
$parsed = $null
if (![Net.IPAddress]::TryParse($bind, [ref]$parsed) -or $parsed.AddressFamily -ne [Net.Sockets.AddressFamily]::InterNetwork) { throw 'Enter an IPv4 address such as 26.x.x.x (Radmin) or 25.x.x.x (Hamachi).' }
$secret = Read-Host 'Session password for ReVIved (Enter for none)'
# World sync: one player's game (the first to join) supplies the traffic and pedestrians everyone sees.
$world = (Read-Host 'Share traffic and pedestrians between players? [Y/n]').Trim()
$ambient = if ($world -match '^[nN]') { 'false' } else { 'true' }
$config = Join-Path $PSScriptRoot 'server\revived-server.toml'
@"
port = 7777
bind = "$bind"
password = "$($secret -replace '"','')"
max_players = 16
motd = "ReVIved session"
ambient = $ambient
"@ | Set-Content -LiteralPath $config -Encoding ASCII
Write-Host ''
Write-Host "World sync (shared traffic and pedestrians): $ambient"
Write-Host "Tell the other players: host $bind, port 7777$(if ($secret) { ', and the session password' })."
Write-Host 'Windows may ask to allow revived-server.exe through the firewall: allow it on Private networks.'
Write-Host 'Leave this window open while you play. Ctrl+C stops the server.'
Write-Host ''
$log = Join-Path $PSScriptRoot ("server\server-{0:yyyyMMdd-HHmmss}.log" -f (Get-Date))
& $exe --config $config 2>&1 | Tee-Object -FilePath $log
