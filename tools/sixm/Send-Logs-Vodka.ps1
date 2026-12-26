# Export generated client diagnostics locally. -IncludeRaw is for private troubleshooting.
# PlayerName is accepted for compatibility with older launchers and never used in filenames.
param([string]$VodkaRoot, [string]$PlayerName, [switch]$NoExplorer,
      [switch]$IncludeRaw, [string]$OutputDirectory = [Environment]::GetFolderPath('Desktop'))
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
if (!$VodkaRoot) {
    foreach ($app in 'SixM','ReVIved') {
        $settings = Join-Path $env:APPDATA "$app\join.json"
        if (Test-Path -LiteralPath $settings) {
            try { $VodkaRoot = (Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json).vodka } catch {}
            break
        }
    }
    if (!$VodkaRoot -or !(Test-Path -LiteralPath $VodkaRoot -PathType Container)) {
        $VodkaRoot = (Read-Host 'Path to your VODKA, larp or LarpMoreBetter folder').Trim().Trim('"')
    }
}
if (!(Test-Path -LiteralPath $VodkaRoot -PathType Container)) { throw 'No such game host folder.' }

# Only emit known tokens and measurements. Never copy free text, names, coordinates or paths.
function Read-ClientDiagnostics([IO.Stream]$Source, [bool]$Status) {
    if ($Status -and $Source.Length -gt 2MB) { return }
    $offset = [Math]::Max([long]0, $Source.Length - 8MB)
    [void]$Source.Seek($offset, 'Begin')
    $reader = [IO.StreamReader]::new($Source)
    if ($Status) {
        try { $data = $reader.ReadToEnd() | ConvertFrom-Json } catch { return }
        if ($data.in_world -is [bool]) { "in_world=$($data.in_world)" }
        foreach ($key in 'states_sent','snapshots','rtt_ms') {
            $value = $data.$key
            if ($value -is [int] -or $value -is [long] -or $value -is [double]) {
                "$key=$($value.ToString([Globalization.CultureInfo]::InvariantCulture))"
            }
        }
        return
    }
    if ($offset) { [void]$reader.ReadLine() }
    while ($null -ne ($line = $reader.ReadLine())) {
        if ($line -cnotmatch '^\[\s*([0-9]{1,9}\.[0-9]{3})\] (.*)$') { continue }
        $at = $Matches[1]; $msg = $Matches[2]
        if ($msg -cmatch '^SixM ([0-9]+\.[0-9]+\.[0-9]+) loaded from ') {
            "$at client=$($Matches[1])"
        } elseif ($msg -cmatch '^runs on (larp-more-better|larp|vodka) [^,]+, game ([0-9]+(?:\.[0-9]+){2,3})$') {
            "$at host=$($Matches[1]) game=$($Matches[2])"
        } elseif ($msg -cmatch '^(joined|closed|connecting) as #[0-9]+, in world (true|false), sent ([0-9]+), snapshots ([0-9]+), rtt ([0-9.]+) ms') {
            "$at phase=$($Matches[1]) in_world=$($Matches[2]) states_sent=$($Matches[3]) snapshots=$($Matches[4]) rtt_ms=$($Matches[5])"
        } elseif ($msg -cmatch '^budget: ([0-9]+) ticks, avg ([0-9.]+) us, max ([0-9.]+) us, ([0-9]+) over ([0-9]+) us') {
            "$at ticks=$($Matches[1]) avg_us=$($Matches[2]) max_us=$($Matches[3]) over=$($Matches[4]) threshold_us=$($Matches[5])"
        } elseif ($msg -cmatch '^#[0-9]+ ".+" (joined|left)$') {
            "$at peer=$($Matches[1])"
        } elseif ($msg -cmatch '^status: ([0-9]+) players .*, ([0-9]+) bad datagrams, ([0-9]+) unrelayed events$') {
            "$at players=$($Matches[1]) bad_datagrams=$($Matches[2]) unrelayed_events=$($Matches[3])"
        } elseif ($msg.StartsWith('dedicated disabled:')) { "$at remote_bodies=disabled" }
        elseif ($msg.StartsWith('scripts: nui: browser ready')) { "$at browser=ready" }
        elseif ($msg -cmatch '^scripts: started (hud-example|loading-example)$') { "$at started=$($Matches[1])" }
    }
}

function Add-ClientReport([string]$Path, [string]$Group) {
    if (!(Test-Path -LiteralPath $Path -PathType Leaf)) { return }
    $file = Get-Item -LiteralPath $Path
    if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { return }
    $stream = [IO.File]::Open($file.FullName, 'Open', 'Read', 'ReadWrite')
    try {
        if ($IncludeRaw) {
            $entry = $archive.CreateEntry("$Group/$($file.Name)").Open()
            try {
                [void]$stream.Seek([Math]::Max([long]0, $stream.Length - 8MB), 'Begin')
                $stream.CopyTo($entry)
            } finally { $entry.Dispose() }
        } else {
            $lines = @(Read-ClientDiagnostics $stream ($file.Extension -eq '.json'))
            if (!$lines.Count) { return }
            $writer = [IO.StreamWriter]::new($archive.CreateEntry("$Group/report-$script:count.txt").Open())
            try { foreach ($line in $lines) { $writer.WriteLine($line) } } finally { $writer.Dispose() }
        }
        $script:count++
    } finally { $stream.Dispose() }
}

$label = if ($IncludeRaw) { 'raw-logs' } else { 'diagnostics' }
$zip = Join-Path $OutputDirectory ("SixM-$label-{0:yyyyMMdd-HHmmss-fff}.zip" -f (Get-Date))
$count = 0
$archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
$complete = $false
try {
    foreach ($prefix in 'sixm','revived') {
        foreach ($suffix in '-lan-client.log','-lan-status.json','.log') {
            Add-ClientReport (Join-Path $VodkaRoot "mods\$prefix$suffix") 'newest'
        }
    }
    $sessions = Join-Path $env:APPDATA 'SixM\sessions'
    if (!(Test-Path -LiteralPath $sessions)) { $sessions = Join-Path $env:APPDATA 'ReVIved\sessions' }
    $index = 0
    foreach ($base in $sessions, (Join-Path $VodkaRoot 'sixm-logs'), (Join-Path $VodkaRoot 'revived-logs')) {
        if (!(Test-Path -LiteralPath $base -PathType Container)) { continue }
        $dirs = Get-ChildItem -LiteralPath $base -Directory -Attributes !ReparsePoint | Sort-Object LastWriteTime -Descending | Select-Object -First 5
        foreach ($dir in $dirs) {
            $index++
            foreach ($file in (Get-ChildItem -LiteralPath $dir.FullName -File)) {
                if ($file.Name -match '^(?:(?:sixm|revived)-lan-)?(?:client(?:-[0-9]+)?\.log|status(?:-[0-9]+)?\.json)$') {
                    Add-ClientReport $file.FullName "session-$index"
                }
            }
        }
    }
    if ($IncludeRaw) {
        if (Test-Path -LiteralPath (Join-Path $VodkaRoot 'bin\larp.exe') -PathType Leaf) {
            foreach ($name in 'play.log','play.log.err') { Add-ClientReport (Join-Path $VodkaRoot "logs\$name") 'larp' }
        } else {
            Add-ClientReport (Join-Path $env:APPDATA 'app.skuza.vodka\logs\launcher.log') 'vodka'
        }
    }
    Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'server') -Filter 'server-*.log' -File -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 3 | ForEach-Object { Add-ClientReport $_.FullName 'server' }
    if (!$count) { throw 'No matching SixM diagnostics found. Try again after a session.' }
    $complete = $true
} finally {
    $archive.Dispose()
    if (!$complete) { Remove-Item -LiteralPath $zip }
}
Write-Host "Created $zip with $count files."
if ($IncludeRaw) { Write-Warning 'Raw logs may contain identifying data and secrets. Review before sharing.' }
if (!$NoExplorer) { Start-Process explorer.exe "/select,`"$zip`"" }
