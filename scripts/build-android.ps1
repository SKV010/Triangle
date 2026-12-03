$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "env.ps1")

$ReqRoot = "E:\AI pro\Projects_requirements"
$JdkDir = Join-Path $ReqRoot "jdk"
$JavaExe = Join-Path $JdkDir "bin\java.exe"
$GradleDistRoot = Join-Path $ReqRoot "gradle-dist"
$GradleHome = Join-Path $GradleDistRoot "gradle-8.10.2"
$GradleBat = Join-Path $GradleHome "bin\gradle.bat"
$GradleUserHome = Join-Path $ReqRoot "gradle"
$AndroidSdk = Join-Path $ReqRoot "android-sdk"
$AndroidNdk = Join-Path $AndroidSdk "ndk\28.2.13676358"

# 1. Ensure Rust aarch64-linux-android target is installed
$InstalledTargets = & rustup target list --installed
if ($LASTEXITCODE -ne 0) {
    throw "rustup target list --installed failed with exit code $LASTEXITCODE"
}
if ($InstalledTargets -notcontains "aarch64-linux-android") {
    Write-Host "Installing Rust target aarch64-linux-android..."
    & rustup target add aarch64-linux-android
    if ($LASTEXITCODE -ne 0) {
        throw "rustup target add aarch64-linux-android failed with exit code $LASTEXITCODE"
    }
}

# 2. Ensure portable JDK 17 is present in E:\AI pro\Projects_requirements\jdk
if (-not (Test-Path $JavaExe)) {
    Write-Host "Portable JDK 17 not found at $JdkDir. Downloading Eclipse Temurin JDK 17..."
    $JdkZip = Join-Path $ReqRoot "jdk-17-windows-x64.zip"
    $JdkExtract = Join-Path $ReqRoot "_jdk_extract"
    if (Test-Path $JdkExtract) { Remove-Item -Recurse -Force $JdkExtract }

    if (-not (Test-Path $JdkZip)) {
        $AdoptiumUrl = "https://api.adoptium.net/v3/binary/latest/17/ga/windows/x64/jdk/hotspot/normal/eclipse?project=jdk"
        Invoke-WebRequest -Uri $AdoptiumUrl -OutFile $JdkZip -Headers @{ "User-Agent" = "Triangle-Builder" }
    }

    New-Item -ItemType Directory -Force -Path $JdkExtract | Out-Null
    & tar.exe -xf $JdkZip -C $JdkExtract
    if ($LASTEXITCODE -ne 0) {
        throw "tar.exe failed extracting $JdkZip (exit code $LASTEXITCODE)"
    }

    $InnerJdk = Get-ChildItem -Path $JdkExtract -Directory | Select-Object -First 1
    if (-not $InnerJdk) {
        throw "No JDK directory found inside $JdkZip"
    }
    if (Test-Path $JdkDir) { Remove-Item -Recurse -Force $JdkDir }
    Move-Item -Path $InnerJdk.FullName -Destination $JdkDir
    Remove-Item -Recurse -Force $JdkExtract
    Remove-Item -Force $JdkZip -ErrorAction SilentlyContinue
    Write-Host "Installed portable JDK 17 at $JdkDir"
}

# 3. Ensure Gradle 8.10.2 is present in E:\AI pro\Projects_requirements\gradle-dist
if (-not (Test-Path $GradleBat)) {
    Write-Host "Gradle 8.10.2 not found at $GradleHome. Downloading..."
    New-Item -ItemType Directory -Force -Path $GradleDistRoot | Out-Null
    $GradleZip = Join-Path $GradleDistRoot "gradle-8.10.2-bin.zip"
    if (-not (Test-Path $GradleZip)) {
        $GradleUrl = "https://services.gradle.org/distributions/gradle-8.10.2-bin.zip"
        Invoke-WebRequest -Uri $GradleUrl -OutFile $GradleZip -Headers @{ "User-Agent" = "Triangle-Builder" }
    }

    & tar.exe -xf $GradleZip -C $GradleDistRoot
    if ($LASTEXITCODE -ne 0) {
        throw "tar.exe failed extracting $GradleZip (exit code $LASTEXITCODE)"
    }
    Remove-Item -Force $GradleZip -ErrorAction SilentlyContinue
    if (-not (Test-Path $GradleBat)) {
        throw "Gradle binary missing after extraction at $GradleBat"
    }
    Write-Host "Installed Gradle 8.10.2 at $GradleHome"
}

# 4. Configure Android, Java, Gradle, and NDK cross-compile environment
New-Item -ItemType Directory -Force -Path $GradleUserHome | Out-Null
$env:JAVA_HOME = $JdkDir
$env:GRADLE_USER_HOME = $GradleUserHome
$env:ANDROID_HOME = $AndroidSdk
$env:ANDROID_SDK_ROOT = $AndroidSdk
$env:ANDROID_NDK_HOME = $AndroidNdk

$JavaBin = Join-Path $JdkDir "bin"
$GradleBin = Join-Path $GradleHome "bin"
$env:PATH = "$JavaBin;$GradleBin;$env:PATH"

$NdkBin = Join-Path $AndroidNdk "toolchains\llvm\prebuilt\windows-x86_64\bin"
$ClangCmd = Join-Path $NdkBin "aarch64-linux-android24-clang.cmd"
$ClangxxCmd = Join-Path $NdkBin "aarch64-linux-android24-clang++.cmd"
$LlvmAr = Join-Path $NdkBin "llvm-ar.exe"

if (-not (Test-Path $ClangCmd)) {
    throw "NDK clang wrapper not found at $ClangCmd"
}

$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $ClangCmd
$env:CC_aarch64_linux_android = $ClangCmd
$env:CXX_aarch64_linux_android = $ClangxxCmd
$env:AR_aarch64_linux_android = $LlvmAr

# 5. Cross-compile triangle-ffi for aarch64-linux-android
Push-Location $RepoRoot
try {
    Write-Host "Building triangle-ffi (--release --target aarch64-linux-android)..."
    cargo build --release --target aarch64-linux-android -p triangle-ffi
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build for aarch64-linux-android failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

$BuiltSo = Join-Path $RepoRoot "target\aarch64-linux-android\release\libtriangle_ffi.so"
if (-not (Test-Path $BuiltSo)) {
    throw "Expected shared library not found at $BuiltSo"
}

$JniLibsDir = Join-Path $RepoRoot "triangle-android\app\src\main\jniLibs\arm64-v8a"
New-Item -ItemType Directory -Force -Path $JniLibsDir | Out-Null
Copy-Item -Path $BuiltSo -Destination (Join-Path $JniLibsDir "libtriangle_ffi.so") -Force
Write-Host "Copied libtriangle_ffi.so to $JniLibsDir"

# 6. Build Android APK with Gradle
$AndroidDir = Join-Path $RepoRoot "triangle-android"
Push-Location $AndroidDir
try {
    Write-Host "Running gradle --no-daemon assembleDebug..."
    & $GradleBat --no-daemon assembleDebug
    if ($LASTEXITCODE -ne 0) {
        throw "Gradle assembleDebug failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

$BuiltApk = Join-Path $AndroidDir "app\build\outputs\apk\debug\app-debug.apk"
if (-not (Test-Path $BuiltApk)) {
    throw "Expected APK not found at $BuiltApk"
}

$DistAndroidDir = Join-Path $RepoRoot "dist\Triangle-android"
New-Item -ItemType Directory -Force -Path $DistAndroidDir | Out-Null
$DistApk = Join-Path $DistAndroidDir "triangle-android.apk"
Copy-Item -Path $BuiltApk -Destination $DistApk -Force

$ApkInfo = Get-Item $DistApk
$SizeMb = [Math]::Round($ApkInfo.Length / 1MB, 2)
Write-Host "Android APK assembled at $DistApk ($SizeMb MB / $($ApkInfo.Length) bytes)"
