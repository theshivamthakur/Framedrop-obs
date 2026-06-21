# Packaging & installer (Tier 5 #17)

FramDrop ships as the standard OBS *portable* layout so libobs finds its plugins
and data by relative path:

```
FramDrop/
  bin/64bit/         framdrop.exe, obs.dll + core dlls, helper exes, dependency dlls
  obs-plugins/64bit/ plugin dlls + CEF (browser) runtime
  data/              libobs + per-plugin data
```

`framdrop.exe` lives next to `obs.dll` in `bin/64bit`, and every shortcut sets its
working directory to `bin/64bit` so `OBS_PLUGIN_PATH` (`../../obs-plugins/64bit`)
and `OBS_DATA_PATH` (`../../data`) resolve to the install root.

## Build it

```powershell
# Stage the tree + produce dist\FramDrop-portable.zip
scripts\package.ps1

# Also compile dist\FramDrop-Setup.exe (needs Inno Setup 6)
scripts\package.ps1 -Installer

# Slim build without the browser-source / CEF runtime (~saves the CEF payload)
scripts\package.ps1 -NoBrowser
```

`package.ps1` builds the release binary, copies the OBS rundir (minus `*.pdb` and
stray recordings), drops the ffmpeg/x264/curl/srt dependency DLLs next to `obs.dll`,
and adds `framdrop.exe` + the `obs-ffmpeg-mux`/`obs-nvenc-test` helpers.

The **portable zip** is fully runnable as-is (unzip, run `bin\64bit\framdrop.exe`).
The **installer** (`installer\framdrop.iss`) wraps the same tree into a single
`FramDrop-Setup.exe` with Start-menu/desktop shortcuts and an uninstaller.

> Inno Setup is not bundled with this repo. Install it from
> <https://jrsoftware.org/isdl.php> (Inno Setup 6); `package.ps1 -Installer` then
> finds `ISCC.exe` automatically. Without it, the portable zip is still produced.

## Code signing (currently UNSIGNED)

The installer is produced **unsigned**. Without an Authenticode signature, Windows
SmartScreen will warn on first run. To sign once you have a code-signing
certificate (`.pfx` or a cert in the Windows store), run `signtool` on the app
exe + the helper exes + the final setup exe:

```powershell
$ts = "http://timestamp.digicert.com"   # RFC-3161 timestamp authority

# Sign the executables inside the staged tree BEFORE compiling the installer:
$exes = @(
  "dist\FramDrop\bin\64bit\framdrop.exe",
  "dist\FramDrop\bin\64bit\obs-ffmpeg-mux.exe",
  "dist\FramDrop\bin\64bit\obs-nvenc-test.exe"
)
& signtool sign /fd SHA256 /tr $ts /td SHA256 /f your-cert.pfx /p $env:CERT_PW $exes

# ...compile the installer (scripts\package.ps1 -Installer -SkipBuild)...

# Then sign the installer itself:
& signtool sign /fd SHA256 /tr $ts /td SHA256 /f your-cert.pfx /p $env:CERT_PW `
    dist\FramDrop-Setup.exe
```

`signtool.exe` ships with the Windows SDK (e.g.
`C:\Program Files (x86)\Windows Kits\10\bin\<ver>\x64\signtool.exe`). Prefer a cert
from the Windows certificate store (`/n "Subject Name"` or `/sha1 <thumbprint>`)
over an on-disk `.pfx` + password where possible.

To sign automatically during compile, add to `framdrop.iss`:

```
[Setup]
SignTool=mysigntool
SignedUninstaller=yes
```

and register the tool with ISCC: `ISCC /Smysigntool="signtool.exe sign /fd SHA256 /tr <ts> /td SHA256 /f cert.pfx /p $p $f" installer\framdrop.iss`.
