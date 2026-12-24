@echo off
setlocal DisableDelayedExpansion
title FlowLens
set "ps=%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe"
if exist "%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe" set "ps=%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
"%ps%" -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0Prompt.ps1" -Action Uninstall
if "%errorlevel%"=="0" exit /b 0
pause
exit /b 1
