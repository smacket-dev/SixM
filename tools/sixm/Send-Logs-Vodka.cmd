@echo off
title SixM send logs (VODKA)
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0Send-Logs-Vodka.ps1"
pause
