# Build and test the native Windows MSVC kit. Never publish from this script.
param(
    [Parameter(Mandatory,ParameterSetName='Legacy')][ValidateRange(1,65535)][int]$Sixm,
    [Parameter(Mandatory,ParameterSetName='Stable')][ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+$')][string]$StableVersion,
    [string]$Out = 'target\candidates'
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$oldFlags = $env:CARGO_ENCODED_RUSTFLAGS
$oldTarget = $env:CARGO_TARGET_DIR
$report = [Collections.Generic.List[string]]::new()

function Invoke-CheckedCargo([string[]]$Options) {
    $summary = @(& cargo @Options | Tee-Object -Variable output | Select-String '^test result: ok\. (\d+) passed; .* (\d+) ignored;')
    if ($LASTEXITCODE) { $output | Write-Host; throw "Failed cargo $Options" }
    if ($Options[0] -eq 'test') {
        $passed = 0
        $ignored = 0
        foreach ($line in $summary) {
            $passed += [int]$line.Matches[0].Groups[1].Value
            $ignored += [int]$line.Matches[0].Groups[2].Value
        }
        if (!$passed) { throw 'Expected nonempty test suite' }
        $report.Add("- PASS cargo $Options ($passed passed, $ignored ignored)")
    } else {
        $report.Add("- PASS cargo $Options")
    }
}

Push-Location $root
try {
    $changes = git status --porcelain
    if ($LASTEXITCODE -or $changes) { throw 'Commit changes before preparing a candidate.' }
    $source = git rev-parse HEAD
    if ($LASTEXITCODE) { throw 'Missing source revision' }
    if (!(rustc -vV | Select-String '^host: x86_64-pc-windows-msvc$')) { throw 'Requires Windows x64 MSVC Rust' }
    $report.Add("# Local Windows checks for $source")
    $report.Add('')
    $report.Add("Toolchain $(rustc --version)")
    $report.Add('')
    $env:CARGO_TARGET_DIR = $null
    Invoke-CheckedCargo @('test','--workspace','--locked')
    Invoke-CheckedCargo @('test','--manifest-path','launcher/Cargo.toml','--locked')
    # crt-static: a clean Windows has no VCRUNTIME140.dll, and programs that need it don't start there.
    $env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$env:USERPROFILE=/build","--remap-path-prefix=$root=/SixM",'-C','link-arg=/PDBALTPATH:%_PDB%','-C','target-feature=+crt-static') -join [char]31
    Invoke-CheckedCargo @('build','--locked','--workspace','--release')
    Invoke-CheckedCargo @('build','--locked','--release','--manifest-path','launcher/Cargo.toml')
    foreach ($program in (Get-ChildItem 'target\release\*.exe','target\release\*.dll','launcher\target\release\*.exe')) {
        $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($program.FullName))
        if ($text -match '(?i)\b(VCRUNTIME|MSVCP)\d+(_\d)?\.dll') { throw "$($program.Name) needs $($Matches[0]), which a clean Windows doesn't have" }
    }
    $serverHash = (Get-FileHash -LiteralPath "$root\target\release\revived-server.exe" -Algorithm SHA256).Hash
    foreach ($scenario in @{}, @{ MoveTest = $true }, @{ TimeoutTest = $true }, @{ RestartTest = $true }) {
        $result = & "$PSScriptRoot\Test-BotSession.ps1" -BinDir "$root\target\release" @scenario
        if ($result -notmatch '^PASS ') { throw 'Bot verification failed' }
        $report.Add("- $result")
    }
    $report.Add('')
    $report.Add("Tested server SHA-256 $serverHash")
    $report.Add('No game, physical multiplayer or clean-machine verification in this run.')
    $changes = git status --porcelain
    if ($LASTEXITCODE -or $changes -or (git rev-parse HEAD) -ne $source) { throw 'Source changed while building' }
    $report | Set-Content -LiteralPath 'target\sixm-test-results.md' -Encoding utf8
    if ($PSCmdlet.ParameterSetName -eq 'Stable') {
        $options = @{ StableVersion = $StableVersion }
        $check = @{ StableVersion = $StableVersion }
        $filter = "SixM-v$StableVersion.zip"
    } else {
        $options = @{ Sixm = $Sixm }
        $check = @{ Revision = $Sixm }
        $filter = "SixM-*-sixm.$Sixm.zip"
    }
    & "$PSScriptRoot\Build-Release.ps1" @options -Out $Out -TestResults 'target\sixm-test-results.md' -Native
    $zip = @(Get-ChildItem -LiteralPath $Out -Filter $filter)
    if ($zip.Count -ne 1) { throw 'Expected exactly one archive for this revision' }
    & "$PSScriptRoot\Test-Release.ps1" -Zip $zip[0].FullName -Candidate @check -TestTampering -TestedServerSha256 $serverHash
    # The launcher's updater must accept what is about to be released.
    $env:SIXM_RELEASE_ZIP = $zip[0].FullName
    Invoke-CheckedCargo @('test','--manifest-path','launcher/Cargo.toml','--locked','--lib','release_zip_installs','--','--ignored')
} finally {
    $env:SIXM_RELEASE_ZIP = $null
    $env:CARGO_ENCODED_RUSTFLAGS = $oldFlags
    $env:CARGO_TARGET_DIR = $oldTarget
    Pop-Location
}
