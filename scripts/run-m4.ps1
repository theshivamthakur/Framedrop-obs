# Builds and runs the M4 app (scene/source control + preview + recording + go-live).
#
# Helper exes (ffmpeg muxer, NVENC test) are spawned via os_get_executable_path()
# so they must sit next to the app .exe; we copy them into target\debug.
# Recordings go to the repo root. Pass-through args supported, e.g.:
#   scripts\run-m4.ps1 --stream rtmp://a.rtmp.youtube.com/live2 YOURKEY 15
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
& "$env:USERPROFILE\.cargo\bin\cargo.exe" build -p framdrop-app --bin m4
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

Copy-Item "$Run\bin\64bit\obs-ffmpeg-mux.exe" "$Root\target\debug\" -Force
Copy-Item "$Run\bin\64bit\obs-nvenc-test.exe" "$Root\target\debug\" -Force

$env:Path = "$Run\bin\64bit;$Deps;$env:Path"
$env:FRAMDROP_REC_DIR = $Root
$exe = "$Root\target\debug\m4.exe"
Push-Location "$Run\bin\64bit"
try { & $exe @args } finally { Pop-Location }
"---- m4 exit code: $LASTEXITCODE ----"
