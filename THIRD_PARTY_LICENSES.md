# Third-party licenses

Framedrop Studio is built on **OBS Studio / libobs** and ships a bundled OBS
runtime in its installer / portable build. Because the application links libobs
(GPLv2-or-later), Framedrop Studio as **distributed** is itself licensed under the
**GNU General Public License, version 2 or later** — see [LICENSE](LICENSE).

The components below are redistributed in the packaged build (`dist/`, produced by
`scripts/package.ps1`). Each remains under its own license; this file collects the
required notices. License texts are available from the linked upstream projects.

| Component | Files | License |
|---|---|---|
| **OBS Studio / libobs** + bundled plugins | `obs.dll`, `obs-plugins/64bit/*`, `data/*` | GPL-2.0-or-later |
| **FFmpeg** | `avcodec`, `avdevice`, `avfilter`, `avformat`, `avutil`, `swresample`, `swscale` | LGPL-2.1+ / GPL-2.0+ (as built for OBS, with GPL components → GPL) |
| **x264** | `libx264-164.dll` | GPL-2.0-or-later |
| **CEF / Chromium** (Browser source) | `libcef.dll`, `chrome_elf.dll`, `libEGL/libGLESv2`, `*.pak`, `icudtl.dat`, `obs-browser*` | BSD-3-Clause (CEF) + Chromium third-party licenses |
| **curl** | `libcurl.dll` | curl license (MIT/X-style) |
| **SRT** | `srt.dll` | MPL-2.0 |
| **librist** | `librist.dll` | BSD-2-Clause |
| **libdatachannel** | `datachannel.dll` | MPL-2.0 |
| **Lua** | `lua51.dll` | MIT |
| **zlib** | `zlib.dll` | zlib license |
| **Inter** (UI font) | `app/assets/Inter.ttf` | SIL Open Font License 1.1 — see [app/assets/Inter-LICENSE.txt](app/assets/Inter-LICENSE.txt) |

Notes:
- **Qt6** is used only to *configure* the OBS build (`vendor/obs-src/.deps`); the
  browser plugin is built with `ENABLE_BROWSER_PANELS=OFF` so **no Qt DLLs are
  shipped** in the packaged build.
- **NVENC** is used via the user's installed NVIDIA driver (no NVIDIA SDK binaries
  are redistributed).
- When you publish a binary release, include this file and the linked license
  texts alongside the installer, and make the **complete corresponding source**
  available (this repository) to satisfy the GPL.

## Application logo

`framedrop studio.png` and the derived icon assets (`app/assets/icon.ico`,
`app/assets/icon-256.png`) were **generated with an AI image tool**. They are
provided as the project's branding. AI-generated images may not be eligible for
copyright protection in some jurisdictions, and you should verify the generating
tool's terms of use before relying on them commercially. See
[README.md](README.md#branding--logo) for details.
