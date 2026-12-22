#!/usr/bin/env bash
# Run SixM's Windows test suites on the Azure test VM, then deallocate it.
#
# Usage: tools/sixm/azure/Test-AzureVm.sh [git ref, default main]
#
# Needs: az (signed in to the subscription that holds the VM) and gh (signed in
# with read access to the repository). Override the VM with SIXM_AZ_RG / SIXM_AZ_VM.
#
# The VM never receives repository credentials. It gets a short-lived, read-only
# codeload link for one commit and a SHA-256 to check it against. It cannot
# commit or push. Logs stay on the VM under C:\SixMTest\<sha>\.
#
# Expected VM layout (set up once): Rust in C:\Cargo + C:\Rustup, Git, Visual
# Studio Build Tools (MSVC), .NET 10 SDK in C:\dotnet (for the C# runtime tests).
set -euo pipefail

REF="${1:-main}"
RG="${SIXM_AZ_RG:-sixm-win-test}"
VM="${SIXM_AZ_VM:-sixm-build}"
REPO="${SIXM_REPO:-smacket-dev/SixM}"
KEEP_RUNNING="${SIXM_AZ_KEEP_RUNNING:-0}"
RUN_NAME="SixMTests"

SHA="$(gh api "repos/$REPO/commits/$REF" --jq .sha)"
SHORT="${SHA:0:7}"
echo "Testing $REPO at $SHORT ($REF) on $RG/$VM"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# A short-lived download link: GitHub redirects the zipball API to codeload
# with a token that only reads this archive and expires within minutes.
link() {
  curl -fsS -o /dev/null -D - -H "Authorization: Bearer $(gh auth token)" \
    "https://api.github.com/repos/$REPO/zipball/$SHA" |
    tr -d '\r' | awk 'tolower($1)=="location:"{print $2}'
}
curl -fsSL -o "$tmp/src.zip" -H "Authorization: Bearer $(gh auth token)" \
  "https://api.github.com/repos/$REPO/zipball/$SHA"
DIGEST="$(sha256sum "$tmp/src.zip" | cut -d' ' -f1)"

power="$(az vm get-instance-view -g "$RG" -n "$VM" \
  --query "instanceView.statuses[?starts_with(code,'PowerState/')].code | [0]" -o tsv)"
if [[ "$power" != "PowerState/running" ]]; then
  echo "Starting VM ($power)"
  az vm start -g "$RG" -n "$VM" -o none
fi

cat >"$tmp/run.ps1" <<'PS'
param([string]$src, [string]$digest, [string]$sha)
$ErrorActionPreference = "Stop"; $ProgressPreference = "SilentlyContinue"
$root = "C:\SixMTest\$sha"
if (Test-Path $root) { Remove-Item -Recurse -Force $root }
New-Item -ItemType Directory -Force $root | Out-Null
Set-Location $root
Invoke-WebRequest -UseBasicParsing -Uri $src -OutFile source.zip
if ((Get-FileHash source.zip).Hash -ne $digest.ToUpper()) { throw "Hash mismatch" }
tar.exe -xf source.zip
$dir = Get-ChildItem -Directory | Where-Object { Test-Path "$($_.FullName)\Cargo.toml" } | Select-Object -First 1
if (-not $dir) { throw "Extraction failed" }
Set-Location $dir.FullName
$env:RUSTUP_HOME = "C:\Rustup"; $env:CARGO_HOME = "C:\Cargo"
$env:DOTNET_ROOT = "C:\dotnet"; $env:DOTNET_CLI_TELEMETRY_OPTOUT = "1"
$env:Path = "C:\Cargo\bin;C:\dotnet;C:\Program Files\Git\cmd;" + $env:Path
$env:CARGO_PROFILE_TEST_DEBUG = "0"; $env:CARGO_PROFILE_DEV_DEBUG = "0"
$env:CARGO_INCREMENTAL = "0"; $env:CARGO_TARGET_DIR = "C:\SixMTest\target"
if (Test-Path C:\dotnet\dotnet.exe) { $env:SIXM_REQUIRE_DOTNET = "1" }
$ErrorActionPreference = "Continue"
cmd.exe /d /c "cargo test --locked --workspace > $root\workspace.log 2>&1"
"workspace=$LASTEXITCODE" | Set-Content $root\result.txt
cmd.exe /d /c "cargo test --locked --manifest-path launcher/Cargo.toml > $root\launcher.log 2>&1"
"launcher=$LASTEXITCODE" | Add-Content $root\result.txt
Get-Content $root\result.txt
PS

# Link is fetched last so it is still fresh when the VM downloads it.
SRC="$(link)"
[[ -n "$SRC" ]] || { echo "Could not get a download link" >&2; exit 1; }

az vm run-command delete -g "$RG" --vm-name "$VM" --run-command-name "$RUN_NAME" --yes -o none 2>/dev/null || true
az vm run-command create -g "$RG" --vm-name "$VM" --run-command-name "$RUN_NAME" \
  --script @"$tmp/run.ps1" --async-execution true --timeout-in-seconds 10800 \
  --parameters "digest=$DIGEST" "sha=$SHORT" \
  --protected-parameters "src=$SRC" -o none

echo "Running tests (this takes a while on a cold cache)..."
state=""
for _ in $(seq 1 360); do
  state="$(az vm run-command show -g "$RG" --vm-name "$VM" --run-command-name "$RUN_NAME" \
    --instance-view --query instanceView.executionState -o tsv 2>/dev/null || true)"
  case "$state" in Succeeded|Failed|TimedOut|Canceled) break ;; esac
  sleep 30
done
echo "Run state: $state"

az vm run-command invoke -g "$RG" -n "$VM" --command-id RunPowerShellScript \
  --query "value[0].message" -o tsv --scripts "
cd C:\SixMTest\\$SHORT; Get-Content result.txt -EA SilentlyContinue
foreach (\$n in 'workspace','launcher') { \$f = \"\$n.log\"; if (-not (Test-Path \$f)) { continue }
  \$ok=0; \$bad=0; \$ig=0
  foreach (\$l in Get-Content \$f) { if (\$l -match '^test result: .*? (\d+) passed; (\d+) failed; (\d+) ignored') { \$ok+=[int]\$Matches[1]; \$bad+=[int]\$Matches[2]; \$ig+=[int]\$Matches[3] } }
  \"\$n passed=\$ok failed=\$bad ignored=\$ig\"
  Select-String -Path \$f -Pattern '^error|^failures:|FAILED\$|panicked' | Select-Object -First 15 -ExpandProperty Line }
" | tee "$tmp/summary.txt"

if [[ "$KEEP_RUNNING" != "1" ]]; then
  echo "Deallocating VM"
  az vm deallocate -g "$RG" -n "$VM" -o none --no-wait
fi

grep -q '^workspace=0' "$tmp/summary.txt" && grep -q '^launcher=0' "$tmp/summary.txt"
