# FramDrop — Architecture & Plan

A lightweight, OBS-engine-based streaming application.
Target: Windows 11 first. Primary platform integration: **YouTube Live**.
First feature set: **scene & source control + go-live**.

---

## 1. Vision & non-goals

**Vision.** A streaming app that uses the *same proven video engine as OBS Studio*
(`libobs`) but ships a fraction of Streamlabs' weight, by replacing the heavy
Electron/Chromium shell with a GPU-native Rust application.

**Why this is even possible.** Plain OBS Studio is not heavy — `libobs` is a tight
C engine. Streamlabs is heavy because it wraps that engine in **Electron**
(a full Chromium + Node runtime) plus a large Vue app and many background services.
We keep the engine, drop the browser.

**Non-goals (at least for v1):**
- We do **not** reimplement video capture, GPU compositing, or H.264/HEVC encoding.
  That is `libobs`' job. Reimplementing it is a multi-year effort.
- We do **not** target macOS/Linux in v1 (the engine binding is platform-specific;
  Windows/Direct3D 11 first).
- No plugin marketplace, no cloud, no multi-platform simulcast in v1.

---

## 2. The core principle

> **Lightweight is won in the *shell and UI*, not the engine.**

The hard real-time work — capturing the screen, compositing scene layers on the GPU,
hardware-encoding to H.264/HEVC, muxing, and pushing over RTMP — is inherently
C/C++ bound to GPU and codec APIs. We reuse `libobs` for all of it.

Concurrency (your goroutine-style wish) lives in the **orchestration layer**:
the event loop, YouTube API calls, WebSocket/IPC, and UI. In Rust that is
**async via Tokio** + threads. It does not, and should not, touch the GPU pipeline.

---

## 3. Tech stack

| Layer | Choice | Rationale |
|---|---|---|
| **Video engine** | **`libobs`** (embedded, C) | Reuse OBS's capture/compositing/encoding. Same engine, proven. |
| **Engine binding** | Hand-written **Rust FFI crate** (`framdrop-obs-sys` + safe `framdrop-engine`) | No mature binding exists; we write a thin `-sys` layer (bindgen) + a safe wrapper. |
| **App shell / language** | **Rust** | Clean C FFI, no GC pauses in the hot path, strong concurrency story. |
| **UI** | **`egui`** rendered via **`wgpu`** | No webview. GPU-native. Single-digit-MB memory. Can display the OBS preview texture directly. |
| **Async runtime** | **Tokio** | event loop, IPC, timers. |
| **YouTube** | **Manual stream key over RTMP** | Paste key from YouTube Studio; stream to the ingest URL. (OAuth/Live-API automation is out of scope for now.) |
| **Config/state** | TOML (`serde`) + a small state store | Scene collections, settings, encoder config. |

**UI alternatives considered** (all non-webview, GPU-rendered — swap-in is possible):
- **Slint** — declarative `.slint` markup, designer-friendly, retained mode.
- **Iced** — Elm architecture, retained mode.
- **egui** *(chosen)* — immediate mode, simplest to iterate, trivial `wgpu` texture
  interop for the live preview. Trade-off: polished theming takes deliberate effort.

**Rejected:** Electron (heavy), Tauri/any HTML webview (extra browser engine in
memory + awkward GPU-texture handoff for the preview), Go for the engine
(GC + immature GPU/codec FFI; `cgo` boundary friction).

---

## 4. High-level architecture

```
┌──────────────────────────────────────────────────────────────┐
│                        FramDrop (Rust)                         │
│                                                                │
│   ┌───────────────┐      ┌──────────────────────────────┐     │
│   │   UI (egui)   │◀────▶│   App Core / State Machine    │     │
│   │   on wgpu     │      │   (Tokio runtime, channels)   │     │
│   └──────▲────────┘      └───────┬──────────────┬────────┘     │
│          │ preview texture       │ commands     │ async        │
│          │ (shared GPU)          ▼              ▼              │
│   ┌──────┴────────────────────────────┐  ┌─────────────────┐  │
│   │      framdrop-engine (safe)        │  │  youtube module │  │
│   │  scenes, sources, outputs, video   │  │  OAuth + Live    │  │
│   └──────────────┬─────────────────────┘  │  API v3 (reqwest)│  │
│                  │ FFI                     └─────────────────┘  │
│   ┌──────────────▼─────────────────────┐                       │
│   │      framdrop-obs-sys (unsafe)     │                       │
│   │      raw bindgen over libobs.h     │                       │
│   └──────────────┬─────────────────────┘                       │
└──────────────────┼───────────────────────────────────────────┘
                   │ links
            ┌──────▼───────────────────────────────┐
            │   libobs.dll + obs plugins (bundled)  │
            │   D3D11 compositor · NVENC/x264 · RTMP │
            └───────────────────────────────────────┘
```

**Threading model:**
- **Render/engine thread** — owns `libobs`; runs the OBS graphics + output loop.
  `libobs` is not freely thread-safe; all engine calls are funneled here.
- **UI thread** — `egui`/`wgpu`; reads a shared preview texture, sends commands.
- **Tokio pool** — file I/O, timers, future event ingest.
- Layers communicate by **message passing** (`crossbeam`/`tokio::mpsc`), never shared
  mutable engine state.

---

## 5. Crate / module layout

```
framdrop/                     # cargo workspace
├─ crates/
│  ├─ framdrop-obs-sys/       # raw unsafe FFI: bindgen over libobs headers
│  ├─ framdrop-engine/        # safe wrapper: Scene, Source, Output, Encoder, Video
│  ├─ framdrop-core/          # app state machine, command bus, config, persistence
│  └─ framdrop-ui/            # egui/wgpu UI, preview rendering, panels
├─ app/                       # binary that wires everything together
├─ vendor/obs/                # bundled libobs.dll, plugins, data (see §10)
├─ ARCHITECTURE.md
└─ Cargo.toml
```

---

## 6. The hard part — the `libobs` FFI binding

This is the highest-risk, highest-effort piece. Honest breakdown:

1. **Acquire libobs dev artifacts.** Headers (`obs.h`, `obs-module.h`, …),
   import lib (`obs.lib`), and the runtime (`obs.dll`) + bundled plugins + `data/`.
   Source from an OBS Studio release / build, matched to one pinned version.
2. **`-sys` crate (bindgen).** Generate raw Rust bindings from the C headers.
   Mostly mechanical, but: opaque structs, function pointers (the OBS module/source
   vtables), and `#define` constants need care.
3. **Startup/shutdown dance.** `obs_startup()` → reset video (D3D11) via
   `obs_reset_video()` → reset audio → load required modules
   (`win-capture`, `obs-x264`/`obs-ffmpeg`/`obs-nvenc`, `rtmp-services`,
   `obs-outputs`) → set up scene → set output source. Shutdown in reverse.
   Getting module/data paths right on Windows is fiddly.
4. **Safe wrapper (`framdrop-engine`).** RAII types (`Scene`, `Source`, `Output`)
   that own/`release` their C handles; enforce the single-engine-thread rule; expose
   an ergonomic, panic-safe API. Ban raw pointers from leaking upward.
5. **Lifetime & ref-counting correctness.** `libobs` is reference-counted
   (`obs_source_get_ref` / `obs_source_release`). Mismatches = crashes or leaks.
   This is where most bugs will live; wrap carefully and test with leak checks.

> **Reality check:** steps 1–3 are where a "weekend prototype" becomes a real project.
> Budget the first milestone almost entirely on getting `libobs` to initialize and
> render a single colored source into a preview from Rust.

---

## 7. Live preview rendering (why egui/wgpu wins)

OBS composites into a **Direct3D 11 texture**. We want that on screen with no CPU copy.

- `wgpu` on Windows runs on the D3D12/D3D11 backend and can import external textures
  via **shared handles** (`IDXGIResource::GetSharedHandle` / D3D11 shared NT handles).
- Plan: have `libobs` render to a texture we can share, import it into `wgpu` as a
  texture view, and draw it inside an `egui` panel each frame.
- Fallback if shared-handle interop proves painful: use OBS's
  `obs_display`/render-callback to a staging texture, or (worst case, v1 only) a CPU
  readback at preview resolution. Preview is lower-res than the encode, so even the
  fallback is cheap.

A webview UI could not do this cleanly — it's the concrete reason for the stack choice.

---

## 8. Feature: Scene & source control (v1)

Mapped to `libobs` concepts:
- **Scene** → `obs_scene_t`; **scene item** → `obs_sceneitem_t` (a source placed in a
  scene with transform/visibility).
- **Source** → `obs_source_t` (e.g. `monitor_capture`, `window_capture`,
  `dshow_input` for webcams, `wasapi_*` for audio).
- **Program/preview** → set the active scene as the output source
  (`obs_set_output_source`), with studio-mode transition later.

v1 user-facing capabilities:
- Create/rename/delete scenes; reorder.
- Add sources (display capture, window capture, webcam, mic/desktop audio, image,
  text); per-source properties.
- Drag/resize/visibility toggle of scene items in the preview.
- Switch active scene. Start/Stop **Recording** (local, easiest to validate) and
  Start/Stop **Streaming** (RTMP to YouTube).
- Persist as a scene collection (TOML).

---

## 9. Feature: YouTube go-live (manual stream key)

Current approach — no Google API, no OAuth:
1. In YouTube Studio → **Create → Go Live**, copy the **Stream key**.
2. App streams to the ingest URL `rtmp://a.rtmp.youtube.com/live2` (prefilled) with
   that key, via the `rtmp_output` + `rtmp_custom` service (see `Engine::start_streaming`).
3. YouTube detects the incoming feed and the broadcast goes live.

**Out of scope (not in the pipeline):** OAuth 2.0 + YouTube Live Streaming API v3
automation (auto-creating broadcasts/streams/bindings, transitions, viewer-count
polling). Can be revisited later; the manual-key path covers go-live today.

---

## 10. Distribution & footprint

- Ship `framdrop.exe` + `vendor/obs/` (`obs.dll`, required plugins, `data/`).
  The bulk of install size is OBS's own runtime — unavoidable and identical to OBS;
  *our* added shell is tiny (no Chromium).
- Target idle memory well under a comparable Streamlabs session — the savings are the
  absent browser engine and trimmed plugin set (bundle only what v1 uses).
- Pin **one** `libobs` version; treat it as a vendored dependency with a documented
  rebuild procedure.

---

## 11. Roadmap / milestones

**M0 — Spike: prove the hard part (highest risk first).**
Rust binary links `libobs`, calls `obs_startup`, resets D3D11 video, loads modules,
creates a scene with a single color source, renders it to an offscreen texture, and
reads it back / saves a frame. *Exit criterion: a frame proves the engine runs from Rust.*

**M1 — Preview window. ✅ DONE (CPU-readback path).** A Slint window shows the
live composited libobs feed; a UI timer pulls RGBA frames from a raw-video tap and
an animated source proves it's live. Built on the new `framdrop-engine` safe wrapper
(Engine/Scene/Source/SceneItem/FrameTap). Run: `scripts\run-m1.ps1` (add
`--snapshot <path>` to capture a frame and auto-quit). Known non-fatal quirk: a
"Double destroy" is logged at shutdown (libobs-32 main-canvas teardown; exit 0).
Deferred: zero-copy D3D11→GPU texture interop (currently CPU readback per §7), real
display-capture source (needs the `win-capture` plugin), proper source lifecycle.

**M2 — Scene/source control. ✅ DONE (core).** Slint control panel + live preview:
multiple scenes with click-to-switch (program output follows), per-scene source list
with visibility toggle + remove, and add buttons for **real display capture**
(`monitor_capture`, DXGI, fit-to-canvas) and color sources. Engine grew
`create_source`/`create_display_capture`/`SceneItem` visibility/remove/bounds/
`Source::name`. Run: `scripts\run-m2.ps1` (`--snapshot <path>` to verify).
Sources now include **Display Capture** (DXGI), **Color**, **Video Capture / webcam**
(`win-dshow` → `dshow_input`, auto-selects first device), and **Browser Source**
(`obs-browser` + CEF 127, via `Engine::create_browser_source`). Browser needs the
Qt6 + `obs-plugins/64bit` dirs on PATH at runtime (the run script handles it).
Sources can be **moved/resized in the preview** (emerald box: drag to move, corner
handle to resize; via `SceneItem::set_box` SCALE_INNER; locked items aren't moved) and
**reordered by dragging** rows in the source list (commits on release; syncs OBS
z-order via `set_order_position`). Each row has its own visibility/lock/properties/
**delete** buttons. Preview uses the **CPU-readback path** (`FrameTap` → RGBA → Slint `Image`), with the
transform box as a Slint overlay (drag to move, corner handle to resize). This has
some drag latency inherent to the readback pipeline. An `obs_display`-based GPU
preview (zero readback, like OBS) was prototyped in `framdrop-engine` (`Preview`,
`apply_box_raw`) but is **not wired into the app** — left for a future revisit.
**Image** sources use a native file picker (`rfd`). A **per-source Properties** modal
edits the selected source: browser URL, camera/monitor picker (enumerated via
`Source::list_options`), image file. obs-browser is now built with
`ENABLE_BROWSER_PANELS=OFF` + guarded Qt includes, so it **no longer needs Qt6** at
runtime (CEF only) — Qt removed from the run-script PATH.
Deferred: audio sources + real meters/volume, scene-collection persistence; window/
game capture; the shutdown double-destroy (source-lifecycle work).

**M3 — Local recording. ✅ DONE.** Full encode path validated: program output →
**NVENC H.264** (auto-detected on the 4060, x264 fallback wired) + AAC audio →
`ffmpeg_muxer` → MP4. Verified with ffprobe (H.264 1280×720 + AAC, correct duration).
Engine grew `start_recording(path, kbps)` + `Recorder` (Drop finalizes the file).
UI adds a Record/Stop toggle. Run: `scripts\run-m3.ps1` (`--record <path> [secs]`
headless, or `--snapshot <path>`).

> Build note: the `ffmpeg_muxer` and NVENC test run as **separate helper exes**
> (`obs-ffmpeg-mux.exe`, `obs-nvenc-test.exe`) located via `os_get_executable_path`
> — they must sit NEXT TO the app binary. `run-m3.ps1` copies them into `target\debug`.

**M4 — YouTube go-live (manual key). ✅ DONE.** Full RTMP streaming path: program
output → NVENC/x264 + AAC → `rtmp_output` + `rtmp_custom` service → RTMP. Verified
by streaming to a local ffmpeg RTMP listener and ffprobing the received H.264+AAC
stream. UI adds a "Go Live" panel (RTMP URL prefilled to YouTube ingest
`rtmp://a.rtmp.youtube.com/live2` + stream-key field + Go Live/End toggle). Engine
grew `start_streaming(server, key, kbps)` + `Streamer`. Run: `scripts\run-m4.ps1`
(`--stream <url> <key> [secs]` headless). To stream to YouTube: paste the Stream key
from YouTube Studio → Go Live, click Go Live.
OAuth + YouTube Live API automation is **out of scope for now** (removed from the
pipeline); the manual-key path above covers go-live.

**M5 — Polish (in progress).** Consolidated **`framdrop`** app with the FRAMEDROP
matte theme (left scenes/actions panel, center preview + sources + status bar, right
audio mixer, Settings modal with the Stream key field) — ported to Slint 1.x and
wired to the engine; the m1–m4 bins remain as milestone references. Run:
`scripts\run-framdrop.ps1`.

Preview perf fix: the frame tap now requests **RGBA** (no per-pixel BGRA→RGBA swap),
reuses its buffer (no per-frame alloc), and taps at **30 fps** via the frame-rate
divisor; combined with a **release build** this removes the preview lag.
Still TODO in M5: encoder presets, hotkeys, audio meters (real levels), live stats,
error handling, the shutdown double-destroy, zero-copy GPU preview, installer.

---

## 12. Risks & mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| `libobs` FFI is harder than expected (vtables, lifetimes) | High | M0 spike de-risks before any UI is built; pin one OBS version |
| Shared-texture preview interop on wgpu/D3D | Medium | Documented CPU-readback fallback for preview only |
| `libobs` thread-safety violations → crashes | High | Single engine thread + message passing; no shared mutable handles |
| OBS version/plugin ABI drift | Medium | Vendor a fixed build; rebuild procedure documented |
| Scope creep toward "full Streamlabs" | High | v1 = scene control + manual-key go-live only; everything else deferred |

---

## 13. Prerequisites to start (Windows)

- Rust toolchain (`rustup`, MSVC target), `cargo`.
- LLVM/Clang (for `bindgen`).
- An OBS Studio build matching the headers (for `libobs` dev artifacts), or build OBS
  from source once to obtain headers + import lib + runtime.
- Visual Studio Build Tools (MSVC, Windows SDK for D3D11 headers).
- For go-live: just a YouTube **Stream key** (YouTube Studio → Go Live). No Google
  Cloud / OAuth setup required.

---

## 14. Locked decisions

1. **UI library:** **Slint** (declarative `.slint` markup, GPU-rendered, non-webview).
   Note: the live-preview texture handoff (§7) is done via Slint's `wgpu`/native
   texture support rather than egui's; same GPU-native goal.
2. **libobs sourcing:** **Build OBS from source** for guaranteed matched headers +
   import lib + runtime. Pinned to one OBS version.
3. **First milestone:** **M0 — the spike. ✅ DONE.** libobs initializes from Rust,
   brings up D3D11 (RTX 4060), resets video/audio, loads the `image-source` module,
   creates a scene with a color source on output channel 0, ticks the render loop,
   and tears down cleanly (no double-destroy, sources freed before shutdown).

### How to reproduce M0 (Windows)
Build OBS once, then build+run the spike:
```powershell
# 1. Configure libobs-only (VS18, SDK 26100, no Qt UI/CEF/scripting/websocket).
#    Downloads prebuilt deps (FFmpeg/x264/...) + Qt6 (configure-only) to vendor/obs-src/.deps
cmake -S vendor/obs-src -B vendor/obs-src/build_x64 -G "Visual Studio 18 2026" -A x64 `
  -DCMAKE_SYSTEM_VERSION=10.0.26100.0 -DCMAKE_BUILD_TYPE=RelWithDebInfo `
  -DENABLE_UI=OFF -DENABLE_BROWSER=OFF -DENABLE_SCRIPTING=OFF `
  -DENABLE_WEBSOCKET=OFF -DENABLE_VST=OFF -DENABLE_AJA=OFF -DENABLE_VLC=OFF
# 2. Build just what M0 needs
cmake --build vendor/obs-src/build_x64 --config RelWithDebInfo `
  --target libobs libobs-d3d11 image-source --parallel
# 3. Build the Rust bindings + spike and run it
scripts\run-m0.ps1
```
Notes captured during M0 (gotchas for the engine wrapper):
- One vendored patch: `cmake/windows/buildspec.cmake` fetches `prebuilt qt6` (not `cef`),
  since we only *build* libobs but OBS's shared tree configures against Qt.
- bindgen prefixes C enum values: `video_format_VIDEO_FORMAT_NV12`, etc.
- libobs resolves its **data dir relative to CWD** (`../../data/libobs`), but **module
  paths relative to obs.dll**. The spike runs from `bin/64bit` so both resolve; do NOT
  also call `obs_add_module_path` (double-registers → double module load).
- Dropping a source's last ref **defers** destruction to a graphics-thread tick; drain
  (sleep) before `obs_shutdown()` or shutdown races the deferred destroy.
- Runtime DLLs: `obs.dll`/`libobs-d3d11.dll` (rundir `bin/64bit`) + FFmpeg/zlib/x264
  (from `.deps/.../bin`) must be on PATH.

### Toolchain status (this machine)
- Rust ✅  Cargo ✅  Git ✅  Visual Studio (MSVC) ✅
- **Clang/LLVM** ❌ (needed by `bindgen`)
- **CMake** ❌ (needed to build OBS)
- **Ninja** ❌ (OBS build generator)
```
