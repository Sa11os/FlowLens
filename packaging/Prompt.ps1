#Requires -Version 5.1
# Keep the launchers ASCII and this script UTF-8 with BOM for Windows PowerShell 5.1.
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('Install','Uninstall')]
    [string]$Action
)

$ErrorActionPreference = 'Stop'
if ($Action -eq 'Install') {
    $verb = '安装或升级'
    Write-Host @"
  FlowLens 安装与升级

  请先关闭桌面程序。建议用日常账户双击此文件，在系统提示时授权安装。
  安装将注册自动启动的 Windows 服务，登录前和关窗后持续统计整台电脑的流量。
  本机保存网卡、应用名、用量和事件，涵盖所有登录账户及局域网流量。
  首次安装授权当前账户及管理员查看整机记录。升级沿用原查看账户与保留设置。

  默认保留分钟统计 30 天，小时统计 365 天，每日统计 1095 天，事件 90 天。
  秒级曲线保留最近 15 分钟。可在设置中调整历史保留期限。

"@
} else {
    $verb = '卸载'
    Write-Host @"
  FlowLens 卸载

  请先关闭桌面程序。卸载会停止整机流量统计，移除 Windows 服务、桌面快捷方式和程序。
  系统将保留历史记录、设置和备份。已创建的防火墙规则仍然生效。
  如需解除出站限制，请先在 FlowLens 的「事件与防护」页操作。

"@
}

Write-Host "确认${verb}请按 Y，按 N 或回车取消。" -NoNewline
$answer = if ([Console]::IsInputRedirected) {
    [Console]::ReadLine()
} else {
    [Console]::ReadKey($true).KeyChar.ToString()
}
if ($answer -ne 'Y') {
    Write-Host ' 已取消。'
    exit 0
}
Write-Host ' Y'
try {
    & (Join-Path $PSScriptRoot "$Action.ps1")
    if (-not $?) { throw "子脚本返回错误代码 $LASTEXITCODE。" }
} catch {
    Write-Host "${verb}遇到问题，请保留以下错误信息。" -ForegroundColor Red
    Write-Host $_.Exception.Message -ForegroundColor Red
    Write-Host $_.InvocationInfo.PositionMessage
    exit 1
}
if ($Action -eq 'Install') {
    Write-Host '安装完成。请从桌面快捷方式打开 FlowLens。'
} else {
    Write-Host '卸载完成。本机历史记录已保留。'
}
if (-not [Console]::IsInputRedirected) {
    Write-Host '按任意键关闭窗口。'
    [void][Console]::ReadKey($true)
}
exit 0
