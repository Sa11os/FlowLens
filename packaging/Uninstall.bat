@echo off
setlocal DisableDelayedExpansion
chcp 65001 >nul
title FlowLens
echo.
echo   FlowLens 卸载
echo.
echo   请先关闭桌面程序。卸载会停止整机流量统计，移除 Windows 服务、桌面快捷方式和程序。
echo   系统将保留历史记录、设置和备份。已创建的防火墙规则仍然生效。
echo   如需解除出站限制，请先在 FlowLens 的网络防护页操作。
echo.
"%SystemRoot%\System32\choice.exe" /C YN /N /M "确认卸载请按 Y，取消请按 N。"
if not "%errorlevel%"=="1" exit /b 0
set "ps=%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe"
if exist "%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe" set "ps=%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
"%ps%" -NoProfile -ExecutionPolicy Bypass -File "%~dp0Uninstall.ps1"
if errorlevel 1 (
    echo 卸载遇到问题。请核对上面的提示。
    pause
    exit /b 1
)
echo 卸载完成。本机历史记录已保留。
pause
exit /b 0
