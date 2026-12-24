#Requires -Version 5.1
# Run as a standard user. Only a fresh scratch file receives an ACL.
[CmdletBinding()]
param()
. (Join-Path $PSScriptRoot 'Common.ps1')

foreach ($launcher in @('Install.bat','Uninstall.bat')) {
    $bytes = [IO.File]::ReadAllBytes((Join-Path $PSScriptRoot $launcher))
    if ($bytes.Where({ $_ -gt 127 }, 'First').Count) { throw "$launcher must be ASCII." }
}
$promptBytes = [IO.File]::ReadAllBytes((Join-Path $PSScriptRoot 'Prompt.ps1'))
if ([BitConverter]::ToString($promptBytes, 0, 3) -ne 'EF-BB-BF') { throw 'Prompt.ps1 needs a UTF-8 BOM.' }

$rules = '(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)'
$expected = [Security.AccessControl.FileSecurity]::new()
$expected.SetSecurityDescriptorSddlForm("O:BAD:P$rules")
function Assert-SetupComparison([string]$Descriptor, [bool]$Match) {
    $actual = [Security.AccessControl.FileSecurity]::new()
    $actual.SetSecurityDescriptorSddlForm($Descriptor)
    if ((Test-FlowLensProtectedAcl $actual $expected) -ne $Match) {
        throw "Unexpected ACL result for $Descriptor"
    }
}
Assert-SetupComparison "O:BAD:P$rules" $true
Assert-SetupComparison "O:BAD:PAI$rules" $true
Assert-SetupComparison "O:BAD:AI$rules" $false
Assert-SetupComparison "O:BAD:PAI$rules(A;;FA;;;WD)" $false
Assert-SetupComparison ("O:BAD:PAI$rules".Replace('0x1200a9','FA')) $false
Assert-SetupComparison ("O:BAD:PAI$rules".Replace(';;;BU',';;;WD')) $false
Assert-SetupComparison ("O:BAD:PAI$rules".Replace('(A;;FA;;;SY)','(D;;FA;;;SY)')) $false
Assert-SetupComparison ("O:BAD:PAI$rules".Replace('(A;;FA;;;SY)','(A;ID;FA;;;SY)')) $false

# Exercise an NTFS round trip on a disposable file while retaining user access.
$scratch = [IO.Path]::GetTempFileName()
try {
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $sections = [Security.AccessControl.AccessControlSections]::Owner -bor [Security.AccessControl.AccessControlSections]::Access
    $desired = [Security.AccessControl.FileSecurity]::new()
    $desired.SetSecurityDescriptorSddlForm("O:$($sid)D:P$rules(A;;FA;;;$sid)", $sections)
    Set-Acl -LiteralPath $scratch -AclObject $desired
    $actual = Get-Acl -LiteralPath $scratch
    if ($actual.GetOwner([Security.Principal.SecurityIdentifier]).Value -ne $sid -or
        -not (Test-FlowLensProtectedAcl $actual $desired)) {
        throw 'Protected file ACL round trip failed.'
    }
} finally {
    Remove-Item -LiteralPath $scratch
}
Write-Output "PASS PowerShell $($PSVersionTable.PSVersion) launcher encodings, ACL comparison and file round trip."
