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
    $meta = cargo metadata --offline --locked --no-deps --format-version 1 | ConvertFrom-Json
    $target = $meta.target_directory
    $version = ($meta.packages | Where-Object { $_.name -eq 'flowlens' } | Select-Object -First 1).version
    if (-not $version) { throw 'Could not determine FlowLens package version.' }

    $exe = Join-Path $target 'release\flowlens.exe'
    $releaseDir = Join-Path $root ("dist\releases\v$version")
    $latestDir = Join-Path $root 'dist\latest'
    $zip = Join-Path $releaseDir ("FlowLens-$version-win-x64.zip")
    $stage = Join-Path ([IO.Path]::GetTempPath()) ("FlowLens-stage-" + [guid]::NewGuid().ToString('N'))

    [void][IO.Directory]::CreateDirectory($releaseDir)
    [void][IO.Directory]::CreateDirectory($latestDir)
    [void][IO.Directory]::CreateDirectory($stage)
    try {
        $files = @($exe)
        foreach ($name in @('Install.bat','Uninstall.bat','Prompt.ps1','Common.ps1','Install.ps1','Uninstall.ps1','Usage.md')) {
            $files += (Join-Path $PSScriptRoot $name)
        }
        $members = @()
        foreach ($file in $files) {
            $dest = Join-Path $stage ([IO.Path]::GetFileName($file))
            Copy-Item -LiteralPath $file -Destination $dest -Force
            $members += $dest
        }
        Compress-Archive -LiteralPath $members -DestinationPath $zip -Force -CompressionLevel Optimal
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $archive=[IO.Compression.ZipFile]::OpenRead($zip)
        try {
            if ($archive.Entries.Count -ne $members.Count) { throw 'Unexpected file count.' }
            foreach ($path in $members) {
                $entry=$archive.GetEntry([IO.Path]::GetFileName($path))
                $stream=$entry.Open()
                try {
                    $expected=(Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash
                    if ((Get-FileHash -Algorithm SHA256 -InputStream $stream).Hash -ne $expected) { throw "Verification failed for $path" }
                } finally { $stream.Dispose() }
            }
        } finally { $archive.Dispose() }
    } finally {
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
    }

    $artifacts = @($zip)
    $isccCandidates = @(
        (Get-Command iscc -ErrorAction SilentlyContinue | ForEach-Object { $_.Source }),
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
        'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
        'C:\Program Files\Inno Setup 6\ISCC.exe'
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) }
    $iscc = $isccCandidates | Select-Object -First 1
    $iss = Join-Path $PSScriptRoot 'FlowLens.iss'
    $setupExe = Join-Path $releaseDir ("FlowLens-Setup-$version-x64.exe")
    if ($iscc -and (Test-Path -LiteralPath $iss -PathType Leaf)) {
        & $iscc "/DAppVersion=$version" "/O$releaseDir" $iss
        if ($LASTEXITCODE -ne 0) { throw 'Inno Setup installer build failed.' }
        if (-not (Test-Path -LiteralPath $setupExe -PathType Leaf)) { throw "Expected installer not found: $setupExe" }
        $artifacts = @($setupExe, $zip)
    } else {
        Write-Warning 'Inno Setup (ISCC.exe) not found; skipped .exe installer build.'
    }

    # Write per-release SHA256SUMS.txt
    $sums = foreach ($art in $artifacts) {
        $h = (Get-FileHash -Algorithm SHA256 -LiteralPath $art).Hash
        "$h  $([IO.Path]::GetFileName($art))"
    }
    [IO.File]::WriteAllLines((Join-Path $releaseDir 'SHA256SUMS.txt'), [string[]]$sums, [Text.UTF8Encoding]::new($false))

    # Keep dist\latest\ strictly containing only the current version's installer + checksum
    Get-ChildItem -LiteralPath $latestDir -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force
    if (Test-Path -LiteralPath $setupExe -PathType Leaf) {
        $latestExe = Join-Path $latestDir ([IO.Path]::GetFileName($setupExe))
        Copy-Item -LiteralPath $setupExe -Destination $latestExe -Force
        $latestSum = "$((Get-FileHash -Algorithm SHA256 -LiteralPath $latestExe).Hash)  $([IO.Path]::GetFileName($latestExe))"
        [IO.File]::WriteAllLines((Join-Path $latestDir 'SHA256SUMS.txt'), [string[]]@($latestSum), [Text.UTF8Encoding]::new($false))
    }

    Write-Host "Release v$version ready in $releaseDir"
    foreach ($line in $sums) { Write-Host "  $line" }
    if (Test-Path -LiteralPath $setupExe -PathType Leaf) {
        Write-Host "Latest installer: $(Join-Path $latestDir ([IO.Path]::GetFileName($setupExe)))"
    }
} finally { Pop-Location }
