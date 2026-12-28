# Copyright 2025-2026 Neuraville Inc.
# Licensed under the Apache License, Version 2.0
#
# Ends a FEAGI that is still running, then builds and starts FEAGI (Windows PowerShell)
#
# Usage: .\start_feagi.ps1 [-DebugAll] [-Genome <path>] [-Yes] [-ExtraArgs <options of feagi>]
#   -Yes  End a running FEAGI without asking
# Example: .\start_feagi.ps1 -Yes -Genome brain.genome -ExtraArgs "--api-port", "9000"

param(
    [switch]$DebugAll,
    [string]$Genome = "",
    [switch]$Yes,
    [string[]]$ExtraArgs = @()
)

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$ProjectRoot = Split-Path -Parent $ScriptDir

$feagiArgs = @()
if (-not ($ExtraArgs -match '^(--config|-f)')) {
    $feagiArgs += @("--config", (Join-Path $ProjectRoot "feagi_configuration.toml"))
}
if ($DebugAll) {
    $feagiArgs += "--debug-all"
}
if ($Genome -ne "") {
    $feagiArgs += @("--genome", $Genome)
}
$feagiArgs += $ExtraArgs

& (Join-Path $ScriptDir "cleanup_feagi.ps1") -Yes:$Yes
if ($LASTEXITCODE -ne 0) {
    Write-Host "Going on. FEAGI will say so if one of its ports is taken"
}

# In the project, so that its Rust version is used. FEAGI itself starts where you are
Push-Location $ProjectRoot
cargo build --release
$built = $LASTEXITCODE
Pop-Location
if ($built -ne 0) {
    exit $built
}

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $ProjectRoot "target" }
& (Join-Path $target "release\feagi.exe") @feagiArgs
exit $LASTEXITCODE
