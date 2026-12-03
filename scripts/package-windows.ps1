$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "env.ps1")

$ReqLibMpvDir = "E:\AI pro\Projects_requirements\libmpv"
$LibMpvDll = Join-Path $ReqLibMpvDir "libmpv-2.dll"

if (-not (Test-Path $LibMpvDll)) {
    Write-Host "libmpv-2.dll not found in $ReqLibMpvDir. Downloading latest mpv-dev-x86_64 release..."
    New-Item -ItemType Directory -Force -Path $ReqLibMpvDir | Out-Null

    $Headers = @{ "User-Agent" = "Triangle-Packager" }
    $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest" -Headers $Headers
    $Asset = $Release.assets | Where-Object {
        $_.name -match "^mpv-dev-x86_64-\d+.*\.7z$" -and $_.name -notmatch "v3"
    } | Select-Object -First 1

    if (-not $Asset) {
        throw "Could not find a non-v3 mpv-dev-x86_64-*.7z asset in shinchiro/mpv-winbuild-cmake latest release."
    }

    $ArchivePath = Join-Path $ReqLibMpvDir $Asset.name
    if (-not (Test-Path $ArchivePath)) {
        Write-Host "Downloading $($Asset.name) to $ArchivePath..."
        Invoke-WebRequest -Uri $Asset.browser_download_url -OutFile $ArchivePath -Headers $Headers
    }

    $ExtractDir = Join-Path $ReqLibMpvDir "_extract"
    if (Test-Path $ExtractDir) {
        Remove-Item -Recurse -Force $ExtractDir
    }
    New-Item -ItemType Directory -Force -Path $ExtractDir | Out-Null

    Write-Host "Extracting libmpv-2.dll with tar.exe..."
    & tar.exe -xf $ArchivePath -C $ExtractDir
    if ($LASTEXITCODE -ne 0) {
        throw "tar.exe failed extracting $ArchivePath (exit code $LASTEXITCODE)"
    }

    $FoundDll = Get-ChildItem -Path $ExtractDir -Recurse -Filter "libmpv-2.dll" | Select-Object -First 1
    if (-not $FoundDll) {
        throw "libmpv-2.dll was not found inside $($Asset.name)"
    }

    Copy-Item -Path $FoundDll.FullName -Destination $LibMpvDll -Force
    Remove-Item -Recurse -Force $ExtractDir
    Write-Host "Cached libmpv-2.dll at $LibMpvDll"
}

Push-Location $RepoRoot
try {
    Write-Host "Building triangle-desktop (--release)..."
    cargo build --release -p triangle-desktop
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release -p triangle-desktop failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

$ExePath = Join-Path $RepoRoot "target\release\triangle-desktop.exe"
if (-not (Test-Path $ExePath)) {
    throw "Expected binary not found at $ExePath"
}

$DistDir = Join-Path $RepoRoot "dist\Triangle-win64"
if (Test-Path $DistDir) {
    Remove-Item -Recurse -Force $DistDir
}
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

Copy-Item -Path $ExePath -Destination (Join-Path $DistDir "triangle-desktop.exe") -Force
Copy-Item -Path $LibMpvDll -Destination (Join-Path $DistDir "libmpv-2.dll") -Force

$Readme = @"
Triangle — Portable Windows x64 Build
=====================================

1. Run triangle-desktop.exe directly from this folder (no installer required).
2. Keep libmpv-2.dll in the same directory as triangle-desktop.exe for video playback.
3. Settings (device_name, sharing_enabled, max_ram_buffer_mb, shared_file_paths)
   are stored in config.json in this same folder — nothing is written to AppData
   or the Windows Registry.
4. Network & Storage Invariants:
   - LAN-only discovery (mDNS + Local Service Discovery; no public DHT or trackers).
   - RAM-only receiver playback (no streamed media files written to disk).
"@
Set-Content -Path (Join-Path $DistDir "README.txt") -Value $Readme -Encoding UTF8

Write-Host "Portable package assembled at $DistDir"
