# Builds (release) and runs the consolidated FramDrop app.
# Helper exes (ffmpeg muxer, NVENC test) must sit next to the app .exe.
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$ObsSrc = "$Root\vendor\obs-src"
$Build = "$ObsSrc\build_x64"
$Run = "$Build\rundir\RelWithDebInfo"
$Deps = "$ObsSrc\.deps\obs-deps-2025-08-23-x64\bin"
$Plugins = "$Run\obs-plugins\64bit"                      # libcef.dll for browser source

# FramDrop Pro sign-in secrets (Firebase / Google OAuth), if present. Git-ignored;
# sets the FRAMDROP_* env vars the app reads. See docs/PRO_AUTH_SETUP.md.
$Secrets = "$PSScriptRoot\secrets.local.ps1"
if (Test-Path $Secrets) { . $Secrets }

$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
$env:OBS_INCLUDE_DIR = "$ObsSrc\libobs"
$env:OBS_CONFIG_INCLUDE_DIR = "$Build\config"
$env:OBS_LIB_DIR = "$Build\libobs\RelWithDebInfo"
& "$env:USERPROFILE\.cargo\bin\cargo.exe" build --release -p framdrop-app --bin framdrop
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

Copy-Item "$Run\bin\64bit\obs-ffmpeg-mux.exe" "$Root\target\release\" -Force
Copy-Item "$Run\bin\64bit\obs-nvenc-test.exe" "$Root\target\release\" -Force

# UPI tip-server sidecar (#40): build it and point FramDrop at it so the Tip Overlay
# works in dev (packaged builds ship it as a sibling exe). Sibling-layout default.
$TipServerDir = "$(Split-Path -Parent $Root)\tipfolder\framedrop-server"
if (Test-Path "$TipServerDir\Cargo.toml") {
    & "$env:USERPROFILE\.cargo\bin\cargo.exe" build --release --manifest-path "$TipServerDir\Cargo.toml"
    if ($LASTEXITCODE -ne 0) { throw "tip-server build failed" }
    $env:FRAMDROP_TIP_SERVER = "$TipServerDir\target\release\framedrop-server.exe"
}

$env:Path = "$Run\bin\64bit;$Plugins;$Deps;$env:Path"
$env:FRAMDROP_REC_DIR = $Root
$exe = "$Root\target\release\framdrop.exe"
Push-Location "$Run\bin\64bit"
try { & $exe @args } finally { Pop-Location }
"---- framdrop exit code: $LASTEXITCODE ----"
