<#
.SYNOPSIS
  SixM Phase 0b: first test of the SixM client under VODKA on one PC (local server + walking bot).

.DESCRIPTION
  - Moves other multiplayer mods (larp_online.*) from VODKA's mods\ to mods-off\ (moved, never deleted;
    -Restore moves them back and takes sixm.dll out).
  - Copies target\release\revived.dll (the client's build name) into mods\ as sixm.dll, and moves an older
    mods\revived.dll to mods-off so only one copy loads.
  - Starts the server (built as revived-server.exe) on 127.0.0.1:7777 and a bot that walks a 10 m circle round -BotAt.
  - Starts vodka.exe with the same settings as upstream's Join-Larp.ps1, as SIXM_* (the DLL copies them onto REVIVED_*) (frame hook off: VODKA hooks
    look_pull itself, see docs/sixm/vodka-facts.md).
  Logs: target\sixm-test\<run>\ (client, server and bot).

  Build first: cargo build --release -p revived -p revived-server -p revived-bot

.EXAMPLE
  .\tools\sixm\Test-VodkaLocal.ps1 -Vodka 'C:\Games\Grand Theft Auto VI\vodka'
  .\tools\sixm\Test-VodkaLocal.ps1 -Vodka 'C:\Games\Grand Theft Auto VI\vodka' -BotAt '120.5,-830.2,30.1'
  .\tools\sixm\Test-VodkaLocal.ps1 -Vodka 'C:\Games\Grand Theft Auto VI\vodka' -Restore
#>
param(
    [Parameter(Mandatory)] [string]$Vodka,
    [string]$BotAt = '0,0,0',
    [string]$Name = 'sixm-test',
    [switch]$NoBot,
    [switch]$Restore,
    [string]$Resources,
    [string]$ServerCfg,
    [switch]$ScopedSync,
    [switch]$StreamPlayers
)
$ErrorActionPreference = 'Stop'
$repo = (git -C $PSScriptRoot rev-parse --show-toplevel)
if ($LASTEXITCODE -ne 0 -or !$repo) { throw 'Checkout root unavailable' }
$Vodka = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Vodka)
$exe = Join-Path $Vodka 'vodka.exe'
if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw "No vodka.exe in $Vodka" }
$launcher = Join-Path $Vodka 'vodka-launcher.exe'
if (!$Restore -and !(Test-Path -LiteralPath $launcher -PathType Leaf)) { throw "No vodka-launcher.exe in $Vodka" }
$mods = Join-Path $Vodka 'mods'
$off = Join-Path $Vodka 'mods-off'
$others = 'larp_online.dll', 'larp_online.ini'
$parkedList = Join-Path $off 'sixm-test-parked.txt'

# Check parents first, including dangling links. Never follow a linked output root.
function Assert-PlainPath([string]$Path) {
    $parent = [IO.Path]::GetDirectoryName($Path)
    if ($parent) { Assert-PlainPath $parent }
    if (Test-Path -LiteralPath $Path) {
        if ((Get-Item -Force -LiteralPath $Path).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Linked path refused: $Path"
        }
    } elseif ($parent -and [IO.Directory]::Exists($parent)) {
        $leaf = [IO.Path]::GetFileName($Path)
        if (Get-ChildItem -LiteralPath $parent -Force | Where-Object Name -eq $leaf) {
            throw "Inaccessible path refused: $Path"
        }
    }
}

function Assert-Free([string]$Path) {
    Assert-PlainPath $Path
    if (Test-Path -LiteralPath $Path) { throw "Destination already occupied: $Path" }
}

# Plan every move before touching either folder. File.Move also refuses replacement.
$moves = @()
function Get-ModMove($From, $To, $File) {
    $source = Join-Path $From $File
    $destination = Join-Path $To $File
    Assert-PlainPath $source
    if (Test-Path -LiteralPath $source) {
        if (![IO.File]::Exists($source)) { throw "Expected a file: $source" }
        Assert-Free $destination
        [pscustomobject]@{ Source = $source; Destination = $destination }
    }
}

function Invoke-ModMoves($Completed = $null) {
    [IO.Directory]::CreateDirectory($mods) | Out-Null
    [IO.Directory]::CreateDirectory($off) | Out-Null
    foreach ($move in $moves) {
        [IO.File]::Move($move.Source, $move.Destination)
        if ($null -ne $Completed) { $Completed.Add($move) }
    }
}

foreach ($folder in $mods, $off) {
    Assert-PlainPath $folder
    if ((Test-Path -LiteralPath $folder) -and ![IO.Directory]::Exists($folder)) {
        throw "Expected a directory: $folder"
    }
}
Assert-PlainPath $parkedList
if (!$Restore) { Assert-PlainPath $launcher }
$releasePattern = '^(?:sixm|revived)-[^\\/:*?"<>|\x00-\x1f]+\.dll$'
$journalHeader = 'SixM local harness ownership v1'
function Assert-OwnedHash([string]$Path, [string]$Hash) {
    Assert-PlainPath $Path
    if (![IO.File]::Exists($Path) -or (Get-FileHash -LiteralPath $Path).Hash -cne $Hash) {
        throw "Missing or changed owned file: $Path"
    }
}
function Get-OwnedRestoreMove($From, $To, $Name, $Hash) {
    $fromPath = Join-Path $From $Name
    $toPath = Join-Path $To $Name
    Assert-PlainPath $fromPath
    if (Test-Path -LiteralPath $fromPath) {
        Assert-OwnedHash $fromPath $Hash
        return Get-ModMove $From $To $Name
    }
    # A retry may follow a partial restore. An already moved file must still match the journal.
    Assert-OwnedHash $toPath $Hash
}
if ($Restore) {
    if (![IO.File]::Exists($parkedList)) {
        throw 'No SixM ownership journal. Nothing was changed; review any older parked files manually.'
    }
    $journalHash = (Get-FileHash -LiteralPath $parkedList).Hash
    $records = @(Get-Content -LiteralPath $parkedList)
    if ($records.Count -lt 2 -or $records[0] -cne $journalHeader) {
        throw 'Old or unrecognised SixM journal. Nothing was changed; preserve both folders and recover older files manually.'
    }
    $owned = [Collections.Generic.List[object]]::new()
    $seen = @{}
    $ready = $false
    $testHash = $null
    foreach ($record in ($records | Select-Object -Skip 1)) {
        if (!$ready -and $record -cmatch '^park\|([0-9A-F]{64})\|(.+)$') {
            $hash, $name = $Matches[1], $Matches[2]
            if ($seen[$name] -or ($name -notin ($others + 'revived.dll') -and
                    ($name -notmatch $releasePattern -or $name -like 'revived-probe-*'))) {
                throw 'Invalid owned SixM journal entry'
            }
            $seen[$name] = $true
            $owned.Add([pscustomobject]@{ Name = $name; Hash = $hash })
        } elseif (!$ready -and $record -ceq 'ready') {
            $ready = $true
        } elseif ($ready -and !$testHash -and $record -cmatch '^test\|([0-9A-F]{64})$') {
            $testHash = $Matches[1]
        } else {
            throw 'Invalid or incomplete SixM ownership journal; no files changed'
        }
    }
    if (!$ready) { throw 'Incomplete SixM ownership journal; no files changed' }
    if ($testHash) {
        $moves += @(Get-OwnedRestoreMove $mods $off 'sixm.dll' $testHash)
    } else {
        Assert-Free (Join-Path $mods 'sixm.dll')
    }
    foreach ($entry in $owned) {
        $moves += @(Get-OwnedRestoreMove $off $mods $entry.Name $entry.Hash)
    }
    try {
        Invoke-ModMoves
        Assert-OwnedHash $parkedList $journalHash
        [IO.File]::Delete($parkedList)
    } catch {
        throw "Restore stopped. Keep the owned journal and both folders intact for a verified retry: $_"
    }
    Write-Host 'Restore complete.'
    return
}

# Validate before parking mods. Keep checkout paths out of the generated config.
function Get-TestPath([string]$Value, [string]$Kind) {
    $path = $repo
    $relative = $Value.Replace('\', '/')
    foreach ($part in $relative.Split('/')) {
        # Reject rooted paths, providers, traversal and ambiguous Windows names.
        if ($part -match '[\x00-\x1f":<>|?*]' -or $part -match '[. ]$' -or !$part) {
            throw 'Expected a path relative to the checkout root'
        }
        $path = Join-Path $path $part
        $item = Get-Item -LiteralPath $path -Force
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Use a local path without links or junctions'
        }
    }
    if (!(Test-Path -LiteralPath $path -PathType $Kind)) { throw "Expected a $Kind path" }
    return $relative
}

$options = @()
if ($PSBoundParameters.ContainsKey('Resources')) {
    $options += 'resources = "{0}"' -f (Get-TestPath $Resources Container)
}
if ($PSBoundParameters.ContainsKey('ServerCfg')) {
    $options += 'server_cfg = "{0}"' -f (Get-TestPath $ServerCfg Leaf)
}
if ($ScopedSync) { $options += 'scoped_sync = true' }

$bin = Join-Path $repo 'target\release'
foreach ($f in 'revived.dll', 'revived-server.exe', 'revived-bot.exe') {
    if (!(Test-Path -LiteralPath (Join-Path $bin $f))) { throw "Missing ${f}: cargo build --release -p revived -p revived-server -p revived-bot" }
}

$testDll = Join-Path $mods 'sixm.dll'
Assert-Free $testDll
Assert-Free (Join-Path $off 'sixm.dll')
Assert-Free $parkedList
foreach ($f in ($others + 'revived.dll')) {
    $moves += @(Get-ModMove $mods $off $f)
}
if (Test-Path -LiteralPath $mods) {
    foreach ($file in Get-ChildItem -LiteralPath $mods -Force -File) {
        if ($file.Name -match $releasePattern -and $file.Name -notlike 'revived-probe-*') {
            $moves += @(Get-ModMove $mods $off $file.Name)
        }
    }
}
$parkedRecords = foreach ($move in $moves) {
    'park|{0}|{1}' -f (Get-FileHash -LiteralPath $move.Source).Hash, (Split-Path -Leaf $move.Source)
}
$sourceDll = Join-Path $bin 'revived.dll'
$sourceHash = (Get-FileHash -LiteralPath $sourceDll).Hash

$outputRoot = Join-Path $repo 'target\sixm-test'
Assert-PlainPath $outputRoot
[IO.Directory]::CreateDirectory($outputRoot) | Out-Null
$work = Join-Path $outputRoot ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$config = Join-Path $work 'sixm-server.toml'
$settings = @'
port = 7777
bind = "127.0.0.1"
password = ""
max_players = 16
motd = "SixM local test"
ambient = true
'@
$serverArgs = @{}
if ($Resources -or $ServerCfg) { $serverArgs.WorkingDirectory = $repo }
$lines = @($settings) + $options
$writer = [IO.StreamWriter]::new([IO.File]::Open($config, 'CreateNew', 'Write'))
try { foreach ($line in $lines) { $writer.WriteLine($line) } } finally { $writer.Dispose() }

$completed = [Collections.Generic.List[object]]::new()
$wroteList = $false
$copiedTest = $false
$launcherAttempted = $false
$server = $null
$bot = $null
try {
    [IO.Directory]::CreateDirectory($off) | Out-Null
    $stream = [IO.File]::Open($parkedList, 'CreateNew', 'Write')
    $wroteList = $true
    try {
        $writer = [IO.StreamWriter]::new($stream, [Text.Encoding]::UTF8)
        try {
            foreach ($record in (@($journalHeader) + @($parkedRecords | Where-Object { $_ }) + 'ready')) {
                $writer.WriteLine($record)
            }
        } finally { $writer.Dispose() }
    } finally { $stream.Dispose() }
    Invoke-ModMoves $completed
    [IO.File]::Copy($sourceDll, $testDll, $false)
    $copiedTest = $true
    Assert-OwnedHash $testDll $sourceHash
    $stream = [IO.File]::Open($parkedList, 'Open', 'Write')
    try {
        $null = $stream.Seek(0, [IO.SeekOrigin]::End)
        $record = [Text.Encoding]::UTF8.GetBytes("test|$sourceHash`n")
        $stream.Write($record, 0, $record.Length)
    } finally { $stream.Dispose() }

    $server = Start-Process @serverArgs -PassThru -WindowStyle Minimized (Join-Path $bin 'revived-server.exe') `
        -ArgumentList '--config', "`"$config`"" -RedirectStandardOutput (Join-Path $work 'server.log') -RedirectStandardError (Join-Path $work 'server.err.log')
    Start-Sleep -Seconds 1
    if (-not $NoBot) {
        $bot = Start-Process -PassThru -WindowStyle Minimized (Join-Path $bin 'revived-bot.exe') `
            -ArgumentList '--server', '127.0.0.1:7777', '--name', 'bot', '--circle', $BotAt -RedirectStandardOutput (Join-Path $work 'bot.log') -RedirectStandardError (Join-Path $work 'bot.err.log')
    }

    $env:SIXM_ENABLED = '1'
    $env:SIXM_SERVER = '127.0.0.1:7777'
    $env:SIXM_NAME = $Name
    $env:SIXM_PUPPETS = '1'
    $env:SIXM_DEDICATED = '1'
    $env:SIXM_OVERLAY = '0'
    $env:SIXM_GAME_THREAD = '0'
    $env:SIXM_AMBIENT = '1'
    $env:SIXM_AMBIENT_PEDS = '1'
    $env:SIXM_LOG = Join-Path $work 'sixm.log'
    $env:SIXM_CLIENT_STATUS = Join-Path $work 'sixm-status.json'

    # Through VODKA's own launcher, so your graphics settings apply. It passes SIXM_* on to vodka.exe
    # (it clears only its own LARP_* keys: launcher/src-tauri/src/process.rs).
    Write-Host "Starting the VODKA launcher: press Play. Client log: $env:SIXM_LOG"
    Write-Host "Check VODKA's Console page for: Mod sixm loaded (...)"
    Write-Host "Server/bot logs: $work"
    $previousStream = $env:SIXM_STREAM_PLAYERS
    try {
        if ($StreamPlayers) { $env:SIXM_STREAM_PLAYERS = '1' }
        $launcherAttempted = $true
        Start-Process -WorkingDirectory $Vodka $launcher
    } finally {
        if ($StreamPlayers) { $env:SIXM_STREAM_PLAYERS = $previousStream }
    }
    Read-Host 'When you have finished playing and closed the game, press Enter to stop the server and bot'
} finally {
    $canRollback = !$launcherAttempted
    foreach ($p in @($bot, $server)) {
        if (!$p) { continue }
        try {
            if (!$p.HasExited) {
                Stop-Process -InputObject $p -ErrorAction Stop
                if (!$p.WaitForExit(3000)) { throw 'Project child did not exit' }
            }
        } catch {
            $canRollback = $false
            Write-Warning "A project child could not be stopped: $_"
        }
    }
    if ($canRollback) {
        try {
            # Never touch unrelated/pre-existing files or overwrite against a conflicting move.
            Assert-PlainPath $testDll
            if (!$copiedTest -and (Test-Path -LiteralPath $testDll)) { throw 'Unexpected test file during startup rollback' }
            if ($copiedTest) {
                if ([IO.File]::Exists($testDll)) {
                    Assert-OwnedHash $testDll $sourceHash
                    [IO.File]::Delete($testDll)
                }
            }
            for ($i = $completed.Count - 1; $i -ge 0; $i--) {
                $move = $completed[$i]
                Assert-PlainPath $move.Destination
                Assert-Free $move.Source
                [IO.File]::Move($move.Destination, $move.Source)
            }
            if ($wroteList) { [IO.File]::Delete($parkedList) }
        } catch {
            Write-Warning "Startup rollback was incomplete: $_. Preserve backups; use -Restore after closing all frontends."
        }
    } elseif (!$launcherAttempted) {
        Write-Warning 'Mod files were left parked for -Restore after the project children have stopped.'
    }
}
