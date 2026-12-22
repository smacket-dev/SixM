<#
.SYNOPSIS
  Test isolated SixM worlds and clean rejoining over real loopback UDP.
.EXAMPLE
  cargo build -p revived-server -p revived-bot
  .\tools\sixm\Test-BotSession.ps1
.EXAMPLE
  .\tools\sixm\Test-BotSession.ps1 -BinDir .\target\release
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
    [switch]$RestartTest
)
if ($TimeoutTest -and $RestartTest) { throw 'Choose one of -TimeoutTest and -RestartTest.' }
$ErrorActionPreference = 'Stop'
# Cargo emits extensionless binaries on Unix. Windows PowerShell 5.1 has no $IsWindows.
$suffix = if ([IO.Path]::DirectorySeparatorChar -eq '\') { '.exe' } else { '' }
$serverExe = Join-Path $BinDir "revived-server$suffix"
$botExe = Join-Path $BinDir "revived-bot$suffix"
foreach ($exe in $serverExe, $botExe) {
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw "Missing $exe. Run cargo build -p revived-server -p revived-bot first."
    }
}

$children = [System.Collections.Generic.List[System.Diagnostics.Process]]::new()
$serverLog = [System.Text.StringBuilder]::new()
function Start-SessionProcess([string]$File, [string]$Arguments) {
    $info = [System.Diagnostics.ProcessStartInfo]::new((Resolve-Path -LiteralPath $File).Path, $Arguments)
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

function Read-SessionBot($Bot, [string]$Roster, [string]$PeerId, [string[]]$Events = @(), [switch]$TimeoutObserver, [int]$Visits = 1) {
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
    $received = [regex]::Matches($log, 'event: ((?:Join|Leave|Chat) \{[^\r\n]+\})')
    $actual = @($received | ForEach-Object { $_.Groups[1].Value })
    if ($Bot.Process.ExitCode -ne 0 -or $log -notmatch 'done \(--seconds reached\)' -or
        $log -match 'send failed|recv error' -or
        $joined.Count -ne 1 -or $joined[0].Value -cne "joined as #$($Bot.Id); already in: $Roster" -or
        $peers.Count -ne $Visits -or @($peers | Where-Object { $_.Groups[1].Value -ne $PeerId }).Count -or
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

$config = [System.IO.Path]::GetTempFileName()
try {
    Start-SessionServer 0
    $result = if ($TimeoutTest) { Test-TimeoutRecovery }
              elseif ($RestartTest) { Test-ServerRestart }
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
    Remove-Item -LiteralPath $config
}
