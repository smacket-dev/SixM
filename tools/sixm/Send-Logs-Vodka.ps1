# SixM: puts this PC's SixM logs into one ZIP on the Desktop, to send to the host after a crash or a test.
# SixM's version of upstream's Send-Logs.ps1, for VODKA's layout. The launcher also runs it with larp's folder as
# -VodkaRoot; larp's own logs\play.log then goes in instead of VODKA's log.
# In it: the newest client log and status, the sessions Join-Vodka kept (<VODKA folder>\sixm-logs, the five
# newest), the end of VODKA's own log (%APPDATA%\app.skuza.vodka\logs\launcher.log, last 8 MB: it only grows),
# the SixM launcher's session logs and, on the host's PC, the server logs.
# Logs only: no game files, no saves, no password.
param([string]$VodkaRoot, [string]$PlayerName, [switch]$NoExplorer)
$ErrorActionPreference = 'Stop'
$settingsFile = Join-Path $env:APPDATA 'SixM\join.json'
if (!(Test-Path -LiteralPath $settingsFile)) { $settingsFile = Join-Path $env:APPDATA 'ReVIved\join.json' }  # older kits
$vodka = $null; $name = 'player'
if (Test-Path -LiteralPath $settingsFile) {
    try { $s = Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json; $vodka = $s.vodka; if ($s.name) { $name = $s.name } } catch {}
}
if ($VodkaRoot) { $vodka = $VodkaRoot; $name = $PlayerName }
elseif (!$vodka -or !(Test-Path -LiteralPath $vodka)) { $vodka = (Read-Host 'Path to your VODKA folder').Trim().Trim('"') }
if (!(Test-Path -LiteralPath $vodka -PathType Container)) { throw "No such folder: $vodka" }
$stamp = '{0:yyyyMMdd-HHmmss}' -f (Get-Date)
$safe = ($name -replace '[^A-Za-z0-9_-]', '_')
$work = Join-Path $env:TEMP ("sixm-logs-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $work | Out-Null
$count = 0
function Take([string]$path, [string]$into) {
    if (Test-Path -LiteralPath $path -PathType Leaf) {
        $to = Join-Path $work $into
        New-Item -ItemType Directory -Force $to | Out-Null
        Copy-Item -LiteralPath $path -Destination $to -Force
        $script:count++
    }
}
# The last $bytes of a file that may be open and growing (VODKA writes to it while running).
function Take-Tail([string]$path, [string]$into, [long]$bytes) {
    if (!(Test-Path -LiteralPath $path -PathType Leaf)) { return }
    $to = Join-Path $work $into
    New-Item -ItemType Directory -Force $to | Out-Null
    $in = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
    try {
        $start = [Math]::Max(0, $in.Length - $bytes)
        $in.Seek($start, 'Begin') | Out-Null
        $out = [IO.File]::Create((Join-Path $to (Split-Path -Leaf $path)))
        try { $in.CopyTo($out) } finally { $out.Dispose() }
    } finally { $in.Dispose() }
    $script:count++
}
foreach ($f in @('mods\sixm-lan-client.log', 'mods\sixm-lan-status.json', 'mods\sixm.log',
             'mods\revived-lan-client.log', 'mods\revived-lan-status.json', 'mods\revived.log')) {
    Take (Join-Path $vodka $f) 'newest'
}
if (Test-Path -LiteralPath (Join-Path $vodka 'bin\larp.exe') -PathType Leaf) {
    foreach ($f in 'play.log', 'play.log.err') { Take-Tail (Join-Path $vodka "logs\$f") 'larp' 8MB }
} else {
    Take-Tail (Join-Path $env:APPDATA 'app.skuza.vodka\logs\launcher.log') 'vodka' 8MB
}
foreach ($kept in (Join-Path $vodka 'sixm-logs'), (Join-Path $vodka 'revived-logs')) {  # revived-logs: older kits
if (Test-Path -LiteralPath $kept) {
    Get-ChildItem -LiteralPath $kept -Directory | Sort-Object Name -Descending | Select-Object -First 5 | ForEach-Object {
        $d = $_; Get-ChildItem -LiteralPath $d.FullName -File | ForEach-Object { Take $_.FullName (Join-Path 'earlier' $d.Name) }
    }
}
}
$sessions = Join-Path $env:APPDATA 'SixM\sessions'
if (!(Test-Path -LiteralPath $sessions)) { $sessions = Join-Path $env:APPDATA 'ReVIved\sessions' }  # before the launcher moved it
if (Test-Path -LiteralPath $sessions) {
    Get-ChildItem -LiteralPath $sessions -Directory | Sort-Object LastWriteTime -Descending | Select-Object -First 5 | ForEach-Object {
        $d = $_; Get-ChildItem -LiteralPath $d.FullName -File | Where-Object { $_.Length -lt 20MB } | ForEach-Object { Take $_.FullName (Join-Path 'launcher' $d.Name) }
    }
}
Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'server') -Filter 'server-*.log' -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 3 | ForEach-Object { Take $_.FullName 'server' }
if ($count -eq 0) { Remove-Item -LiteralPath $work -Recurse -Force; throw "No SixM logs found under $vodka." }
$zip = Join-Path ([Environment]::GetFolderPath('Desktop')) "SixM-logs-$safe-$stamp.zip"
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::CreateFromDirectory($work, $zip)
Remove-Item -LiteralPath $work -Recurse -Force
Write-Host ''
Write-Host "$count log files are in: $zip"
Write-Host 'Send that ZIP to the host (Discord is fine). Say what you were doing and roughly when it crashed.'
if (!$NoExplorer) { Start-Process explorer.exe "/select,`"$zip`"" }
