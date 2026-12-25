# Shared by Install.ps1 and Uninstall.ps1. Windows PowerShell 5.1 / PowerShell 7 x64.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSEdition -eq 'Desktop') { Add-Type -AssemblyName System.ServiceProcess }

function Assert-FlowLensLocalPath([string]$Path) {
    if ($Path -notmatch '^[A-Za-z]:\\' -or $Path.Substring(3) -match '[:*?"<>\r\n|/]' -or
        [IO.Path]::GetFullPath($Path) -ne $Path) {
        throw "Expected a canonical local path: $Path"
    }
    $drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($Path))
    if ($drive.DriveType -ne [IO.DriveType]::Fixed) { throw "Use a local fixed drive: $Path" }
    for ($part = $Path; $part; $part = [IO.Path]::GetDirectoryName($part)) {
        if (Test-Path -LiteralPath $part) {
            $item = Get-Item -Force -LiteralPath $part
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw "Reparse point rejected: $part"
            }
        }
    }
}

function Assert-FlowLensSid([string]$Sid) {
    if ($Sid -notmatch '^S-1-(5-21|12-1)(-[0-9]+){4}$' -or
        [Security.Principal.SecurityIdentifier]::new($Sid).Value -cne $Sid) {
        throw 'Use the Windows account SID of the intended viewer.'
    }
}

function Get-FlowLensSetupFailure([int]$ProcessId, [datetime]$Since, [string]$Script) {
    # ShellExecute with RunAs has no redirected stderr. Windows PowerShell
    # records unhandled errors as event 4100. Only read this invocation.
    $filter = "*[System[EventID=4100 and Execution[@ProcessID=$ProcessId]]]"
    for ($attempt = 0; $attempt -lt 4; $attempt++) {
        try {
            $events = Get-WinEvent -LogName 'Microsoft-Windows-PowerShell/Operational' -FilterXPath $filter -MaxEvents 5 -ErrorAction Stop
            foreach ($event in $events) {
                if ($event.TimeCreated -lt $Since -or $event.Properties.Count -lt 3) { continue }
                $context = [string]$event.Properties[0].Value
                if ($context.IndexOf($Script, [StringComparison]::OrdinalIgnoreCase) -lt 0) { continue }
                $message = ([string]$event.Properties[2].Value).Trim()
                if ($message) { return (($message -split '\r?\n')[0] -replace '^[^=]*=\s*','') }
            }
        } catch {
            # The Operational log can be disabled or unavailable to this user.
        }
        Start-Sleep -Milliseconds 120
    }
}

function Remove-FlowLensUserStartup {
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    # Only remove our conventionally named entry. Other startup items and
    # other users' registry hives are deliberately untouched.
    try {
        if ($null -ne (Get-ItemProperty -LiteralPath $key -Name 'FlowLens' -ErrorAction SilentlyContinue)) {
            Remove-ItemProperty -LiteralPath $key -Name 'FlowLens' -ErrorAction Stop
        }
    }
    catch { Write-Warning "Could not clear this account's FlowLens startup entry: $_" }
}

function Invoke-FlowLensElevation([string]$Script, [string[]]$Options) {
    if (-not [Environment]::Is64BitProcess) { throw 'Run from 64-bit Windows PowerShell.' }
    Assert-FlowLensLocalPath $Script
    $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { return }
    $ps = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
    $arguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', ('"{0}"' -f $Script)) + $Options
    # Keep UAC interactive. Supply only previously validated account SIDs as options.
    $since = Get-Date
    $child = Start-Process -FilePath $ps -ArgumentList $arguments -Verb RunAs -WindowStyle Hidden -PassThru -Wait
    if ($child.ExitCode -ne 0) {
        $detail = Get-FlowLensSetupFailure $child.Id $since $Script
        if (-not $detail) {
            $detail = "Run $([IO.Path]::GetFileName($Script)) in an elevated PowerShell window for details. Use -ViewerSid when installing for a different account."
        }
        throw "FlowLens setup failed (exit $($child.ExitCode), PID $($child.Id)). $detail"
    }
    if ([IO.Path]::GetFileName($Script) -eq 'Install.ps1') {
        Write-Host 'FlowLens service installed. Open FlowLens from the desktop shortcut.'
    } else {
        Remove-FlowLensUserStartup
        Write-Host 'FlowLens uninstalled. Machine history retained in ProgramData\FlowLens.'
    }
    exit 0
}

function Get-FlowLensPath([Environment+SpecialFolder]$Folder, [string]$Leaf) {
    $base = [Environment]::GetFolderPath($Folder)
    if (-not $base) { throw "Windows folder is unavailable: $Folder" }
    $target = Join-Path $base $Leaf
    Assert-FlowLensLocalPath $target
    return $target
}

function Initialize-FlowLensPaths {
    $script:ProgramDir = Get-FlowLensPath ProgramFiles 'FlowLens'
    $script:DataDir = Get-FlowLensPath CommonApplicationData 'FlowLens'
    $script:Shortcut = Get-FlowLensPath CommonDesktopDirectory 'FlowLens.lnk'
    $script:Client = Join-Path $ProgramDir 'FlowLens.exe'
    $script:ServiceImage = '"{0}" --service' -f (Join-Path $ProgramDir 'FlowLens.Service.exe')
    $script:Binaries = @('FlowLens.exe', 'FlowLens.Admin.exe', 'FlowLens.Service.exe')
    $script:Settings = @('viewer.sid', 'monitor.json', 'usage-v2.sqlite3', 'usage-v2.sqlite3-wal',
        'usage-v2.sqlite3-shm', 'usage-v2.sqlite3-journal')
    $script:ViewerFile = Join-Path $DataDir 'viewer.sid'
}

function Test-FlowLensProtectedAcl(
    [Security.AccessControl.FileSystemSecurity]$Actual,
    [Security.AccessControl.FileSystemSecurity]$Expected
) {
    # Windows can return D:PAI after writing D:P. AI is a descriptor flag,
    # separate from the protection bit and from each ACE's inheritance flags.
    # Compare every binary entry in order, including its type, SID and mask.
    if (-not $Actual.AreAccessRulesProtected -or -not $Expected.AreAccessRulesProtected) { return $false }
    $left = [Security.AccessControl.RawSecurityDescriptor]::new($Actual.GetSecurityDescriptorBinaryForm(), 0).DiscretionaryAcl
    $right = [Security.AccessControl.RawSecurityDescriptor]::new($Expected.GetSecurityDescriptorBinaryForm(), 0).DiscretionaryAcl
    if ($null -eq $left -or $null -eq $right -or $left.Count -ne $right.Count) { return $false }
    for ($index = 0; $index -lt $right.Count; $index++) {
        if (-not $left[$index].Equals($right[$index])) { return $false }
    }
    return $true
}

function Assert-FlowLensDirectory([string]$Path, [switch]$Create) {
    if ($Path -notin @($ProgramDir, $DataDir)) { throw 'Unexpected installation directory.' }
    $sddl = 'O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)'
    if ($Path -eq $ProgramDir) { $sddl += '(A;OICI;0x1200a9;;;BU)' }
    $expected = [Security.AccessControl.DirectorySecurity]::new()
    $expected.SetSecurityDescriptorSddlForm($sddl)
    if (-not (Test-Path -LiteralPath $Path)) {
        if (-not $Create) { throw "Missing installation directory: $Path" }
        # Set the protected ACL at creation. Never take over an untrusted pre-existing folder.
        if ($PSVersionTable.PSEdition -eq 'Desktop') {
            [void][IO.Directory]::CreateDirectory($Path, $expected)
        } else {
            [IO.FileSystemAclExtensions]::Create([IO.DirectoryInfo]::new($Path), $expected)
        }
    }
    Assert-FlowLensLocalPath $Path
    $acl = Get-Acl -LiteralPath $Path
    if ($acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin @('S-1-5-18','S-1-5-32-544') -or
        -not (Test-FlowLensProtectedAcl $acl $expected)) {
        throw "Owner or permissions differ from the protected installation layout: $Path"
    }
    foreach ($item in Get-ChildItem -LiteralPath $Path -Force) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Unexpected link in protected directory: $($item.Name)"
        }
    }
}

function Test-FlowLensService {
    $key = 'HKLM:\SYSTEM\CurrentControlSet\Services\FlowLens'
    if (-not (Test-Path -LiteralPath $key)) { return $false }
    $registered = Get-ItemProperty -LiteralPath $key
    if ($registered.ImagePath -ne $ServiceImage -or $registered.ObjectName -ne 'LocalSystem' -or
        $registered.Type -ne 16) { throw 'Another service already uses the name FlowLens.' }
    return $true
}

function Set-FlowLensBinaryAcl([string]$Path) {
    $acl = [Security.AccessControl.FileSecurity]::new()
    $sections = [Security.AccessControl.AccessControlSections]::Owner -bor [Security.AccessControl.AccessControlSections]::Access
    $acl.SetSecurityDescriptorSddlForm('O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)', $sections)
    Set-Acl -LiteralPath $Path -AclObject $acl
    $actual = Get-Acl -LiteralPath $Path
    if ($actual.GetOwner([Security.Principal.SecurityIdentifier]).Value -ne 'S-1-5-32-544') {
        throw "Program owner verification failed (expected Administrators): $Path"
    }
    if (-not (Test-FlowLensProtectedAcl $actual $acl)) {
        throw "Program access rules or inheritance protection failed verification: $Path"
    }
}

function Set-FlowLensServiceState([bool]$Running) {
    $controller = [ServiceProcess.ServiceController]::new('FlowLens')
    try {
        $desired = if ($Running) { 'Running' } else { 'Stopped' }
        if ($controller.Status -eq $desired) { return }
        if ($Running) { $controller.Start() }
        elseif ($controller.Status -ne 'StopPending') {
            Invoke-FlowLensServiceTool @('stop','FlowLens')
        }
        $controller.WaitForStatus($desired, [TimeSpan]::FromSeconds(35))
    } finally {
        $controller.Dispose()
    }
}

function Invoke-FlowLensServiceTool([string[]]$Options) {
    & (Join-Path ([Environment]::SystemDirectory) 'sc.exe') @Options | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Service operation failed ($LASTEXITCODE)." }
}

function Open-FlowLensMaintenance {
    $path = Join-Path $DataDir 'collector.lock'
    return [IO.File]::Open($path, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
}

function Stop-FlowLensDesktop {
    # Gracefully stop desktop UI processes launched from the protected install
    # directory so upgrades and uninstalls succeed even when minimized to tray.
    $targets = @('FlowLens.exe', 'FlowLens.Admin.exe') | ForEach-Object { Join-Path $ProgramDir $_ }
    $procs = Get-Process -Name 'FlowLens', 'FlowLens.Admin' -ErrorAction SilentlyContinue
    $matched = @()
    foreach ($p in $procs) {
        try {
            if ($p.Id -eq $PID) { continue }
            $path = $p.MainModule.FileName
            if ($path -and ($targets -contains $path)) {
                $matched += $p
                try { [void]$p.CloseMainWindow() } catch {}
            }
        } catch {
            # Process may have already exited or be inaccessible.
        }
    }
    if (-not $matched.Count) { return }
    $deadline = (Get-Date).AddSeconds(3)
    while ((Get-Date) -lt $deadline) {
        $alive = @($matched | Where-Object { -not $_.HasExited })
        if (-not $alive.Count) { return }
        Start-Sleep -Milliseconds 150
    }
    foreach ($p in $matched) {
        try {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
        } catch {}
    }
    Start-Sleep -Milliseconds 250
}

function Assert-FlowLensIdle {
    foreach ($name in $Binaries) {
        $exe = Join-Path $ProgramDir $name
        if (Test-Path -LiteralPath $exe) {
            # SCM may report STOPPED just before the process image is released.
            for ($retry = 0; ; $retry++) {
                try {
                    $handle = [IO.File]::Open($exe, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
                    $handle.Dispose()
                    break
                } catch {
                    if ($retry -ge 20) { throw "Please close FlowLens and try again. File in use: $name" }
                    Start-Sleep -Milliseconds 150
                }
            }
        }
    }
}

function Set-FlowLensShortcut([bool]$Create) {
    if (-not $Create -and -not (Test-Path -LiteralPath $Shortcut)) { return }
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($Shortcut)
    if ((Test-Path -LiteralPath $Shortcut) -and $link.TargetPath -ne $Client) {
        throw "A different desktop shortcut already uses $Shortcut"
    }
    if ($Create) {
        $link.TargetPath = $Client
        $link.WorkingDirectory = $ProgramDir
        $link.Arguments = ''
        $link.Description = 'FlowLens'
        $link.Save()
    } else {
        Remove-Item -LiteralPath $Shortcut
    }
}

function Set-FlowLensRecovery {
    # SCM repeats the last action forever. End with SC_ACTION_NONE to limit
    # automatic restarts to three within one reset period.
    if (-not ('FlowLens.Setup.Recovery' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
namespace FlowLens.Setup {
    public static class Recovery {
        [StructLayout(LayoutKind.Sequential)]
        private struct Settings {
            public uint resetSeconds;
            public IntPtr reboot, command;
            public uint count;
            public IntPtr actions;
        }
        [DllImport("advapi32.dll", SetLastError = true, ExactSpelling = true)]
        private static extern bool ChangeServiceConfig2W(IntPtr service, uint level, ref Settings settings);
        public static void Configure(IntPtr service) {
            // Array of SC_ACTION { type, delay_in_ms }.
            int[] actions = { 1, 5000, 1, 30000, 1, 120000, 0, 0 };
            GCHandle pinned = GCHandle.Alloc(actions, GCHandleType.Pinned);
            try {
                Settings config = new Settings();
                config.resetSeconds = 86400;
                config.count = 4;
                config.actions = pinned.AddrOfPinnedObject();
                if (!ChangeServiceConfig2W(service, 2, ref config))
                    throw new Win32Exception(Marshal.GetLastWin32Error());
            } finally { pinned.Free(); }
        }
    }
}
'@
    }
    $controller = [ServiceProcess.ServiceController]::new('FlowLens')
    try {
        $handle = $controller.ServiceHandle
        try { [FlowLens.Setup.Recovery]::Configure($handle.DangerousGetHandle()) }
        finally { $handle.Dispose() }
    } finally {
        $controller.Dispose()
    }
    Invoke-FlowLensServiceTool @('failureflag','FlowLens','1')
}
