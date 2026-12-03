# Triangle toolchain environment setup (strictly inside E:\AI pro\Projects_requirements)
$ErrorActionPreference = "Stop"

$ReqRoot = "E:\AI pro\Projects_requirements"
$env:RUSTUP_HOME = Join-Path $ReqRoot "rustup"
$env:CARGO_HOME = Join-Path $ReqRoot "cargo"
$env:AWS_LC_SYS_PREBUILT_NASM = "1"

$PrependPaths = @(
    (Join-Path $env:CARGO_HOME "bin"),
    (Join-Path $ReqRoot "llvm-mingw\bin"),
    (Join-Path $ReqRoot "android-sdk\cmake\3.31.6\bin")
)

$CurrentParts = $env:PATH -split ';' | Where-Object { $_ -ne "" }
$Filtered = $CurrentParts | Where-Object { $PrependPaths -notcontains $_ }
$env:PATH = ($PrependPaths + $Filtered) -join ';'
