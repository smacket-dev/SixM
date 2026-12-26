# Exercise the kit collector with synthetic client, host and earlier-session files.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$oldAppData = $env:APPDATA
$temp = Join-Path ([IO.Path]::GetTempPath()) ("sixm-export-" + [guid]::NewGuid())
$root = (New-Item -ItemType Directory -Path $temp).FullName
function Read-ReportArchive([string]$Path) {
    $archive = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        foreach ($entry in $archive.Entries) {
            $entry.FullName
            $reader = [IO.StreamReader]::new($entry.Open())
            try { $reader.ReadToEnd() } finally { $reader.Dispose() }
        }
    } finally { $archive.Dispose() }
}
try {
    $env:APPDATA = $root
    $session = Join-Path $root 'SixM\sessions\PrivateName'
    foreach ($dir in $session, "$root\mods", "$root\bin", "$root\logs") {
        New-Item -Path $dir -ItemType Directory -Force | Out-Null
    }
    # Run a copy so even the opt-in raw test cannot collect a real server's files.
    $scriptFile = Join-Path $root 'Send-Logs-Vodka.ps1'
    Copy-Item -LiteralPath "$PSScriptRoot\Send-Logs-Vodka.ps1" -Destination $scriptFile
    $options = @{ VodkaRoot = $root; PlayerName = 'PrivateName'; OutputDirectory = $root; NoExplorer = $true }
    Set-Content "$root\mods\sixm-lan-status.json" '{broken'
    try { & $scriptFile @options; throw 'Accepted empty report' }
    catch { if ($_.Exception.Message -notlike 'No matching SixM*') { throw } }
    if (Get-ChildItem -LiteralPath $root -Filter '*.zip') { throw 'Left an empty zip' }
    Set-Content "$root\bin\larp.exe" 'fixture'
    Set-Content "$root\logs\play.log" 'PrivateHost'
    Set-Content "$session\session.toml" 'PrivateMetadata'
    Set-Content "$session\other.key" 'PrivateKey'
    Set-Content "$session\client-2.log" '[  1.100] #2 "PrivateName" joined'
    Set-Content "$root\mods\sixm-lan-status.json" '{"snapshots":4368,"states_sent":"PrivateName","in_world":false,"me":{"x":778899}}'
    @(
        '[  0.001] SixM 0.0.92 loaded from C:\Users\PrivateName'
        '[  0.002] runs on larp-more-better sha-PrivateHash, game 1.0.2.1'
        '[  0.003] dedicated disabled: PrivateReason'
        '[  0.004] net: connecting to 192.0.2.1:7777'
        '[  0.005] chat: PrivateChat'
        '[  5.001] joined as #1, in world false, sent 0, snapshots 90, rtt 2.5 ms, me at 778899'
    ) | Set-Content "$root\mods\sixm-lan-client.log"
    New-Item -ItemType Directory -Path "$root\server" | Out-Null
    Set-Content "$root\server\server-PrivateHost.log" '[ 60.000] status: 2 players [(0, [(1, "PrivateName")])], 0 bad datagrams, 0 unrelayed events'
    & $scriptFile @options
    $zip = Get-ChildItem -LiteralPath $root -Filter 'SixM-diagnostics-*.zip'
    $report = (Read-ReportArchive $zip.FullName) -join "`n"
    if ($zip.Name -match 'Private' -or $report -match 'Private|192\.0\.2\.1|778899|Users|session\.toml|other\.key') {
        throw 'Private data in default diagnostics'
    }
    foreach ($expected in 'host=larp-more-better','peer=joined','players=2','snapshots=4368','remote_bodies=disabled','rtt_ms=2.5') {
        if (!$report.Contains($expected)) { throw "Missing $expected" }
    }
    & $scriptFile @options -IncludeRaw
    $zip = Get-ChildItem -LiteralPath $root -Filter 'SixM-raw-logs-*.zip'
    $raw = (Read-ReportArchive $zip.FullName) -join ' '
    if ($raw -notmatch 'PrivateHost' -or $raw -notmatch 'PrivateChat' -or $raw -match 'PrivateKey|PrivateMetadata') {
        throw 'Unexpected raw collection'
    }
    'PASS default diagnostics, opt-in raw logs and empty export cleanup'
} finally {
    $env:APPDATA = $oldAppData
    if ($root -eq [IO.Path]::GetFullPath($temp) -and (Split-Path $root -Leaf) -match '^sixm-export-[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}
