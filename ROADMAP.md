# FramDrop — Roadmap

Next-feature plan, picking up after **M0–M5** (libobs init, live preview, scene/source
control, audio mixer + filters, local recording, RTMP streaming to YouTube, scene
persistence). See [ARCHITECTURE.md](ARCHITECTURE.md) for the design and milestone history.

The app *streams* today. This roadmap turns "it sends RTMP" into "I'd trust this to go
live to an audience." Tiers are ordered by priority — do Tier 1 first.

---

## 🔴 Tier 1 — "Can I trust this stream?" ✅ COMPLETE

Reliability and observability. These are what separate a demo from real streaming software.

- [x] **1. Live stream health stats.** ~~The status bar only shows `ON` / `00:00:00`.~~
  Done: a 1s `stats_timer` reads `Engine::render_stats()` (active fps) and the active
  output's `OutputStats` (`obs_output_get_total_frames`/`_frames_dropped`/`_total_bytes`)
  to show **program fps, dropped-frame % (turns red ≥1%), live bitrate (kbps from byte
  delta), and H:MM:SS elapsed** for both stream and recording.
- [x] **2. Auto-reconnect on network drop.** ~~Configure `rtmp_output` reconnect.~~
  Done: `start_streaming` calls `obs_output_set_reconnect_settings(output, 20, 2)`
  (20 retries, 2s apart). The stats timer polls `obs_output_reconnecting` (now in
  `OutputStats`) and shows a persistent amber **"RECONNECTING…"** badge in the title
  bar + a toast on the drop and on recovery.
- [x] **3. Surface start/stop errors.** ~~`if let Ok(rec) = start_recording(...)`
  currently swallows failures.~~ Done: start failures (bad key, NVENC busy, disk full,
  AAC fail) now surface the engine's `obs_output_get_last_error` text in an in-app
  toast/banner (`show_toast`, auto-dismissed by the stats timer or ✕).
- [x] **4. "Stopping / finalizing…" feedback.** ~~Show an indicator while the background
  finalizer flushes the muxer/RTMP.~~ Done: engine exposes `pending_finalizers()` (the
  `PENDING_FINALIZERS` count); an amber **"FINALIZING…"** badge shows in the title bar
  after stop until the flush completes (set in `refresh` for immediacy, cleared by the
  stats timer).

## 🟠 Tier 2 — Capture sources streamers expect ✅ COMPLETE

- [x] **5. Game Capture** (`win-capture` → `game_capture`) — the #1 streamer source;
  low-latency hooked capture of a fullscreen game. Done: `Engine::create_game_capture`
  defaults to `capture_mode = "any_fullscreen"` (auto-hooks any exclusive/borderless
  fullscreen game, `capture_cursor` on). Added to the add-source menu; the Properties
  dialog shows a "Game / window" dropdown — `[ Any fullscreen game ]` plus the live
  window list (`list_options("window")`) — and picking a window flips
  `capture_mode = "window"`. Persists/restores through `create_source_with_json`.
  win-capture.dll + graphics-hook/inject-helper/get-graphics-offsets are present in the rundir.
- [x] **6. Window Capture** (`window_capture`) — capture a single application window.
  Done: `Engine::create_window_capture` forces `method = BitBlt` (WGC needs
  `libobs-winrt`, which we don't build — would crash, same as display-capture pinning
  DXGI) and auto-selects the first non-FramDrop window so the source isn't blank on
  add. Add-source menu entry + a "Window" dropdown in Properties
  (`list_options("window")`, shares the generic single-key picker). Persists via
  `create_source_with_json`. (WGC path is a future item once `libobs-winrt` is built.)
- [x] **7. Text source** (`text_gdiplus`) — overlays, "be right back," now-playing.
  Done: `Engine::create_text_source` makes a `text_gdiplus` source (Arial/white
  defaults); the `text` content is a plain string, so the Properties dialog edits it
  with a LineEdit + Apply (mirrors the browser URL field). Add-source menu entry; box
  is a wide overlay strip. **Build note:** the obs-text plugin wasn't compiled in the
  original OBS build — built it with VS18 Insiders MSBuild on the existing CMake project
  (the VS17 2022 generator is gone, so `cmake --build` fails; MSBuild on the `.vcxproj`
  works and auto-copies obs-text.dll into the rundir). Persists via `create_source_with_json`.
  (Font/colour use libobs defaults; richer styling is a future enhancement.)
- [x] **8. Media source** (`ffmpeg_source`) — play intro videos / stingers.
  Done: `Engine::create_media_source` makes an `ffmpeg_source` (`is_local_file` on,
  `looping` off by default). Add-source menu opens a video/audio file picker; the
  Properties dialog shows the file path + Browse (re-pick) and a "Loop playback"
  checkbox. Added `Source::get_bool`/`set_bool` for the loop toggle. obs-ffmpeg.dll was
  already in the build. Persists via `create_source_with_json`.

## 🟡 Tier 3 — Audio & live production ✅ COMPLETE

- [x] **9. Audio monitoring** — hear desktop/mic in-app. Done:
  `Source::set_monitoring_type`/`monitoring_type` (None / Monitor only /
  Monitor + Output) wired to a dropdown in the audio source's Properties dialog;
  `Engine::init_audio_monitoring` points monitoring at the system default playback
  device at startup. Persisted per-source in `scenes.json` (`SavedAudio.monitor`).
- [x] **10. Push-to-talk + per-source sync offset + filter presets.** Done:
  sync offset via `Source::set_sync_offset_ms` (a −950…950 ms slider in Properties);
  push-to-talk via a per-source checkbox — the source idles muted and the global
  **Right Ctrl** key (low-level keyboard hook, see #12) unmutes it while held;
  Limiter added to the one-click filter presets alongside the existing Noise Gate /
  Compressor / Noise Suppression / Gain / NVIDIA Noise Removal. Sync/PTT persist in
  `SavedAudio`.
- [x] **11. Studio mode + transitions.** Done: program is now fed through a
  transition source on output channel 0 (`Engine::create_transition` +
  `transition_to_scene`/`transition_start`), so a scene switch is a uniform **Cut**
  or **Fade** (selectable, with a duration field) instead of a raw
  `set_output_source`. A **Studio Mode** toggle defers switches: clicking a scene
  queues it as **PRE**(view) and the **TAKE** button commits it to **PGM** through
  the transition. Kind/duration/studio-mode persist in `scenes.json`. **Build note:**
  obs-transitions wasn't compiled in the original OBS build — built it with VS18
  MSBuild (see the building-missing-obs-plugins memory). **Dual preview:** studio mode
  now splits the preview into a **PREVIEW** pane (left, the queued scene, rendered by a
  second `obs_display` and fully editable — add/move/resize sources there) and a
  **PROGRAM** pane (right, the live output). Source edits while studio mode is on land on
  the preview scene (`App::edit_idx`); **TAKE** transitions it to program.
- [x] **12. Global hotkeys.** Done: a Win32 low-level keyboard hook
  (`SetWindowsHookExW`) on its own thread posts events drained by a 45 ms UI timer,
  which re-invokes the existing callbacks. Bindings: **Ctrl+Shift+S** stream,
  **Ctrl+Shift+R** record, **Ctrl+Shift+M** mute mic, **Ctrl+Shift+B** save replay,
  **Ctrl+Shift+1…9** switch scene. **Rebindable** in the **Hotkeys** settings tab
  (click "Set", press the new combo; the hook captures it live and persists to
  config.json). Scene switch (Ctrl+Shift+1…9) stays fixed.
- [x] **13. Replay buffer.** Done: `Engine::start_replay_buffer` runs the core
  `replay_buffer` output (last 30 s, NVENC→x264, AAC); **REPLAY ON/OFF** toggles it
  and **SAVE CLIP** (or Ctrl+Shift+B) invokes the output's `save` proc via
  `proc_handler_call` (the obs-sys allowlist was extended to `proc_handler_*` /
  `calldata_*`). Clips land in the recordings folder.

## 🟢 Tier 4 — YouTube (primary platform) — 🔮 FUTURE RELEASE (not in this build)

- [ ] **14. YouTube Live API integration** — scoped out of this release; the real
  payoff for a later version: OAuth → auto-create broadcast, set title/privacy,
  **fetch the stream key automatically** (no manual paste), poll **live viewer
  count**. Optional: embedded **live chat**.

## 🔵 Tier 5 — Performance & shipping ✅ COMPLETE

- [x] **15. Zero-copy GPU preview.** Done: libobs renders the live program straight
  into a Win32 child window via `obs_display` (`Preview`/`PreviewState` in the
  engine), embedded over the Slint `pv` rectangle — no CPU readback, no
  transform/source drift. The Slint window's HWND comes from
  `window().window_handle()` (slint `raw-window-handle-06` feature + the `raw-window-handle`
  0.6 crate); a 33 ms timer keeps the child window glued to `pv.absolute-position`
  (× `scale_factor`) and hides it when a modal/menu overlaps it (Win32 "airspace").
  The selection box + resize handle are drawn GPU-side, and the move/resize **drag is
  handled by the child window's WndProc** (a native child eats input under it), driving
  `apply_box_raw` live and syncing the model on release for persistence. The CPU
  `FrameTap` path is kept as a fallback behind **`FRAMDROP_CPU_PREVIEW=1`**.
- [x] **16. Fixed the shutdown "Double destroy".** Done: the real cause was libobs 32's
  main canvas (`PROGRAM` flag ⊇ `SCENE_REF`) holding strong refs to every scene,
  released only inside `obs_free_data` — so scenes + their children tore down
  asynchronously and raced `obs_shutdown`. `do_shutdown` now (a) clears any transition
  (`obs_transition_clear`) and (b) `obs_source_remove`s every tracked source to detach
  scenes from the canvas, then releases child-first and **polls `obs_enum_all_sources`
  until empty** before `obs_shutdown`. Verified: no "Double destroy", no "N source(s)
  were remaining", exit 0.
- [x] **17. Installer / packaging.** Done: `scripts\package.ps1` stages the standard
  OBS portable layout (`bin/64bit` + `obs-plugins/64bit` + `data/`), drops the
  ffmpeg/x264/curl/srt dependency DLLs beside `obs.dll`, excludes `*.pdb`, and produces
  a runnable **portable zip** (verified self-contained — runs with nothing of the dev
  rundir on PATH). `installer\framdrop.iss` (Inno Setup 6) wraps the same tree into
  `FramDrop-Setup.exe` with shortcuts whose working dir is `bin\64bit` (so libobs's
  `../../obs-plugins` + `../../data` resolve). Currently **unsigned**;
  `installer\README.md` documents the `signtool` step. `-NoBrowser` trims the CEF
  payload.

---

## Suggested order

1. ✅ **Tier 1 (all of it)** — live stats, error surfacing, reconnect, finalizing feedback. Done.
2. ✅ **Tier 2 (all of it)** — Game Capture, Window Capture, Text, Media source. Done.
3. ✅ **Tier 3 (all of it)** — audio monitoring, PTT + sync offset + filter presets,
   studio mode + transitions, global hotkeys, replay buffer. Done.
4. ✅ **Tier 5 (all of it)** — zero-copy GPU preview, fixed the shutdown
   "Double destroy", installer/packaging. Done. **This release is feature-complete.**
5. 🔮 **Tier 4 #14 (YouTube auto-key)** — deferred to a **future release**, not part
   of this build. The flagship "YouTube streaming software" feature when we get there.
