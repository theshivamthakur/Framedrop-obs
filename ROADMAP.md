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
  which re-invokes the existing callbacks. **Reworked into a fully dynamic,
  scene-grouped system with NO default bindings** (nothing fires until the user sets a
  key): the app owns a `Vec<Hotkey>` regenerated from the live scene/source graph, so a
  **show/hide hotkey for every source** and a **mute/unmute hotkey for every audio
  source** are added automatically when a source is created and removed when deleted,
  **grouped by scene** in the Hotkeys settings tab (plus a per-scene "switch to scene"
  and the globals stream/record/replay/PTT). The hook matches chords → `Fire(id)`;
  binds are deduped by chord; bindings persist by stable action key in config.json. See
  the `dynamic-hotkeys` memory.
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

## ✅ Done since feature-complete (this session)

- [x] **Source cropping (modal).** OBS-style edge trim via `SceneItem::set_crop`/`crop`
  (`obs_sceneitem_set_crop`, source-pixel left/top/right/bottom). A **CROP SOURCE** modal
  (number fields seeded from the live item + source size) trims the source; the bounds box
  is shrunk proportionally so it reads as a true trim, not a stretch. Persists in
  `SavedSource.cl/ct/cr/cb`, restored after `set_box`. **Tier 6 #18 makes this interactive.**
- [x] **Media-source audio in the mixer.** A video/media file with audio now gets a
  scene-mixed mixer row (volume + meter + mute) via `App::add_embedded_audio` (channel 0,
  co-deleted via `linked_audio`); restore binds saved volume/mute to the existing
  `ffmpeg_source` instead of recreating it. (`dshow_input` capture-device audio is **not**
  surfaced yet — most webcams have no audio track; revisit if a capture-card use case comes up.)

## ⚠️ Operational gotcha (learned this session)

Do **not** run Framedrop while **Streamlabs / OBS** is open. Both are libobs + obs-browser
(CEF) apps; a second CEF host contends over `libcef.dll` shared GPU/cache state and file
locks, which causes **(a)** all browser sources to render **blank** (local *and* URL) and
**(b)** `os error 5 / access denied` when the build tries to swap `framdrop.exe`. Symptom:
many orphaned `obs-browser-page.exe` processes. Fix: fully exit the other app first.
**TODO:** add a guard in `run-framdrop.ps1` that warns if a Streamlabs/OBS/obs64 process is
running before launch.

## 🟣 Tier 6 — Direct-manipulation UX (NEXT BUILD SESSION)

The mechanics work (crop, interact, per-source actions) but the *interaction model* is
clunky: crop is blind number-entry, every action is a button crammed at the top of the
panel, and browser interact happens inside the cropped/transformed scene rectangle. Make
each one direct.

- [x] **18. Interactive cropping in the preview.** ✅ *Done.* Hold **Alt** and drag a
  selected source's edge/corner grips in the GPU preview to trim live; the dragged edge
  follows the cursor while the opposite edge + on-screen scale stay fixed (so the image
  holds still and only the border trims), and the full uncropped extent is drawn as a dim
  outline during the drag. Implemented in the preview WndProc (`gpu_preview.rs`): Alt
  hit-tests the 8 grips, computes crop in **source px** via an absolute (drift-free)
  mapping, and calls the new `apply_crop_box_raw` (crop trimmed *before* the STRETCH
  bounds, matching the modal's box-shrink invariant `scale = bw / visible_src`). New engine
  helpers `sceneitem_crop_raw` / `sceneitem_source_size_raw` / `apply_crop_box_raw` +
  `PreviewState.crop_outline`; the selection overlay now draws corner + edge-midpoint grips.
  On release the box writes back to the model and `save_scene_collection` runs (crop is read
  live from the item at save). The number-field **Crop** modal stays as the precise-entry
  fallback (now in the right-click menu, #19). *Original spec below.*
  Right now crop is a modal with L/T/R/B
  number fields — you can't *see* what you're trimming. Want OBS-style: hold **Alt** and
  drag a selected source's edge/corner handles directly in the GPU preview to crop live,
  with the cropped-away region shown dimmed/outlined.
  - *Where:* the drag is owned by the GPU preview **child window's WndProc**
    (see #15 / `gpu_preview.rs` + the `gpu-preview-embedding` memory) — the native child
    eats input, so this can't be a Slint pointer handler. Extend the WndProc: when **Alt**
    is held, hit-test the 8 edge/corner handles and, on drag, convert cursor delta (preview
    px → source px via the item's box→source scale, accounting for the existing crop) and
    call `SceneItem::set_crop` live, then sync the model + `save_scene_collection` on release
    (mirror how the move/resize drag drives `apply_box_raw`).
  - *Rendering:* draw the crop guides GPU-side like the existing selection box/handles.
    Remember crop is in **source pixels** trimmed *before* the bounds box, so the math must
    map handle position through both the crop and the box (and the box-shrink-on-trim logic
    from the modal still applies, or switch to STRETCH-free fixed-source-rect during the drag).
  - *Keep* the number-field modal as the precise-entry fallback.
  - *Watch:* `base_res()` canvas coords vs the W/H constants (`canvas-sizing` memory).

- [x] **19. Right-click context menu on a source.** ✅ *Done* (custom themed overlay).
  Each source row opens a themed in-app popup on right-press (Properties, Crop, Interact,
  Toggle Visibility, Toggle Lock, Move Up/Down, Remove). **Important:** the native Slint
  `ContextMenuArea`/`Menu` (muda) was tried first and abandoned — its `activated` callbacks
  never fired here and it can't be themed. The working version is a custom Slint overlay
  (`CtxMenuItem` rows + `TouchArea`), opened from the row's `pointer-event` on
  `PointerEventButton.right` at `absolute-position + mouse`, dismissed by a full-window
  backdrop. It pops up inside the sources panel (below the preview) so it doesn't overlap the
  GPU-preview child window — no `preview-occluded` needed. Top Sources toolbar shrunk to just
  **add** + **delete-selected**. See the `slint-menu-repeater-binding` memory. *Spec below.*
  Today **Interact**, **Crop**,
  Properties, etc. are buttons piled at the top of the Sources panel. Move per-source
  actions into a **right-click context menu on the source-list row** instead. Menu items
  (context-sensitive to the source type): **Properties**, **Filters**, **Interact**
  (browser/interactive only), **Crop**, **Rename**, **Transform → Fit/Center/Reset**,
  **Toggle visible**, **Toggle lock**, **Move up/down (z-order)**, **Remove**. The top
  toolbar can keep only add/delete (or shrink further).
  - *Where:* Slint `ContextMenuArea` / `PopupWindow` on each source `ListView` row in
    `ui.rs`; wire each item to the existing callbacks (`open-props`, `open-crop`,
    `toggle-interact`, etc.) so it's mostly a UI re-layout, not new engine work.
  - *Watch:* a popup overlapping the native GPU preview needs the **`preview-occluded`**
    flag set while open (Win32 airspace — same pattern as the crop/rename modals), or the
    menu will be hidden behind the child window.

- [x] **20. Browser "Interact" opens in a separate window — full, uncropped, untransformed.**
  ✅ *Done.* Right-click a browser → **Interact** now pops the source out into its own
  top-level window (`gpu_preview::InteractWindow`, `WS_CAPTION|WS_SYSMENU`, titled
  "Interact — <name>") with a dedicated `obs_display` rendering just that source full-bleed at
  native size (new `PreviewState.single_source` branch in `preview_draw`, no scene
  crop/transform, no overlay). The window's WndProc forwards all mouse/keyboard straight to
  the source (full client ↔ source, letterboxed via the published `view`). Closing the window
  (or toggling Interact again, or switching/deleting scenes) tears it down via
  `App::clear_interact`; the geo timer polls `interact_close_requested()`. The old in-preview
  input-forwarding path was removed (replaced by this). The scene copy keeps its
  crop/transform untouched. *Original spec below.*
  Clicking **Interact** on a browser source should pop the source out into its **own
  window** showing the source at its **native size with no scene crop/transform applied**,
  so you can click/scroll/type freely (logins, dashboards, web games) without fighting the
  scene rectangle. Currently interact forwards mouse/keyboard from the *scene* preview into
  CEF (`framdrop.rs` ~838), so input lands inside the cropped/scaled box.
  - *Approach:* spawn a top-level Win32 window and render **just that source** into it via a
    dedicated `obs_display` (reuse the `obs_display` embedding from #15 / `gpu_preview.rs`,
    but draw the single source full-bleed at its native `width()`×`height()`, bypassing the
    scene-item box + crop). Forward that window's mouse/keyboard straight to the source via
    the existing `obs_source_send_mouse_*`/`send_key` path (`lib.rs` ~2158). Close returns
    focus to the scene; the scene copy keeps its crop/transform untouched.
    *Lighter alternative if a second `obs_display` is fiddly:* a transient interact-only
    scene containing the source at native size, shown in the popup window.

## 🟤 Tier 7 — Source production toolkit

The compositing power streamers expect: green-screen, color grading, and organizing a busy
scene. Most of these are libobs filters/features already in the loaded plugins — they need
UI + persistence, not new engine plumbing.

- [x] **21. Chroma key (green screen).** ✅ *Done.* `chroma_key_filter` is now offered in the
  filter add-menu for any **video** source. The generic filter-props editor already renders its
  controls: a **Key Color Type** dropdown (green/blue/magenta presets) plus **similarity /
  smoothness / spill / opacity** int sliders and **contrast / brightness / gamma** float
  sliders. Reachable via the new **Filters** item in the right-click context menu (#19), which
  opens the two-pane Filters modal directly for the selected source. The add-menu is now
  **context-sensitive** — video sources see video (effect) filters, audio sources see audio
  filters, via new `Source::has_video()` / `has_audio()` (`obs_source_get_output_flags`).
  Settings persist through the existing `filters_detailed` / `add_filter_with_settings` flow.
  *(Custom key-color picker — an `OBS_PROPERTY_COLOR` — is deferred; the presets cover the
  common green/blue screen case.)*
- [x] **22. Color correction + LUT.** ✅ *Done.* `color_filter` (Color Correction —
  brightness/contrast/gamma/saturation/hue, all float sliders) renders fully through the
  generic filter-props editor. `clut_filter` (Apply LUT) needed a **file path** property, so
  the property model gained **kind 4 (path)**: `source_properties` reads `OBS_PROPERTY_PATH`
  (current value + filter glob), a new `set_source_prop_string` writes it, and the filter-props
  UI shows the current file + a **Browse…** button (`pick-filter-path`, rfd file dialog scoped
  to `.cube`/`.png`). Both filters are in the video add-menu (#21). LUT path persists in the
  filter settings JSON. Also added **Color Key** and **Sharpen** as freebie video filters.
- [x] **23. Image + image-slideshow sources.** ✅ *Done.* `image_source` was already in the
  add-source menu; added **Image Slideshow** (`slideshow`). `obs_source_create("slideshow", …)`
  resolves to the latest registered version — the **mk2 / `slideshow_v2`** implementation
  (same `.id`, `.version = 2`) in this build. New `Engine::create_slideshow_source(name, files)`
  builds the plugin's `files` array (each item keyed `value` = path) plus `slide_time` (8 s),
  `transition` (fade) and `loop`. The add-source flow opens a **folder picker** (`rfd::pick_folder`),
  enumerates+sorts the image files (png/jpg/jpeg/bmp/gif/webp) and feeds them in (no-op on an
  empty folder). Persists/restores through the existing `settings_json` / `create_source_with_json`
  path (the individual paths are stored, so there's no folder re-scan on load).
- [x] **24. Source groups.** ✅ *Done.* Nest sources into a collapsible group that
  moves/resizes/toggles as a unit. **Implemented as a private nested scene** (not raw
  `obs_scene_add_group`): a group is a `create_scene` added to the parent scene as a
  scene-source item with a **full-canvas box → identity transform**, so children keep
  canvas coords and the group item transforms them all at once (reuses the tested
  nested-scene teardown/persistence; avoids obs-group transform-readback). `ItemModel`
  gained `is_group`/`parent`/`collapsed`/`group_scene`; the flat `items` list interleaves a
  group header followed by its children (row index still maps 1:1 to a `SourceRow`, with a
  visual `slot` so collapsed children fold away). Right-click → **Group** / **Ungroup** /
  **Add to <group>** / **Remove from Group**; the header has a collapse chevron, children
  indent. Group-aware z-order (top-level only), `Move Up/Down` (block moves, child-within-
  group), delete (a group deletes its children + private scene), and `duplicate` (groups
  preserved). Persisted via new `SavedSource` `is_group`/`parent`/`collapsed` + reconstructed
  in `build_graph`. *v1 limits: children aren't individually transformable in the preview
  (the group is the transform unit — ungroup to edit a child's box); drag-reorder is off once
  a scene has groups (use Move Up/Down).* See the `source-groups-as-nested-scenes` memory.
- [x] **25. Duplicate source & scene.** ✅ *Done.* Right-click a source → **Duplicate** (a
  group duplicates with its children); a scene row's copy icon → duplicate the whole scene.
  Sources are recreated via `create_source_with_json` + filters under unique "… copy" names
  (shared `recreate_into`); nested scenes get another reference; embedded/linked audio is
  re-linked; scene-dup mirrors standalone-audio membership and preserves groups.
- [x] **26. Align/snap + nudge in the preview.** ✅ *Done.* Dragging/resizing a source in the
  GPU preview **snaps** its edges/center to canvas edges + center and to other sources'
  edges (guide lines published from `refresh`, snap threshold ≈ 8 screen px, in the WndProc).
  **Arrow keys nudge** the selected source 1 px (10 px with Shift) — the preview child takes
  keyboard focus on click and the nudge reuses the drag-commit/persist path. Right-click →
  **Center Horizontally** / **Center Vertically** / **Fit to Screen**. Grouped children's
  group-local boxes are excluded from snap targets.
- [x] **27. Scene collections.** ✅ *Done.* Named **collections** under
  `%APPDATA%/FramDrop/collections/<name>.json`, switchable at runtime. A **collections
  dropdown** above the scene list + **new / duplicate / rename / delete** buttons. Switching
  saves the current collection, **tears down the live graph** (`App::teardown_graph`: stop the
  preview displays, clear the program transition, release scenes/audio in safe order) and
  rebuilds via the shared `build_graph` (the startup load path, extracted). The active
  collection is stored in `config.json` (`active_collection`); a legacy `scenes.json` is
  migrated into "Default" on first run (`ensure_collections`). See the `scene-collections` memory.

## 🔶 Tier 8 — Output, encoding & multi-platform

What turns "sends one RTMP stream" into "I control my broadcast."

- [ ] **28. Virtual Camera output.** Huge for Discord/Zoom/Meet — expose the program feed as
  a system webcam. libobs has the `obs-virtualcam` output (DirectShow/`softcam` on Windows);
  register + start/stop it with a **Start Virtual Camera** button. (Note: the existing
  "Virtual Camera" entry is a `dshow_input` *input* device — this is the opposite direction,
  an *output*.) May require building/registering the virtual-cam DirectShow filter; check the
  rundir like we did for obs-text/obs-transitions (`building-missing-obs-plugins` memory).
- [x] **29. Advanced encoder settings.** ✅ *Done.* The Output tab already had encoder pick /
  rate control / bitrate / CQ / preset / keyframe / output-downscale + FPS; this added the
  rest. The encoder picker is now **dynamically enumerated** via `available_video_encoders`
  (`obs_enum_encoder_types` filtered to H.264, deprecated/internal skipped — so NVENC / QSV /
  AMF / x264 appear as the build offers), stored by **encoder id** (`Settings.encoder_id`, not
  a fixed index). Added **Profile** (high/main/baseline) and **B-frames** (`profile`/`bf` keys
  in `make_video_encoder`, honored across encoders). `EncoderConfig.encoder` now holds the id;
  `encoder_ids()` returns the explicit pick + x264 fallback, or the hardware preference list for
  "auto".
- [x] **30. Multi-platform / multistream.** ✅ *Done.* Stream to several RTMP destinations at
  once. New `Engine::start_multi_streaming(dests, cfg)` builds **one** video + audio encoder and
  **shares** it across N `rtmp_output`s (libobs distributes packets — one encode, many outputs);
  `dests[0]` is the primary (the existing service/key), the rest are extra targets. A secondary
  that fails to start is kept inactive so the others stream on. `MultiStreamer` replaces
  `Streamer`; a `MultiOutputFinalize` stops all outputs, then releases the shared encoders once
  (after every output is gone). UI: a **"+ Add" destinations list** in the Stream settings
  (name / RTMP URL / key / enable), persisted in `config.json` (`stream_targets`, in `%APPDATA%`).
  Per-destination start failures surface in a toast. See the `multistream-output` memory.
- [x] **31. Separate audio tracks + recording polish.** ✅ *Done (core).* **Per-source recording
  tracks** (1–6) via `Source::set_audio_mixers`: each audio source's Properties has track
  buttons; `start_recording(path, cfg, track_mask)` creates one AAC encoder per active track
  (bound to that mixer) so a source on several mixers lands on several VOD tracks (track 1 = the
  stream/main mix, always present). **Pause / Resume recording** (`obs_output_pause`, a button
  that shows while recording). The format picker (mp4/mkv/flv/mov) already existed. *Deferred:
  auto-remux mkv→mp4 and auto file-split by size/time.*
- [x] **32. Auto-configuration wizard.** ✅ *Done.* An **Auto-Configure** button in the Output
  settings opens a wizard: enter upload speed (Mbps) + Quality/Performance, and `auto_configure`
  picks the **best hardware encoder** (`best_encoder_id`: NVENC → QSV → AMF → x264), a CBR
  bitrate (~70% of upload, clamped) and a resolution/FPS the bitrate can sustain (1080p60 …
  720p30), with a downscale filter when output ≠ canvas. It fills the form for review; the
  normal Save persists + reconfigures. (Heuristic, no live bandwidth test.)

## 🟧 Tier 9 — Live production & monitoring

The director's-desk features you reach for *while live*.

- [ ] **33. Fullscreen + source projectors.** *(Future build — deferred.)* Right-click a
  scene/source → **Projector (Fullscreen)** on a chosen monitor, and **Windowed Projector** —
  a borderless top-level window rendering that scene/source via a dedicated `obs_display`
  (reuse #15 / overlaps #20's separate-window work).
- [ ] **34. Multiview.** *(Future build — deferred.)* A grid of all scenes (each a small
  `obs_display`) with the current PROGRAM/PREVIEW highlighted; click a cell to switch/preview.
- [x] **35. Performance / stats dock.** *(Done.)* Floating dock (status-bar **STATS** toggle)
  showing per-process **CPU%** + **memory** (`os_cpu_usage_info_query` / `os_get_proc_resident_size`),
  **free disk** on the recording volume (`os_get_free_disk_space`), **avg frame time**
  (`obs_get_average_frame_time_ns`), **render lag** (`obs_get_lagged_frames` / `obs_get_total_frames`)
  and **encoding lag** (`video_output_get_skipped_frames` / `_total_frames` on `obs_get_video()`),
  plus the live FPS / dropped-frame % / bitrate. Lag rows warn-redden past 5%. System queries
  only run while the dock is open. Required new bindings (`os_*`, `video_output_*`) — see
  `framdrop-obs-sys/{wrapper.h,build.rs}`. GPU% omitted (no portable libobs API; OBS's own
  stats dock doesn't show it either).
- [x] **36. Stinger (video) transitions.** *(Done.)* Third transition kind (Cut/Fade/**Stinger**)
  via `obs_stinger_transition` (`Engine::create_stinger_transition`): plays a video between
  scenes, swapping program at a time-based **transition point** (`tp_type=1`/`transition_point`).
  Toolbar picker gains a file browser (rfd) + swap-point(ms) field; path + point persist in
  the scene collection (`stinger_path`/`stinger_point_ms`). A missing/empty file falls back to
  a plain fade so switching never breaks. obs-transitions module already in the build.
- [ ] **37. Countdown / BRB / clock sources + scene timers.** *(Future build — deferred.)* A
  text-based countdown timer and live clock source (drives "starting soon" / "be right back"
  scenes), and a per-scene auto-switch-after-N-seconds option.

## 🟪 Tier 10 — Platform integration & alerts

The "connected to my community" layer (overlaps the deferred Tier 4 YouTube work).

- [ ] **38. Twitch integration.** Twitch is the #1 streaming platform; OAuth → auto-fetch
  stream key, set **title/category/tags**, read **viewer/follower count** into the status
  bar. Parallels #14 (YouTube). Keys/tokens in `%APPDATA%`, never the repo.
- [ ] **39. Chat dock.** Embed Twitch/YouTube live chat in a side panel — a browser dock
  pointed at the platform's popout-chat URL (reuses the CEF browser already in the build;
  watch the airspace/`preview-occluded` rules and the Streamlabs/CEF conflict note above).
- [ ] **40. Alerts & stream widgets.** Browser-source overlays for follow/sub/donation
  alerts and labels (latest follower, etc.) — either via a Streamlabs/StreamElements widget
  URL (just a browser source preset) or a built-in event listener. Low engine cost, high
  streamer value; do after #38.

## Suggested order

1. ✅ **Tier 1 (all of it)** — live stats, error surfacing, reconnect, finalizing feedback. Done.
2. ✅ **Tier 2 (all of it)** — Game Capture, Window Capture, Text, Media source. Done.
3. ✅ **Tier 3 (all of it)** — audio monitoring, PTT + sync offset + filter presets,
   studio mode + transitions, global hotkeys, replay buffer. Done.
4. ✅ **Tier 5 (all of it)** — zero-copy GPU preview, fixed the shutdown
   "Double destroy", installer/packaging. Done. **This release is feature-complete.**
5. 🟣 **Tier 6 (next build session)** — direct-manipulation UX: #18 interactive crop in the
   preview, #19 right-click per-source context menu, #20 browser interact in a separate
   uncropped window. Start with #19 (UI re-layout, reuses existing callbacks), then #18 and
   #20 (both extend the GPU-preview WndProc / `obs_display`, so do them together).
6. ✅ **Tier 7 (all of it)** — #21 chroma key, #22 color/LUT, #23 image + slideshow,
   #24 source groups, #25 duplicate source/scene, #26 align/snap + nudge, #27 scene
   collections. Done.
7. 🔶 **Tier 8 (output/multi-platform)** — #29 advanced encoder settings, #30 multistream,
   #31 audio tracks + pause/resume, #32 auto-config wizard: **done**. #28 virtual camera
   skipped (user already runs one). Deferred within #31: auto-remux mkv→mp4, auto file-split.
8. 🔶 **Tier 9 (live production)** — #35 stats dock + #36 stinger transitions: **done**.
   #33 projectors, #34 multiview, #37 timers deferred to a future build (per user scope).
9. 🟪 **Tier 10 (platform integration)** — #38 Twitch (with #14 YouTube), #39 chat dock,
   #40 alerts. Highest external-dependency / API surface — do once the core is solid.
10. 🔮 **Tier 4 #14 (YouTube auto-key)** — the flagship YouTube feature; pairs naturally
    with Tier 10 #38 (Twitch) since both are OAuth + broadcast-management.

**Biggest "feels like real streaming software" wins, if picking a few:** #21 chroma key,
#28 virtual camera, #29 advanced encoder settings, #30 multistream, #33 projectors, #35
stats dock, #38 Twitch + #39 chat.
