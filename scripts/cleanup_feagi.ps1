# Copyright 2025-2026 Neuraville Inc.
# Licensed under the Apache License, Version 2.0
#
# Ends every FEAGI that is running (Windows PowerShell). Only programs named exactly `feagi` count, so that
# nothing else with "feagi" in its path is ended.
#
# Windows ends a program from outside without a clean stop. For a clean one, press Ctrl+C where FEAGI runs.
#
# Usage: .\cleanup_feagi.ps1 [-Yes] [-Force]
#   -Yes    Don't ask first
#   -Force  Also end those of other users, if you may
# Exit code: 0 if no FEAGI is running any more, else 1

param(
    [switch]$Force,
    [switch]$Yes
)

$running = @(Get-Process -Name "feagi" -ErrorAction SilentlyContinue)
if ($running.Count -eq 0) {
    Write-Host "No FEAGI is running"
    exit 0
}

Write-Host "Running now:"
foreach ($process in $running) {
    Write-Host "  $($process.Id) $($process.Path)"
}
if (-not $Yes) {
    $answer = Read-Host "Stop? [y/N]"
    if ($answer -notmatch '^[Yy]$') {
        Write-Host "Nothing was stopped"
        exit 1
    }
}

$running | Stop-Process -Force:$Force -ErrorAction SilentlyContinue
$running | Wait-Process -Timeout 6 -ErrorAction SilentlyContinue
if (Get-Process -Id $running.Id -ErrorAction SilentlyContinue) {
    Write-Host "FEAGI is still running. Try it with -Force, in a PowerShell that runs as administrator" -ForegroundColor Red
    exit 1
}
Write-Host "Stopped"
exit 0
