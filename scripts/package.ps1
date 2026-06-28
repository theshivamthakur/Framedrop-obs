# Assembles a self-contained FramDrop distribution from the OBS rundir + the
# release build, then (optionally) zips it as a portable build and/or compiles a
# Windows installer with Inno Setup.
#
#   scripts\package.ps1            # stage + portable zip
#   scripts\package.ps1 -Installer # also compile installer\framdrop.iss (needs Inno Setup 6)
#   scripts\package.ps1 -NoZip      # stage only
#
# The staged layout mirrors OBS's portable layout so libobs resolves plugins/data
# by the standard "../../obs-plugins/64bit" + "../../data" relative paths:
#
#   dist\FramDrop\
#     bin\64bit\        framdrop.exe, obs.dll + core dlls, helper exes, dep dlls
#     obs-plugins\64bit\ plugin dlls + CEF runtime
#     data\             libobs + per-plugin data
#
# Debug symbols (*.pdb) and stray test recordings are excluded. CEF (obs-browser,
# the bulk of the size) is included because Browser is a supported source; pass
# -NoBrowser to drop it if you ship without browser sources.
[CmdletBinding()]
param(
    [switch]$Installer,
    [switch]$NoZip,
    [switch]$NoBrowser,
    [switch]$SkipBuild,
    # The UPI tip-server companion crate (#40). Bundled as framedrop-server.exe next
    # to framdrop.exe so FramDrop can launch it as a sidecar. Defaults to the sibling
    # layout (…\Documents\tipfolder\framedrop-server); override if yours differs.
    [string]$TipServerDir = "$(Split-Path -Parent (Split-Path -Parent $PSScriptRoot))\tipfolder\framedrop-server"
)
$ErrorActionPreference = "Stop"

$Root   = Split-Path -Parent $PSScriptRoot
$ObsSrc = "$Root\vendor\obs-src"
$Build  = "$ObsSrc\build_x64"
$Run    = "$Build\rundir\RelWithDebInfo"
$Deps   = "$ObsSrc\.deps\obs-deps-2025-08-23-x64\bin"
$Dist   = "$Root\dist"
$Stage  = "$Dist\FramDrop"

# 1. Build the release binary (reuses the same env as run-framdrop.ps1).
if (-not $SkipBuild) {
    $env:LIBCLANG_PATH        = "C:\Program Files\LLVM\bin"
    $env:OBS_INCLUDE_DIR      = "$ObsSrc\libobs"
    $env:OBS_CONFIG_INCLUDE_DIR = "$Build\config"
    $env:OBS_LIB_DIR          = "$Build\libobs\RelWithDebInfo"
    & "$env:USERPROFILE\.cargo\bin\cargo.exe" build --release -p framdrop-app --bin framdrop
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}
$Exe = "$Root\target\release\framdrop.exe"
if (-not (Test-Path $Exe)) { throw "framdrop.exe not found at $Exe (build first)" }

# 2. Fresh staging tree.
if (Test-Path $Stage) { Remove-Item $Stage -Recurse -Force }
New-Item -ItemType Directory -Force -Path "$Stage\bin\64bit" | Out-Null

# 3. Copy the OBS runtime (bin, obs-plugins, data) excluding debug symbols.
# /XD obs-browser: skip the CEF runtime *profile* dir (cache, cookies, GPUCache,
# logs, Local Storage) that the browser source writes into bin\64bit at run time.
# It's stale dev-session state - CEF recreates it on first launch - so shipping it
# only bloats the build and leaks dev cookies. The actual browser binaries
# (libcef.dll, obs-browser*.dll/.exe) live in obs-plugins\64bit and are untouched.
Write-Host "Copying OBS runtime..."
robocopy "$Run\bin\64bit"        "$Stage\bin\64bit"        /E /XF *.pdb *.mp4 *.flv *.mkv /XD "$Run\bin\64bit\obs-browser" /NFL /NDL /NJH /NJS /NP | Out-Null
robocopy "$Run\obs-plugins\64bit" "$Stage\obs-plugins\64bit" /E /XF *.pdb /NFL /NDL /NJH /NJS /NP | Out-Null
robocopy "$Run\data"             "$Stage\data"             /E /XF *.pdb /NFL /NDL /NJH /NJS /NP | Out-Null
# robocopy exit codes 0-7 are success (1 = files copied); 8+ is an error. Reset so
# the success codes don't surface as a nonzero script exit.
if ($LASTEXITCODE -ge 8) { throw "robocopy failed ($LASTEXITCODE)" }
$global:LASTEXITCODE = 0

# 4. Dependency DLLs (ffmpeg / x264 / curl / srt / ...). Placed next to obs.dll so
#    the plugins that link them resolve via the executable-directory search.
Write-Host "Copying dependency DLLs..."
Copy-Item "$Deps\*.dll" "$Stage\bin\64bit\" -Force

# 5. The app + helper exes (muxer + NVENC capability test) sit beside obs.dll.
Copy-Item $Exe "$Stage\bin\64bit\framdrop.exe" -Force
Copy-Item "$Run\bin\64bit\obs-ffmpeg-mux.exe"  "$Stage\bin\64bit\" -Force
Copy-Item "$Run\bin\64bit\obs-nvenc-test.exe"  "$Stage\bin\64bit\" -Force

# 5b. The UPI tip-server sidecar (#40). Built from its own crate and dropped next to
#     framdrop.exe (FramDrop resolves it as a sibling of its own exe). Optional: warn
#     and continue if the crate isn't present so the rest of the build still packages.
if (Test-Path "$TipServerDir\Cargo.toml") {
    if (-not $SkipBuild) {
        Write-Host "Building tip server ($TipServerDir)..."
        & "$env:USERPROFILE\.cargo\bin\cargo.exe" build --release --manifest-path "$TipServerDir\Cargo.toml"
        if ($LASTEXITCODE -ne 0) { throw "tip-server build failed" }
    }
    $TipExe = "$TipServerDir\target\release\framedrop-server.exe"
    if (Test-Path $TipExe) {
        Copy-Item $TipExe "$Stage\bin\64bit\framedrop-server.exe" -Force
        Write-Host "Bundled tip server -> bin\64bit\framedrop-server.exe"
    } else {
        Write-Warning "framedrop-server.exe not found at $TipExe; tip overlay will be unavailable in this build."
    }
} else {
    Write-Warning "Tip-server crate not found at $TipServerDir; skipping (pass -TipServerDir to set it). Tip overlay will be unavailable."
}

# 6. Optionally drop the CEF / browser-source runtime to slim the build.
if ($NoBrowser) {
    Write-Host "Dropping browser-source (CEF) runtime..."
    Get-ChildItem "$Stage\obs-plugins\64bit" -Filter "obs-browser*" | Remove-Item -Recurse -Force
    foreach ($f in @("libcef.dll","chrome_elf.dll","libEGL.dll","libGLESv2.dll",
                     "resources.pak","v8_context_snapshot.bin","icudtl.dat",
                     "chrome_100_percent.pak","chrome_200_percent.pak")) {
        Remove-Item "$Stage\obs-plugins\64bit\$f" -Force -ErrorAction SilentlyContinue
    }
    Remove-Item "$Stage\obs-plugins\64bit\locales" -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item "$Stage\data\obs-plugins\obs-browser" -Recurse -Force -ErrorAction SilentlyContinue
}

$size = "{0:N0} MB" -f ((Get-ChildItem $Stage -Recurse | Measure-Object Length -Sum).Sum / 1MB)
Write-Host "Staged FramDrop -> $Stage  ($size)"

# 7. Portable zip.
if (-not $NoZip) {
    $zip = "$Dist\FramedropStudio-portable.zip"
    if (Test-Path $zip) { Remove-Item $zip -Force }
    Write-Host "Zipping portable build..."
    Compress-Archive -Path "$Stage\*" -DestinationPath $zip
    Write-Host "Portable build -> $zip"
}

# 8. Installer (requires Inno Setup 6's ISCC.exe).
if ($Installer) {
    $iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
              "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
              "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") |
            Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $iscc) {
        Write-Warning "Inno Setup 6 not found (ISCC.exe). Install it from https://jrsoftware.org/isdl.php, then re-run with -Installer. The staged build + portable zip are ready."
    } else {
        Write-Host "Compiling installer with $iscc ..."
        & $iscc "$Root\installer\framdrop.iss"
        if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)" }
        Write-Host "Installer -> $Dist\FramedropStudio-Setup.exe"
    }
}

exit 0
