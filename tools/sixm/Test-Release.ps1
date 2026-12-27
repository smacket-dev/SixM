# Check a Build-Release.ps1 zip and its adjacent release notes on Windows.
# Example: .\tools\sixm\Test-Release.ps1 -Zip $zip -Candidate -TestTampering
# Pin versions from the build job and pass a trusted -Sha256 for a downloaded copy.
# Internal checksums alone cannot establish the origin of a release.
param(
    [Parameter(Mandatory)][string]$Zip,
    [string]$WorkspaceVersion,
    [string]$StableVersion,
    [string]$LauncherVersion,
    [ValidateRange(1, 65535)][int]$Revision,
    [ValidatePattern('^[0-9a-fA-F]{64}$')][string]$Sha256,
    [ValidatePattern('^[0-9a-fA-F]{64}$')][string]$TestedServerSha256,
    [switch]$Candidate,
    [switch]$TestTampering
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem

function Read-ReleaseEntry([IO.Compression.ZipArchiveEntry]$Entry) {
    # Bound the read even if a deflate stream disagrees with the directory.
    $reader = [IO.BinaryReader]::new($Entry.Open())
    try {
        $bytes = $reader.ReadBytes([int]$Entry.Length + 1)
        if ($bytes.Length -ne $Entry.Length) { throw 'Incorrect zip entry length' }
        return ,$bytes
    } finally { $reader.Dispose() }
}

# SixM v0.4: the C# host's files in server/dotnet are .NET assemblies (IL, usually AnyCPU PE32), not x64
# native images, so they get their own check: an executable PE image with a CLR runtime header (the host
# is an app assembly, so it lacks the DLL flag even though it ends in .dll).
function Assert-ManagedAssembly([string]$Name, [byte[]]$Bytes) {
    if ($Bytes.Length -lt 64 -or [BitConverter]::ToUInt16($Bytes, 0) -ne 0x5a4d) {
        throw "Missing DOS header in $Name"
    }
    $pe = [BitConverter]::ToInt32($Bytes, 60)
    if ($pe -lt 64 -or $pe -gt $Bytes.Length - 26 -or [BitConverter]::ToUInt32($Bytes, $pe) -ne 0x4550 -or
        [BitConverter]::ToUInt16($Bytes, $pe + 4) -notin 0x14c, 0x8664) {
        throw "Invalid PE header in $Name"
    }
    $optional = [BitConverter]::ToUInt16($Bytes, $pe + 20)
    $flags = [BitConverter]::ToUInt16($Bytes, $pe + 22)
    $opt = $pe + 24
    $dirs = switch ([BitConverter]::ToUInt16($Bytes, $opt)) { 0x10b { 96 } 0x20b { 112 } default { -1 } }
    if ($dirs -lt 0 -or $optional -lt $dirs + 15 * 8 -or $opt + $optional -gt $Bytes.Length -or
        ($flags -band 2) -eq 0 -or [BitConverter]::ToUInt32($Bytes, $opt + $dirs - 4) -lt 15) {
        throw "Invalid PE optional header or image type in $Name"
    }
    if ([BitConverter]::ToUInt32($Bytes, $opt + $dirs + 14 * 8) -eq 0 -or
        [BitConverter]::ToUInt32($Bytes, $opt + $dirs + 14 * 8 + 4) -eq 0) {
        throw "No .NET runtime header in $Name"
    }
}

function Assert-ReleaseBinary([string]$Name, [byte[]]$Bytes) {
    if ($Bytes.Length -lt 64 -or [BitConverter]::ToUInt16($Bytes, 0) -ne 0x5a4d) {
        throw "Missing DOS header in $Name"
    }
    $pe = [BitConverter]::ToInt32($Bytes, 60)
    if ($pe -lt 64 -or $pe -gt $Bytes.Length - 26 -or
        [BitConverter]::ToUInt32($Bytes, $pe) -ne 0x4550 -or
        [BitConverter]::ToUInt16($Bytes, $pe + 4) -ne 0x8664 -or
        [BitConverter]::ToUInt16($Bytes, $pe + 24) -ne 0x20b) {
        throw "Invalid x64 PE header in $Name"
    }
    $sections = [BitConverter]::ToUInt16($Bytes, $pe + 6)
    $optional = [BitConverter]::ToUInt16($Bytes, $pe + 20)
    $flags = [BitConverter]::ToUInt16($Bytes, $pe + 22)
    if ($sections -eq 0 -or $optional -lt 112 -or
        $pe + 24 + $optional + 40 * $sections -gt $Bytes.Length -or
        ($flags -band 2) -eq 0 -or [bool]($flags -band 0x2000) -ne $Name.EndsWith('.dll')) {
        throw "Invalid PE sections or image type in $Name"
    }
    if ($Name -eq 'SixM-Launcher.exe') {
        # FileVersionInfo needs a path. Never extract to an archive-supplied name.
        $temp = [IO.Path]::GetTempFileName()
        try {
            [IO.File]::WriteAllBytes($temp, $Bytes)
            $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($temp)
            if ($info.ProductName -cne 'SixM Launcher' -or $info.ProductVersion -cne $launcher) {
                throw 'Launcher version resource disagrees with the release notes'
            }
        } finally { Remove-Item -LiteralPath $temp }
    }
}

function Assert-ReleaseContents([IO.Compression.ZipArchive]$Archive) {
    $required = @(
        'SHA256SUMS.txt', 'SixM-Launcher.exe', "mods/sixm-$version-lan.dll",
        'server/sixm-server.exe', 'presets/locations.tsv', 'LICENSE', 'LEGAL.md',
        'NOTICE.md', 'START-HERE.md', 'TESTS.md', 'Host-Server.cmd', 'Host-Server.ps1',
        'Join-Vodka.cmd', 'Join-Vodka.ps1', 'Send-Logs-Vodka.cmd', 'Send-Logs-Vodka.ps1'
    )
    $docs = @('CHANGELOG.md', 'KNOWN-ISSUES.md', 'SOURCE.md', 'TEST-RESULTS.md',
              'UPGRADE.md', 'server/sixm-server.example.toml', 'server/sixm-directory.exe', 'server/sixm-relay.exe',  # SixM v0.3: the directory
              'server/BUILD.txt',  # SixM v0.6: the server's release number for updates
              'server/types/lua/shared.lua', 'server/types/lua/server.lua', 'server/types/lua/client.lua',  # editor typings
              'server/types/js/shared.d.ts', 'server/types/js/server.d.ts', 'server/types/js/client.d.ts', 'server/types/js/node.d.ts')
    # SixM v0.4: C# support, only there when the .NET SDK built the archive: allowed, never required.
    $optional = 'SixM.Core.dll', 'SixM.Core.xml', 'SixM.DotNetHost.deps.json', 'SixM.DotNetHost.dll',
             'SixM.DotNetHost.runtimeconfig.json', 'SixM.DotNetHost.xml' | ForEach-Object { "server/dotnet/$_" }
    # Exact ordinal allowlist also excludes traversal, drives, alternate streams,
    # duplicate case variants, saves, logs, personal config and extra executables.
    $allowed = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($name in $required + $docs + $optional) { [void]$allowed.Add("$stem/$name") }
    $entries = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
    foreach ($entry in $Archive.Entries) {
        if (!$allowed.Remove($entry.FullName)) { throw 'Forbidden or duplicate archive path' }
        $name = $entry.FullName.Substring($stem.Length + 1)
        $kind = ($entry.ExternalAttributes -shr 16) -band 0xf000
        if ($kind -notin 0, 0x8000 -or ($entry.ExternalAttributes -band 0x410)) {
            throw "Expected a regular file for $name"
        }
        $limit = if ($name -match '\.(exe|dll)$') { 128MB } else { 4MB }
        if ($entry.Length -le 0 -or $entry.Length -gt $limit) { throw "Invalid size for $name" }
        $entries.Add($name, $entry)
    }
    if ($Candidate) { $required += $docs }
    elseif (!$build) { $required += 'server/BUILD.txt' }
    foreach ($name in $required) {
        if (!$entries.ContainsKey($name)) { throw "Missing required file $name" }
    }

    $utf8 = [Text.UTF8Encoding]::new($false, $true)
    $manifest = $utf8.GetString((Read-ReleaseEntry $entries['SHA256SUMS.txt']))
    [void]$entries.Remove('SHA256SUMS.txt')
    foreach ($line in ($manifest -replace '\r?\n\z', '' -split '\r?\n')) {
        if ($line -cnotmatch '^([0-9a-f]{64})  (.+)$') { throw 'Malformed SHA256SUMS.txt' }
        $expected, $name = $Matches[1], $Matches[2]
        if (!$entries.ContainsKey($name)) { throw 'Unexpected or duplicate manifest path' }
        $bytes = Read-ReleaseEntry $entries[$name]
        if ($name -ceq 'server/BUILD.txt' -and $utf8.GetString($bytes) -cne "$version`n") {
            throw 'Server BUILD.txt does not match release version'
        }
        if ($Candidate) {
            # Detect drive-qualified Windows profile paths in UTF-8 or UTF-16LE.
            $text = [Text.Encoding]::ASCII.GetString($bytes).Replace([string][char]0, '')
            if ($text -match '[a-z]:[\\/]Users[\\/](?!<user>)[^\\/\s]+[\\/]') {
                throw "Embedded user profile path in $name"
            }
            if ($name -eq 'TEST-RESULTS.md' -and $text -notmatch 'PASS cargo test --workspace') {
                throw 'Missing workspace test evidence'
            }
            $section = if ($name -in 'CHANGELOG.md', 'KNOWN-ISSUES.md') {
                $utf8.GetString($bytes) -split '\r?\n' | Where-Object { $_ -like '## *' } | Select-Object -First 1
            }
            if ($name -eq 'CHANGELOG.md' -and $section -cnotlike "## $version (*) * Launcher $launcher") {
                throw 'CHANGELOG.md does not start with this release'
            }
            if ($name -eq 'KNOWN-ISSUES.md' -and $section -cnotlike "## * $version") {
                throw 'KNOWN-ISSUES.md does not start with this release'
            }
        }
        $hash = [Security.Cryptography.SHA256]::Create()
        try { $digest = [BitConverter]::ToString($hash.ComputeHash($bytes)).Replace('-', '') }
        finally { $hash.Dispose() }
        if ($digest -ne $expected) { throw "SHA-256 mismatch for $name" }
        if ($name -eq 'server/sixm-server.exe' -and $TestedServerSha256 -and $digest -ne $TestedServerSha256) {
            throw 'Packaged server differs from the server tested with UDP bots'
        }
        if ($name -like 'server/dotnet/*.dll') { Assert-ManagedAssembly $name $bytes }
        elseif ($name -match '\.(exe|dll)$') { Assert-ReleaseBinary $name $bytes }
        [void]$entries.Remove($name)
    }
    if ($entries.Count) { throw "Unhashed files in archive: $($entries.Keys -join ', ')" }
}

$file = Get-Item -LiteralPath $Zip
if ($file.Name -cmatch '^SixM-v([0-9]+\.[0-9]+\.[0-9]+)\.zip$') {
    $workspace = $version = $Matches[1]
    if ($Revision -or $workspace.StartsWith('0.0.') -or ($StableVersion -and $StableVersion -cne $workspace)) {
        throw 'Unexpected stable version or revision'
    }
    $build = 0
} elseif ($file.Name -cmatch '^SixM-([0-9]+\.[0-9]+\.[0-9]+)-sixm\.([1-9][0-9]*)\.zip$') {
    if ($StableVersion) { throw 'Expected a stable archive' }
    $workspace, $build = $Matches[1], [uint16]$Matches[2]
    $version = "$workspace-sixm.$build"
} else {
    throw 'Expected SixM-vX.Y.Z.zip or SixM-X.Y.Z-sixm.N.zip'
}
if (($WorkspaceVersion -and $WorkspaceVersion -cne $workspace) -or ($Revision -and $Revision -ne $build)) {
    throw 'Unexpected workspace version or SixM revision'
}
$stem = $file.BaseName
$notes = [IO.File]::ReadAllText((Join-Path $file.DirectoryName "$stem-release-notes.md"))
$title = ($notes -split '\r?\n', 2)[0]
if ($title -cnotmatch '^SixM (\S+) - Launcher ([0-9]+\.[0-9]+\.[0-9]+)$' -or $Matches[1] -cne $version) {
    throw 'Invalid release notes title or version'
}
$launcher = $Matches[2]
if ($LauncherVersion -and $LauncherVersion -cne $launcher) { throw 'Unexpected launcher version' }
# Require canonical triples that the launcher's [u16; 3] representation accepts.
foreach ($part in (($workspace + '.' + $launcher) -split '\.')) {
    if ($part -cne ([uint16]$part).ToString()) { throw 'Noncanonical release version' }
}
$digest = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
if (($Sha256 -and $Sha256 -ne $digest) -or $notes -notmatch '(?m)^SHA-256 of the zip: `([0-9a-f]{64})`\r?$' -or
    $Matches[1] -ne $digest) { throw 'Zip SHA-256 mismatch' }

$archive = [IO.Compression.ZipFile]::OpenRead($file.FullName)
try { Assert-ReleaseContents $archive } finally { $archive.Dispose() }
"Verified $stem with Launcher $launcher, SHA-256 $digest"

if ($TestTampering) {
    # Test the inner manifest independently of the outer hash on a disposable copy.
    $temp = [IO.Path]::GetTempFileName()
    try {
        [IO.File]::Copy($file.FullName, $temp, $true)
        $copy = [IO.Compression.ZipFile]::Open($temp, 'Update')
        try {
            $stream = $copy.GetEntry("$stem/START-HERE.md").Open()
            try { $stream.Position = $stream.Length; $stream.WriteByte(33) }
            finally { $stream.Dispose() }
        } finally { $copy.Dispose() }
        $copy = [IO.Compression.ZipFile]::OpenRead($temp)
        try {
            Assert-ReleaseContents $copy
            throw 'Validator accepted a modified file'
        } catch {
            if ($_.Exception.Message -cne 'SHA-256 mismatch for START-HERE.md') { throw }
            'Verified rejection of modified START-HERE.md'
        } finally { $copy.Dispose() }
    } finally { Remove-Item -LiteralPath $temp }
}
