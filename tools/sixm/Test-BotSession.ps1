<#
.SYNOPSIS
  Test isolated SixM worlds and clean rejoining over real loopback UDP.
.EXAMPLE
  .\tools\sixm\Test-BotSession.ps1 -BinDir .\bots -ReleaseServerDir .\kit\server
  Use a packaged SixM server with a bot built from the same revision.
.EXAMPLE
  cargo build -p revived-server -p revived-bot
  .\tools\sixm\Test-BotSession.ps1
.EXAMPLE
  .\tools\sixm\Test-BotSession.ps1 -BinDir .\target\release
.EXAMPLE
  .\tools\sixm\Test-BotSession.ps1 -MoveTest
  Move a connected bot between worlds and back using a temporary server Lua resource.
.EXAMPLE
  .\tools\sixm\Test-BotSession.ps1 -TimeoutTest
  Run the separate process-loss scenario. Only the disposable guest bot is killed.
.EXAMPLE
  .\tools\sixm\Test-BotSession.ps1 -RestartTest
  Stop the server with an observer connected and start a new one on the same port.
#>
param(
    [string]$BinDir = (Join-Path $PSScriptRoot '..\..\target\debug'),
    [switch]$TimeoutTest,
    [switch]$RestartTest,
    [switch]$MoveTest,
    [string]$ReleaseServerDir
)
if (([int]$TimeoutTest.IsPresent + [int]$RestartTest.IsPresent + [int]$MoveTest.IsPresent) -gt 1) {
    throw 'Choose one of -TimeoutTest, -RestartTest and -MoveTest.'
}
$ErrorActionPreference = 'Stop'
# Cargo emits extensionless binaries on Unix. Windows PowerShell 5.1 has no $IsWindows.
$suffix = if ([IO.Path]::DirectorySeparatorChar -eq '\') { '.exe' } else { '' }
$serverExe = if ($ReleaseServerDir) {
    Join-Path $ReleaseServerDir "sixm-server$suffix"
} else {
    Join-Path $BinDir "revived-server$suffix"
}
$botExe = Join-Path $BinDir "revived-bot$suffix"
foreach ($exe in $serverExe, $botExe) {
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw "Missing $exe. Check the supplied directories or build revived-server and revived-bot with Cargo."
    }
}

$children = [System.Collections.Generic.List[System.Diagnostics.Process]]::new()
$serverLog = [System.Text.StringBuilder]::new()
function Start-SessionProcess([string]$File, [string]$Arguments) {
    $info = [System.Diagnostics.ProcessStartInfo]::new((Resolve-Path -LiteralPath $File).Path, $Arguments)
    $info.WorkingDirectory = $sessionDir
    $info.CreateNoWindow = $true
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $child = [System.Diagnostics.Process]::Start($info)
    $children.Add($child)
    return $child
}

function Wait-ServerLine([string]$Pattern, [int]$TimeoutMs = 5000) {
    $timer = [System.Diagnostics.Stopwatch]::StartNew()
    while ($timer.ElapsedMilliseconds -lt $TimeoutMs) {
        $read = $server.StandardOutput.ReadLineAsync()
        if (!$read.Wait([int]([Math]::Max(0L, $TimeoutMs - $timer.ElapsedMilliseconds))) -or
            $null -eq $read.Result) { break }
        [void]$serverLog.AppendLine($read.Result)
        if ($read.Result -match $Pattern) { return $Matches[1] }
    }
    throw "Missing server log pattern '$Pattern'. Received $serverLog"
}

function Start-SessionServer([int]$Port) {
    # Port 0 lets the OS allocate a free port. The test never reads a user's server settings.
    @"
bind = "127.0.0.1"
port = $Port
max_players = 4
scoped_sync = true
bucket.1 = "Ari,Bea"
"@ | Set-Content -LiteralPath $config -Encoding ASCII
    if ($MoveTest) {
        Add-Content -LiteralPath $config -Encoding ASCII -Value @'
resources = "resources"
server_cfg = "startup.cfg"
'@
    }
    $script:server = Start-SessionProcess $serverExe ('--config "' + $config + '"')
    $script:endpoint = Wait-ServerLine 'listening on udp (127\.0\.0\.1:\d+) '
}

function Stop-SessionServer {
    $server.StandardInput.WriteLine('quit')
    if (!$server.WaitForExit(5000) -or $server.ExitCode -ne 0) { throw 'Server did not shut down cleanly' }
}

function Start-SessionBot([string]$Name, [int]$Seconds, [string]$Chat = '', [switch]$Dead, [int]$RejoinAfter = -1) {
    $options = "--server $endpoint --name $Name --seconds $Seconds"
    if ($Chat) { $options += " --chat $Chat" }
    if ($Dead) { $options += ' --die-at 0' }
    if ($RejoinAfter -ge 0) { $options += " --rejoin-after $RejoinAfter" }
    $bot = Start-SessionProcess $botExe $options
    $output = $bot.StandardOutput.ReadToEndAsync()
    $id = Wait-ServerLine ('join\s+#(\d+) "' + $Name + '"')
    return @{ Name = $Name; Id = $id; Process = $bot; Output = $output }
}

function Read-SessionBot($Bot, [string]$Roster, [string]$PeerId, [string[]]$Events = @(), [switch]$TimeoutObserver, [int]$Visits = 1, [string[]]$ExpectedPeers = @()) {
    # The bot forgets a peer that leaves, so it reports a returning one as alive once per visit.
    if (!$Bot.Process.WaitForExit(12000)) { throw "$($Bot.Name) failed to exit" }
    $log = $Bot.Output.Result
    $joined = [regex]::Matches($log, 'joined as #\d+; already in: [^\r\n]+')
    # Protocol 7 may send the initial live snapshot before the scripted death.
    # For this observer only, allow that one extra update before the first leave.
    $peerLog = $log
    if ($TimeoutObserver) {
        $firstVisit, $peerLog = $log -split "event: Leave \{ id: $PeerId \}", 2
        $life = [regex]::Matches($firstVisit, 'peer #\d+ is (?:alive|dead)')
        $sequence = @($life | ForEach-Object { $_.Value }) -join ','
        if ($sequence -cne "peer #$PeerId is dead" -and
            $sequence -cne "peer #$PeerId is alive,peer #$PeerId is dead") {
            throw "Unexpected first visit: $sequence"
        }
    }
    $peers = [regex]::Matches($peerLog, 'peer #(\d+) is alive')
    if (!$ExpectedPeers.Count) { $ExpectedPeers = @($PeerId) * $Visits }
    $seen = @($peers | ForEach-Object { $_.Groups[1].Value })
    $received = [regex]::Matches($log, 'event: ((?:Join|Leave|Chat) \{[^\r\n]+\})')
    $actual = @($received | ForEach-Object { $_.Groups[1].Value })
    if ($Bot.Process.ExitCode -ne 0 -or $log -notmatch 'done \(--seconds reached\)' -or
        $log -match 'send failed|recv error' -or
        $joined.Count -ne 1 -or $joined[0].Value -cne "joined as #$($Bot.Id); already in: $Roster" -or
        ($seen -join ',') -cne ($ExpectedPeers -join ',') -or
        ($actual -join '|') -cne ($Events -join '|')) {
        throw "Unexpected $($Bot.Name) session. Expected roster $Roster, peer $PeerId and events $Events. Received $log"
    }
}

function Test-WorldIsolation {
    # Each observer joins an empty world. Both pairs occupy the same coordinates.
    $ari = Start-SessionBot Ari 8
    $cam = Start-SessionBot Cam 8
    $dee = Start-SessionBot Dee 6 local-world
    $bea = Start-SessionBot Bea 1 first-visit
    $roster = '[(' + $ari.Id + ', "Ari")]'
    Read-SessionBot $bea $roster $ari.Id
    $left = Wait-ServerLine 'leave #(\d+) "Bea" \(bye\)'
    if ($left -ne $bea.Id) { throw 'Wrong departing slot' }

    $back = Start-SessionBot Bea 2 second-visit
    if ($back.Id -ne $bea.Id) { throw 'Rejoin did not reuse the only free slot' }
    Read-SessionBot $back $roster $ari.Id
    Read-SessionBot $dee ('[(' + $cam.Id + ', "Cam")]') $cam.Id
    Read-SessionBot $ari '[]' $bea.Id @(
        ('Join { id: ' + $bea.Id + ', name: "Bea" }')
        ('Chat { id: ' + $bea.Id + ', text: "first-visit" }')
        "Leave { id: $($bea.Id) }"
        ('Join { id: ' + $back.Id + ', name: "Bea" }')
        ('Chat { id: ' + $back.Id + ', text: "second-visit" }')
        "Leave { id: $($back.Id) }"
    ) -Visits 2
    Read-SessionBot $cam '[]' $dee.Id @(
        ('Join { id: ' + $dee.Id + ', name: "Dee" }')
        ('Chat { id: ' + $dee.Id + ', text: "local-world" }')
        "Leave { id: $($dee.Id) }"
    )
    [void](Wait-ServerLine 'leave #(\d+) "(Ari|Cam)" \(bye\)')
    [void](Wait-ServerLine 'leave #(\d+) "(Ari|Cam)" \(bye\)')
    if ([regex]::Matches($serverLog.ToString(), 'leave #\d+ "\w+" \(bye\)').Count -ne 5) {
        throw "Missing clean disconnects. Received $serverLog"
    }
    return 'Four concurrent UDP bots, two isolated worlds, rosters, snapshots, chat, five clean leaves and one rejoin.'
}

function Test-TimeoutRecovery {
    $observer = Start-SessionBot Ari 17
    # Distinct life states ensure that a stale snapshot cannot prove recovery.
    $guest = Start-SessionBot Bea 30 before-loss -Dead
    $id = $guest.Id
    [void](Wait-ServerLine ('chat\s+#(' + $id + '): before-loss$'))
    Start-Sleep -Milliseconds 500
    $guest.Process.Kill()
    if (!$guest.Process.WaitForExit(3000)) { throw 'Guest process did not exit' }

    # Wait for the actual timeout. A same-name join before then could use takeover instead.
    $left = Wait-ServerLine 'leave #(\d+) "Bea" \(timed out\)' 14000
    if ($left -ne $id) { throw 'Unexpected player timed out' }
    $back = Start-SessionBot Bea 2 after-loss
    if ($back.Id -ne $id) { throw 'The timed-out slot was not reused' }
    Read-SessionBot $back ('[(' + $observer.Id + ', "Ari")]') $observer.Id
    Read-SessionBot $observer '[]' $id @(
        ('Join { id: ' + $id + ', name: "Bea" }')
        ('Chat { id: ' + $id + ', text: "before-loss" }')
        "Leave { id: $id }"
        ('Join { id: ' + $id + ', name: "Bea" }')
        ('Chat { id: ' + $id + ', text: "after-loss" }')
        "Leave { id: $id }"
    ) -TimeoutObserver
    $visits = $observer.Output.Result -split "event: Leave \{ id: $id \}"
    if ($visits[0] -notmatch "peer #$id is dead" -or
        $visits[1] -notmatch "peer #$id is alive") {
        throw "Missing snapshots across timeout. Received $($observer.Output.Result)"
    }
    [void](Wait-ServerLine 'leave #(\d+) "Bea" \(bye\)')
    [void](Wait-ServerLine 'leave #(\d+) "Ari" \(bye\)')
    return 'UDP bot process loss, server timeout, observed Leave, same-name slot reuse, chat and fresh snapshots in both directions.'
}

function Test-ServerRestart {
    $observer = Start-SessionBot Ari 9 -RejoinAfter 1
    # A dead guest before the restart and a living one after it: a stale snapshot cannot pass.
    $guest = Start-SessionBot Bea 30 before-restart -Dead
    $oldId = $guest.Id
    [void](Wait-ServerLine ('chat\s+#(' + $oldId + '): before-restart$'))
    Start-Sleep -Milliseconds 500
    Stop-SessionServer

    # Without --rejoin-after the guest reports the shutdown and exits 4, as a client gives up.
    if (!$guest.Process.WaitForExit(3000)) { throw 'Guest kept running after the shutdown' }
    $guestLog = $guest.Output.Result
    if ($guest.Process.ExitCode -ne 4 -or $guestLog -notmatch 'session closed: the server shut down' -or
        $guestLog -match 'send failed|recv error') {
        throw "Guest did not report the shutdown. Received $guestLog"
    }

    # A new server process on the same address. It has no memory of the old session.
    Start-SessionServer ([int]($endpoint -split ':')[-1])
    $rejoined = Wait-ServerLine 'join\s+#(\d+) "Ari"' 8000
    $back = Start-SessionBot Bea 2 after-restart
    Read-SessionBot $back ('[(' + $rejoined + ', "Ari")]') $rejoined

    if (!$observer.Process.WaitForExit(12000)) { throw 'Observer failed to exit' }
    $log = $observer.Output.Result
    $joins = @([regex]::Matches($log, 'joined as #(\d+); already in: ([^\r\n]+)'))
    $events = @([regex]::Matches($log, 'event: ((?:Join|Leave|Chat) \{[^\r\n]+\})') | ForEach-Object { $_.Groups[1].Value })
    $expected = @(
        ('Join { id: ' + $oldId + ', name: "Bea" }')
        ('Chat { id: ' + $oldId + ', text: "before-restart" }')
        ('Join { id: ' + $back.Id + ', name: "Bea" }')
        ('Chat { id: ' + $back.Id + ', text: "after-restart" }')
        "Leave { id: $($back.Id) }"
    )
    $sessions = $log -split 'session closed: '
    if ($observer.Process.ExitCode -ne 0 -or $log -notmatch 'done \(--seconds reached\)' -or
        $log -match 'send failed|recv error' -or
        $joins.Count -ne 2 -or $joins[0].Groups[2].Value -cne '[]' -or
        $joins[1].Groups[1].Value -ne $rejoined -or $joins[1].Groups[2].Value -cne '[]' -or
        $sessions.Count -ne 2 -or $sessions[1] -notmatch '^the server shut down' -or
        [regex]::Matches($log, 'rejoining \(--rejoin-after\)').Count -ne 1 -or
        ($events -join '|') -cne ($expected -join '|') -or
        $sessions[0] -notmatch "peer #$oldId is dead" -or
        $sessions[1] -notmatch "peer #$($back.Id) is alive" -or $sessions[1] -match 'is dead') {
        throw "Unexpected observer session across the restart. Received $log"
    }
    [void](Wait-ServerLine 'leave #(\d+) "Bea" \(bye\)')
    [void](Wait-ServerLine 'leave #(\d+) "Ari" \(bye\)')
    return 'Server shutdown with an observer connected, shutdown reason on both bots, restart on the same port, observer rejoin, late guest join, chat and fresh snapshots.'
}

function Test-LiveMove {
    $ari = Start-SessionBot Ari 9
    $cam = Start-SessionBot Cam 9
    $bea = Start-SessionBot Bea 6
    foreach ($world in 0, 1) {
        Start-Sleep -Milliseconds 1500
        $server.StandardInput.WriteLine("movepeer $($bea.Id) $world")
        [void](Wait-ServerLine "moved peer ($($bea.Id)) to $world")
    }
    Read-SessionBot $bea ('[(' + $ari.Id + ', "Ari")]') $ari.Id @(
        "Leave { id: $($ari.Id) }"
        ('Join { id: ' + $cam.Id + ', name: "Cam" }')
        "Leave { id: $($cam.Id) }"
        ('Join { id: ' + $ari.Id + ', name: "Ari" }')
    ) -ExpectedPeers @($ari.Id,$cam.Id,$ari.Id)
    $visit = @(('Join { id: ' + $bea.Id + ', name: "Bea" }'), "Leave { id: $($bea.Id) }")
    Read-SessionBot $ari '[]' $bea.Id ($visit + $visit) -Visits 2
    Read-SessionBot $cam '[]' $bea.Id $visit
    return 'Live routing round trip, stable player ID, ordered membership and peer snapshots in both worlds.'
}

$sessionDir = Join-Path ([IO.Path]::GetTempPath()) ('sixm-session-' + [guid]::NewGuid().ToString('N'))
[void](New-Item -ItemType Directory -Path $sessionDir)
$config = Join-Path $sessionDir 'session.toml'
try {
    if ($MoveTest) {
        $resource = Join-Path $sessionDir 'resources/sessionmove'
        [void](New-Item -ItemType Directory -Path $resource -Force)
        'ensure sessionmove' | Set-Content (Join-Path $sessionDir 'startup.cfg') -Encoding ASCII
        @'
fx_version 'cerulean'
game 'gta6'
server_script 'server.lua'
'@ | Set-Content (Join-Path $resource 'fxmanifest.lua') -Encoding ASCII
        @'
RegisterCommand('movepeer', function(source, args)
    if source ~= 0 then return end
    local id, world = tonumber(args[1]), tonumber(args[2])
    SetPlayerRoutingBucket(id, world)
    print(('moved peer %d to %d'):format(id, GetPlayerRoutingBucket(id)))
end, true)
'@ | Set-Content (Join-Path $resource 'server.lua') -Encoding ASCII
    }
    Start-SessionServer 0
    $result = if ($TimeoutTest) { Test-TimeoutRecovery }
              elseif ($RestartTest) { Test-ServerRestart }
              elseif ($MoveTest) { Test-LiveMove }
              else { Test-WorldIsolation }
    Stop-SessionServer
    Write-Output "PASS  $result"
} finally {
    foreach ($child in $children) {
        if (!$child.HasExited) {
            $child.Kill()
            [void]$child.WaitForExit(5000)
        }
        $child.Dispose()
    }
    if ((Resolve-Path -LiteralPath $sessionDir).Path -eq $sessionDir -and
        (Split-Path -Leaf $sessionDir) -match '^sixm-session-[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $sessionDir -Recurse -Force
    }
}
