# Framedrop Studio

A lightweight YouTube live-streaming and recording app built on
[OBS Studio](https://obsproject.com/)'s `libobs` engine, with a native
[Slint](https://slint.dev/) UI (Rust). Scenes, sources (display / window / game
capture, webcam, browser, image), studio mode with transitions, local recording
(NVENC/x264), and one-click go-live to YouTube.

> Not affiliated with or endorsed by the OBS Project. "OBS" is a trademark of its
> owners; this project merely uses the GPL-licensed `libobs` library.

## Building

Framedrop Studio links a locally-built `libobs`. The OBS source and its prebuilt
dependencies are **not** committed to this repo (they're large and carry their own
licenses) — build them under `vendor/obs-src/` first. See
[ARCHITECTURE.md](ARCHITECTURE.md) for the exact CMake configuration and the env
vars the Rust build expects, then:

```powershell
scripts\run-framdrop.ps1            # build + run (dev)
scripts\package.ps1 -Installer      # build the portable zip + Windows installer
```

## License

Because Framedrop Studio links `libobs` (GPL-2.0-or-later), the application is a
derivative work and is distributed under the **GNU General Public License, version
2 or later** — full text in [LICENSE](LICENSE).

This means the shipped binaries are free/open-source software: you may use, study,
modify, and redistribute them under the GPL, and the **complete corresponding
source is this repository**. It cannot be relicensed as proprietary while it links
libobs.

Bundled third-party components (OBS, FFmpeg, x264, CEF, the Inter font, etc.) keep
their own licenses — see [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). When
distributing a binary release, ship that file and the upstream license texts
alongside the installer.

## Branding / logo

The Framedrop Studio logo (`framedrop studio.png`, and the derived
`app/assets/icon.ico` / `icon-256.png`) was **created with an AI image-generation
tool**. Be aware that:

- AI-generated images may **not qualify for copyright protection** in some
  jurisdictions (e.g. the U.S. Copyright Office position on works lacking human
  authorship), so the project may not hold exclusive rights to the logo.
- You should confirm the **terms of service of the AI tool** used to generate it
  before any commercial use, and ensure the result does not infringe existing
  trademarks or copyrighted works.

The logo is **not** covered by the GPL that applies to the code; it is provided
solely as this project's branding.

## UI font

The interface uses [Inter](https://github.com/rsms/inter) under the SIL Open Font
License 1.1 ([app/assets/Inter-LICENSE.txt](app/assets/Inter-LICENSE.txt)).
