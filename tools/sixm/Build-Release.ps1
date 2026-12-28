# Build a SixM release archive and draft release notes.
#   SixM-<workspace version>-sixm.<n>.zip or SixM-v<X.Y.Z>.zip with -StableVersion X.Y.Z
#     SixM-<...>/SixM-Launcher.exe      the launcher (its updater swaps in any top-level .exe, so the name is free)
#     SixM-<...>/mods/sixm-<v>-sixm.<n>-lan.dll  built as revived.dll; the launcher finds it by its sixm- prefix and reads -sixm.<n> (launcher/src/sixm_version.rs)
#     SixM-<...>/server/sixm-server.exe (built as revived-server.exe), sixm-directory.exe, sixm-relay.exe, presets/, SHA256SUMS.txt
#     SixM-<...>/server/dotnet/SixM.DotNetHost.dll and SixM.Core.dll: C# resources (needs the .NET 10 SDK to build;
#       without it the archive has no C# support and C# resources say so when they start)
#     SixM-<...>/the kit scripts: tools/sixm/kit ones, with SixM's names put in as they're copied
#       (Convert-KitText below), preserving the original script inputs
# plus SixM-<...>-release-notes.md, a start for the GitHub release notes.
#
# Build first (from the repo root):
#   cargo build --release -p revived -p revived-server -p sixm-directory -p sixm-relay
#   cargo build --release --manifest-path launcher/Cargo.toml
# Then: powershell -File tools/sixm/Build-Release.ps1 -Sixm 1 [-Out target\sixm-release]
param(
    [Parameter(Mandatory,ParameterSetName='Legacy')][ValidateRange(1,65535)][int]$Sixm,
    [Parameter(Mandatory,ParameterSetName='Stable')][ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+$')][string]$StableVersion,
    [string]$TestResults,
    [switch]$Native,
    [string]$Out = 'target\sixm-release',
    # SixM v0.6: a key from `sixm-server --make-update-key`: also writes the signed list for servers' update_source
    # (docs/sixm/updates.md). Never commit it.
    [string]$UpdateKey,
    # With -UpdateKey: this release's Linux archive (Pack-Server.py or the Dockerfile), to sign both in one list.
    [string]$LinuxArchive
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Set-Location $root
if (-not [IO.Path]::IsPathRooted($Out)) { $Out = Join-Path $root $Out }
New-Item -ItemType Directory -Force $Out | Out-Null

function Get-CargoVersion($toml) {
    $line = Get-Content $toml | Where-Object { $_ -match '^version\s*=' } | Select-Object -First 1
    if ($line -notmatch '"([^"]+)"') { throw "No version in $toml" }
    $Matches[1]
}
function Find-Built($name, [string[]]$dirs) {
    $hit = $dirs | ForEach-Object { Join-Path $_ $name } | Where-Object { Test-Path $_ } |
        Sort-Object { (Get-Item $_).LastWriteTime } -Descending | Select-Object -First 1
    if (-not $hit) { throw "$name not built (looked in $($dirs -join ', '))" }
    $hit
}

# Kit scripts with SixM's names: the files they look for (sixm-*.dll, sixm-server.exe, sixm-server.toml),
# what they write (sixm-lan-client.log, sixm-logs, %APPDATA%\SixM), SIXM_* settings (the DLL copies them onto
# REVIVED_*) and the text players read. Older revived-* DLLs are still moved to mods-off; the probe keeps its name.
function Convert-KitText([string]$t) {
    $t = $t.Replace("'^revived(?:\.|-)'", "'^(?:revived|sixm)(?:\.|-)'")
    $t = $t.Replace('revived-probe-', '@@PROBE@@')
    foreach ($pair in @(
            @('ReVIvedMP', 'SixM'), @('ReVIved', 'SixM'), @('REVIVED_', 'SIXM_'),
            @('revived-server', 'sixm-server'), @('revived-lan-', 'sixm-lan-'), @('revived-logs', 'sixm-logs'),
            @('revived-save-', 'sixm-save-'), @("'revived-*.dll'", "'sixm-*.dll'"), @('revived-*.dll', 'sixm-*.dll'),
            @('Downloads\revived\', 'Downloads\sixm\'), @('revived.log', 'sixm.log'), @('revived-0.', 'sixm-0.'))) {
        $t = $t.Replace($pair[0], $pair[1])
    }
    $t.Replace('@@PROBE@@', 'revived-probe-')
}

$ver = Get-CargoVersion 'Cargo.toml'
$lver = Get-CargoVersion 'launcher\Cargo.toml'
if ($PSCmdlet.ParameterSetName -eq 'Stable') {
    if ($ver -cne $StableVersion -or $ver.StartsWith('0.0.')) { throw 'Expected a matching stable workspace version from 0.1.0 onward' }
    foreach ($part in $ver.Split('.')) {
        if ($part -cne ([uint16]$part).ToString()) { throw 'Noncanonical stable version' }
    }
    $version = $ver
    $name = "SixM-v$version"
    $buildOption = "-StableVersion $version"
} else {
    $version = "$ver-sixm.$Sixm"
    $name = "SixM-$version"
    $buildOption = "-Sixm $Sixm"
}
$rel = 'target\release', 'target\x86_64-pc-windows-msvc\release', 'target\x86_64-pc-windows-gnu\release'
$lrel = 'launcher\target\release', 'launcher\target\x86_64-pc-windows-msvc\release', 'launcher\target\x86_64-pc-windows-gnu\release'

# The release notes are built from these files, so refuse stale entries before packaging.
function Get-FirstSection([string]$Path) {
    $line = Get-Content -LiteralPath $Path | Where-Object { $_ -like '## *' } | Select-Object -First 1
    if (-not $line) { throw "No section heading in $Path" }
    $line
}
if ((Get-FirstSection 'CHANGELOG.md') -cnotlike "## $version (*) * Launcher $lver") {
    throw "Add a CHANGELOG.md entry headed like '## $version (experimental) - Launcher $lver' first."
}
if ((Get-FirstSection 'docs\sixm\KNOWN-ISSUES.md') -cnotlike "## * $version") {
    throw "Update the first KNOWN-ISSUES.md heading to name $version first."
}

$dir = Join-Path $Out $name
if ($Native) { $rel = @($rel[0]); $lrel = @($lrel[0]) }
if ((Test-Path -LiteralPath $dir) -or (Test-Path -LiteralPath "$dir.zip") -or
    (Test-Path -LiteralPath "$dir-release-notes.md")) { throw 'Build already exists. Choose a new output folder.' }
New-Item -ItemType Directory -Force "$dir\mods", "$dir\server", "$dir\presets" | Out-Null
Copy-Item (Find-Built 'revived.dll' $rel) "$dir\mods\sixm-$version-lan.dll"
Copy-Item (Find-Built 'revived-server.exe' $rel) "$dir\server\sixm-server.exe"
[IO.File]::WriteAllText("$dir\server\BUILD.txt", "$version`n")  # SixM v0.6: the server compares updates with this
Copy-Item (Find-Built 'sixm-directory.exe' $rel) "$dir\server\sixm-directory.exe"  # SixM v0.3: self-hosted directory
Copy-Item (Find-Built 'sixm-relay.exe' $rel) "$dir\server\sixm-relay.exe"  # SixM: self-hosted relay (docs/sixm/hosting.md)
Copy-Item (Find-Built 'revived-launcher.exe' $lrel) "$dir\SixM-Launcher.exe"
Copy-Item 'tools\sixm\kit\locations.tsv' "$dir\presets\"
Copy-Item -LiteralPath 'LICENSE', 'LEGAL.md', 'launcher\NOTICE.md' -Destination $dir
Copy-Item -LiteralPath 'CHANGELOG.md','tools\sixm\UPGRADE.md' -Destination $dir
Copy-Item -LiteralPath 'tools\sixm\sixm-server.example.toml' -Destination "$dir\server"
# Editor typings for script authors (docs/sixm/scripting.md#editor-typings).
New-Item -ItemType Directory -Force "$dir\server\types" | Out-Null
Copy-Item -Recurse 'crates\sixm-lua-core\types' "$dir\server\types\lua"
Copy-Item -Recurse 'crates\sixm-js\types' "$dir\server\types\js"
# SixM v0.4: the C# runtime's managed host, beside the server (crates/sixm-dotnet finds it in server\dotnet).
if (Get-Command dotnet -ErrorAction SilentlyContinue) {
    # The .NET 10 SDK on Windows rejects an -o folder named "dotnet" (MSB1008: it passes the path as a
    # second project), so publish beside it and rename. Seen on the Azure test VM, SDK 10.0.405.
    dotnet publish 'dotnet\SixM.DotNetHost' -c Release --nologo -o "$dir\server\dotnet-publish"
    if ($LASTEXITCODE) { throw 'dotnet publish of SixM.DotNetHost failed' }
    Rename-Item -LiteralPath "$dir\server\dotnet-publish" 'dotnet'
    Remove-Item -Path "$dir\server\dotnet\*.pdb" -ErrorAction SilentlyContinue
} else {
    Write-Warning 'No .NET SDK: this archive has no C# runtime (server\dotnet is missing).'
}
[IO.File]::AppendAllText("$dir\NOTICE.md", "`n`n" + [IO.File]::ReadAllText("$root\client\src\overlay\nametags\DejaVu-LICENSE"))
# SixM v0.5: the browser UI links Microsoft's WebView2 loader (BSD-3-Clause), whose notice binaries must carry.
[IO.File]::AppendAllText("$dir\NOTICE.md", "`n`n" + [IO.File]::ReadAllText("$root\client\src\sixm\nui\WebView2-LICENSE.txt"))
# Code and names from ViceHook, and names from gtavi-natives-db (MIT), whose notices binaries must carry.
[IO.File]::AppendAllText("$dir\NOTICE.md", "`n`n" + [IO.File]::ReadAllText("$root\crates\sixm-natives\data\LICENSE-MIT.txt"))
$commit = git rev-parse --verify HEAD
if ($LASTEXITCODE) { throw 'Cannot determine source revision' }
@"
# SixM $version source

Corresponding source, license notices and locked dependency revisions are available
at https://github.com/smacket-dev/SixM/tree/$commit .
Download https://github.com/smacket-dev/SixM/archive/$commit.zip for a copy without Git.
See client/Cargo.toml for VIper and both Cargo.lock files for exact dependencies.
On Windows x64 with Rust MSVC and Visual Studio C++ tools, run
tools/sixm/Build-Candidate.ps1 $buildOption from a clean checkout.
"@ | Set-Content -Encoding utf8 "$dir\SOURCE.md"
# Relative links only work inside the repository, so the packed copy's point at this commit.
$issues = [IO.File]::ReadAllText("$root\docs\sixm\KNOWN-ISSUES.md") -replace '\]\((?!https?://|#)([^)]+)\)',
    "](https://github.com/smacket-dev/SixM/blob/$commit/docs/sixm/`$1)"
[IO.File]::WriteAllText("$dir\KNOWN-ISSUES.md", $issues)
if ($TestResults) {
    Copy-Item -LiteralPath $TestResults -Destination "$dir\TEST-RESULTS.md"
} else {
    'Local build only. No test evidence supplied.' | Set-Content "$dir\TEST-RESULTS.md"
}
# Host script and test list (renamed as packed); VODKA's join, send-logs and start-here from tools\sixm
# (Join-Larp and Send-Logs expect larp's folder layout).
foreach ($f in 'sixm\kit\Host-Server.cmd', 'sixm\kit\Host-Server.ps1', 'sixm\kit\TESTS.md',
               'sixm\Join-Vodka.cmd', 'sixm\Join-Vodka.ps1', 'sixm\Send-Logs-Vodka.cmd', 'sixm\Send-Logs-Vodka.ps1', 'sixm\START-HERE.md') {
    $text = [IO.File]::ReadAllText("$root\tools\$f") -replace '0\.0\.55', $ver
    # SixM: kit gets SixM's names as it is packed; the other tools\sixm scripts already have them.
    if ($f -like 'sixm\kit\*') { $text = Convert-KitText $text }
    [IO.File]::WriteAllText("$dir\$(Split-Path -Leaf $f)", $text)
}

# SHA256SUMS.txt, in the same form as sha256sum (the launcher's updater checks every file against it).
$files = Get-ChildItem -Recurse -File $dir | ForEach-Object { $_.FullName.Substring($dir.Length + 1) } | Sort-Object
$sums = foreach ($f in $files) { '{0}  {1}' -f (Get-FileHash "$dir\$f" -Algorithm SHA256).Hash.ToLower(), ($f -replace '\\', '/') }
[IO.File]::WriteAllText("$dir\SHA256SUMS.txt", ($sums -join "`n") + "`n")

# The zip, with forward slashes in entry names (Compress-Archive on Windows PowerShell 5.1 writes backslashes).
$zip = Join-Path $Out "$name.zip"
$archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
try {
    foreach ($f in $files + 'SHA256SUMS.txt') {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, "$dir\$f", "$name/$($f -replace '\\', '/')", 'Optimal')
    }
} finally { $archive.Dispose() }
$zsum = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
if ($UpdateKey) {
    $archives = @("windows-x86_64=$name.zip")
    if ($LinuxArchive) {
        $leaf = Split-Path -Leaf $LinuxArchive
        if ($leaf -cnotmatch "^$([regex]::Escape($name))-(linux-[a-z0-9_]+)\.zip$") { throw "-LinuxArchive must be named $name-linux-<arch>.zip" }
        $archives += "$($Matches[1])=$leaf"
        if ([IO.Path]::GetFullPath($LinuxArchive) -ne [IO.Path]::GetFullPath((Join-Path $Out $leaf))) { Copy-Item -LiteralPath $LinuxArchive -Destination $Out }
    }
    & "$dir\server\sixm-server.exe" --sign-update $UpdateKey $Out "$version" @archives
    if ($LASTEXITCODE) { throw 'Signing the update list failed' }
}

# This version's part of a file: its first "## " section, without the heading, up to a "### " one. GitHub shows line
# breaks in release notes, so wrapped lines are joined.
function Get-NotesSection([string]$Path) {
    $lines = [IO.File]::ReadAllText($Path) -split '\r?\n'
    $from = 0
    while ($lines[$from] -notlike '## *') { $from++ }
    $part = foreach ($line in $lines[($from + 1)..($lines.Count - 1)]) { if ($line -match '^##') { break }; $line }
    ($part -join "`n").Trim() -replace '(?<=\S)\n *(?=[^\s\-#|])', ' '
}
# The release notes. The updater reads "Launcher x.y.z" from them, so keep that line.
@"
SixM $version - Launcher $lver

$(Get-NotesSection "$dir\CHANGELOG.md")

## Get started

You need Windows, VODKA or larp, and your own copy of the game. Extract **$name.zip** into a new folder, start **SixM-Launcher.exe** and follow START-HERE.md. Read UPGRADE.md before replacing a build.

[Every change](https://github.com/smacket-dev/SixM/blob/$commit/CHANGELOG.md) - [Source of this build](https://github.com/smacket-dev/SixM/tree/$commit) - Credits are in LEGAL.md, NOTICE.md and LICENSE.

## Known issues

$(Get-NotesSection "$dir\KNOWN-ISSUES.md")

## Automated checks

$(([IO.File]::ReadAllText("$dir\TEST-RESULTS.md") -replace '(?m)^# .*\r?\n', '').Trim())

SHA-256 of the zip: ``$zsum``
"@ | Set-Content -Encoding utf8 "$Out\$name-release-notes.md"
"$zip"
"SHA-256 $zsum"
"Release notes draft: $Out\$name-release-notes.md"
