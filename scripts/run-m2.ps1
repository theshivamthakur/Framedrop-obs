# Builds and runs the M2 app (scene & source control + live preview).
# Add `--snapshot <path>` to capture a frame and auto-quit (verification).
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
& "$env:USERPROFILE\.cargo\bin\cargo.exe" build -p framdrop-app --bin m2
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$env:Path = "$Run\bin\64bit;$Deps;$env:Path"
$exe = "$Root\target\debug\m2.exe"
Push-Location "$Run\bin\64bit"
try { & $exe @args } finally { Pop-Location }
"---- m2 exit code: $LASTEXITCODE ----"
