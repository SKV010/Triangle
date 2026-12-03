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

# 1. Ensure both 32-bit and 64-bit ARM Android targets are installed inside RUSTUP_HOME
$RequiredTargets = @("aarch64-linux-android", "armv7-linux-androideabi")
$InstalledTargets = & rustup target list --installed
if ($LASTEXITCODE -ne 0) {
    throw "rustup target list --installed failed with exit code $LASTEXITCODE"
}
foreach ($Target in $RequiredTargets) {
    if ($InstalledTargets -notcontains $Target) {
        Write-Host "Installing Rust target $Target inside $env:RUSTUP_HOME..."
        & rustup target add $Target
        if ($LASTEXITCODE -ne 0) {
            throw "rustup target add $Target failed with exit code $LASTEXITCODE"
        }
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

# 4. Configure Java, Gradle, Android SDK, and NDK LLVM cross-compile environment
New-Item -ItemType Directory -Force -Path $GradleUserHome | Out-Null
$env:JAVA_HOME = $JdkDir
$env:GRADLE_USER_HOME = $GradleUserHome
$env:ANDROID_HOME = $AndroidSdk
$env:ANDROID_SDK_ROOT = $AndroidSdk
$env:ANDROID_NDK_HOME = $AndroidNdk
$env:ANDROID_NDK_ROOT = $AndroidNdk

$JavaBin = Join-Path $JdkDir "bin"
$GradleBin = Join-Path $GradleHome "bin"
$env:PATH = "$JavaBin;$GradleBin;$env:PATH"

$NdkBin = Join-Path $AndroidNdk "toolchains\llvm\prebuilt\windows-x86_64\bin"
$LlvmAr = Join-Path $NdkBin "llvm-ar.exe"
$LlvmStrip = Join-Path $NdkBin "llvm-strip.exe"

$Arm64Clang = Join-Path $NdkBin "aarch64-linux-android24-clang.cmd"
$Arm64Clangxx = Join-Path $NdkBin "aarch64-linux-android24-clang++.cmd"
$Arm32Clang = Join-Path $NdkBin "armv7a-linux-androideabi24-clang.cmd"
$Arm32Clangxx = Join-Path $NdkBin "armv7a-linux-androideabi24-clang++.cmd"

foreach ($Tool in @($LlvmAr, $LlvmStrip, $Arm64Clang, $Arm64Clangxx, $Arm32Clang, $Arm32Clangxx)) {
    if (-not (Test-Path $Tool)) {
        throw "Required NDK tool not found at $Tool"
    }
}

$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $Arm64Clang
$env:CC_aarch64_linux_android = $Arm64Clang
$env:CXX_aarch64_linux_android = $Arm64Clangxx
$env:AR_aarch64_linux_android = $LlvmAr

$env:CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER = $Arm32Clang
$env:CC_armv7_linux_androideabi = $Arm32Clang
$env:CXX_armv7_linux_androideabi = $Arm32Clangxx
$env:AR_armv7_linux_androideabi = $LlvmAr

# 5. Cross-compile triangle-ffi for arm64-v8a and armeabi-v7a, then copy + strip into jniLibs
$TargetMap = @(
    @{ Rust = "aarch64-linux-android"; Abi = "arm64-v8a" },
    @{ Rust = "armv7-linux-androideabi"; Abi = "armeabi-v7a" }
)

Push-Location $RepoRoot
try {
    foreach ($Entry in $TargetMap) {
        $RustTarget = $Entry.Rust
        $AndroidAbi = $Entry.Abi
        Write-Host "Building triangle-ffi (--release --target $RustTarget)..."
        & cargo build --release --target $RustTarget -p triangle-ffi
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build for $RustTarget failed with exit code $LASTEXITCODE"
        }

        $BuiltSo = Join-Path $RepoRoot "target\$RustTarget\release\libtriangle_ffi.so"
        if (-not (Test-Path $BuiltSo)) {
            throw "Expected shared library not found at $BuiltSo"
        }

        $JniLibsDir = Join-Path $RepoRoot "triangle-tv\app\src\main\jniLibs\$AndroidAbi"
        New-Item -ItemType Directory -Force -Path $JniLibsDir | Out-Null
        $DestSo = Join-Path $JniLibsDir "libtriangle_ffi.so"
        Copy-Item -Path $BuiltSo -Destination $DestSo -Force
        & $LlvmStrip --strip-unneeded $DestSo
        if ($LASTEXITCODE -ne 0) {
            throw "llvm-strip failed on $DestSo with exit code $LASTEXITCODE"
        }
        $SoSizeMb = [Math]::Round((Get-Item $DestSo).Length / 1MB, 2)
        Write-Host "Packaged stripped libtriangle_ffi.so ($SoSizeMb MB) into $JniLibsDir"
    }
} finally {
    Pop-Location
}

# 6. Build TV APK with Gradle
$TvDir = Join-Path $RepoRoot "triangle-tv"
Push-Location $TvDir
try {
    Write-Host "Running gradle --no-daemon assembleDebug in triangle-tv..."
    & $GradleBat --no-daemon assembleDebug
    if ($LASTEXITCODE -ne 0) {
        throw "Gradle assembleDebug failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

$BuiltApk = Join-Path $TvDir "app\build\outputs\apk\debug\app-debug.apk"
if (-not (Test-Path $BuiltApk)) {
    throw "Expected APK not found at $BuiltApk"
}

$DistTvDir = Join-Path $RepoRoot "dist\Triangle-tv"
New-Item -ItemType Directory -Force -Path $DistTvDir | Out-Null
$DistApk = Join-Path $DistTvDir "triangle-tv.apk"
Copy-Item -Path $BuiltApk -Destination $DistApk -Force

$ApkInfo = Get-Item $DistApk
$SizeMb = [Math]::Round($ApkInfo.Length / 1MB, 2)
Write-Host "Triangle TV APK assembled at $DistApk ($SizeMb MB / $($ApkInfo.Length) bytes)"
