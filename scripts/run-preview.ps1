# Builds and runs the M0 preview, writing a composited PNG to the repo root.
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$ObsSrc = "$Root\vendor\obs-src"
$Build = "$ObsSrc\build_x64"
$Run = "$Build\rundir\RelWithDebInfo"
$Deps = "$ObsSrc\.deps\obs-deps-2025-08-23-x64\bin"

$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
$env:OBS_INCLUDE_DIR = "$ObsSrc\libobs"
$env:OBS_CONFIG_INCLUDE_DIR = "$Build\config"
$env:OBS_LIB_DIR = "$Build\libobs\RelWithDebInfo"
& "$env:USERPROFILE\.cargo\bin\cargo.exe" build -p framdrop-app --bin m0-preview
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$env:Path = "$Run\bin\64bit;$Deps;$env:Path"
$exe = "$Root\target\debug\m0-preview.exe"
$out = "$Root\preview.png"
Push-Location "$Run\bin\64bit"
try { & $exe $out } finally { Pop-Location }
"---- m0-preview exit code: $LASTEXITCODE ----"
