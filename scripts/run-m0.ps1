# Runs the M0 spike against the locally-built libobs.
# Builds first (with the bindgen env vars), then runs with the OBS runtime +
# its dependency DLLs on PATH. libobs auto-discovers plugins/data relative to
# obs.dll, so no module/data env vars are needed.
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$ObsSrc = "$Root\vendor\obs-src"
$Build = "$ObsSrc\build_x64"
$Run = "$Build\rundir\RelWithDebInfo"
$Deps = "$ObsSrc\.deps\obs-deps-2025-08-23-x64\bin"

# --- build (bindgen needs these) ---
$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
$env:OBS_INCLUDE_DIR = "$ObsSrc\libobs"
$env:OBS_CONFIG_INCLUDE_DIR = "$Build\config"
$env:OBS_LIB_DIR = "$Build\libobs\RelWithDebInfo"
& "$env:USERPROFILE\.cargo\bin\cargo.exe" build -p framdrop-app
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

# --- run ---
# PATH: Windows DLL search needs obs.dll + its dependency DLLs.
# CWD : libobs resolves its data dir (effects/shaders) relative to the working
#       directory (../../data/libobs), so we launch from bin/64bit. Module paths
#       resolve relative to obs.dll, so no explicit obs_add_*_path calls are needed.
$env:Path = "$Run\bin\64bit;$Deps;$env:Path"
$exe = "$Root\target\debug\m0-spike.exe"
Push-Location "$Run\bin\64bit"
try { & $exe } finally { Pop-Location }
"---- m0-spike exit code: $LASTEXITCODE ----"
