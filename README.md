# Framedrop Studio

A lightweight YouTube live-streaming and recording app built on
[OBS Studio](https://obsproject.com/)'s `libobs` engine, with a native
[Slint](https://slint.dev/) UI (Rust). Scenes, sources (display / window / game
capture, webcam, browser, image), studio mode with transitions, local recording
(NVENC/x264), and one-click go-live to YouTube.

> Not affiliated with or endorsed by the OBS Project. "OBS" is a trademark of its
> owners; this project merely uses the GPL-licensed `libobs` library.

## Performance

Framedrop Studio is a single native process. Streamlabs Desktop is an Electron UI
(~9 processes) driving a separate `obs64` backend plus helpers (~13 processes
total). Measured **while recording the same scene** on a Windows desktop (28
logical CPUs), summing every process belonging to each app:

| Metric | Framedrop Studio | Streamlabs | Difference |
|---|---|---|---|
| Processes | **1** | 13 | — |
| CPU (avg) | **0.8 %** | 2.7 % | 3.4× less |
| RAM (working set) | **545 MB** | 3,403 MB | 6.2× less |
| Private memory | **966 MB** | 3,974 MB | 4.1× less |
| GPU (avg) | ~50 % | ~34–50 % | comparable† |
| GPU memory | **337 MB** | 342 MB | ~tie |
| Threads | **94** | 502 | 5.3× fewer |
| Handles | **1,373** | 9,303 | 6.8× fewer |

Framedrop uses dramatically less CPU, memory, OS handles and threads — these
reflect its single-process native architecture and hold regardless of scene.

†**GPU is encoder- and scene-dependent, not an architecture difference.** Both
apps render through the same `libobs` engine on the same GPU, so for an identical
scene and encoder their compositing + encode cost is essentially equal. During
recording, GPU usage is dominated by the encoder and the scene composite — the
live preview itself is nearly free (it reuses the already-composited frame). An
apples-to-apples comparison therefore requires the **same encoder** in both apps
(hardware NVENC shifts encode onto the GPU; software x264 shifts it onto the CPU),
and only one app encoding at a time (two NVENC sessions contend). `GPU %` sums all
GPU engines (3D + encode + copy…), so it can momentarily exceed 100 %.

Numbers depend on hardware, scene, and **encoder** — for a fair comparison both
apps must record with the same encoder (e.g. both NVENC, or both x264). Reproduce
the whole thing yourself:

```powershell
# 1. Start Framedrop Studio recording, let it settle ~10s, then:
scripts\bench-resources.ps1 -Label FramDrop -ProcessName framdrop -Activity recording -Duration 120

# 2. Close it, start Streamlabs recording with the SAME settings (all its
#    processes are summed - UI shell + obs64 backend + helpers):
scripts\bench-resources.ps1 -Label Streamlabs `
  -ProcessName "Streamlabs OBS,obs64,obs-browser-page,obs-ffmpeg-mux" -Activity recording -Duration 120

# 3. Build the comparison table from every run in .\bench:
scripts\bench-resources.ps1 -Compare
```

The script samples CPU/RAM/GPU/threads/handles, writes a per-run CSV and a
`bench/comparison.md` table. Measure each app separately (never both at once -
two encoders fighting for the GPU skews both) under identical settings. See
[scripts/bench-resources.ps1](scripts/bench-resources.ps1) for all options.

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
