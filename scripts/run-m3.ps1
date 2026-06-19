# Builds and runs the M3 app (scene/source control + live preview + recording).
#
# The ffmpeg muxer and NVENC test helpers are spawned via
# os_get_executable_path(), i.e. they must sit NEXT TO the app .exe — so we copy
# them into target\debug before launching.
#
# Recordings are written to the repo root (FRAMDROP_REC_DIR).
# Pass-through args, e.g.:  scripts\run-m3.ps1 --record out.mp4 5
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
& "$env:USERPROFILE\.cargo\bin\cargo.exe" build -p framdrop-app --bin m3
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

# Helpers must live beside the app exe.
Copy-Item "$Run\bin\64bit\obs-ffmpeg-mux.exe" "$Root\target\debug\" -Force
Copy-Item "$Run\bin\64bit\obs-nvenc-test.exe" "$Root\target\debug\" -Force

$env:Path = "$Run\bin\64bit;$Deps;$env:Path"
$env:FRAMDROP_REC_DIR = $Root
$exe = "$Root\target\debug\m3.exe"
Push-Location "$Run\bin\64bit"
try { & $exe @args } finally { Pop-Location }
"---- m3 exit code: $LASTEXITCODE ----"
