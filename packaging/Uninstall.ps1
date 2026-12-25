#Requires -Version 5.1
<#
.SYNOPSIS
Removes the FlowLens service, desktop shortcut, and the three installed programs.
Retains history, settings, backups, and user-created firewall rules.
#>
[CmdletBinding()]
param()

. (Join-Path $PSScriptRoot 'Common.ps1')
Invoke-FlowLensElevation $PSCommandPath @()
Initialize-FlowLensPaths
if (-not (Test-FlowLensService)) { throw 'FlowLens service registration was not found.' }
Assert-FlowLensDirectory $ProgramDir
Assert-FlowLensDirectory $DataDir
$service = Get-Service -Name FlowLens
try { $running = $service.Status -eq 'Running' } finally { $service.Dispose() }
Set-FlowLensServiceState $false
Stop-FlowLensDesktop
try {
    Assert-FlowLensIdle
    Invoke-FlowLensServiceTool @('delete','FlowLens')
} catch {
    if ($running) { Set-FlowLensServiceState $true }
    throw
}
try { Set-FlowLensShortcut $false } catch { Write-Warning $_ }
foreach ($name in $Binaries) {
    $path = Join-Path $ProgramDir $name
    if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path }
}
if (-not (Get-ChildItem -LiteralPath $ProgramDir -Force)) {
    [IO.Directory]::Delete($ProgramDir, $false)
}
Remove-FlowLensUserStartup
Write-Host "FlowLens uninstalled. Local history, settings, and backups retained at $DataDir"
Write-Host 'Existing Windows firewall rules remain active.'
