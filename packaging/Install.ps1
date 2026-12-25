#Requires -Version 5.1
<#
.SYNOPSIS
Installs or upgrades FlowLens for this computer. Start as the intended viewer.
.PARAMETER ViewerSid
Explicitly select a different Windows account for read access. Upgrades normally
retain the existing viewer. Run the desktop from the shortcut after installation.
#>
[CmdletBinding()]
param([string]$ViewerSid, [string]$InitiatorSid)

. (Join-Path $PSScriptRoot 'Common.ps1')
if (-not $InitiatorSid) { $InitiatorSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value }
Assert-FlowLensSid $InitiatorSid
$options = @('-InitiatorSid', $InitiatorSid)
if ($ViewerSid) {
    Assert-FlowLensSid $ViewerSid
    $options += @('-ViewerSid', $ViewerSid)
}
$source = Join-Path $PSScriptRoot 'flowlens.exe'
Assert-FlowLensLocalPath $source
if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw 'Place flowlens.exe beside Install.ps1.' }
Invoke-FlowLensElevation $PSCommandPath $options
Initialize-FlowLensPaths
if ($ProgramDir -eq $PSScriptRoot) { throw 'Run Install.ps1 from the extracted package directory.' }
$upgrade = Test-FlowLensService
Assert-FlowLensDirectory $ProgramDir -Create
Assert-FlowLensDirectory $DataDir -Create
if (-not $ViewerSid) {
    $ViewerSid = if (Test-Path -LiteralPath $ViewerFile) {
        [IO.File]::ReadAllText($ViewerFile).Trim()
    } else { $InitiatorSid }
}
Assert-FlowLensSid $ViewerSid

# Work from a private copy so all three installed programs are identical.
$backup = Join-Path $DataDir ('setup-' + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($backup)
$stage = Join-Path $backup 'payload.exe'
$changed = $false
$created = $false
$running = $false
$guard = $null
$cleanup = $true
try {
    [IO.File]::Copy($source, $stage)
    $expectedHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $stage).Hash
    if ($upgrade) {
        $service = Get-Service -Name FlowLens
        try { $running = $service.Status -eq 'Running' } finally { $service.Dispose() }
        Set-FlowLensServiceState $false
    }
    Stop-FlowLensDesktop
    $guard = Open-FlowLensMaintenance
    Assert-FlowLensIdle
    # With the collector stopped and its lock held, include the WAL and any
    # rollback journal as a single offline snapshot. Copies inherit private ACLs.
    foreach ($name in ($Binaries + $Settings)) {
        $base = if ($name -in $Binaries) { $ProgramDir } else { $DataDir }
        $path = Join-Path $base $name
        if (Test-Path -LiteralPath $path -PathType Leaf) {
            [IO.File]::Copy($path, (Join-Path $backup $name))
        }
    }
    $changed = $true
    foreach ($name in $Binaries) {
        $path = Join-Path $ProgramDir $name
        [IO.File]::Copy($stage, $path, $true)
        Set-FlowLensBinaryAcl $path
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash -ne $expectedHash) {
            throw "Installation checksum mismatch for $name"
        }
    }
    [IO.File]::WriteAllText($ViewerFile, $ViewerSid, [Text.Encoding]::ASCII)
    if (-not $upgrade) {
        $serviceParams = @{
            Name = 'FlowLens'
            DisplayName = 'FlowLens'
            BinaryPathName = $ServiceImage
            Description = 'Measures local network usage even when the desktop window is closed.'
            StartupType = 'Automatic'
        }
        $newService = New-Service @serviceParams
        $created = $true
        $newService.Dispose()
    }
    if (-not (Test-FlowLensService)) { throw 'FlowLens registration failed.' }
    Invoke-FlowLensServiceTool @('config','FlowLens','start=','auto')
    # Keep only traversal and system profiling privileges in this own-process
    # LocalSystem service. UI and firewall work stay separate.
    Invoke-FlowLensServiceTool @('privs','FlowLens','SeChangeNotifyPrivilege/SeSystemProfilePrivilege')
    Set-FlowLensRecovery
    $guard.Dispose()
    $guard = $null
    Set-FlowLensServiceState $true
} catch {
    $original = $_
    try {
        if ($changed) {
            if ($created -or $upgrade) { Set-FlowLensServiceState $false }
            if ($created) { Invoke-FlowLensServiceTool @('delete','FlowLens') }
            if (-not $guard) { $guard = Open-FlowLensMaintenance }
            foreach ($name in ($Binaries + $Settings)) {
                $base = if ($name -in $Binaries) { $ProgramDir } else { $DataDir }
                $old = Join-Path $backup $name
                $path = Join-Path $base $name
                if (Test-Path -LiteralPath $old -PathType Leaf) {
                    [IO.File]::Copy($old, $path, $true)
                    if ($name -in $Binaries) { Set-FlowLensBinaryAcl $path }
                } elseif (Test-Path -LiteralPath $path -PathType Leaf) {
                    Remove-Item -LiteralPath $path
                }
            }
        }
        if ($guard) { $guard.Dispose(); $guard = $null }
        if ($running) { Set-FlowLensServiceState $true }
    } catch {
        $cleanup = $false
        throw "Setup failed: $original. Rollback needs attention: $_. Offline copies: $backup"
    }
    throw $original
} finally {
    if ($guard) { $guard.Dispose() }
    if ($cleanup) {
        foreach ($name in ($Binaries + $Settings + @('payload.exe'))) {
            $path = Join-Path $backup $name
            if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path }
        }
        [IO.Directory]::Delete($backup, $false)
    }
}

try { Set-FlowLensShortcut $true }
catch { Write-Warning "Desktop shortcut unavailable: $_. Open $Client directly." }
Write-Host "FlowLens is running. Use the desktop shortcut or open $Client"
Write-Host 'Machine usage and application names are visible to the designated viewer and administrators.'
