#requires -Version 7.0
# pwsh -NoProfile -File tools/sixm/Test-VodkaLocalFixture.ps1
# No installation argument. Only the sibling script is copied into an empty sandbox.
param()
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot 'Test-VodkaLocal.ps1'
$root = Join-Path ([IO.Path]::GetTempPath()) ("sixm fixture " + [guid]::NewGuid().ToString('N'))
$calls = [Collections.Generic.List[object]]::new()
$started = [Collections.Generic.List[object]]::new()
$stopped = [Collections.Generic.List[string]]::new()
$fixtureFault = @{ Launch = ''; Wait = $false }

# Never use the caller's Git worktree, even if GIT_DIR or GIT_WORK_TREE is set.
function git {
    if (($args -join ' ') -ne "-C $root rev-parse --show-toplevel") { throw 'Unexpected Git command' }
    return $root
}
$LASTEXITCODE = 0
function Start-Process {
    param($FilePath, [switch]$PassThru, $WorkingDirectory, $WindowStyle, $ArgumentList,
          $RedirectStandardOutput, $RedirectStandardError)
    $exe = Split-Path -Leaf $FilePath
    if ($exe -eq $fixtureFault.Launch) { throw "Synthetic start failure: $exe" }
    $calls.Add([pscustomobject]@{
        Name = $exe
        Cwd = $WorkingDirectory
        Stream = $env:SIXM_STREAM_PLAYERS
        Arguments = $ArgumentList
    })
    foreach ($log in $RedirectStandardOutput, $RedirectStandardError) {
        if ($log) {
            $run = Split-Path $log
            Check ((Split-Path $run) -eq (Join-Path $root 'target/sixm-test')) 'Unexpected log directory'
            [IO.File]::Open($log, 'CreateNew', 'Write').Dispose()
        }
    }
    if ($PassThru) {
        Check ($exe -in 'revived-server.exe','revived-bot.exe') 'Unexpected owned child'
        $child = [pscustomobject]@{ Name = $exe; HasExited = $false }
        $child | Add-Member ScriptMethod WaitForExit { param($timeout) $this.HasExited }
        $started.Add($child)
        return $child
    }
}
function Stop-Process {
    param($InputObject)
    Check ($null -ne $InputObject -and $started.Contains($InputObject)) 'Stopped a process this run did not return'
    Check (!$InputObject.HasExited) 'Stopped an already-exited process'
    $InputObject.HasExited = $true
    $stopped.Add($InputObject.Name)
}
function Start-Sleep {}
function Read-Host { if ($fixtureFault.Wait) { throw 'Synthetic interruption while waiting' } }

# Only creation can be skipped. Any harness or assertion failure must fail the test.
function New-FixtureLink($Kind, $Path, $Target) {
    if ($Kind -eq 'Junction' -and !$IsWindows) {
        Write-Host "SKIP Junction $Path (Windows only)"
        return $false
    }
    try {
        New-Item -ItemType $Kind -Path $Path -Target (Join-Path $root $Target) -ErrorAction Stop | Out-Null
    } catch {
        if ($_.Exception -isnot [UnauthorizedAccessException] -and
            $_.Exception -isnot [NotSupportedException] -and
            $_.Exception -isnot [IO.IOException] -and
            $_.CategoryInfo.Category -ne 'PermissionDenied' -and
            $_.FullyQualifiedErrorId -notmatch 'Privilege|Elevation') { throw }
        Write-Host "SKIP $Kind $Path ($($_.Exception.GetType().Name))"
        return $false
    }
    return $true
}
function Check($ok,$msg) { if (!$ok) { throw $msg } }
function Refused([scriptblock]$Action) {
    $count = $calls.Count
    try { & $Action } catch {
        Check ($calls.Count -eq $count) 'Started a process before refusing'
        return
    }
    throw "Unexpected success: $Action"
}
function CheckLive {
    Check ((Get-Content game/mods/sixm-test-lan.dll) -eq 'live') 'Changed release'
    Check ((Get-Content game/mods/larp_online.dll) -eq 'other') 'Changed other mod'
    Check ((Get-Content game/mods/revived.dll) -eq 'legacy') 'Legacy file not restored'
    Check ((Get-Content game/mods-off/sixm-keep-lan.dll) -eq 'keep') 'Changed older backup'
    Check (!(Test-Path game/mods/sixm.dll)) 'Test DLL still present'
}

$previous = @{}
foreach ($name in "ENABLED","SERVER","NAME","PUPPETS","DEDICATED","OVERLAY","GAME_THREAD",
                 "AMBIENT","AMBIENT_PEDS","LOG","CLIENT_STATUS","STREAM_PLAYERS") {
    $previous["SIXM_$name"] = [Environment]::GetEnvironmentVariable("SIXM_$name")
}
New-Item -Type Directory -Path $root | Out-Null
Push-Location -LiteralPath $root
try {
    New-Item -Type Directory game,game/mods,game/mods-off,'local #é/resources',target/release,redirect | Out-Null
    New-Item -Type File game/vodka.exe,game/vodka-launcher.exe,target/release/revived-server.exe,target/release/revived-bot.exe | Out-Null
    Set-Content target/release/revived.dll test
    Set-Content game/mods/sixm-test-lan.dll live
    Set-Content game/mods/revived.dll legacy
    Set-Content game/mods/larp_online.dll other
    Set-Content game/mods-off/sixm-keep-lan.dll keep
    Set-Content 'local #é/server.cfg' sentinel
    Copy-Item -LiteralPath $source -Destination ./local.ps1
    $env:SIXM_STREAM_PLAYERS = '0'

    Set-Content game/mods/sixm.dll unrelated-live
    Set-Content game/mods-off/larp_online.ini already-disabled-ini
    Refused { & ./local.ps1 game -Restore }
    Check ((Get-Content game/mods/sixm.dll) -eq 'unrelated-live') 'No-journal restore moved unrelated live SixM'
    Check ((Get-Content game/mods-off/larp_online.ini) -eq 'already-disabled-ini') 'No-journal restore enabled LARP'
    Set-Content game/mods-off/sixm-test-parked.txt sixm-test-lan.dll
    Refused { & ./local.ps1 game -Restore }
    Check ((Get-Content game/mods-off/sixm-test-parked.txt) -eq 'sixm-test-lan.dll') 'Old journal was changed'
    Check ((Get-Content game/mods/sixm.dll) -eq 'unrelated-live') 'Old journal moved unknown live SixM'
    Rename-Item game/mods/sixm.dll rightful-owner.saved
    Rename-Item game/mods-off/sixm-test-parked.txt old-journal.saved
    foreach ($bad in '../x','/x','C:\x','missing','local #é/server.cfg',"x`nbind = 0",'') {
        Refused { & ./local.ps1 game -Resources $bad }
    }
    Set-Content game/mods-off/sixm-test-lan.dll older
    Refused { & ./local.ps1 game }
    CheckLive
    Check ((Get-Content game/mods-off/sixm-test-lan.dll) -eq 'older') 'Backup overwritten'
    Rename-Item game/mods-off/sixm-test-lan.dll older.saved

    Rename-Item game/vodka-launcher.exe launcher.missing
    Refused { & ./local.ps1 game }
    Check (!(Test-Path target/sixm-test)) 'Missing launcher wrote a run directory'
    CheckLive
    Rename-Item game/launcher.missing vodka-launcher.exe

    $fixtureFault.Launch = 'revived-bot.exe'
    $startError = $null
    try { & ./local.ps1 game } catch { $startError = $_.Exception.Message }
    $fixtureFault.Launch = ''
    Check ($startError -match 'Synthetic start failure') 'Expected injected start failure'
    Check (($stopped -join ',') -eq 'revived-server.exe') 'Bot failure did not stop just the server child'
    CheckLive
    Check (!(Test-Path game/mods-off/sixm-test-parked.txt)) 'Successful rollback retained recovery list'
    $calls.Clear()
    $stopped.Clear()

    $fixtureFault.Launch = 'vodka-launcher.exe'
    $startError = $null
    try { & ./local.ps1 game } catch { $startError = $_.Exception.Message }
    $fixtureFault.Launch = ''
    Check ($startError -match 'Synthetic start failure') 'Expected injected launcher failure'
    Check (($stopped -join ',') -eq 'revived-bot.exe,revived-server.exe') 'Launcher failure did not stop both owned children'
    Check ((Get-Content game/mods-off/revived.dll) -eq 'legacy') 'Launcher attempt lost parked legacy file'
    Check ((Get-Content game/mods-off/sixm-test-parked.txt) -match '^park[|][0-9A-F]{64}[|]revived[.]dll$') 'Legacy file missing from recovery list'
    Set-Content game/mods/revived.dll occupied
    Refused { & ./local.ps1 game -Restore }
    Check ((Get-Content game/mods/revived.dll) -eq 'occupied') 'Restore clobbered occupied legacy destination'
    Check ((Get-Content game/mods/sixm.dll) -eq 'test') 'Restore modified files before preflight completed'
    Rename-Item game/mods/revived.dll occupied-legacy.saved
    & ./local.ps1 game -Restore
    CheckLive
    Rename-Item game/mods-off/sixm.dll launcher-failed.saved
    $calls.Clear()
    $stopped.Clear()

    $fixtureFault.Wait = $true
    $waitError = $null
    try { & ./local.ps1 game } catch { $waitError = $_.Exception.Message }
    $fixtureFault.Wait = $false
    Check ($waitError -match 'Synthetic interruption') 'Expected waiting interruption'
    Check (($stopped -join ',') -eq 'revived-bot.exe,revived-server.exe') 'Interruption did not stop both owned children'
    Check (Test-Path game/mods-off/sixm-test-parked.txt) 'Interruption lost recovery list'
    & ./local.ps1 game -Restore
    CheckLive
    Rename-Item game/mods-off/sixm.dll interrupted.saved
    $calls.Clear()
    $stopped.Clear()
    # Preserve these made-up run logs separately; the link probes below start with no output root.
    Rename-Item target/sixm-test safety-runs
    Write-Host 'PASS missing-launcher preflight, child cleanup, early rollback, and explicit no-clobber restore'

    foreach ($kind in 'SymbolicLink', 'Junction') {
        Rename-Item target real-target
        if (New-FixtureLink $kind target real-target) {
            Refused { & ./local.ps1 game }
            Check (!(Test-Path real-target/sixm-test)) 'Wrote through target link'
            [IO.Directory]::Delete("$root/target")
        }
        Rename-Item real-target target
        if (New-FixtureLink $kind target/sixm-test redirect) {
            Refused { & ./local.ps1 game }
            Check (!(Get-ChildItem redirect -Force)) 'Wrote through output link'
            [IO.Directory]::Delete("$root/target/sixm-test")
        }
        CheckLive
    }

    New-Item -Type Directory target/sixm-test | Out-Null
    $inputFile = 'local #é/server.cfg'
    if (!(New-FixtureLink HardLink target/sixm-test/sixm-server.toml $inputFile)) {
        Set-Content target/sixm-test/sixm-server.toml sentinel
    }
    foreach ($log in 'target/sixm-test/server.log', 'game/mods/sixm.log') {
        if (!(New-FixtureLink SymbolicLink $log $inputFile)) { Set-Content $log sentinel }
    }

    & ./local.ps1 game
    $first = Split-Path $env:SIXM_LOG
    $default = Get-Content "$first/sixm-server.toml"
    $expected = 'port = 7777', 'bind = "127.0.0.1"', 'password = ""', 'max_players = 16', 'motd = "SixM local test"', 'ambient = true'
    Check (($default -join '|') -ceq ($expected -join '|')) 'Default settings'
    Check (($calls.Name -join ',') -eq 'revived-server.exe,revived-bot.exe,vodka-launcher.exe') 'Default launches'
    Check ($calls[1].Arguments[1] -eq '127.0.0.1:7777' -and $env:SIXM_SERVER -eq '127.0.0.1:7777') 'Loopback'
    Check ($calls.Count -eq 3 -and $calls[-1].stream -eq '0') 'Defaults'
    Check ((Test-Path "$first/server.log") -and (Test-Path "$first/bot.log")) 'Log locations'
    Refused { & ./local.ps1 game }
    Rename-Item game/mods-off/sixm-test-lan.dll missing.saved
    Refused { & ./local.ps1 game -Restore }
    Check (Test-Path game/mods-off/sixm-test-parked.txt) 'Lost recovery list'
    Rename-Item game/mods-off/missing.saved sixm-test-lan.dll
    Set-Content game/mods/sixm-test-lan.dll occupied
    Refused { & ./local.ps1 game -Restore }
    Check ((Get-Content game/mods/sixm-test-lan.dll) -eq 'occupied') 'Restore overwrote live file'
    Check ((Get-Content game/mods-off/larp_online.dll) -eq 'other') 'Partial restore'
    Check ((Get-Content game/mods/sixm.dll) -eq 'test') 'Moved test DLL too early'
    Rename-Item game/mods/sixm-test-lan.dll occupied.saved
    Set-Content game/mods-off/sixm.dll prior
    Refused { & ./local.ps1 game -Restore }
    Check ((Get-Content game/mods-off/sixm.dll) -eq 'prior') 'Lost test backup'
    Rename-Item game/mods-off/sixm.dll prior.saved
    & ./local.ps1 game -Restore -Resources missing
    CheckLive
    Refused { & ./local.ps1 game }
    Rename-Item game/mods-off/sixm.dll first.saved
    $calls.Clear()
    & ./local.ps1 game -NoBot -Resources 'local #é\resources' -ServerCfg 'local #é/server.cfg' -ScopedSync -StreamPlayers
    $second = Split-Path $env:SIXM_LOG
    Check ($second -ne $first -and (Test-Path "$first/server.log")) 'Reused run directory'
    $result = Get-Content "$second/sixm-server.toml"
    Check (($result -join '|') -eq (($default -join '|')+'|resources = "local #é/resources"|server_cfg = "local #é/server.cfg"|scoped_sync = true')) 'Config'
    Check ($calls.Count -eq 2 -and $calls[0].cwd -eq $root -and $calls[-1].stream -eq '1' -and $env:SIXM_STREAM_PLAYERS -eq '0') 'Launch'
    Check ((Get-Content 'local #é/server.cfg' -Raw).Trim() -ceq 'sentinel') 'Overwrote config through alias'
    # Simulate a restore interrupted after two moves. Matching copies can be resumed; changed files cannot.
    Move-Item game/mods/sixm.dll game/mods-off/sixm.dll
    Move-Item game/mods-off/sixm-test-lan.dll game/mods/sixm-test-lan.dll
    Set-Content game/mods/sixm-test-lan.dll unrelated-replacement
    Refused { & ./local.ps1 game -Restore }
    Check ((Get-Content game/mods/sixm-test-lan.dll) -eq 'unrelated-replacement') 'Partial restore altered replacement'
    Check (Test-Path game/mods-off/sixm-test-parked.txt) 'Partial restore lost journal'
    Set-Content game/mods/sixm-test-lan.dll live
    & ./local.ps1 game -Restore
    CheckLive
    Check ((Get-Content game/mods-off/first.saved) -eq 'test') 'Lost first test DLL'

    Rename-Item game/mods-off/sixm.dll second.saved
    Rename-Item game/mods/larp_online.dll other.saved
    Set-Content game/mods-off/larp_online.dll already-disabled-dll
    & ./local.ps1 game -NoBot
    Check (!((Get-Content game/mods-off/sixm-test-parked.txt) -match '[|]larp_online[.]')) 'Parked unowned disabled LARP'
    & ./local.ps1 game -Restore
    Check (!(Test-Path game/mods/larp_online.dll) -and !(Test-Path game/mods/larp_online.ini)) 'Re-enabled disabled LARP'
    Check ((Get-Content game/mods-off/larp_online.dll) -eq 'already-disabled-dll') 'Changed disabled LARP DLL'
    Check ((Get-Content game/mods-off/larp_online.ini) -eq 'already-disabled-ini') 'Changed disabled LARP INI'
    Check ((Get-Content game/mods/rightful-owner.saved) -eq 'unrelated-live') 'Changed unrelated SixM'
    Check ((Get-Content game/mods-off/old-journal.saved) -eq 'sixm-test-lan.dll') 'Changed old journal backup'
    Write-Host 'PASS owned journal, disabled LARP untouched, legacy journal refusal, and verified partial restore'
    foreach ($file in 'target/sixm-test/sixm-server.toml', 'target/sixm-test/server.log', 'game/mods/sixm.log') {
        Check ((Get-Content $file -Raw).Trim() -ceq 'sentinel') 'Changed previous output'
    }
} finally {
    Pop-Location
    foreach ($key in $previous.Keys) { [Environment]::SetEnvironmentVariable($key, $previous[$key]) }
    [IO.Directory]::Delete($root, $true)
}
'PASS Test-VodkaLocal scratch fixture'
