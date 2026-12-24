@echo off
setlocal DisableDelayedExpansion
chcp 65001 >nul
title FlowLens
echo.
echo   FlowLens 安装与升级
echo.
echo   请先关闭桌面程序。建议用日常账户双击此文件，在系统提示时授权安装。
echo   安装将注册自动启动的 Windows 服务，登录前和关窗后持续统计整台电脑的流量。
echo   本机保存网卡、应用名、用量和事件，涵盖所有登录账户及局域网流量。
echo   首次安装授权当前账户及管理员查看整机记录。升级沿用原查看账户与保留设置。
echo.
echo   默认保留分钟统计 30 天，小时统计 365 天，每日统计 1095 天，事件 90 天。
echo   秒级曲线保留最近 15 分钟。可在设置中调整历史保留期限。
echo.
"%SystemRoot%\System32\choice.exe" /C YN /N /M "确认安装或升级请按 Y，取消请按 N。"
if not "%errorlevel%"=="1" exit /b 0
set "ps=%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe"
if exist "%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe" set "ps=%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
"%ps%" -NoProfile -ExecutionPolicy Bypass -File "%~dp0Install.ps1"
if errorlevel 1 (
    echo 安装遇到问题。请核对上面的提示并保留安装包。
    pause
    exit /b 1
)
echo 安装完成。请从桌面快捷方式打开 FlowLens。
pause
exit /b 0
