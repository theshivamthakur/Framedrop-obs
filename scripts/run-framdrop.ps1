# Builds (release) and runs the consolidated FramDrop app.
# Helper exes (ffmpeg muxer, NVENC test) must sit next to the app .exe.
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$ObsSrc = "$Root\vendor\obs-src"
$Build = "$ObsSrc\build_x64"
$Run = "$Build\rundir\RelWithDebInfo"
$Deps = "$ObsSrc\.deps\obs-deps-2025-08-23-x64\bin"
$Plugins = "$Run\obs-plugins\64bit"                      # libcef.dll for browser source

$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
$env:OBS_INCLUDE_DIR = "$ObsSrc\libobs"
$env:OBS_CONFIG_INCLUDE_DIR = "$Build\config"
$env:OBS_LIB_DIR = "$Build\libobs\RelWithDebInfo"
& "$env:USERPROFILE\.cargo\bin\cargo.exe" build --release -p framdrop-app --bin framdrop
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

Copy-Item "$Run\bin\64bit\obs-ffmpeg-mux.exe" "$Root\target\release\" -Force
Copy-Item "$Run\bin\64bit\obs-nvenc-test.exe" "$Root\target\release\" -Force

$env:Path = "$Run\bin\64bit;$Plugins;$Deps;$env:Path"
$env:FRAMDROP_REC_DIR = $Root
$exe = "$Root\target\release\framdrop.exe"
Push-Location "$Run\bin\64bit"
try { & $exe @args } finally { Pop-Location }
"---- framdrop exit code: $LASTEXITCODE ----"
