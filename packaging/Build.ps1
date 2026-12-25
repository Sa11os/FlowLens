#Requires -Version 5.1
[CmdletBinding()]
param()
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $root
try {
    & cargo build --locked --release
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
    $target = (cargo metadata --offline --locked --no-deps --format-version 1 | ConvertFrom-Json).target_directory
    $exe = Join-Path $target 'release\flowlens.exe'
    $out = Join-Path $root 'target\FlowLens-win-x64'
    $zip = Join-Path $root 'target\FlowLens-win-x64.zip'
    [void][IO.Directory]::CreateDirectory($out)
    if ((Get-Item -LiteralPath $out -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Use a real package directory.' }
    $files = @($exe)
    foreach ($name in @('Install.bat','Uninstall.bat','Prompt.ps1','Common.ps1','Install.ps1','Uninstall.ps1','Usage.md')) {
        $files += (Join-Path $PSScriptRoot $name)
    }
    $members = @()
    foreach ($file in $files) {
        $dest = Join-Path $out ([IO.Path]::GetFileName($file))
        if ((Test-Path -LiteralPath $dest) -and ((Get-Item -LiteralPath $dest -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Unexpected link at $dest" }
        Copy-Item -LiteralPath $file -Destination $dest -Force
        $members += $dest
    }
    Compress-Archive -LiteralPath $members -DestinationPath $zip -Force -CompressionLevel Optimal
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive=[IO.Compression.ZipFile]::OpenRead($zip)
    try {
        if ($archive.Entries.Count -ne $members.Count) {throw 'Unexpected file count.'}
        foreach ($path in $members) {
            $entry=$archive.GetEntry([IO.Path]::GetFileName($path))
            $stream=$entry.Open()
            try {
                $expected=(Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash
                if ((Get-FileHash -Algorithm SHA256 -InputStream $stream).Hash -ne $expected) { throw "Verification failed for $path" }
            } finally { $stream.Dispose() }
        }
    } finally { $archive.Dispose() }
    Write-Host "Verified $($members.Count) files in $zip"
    Get-FileHash -Algorithm SHA256 -LiteralPath $zip | Format-List

    $isccCandidates = @(
        (Get-Command iscc -ErrorAction SilentlyContinue | ForEach-Object { $_.Source }),
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
        'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
        'C:\Program Files\Inno Setup 6\ISCC.exe'
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) }
    $iscc = $isccCandidates | Select-Object -First 1
    $iss = Join-Path $PSScriptRoot 'FlowLens.iss'
    if ($iscc -and (Test-Path -LiteralPath $iss -PathType Leaf)) {
        $version = ((cargo metadata --offline --locked --no-deps --format-version 1 | ConvertFrom-Json).packages | Where-Object { $_.name -eq 'flowlens' } | Select-Object -First 1).version
        & $iscc "/DAppVersion=$version" $iss
        if ($LASTEXITCODE -ne 0) { throw 'Inno Setup installer build failed.' }
        $setupExe = Join-Path $root ("target\FlowLens-Setup-$version-x64.exe")
        if (-not (Test-Path -LiteralPath $setupExe -PathType Leaf)) { throw "Expected installer not found: $setupExe" }
        Write-Host "Built installer: $setupExe"
        Get-FileHash -Algorithm SHA256 -LiteralPath $setupExe | Format-List
    } else {
        Write-Warning 'Inno Setup (ISCC.exe) not found; skipped .exe installer build.'
    }
} finally {Pop-Location}
