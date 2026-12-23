<#
.SYNOPSIS
  Measure server tick time, traffic and recovery with N bot processes over loopback UDP.
.DESCRIPTION
  For each client count, starts a server with perf_every = 1 and that many bots walking within
  20 m of each other (-Layout dispersed: 2 km apart; groups: fours 2 km apart). -Loss makes
  every bot drop that fraction of packets each way. The last bot goes silent for 3 s and
  returns from a new port under the same name (takeover). Prints a Markdown table: server perf
  lines from the steady window, and the time from the returning bot's restart to its first
  snapshot of every other player.
  Loopback has no real latency or loss. Every bot runs on this PC, so bot CPU load is included.
.EXAMPLE
  cargo build --release -p revived-server -p revived-bot
  .\tools\sixm\Measure-BotScale.ps1
.EXAMPLE
  .\tools\sixm\Measure-BotScale.ps1 -Clients 2,4 -BinDir .\target\debug
#>
param(
    [int[]]$Clients = @(2, 4, 8, 16),
    [string]$BinDir = (Join-Path $PSScriptRoot '..\..\target\release'),
    [switch]$Scoped,
    [ValidateSet('clustered', 'dispersed', 'groups')]
    [string]$Layout = 'clustered',
    [ValidateRange(0.0, 0.5)]
    [double]$Loss = 0
)
$ErrorActionPreference = 'Stop'
$serverExe = Join-Path $BinDir 'revived-server.exe'
$botExe = Join-Path $BinDir 'revived-bot.exe'
foreach ($exe in $serverExe, $botExe) {
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw "Missing $exe. Run cargo build --release -p revived-server -p revived-bot first."
    }
}
foreach ($n in $Clients) { if ($n -lt 2 -or $n -gt 128) { throw 'Each client count must be 2 to 128.' } }

# Seconds after the bots start. The steady window ends before the last bot goes silent.
$steadyFrom, $vanishAt, $returnAfter, $runFor = 4, 14, 3, 24

function Read-Seconds([string]$Line) {
    if ($Line -match '^\[\s*([\d.]+)\]') { return [double]$Matches[1] }
    throw "No time stamp in '$Line'"
}

function Measure-Count([int]$Count, [string]$Dir) {
    $config = Join-Path $Dir 'server.toml'
    @"
bind = "127.0.0.1"
port = 0
max_players = 128
scoped_sync = $(if ($Scoped) { 'true' } else { 'false' })
perf_every = 1
"@ | Set-Content -LiteralPath $config -Encoding ASCII
    $serverLog = Join-Path $Dir 'server.log'
    $procs = [System.Collections.Generic.List[System.Diagnostics.Process]]::new()
    try {
        $server = Start-Process -FilePath (Resolve-Path $serverExe) -ArgumentList "--config `"$config`"" `
            -RedirectStandardOutput $serverLog -NoNewWindow -PassThru
        $procs.Add($server)
        $endpoint = $null
        for ($i = 0; $i -lt 100 -and !$endpoint; $i++) {
            Start-Sleep -Milliseconds 50
            $text = Get-Content -LiteralPath $serverLog -Raw -ErrorAction SilentlyContinue
            if ($text -match 'listening on udp (127\.0\.0\.1:\d+) ') { $endpoint = $Matches[1] }
        }
        if (!$endpoint) { throw 'The server did not start' }
        $serverStart = (Get-Content -LiteralPath $serverLog | Where-Object { $_ -match 'listening on udp' } | Select-Object -First 1)
        $serverAt = Read-Seconds $serverStart

        $bots = for ($i = 0; $i -lt $Count; $i++) {
            # Walk centres as in the scale example: together, 2 km apart, or in fours 2 km apart.
            $centre = switch ($Layout) { 'clustered' { 0 } 'dispersed' { $i * 2000 } 'groups' { [math]::Floor($i / 4) * 2000 } }
            $options = "--server $endpoint --name bot$i --seconds $runFor --circle $centre,0,0 --offset $($i * 2),0,0"
            if ($Loss -gt 0) { $options += " --loss $Loss --seed $($i + 1)" }
            if ($i -eq $Count - 1) { $options += " --vanish-at $vanishAt --return-after $returnAfter" }
            $log = Join-Path $Dir "bot$i.log"
            $p = Start-Process -FilePath (Resolve-Path $botExe) -ArgumentList $options `
                -RedirectStandardOutput $log -NoNewWindow -PassThru
            $procs.Add($p)
            @{ Process = $p; Log = $log }
        }
        $botsAt = (Get-Content -LiteralPath $serverLog | Select-Object -Last 1 | ForEach-Object { Read-Seconds $_ })
        foreach ($b in $bots) {
            if (!$b.Process.WaitForExit(($runFor + 15) * 1000)) { throw 'A bot did not finish' }
        }
        Start-Sleep -Milliseconds 1200
    } finally {
        foreach ($p in $procs) { if (!$p.HasExited) { $p.Kill(); [void]$p.WaitForExit(5000) } }
    }

    $lines = Get-Content -LiteralPath $serverLog
    $joins = @($lines | Where-Object { $_ -match 'join\s+#\d+ "bot\d+"' })
    if ($joins.Count -ne $Count + 1) { throw "Expected $($Count + 1) joins (one takeover). See $serverLog" }
    $firstJoin = Read-Seconds $joins[0]
    $perf = @($lines | Where-Object { $_ -match 'perf: (\d+) players' } | ForEach-Object {
        $at = Read-Seconds $_
        if ($_ -notmatch 'perf: (\d+) players, (\d+) ticks in [\d.]+ s, tick mean (\d+) us p99 (\d+) us max (\d+) us, (\d+) late, out (\d+) B/s (\d+) pkt/s, in (\d+) B/s (\d+) pkt/s') {
            throw "Unreadable perf line: $_"
        }
        [pscustomobject]@{ At = $at - $firstJoin; Players = [int]$Matches[1]; Ticks = [int]$Matches[2]
            Mean = [int]$Matches[3]; P99 = [int]$Matches[4]; Max = [int]$Matches[5]; Late = [int]$Matches[6]
            Out = [int]$Matches[7]; OutPkt = [int]$Matches[8]; In = [int]$Matches[9] }
    } | Where-Object { $_.At -ge $steadyFrom -and $_.At -le $vanishAt - 0.5 -and $_.Players -eq $Count })
    if ($perf.Count -lt 5) { throw "Only $($perf.Count) steady perf lines. See $serverLog" }

    $last = Get-Content -LiteralPath $bots[-1].Log
    $back = @($last | Where-Object { $_ -match 'back \(--return-after\)' })
    $views = @($last | Where-Object { $_ -match "full view of $($Count - 1) others" })
    if ($back.Count -ne 1 -or $views.Count -ne 2) { throw "Missing recovery lines. See $($bots[-1].Log)" }
    $joinedAgain = @($last | Where-Object { $_ -match 'joined as #' })[1]
    # Each bot's 10 s status line covers 5-10 s after it started: steady, before the silence.
    $gaps = foreach ($b in $bots) {
        Get-Content -LiteralPath $b.Log | Where-Object { $_ -match 'worst snapshot gap (\d+) ms' -and (Read-Seconds $_) -gt 7 -and (Read-Seconds $_) -lt 12 } |
            ForEach-Object { if ($_ -match 'worst snapshot gap (\d+) ms') { [int]$Matches[1] } }
    }
    if (@($gaps).Count -ne $Count) { throw "Expected one steady status line per bot. See $Dir" }
    $sum = { param($p) ($perf | Measure-Object -Property $p -Sum).Sum }
    $ticks = & $sum 'Ticks'
    [pscustomobject]@{
        Clients = $Count
        Reports = $perf.Count
        TickMean = [math]::Round(($perf | ForEach-Object { $_.Mean * $_.Ticks } | Measure-Object -Sum).Sum / $ticks, 0)
        TickP99 = ($perf | Measure-Object -Property P99 -Maximum).Maximum
        TickMax = ($perf | Measure-Object -Property Max -Maximum).Maximum
        Late = & $sum 'Late'
        TickRate = [math]::Round($ticks / ($perf.Count), 1)
        Out = [math]::Round((& $sum 'Out') / $perf.Count)
        OutPkt = [math]::Round((& $sum 'OutPkt') / $perf.Count)
        In = [math]::Round((& $sum 'In') / $perf.Count)
        Rejoin = [math]::Round(((Read-Seconds $joinedAgain) - (Read-Seconds $back[0])) * 1000)
        FullView = [math]::Round(((Read-Seconds $views[1]) - (Read-Seconds $back[0])) * 1000)
        Gap = ($gaps | Measure-Object -Maximum).Maximum
    }
}

$root = Join-Path ([System.IO.Path]::GetTempPath()) ("sixm-scale-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
try {
    $rows = foreach ($n in $Clients) {
        $dir = Join-Path $root "n$n"
        New-Item -ItemType Directory -Path $dir | Out-Null
        Measure-Count $n $dir
    }
    "Loopback UDP, layout $Layout, scoped_sync = $([bool]$Scoped), bot loss $($Loss * 100)% each way, steady window $steadyFrom-$vanishAt s, 1 s reports."
    '| Clients | Reports | Ticks/s | Tick mean (us) | Tick p99 max (us) | Tick max (us) | Late ticks | Server out (B/s) | Out (pkt/s) | Server in (B/s) | Worst snapshot gap (ms) | Rejoin handshake (ms) | Restart to full view (ms) |'
    '| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |'
    foreach ($r in $rows) {
        "| $($r.Clients) | $($r.Reports) | $($r.TickRate) | $($r.TickMean) | $($r.TickP99) | $($r.TickMax) | $($r.Late) | $($r.Out) | $($r.OutPkt) | $($r.In) | $($r.Gap) | $($r.Rejoin) | $($r.FullView) |"
    }
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
