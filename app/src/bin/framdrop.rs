// SPDX-License-Identifier: GPL-2.0-or-later
//! FramDrop — consolidated app (FRAMEDROP matte theme, detailed layout).
//!
//! Wired to the engine: live preview (with a standby state), dynamic scenes
//! (click to switch / add), a source list with per-source visibility (eye) and
//! lock toggles + select highlight, a +/−/▲/▼ toolbar (add via dropdown, remove,
//! reorder), Start/Stop Recording + Streaming, and a Settings modal (Stream key).
//!
//! Honest placeholders (no backend yet): audio meters + dB + mute/gear, the
//! CPU/fps/dropped status stats, and source types we haven't built plugins for
//! (Browser / Image / Text) — those menu items are inert for now.
//! Icons are drawn as vector Paths (no font-glyph dependency).
//!
//! Run via scripts/run-framdrop.ps1.

// In release builds, link as a Windows GUI app so launching the installed exe
// does NOT pop up a console window. Debug builds keep the console so OBS log
// output is visible during development (run-framdrop.ps1).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Submodules live in the `framdrop/` subdirectory. Because this file is the
// binary's crate root, a plain `mod x;` would be looked up as a sibling in
// `src/bin/` (where each loose .rs becomes its own binary target), so each
// module path is pinned explicitly into the subdirectory.
#[path = "framdrop/auth.rs"]
mod auth;
#[path = "framdrop/config.rs"]
mod config;
#[path = "framdrop/gpu_preview.rs"]
mod gpu_preview;
#[path = "framdrop/hotkeys.rs"]
mod hotkeys;
#[path = "framdrop/model.rs"]
mod model;
#[path = "framdrop/scenes.rs"]
mod scenes;
#[path = "framdrop/tip.rs"]
mod tip;
#[path = "framdrop/ui.rs"]
mod ui;
#[path = "framdrop/view.rs"]
mod view;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use framdrop_engine::{Engine, Preview, Transition, VideoConfig, Volmeter};
use slint::{Image, Model, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};

use config::*;
use model::*;
use scenes::*;
use ui::*;
use view::*;

const W: u32 = 1280;
const H: u32 = 720;
// Preview is downscaled from the canvas to keep per-frame copy/upload cheap
// (smoother dragging). Transform math stays in canvas (W,H) coords.
const PREVIEW_W: u32 = 960;
const PREVIEW_H: u32 = 540;
const VIDEO_KBPS: i64 = 8000;
const YT_INGEST: &str = "rtmp://a.rtmp.youtube.com/live2";

const INTER_TTF: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/Inter.ttf"));

/// The built-in source kinds offered by the "Add Source" picker:
/// (id, display name, description, icon stroke-path, category). `id` is what
/// [`add_source_kind`] dispatches on; categories drive the picker's sidebar
/// ("standard" / "devices" / "general"). Scenes are listed separately (dynamic).
const SOURCE_CATALOG: &[(&str, &str, &str, &str, &str)] = &[
    ("display", "Display Capture", "Capture your entire monitor.",
        "M3 5h18v12H3z M9 21h6 M12 17v4", "standard"),
    ("window", "Window Capture", "Capture a specific application window.",
        "M3 5h18v14H3z M3 9h18 M6 7h.01 M9 7h.01", "standard"),
    ("game", "Game Capture", "High-performance capture for 3D games.",
        "M7 8h10a4 4 0 014 4 4 4 0 01-4 4 3 3 0 01-2-1l-1-1H9l-1 1a3 3 0 01-2 1 4 4 0 01-4-4 4 4 0 014-4z M7 11v3 M5.5 12.5h3 M15 11.5v.01 M17 13.5v.01", "standard"),
    ("video", "Video Capture Device", "Webcams, capture cards, or cameras.",
        "M3 8h11v8H3z M14 10l6-2v8l-6-2", "devices"),
    ("image", "Image", "Display static images (PNG, JPG, GIF).",
        "M3 5h18v14H3z M7 14l3-3 4 4 4-5", "general"),
    ("slideshow", "Image Slideshow", "Cycle a folder of images (overlays, sponsors).",
        "M5 7h11v10H5z M18 9h2v8h-12 M9 12l2-2 2 2 2-3", "general"),
    ("media", "Media Source", "Play local video/audio files (MP4, MP3).",
        "M4 4h16v16H4z M10 9l5 3-5 3z", "general"),
    ("text", "Text", "Custom text with styling and fonts.",
        "M5 6h14 M12 6v12 M9 18h6", "general"),
    ("color", "Color Source", "A solid color background block.",
        "M5 5h14v14H5z", "general"),
    ("browser", "Browser Source", "Web pages and interactive HTML overlays.",
        "M12 3a9 9 0 100 18 9 9 0 000-18z M3 12h18 M12 3c-3 3-3 15 0 18 M12 3c3 3 3 15 0 18", "general"),
    ("tip", "Tip Overlay", "UPI tip alerts via the FramDrop companion app.",
        "M12 3a9 9 0 100 18 9 9 0 000-18z M12 7v10 M9.5 14.5a2.5 2.5 0 002.5 2 2 2 0 000-4 2 2 0 010-4 2.5 2.5 0 012.5 2", "general"),
];

/// Source-name prefix that marks a Tip Overlay (a browser source pointed at the local
/// tip server). Used to gate the "Tip Settings" context-menu item and to re-open the
/// Tip Jar config for the right source.
pub(crate) const TIP_SOURCE_PREFIX: &str = "Tip Overlay";

/// Icon for a nested-scene entry in the picker.
const SCENE_ICON: &str = "M4 6h16v12H4z M4 10h16";

/// Build the filtered picker rows from the catalog + existing scenes, honoring the
/// active category and search text, and push them (with the count + reset selection)
/// into the UI. The scene currently being edited is omitted so it can't nest itself.
fn refresh_add_rows(ui: &AppWindow, app: &App) {
    let cat = app.add_category.as_str();
    let q = app.add_search.to_lowercase();
    let mut rows: Vec<AddSrcRow> = Vec::new();
    if cat != "scenes" {
        for (id, name, desc, d, c) in SOURCE_CATALOG {
            if cat != "all" && cat != *c { continue; }
            if !q.is_empty()
                && !name.to_lowercase().contains(&q)
                && !desc.to_lowercase().contains(&q) { continue; }
            rows.push(AddSrcRow {
                id: SharedString::from(*id), name: SharedString::from(*name),
                desc: SharedString::from(*desc), d: SharedString::from(*d), is_scene: false,
            });
        }
    }
    if cat == "all" || cat == "scenes" {
        let edit = app.edit_idx();
        for (i, s) in app.scenes.iter().enumerate() {
            if i == edit { continue; } // a scene can't be nested into itself
            if !q.is_empty() && !s.name.to_lowercase().contains(&q) { continue; }
            rows.push(AddSrcRow {
                id: SharedString::from(s.name.as_str()),
                name: SharedString::from(s.name.as_str()),
                desc: SharedString::from("Existing scene"),
                d: SharedString::from(SCENE_ICON), is_scene: true,
            });
        }
    }
    let count = rows.len();
    ui.set_add_rows(std::rc::Rc::new(VecModel::from(rows)).into());
    ui.set_add_count(SharedString::from(
        format!("{count} item{}", if count == 1 { "" } else { "s" }).as_str(),
    ));
    ui.set_add_selected(-1);
    ui.set_add_sel_name(SharedString::from("No source selected"));
    ui.set_add_sel_cat(SharedString::from("—"));
    ui.set_add_can_add(false);
}

/// Start a local recording with the current encoder + track config. Shared by the
/// Record button and the "Start recording?" confirm; shows a toast on failure.
fn begin_recording(app: &mut App, ui: &AppWindow) {
    let path = format!("{}/framdrop_rec_{}.{}", app.rec_dir, timestamp(), app.rec_format);
    let cfg = app.enc.clone();
    let mask = app.recording_track_mask();
    match app.engine.start_recording(&path, &cfg, mask) {
        Ok(rec) => {
            app.recording = Some(rec);
            app.record_start = Some(Instant::now());
            app.last_rec_bytes = 0;
        }
        Err(e) => show_toast(ui, app, &format!("Recording failed: {e}"), true),
    }
}

/// Go live to the primary destination plus every enabled extra target (#30) — one
/// encode, several RTMP outputs — optionally kicking off a paired recording. Shared
/// by the Stream button and the "Start streaming?" confirm. Opens Settings if no
/// stream key is set; shows a toast on failure.
fn begin_streaming(app: &mut App, ui: &AppWindow) {
    let server = ui.get_rtmp_server().to_string();
    let key = ui.get_stream_key().to_string();
    if key.trim().is_empty() {
        ui.set_show_settings(true);
        return;
    }
    let cfg = app.enc.clone();
    let mut dests = vec![framdrop_engine::StreamDest { name: "Primary".into(), server, key }];
    for t in load_settings().stream_targets.iter()
        .filter(|t| t.enabled && !t.key.trim().is_empty() && !t.server.trim().is_empty())
    {
        dests.push(framdrop_engine::StreamDest {
            name: if t.name.trim().is_empty() { t.server.clone() } else { t.name.clone() },
            server: t.server.clone(), key: t.key.clone(),
        });
    }
    match app.engine.start_multi_streaming(&dests, &cfg) {
        Ok(s) => {
            // Warn if a secondary destination didn't start.
            let failed: Vec<String> = (1..s.names().len())
                .filter(|&i| !s.started(i))
                .map(|i| s.names()[i].clone()).collect();
            if !failed.is_empty() {
                show_toast(ui, app, &format!("Some destinations didn't start: {}", failed.join(", ")), true);
            }
            app.streaming = Some(s);
            app.stream_start = Some(Instant::now());
            app.last_stream_bytes = 0;
            // Optionally start a recording at the same time.
            if app.auto_record && app.recording.is_none() {
                begin_recording(app, ui);
            }
        }
        Err(e) => show_toast(ui, app, &format!("Stream failed: {e}"), true),
    }
}

/// Make sure the tip sidecar is running (on a free port) for the current scenes and
/// re-point every Tip Overlay browser source at the live overlay URL. The port saved
/// in the scene collection can be stale — 8081 (or last session's port) may be taken
/// this run — so without this the overlay/QR would target a dead or wrong port until
/// the source is re-added. Persists the resolved port. Call once at startup when a
/// tip source exists.
fn ensure_tip_server(app: &mut App) {
    let mut s = load_settings();
    if s.tip_token.trim().is_empty() { s.tip_token = tip::gen_token(); }
    let port = match tip::ensure_running(&s.tip_token, &s.tip_upi, s.tip_port) {
        Ok(p) => p,
        Err(e) => { eprintln!("tip server: {e}"); return; }
    };
    s.tip_port = port;
    save_settings(&s);
    let url = tip::overlay_url();
    for sc in &app.scenes {
        for it in &sc.items {
            if it.name.starts_with(TIP_SOURCE_PREFIX) {
                it._source.set_string("url", &url);
                it._source.refresh_browser();
            }
        }
    }
}

/// Add a built-in source of the given kind to the scene currently being edited,
/// inserting it at the front of the z-order (OBS convention: list index 0 = front).
/// File-backed kinds (media/image) open a file picker, the slideshow opens a
/// folder picker; all no-op if cancelled or (slideshow) the folder has no images.
fn add_source_kind(app: &mut App, kind: &str) {
    let a = app.edit_idx();
    let before = app.scenes[a].items.len();
    let full = (0.0_f32, 0.0_f32, app.canvas_w as f32, app.canvas_h as f32);
    if kind == "display" {
        let n = app.scenes[a].items.len() + 1;
        let name = format!("Display Capture {n}");
        let src = app.engine.create_display_capture(&name);
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        item.set_box(full.0, full.1, full.2, full.3);
        app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: None, is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
        app.selected = 0;
    } else if kind == "window" {
        let n = app.scenes[a].items.len() + 1;
        let name = format!("Window Capture {n}");
        let src = app.engine.create_window_capture(&name); // capture_audio on → scene-mixed
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        item.set_box(full.0, full.1, full.2, full.3);
        let linked = app.add_embedded_audio(src, &name);
        app.scenes[a].items.insert(0, ItemModel { name: name.clone(), item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: Some(linked), is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
        app.selected = 0;
    } else if kind == "game" {
        let n = app.scenes[a].items.len() + 1;
        let name = format!("Game Capture {n}");
        let src = app.engine.create_game_capture(&name); // capture_audio on → scene-mixed, auto-synced
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        item.set_box(full.0, full.1, full.2, full.3);
        let linked = app.add_embedded_audio(src, &name);
        app.scenes[a].items.insert(0, ItemModel { name: name.clone(), item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: Some(linked), is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
        app.selected = 0;
    } else if kind == "video" {
        let n = app.scenes[a].items.len() + 1;
        let name = format!("Virtual Camera {n}");
        let src = app.engine.create_video_capture(&name);
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        let (bx, by, bw, bh) = (320.0, 180.0, 640.0, 360.0);
        item.set_box(bx, by, bw, bh);
        app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx, by, bw, bh, linked_audio: None, is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
        app.selected = 0;
    } else if kind == "text" {
        let n = app.scenes[a].items.len() + 1;
        let name = format!("Text {n}");
        let src = app.engine.create_text_source(&name, "Sample Text");
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        let (bx, by, bw, bh) = (200.0, 120.0, 760.0, 160.0);
        item.set_box(bx, by, bw, bh);
        app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx, by, bw, bh, linked_audio: None, is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
        app.selected = 0;
    } else if kind == "browser" {
        let n = app.scenes[a].items.len() + 1;
        let name = format!("Browser Source {n}");
        let src = app.engine.create_browser_source(&name, "https://obsproject.com", 1280, 720);
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        item.set_box(full.0, full.1, full.2, full.3);
        app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: None, is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
        app.selected = 0;
    } else if kind == "tip" {
        // UPI Tip Overlay (#40): a browser source pointed at the bundled tip server's
        // overlay. Launch the sidecar (lazily, generating + persisting a pairing token
        // on first use), then add the transparent full-canvas overlay. The Tip Jar
        // config (UPI + pairing QR) is opened by the caller after this returns.
        let mut s = load_settings();
        if s.tip_token.trim().is_empty() {
            s.tip_token = tip::gen_token();
        }
        // Start the sidecar on a free port (the default 8081 may be taken) and persist
        // the chosen port so the overlay URL + pairing QR stay consistent.
        match tip::ensure_running(&s.tip_token, &s.tip_upi, s.tip_port) {
            Ok(p) => s.tip_port = p,
            Err(e) => eprintln!("tip server: {e}"),
        }
        save_settings(&s);
        let n = app.scenes[a].items.len() + 1;
        let name = format!("{TIP_SOURCE_PREFIX} {n}");
        let src = app.engine.create_browser_source(&name, &tip::overlay_url(), app.canvas_w, app.canvas_h);
        // The overlay plays a coin/alert sound on each tip. Reroute the page audio
        // into OBS so it's captured into the stream/recording (and gets a mixer
        // fader), and monitor it so the streamer hears the alert locally too.
        src.set_bool("reroute_audio", true);
        src.set_monitoring_type(2); // monitor + output
        let linked = app.add_embedded_audio(src, &name);
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        item.set_box(full.0, full.1, full.2, full.3);
        app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: Some(linked), is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
        app.selected = 0;
    } else if kind == "media" {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Media", &["mp4", "mkv", "mov", "webm", "avi", "flv", "ts", "m4v", "mp3", "aac", "m4a", "wav", "ogg"])
            .pick_file()
        {
            let p = path.to_string_lossy().to_string();
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Media Source {n}");
            let src = app.engine.create_media_source(&name, &p);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            item.set_box(full.0, full.1, full.2, full.3);
            // A video/media file carries audio: surface it in the mixer (scene-mixed,
            // so it follows the clip's playback) so its volume is adjustable (#3-style).
            let linked = app.add_embedded_audio(src, &name);
            app.scenes[a].items.insert(0, ItemModel { name: name.clone(), item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: Some(linked), is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
            app.selected = 0;
        }
    } else if kind == "image" {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Images", &["png", "jpg", "jpeg", "bmp", "gif", "webp"])
            .pick_file()
        {
            let p = path.to_string_lossy().to_string();
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Image {n}");
            let src = app.engine.create_image_source(&name, &p);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            let (bx, by, bw, bh) = (240.0, 135.0, 800.0, 450.0);
            item.set_box(bx, by, bw, bh);
            app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx, by, bw, bh, linked_audio: None, is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
            app.selected = 0;
        }
    } else if kind == "slideshow" {
        // Pick a folder and enumerate its image files (sorted) into one slideshow
        // source. The slideshow plugin stores the individual paths, so persistence
        // is automatic via settings_json — no folder re-scan on restore.
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            const EXTS: &[&str] = &["png", "jpg", "jpeg", "bmp", "gif", "webp"];
            let mut files: Vec<String> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension()
                    .and_then(|x| x.to_str())
                    .map(|x| EXTS.contains(&x.to_lowercase().as_str()))
                    .unwrap_or(false))
                .map(|p| p.to_string_lossy().to_string())
                .collect();
            files.sort();
            if !files.is_empty() {
                let n = app.scenes[a].items.len() + 1;
                let name = format!("Slideshow {n}");
                let src = app.engine.create_slideshow_source(&name, &files);
                let item = app.engine.scene_add(&app.scenes[a].scene, &src);
                item.set_box(full.0, full.1, full.2, full.3);
                app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: None, is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
                app.selected = 0;
            }
        }
    } else if kind == "color" {
        let color = PALETTE[(app.color_n as usize) % PALETTE.len()];
        app.color_n += 1; let name = format!("Color {}", app.color_n);
        let src = app.engine.create_color_source(&name, color, 480, 320);
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        let off = (app.color_n as f32) * 40.0;
        let (bx, by, bw, bh) = (80.0 + off, 80.0 + off, 480.0, 320.0);
        item.set_box(bx, by, bw, bh);
        app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx, by, bw, bh, linked_audio: None, is_group: false, parent: None, collapsed: false, group_scene: None, _source: src });
        app.selected = 0;
    }
    // #3: every audio-capable source gets a mixer entry. Some kinds wire their own
    // embedded audio above (window/game/media); for the rest (browser, webcam,
    // display-with-audio, …) surface it here so its volume is adjustable. Sources
    // that produce no audio — text, image, color, slideshow — report `has_audio()`
    // false and are naturally skipped.
    if app.scenes[a].items.len() > before {
        let needs_audio = {
            let it = &app.scenes[a].items[0];
            it.linked_audio.is_none() && it._source.has_audio()
        };
        if needs_audio {
            let src = app.scenes[a].items[0]._source;
            let name = app.scenes[a].items[0].name.clone();
            let linked = app.add_embedded_audio(src, &name);
            app.scenes[a].items[0].linked_audio = Some(linked);
        }
    }
    // Record for undo only if an item was actually added (some kinds open a file
    // picker that may be cancelled). New sources insert at the front (index 0).
    if app.scenes[a].items.len() > before {
        let src = app.scenes[a].items[0]._source.as_raw();
        push_undo(app, UndoOp::AddSource { scene: a, src });
    }
}

/// Nest an existing scene (by name) as a source in the scene being edited — OBS's
/// "add existing scene". The nested item aliases the other scene's source; it must
/// be detached with `SceneItem::remove` only (see [`framdrop_engine::Scene::as_source`]),
/// which the delete paths handle by skipping `release_source` for `scene`-type items.
fn add_scene_source(app: &mut App, scene_name: &str) {
    let a = app.edit_idx();
    // Resolve the target scene; never nest a scene into itself.
    let nested = match app.scenes.iter().position(|s| s.name == scene_name) {
        Some(i) if i != a => app.scenes[i].scene,
        _ => return,
    };
    let src = nested.as_source();
    let item = app.engine.scene_add(&app.scenes[a].scene, &src);
    let full = (0.0_f32, 0.0_f32, app.canvas_w as f32, app.canvas_h as f32);
    item.set_box(full.0, full.1, full.2, full.3);
    app.scenes[a].items.insert(0, ItemModel {
        name: scene_name.to_string(), item, locked: false,
        bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: None,
        is_group: false, parent: None, collapsed: false, group_scene: None, _source: src,
    });
    app.selected = 0;
    push_undo(app, UndoOp::AddSource { scene: a, src: src.as_raw() });
}

/// Everything needed to recreate one scene item in another scene (#25 duplicate,
/// and undo of a delete). `scene_src` is only meaningful for nested-scene items
/// (`type_id == "scene"`), where the copy re-references the same scene source
/// rather than cloning it.
pub(crate) struct ItemDesc {
    name: String,
    type_id: String,
    settings: String,
    filters: Vec<framdrop_engine::FilterSnapshot>,
    bx: f32, by: f32, bw: f32, bh: f32,
    crop: (i32, i32, i32, i32),
    visible: bool,
    locked: bool,
    linked: bool,
    // Audio mixer state (#3/#31). Volume, mute, sync offset and track-routing mask
    // live on the obs_source itself, NOT in its settings JSON, so they must be
    // captured/restored explicitly or an undone delete (or a duplicate) comes back
    // at the default 0 dB / unmuted / track 1.
    volume: f32,
    muted: bool,
    sync_offset_ms: i64,
    audio_mixers: u32,
    // Source groups (#24): is_group marks a group header; parent names the group
    // this item belongs to (children); collapsed is the group's UI state.
    is_group: bool,
    parent: Option<String>,
    collapsed: bool,
    scene_src: framdrop_engine::Source,
}

/// Snapshot a scene item's full state for duplication.
fn snapshot_item(it: &ItemModel) -> ItemDesc {
    ItemDesc {
        name: it.name.clone(),
        type_id: it._source.type_id(),
        settings: it._source.settings_json(),
        filters: it._source.filters_detailed(),
        bx: it.bx, by: it.by, bw: it.bw, bh: it.bh,
        crop: it.item.crop(),
        visible: it.item.is_visible(),
        locked: it.locked,
        linked: it.linked_audio.is_some(),
        volume: it._source.volume(),
        muted: it._source.muted(),
        sync_offset_ms: it._source.sync_offset_ms(),
        audio_mixers: it._source.audio_mixers(),
        is_group: it.is_group,
        parent: it.parent.clone(),
        collapsed: it.collapsed,
        scene_src: it._source,
    }
}

/// Whether `name` is already used by a scene, scene item, or audio source. libobs
/// source names share one global namespace, so a duplicate must get a fresh name.
fn name_taken(app: &App, name: &str) -> bool {
    app.scenes.iter().any(|s| s.name == name || s.items.iter().any(|it| it.name == name))
        || app.audio.iter().any(|a| a.name == name)
}

/// A unique source/scene name based on `base` ("X copy", "X copy 2", …).
fn unique_name(app: &App, base: &str) -> String {
    let first = format!("{base} copy");
    if !name_taken(app, &first) { return first; }
    let mut n = 2;
    loop {
        let cand = format!("{base} copy {n}");
        if !name_taken(app, &cand) { return cand; }
        n += 1;
    }
}

/// Create an independent copy of standalone audio source `audio_idx` — a fresh
/// source capturing the same device, with its OWN volume/mute/monitoring — and
/// return its new index in `app.audio`. Used so each scene gets a separate mic /
/// desktop entry instead of sharing one source (whose volume would then be
/// "universal" across every scene). Returns None for an embedded or missing source.
fn clone_standalone_audio(app: &mut App, audio_idx: usize) -> Option<usize> {
    let (type_id, settings, base, volume, muted, mixers, monitor, sync) = {
        let a = app.audio.get(audio_idx)?;
        if a.embedded { return None; }
        let s = a.source;
        (s.type_id(), s.settings_json(), a.name.clone(),
         s.volume(), s.muted(), s.audio_mixers(), s.monitoring_type(), s.sync_offset_ms())
    };
    // Derive a clean root ("Mic / Aux 2" → "Mic / Aux") so repeated copies read
    // naturally, then find the lowest free "<root> N" (N starts at 2).
    let root = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ').to_string();
    let root = if root.is_empty() { base.clone() } else { root };
    let mut n = 2;
    let name = loop {
        let cand = format!("{root} {n}");
        if !name_taken(app, &cand) { break cand; }
        n += 1;
    };
    let src = app.engine.create_source_with_json(&type_id, &name, &settings);
    src.set_volume(volume);
    src.set_muted(muted);
    src.set_audio_mixers(mixers);
    src.set_monitoring_type(monitor);
    src.set_sync_offset_ms(sync);
    let meter = Volmeter::new(&src);
    app.audio.push(AudioModel { name, source: src, embedded: false, meter, ptt: false });
    Some(app.audio.len() - 1)
}

/// Re-sync libobs z-order to the list order for scene `i` (list index 0 = front).
/// Only top-level entries (groups + ungrouped sources) are ordered in the parent
/// scene; group children keep their own order inside their sub-scene (#24).
fn resync_zorder(app: &App, i: usize) {
    let top: Vec<framdrop_engine::SceneItem> =
        app.scenes[i].items.iter().filter(|it| it.parent.is_none()).map(|it| it.item).collect();
    let n = top.len();
    for (k, it) in top.iter().enumerate() {
        it.set_order_position((n - 1 - k) as i32);
    }
}

/// The flat-list range `[start, end)` covering the item at `i` plus, if it's a
/// group, its trailing children block (#24).
fn block_range(items: &[ItemModel], i: usize) -> (usize, usize) {
    if items[i].is_group {
        let name = items[i].name.clone();
        let mut end = i + 1;
        while end < items.len() && items[end].parent.as_deref() == Some(name.as_str()) {
            end += 1;
        }
        (i, end)
    } else {
        (i, i + 1)
    }
}

/// A name for a recreated source/scene. For duplication (`keep_names == false`) a
/// source always gets a fresh "X copy" name; for undo of a delete (`keep_names ==
/// true`) the original name is reused when it's free again (it usually is, since the
/// delete released it), else it falls back to a unique name.
fn pick_name(app: &App, base: &str, keep_names: bool) -> String {
    if keep_names && !name_taken(app, base) { base.to_string() } else { unique_name(app, base) }
}

/// Recreate a forward-ordered slice of item descriptors into scene `dst`, appending
/// to its list (#24/#25). Groups are recreated and their children re-parented into
/// the new group; leaves/nested-scenes mirror the load path. With `keep_names`,
/// recreated sources reuse their original names where free (undo of a delete);
/// otherwise they get fresh "X copy" names (duplicate). The caller resyncs z-order.
fn recreate_into(app: &mut App, dst: usize, descs: &[ItemDesc], keep_names: bool) {
    use std::collections::HashMap;
    // old group name → (new private group scene, new group name)
    let mut gmap: HashMap<String, (framdrop_engine::Scene, String)> = HashMap::new();
    for d in descs {
        let scene = app.scenes[dst].scene;
        if d.is_group {
            // A group is a private nested scene added to the parent scene as a
            // scene-source item (full-canvas box → identity transform). Its children
            // are recreated into the private scene below.
            let gname = pick_name(app, &d.name, keep_names);
            let priv_scene = app.engine.create_scene(&gname);
            let gsrc = priv_scene.as_source();
            let gitem = app.engine.scene_add(&scene, &gsrc);
            gitem.set_box(d.bx, d.by, d.bw, d.bh);
            gitem.set_visible(d.visible);
            gitem.set_locked(d.locked);
            app.scenes[dst].items.push(ItemModel {
                name: gname.clone(), item: gitem, locked: d.locked,
                bx: d.bx, by: d.by, bw: d.bw, bh: d.bh, linked_audio: None,
                is_group: true, parent: None, collapsed: d.collapsed,
                group_scene: Some(priv_scene), _source: gsrc,
            });
            gmap.insert(d.name.clone(), (priv_scene, gname));
            continue;
        }
        // A child is recreated INTO its group's private scene; everything else into
        // the parent scene.
        let (target_scene, new_parent) = match d.parent.as_ref().and_then(|p| gmap.get(p)) {
            Some((ps, gn)) => (*ps, Some(gn.clone())),
            None => (scene, None),
        };
        let (item, src, linked, name) = if d.type_id == "scene" {
            let item = app.engine.scene_add(&target_scene, &d.scene_src);
            (item, d.scene_src, None, d.scene_src.name())
        } else {
            let name = pick_name(app, &d.name, keep_names);
            let src = app.engine.create_source_with_json(&d.type_id, &name, &d.settings);
            for f in &d.filters { src.add_filter_with_settings(&f.type_id, &f.name, &f.settings); }
            let item = app.engine.scene_add(&target_scene, &src);
            let linked = if d.linked { Some(app.add_embedded_audio(src, &name)) } else { None };
            // Restore audio mixer state (volume/mute/sync/track mask). These live on
            // the obs_source, not in `settings`, so without this an undone delete or a
            // duplicate would reset to 0 dB / unmuted / track 1. Set the track mask
            // last: add_embedded_audio above forces it to 1.
            src.set_volume(d.volume);
            src.set_muted(d.muted);
            src.set_sync_offset_ms(d.sync_offset_ms);
            src.set_audio_mixers(d.audio_mixers);
            (item, src, linked, name)
        };
        item.set_box(d.bx, d.by, d.bw, d.bh);
        item.set_crop(d.crop.0, d.crop.1, d.crop.2, d.crop.3);
        item.set_visible(d.visible);
        item.set_locked(d.locked);
        app.scenes[dst].items.push(ItemModel {
            name, item, locked: d.locked,
            bx: d.bx, by: d.by, bw: d.bw, bh: d.bh,
            linked_audio: linked, is_group: false, parent: new_parent, collapsed: false, group_scene: None, _source: src,
        });
    }
}

/// Duplicate the scene item at `idx` (in the scene being edited), selecting the
/// copy (#25). A group duplicates with all its children; group children themselves
/// aren't duplicated standalone (#24). Nested scenes get another reference.
fn duplicate_source(app: &mut App, idx: usize) {
    app.undo.clear(); // not individually invertible yet — reset the undo history
    let a = app.edit_idx();
    match app.scenes[a].items.get(idx) {
        Some(it) if it.parent.is_none() => {}
        _ => return, // out of range, or a group child (not duplicated on its own)
    }
    let (start, end) = block_range(&app.scenes[a].items, idx);
    let descs: Vec<ItemDesc> = app.scenes[a].items[start..end].iter().map(snapshot_item).collect();
    let first_new = app.scenes[a].items.len();
    recreate_into(app, a, &descs, false);
    resync_zorder(app, a);
    app.selected = first_new;
}

/// Duplicate the scene at `idx`: a new scene with copies of every item (fresh
/// sources under unique names), groups preserved, and the same standalone-audio
/// membership (#25).
fn duplicate_scene(app: &mut App, idx: usize) {
    if idx >= app.scenes.len() { return; }
    app.undo.clear(); // not individually invertible yet — reset the undo history
    let base = app.scenes[idx].name.clone();
    let new_name = unique_name(app, &base);
    let sc = app.engine.create_scene(&new_name);
    app.scenes.push(SceneModel { name: new_name, scene: sc, items: Vec::new(), audio: Vec::new() });
    let dst = app.scenes.len() - 1;
    let descs: Vec<ItemDesc> = app.scenes[idx].items.iter().map(snapshot_item).collect();
    recreate_into(app, dst, &descs, false);
    resync_zorder(app, dst);
    // Mirror standalone-audio membership so the copy is audible like the original.
    let audio_srcs: Vec<usize> = app.scenes[idx].audio.iter().map(|m| m.src).collect();
    for raw in audio_srcs {
        if let Some(ai) = app.audio.iter().position(|a| a.source.as_raw() == raw) {
            app.add_audio_member(dst, ai);
        }
    }
    // Jump to the new scene so the user sees the copy.
    app.selected = 0;
    if app.studio_mode { app.preview_idx = dst; } else { app.go_to_program(dst); }
    app.sync_preview_showing();
}

// --- source groups (#24) ---

/// Detach the scene item at `items[item_idx]` from scene `scene_idx`'s graph and
/// re-add its source to `target`, preserving transform/crop/visibility/lock.
/// Returns the new SceneItem; the caller updates the model's `item`/`parent`.
fn move_source_to_scene(
    app: &mut App, scene_idx: usize, item_idx: usize, target: framdrop_engine::Scene,
) -> framdrop_engine::SceneItem {
    let (src, bx, by, bw, bh, vis, lock, crop) = {
        let it = &app.scenes[scene_idx].items[item_idx];
        (it._source, it.bx, it.by, it.bw, it.bh, it.item.is_visible(), it.locked, it.item.crop())
    };
    app.scenes[scene_idx].items[item_idx].item.remove();
    let ni = app.engine.scene_add(&target, &src);
    ni.set_box(bx, by, bw, bh);
    ni.set_crop(crop.0, crop.1, crop.2, crop.3);
    ni.set_visible(vis);
    ni.set_locked(lock);
    ni
}

/// Group the top-level source at `idx` into a new group (#24): create a private
/// nested scene (full-canvas box → identity transform), move the source into it,
/// and insert a group header before it. No-op for a group or an already-grouped item.
fn group_selected(app: &mut App, idx: usize) {
    let a = app.edit_idx();
    match app.scenes[a].items.get(idx) {
        Some(it) if !it.is_group && it.parent.is_none() => {}
        _ => return,
    }
    app.undo.clear(); // not individually invertible yet — reset the undo history
    let mut n = 1;
    while name_taken(app, &format!("Group {n}")) { n += 1; }
    let gname = format!("Group {n}");
    let priv_scene = app.engine.create_scene(&gname);
    let parent_scene = app.scenes[a].scene;
    let gsrc = priv_scene.as_source();
    let gitem = app.engine.scene_add(&parent_scene, &gsrc);
    let (cw, ch) = (app.canvas_w as f32, app.canvas_h as f32);
    gitem.set_box(0.0, 0.0, cw, ch);
    // Move the source from the parent scene into the private group scene.
    let new_child = move_source_to_scene(app, a, idx, priv_scene);
    {
        let child = &mut app.scenes[a].items[idx];
        child.item = new_child;
        child.parent = Some(gname.clone());
    }
    app.scenes[a].items.insert(idx, ItemModel {
        name: gname, item: gitem, locked: false,
        bx: 0.0, by: 0.0, bw: cw, bh: ch, linked_audio: None,
        is_group: true, parent: None, collapsed: false,
        group_scene: Some(priv_scene), _source: gsrc,
    });
    app.selected = idx;
    resync_zorder(app, a);
}

/// Dissolve the group header at `idx` (#24): move every child back into the parent
/// scene (restoring its stored transform) and release the private group scene.
fn ungroup_group(app: &mut App, idx: usize) {
    let a = app.edit_idx();
    let gname = match app.scenes[a].items.get(idx) {
        Some(it) if it.is_group => it.name.clone(),
        _ => return,
    };
    app.undo.clear(); // not individually invertible yet — reset the undo history
    let priv_scene = app.scenes[a].items[idx].group_scene;
    let parent_scene = app.scenes[a].scene;
    let mut k = idx + 1;
    while k < app.scenes[a].items.len()
        && app.scenes[a].items[k].parent.as_deref() == Some(gname.as_str())
    {
        let ni = move_source_to_scene(app, a, k, parent_scene);
        let it = &mut app.scenes[a].items[k];
        it.item = ni;
        it.parent = None;
        k += 1;
    }
    let gitem = app.scenes[a].items[idx].item;
    gitem.remove();
    if let Some(ps) = priv_scene { app.engine.release_scene(&ps); }
    app.scenes[a].items.remove(idx);
    app.selected = idx.min(app.scenes[a].items.len().saturating_sub(1));
    resync_zorder(app, a);
}

/// Move the top-level source at `idx` into the existing group named `group` (#24).
fn add_to_group(app: &mut App, idx: usize, group: &str) {
    let a = app.edit_idx();
    let gpos = match app.scenes[a].items.iter().position(|it| it.is_group && it.name == group) {
        Some(p) => p,
        None => return,
    };
    match app.scenes[a].items.get(idx) {
        Some(it) if !it.is_group && it.parent.is_none() => {}
        _ => return,
    }
    app.undo.clear(); // not individually invertible yet — reset the undo history
    let priv_scene = match app.scenes[a].items[gpos].group_scene { Some(s) => s, None => return };
    let ni = move_source_to_scene(app, a, idx, priv_scene);
    let mut m = app.scenes[a].items.remove(idx);
    m.item = ni;
    m.parent = Some(group.to_string());
    // Insert just after the group's existing children block (indices may have shifted).
    let gpos = app.scenes[a].items.iter().position(|it| it.is_group && it.name == group).unwrap();
    let (_, end) = block_range(&app.scenes[a].items, gpos);
    app.scenes[a].items.insert(end, m);
    app.selected = end;
    resync_zorder(app, a);
}

/// Multi-select grouping (#24): act on the marked set (raw source ptrs) in the
/// edited scene. With exactly one marked group + ≥1 marked top-level leaf, the
/// leaves are added to that group; with ≥2 marked top-level leaves and no marked
/// group, they're collected into a new group. No-op otherwise. Reliable single
/// path (vs the per-group "Add to" menu), so it replaces both for multi-select.
fn group_marked(app: &mut App) {
    let a = app.edit_idx();
    let marked: std::collections::HashSet<usize> = app.marked.iter().copied().collect();
    let is_marked = |it: &ItemModel| marked.contains(&it._source.as_raw());
    // Raw ptrs of the marked top-level leaves (resolved fresh each step since
    // grouping shifts indices) and the single marked group, if any.
    let leaf_raws: Vec<usize> = app.scenes[a].items.iter()
        .filter(|it| !it.is_group && it.parent.is_none() && is_marked(it))
        .map(|it| it._source.as_raw()).collect();
    if leaf_raws.is_empty() { return; }
    let marked_groups: Vec<String> = app.scenes[a].items.iter()
        .filter(|it| it.is_group && is_marked(it)).map(|it| it.name.clone()).collect();

    if marked_groups.len() == 1 {
        // Add every marked leaf into the one marked group (re-resolve by raw because
        // each add_to_group shifts the list).
        let gname = marked_groups[0].clone();
        for raw in leaf_raws {
            let idx = match app.scenes[a].items.iter().position(|it| it._source.as_raw() == raw) {
                Some(i) => i, None => continue,
            };
            add_to_group(app, idx, &gname);
        }
    } else if marked_groups.is_empty() && leaf_raws.len() >= 2 {
        // New group at the position of the topmost marked leaf; pull the leaves out
        // (descending so indices stay valid) and reinsert them as its children.
        app.undo.clear();
        let mut idxs: Vec<usize> = app.scenes[a].items.iter().enumerate()
            .filter(|(_, it)| !it.is_group && it.parent.is_none() && is_marked(it))
            .map(|(i, _)| i).collect();
        idxs.sort_unstable();
        let anchor = idxs[0];
        let mut n = 1;
        while name_taken(app, &format!("Group {n}")) { n += 1; }
        let gname = format!("Group {n}");
        let priv_scene = app.engine.create_scene(&gname);
        let parent_scene = app.scenes[a].scene;
        let gsrc = priv_scene.as_source();
        let gitem = app.engine.scene_add(&parent_scene, &gsrc);
        let (cw, ch) = (app.canvas_w as f32, app.canvas_h as f32);
        gitem.set_box(0.0, 0.0, cw, ch);
        let mut children: Vec<ItemModel> = Vec::with_capacity(idxs.len());
        for &i in idxs.iter().rev() {
            let ni = move_source_to_scene(app, a, i, priv_scene);
            let mut m = app.scenes[a].items.remove(i);
            m.item = ni;
            m.parent = Some(gname.clone());
            children.push(m);
        }
        children.reverse(); // restore top-down order
        // anchor is the smallest marked index, so nothing above it was removed → it
        // still points at the slot the group header should occupy.
        let header_pos = anchor.min(app.scenes[a].items.len());
        app.scenes[a].items.insert(header_pos, ItemModel {
            name: gname, item: gitem, locked: false,
            bx: 0.0, by: 0.0, bw: cw, bh: ch, linked_audio: None,
            is_group: true, parent: None, collapsed: false,
            group_scene: Some(priv_scene), _source: gsrc,
        });
        let mut at = header_pos + 1;
        for m in children { app.scenes[a].items.insert(at, m); at += 1; }
        app.selected = header_pos;
    } else {
        return;
    }
    app.marked.clear();
    resync_zorder(app, a);
}

/// Move the grouped child at `idx` back out to the parent scene as a top-level
/// source (#24), placing it just below its former group's block.
fn remove_from_group(app: &mut App, idx: usize) {
    let a = app.edit_idx();
    let gname = match app.scenes[a].items.get(idx) {
        Some(it) if it.parent.is_some() && !it.is_group => it.parent.clone().unwrap(),
        _ => return,
    };
    app.undo.clear(); // not individually invertible yet — reset the undo history
    let parent_scene = app.scenes[a].scene;
    let ni = move_source_to_scene(app, a, idx, parent_scene);
    let mut m = app.scenes[a].items.remove(idx);
    m.item = ni;
    m.parent = None;
    let pos = match app.scenes[a].items.iter().position(|it| it.is_group && it.name == gname) {
        Some(gpos) => block_range(&app.scenes[a].items, gpos).1,
        None => app.scenes[a].items.len(),
    };
    app.scenes[a].items.insert(pos, m);
    app.selected = pos;
    resync_zorder(app, a);
}

/// Toggle a group header's collapse state (UI-only; hides its children rows, #24).
fn toggle_group_collapse(app: &mut App, idx: usize) {
    let a = app.edit_idx();
    if let Some(it) = app.scenes[a].items.get_mut(idx) {
        if it.is_group { it.collapsed = !it.collapsed; }
    }
}

/// Delete the scene item at `idx` in scene `a`, group-aware (#24): a group deletes
/// all its children (releasing their sources) and its private scene; a nested-scene
/// reference only detaches; a normal source is fully released. Co-deletes any linked
/// audio. Does not touch `selected` — the caller fixes it.
fn delete_item(app: &mut App, a: usize, idx: usize) {
    if idx >= app.scenes[a].items.len() { return; }
    if app.scenes[a].items[idx].is_group {
        let gname = app.scenes[a].items[idx].name.clone();
        let priv_scene = app.scenes[a].items[idx].group_scene;
        // Children follow the group header; removing index idx+1 repeatedly drains them.
        while idx + 1 < app.scenes[a].items.len()
            && app.scenes[a].items[idx + 1].parent.as_deref() == Some(gname.as_str())
        {
            let child = app.scenes[a].items.remove(idx + 1);
            child.item.remove();
            if child._source.type_id() != "scene" {
                app.engine.release_source(&child._source);
            }
            if let Some(audio) = child.linked_audio.clone() { app.remove_audio_named(&audio); }
        }
        let g = app.scenes[a].items.remove(idx);
        g.item.remove();
        if let Some(ps) = priv_scene { app.engine.release_scene(&ps); }
        return;
    }
    let it = app.scenes[a].items.remove(idx);
    it.item.remove();
    // A nested scene's source is owned by the scene it references — only detach it.
    if it._source.type_id() != "scene" {
        app.engine.release_source(&it._source);
    }
    if let Some(audio) = it.linked_audio.clone() { app.remove_audio_named(&audio); }
}

// ---------------------------------------------------------------------------
// Undo (Ctrl+Z). A LIFO stack of reversible edits. Each op records the *prior*
// state and is applied newest-first, so the indices it stores stay valid: every
// structural edit either pushes an op here or clears the stack (see the
// `app.undo.clear()` calls in the duplicate/group/collection/reconfigure paths).
// ---------------------------------------------------------------------------

/// One reversible edit. Sources/scenes are identified by index (valid under LIFO)
/// except where a raw source pointer is more robust against same-session churn.
pub(crate) enum UndoOp {
    /// Restore a scene item's transform box + crop (move / resize / nudge / align /
    /// fit / crop). One op covers a whole drag (recorded at pointer-down).
    Transform { scene: usize, item: usize, bx: f32, by: f32, bw: f32, bh: f32, crop: (i32, i32, i32, i32) },
    /// Restore a scene item's lock flag.
    Lock { scene: usize, item: usize, locked: bool },
    /// Restore a scene item's visibility flag.
    Visible { scene: usize, item: usize, visible: bool },
    /// Restore a scene's flat item ordering (by source identity).
    Order { scene: usize, order: Vec<usize> },
    /// Restore a scene's name.
    SceneName { scene: usize, name: String },
    /// Restore a source's name (and its linked audio name). `src` is the source's raw
    /// pointer, stable across reorders; the item index is resolved at apply time.
    SourceName { scene: usize, src: usize, name: String },
    /// Undo "add source": delete the source with this raw pointer from `scene`.
    AddSource { scene: usize, src: usize },
    /// Undo "delete source": recreate the captured block at index `at` in `scene`.
    DeleteSource { scene: usize, at: usize, descs: Vec<ItemDesc> },
    /// Undo "add scene": remove the (just-added) scene at `idx`.
    AddScene { idx: usize },
    /// Undo "delete scene": recreate the scene + its standalone-audio membership.
    DeleteScene { at: usize, name: String, descs: Vec<ItemDesc>, audio: Vec<String>, was_active: bool },
}

/// Push an op onto the undo stack, capping its depth.
fn push_undo(app: &mut App, op: UndoOp) {
    const MAX: usize = 100;
    app.undo.push(op);
    let n = app.undo.len();
    if n > MAX { app.undo.drain(0..n - MAX); }
}

/// Snapshot the flat item ordering of scene `i` by source identity (for [`UndoOp::Order`]).
fn scene_order(app: &App, i: usize) -> Vec<usize> {
    app.scenes[i].items.iter().map(|it| it._source.as_raw()).collect()
}

/// Record the current transform (box + crop) of scene `a` / item `s` for undo,
/// returning false (recording nothing) if the item doesn't exist. Lock checks are
/// the caller's job. Used before in-place transform edits (align / fit / crop).
fn record_transform(app: &mut App, a: usize, s: usize) -> bool {
    let (bx, by, bw, bh, crop) = match app.scenes.get(a).and_then(|sc| sc.items.get(s)) {
        Some(it) => (it.bx, it.by, it.bw, it.bh, it.item.crop()),
        None => return false,
    };
    push_undo(app, UndoOp::Transform { scene: a, item: s, bx, by, bw, bh, crop });
    true
}

/// Re-sync libobs z-order to the list order for scene `i`, including group children
/// inside their private scenes (#24) — used after an undo that reorders items.
fn resync_zorder_full(app: &App, i: usize) {
    resync_zorder(app, i);
    let items = &app.scenes[i].items;
    for g in items.iter().filter(|it| it.is_group) {
        let name = g.name.as_str();
        let children: Vec<framdrop_engine::SceneItem> =
            items.iter().filter(|it| it.parent.as_deref() == Some(name)).map(|it| it.item).collect();
        let n = children.len();
        for (k, it) in children.iter().enumerate() {
            it.set_order_position((n - 1 - k) as i32);
        }
    }
}

/// Delete the scene item at `idx` in scene `a`, recording a [`UndoOp::DeleteSource`]
/// so it can be brought back with Ctrl+Z. Group *children* aren't individually
/// recreatable (their group context isn't captured), so deleting one resets the
/// stack instead of recording. The header + all children (a group) ARE recoverable.
fn delete_item_undoable(app: &mut App, a: usize, idx: usize) {
    if idx >= app.scenes[a].items.len() { return; }
    if app.scenes[a].items[idx].parent.is_some() {
        app.undo.clear();
        delete_item(app, a, idx);
        return;
    }
    let (start, end) = block_range(&app.scenes[a].items, idx);
    let descs: Vec<ItemDesc> = app.scenes[a].items[start..end].iter().map(snapshot_item).collect();
    push_undo(app, UndoOp::DeleteSource { scene: a, at: start, descs });
    delete_item(app, a, idx);
}

/// Rename scene `i` to `new` (the shared body of the rename handler and its undo):
/// renames the libobs scene source and keeps any nested-scene references in sync.
/// Returns false (no change) for an empty name, a bad index, or a name collision.
fn rename_scene_to(app: &mut App, i: usize, new: &str) -> bool {
    let new = new.trim().to_string();
    if new.is_empty() || i >= app.scenes.len() {
        return false;
    }
    if app.scenes.iter().enumerate().any(|(j, s)| j != i && s.name == new) {
        return false;
    }
    let scene_src = app.scenes[i].scene.as_source();
    let raw = scene_src.as_raw();
    scene_src.set_name(&new);
    app.scenes[i].name = new.clone();
    for s in &mut app.scenes {
        for it in &mut s.items {
            if it._source.as_raw() == raw {
                it.name = new.clone();
            }
        }
    }
    true
}

/// Rename source item `item_idx` in scene `scene` to `new` (the shared body of the
/// rename handler and its undo). Renames the libobs source, the item's display name,
/// and — in lockstep — its linked audio mixer entry ("<old> Audio" → "<new> Audio",
/// #3). For a group header it also retargets every child's `parent` reference so the
/// group stays intact. Returns false (no change) for an empty name, a bad index, or a
/// no-op (same name). Unlike scenes, sources are tracked by pointer, not name, so a
/// duplicate display name is harmless and not rejected.
fn rename_source_to(app: &mut App, scene: usize, item_idx: usize, new: &str) -> bool {
    let new = new.trim().to_string();
    if new.is_empty() || scene >= app.scenes.len() || item_idx >= app.scenes[scene].items.len() {
        return false;
    }
    let old = app.scenes[scene].items[item_idx].name.clone();
    if new == old {
        return false;
    }
    let (is_group, linked, src) = {
        let it = &app.scenes[scene].items[item_idx];
        (it.is_group, it.linked_audio.clone(), it._source)
    };
    // Rename the libobs source + the item's display name.
    src.set_name(&new);
    app.scenes[scene].items[item_idx].name = new.clone();
    // Keep a linked (embedded) audio entry's mixer name in step with the source name.
    if let Some(old_audio) = linked {
        let new_audio = format!("{new} Audio");
        if let Some(am) = app.audio.iter_mut().find(|a| a.name == old_audio) {
            am.name = new_audio.clone();
        }
        app.scenes[scene].items[item_idx].linked_audio = Some(new_audio);
    }
    // Group header (#24): children reference their group by name — retarget them.
    if is_group {
        for it in &mut app.scenes[scene].items {
            if it.parent.as_deref() == Some(old.as_str()) {
                it.parent = Some(new.clone());
            }
        }
    }
    true
}

/// Safely remove scene `i` from the live graph (shared by the delete-scene handler
/// and the undo of an add-scene): move program off it first, detach + release its
/// sources (group-aware), fix the active/preview indices for the shift, and
/// re-point the studio preview. No-op when it's the only scene.
fn remove_scene(app: &mut App, i: usize) {
    if app.scenes.len() <= 1 || i >= app.scenes.len() {
        return;
    }
    app.clear_interact(); // sources in this scene may be about to be released
    // If we're deleting the live scene, move program to a survivor FIRST so the
    // transition stops referencing the scene we're about to destroy.
    if app.active == i {
        app.go_to_program(if i == 0 { 1 } else { i - 1 });
    }
    // Stop the preview pane from rendering any scene while we release one.
    if let Some(ps) = &app.preview_pre_state { ps.lock().unwrap().render_source = 0; }
    app.set_preview_showing(None);
    let sm = app.scenes.remove(i);
    for it in &sm.items {
        if it._source.type_id() == "scene" {
            it.item.remove();
            if let Some(ps) = it.group_scene { app.engine.release_scene(&ps); }
        } else {
            app.engine.release_source(&it._source);
        }
        if let Some(audio) = it.linked_audio.clone() { app.remove_audio_named(&audio); } // #3 co-delete
    }
    app.engine.release_scene(&sm.scene);
    if app.active > i { app.active -= 1; }
    if app.preview_idx > i { app.preview_idx -= 1; }
    let last = app.scenes.len() - 1;
    app.active = app.active.min(last);
    app.preview_idx = app.preview_idx.min(last);
    app.selected = 0;
    app.sync_preview_showing();
}

/// Pop and apply the most recent undo op. Returns a short label for the toast, or
/// `None` if the stack was empty. The caller refreshes the UI + persists afterward.
fn perform_undo(app: &mut App) -> Option<String> {
    let op = app.undo.pop()?;
    let label = match op {
        UndoOp::Transform { scene, item, bx, by, bw, bh, crop } => {
            if let Some(it) = app.scenes.get_mut(scene).and_then(|s| s.items.get_mut(item)) {
                it.bx = bx; it.by = by; it.bw = bw; it.bh = bh;
                it.item.set_box(bx, by, bw, bh);
                it.item.set_crop(crop.0, crop.1, crop.2, crop.3);
            }
            focus_undo_target(app, scene, item);
            "transform"
        }
        UndoOp::Lock { scene, item, locked } => {
            if let Some(it) = app.scenes.get_mut(scene).and_then(|s| s.items.get_mut(item)) {
                it.locked = locked;
                it.item.set_locked(locked);
            }
            focus_undo_target(app, scene, item);
            "lock"
        }
        UndoOp::Visible { scene, item, visible } => {
            if let Some(it) = app.scenes.get(scene).and_then(|s| s.items.get(item)) {
                it.item.set_visible(visible);
            }
            focus_undo_target(app, scene, item);
            "visibility"
        }
        UndoOp::Order { scene, order } => {
            if scene < app.scenes.len() {
                let mut remaining = std::mem::take(&mut app.scenes[scene].items);
                let mut reordered = Vec::with_capacity(remaining.len());
                for raw in &order {
                    if let Some(pos) = remaining.iter().position(|it| it._source.as_raw() == *raw) {
                        reordered.push(remaining.remove(pos));
                    }
                }
                reordered.append(&mut remaining); // keep any unexpected leftovers
                app.scenes[scene].items = reordered;
                resync_zorder_full(app, scene);
            }
            "reorder"
        }
        UndoOp::SceneName { scene, name } => {
            rename_scene_to(app, scene, &name);
            "rename"
        }
        UndoOp::SourceName { scene, src, name } => {
            if let Some(idx) = app.scenes.get(scene)
                .and_then(|s| s.items.iter().position(|it| it._source.as_raw() == src))
            {
                rename_source_to(app, scene, idx, &name);
            }
            "rename"
        }
        UndoOp::AddSource { scene, src } => {
            if let Some(idx) = app.scenes.get(scene).and_then(|s| s.items.iter().position(|it| it._source.as_raw() == src)) {
                delete_item(app, scene, idx);
                resync_zorder_full(app, scene);
                let len = app.scenes[scene].items.len();
                if app.selected >= len { app.selected = len.saturating_sub(1); }
            }
            "add source"
        }
        UndoOp::DeleteSource { scene, at, descs } => {
            if scene < app.scenes.len() {
                let first_new = app.scenes[scene].items.len();
                recreate_into(app, scene, &descs, true);
                let added = app.scenes[scene].items.len() - first_new;
                if added > 0 {
                    let len = app.scenes[scene].items.len();
                    let at = at.min(len - added);
                    app.scenes[scene].items[at..].rotate_right(added);
                    resync_zorder_full(app, scene);
                    app.selected = at;
                }
            }
            "delete source"
        }
        UndoOp::AddScene { idx } => {
            remove_scene(app, idx);
            "add scene"
        }
        UndoOp::DeleteScene { at, name, descs, audio, was_active } => {
            let at = at.min(app.scenes.len());
            let scene = app.engine.create_scene(&name);
            app.scenes.insert(at, SceneModel { name, scene, items: Vec::new(), audio: Vec::new() });
            if app.active >= at { app.active += 1; }
            if app.preview_idx >= at { app.preview_idx += 1; }
            recreate_into(app, at, &descs, true);
            resync_zorder_full(app, at);
            // Restore standalone-audio membership (resolved by name).
            for n in &audio {
                if let Some(ai) = app.audio.iter().position(|a| &a.name == n) {
                    app.add_audio_member(at, ai);
                }
            }
            if was_active {
                app.go_to_program(at);
            }
            app.selected = 0;
            app.sync_preview_showing();
            "delete scene"
        }
    };
    Some(label.to_string())
}

/// After an undo that targets scene `scene` / item `item`, make it the edit target
/// so the user sees the change: select the item, and in studio mode queue that
/// scene in the preview. Live program isn't switched (an undo shouldn't cut output).
fn focus_undo_target(app: &mut App, scene: usize, item: usize) {
    if scene >= app.scenes.len() { return; }
    if app.studio_mode {
        app.preview_idx = scene;
        app.sync_preview_showing();
    }
    if item < app.scenes[scene].items.len() {
        app.selected = item;
    }
}

/// A unique collection name based on `base` ("Collection", "Collection 2", …).
fn unique_collection_name(base: &str) -> String {
    let existing = list_collections();
    if !existing.iter().any(|n| n == base) { return base.to_string(); }
    let mut n = 2;
    loop {
        let cand = format!("{base} {n}");
        if !existing.iter().any(|x| x == &cand) { return cand; }
        n += 1;
    }
}

/// Replace the live scene/audio graph with `graph` (built by [`build_graph`]),
/// re-pointing the program transition at the new active scene. The caller has
/// already torn the old graph down. `collection` becomes the active collection.
fn install_graph(app: &mut App, graph: LoadedGraph, collection: String) {
    app.undo.clear(); // a fresh graph invalidates every recorded op's indices
    app.scenes = graph.scenes;
    app.audio = graph.audio;
    app.active = graph.active.min(app.scenes.len().saturating_sub(1));
    app.selected = 0;
    app.scene_n = graph.scene_n;
    app.color_n = graph.color_n;
    app.preview_idx = app.active;
    app.collection = collection;
    // Re-point the program transition (cleared during teardown) at the new scene.
    app.engine.transition_to_scene(&app.transition, &app.scenes[app.active].scene);
    app.sync_preview_showing();
    // Persist the active-collection choice so the next launch reopens it.
    let mut s = load_settings();
    s.active_collection = app.collection.clone();
    save_settings(&s);
}

/// Switch the live graph to collection `name` (#27): save the current collection,
/// tear it down, and load the target (or the default layout for a brand-new one).
fn switch_collection(app: &mut App, name: &str) {
    if name == app.collection { return; }
    save_scene_collection(app);
    let target = load_collection(name);
    let (cw, ch) = (app.canvas_w, app.canvas_h);
    app.teardown_graph();
    let graph = build_graph(&app.engine, target, cw, ch);
    install_graph(app, graph, name.to_string());
}

/// Create a fresh collection (default Scene 1 layout), switching to it (#27).
fn new_collection(app: &mut App) {
    save_scene_collection(app);
    let name = unique_collection_name("Collection");
    let (cw, ch) = (app.canvas_w, app.canvas_h);
    app.teardown_graph();
    let graph = build_graph(&app.engine, None, cw, ch);
    install_graph(app, graph, name);
    save_scene_collection(app); // write the new collection's file
}

/// Duplicate the active collection to a new unique name and switch to it (#27).
fn duplicate_collection(app: &mut App) {
    save_scene_collection(app);
    let name = unique_collection_name(&format!("{} copy", app.collection));
    save_collection(&name, &capture_scene_collection(app));
    switch_collection(app, &name);
}

/// Rename the active collection (file + in-memory name), no graph change (#27).
fn rename_collection(app: &mut App, new: &str) {
    let new = new.trim();
    if new.is_empty() || new == app.collection { return; }
    if list_collections().iter().any(|n| n == new) { return; } // keep names unique
    save_scene_collection(app);
    rename_collection_file(&app.collection, new);
    app.collection = new.to_string();
    let mut s = load_settings();
    s.active_collection = app.collection.clone();
    save_settings(&s);
}

/// Delete the active collection and switch to another (#27). Always keeps one:
/// if it was the last, a fresh default-layout collection replaces it.
fn delete_collection(app: &mut App) {
    let gone = app.collection.clone();
    // Stash a live snapshot so the delete can be undone (Ctrl+Z) — capped at the last
    // few. Captured here while `gone` is still the active collection.
    let snapshot = capture_scene_collection(app);
    app.deleted_collections.push((gone.clone(), snapshot));
    const MAX_DELETED: usize = 10;
    let n = app.deleted_collections.len();
    if n > MAX_DELETED { app.deleted_collections.drain(0..n - MAX_DELETED); }
    let others: Vec<String> = list_collections().into_iter().filter(|n| n != &gone).collect();
    if let Some(next) = others.first().cloned() {
        switch_collection(app, &next); // saves `gone` first, then loads `next`
        delete_collection_file(&gone);
    } else {
        // Last collection: replace it with a fresh default one, then remove the file.
        let (cw, ch) = (app.canvas_w, app.canvas_h);
        app.teardown_graph();
        let graph = build_graph(&app.engine, None, cw, ch);
        install_graph(app, graph, unique_collection_name("Default"));
        delete_collection_file(&gone);
        save_scene_collection(app);
    }
}

/// Undo the most recent collection delete (#27): re-create its file from the stashed
/// snapshot and switch to it. Reuses a free name if the original was taken again.
/// Returns the restored collection's name, or None if nothing was stashed.
fn restore_deleted_collection(app: &mut App) -> Option<String> {
    let (name, sc) = app.deleted_collections.pop()?;
    // The original name may have been reused since; keep collection names unique.
    let name = if list_collections().iter().any(|n| n == &name) {
        unique_collection_name(&name)
    } else {
        name
    };
    save_collection(&name, &sc);
    switch_collection(app, &name); // saves the current collection, then loads this one
    Some(name)
}

/// The live scene/audio graph built from a collection (or the default layout),
/// plus the per-collection studio/transition workspace state.
struct LoadedGraph {
    scenes: Vec<SceneModel>,
    audio: Vec<AudioModel>,
    active: usize,
    scene_n: u32,
    color_n: u32,
    transition_kind: u8,
    transition_ms: u32,
    stinger_path: String,
    stinger_point_ms: u32,
    studio_mode: bool,
}

/// Build the program transition source for the current kind (#11/#36): 0 = cut,
/// 1 = fade, 2 = stinger video. A stinger with no path (or a missing file) falls
/// back to a plain fade so program switching never breaks.
fn make_transition(
    engine: &Engine, kind: u8, stinger_path: &str, stinger_point_ms: u32, cx: u32, cy: u32,
) -> Transition {
    match kind {
        0 => engine.create_transition("cut_transition", cx, cy),
        2 if !stinger_path.trim().is_empty() && std::path::Path::new(stinger_path).exists() => {
            engine.create_stinger_transition(stinger_path, stinger_point_ms as i64, cx, cy)
        }
        _ => engine.create_transition("fade_transition", cx, cy),
    }
}

/// File name (no directory) of a stinger path, for compact display in the toolbar.
fn stinger_basename(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Recreate the program transition from the app's current kind/stinger settings,
/// re-route it onto channel 0, and re-point it at the live scene so the switch is
/// seamless (#11/#36). Called whenever the kind, stinger file, or stinger point
/// changes.
fn rebuild_transition(app: &mut App) {
    let t = make_transition(
        &app.engine, app.transition_kind, &app.stinger_path, app.stinger_point_ms,
        app.canvas_w, app.canvas_h,
    );
    app.transition = t;
    app.engine.set_output_transition(0, &t);
    let sc = app.scenes[app.active].scene;
    app.engine.transition_to_scene(&t, &sc);
}

/// Build the runtime scene/audio graph from a parsed collection, or the default
/// Scene 1 layout when `collection` is None. Recreates every source from its
/// settings + filters, restores transforms/crop/visibility/z-order, rebuilds the
/// audio mixer and per-scene audio membership. Shared by startup and the runtime
/// collection switch (#27) so both go through identical restore logic.
fn build_graph(
    engine: &Engine,
    collection: Option<SceneCollection>,
    canvas_w: u32,
    canvas_h: u32,
) -> LoadedGraph {
    let scenes: Vec<SceneModel>;
    let audio: Vec<AudioModel>;
    let active: usize;
    let scene_n: u32;
    let color_n: u32;
    let mut transition_kind: u8 = 1;
    let mut transition_ms: u32 = 300;
    let mut stinger_path = String::new();
    let mut stinger_point_ms: u32 = 500;
    let mut studio_mode = false;
    if let Some(sc) = collection {
        transition_kind = sc.transition_kind;
        transition_ms = if sc.transition_ms == 0 { 300 } else { sc.transition_ms };
        stinger_path = sc.stinger_path.clone();
        stinger_point_ms = if sc.stinger_point_ms == 0 { 500 } else { sc.stinger_point_ms };
        studio_mode = sc.studio_mode;
        // Saved boxes are in the canvas size they were authored against. If the
        // base resolution changed since (or the file predates canvas tracking,
        // where full-canvas boxes were wrongly pinned to the 1280x720 constants),
        // rescale every box so sources keep their relative placement and a
        // full-canvas capture still fills the canvas.
        let (old_w, old_h) = if sc.base_w > 0 && sc.base_h > 0 {
            (sc.base_w as f32, sc.base_h as f32)
        } else {
            (W as f32, H as f32)
        };
        let sx = canvas_w as f32 / old_w;
        let sy = canvas_h as f32 / old_h;
        // Two passes so a saved "scene" source (a nested scene, type_id == "scene")
        // can reference any other scene regardless of order: first create every scene
        // empty, then populate items, resolving scene references by name.
        let mut scene_models: Vec<SceneModel> = sc.scenes.iter().map(|ss| SceneModel {
            name: ss.name.clone(), scene: engine.create_scene(&ss.name), items: Vec::new(),
            audio: Vec::new(),
        }).collect();
        // Name → scene handle lookup (Scene is Copy), independent of the mutable
        // borrow of scene_models below.
        let by_name: Vec<(String, framdrop_engine::Scene)> =
            scene_models.iter().map(|s| (s.name.clone(), s.scene)).collect();
        for (si, ss) in sc.scenes.iter().enumerate() {
            let parent = scene_models[si].scene;
            let mut items: Vec<ItemModel> = Vec::new();
            // Source groups (#24): a group is a private nested scene. Children are
            // added INTO their group's private scene; everything else into `parent`.
            let mut groups: std::collections::HashMap<String, framdrop_engine::Scene> =
                std::collections::HashMap::new();
            for sd in &ss.sources {
                let (bx, by, bw, bh) = (sd.bx * sx, sd.by * sy, sd.bw * sx, sd.bh * sy);
                if sd.is_group {
                    // Recreate the private group scene + nest it in the parent scene.
                    let priv_scene = engine.create_scene(&sd.name);
                    let gsrc = priv_scene.as_source();
                    let gitem = engine.scene_add(&parent, &gsrc);
                    gitem.set_box(bx, by, bw, bh);
                    gitem.set_visible(sd.visible);
                    gitem.set_locked(sd.locked);
                    groups.insert(sd.name.clone(), priv_scene);
                    items.push(ItemModel {
                        name: sd.name.clone(), item: gitem, locked: sd.locked,
                        bx, by, bw, bh, linked_audio: None,
                        is_group: true, parent: None, collapsed: sd.collapsed,
                        group_scene: Some(priv_scene), _source: gsrc,
                    });
                    continue;
                }
                // A child goes into its group's private scene; else the parent scene.
                let target = sd.parent.as_ref().and_then(|p| groups.get(p)).copied().unwrap_or(parent);
                let (item, src) = if sd.type_id == "scene" {
                    // Nested scene reference: alias the target scene's source. Skip
                    // self-references and dangling names (scene deleted since save).
                    match by_name.iter().find(|(n, _)| n == &sd.name) {
                        Some((_, sc_handle)) if sd.name != ss.name => {
                            let src = sc_handle.as_source();
                            (engine.scene_add(&target, &src), src)
                        }
                        _ => continue,
                    }
                } else {
                    let src = engine.create_source_with_json(&sd.type_id, &sd.name, &sd.settings);
                    for f in &sd.filters { src.add_filter_with_settings(&f.type_id, &f.name, &f.settings); }
                    (engine.scene_add(&target, &src), src)
                };
                item.set_box(bx, by, bw, bh);
                item.set_crop(sd.cl, sd.ct, sd.cr, sd.cb);
                item.set_visible(sd.visible);
                item.set_locked(sd.locked);
                items.push(ItemModel {
                    name: sd.name.clone(), item, locked: sd.locked, bx, by, bw, bh,
                    linked_audio: sd.linked_audio.clone(), is_group: false,
                    parent: sd.parent.clone(), collapsed: false, group_scene: None, _source: src,
                });
            }
            // Restore z-order for top-level entries (groups + ungrouped sources); group
            // children keep their saved order inside their private scene. List index
            // 0 = front (highest order position).
            let top: Vec<framdrop_engine::SceneItem> =
                items.iter().filter(|it| it.parent.is_none()).map(|it| it.item).collect();
            let n = top.len();
            for (i, it) in top.iter().enumerate() { it.set_order_position((n - 1 - i) as i32); }
            scene_models[si].items = items;
        }
        let scenes_built = scene_models;
        let audio_built: Vec<AudioModel> = sc.audio.iter().filter_map(|sa| {
            // If this audio entry belongs to a game/window capture (such a scene item
            // links to it), bind it to that source instead of creating a standalone
            // one: the audio is now captured by the source itself (capture_audio) and
            // mixed through the scene, so it follows the source's video/visibility (and
            // for game capture, stays synced). This also migrates pre-existing setups
            // that used a separate process-loopback source — that source is simply not
            // recreated (no channel, no leak).
            let embed_src = scenes_built.iter().flat_map(|s| s.items.iter())
                .find(|it| it.linked_audio.as_deref() == Some(sa.name.as_str())
                    && matches!(it._source.type_id().as_str(),
                        "game_capture" | "window_capture" | "ffmpeg_source" | "browser_source"))
                .map(|it| it._source);
            if let Some(src) = embed_src {
                // Captures need capture_audio enabled; media (ffmpeg_source) and the tip
                // overlay (browser_source, audio rerouted at create time) already output
                // audio, so only flip the flag for the capture types.
                if matches!(src.type_id().as_str(), "game_capture" | "window_capture") {
                    src.set_bool("capture_audio", true); // idempotent; enables it on migrated sources
                }
                src.set_volume(sa.volume);
                src.set_muted(sa.muted || sa.ptt);
                // The tip overlay monitors so the streamer hears the alert; monitoring is
                // a source property (not in settings_json), so restore it explicitly.
                src.set_monitoring_type(sa.monitor);
                src.set_audio_mixers(sa.tracks.max(1) as u32); // #31 recording tracks
                let meter = Volmeter::new(&src);
                return Some(AudioModel { name: sa.name.clone(), source: src, embedded: true, meter, ptt: sa.ptt });
            }
            let src = engine.create_source_with_json(&sa.type_id, &sa.name, &sa.settings);
            for f in &sa.filters { src.add_filter_with_settings(&f.type_id, &f.name, &f.settings); }
            // Standalone audio is no longer placed on a global channel — its scene
            // membership (built below) is what makes it audible per-scene.
            src.set_volume(sa.volume);
            // PTT-enabled sources start muted (the held key unmutes them); honor
            // the saved hard-mute otherwise.
            src.set_muted(sa.muted || sa.ptt);
            src.set_monitoring_type(sa.monitor);
            src.set_sync_offset_ms(sa.sync_ms);
            src.set_audio_mixers(sa.tracks.max(1) as u32); // #31 recording tracks
            let meter = Volmeter::new(&src);
            Some(AudioModel { name: sa.name.clone(), source: src, embedded: false, meter, ptt: sa.ptt })
        }).collect();
        let mut scenes_built = scenes_built;
        // Build per-scene audio membership (scene-specific audio, #scene-aware-mixer).
        // With an explicit per-scene `audio` name list (audio_scene_aware files), place
        // each named standalone source into that scene. Legacy files (no such lists)
        // are migrated by making every standalone source a member of every scene, which
        // reproduces the old always-on global-channel behavior.
        for (si, ss) in sc.scenes.iter().enumerate() {
            let scene = scenes_built[si].scene;
            let want: Vec<usize> = if sc.audio_scene_aware {
                ss.audio.iter()
                    .filter_map(|n| audio_built.iter().position(|a| &a.name == n && !a.embedded))
                    .collect()
            } else {
                audio_built.iter().enumerate().filter(|(_, a)| !a.embedded).map(|(i, _)| i).collect()
            };
            for ai in want {
                let src = audio_built[ai].source;
                let item = engine.scene_add(&scene, &src);
                scenes_built[si].audio.push(AudioMember { src: src.as_raw(), item });
            }
        }
        active = sc.active.min(scenes_built.len().saturating_sub(1));
        scene_n = scenes_built.len() as u32;
        color_n = scenes_built.iter().flat_map(|s| s.items.iter()).filter(|it| it._source.type_id() == "color_source").count() as u32;
        scenes = scenes_built;
        audio = audio_built;
    } else {
        let scene0 = engine.create_scene("Scene 1");
        let disp = engine.create_display_capture("Display Capture");
        let disp_item = engine.scene_add(&scene0, &disp);
        disp_item.set_box(0.0, 0.0, canvas_w as f32, canvas_h as f32);
        // Desktop + Mic are shared standalone audio sources placed into the scene as
        // audio-only members (scene-specific audio) rather than on global channels.
        let desktop = engine.create_audio_output_capture("Desktop Audio");
        desktop.set_audio_mixers(1); // track 1 only by default (#31)
        let desktop_meter = Volmeter::new(&desktop);
        let mic = engine.create_audio_input_capture("Mic / Aux");
        mic.set_audio_mixers(1);
        let mic_meter = Volmeter::new(&mic);
        let desktop_item = engine.scene_add(&scene0, &desktop);
        let mic_item = engine.scene_add(&scene0, &mic);
        scenes = vec![SceneModel {
            name: "Scene 1".into(), scene: scene0,
            items: vec![ItemModel { name: "Display Capture".into(), item: disp_item, locked: false, bx: 0.0, by: 0.0, bw: canvas_w as f32, bh: canvas_h as f32, linked_audio: None, is_group: false, parent: None, collapsed: false, group_scene: None, _source: disp }],
            audio: vec![
                AudioMember { src: desktop.as_raw(), item: desktop_item },
                AudioMember { src: mic.as_raw(), item: mic_item },
            ],
        }];
        audio = vec![
            AudioModel { name: "Desktop Audio".into(), source: desktop, embedded: false, meter: desktop_meter, ptt: false },
            AudioModel { name: "Mic / Aux".into(), source: mic, embedded: false, meter: mic_meter, ptt: false },
        ];
        active = 0; scene_n = 1; color_n = 0;
    }
    LoadedGraph { scenes, audio, active, scene_n, color_n, transition_kind, transition_ms, stinger_path, stinger_point_ms, studio_mode }
}

/// Prepend the bundled `obs-plugins\64bit` directory to `PATH` so plugin DLLs and
/// their dependencies resolve when the app is launched directly from an install or
/// the portable build — not just via `run-framdrop.ps1` (which sets `PATH` itself).
///
/// The critical case is the **browser source**: `obs-browser.dll` lives in
/// `obs-plugins\64bit` and dynamically links `libcef.dll` in that same directory.
/// The Windows loader only finds `libcef.dll` if that directory is on `PATH`, so
/// without this `obs-browser.dll` silently fails to load and the `browser_source`
/// type never registers — which is exactly why browser sources worked under the dev
/// script but vanished in the installed build. Other plugins load fine either way
/// because libobs resolves the module path relative to the working directory.
///
/// Safe no-op in the dev layout: the path is only added when it actually exists
/// (the `target\release` tree has no sibling `obs-plugins`), so the dev script's
/// own `PATH` keeps providing the runtime there.
fn ensure_plugin_dll_path() {
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(bin) = exe.parent() else { return };
    // Installed/portable layout: ...\bin\64bit\framdrop.exe -> ...\obs-plugins\64bit
    let Ok(plugins) = bin.join("..").join("..").join("obs-plugins").join("64bit").canonicalize()
    else { return }; // doesn't exist (dev tree) -> nothing to add
    let mut paths = vec![plugins];
    if let Some(cur) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&cur));
    }
    if let Ok(joined) = std::env::join_paths(paths) {
        std::env::set_var("PATH", joined);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Must run before Engine::new() loads plugin modules (obs_load_all_modules).
    ensure_plugin_dll_path();

    let engine = Engine::new(&VideoConfig { width: W, height: H, fps: 60 })
        .map_err(|e| format!("engine init: {e}"))?;

    // Persisted settings (encoder/recording/video/audio/general). Loaded before
    // any sources or the frame tap exist so the engine starts from the saved
    // configuration — applying a video reset here is safe (nothing depends on it
    // yet), whereas resetting after the frame tap is registered would drop it.
    let settings = load_settings();
    {
        let (bw, bh) = settings.base_res();
        let (ow, oh) = settings.out_res();
        let _ = engine.reconfigure_video(bw, bh, ow, oh, settings.fps(), settings.downscale());
        let _ = engine.reconfigure_audio(settings.sample_rate(), settings.channels());
    }
    // Recordings default to the user's Windows "Videos" folder until a folder is
    // chosen manually (persisted in settings.rec_folder).
    let rec_dir = if settings.rec_folder.trim().is_empty() {
        default_rec_dir()
    } else {
        settings.rec_folder.clone()
    };

    // The live base-canvas size (what the engine was just reconfigured to). All
    // full-canvas source boxes and saved transforms are in these coordinates.
    let (canvas_w, canvas_h) = settings.base_res();

    // Scene collections (#27): ensure the collections dir exists (migrating a
    // legacy scenes.json into "Default" once), then load the active collection.
    ensure_collections();
    let mut collection_name = settings.active_collection.clone();
    // If the saved active collection no longer exists, fall back to any available
    // one (or "Default" when the dir is still empty → default layout below).
    if load_collection(&collection_name).is_none() {
        collection_name = list_collections().into_iter().next().unwrap_or_else(|| "Default".to_string());
    }

    // Restore the persisted scene collection (scenes, sources + their transforms
    // / filters, audio mixer), or fall back to the default Scene 1 layout.
    let LoadedGraph { scenes, audio, active, scene_n, color_n, transition_kind, transition_ms, stinger_path, stinger_point_ms, studio_mode }
        = build_graph(&engine, load_collection(&collection_name), canvas_w, canvas_h);
    // Program is fed through a transition source (#11): a scene switch can be an
    // instant cut, a fade, or a stinger video (#36). studio mode commits the
    // previewed scene on Take. The kind/duration come from the persisted collection.
    let transition = make_transition(&engine, transition_kind, &stinger_path, stinger_point_ms, canvas_w, canvas_h);
    engine.set_output_transition(0, &transition);
    engine.transition_to_scene(&transition, &scenes[active].scene);
    engine.init_audio_monitoring();

    let tap = engine.add_frame_tap(PREVIEW_W, PREVIEW_H);
    let frame_arc = tap.frame.clone();
    let dump_frame_arc = tap.frame.clone(); // diagnostic frame dump (FRAMDROP_DUMP_FRAME)

    // Headless check: create a webcam source, let it run, then exit.
    if std::env::args().any(|a| a == "--test-webcam") {
        let cam = engine.create_video_capture("Webcam Test");
        let item = engine.scene_add(&scenes[active].scene, &cam);
        item.fit_bounds(W as f32, H as f32);
        println!("[test] webcam source created: '{}'", cam.name());
        println!("[test] type_id = '{}'", cam.type_id());
        let opts = cam.list_options("video_device_id");
        println!("[test] video_device_id options ({}):", opts.len());
        for (label, value) in &opts { println!("    label='{label}' value='{value}'"); }
        println!("[test] current video_device_id = '{}'", cam.get_string("video_device_id"));
        std::thread::sleep(Duration::from_secs(3));
        println!("[test] survived 3s with webcam source");
        drop(tap);
        engine.shutdown();
        return Ok(());
    }
    // Headless check: create a browser source (CEF), let it load, then exit.
    if std::env::args().any(|a| a == "--test-browser") {
        let b = engine.create_browser_source("Browser Test", "https://obsproject.com", 1280, 720);
        let item = engine.scene_add(&scenes[active].scene, &b);
        item.fit_bounds(W as f32, H as f32);
        println!("[test] browser source created: '{}'", b.name());
        std::thread::sleep(Duration::from_secs(5));
        println!("[test] survived 5s with browser source");
        drop(tap);
        engine.shutdown();
        return Ok(());
    }

    // Preview path: zero-copy GPU (obs_display) by default; CPU FrameTap fallback
    // when FRAMDROP_CPU_PREVIEW is set. In GPU mode we drop the tap — its raw-video
    // callback would force a needless full main-view readback every frame.
    let use_gpu_preview = std::env::var("FRAMDROP_CPU_PREVIEW").is_err();
    // Diagnostic: FRAMDROP_DUMP_FRAME=<path> keeps the CPU tap alive (even in GPU mode)
    // so a one-shot timer can write the composited program to a PPM for inspection.
    let dump_frame = std::env::var("FRAMDROP_DUMP_FRAME").ok();
    let keep_tap = !use_gpu_preview || dump_frame.is_some();
    let tap = if keep_tap { Some(tap) } else { drop(tap); None };

    // Seed the dynamic hotkey list (#12) from the persisted bindings; rebuild_hotkeys
    // (called just after construction) reconciles it with the live scene/source graph.
    let hotkeys_enabled = settings.hotkeys_enabled;
    let saved_hotkeys: Vec<Hotkey> = settings.hotkey_binds.iter()
        .filter_map(|sh| hotkeys::HotAction::from_key(&sh.key)
            .map(|action| Hotkey { id: 0, action, combo: Some(sh.combo) }))
        .collect();

    let app = Rc::new(RefCell::new(App {
        tap, recording: None, streaming: None,
        scenes,
        audio,
        active, selected: 0, marked: Vec::new(), scene_n, color_n,
        add_category: "all".into(), add_search: String::new(), add_selected: None,
        interacting: None,
        prop_target: None, prop_key: String::new(), prop_values: Vec::new(),
        prop_filter_ptrs: Vec::new(), prop_filter_names: Vec::new(),
        prop_edit_filter: 0, prop_descs: Vec::new(),
        enc: settings.encoder_config(),
        rec_dir: rec_dir.clone(),
        rec_format: settings.rec_format().to_string(),
        auto_record: settings.auto_record_with_stream,
        confirm_stop: settings.confirm_before_stop,
        pending_stop: None,
        pending_start: None,
        stream_start: None, record_start: None,
        last_stream_bytes: 0, last_rec_bytes: 0, last_bitrate_at: None,
        toast_until: None, reconnecting: false,
        canvas_w, canvas_h,
        transition,
        transition_kind,
        transition_ms,
        stinger_path,
        stinger_point_ms,
        studio_mode,
        preview_idx: active,
        replay: None,
        preview: None,
        preview_win: None,
        preview_state: None,
        preview_pre: None,
        preview_pre_win: None,
        preview_pre_state: None,
        preview_showing: None,
        preview_timer: None,
        interact_preview: None,
        interact_win: None,
        hotkeys: saved_hotkeys,
        hotkeys_enabled,
        listening_hotkey: None,
        collection: collection_name,
        undo: Vec::new(),
        pending_transform: None,
        last_src_click: None,
        deleted_collections: Vec::new(),
        engine,
    }));
    // Reconcile saved bindings with the current scenes/sources + push them to the hook.
    app.borrow_mut().rebuild_hotkeys();

    let ui = AppWindow::new()?;
    {
        use slint::fontique_08::fontique;
        let blob = fontique::Blob::new(std::sync::Arc::new(INTER_TTF.to_vec()));
        let _ = slint::fontique_08::shared_collection().register_fonts(blob, None);
    }
    let scenes_m = Rc::new(VecModel::<SceneRow>::default());
    let sources_m = Rc::new(VecModel::<SourceRow>::default());
    let audio_m = Rc::new(VecModel::<AudioRow>::default());
    let audio_levels_m = Rc::new(VecModel::<f32>::default());
    let filters_m = Rc::new(VecModel::<SharedString>::default());
    let filter_props_m = Rc::new(VecModel::<PropRow>::default());
    ui.set_scenes(scenes_m.clone().into());
    ui.set_sources(sources_m.clone().into());
    ui.set_audio_sources(audio_m.clone().into());
    ui.set_audio_levels(audio_levels_m.clone().into());
    ui.set_prop_filters(filters_m.clone().into());
    ui.set_filter_props(filter_props_m.clone().into());
    ui.set_nvafx_available(framdrop_engine::source_type_available("nvidia_audiofx_filter"));
    // Encoder picker (#29): list what this libobs build actually offers (Auto + the
    // available H.264 encoders), so settings_to_ui can map the saved id to an index.
    let _ = config::AVAILABLE_ENCODERS.set({
        let mut v = vec![("auto".to_string(), "Auto (best available)".to_string())];
        v.extend(framdrop_engine::available_video_encoders());
        v
    });
    ui.set_encoders(Rc::new(VecModel::from(
        config::encoder_list().iter().map(|(_, l)| SharedString::from(l.as_str())).collect::<Vec<_>>(),
    )).into());
    settings_to_ui(&ui, &settings);
    // Pro account (#40 Phase 2): if a session is stored, revalidate the Pro entitlement
    // against Firestore in the background and refresh the badge (the stored email is
    // kept — the refresh endpoint doesn't return it).
    if !settings.account_refresh_token.is_empty() {
        let uiw = ui.as_weak();
        let rt = settings.account_refresh_token.clone();
        std::thread::spawn(move || {
            let res = auth::refresh(&rt);
            let _ = slint::invoke_from_event_loop(move || {
                let ui = match uiw.upgrade() { Some(u) => u, None => return };
                if let Ok(acc) = res {
                    let mut s = load_settings();
                    if !acc.uid.is_empty() { s.account_uid = acc.uid; }
                    s.account_refresh_token = acc.refresh_token;
                    s.account_pro = acc.pro;
                    save_settings(&s);
                    ui.set_account_uid(SharedString::from(s.account_uid.as_str()));
                    ui.set_account_pro(acc.pro);
                }
            });
        });
    }
    // Populate the (dynamic, scene-grouped) hotkey rows + master enable (#12).
    ui.set_hotkeys_enabled(app.borrow().hotkeys_enabled);
    set_hotkey_rows(&ui, &app.borrow());
    set_collections(&ui, &app.borrow());
    set_stream_targets(&ui);
    ui.set_rec_folder(SharedString::from(rec_dir.as_str()));
    {
        let a = app.borrow();
        ui.set_transition_index(a.transition_kind as i32);
        ui.set_transition_ms(SharedString::from(a.transition_ms.to_string().as_str()));
        ui.set_stinger_path(SharedString::from(a.stinger_path.as_str()));
        ui.set_stinger_name(SharedString::from(stinger_basename(&a.stinger_path).as_str()));
        ui.set_stinger_point(SharedString::from(a.stinger_point_ms.to_string().as_str()));
    }
    refresh(&ui, &scenes_m, &sources_m, &audio_m, &app.borrow());
    // If the loaded scene collection has a Tip Overlay, start its sidecar now (on a
    // free port) and re-point the overlay at the live URL — the saved port may be
    // taken this session, so the overlay/QR must follow whatever port we bind.
    {
        let mut app_mut = app.borrow_mut();
        let has_tip = app_mut.scenes.iter()
            .any(|sc| sc.items.iter().any(|it| it.name.starts_with(TIP_SOURCE_PREFIX)));
        if has_tip { ensure_tip_server(&mut app_mut); }
    }

    macro_rules! on {
        ($setter:ident, |$app:ident $(, $arg:ident: $argty:ty)?| $body:block) => {{
            let app_rc = app.clone(); let uiw = ui.as_weak();
            let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
            ui.$setter(move |$($arg: $argty)?| {
                { #[allow(unused_mut)] let mut $app = app_rc.borrow_mut(); $body }
                // Regenerate per-scene/source hotkey rows (auto add/remove with sources).
                app_rc.borrow_mut().rebuild_hotkeys();
                if let Some(ui) = uiw.upgrade() {
                    refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
                    set_hotkey_rows(&ui, &app_rc.borrow());
                }
                // Persist scenes/sources/filters/audio after every discrete change
                // (continuous drag/volume handlers are wired manually and excluded).
                save_scene_collection(&app_rc.borrow());
            });
        }};
    }

    on!(on_switch_scene, |app, idx: i32| {
        let i = idx as usize;
        if i >= app.scenes.len() { return; }
        app.clear_interact();
        app.marked.clear(); // multi-select is per-scene (#24)
        if app.studio_mode {
            // Studio mode: clicking a scene queues it as the preview; "Take"
            // commits it to program. The edit target becomes this scene.
            app.preview_idx = i;
            app.selected = 0;
        } else {
            app.go_to_program(i);
        }
        app.sync_preview_showing();
    });
    on!(on_add_scene, |app| {
        // Reuse the lowest free "Scene N" number so deleting then re-adding doesn't
        // keep climbing (delete Scene 2, add → Scene 2 again, not Scene 3).
        let mut n = 1u32;
        while app.scenes.iter().any(|s| s.name == format!("Scene {n}")) { n += 1; }
        app.scene_n = n; let name = format!("Scene {n}");
        let sc = app.engine.create_scene(&name);
        app.scenes.push(SceneModel { name, scene: sc, items: Vec::new(), audio: Vec::new() });
        let new_idx = app.scenes.len() - 1;
        // New scenes inherit the first scene's standalone audio (Mic + Desktop by
        // default) so a fresh scene has your voice/desktop without re-adding them —
        // but as INDEPENDENT copies, not the same shared source. Sharing one source
        // across scenes made its volume/mute "universal" (a change in one scene hit
        // every scene); each scene now gets its own device entry it can set freely.
        let inherit: Vec<usize> = app.scenes.first()
            .map(|s| s.audio.iter()
                .filter_map(|m| app.audio.iter().position(|a| a.source.as_raw() == m.src))
                .collect())
            .unwrap_or_default();
        for ai in inherit {
            if let Some(new_ai) = clone_standalone_audio(&mut app, ai) {
                app.add_audio_member(new_idx, new_ai);
            }
        }
        // Desktop Audio is the default for every scene: if the inherited set has no
        // desktop output capture (e.g. it was removed from the first scene, or there
        // are no scenes to inherit from), add a fresh independent one so a new scene
        // always captures system audio without re-adding it by hand.
        let has_desktop = app.scenes[new_idx].audio.iter().any(|m|
            app.audio.iter().any(|a| a.source.as_raw() == m.src
                && a.source.type_id() == "wasapi_output_capture"));
        if !has_desktop {
            let mut name = "Desktop Audio".to_string();
            let mut n = 2;
            while name_taken(&app, &name) { name = format!("Desktop Audio {n}"); n += 1; }
            let s = app.engine.create_audio_output_capture(&name);
            s.set_audio_mixers(1); // track 1 only by default (#31)
            let meter = Volmeter::new(&s);
            app.audio.push(AudioModel { name, source: s, embedded: false, meter, ptt: false });
            let ai = app.audio.len() - 1;
            app.add_audio_member(new_idx, ai);
        }
        if app.studio_mode { app.preview_idx = new_idx; } else { app.go_to_program(new_idx); }
        app.sync_preview_showing();
        push_undo(&mut app, UndoOp::AddScene { idx: new_idx });
    });
    {
        // Manually wired (the `on!` macro supports only one argument).
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_rename_scene(move |idx, name| {
            {
                let mut app = app_rc.borrow_mut();
                let i = idx as usize;
                if i >= app.scenes.len() { return; }
                let old = app.scenes[i].name.clone();
                // Rename the libobs scene source + sync nested-scene references; record
                // the old name for undo only when the rename actually took effect.
                if rename_scene_to(&mut app, i, name.as_str()) {
                    push_undo(&mut app, UndoOp::SceneName { scene: i, name: old });
                }
            }
            app_rc.borrow_mut().rebuild_hotkeys();
            if let Some(ui) = uiw.upgrade() {
                refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
                set_hotkey_rows(&ui, &app_rc.borrow());
            }
            save_scene_collection(&app_rc.borrow());
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_rename_source(move |idx, name| {
            {
                let mut app = app_rc.borrow_mut();
                let scene = app.edit_idx();
                let i = idx as usize;
                if i >= app.scenes[scene].items.len() { return; }
                // Capture the source pointer (stable for undo) + old name before renaming;
                // record undo only when the rename actually took effect.
                let src = app.scenes[scene].items[i]._source.as_raw();
                let old = app.scenes[scene].items[i].name.clone();
                if rename_source_to(&mut app, scene, i, name.as_str()) {
                    push_undo(&mut app, UndoOp::SourceName { scene, src, name: old });
                }
            }
            app_rc.borrow_mut().rebuild_hotkeys();
            if let Some(ui) = uiw.upgrade() {
                refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
                set_hotkey_rows(&ui, &app_rc.borrow());
            }
            save_scene_collection(&app_rc.borrow());
        });
    }
    on!(on_delete_scene, |app, idx: i32| {
        let i = idx as usize;
        if app.scenes.len() <= 1 || i >= app.scenes.len() { return; } // always keep one scene
        // Snapshot the scene for undo BEFORE anything is released (settings/filters
        // are read from the live sources). Group children/nested scenes recreate via
        // the same path as duplicate; standalone-audio membership is restored by name.
        let was_active = app.active == i;
        let descs: Vec<ItemDesc> = app.scenes[i].items.iter().map(snapshot_item).collect();
        let audio: Vec<String> = app.scenes[i].audio.iter()
            .filter_map(|m| app.audio.iter().find(|a| a.source.as_raw() == m.src).map(|a| a.name.clone()))
            .collect();
        let name = app.scenes[i].name.clone();
        push_undo(&mut app, UndoOp::DeleteScene { at: i, name, descs, audio, was_active });
        remove_scene(&mut app, i);
    });
    // --- studio mode + transitions (#11) ---
    on!(on_set_studio_mode, |app, on: bool| {
        app.clear_interact(); // the editable pane/target changes with studio mode
        app.studio_mode = on;
        if on {
            // Stage a DIFFERENT scene in the preview when one exists, so edits to the
            // previewed (queued) scene don't change the live program — that's the whole
            // point of studio mode. With a single scene, preview == program necessarily.
            let len = app.scenes.len();
            app.preview_idx = if len > 1 { (app.active + 1) % len } else { app.active };
            app.selected = 0;
        }
        app.sync_preview_showing();
    });
    on!(on_set_transition, |app, idx: i32| {
        app.transition_kind = idx as u8;
        rebuild_transition(&mut app);
    });
    on!(on_set_transition_ms, |app, txt: SharedString| {
        if let Ok(v) = txt.as_str().trim().parse::<u32>() {
            app.transition_ms = v.clamp(0, 10_000);
        }
    });
    // Stinger (#36): pick a video / set the swap point. Both rebuild the program
    // transition so the change takes effect on the next scene switch.
    on!(on_set_stinger_path, |app, path: SharedString| {
        app.stinger_path = path.as_str().to_string();
        rebuild_transition(&mut app);
    });
    on!(on_set_stinger_point, |app, txt: SharedString| {
        if let Ok(v) = txt.as_str().trim().parse::<u32>() {
            app.stinger_point_ms = v.clamp(0, 60_000);
            if app.transition_kind == 2 { rebuild_transition(&mut app); }
        }
    });
    {
        // Browse for the stinger video file (rfd is allowed; native MessageDialog is not).
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_pick_stinger(move || {
            let file = rfd::FileDialog::new()
                .add_filter("Video", &["mp4", "mov", "mkv", "webm", "avi", "flv", "ts", "m4v"])
                .pick_file();
            if let (Some(path), Ok(mut app)) = (file, app_rc.try_borrow_mut()) {
                let p = path.to_string_lossy().to_string();
                app.stinger_path = p.clone();
                rebuild_transition(&mut app);
                if let Some(ui) = uiw.upgrade() {
                    ui.set_stinger_path(SharedString::from(p.as_str()));
                    ui.set_stinger_name(SharedString::from(stinger_basename(&p).as_str()));
                }
            }
        });
    }
    on!(on_take_transition, |app| {
        if app.studio_mode {
            let p = app.preview_idx;
            app.go_to_program(p);
            app.sync_preview_showing();
        }
    });
    // --- replay buffer (#13) ---
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_toggle_replay(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            if app.replay.is_some() {
                app.replay = None; // drop → background finalize
                show_toast(&ui, &mut app, "Replay buffer stopped", false);
            } else {
                let dir = app.rec_dir.clone();
                let fmt = app.rec_format.clone();
                let cfg = app.enc.clone();
                match app.engine.start_replay_buffer(&dir, &fmt, 30, &cfg) {
                    Ok(rb) => {
                        app.replay = Some(rb);
                        show_toast(&ui, &mut app, "Replay buffer started — keeping the last 30s", false);
                    }
                    Err(e) => show_toast(&ui, &mut app, &format!("Replay buffer failed: {e}"), true),
                }
            }
            refresh(&ui, &sm, &srm, &am, &app);
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_save_replay(move || {
            let mut app = app_rc.borrow_mut();
            let ok = app.replay.as_ref().map(|r| r.save()).unwrap_or(false);
            if let Some(ui) = uiw.upgrade() {
                if ok {
                    show_toast(&ui, &mut app, "Replay clip saved to your recordings folder", false);
                } else {
                    show_toast(&ui, &mut app, "Replay buffer is not running", true);
                }
            }
        });
    }
    // --- audio monitoring (#9), sync offset + push-to-talk (#10) ---
    on!(on_set_monitoring, |app, kind: i32| {
        if let Some(src) = app.prop_target { src.set_monitoring_type(kind as u8); }
    });
    {
        // Continuous slider — apply directly, no per-tick disk save (mirrors volume).
        let app_rc = app.clone();
        ui.on_set_sync_offset(move |ms: f32| {
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target { src.set_sync_offset_ms(ms.round() as i64); }
        });
    }
    on!(on_set_ptt, |app, on: bool| {
        if let Some(src) = app.prop_target {
            let raw = src.as_raw();
            if let Some(a) = app.audio.iter_mut().find(|a| a.source.as_raw() == raw) {
                a.ptt = on;
                // PTT sources idle muted; the held key unmutes them.
                a.source.set_muted(on);
            }
        }
        // Enable the global PTT key while any source uses push-to-talk.
        let any_ptt = app.audio.iter().any(|a| a.ptt);
        hotkeys::set_ptt_enabled(any_ptt);
    });
    // Recording-track assignment (#31): flip a track bit on the open audio source.
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_toggle_audio_track(move |t| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            {
                let app = app_rc.borrow();
                if let Some(src) = app.prop_target {
                    let mut mask = src.audio_mixers();
                    mask ^= 1u32 << (t as u32);
                    if mask == 0 { mask = 1; } // never leave a source on no track
                    src.set_audio_mixers(mask);
                    ui.set_prop_tracks(mask as i32);
                }
            }
            save_scene_collection(&app_rc.borrow());
        });
    }
    // Pause / resume the in-progress recording (#31).
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_toggle_record_pause(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            if let Some(rec) = app.recording.as_ref() {
                rec.set_paused(!rec.is_paused());
                ui.set_record_paused(rec.is_paused());
            }
        });
    }
    on!(on_select_source, |app, idx: i32| { app.clear_interact(); app.selected = idx as usize; app.marked.clear(); });
    // Ctrl-click multi-select for grouping (#24): toggle the row's source in the
    // marked set (held by raw ptr). Plain selection clears it (above).
    on!(on_toggle_mark, |app, idx: i32| {
        let a = app.edit_idx();
        if let Some(raw) = app.scenes[a].items.get(idx as usize).map(|it| it._source.as_raw()) {
            if let Some(p) = app.marked.iter().position(|&r| r == raw) { app.marked.remove(p); }
            else { app.marked.push(raw); }
            app.selected = idx as usize; // keep the last-touched row as the transform anchor
        }
    });
    on!(on_group_marked, |app| { group_marked(&mut app); });
    // Source-row click: select on a single click; a fast second click on the same row
    // opens its Properties. Slint's own `double-clicked` can't be used here because
    // selecting rebuilds the row list (recreating the elements and resetting Slint's
    // click counter), so the double-click is timed in Rust.
    {
        let app_rc = app.clone(); let uiw = ui.as_weak(); let fm = filters_m.clone();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_source_row_clicked(move |idx| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let open_props = {
                let mut app = app_rc.borrow_mut();
                app.clear_interact();
                let i = idx as usize;
                let now = Instant::now();
                let dbl = app.last_src_click
                    .map(|(li, lt)| li == i && now.duration_since(lt) < Duration::from_millis(400))
                    .unwrap_or(false);
                app.selected = i;
                app.marked.clear(); // a plain click resets the multi-select set (#24)
                // A confirmed double-click won't re-trigger on a third quick click.
                app.last_src_click = if dbl { None } else { Some((i, now)) };
                let a = app.edit_idx();
                dbl && app.scenes[a].items.get(i).map(|it| !it.is_group).unwrap_or(false)
            };
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
            if open_props {
                let mut app = app_rc.borrow_mut();
                let a = app.edit_idx(); let s = app.selected;
                if s < app.scenes[a].items.len() {
                    // A Tip Overlay's "properties" is its Tip Jar (UPI + pairing QR),
                    // matching the right-click → Properties path (see `on_open_props`).
                    if app.scenes[a].items[s].name.starts_with(TIP_SOURCE_PREFIX) {
                        drop(app);
                        view::populate_tip(&ui);
                    } else {
                        let src = app.scenes[a].items[s]._source;
                        populate_props(&ui, &mut app, src, &fm);
                    }
                }
            }
        });
    }
    on!(on_toggle_source_visible, |app, idx: i32| {
        let a = app.edit_idx(); let i = idx as usize;
        if i < app.scenes[a].items.len() {
            let item = app.scenes[a].items[i].item; // Copy handle: release the borrow
            let was = item.is_visible();
            item.set_visible(!was);
            push_undo(&mut app, UndoOp::Visible { scene: a, item: i, visible: was });
        }
    });
    on!(on_toggle_source_lock, |app, idx: i32| {
        let a = app.edit_idx(); let i = idx as usize;
        if i < app.scenes[a].items.len() {
            let was = app.scenes[a].items[i].locked;
            push_undo(&mut app, UndoOp::Lock { scene: a, item: i, locked: was });
            app.scenes[a].items[i].locked = !was;
            app.scenes[a].items[i].item.set_locked(!was);
        }
    });
    on!(on_delete_source, |app, idx: i32| {
        app.clear_interact(); // a deleted source must not keep receiving forwarded input
        let a = app.edit_idx(); let i = idx as usize;
        // Releasing fully removes the source (and its registered name) so a re-added
        // default doesn't collide ("Desktop Audio 2"). Group-aware (#24): a group
        // also deletes its children + private scene. Undoable (Ctrl+Z) via snapshot.
        delete_item_undoable(&mut app, a, i);
        if app.selected >= app.scenes[a].items.len() {
            app.selected = app.scenes[a].items.len().saturating_sub(1);
        }
        resync_zorder(&app, a);
    });
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_reorder_source(move |from, delta| {
            {
                let mut app = app_rc.borrow_mut();
                let a = app.edit_idx();
                let len = app.scenes[a].items.len();
                if len == 0 { return; }
                let from = from as usize;
                if from >= len { return; }
                // Drag-reorder is for flat lists; once the scene has groups, the
                // block structure makes raw index moves ambiguous — use the
                // context-menu Move Up/Down (group-aware) instead (#24).
                if app.scenes[a].items.iter().any(|it| it.is_group || it.parent.is_some()) {
                    return;
                }
                let to = ((from as f32 + delta).round() as i64).clamp(0, len as i64 - 1) as usize;
                if to == from { return; }
                let order = scene_order(&app, a);
                push_undo(&mut app, UndoOp::Order { scene: a, order });
                let it = app.scenes[a].items.remove(from);
                app.scenes[a].items.insert(to, it);
                app.selected = to;
                resync_zorder(&app, a); // top of list = front
            }
            if let Some(ui) = uiw.upgrade() { refresh(&ui, &sm, &srm, &am, &app_rc.borrow()); }
            save_scene_collection(&app_rc.borrow());
        });
    }
    on!(on_remove_selected, |app| {
        app.clear_interact(); // a deleted source must not keep receiving forwarded input
        let a = app.edit_idx(); let i = app.selected;
        delete_item_undoable(&mut app, a, i); // group-aware (#24); see on_delete_source
        if app.selected > 0 && app.selected >= app.scenes[a].items.len() {
            app.selected = app.scenes[a].items.len().saturating_sub(1);
        }
        resync_zorder(&app, a);
    });
    on!(on_duplicate_source, |app, idx: i32| {
        duplicate_source(&mut app, idx as usize);
    });
    on!(on_duplicate_scene, |app, idx: i32| {
        duplicate_scene(&mut app, idx as usize);
    });
    // --- source groups (#24) ---
    on!(on_group_source, |app, idx: i32| { group_selected(&mut app, idx as usize); });
    on!(on_ungroup_source, |app, idx: i32| { ungroup_group(&mut app, idx as usize); });
    on!(on_remove_from_group, |app, idx: i32| { remove_from_group(&mut app, idx as usize); });
    on!(on_toggle_group_collapse, |app, idx: i32| { toggle_group_collapse(&mut app, idx as usize); });
    // --- scene collections (#27) ---
    // Manually wired (these swap the whole graph, so they also refresh the
    // collections dropdown via set_collections, which the `on!` macro doesn't).
    macro_rules! on_collection {
        ($setter:ident, |$app:ident $(, $arg:ident: $argty:ty)?| $body:block) => {{
            let app_rc = app.clone(); let uiw = ui.as_weak();
            let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
            ui.$setter(move |$($arg: $argty)?| {
                { #[allow(unused_mut)] let mut $app = app_rc.borrow_mut(); $body }
                app_rc.borrow_mut().rebuild_hotkeys();
                if let Some(ui) = uiw.upgrade() {
                    refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
                    set_hotkey_rows(&ui, &app_rc.borrow());
                    set_collections(&ui, &app_rc.borrow());
                }
                save_scene_collection(&app_rc.borrow());
            });
        }};
    }
    on_collection!(on_switch_collection, |app, name: SharedString| {
        // Card click sends the collection name; switching to the active one is a
        // no-op (avoids a needless graph teardown/rebuild and preview flicker).
        if name.as_str() != app.collection {
            switch_collection(&mut app, name.as_str());
        }
    });
    on_collection!(on_new_collection, |app| { new_collection(&mut app); });
    on_collection!(on_duplicate_collection, |app| { duplicate_collection(&mut app); });
    on_collection!(on_delete_collection, |app| { delete_collection(&mut app); });
    on_collection!(on_rename_collection, |app, name: SharedString| {
        rename_collection(&mut app, name.as_str());
    });
    // Search box (#27 UI): re-render the collection cards filtered by the query.
    // Read-only — no save/teardown, just repopulate the list model.
    {
        let app_rc = app.clone();
        let uiw = ui.as_weak();
        ui.on_filter_collections(move || {
            if let Some(ui) = uiw.upgrade() {
                set_collections(&ui, &app_rc.borrow());
            }
        });
    }
    on!(on_move_up, |app| {
        // Group-aware (#24): a child reorders within its group; a top-level entry
        // (leaf or group) moves above the previous top-level block as a unit.
        let a = app.edit_idx(); let i = app.selected;
        let n = app.scenes[a].items.len();
        if i == 0 || i >= n { return; }
        let order = scene_order(&app, a);
        push_undo(&mut app, UndoOp::Order { scene: a, order });
        if app.scenes[a].items[i].parent.is_some() {
            if app.scenes[a].items[i - 1].parent == app.scenes[a].items[i].parent
                && !app.scenes[a].items[i - 1].is_group
            {
                app.scenes[a].items[i].item.move_up();
                app.scenes[a].items.swap(i, i - 1);
                app.selected = i - 1;
            }
            return;
        }
        let (_s, e) = block_range(&app.scenes[a].items, i);
        if let Some(p) = (0..i).rev().find(|&j| app.scenes[a].items[j].parent.is_none()) {
            app.scenes[a].items[p..e].rotate_left(i - p);
            app.selected = p;
            resync_zorder(&app, a);
        }
    });
    on!(on_move_down, |app| {
        let a = app.edit_idx(); let i = app.selected;
        let n = app.scenes[a].items.len();
        if i >= n { return; }
        let order = scene_order(&app, a);
        push_undo(&mut app, UndoOp::Order { scene: a, order });
        if app.scenes[a].items[i].parent.is_some() {
            if i + 1 < n && app.scenes[a].items[i + 1].parent == app.scenes[a].items[i].parent {
                app.scenes[a].items[i].item.move_down();
                app.scenes[a].items.swap(i, i + 1);
                app.selected = i + 1;
            }
            return;
        }
        let (_s, e) = block_range(&app.scenes[a].items, i);
        if e >= n { return; }
        let (_s2, e2) = block_range(&app.scenes[a].items, e);
        app.scenes[a].items[i..e2].rotate_left(e - i);
        app.selected = i + (e2 - e);
        resync_zorder(&app, a);
    });
    // Transform helpers (#26): center on / fit to the canvas.
    on!(on_align_h, |app| {
        let (a, s) = (app.edit_idx(), app.selected);
        let cw = app.canvas_w as f32;
        if app.scenes.get(a).and_then(|sc| sc.items.get(s)).map(|it| it.locked).unwrap_or(true) { return; }
        record_transform(&mut app, a, s);
        let it = &mut app.scenes[a].items[s];
        it.bx = (cw - it.bw) / 2.0;
        it.apply_box();
    });
    on!(on_align_v, |app| {
        let (a, s) = (app.edit_idx(), app.selected);
        let ch = app.canvas_h as f32;
        if app.scenes.get(a).and_then(|sc| sc.items.get(s)).map(|it| it.locked).unwrap_or(true) { return; }
        record_transform(&mut app, a, s);
        let it = &mut app.scenes[a].items[s];
        it.by = (ch - it.bh) / 2.0;
        it.apply_box();
    });
    on!(on_fit_source, |app| {
        let (a, s) = (app.edit_idx(), app.selected);
        let (cw, ch) = (app.canvas_w as f32, app.canvas_h as f32);
        if app.scenes.get(a).and_then(|sc| sc.items.get(s)).map(|it| it.locked).unwrap_or(true) { return; }
        record_transform(&mut app, a, s);
        let it = &mut app.scenes[a].items[s];
        it.bx = 0.0; it.by = 0.0; it.bw = cw; it.bh = ch;
        it.apply_box();
    });
    on!(on_toggle_interact, |app| {
        // OBS/Streamlabs-style "Interact" (#20): pop the selected browser out into
        // its own top-level window rendering the source full-bleed at native size, so
        // it can be clicked/scrolled/typed freely with no scene crop/transform. No-op
        // for non-browser sources. Toggling it again (or closing the window) tears down.
        let a = app.edit_idx(); let s = app.selected;
        let target = app.scenes[a].items.get(s)
            .filter(|it| it._source.type_id() == "browser_source")
            .map(|it| (it._source.as_raw(), it._source.width().max(1), it._source.height().max(1), it.name.clone()));
        match target {
            Some((raw, _, _, _)) if app.interacting == Some(raw) => app.clear_interact(),
            Some((raw, w, h, name)) => {
                app.clear_interact(); // drop any prior target first
                let ww = w.min(1600) as i32;
                let wh = h.min(900) as i32;
                if let Some(win) = gpu_preview::create_interact_window(&format!("Interact — {name}"), ww, wh) {
                    let (cw, ch) = win.client_size();
                    let preview = Preview::new(win.hwnd(), cw, ch);
                    preview.state().lock().unwrap().single_source = raw;
                    gpu_preview::set_interact_target(&preview.state(), raw);
                    framdrop_engine::send_focus_raw(raw, true);
                    win.show();
                    app.interact_preview = Some(preview);
                    app.interact_win = Some(win);
                    app.interacting = Some(raw);
                }
            }
            None => app.clear_interact(),
        }
    });
    // Reload a browser source's page (context-menu "Refresh"). No-op for non-browsers.
    on!(on_refresh_browser, |app, i: i32| {
        let a = app.edit_idx();
        if let Some(it) = app.scenes[a].items.get(i as usize) {
            if it._source.type_id() == "browser_source" {
                it._source.refresh_browser();
            }
        }
    });
    // Add Source — manual (not the `on!` macro) so a "Tip Overlay" add can open the
    // Tip Jar config (UPI + pairing QR) right after, mirroring the macro's refresh.
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_add_source(move |kind| {
            let is_tip = kind.as_str() == "tip";
            { add_source_kind(&mut app_rc.borrow_mut(), kind.as_str()); }
            app_rc.borrow_mut().rebuild_hotkeys();
            if let Some(ui) = uiw.upgrade() {
                refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
                set_hotkey_rows(&ui, &app_rc.borrow());
                if is_tip { view::populate_tip(&ui); }
            }
            save_scene_collection(&app_rc.borrow());
        });
    }
    // Tip Jar: re-open the config (UPI + pairing QR) for an existing Tip Overlay.
    {
        let uiw = ui.as_weak();
        ui.on_open_tip_config(move || {
            if let Some(ui) = uiw.upgrade() { view::populate_tip(&ui); }
        });
    }
    // Tip Jar: save the UPI id + sound toggle and relaunch the server so the new UPI
    // takes effect (the sidecar reads config from its environment at launch).
    {
        let uiw = ui.as_weak();
        ui.on_tip_apply(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut s = load_settings();
            s.tip_upi = ui.get_tip_upi().to_string();
            s.tip_sound = ui.get_tip_sound();
            if s.tip_token.trim().is_empty() { s.tip_token = tip::gen_token(); }
            // Relaunch keeps the same port when it's still free (the server just freed
            // it); persist whatever it resolves to.
            match tip::restart(&s.tip_token, &s.tip_upi, s.tip_port) {
                Ok(p) => s.tip_port = p,
                Err(e) => eprintln!("tip server: {e}"),
            }
            save_settings(&s);
            ui.set_show_tip_config(false);
        });
    }
    // FramDrop Pro (#40 Phase 2): "Sign in with Google". The flow blocks (browser +
    // network), so run it off-thread and marshal the result back to the UI via the
    // Slint event loop. Persists the session + entitlement on success.
    {
        let uiw = ui.as_weak();
        ui.on_sign_in_google(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            if ui.get_account_signing_in() { return; } // already in progress
            ui.set_account_status(SharedString::from(""));
            ui.set_account_signing_in(true);
            let uiw2 = ui.as_weak();
            std::thread::spawn(move || {
                let result = auth::sign_in();
                let _ = slint::invoke_from_event_loop(move || {
                    let ui = match uiw2.upgrade() { Some(u) => u, None => return };
                    ui.set_account_signing_in(false);
                    match result {
                        Ok(acc) => {
                            let mut s = load_settings();
                            s.account_email = acc.email.clone();
                            s.account_uid = acc.uid.clone();
                            s.account_refresh_token = acc.refresh_token.clone();
                            s.account_pro = acc.pro;
                            save_settings(&s);
                            ui.set_account_email(SharedString::from(acc.email.as_str()));
                            ui.set_account_uid(SharedString::from(acc.uid.as_str()));
                            ui.set_account_pro(acc.pro);
                        }
                        Err(e) => ui.set_account_status(SharedString::from(e.as_str())),
                    }
                });
            });
        });
    }
    // Sign out: clear the persisted session (a client-side flag, so this is the whole
    // of it — there's no server state to revoke for the advisory entitlement).
    {
        let uiw = ui.as_weak();
        ui.on_sign_out_account(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut s = load_settings();
            s.account_email.clear();
            s.account_uid.clear();
            s.account_refresh_token.clear();
            s.account_pro = false;
            save_settings(&s);
            ui.set_account_email(SharedString::from(""));
            ui.set_account_uid(SharedString::from(""));
            ui.set_account_pro(false);
            ui.set_account_status(SharedString::from(""));
        });
    }
    // Categorized "Add Source" picker (replaces the old inline dropdown).
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_open_add_source(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            {
                let mut app = app_rc.borrow_mut();
                app.add_category = "all".into();
                app.add_search.clear();
                app.add_selected = None;
            }
            ui.set_add_active_cat("all".into());
            ui.set_add_search_text("".into());
            refresh_add_rows(&ui, &app_rc.borrow());
            ui.set_show_add_source(true);
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_set_add_category(move |cat| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            {
                let mut app = app_rc.borrow_mut();
                app.add_category = cat.to_string();
                app.add_selected = None;
            }
            ui.set_add_active_cat(cat);
            refresh_add_rows(&ui, &app_rc.borrow());
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_set_add_search(move |q| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            {
                let mut app = app_rc.borrow_mut();
                app.add_search = q.to_string();
                app.add_selected = None;
            }
            refresh_add_rows(&ui, &app_rc.borrow());
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_select_add(move |idx| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let i = idx as usize;
            let rows = ui.get_add_rows();
            if let Some(row) = rows.row_data(i) {
                let cat = if row.is_scene { "Existing scene".to_string() } else { row.desc.to_string() };
                app_rc.borrow_mut().add_selected = Some(AddSel {
                    id: row.id.to_string(), is_scene: row.is_scene,
                });
                ui.set_add_selected(idx);
                ui.set_add_sel_name(row.name);
                ui.set_add_sel_cat(SharedString::from(cat.as_str()));
                ui.set_add_can_add(true);
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_confirm_add(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let sel = app_rc.borrow().add_selected.clone();
            let mut is_tip = false;
            if let Some(sel) = sel {
                is_tip = !sel.is_scene && sel.id == "tip";
                let mut app = app_rc.borrow_mut();
                if sel.is_scene {
                    add_scene_source(&mut app, &sel.id);
                } else {
                    add_source_kind(&mut app, &sel.id);
                }
            }
            ui.set_show_add_source(false);
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
            // A Tip Overlay opens its Tip Jar (UPI id + pairing QR) right after being
            // added, so you can scan to pair the companion app immediately.
            if is_tip { view::populate_tip(&ui); }
            save_scene_collection(&app_rc.borrow());
        });
    }

    {
        // Wired manually (not via `on!`): stopping with confirm enabled opens the
        // in-app confirm modal (see `on_confirm_yes`) rather than a native dialog.
        // Native modal dialogs stall the Slint event loop / hide behind the window
        // — that was the "can't stop / can't close" freeze.
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_toggle_record(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let is_recording = app_rc.borrow().recording.is_some();
            if is_recording {
                if app_rc.borrow().confirm_stop {
                    let mut app = app_rc.borrow_mut();
                    app.pending_start = None;
                    app.pending_stop = Some(PendingStop::Record);
                    drop(app);
                    ui.set_confirm_msg("Stop recording?".into());
                    ui.set_confirm_action("Stop".into());
                    ui.set_confirm_danger(true);
                    ui.set_show_confirm(true);
                    return;
                }
                let rec = app_rc.borrow_mut().recording.take();
                if let Some(rec) = rec { rec.stop(); }
                app_rc.borrow_mut().record_start = None;
            } else {
                // Confirm before starting — never begin a recording on an accidental
                // single click. The actual start runs in `on_confirm_yes`.
                let mut app = app_rc.borrow_mut();
                app.pending_stop = None;
                app.pending_start = Some(PendingStart::Record);
                drop(app);
                ui.set_confirm_msg("Start recording?".into());
                ui.set_confirm_action("Start".into());
                ui.set_confirm_danger(false);
                ui.set_show_confirm(true);
                return;
            }
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
            save_scene_collection(&app_rc.borrow());
        });
    }

    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_toggle_stream(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            // Both starting and stopping defer to the in-app confirm modal
            // (handled in `on_confirm_yes`) instead of a native dialog — and a
            // stream never goes live on an accidental single click.
            if app_rc.borrow().streaming.is_some() {
                if app_rc.borrow().confirm_stop {
                    let mut app = app_rc.borrow_mut();
                    app.pending_start = None;
                    app.pending_stop = Some(PendingStop::Stream);
                    drop(app);
                    ui.set_confirm_msg("Stop streaming?".into());
                    ui.set_confirm_action("Stop".into());
                    ui.set_confirm_danger(true);
                    ui.set_show_confirm(true);
                    return;
                }
                let mut app = app_rc.borrow_mut();
                if let Some(s) = app.streaming.take() { s.stop(); }
                app.stream_start = None;
                // A recording started alongside the stream stops with it.
                if app.auto_record {
                    if let Some(r) = app.recording.take() { r.stop(); }
                    app.record_start = None;
                }
            } else {
                // No key set → jump straight to Settings (nothing to confirm yet).
                if ui.get_stream_key().to_string().trim().is_empty() {
                    ui.set_show_settings(true);
                    return;
                }
                let mut app = app_rc.borrow_mut();
                app.pending_stop = None;
                app.pending_start = Some(PendingStart::Stream);
                drop(app);
                ui.set_confirm_msg("Start streaming?".into());
                ui.set_confirm_action("Start".into());
                ui.set_confirm_danger(false);
                ui.set_show_confirm(true);
                return;
            }
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
        });
    }

    {
        // The confirm modal's "Stop" button: perform the deferred stop. Each take()
        // is its own short borrow; `*.stop()` hands off to a background finalizer
        // so the UI thread never blocks on the muxer/RTMP flush.
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_confirm_yes(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let pending = app_rc.borrow_mut().pending_stop.take();
            let pending_start = app_rc.borrow_mut().pending_start.take();
            match pending {
                Some(PendingStop::Record) => {
                    let rec = app_rc.borrow_mut().recording.take();
                    if let Some(rec) = rec { rec.stop(); }
                    app_rc.borrow_mut().record_start = None;
                }
                Some(PendingStop::Stream) => {
                    let s = app_rc.borrow_mut().streaming.take();
                    if let Some(s) = s { s.stop(); }
                    app_rc.borrow_mut().stream_start = None;
                    // A recording started alongside the stream stops with it.
                    if app_rc.borrow().auto_record {
                        let rec = app_rc.borrow_mut().recording.take();
                        if let Some(rec) = rec { rec.stop(); }
                        app_rc.borrow_mut().record_start = None;
                    }
                }
                None => {}
            }
            // Deferred start (the "Start …?" confirm was accepted).
            match pending_start {
                Some(PendingStart::Record) => begin_recording(&mut app_rc.borrow_mut(), &ui),
                Some(PendingStart::Stream) => begin_streaming(&mut app_rc.borrow_mut(), &ui),
                None => {}
            }
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
            save_scene_collection(&app_rc.borrow());
        });
    }

    // --- auto-configuration wizard (#32) ---
    // Fills the Output settings form with a sensible encoder/bitrate/resolution/fps
    // for the entered upload speed; the user reviews and clicks Save (the normal
    // settings-apply path persists + reconfigures).
    {
        let uiw = ui.as_weak();
        ui.on_run_auto_config(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let upload = ui.get_autocfg_upload().trim().parse::<f64>().unwrap_or(10.0).clamp(1.0, 1000.0);
            let prefer_quality = ui.get_autocfg_quality();
            let mut s = settings_from_ui(&ui);
            config::auto_configure(&mut s, upload, prefer_quality);
            settings_to_ui(&ui, &s);
        });
    }

    // --- multistream destinations (#30) ---
    // Persisted directly to config.json (in %APPDATA%); add/remove/toggle rebuild the
    // editor model, while the text setters only save (re-setting the model mid-type
    // would fight the LineEdit's cursor).
    {
        let uiw = ui.as_weak();
        ui.on_add_stream_target(move || {
            let mut s = load_settings();
            s.stream_targets.push(SavedStreamTarget {
                name: String::new(), server: "rtmp://".into(), key: String::new(), enabled: true,
            });
            save_settings(&s);
            if let Some(ui) = uiw.upgrade() { set_stream_targets(&ui); }
        });
    }
    {
        let uiw = ui.as_weak();
        ui.on_remove_stream_target(move |i| {
            let mut s = load_settings();
            let i = i as usize;
            if i < s.stream_targets.len() { s.stream_targets.remove(i); save_settings(&s); }
            if let Some(ui) = uiw.upgrade() { set_stream_targets(&ui); }
        });
    }
    {
        let uiw = ui.as_weak();
        ui.on_toggle_stream_target(move |i| {
            let mut s = load_settings();
            if let Some(t) = s.stream_targets.get_mut(i as usize) { t.enabled = !t.enabled; save_settings(&s); }
            if let Some(ui) = uiw.upgrade() { set_stream_targets(&ui); }
        });
    }
    ui.on_set_stream_target_name(move |i, v| {
        let mut s = load_settings();
        if let Some(t) = s.stream_targets.get_mut(i as usize) { t.name = v.to_string(); save_settings(&s); }
    });
    ui.on_set_stream_target_server(move |i, v| {
        let mut s = load_settings();
        if let Some(t) = s.stream_targets.get_mut(i as usize) { t.server = v.to_string(); save_settings(&s); }
    });
    ui.on_set_stream_target_key(move |i, v| {
        let mut s = load_settings();
        if let Some(t) = s.stream_targets.get_mut(i as usize) { t.key = v.to_string(); save_settings(&s); }
    });

    // --- audio mixer callbacks ---
    on!(on_add_audio, |app, kind: SharedString| {
        let (name, src) = match kind.as_str() {
            "mic" => {
                let n = format!("Mic / Aux {}", app.audio.len() + 1);
                let s = app.engine.create_audio_input_capture(&n);
                (n, s)
            }
            "app" => {
                let n = format!("Application Audio {}", app.audio.len() + 1);
                let s = app.engine.create_app_audio_capture(&n);
                (n, s)
            }
            "music" => {
                // A music/audio file is a media source added to the current scene as an
                // audio member: it plays while that scene is live and shows in the mixer
                // with volume/mute. Looping is on by default for music.
                let path = match rfd::FileDialog::new()
                    .add_filter("Audio", &["mp3", "aac", "m4a", "wav", "ogg", "flac", "opus", "wma"])
                    .add_filter("Media", &["mp4", "mkv", "mov", "webm", "m4v"])
                    .pick_file()
                {
                    Some(p) => p.to_string_lossy().to_string(),
                    None => return, // cancelled
                };
                let n = format!("Music {}", app.audio.len() + 1);
                let s = app.engine.create_media_source(&n, &path);
                s.set_bool("looping", true);
                (n, s)
            }
            _ => {
                let n = format!("Desktop Audio {}", app.audio.len() + 1);
                let s = app.engine.create_audio_output_capture(&n);
                (n, s)
            }
        };
        src.set_audio_mixers(1); // track 1 only by default (#31)
        let meter = Volmeter::new(&src);
        app.audio.push(AudioModel { name, source: src, embedded: false, meter, ptt: false });
        // Make the new source a member of the scene being edited so it's heard there.
        let e = app.edit_idx();
        let new_idx = app.audio.len() - 1;
        app.add_audio_member(e, new_idx);
    });
    on!(on_toggle_audio_mute, |app, idx: i32| {
        if let Some(a) = app.audio.get(idx as usize) { a.source.set_muted(!a.source.muted()); }
    });
    // Add an existing standalone audio source to the scene being edited (per-scene
    // toggle for a shared source — the "+ <name>" entries in the add-audio menu).
    on!(on_add_audio_to_scene, |app, idx: i32| {
        let e = app.edit_idx();
        app.add_audio_member(e, idx as usize);
    });
    on!(on_remove_audio, |app, idx: i32| {
        let i = idx as usize;
        let info = app.audio.get(i).map(|a| (a.embedded, a.source.as_raw()));
        if let Some((embedded, raw)) = info {
            if embedded {
                // Embedded audio is owned by its video scene item; just drop the row.
                app.audio.remove(i);
            } else {
                // Standalone: remove it from the current scene only (per-scene toggle).
                // If it then belongs to no scene at all, release it entirely.
                let e = app.edit_idx();
                app.remove_audio_member(e, raw);
                if !app.audio_src_in_any_scene(raw) {
                    let a = app.audio.remove(i);
                    app.engine.release_source(&a.source);
                }
            }
        }
    });
    {
        let app_rc = app.clone();
        ui.on_set_audio_volume(move |idx, v| {
            let app = app_rc.borrow();
            if let Some(a) = app.audio.get(idx as usize) { a.source.set_volume(v / 100.0); }
        });
    }

    // Drag-to-move and drag-to-resize (high frequency: update engine + sel props
    // directly, skip the full model rebuild). Locked items are not transformed.
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_nudge_source(move |dx, dy| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            // DIAGNOSTIC: undo drag-staging temporarily disabled (see ui.rs move-ta).
            let a = app.edit_idx(); let s = app.selected;
            if let Some(it) = app.scenes[a].items.get_mut(s) {
                if it.locked { return; }
                it.bx += dx; it.by += dy;
                it.apply_box();
                ui.set_sel_x(it.bx); ui.set_sel_y(it.by);
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_resize_source(move |dw, dh| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            // DIAGNOSTIC: undo drag-staging temporarily disabled (see ui.rs move-ta).
            let a = app.edit_idx(); let s = app.selected;
            if let Some(it) = app.scenes[a].items.get_mut(s) {
                if it.locked { return; }
                it.bw = (it.bw + dw).max(40.0); it.bh = (it.bh + dh).max(40.0);
                it.apply_box();
                ui.set_sel_w(it.bw); ui.set_sel_h(it.bh);
            }
        });
    }

    {
        // Canvas drag started (move or resize): stage the selected item's transform
        // so the move's first step commits one undo entry for the whole drag.
        let app_rc = app.clone();
        ui.on_begin_transform(move || {
            let mut app = app_rc.borrow_mut();
            let a = app.edit_idx(); let s = app.selected;
            let snap = match app.scenes.get(a).and_then(|sc| sc.items.get(s)) {
                Some(it) if !it.locked => Some((it.bx, it.by, it.bw, it.bh, it.item.crop())),
                _ => None,
            };
            app.pending_transform = snap.map(|(bx, by, bw, bh, crop)| {
                UndoOp::Transform { scene: a, item: s, bx, by, bw, bh, crop }
            });
        });
    }

    // --- per-source properties modal (works for scene + audio sources) ---
    {
        let app_rc = app.clone(); let uiw = ui.as_weak(); let fm = filters_m.clone();
        ui.on_open_props(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            let a = app.edit_idx(); let s = app.selected;
            if s >= app.scenes[a].items.len() { return; }
            // A Tip Overlay's "properties" is its Tip Jar (UPI id + pairing QR), not the
            // raw browser-source URL form — so Properties / double-click re-opens the QR
            // (the same panel that pops up when you first add it).
            if app.scenes[a].items[s].name.starts_with(TIP_SOURCE_PREFIX) {
                drop(app);
                view::populate_tip(&ui);
                return;
            }
            let src = app.scenes[a].items[s]._source;
            populate_props(&ui, &mut app, src, &fm);
        });
    }
    {
        // Open the Filters modal directly for the selected source (context menu,
        // #19/#21/#22). Sets the target + filter list and which filter kinds to
        // offer (video vs audio), then shows the two-pane Filters overlay.
        let app_rc = app.clone(); let uiw = ui.as_weak(); let fm = filters_m.clone();
        ui.on_open_filters(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            let a = app.edit_idx(); let s = app.selected;
            if s >= app.scenes[a].items.len() { return; }
            let src = app.scenes[a].items[s]._source;
            app.prop_key.clear();
            app.prop_values.clear();
            app.prop_target = Some(src);
            ui.set_filter_has_video(src.has_video());
            ui.set_filter_has_audio(src.has_audio());
            set_filters(&mut app, &fm);
            ui.set_filter_sel(-1);
            ui.set_show_filter_props(true);
        });
    }
    {
        // Open the crop modal for the selected source, seeded with its current crop
        // and the source's base pixel size.
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_open_crop(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            let a = app.edit_idx(); let s = app.selected;
            let it = match app.scenes[a].items.get(s) { Some(it) => it, None => return };
            let (cl, ct, cr, cb) = it.item.crop();
            ui.set_crop_src_w(it._source.width().max(1) as i32);
            ui.set_crop_src_h(it._source.height().max(1) as i32);
            ui.set_crop_left(SharedString::from(cl.to_string().as_str()));
            ui.set_crop_top(SharedString::from(ct.to_string().as_str()));
            ui.set_crop_right(SharedString::from(cr.to_string().as_str()));
            ui.set_crop_bottom(SharedString::from(cb.to_string().as_str()));
            ui.set_show_crop(true);
        });
    }
    {
        // Apply crop: trim the source by the given pixels and shrink the bounds box
        // by the same proportion (keeping the on-screen scale and top-left anchor) so
        // it reads as a true trim rather than a stretch into the same box.
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_confirm_crop(move |l, t, r, b| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let p = |s: SharedString| s.to_string().trim().parse::<i32>().unwrap_or(0).max(0);
            let (mut l, mut t, mut r, mut b) = (p(l), p(t), p(r), p(b));
            {
                let mut app = app_rc.borrow_mut();
                let a = app.edit_idx(); let s = app.selected;
                let (w, h, old) = match app.scenes[a].items.get(s) {
                    Some(it) => (it._source.width().max(1) as i32, it._source.height().max(1) as i32, it.item.crop()),
                    None => return,
                };
                record_transform(&mut app, a, s); // one Ctrl+Z reverts crop + box
                // Keep at least 1px of source visible on each axis.
                if l + r > w - 1 { r = (w - 1 - l).max(0); l = l.min(w - 1); }
                if t + b > h - 1 { b = (h - 1 - t).max(0); t = t.min(h - 1); }
                let it = &mut app.scenes[a].items[s];
                let scale_x = it.bw / (w - old.0 - old.2).max(1) as f32;
                let scale_y = it.bh / (h - old.1 - old.3).max(1) as f32;
                let vis_w = (w - l - r).max(1) as f32;
                let vis_h = (h - t - b).max(1) as f32;
                it.bw = vis_w * scale_x;
                it.bh = vis_h * scale_y;
                it.item.set_crop(l, t, r, b);
                it.item.set_box(it.bx, it.by, it.bw, it.bh);
            }
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
            save_scene_collection(&app_rc.borrow());
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak(); let fm = filters_m.clone();
        ui.on_open_audio_props(move |i| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            if let Some(audio) = app.audio.get(i as usize) {
                let src = audio.source;
                populate_props(&ui, &mut app, src, &fm);
            }
        });
    }
    {
        let app_rc = app.clone(); let fm = filters_m.clone();
        ui.on_add_filter(move |id| {
            let mut app = app_rc.borrow_mut();
            if let Some(src) = app.prop_target {
                let name = match id.as_str() {
                    "noise_suppress_filter" => "Noise Suppression",
                    "gain_filter" => "Gain",
                    "noise_gate_filter" => "Noise Gate",
                    "compressor_filter" => "Compressor",
                    "nvidia_audiofx_filter" => "NVIDIA Noise Removal",
                    "chroma_key_filter" => "Chroma Key",
                    "color_key_filter" => "Color Key",
                    "color_filter" => "Color Correction",
                    "clut_filter" => "Apply LUT",
                    "sharpness_filter" => "Sharpen",
                    other => other,
                };
                src.add_filter(id.as_str(), name);
            }
            set_filters(&mut app, &fm);
            save_scene_collection(&app);
        });
    }
    {
        let app_rc = app.clone(); let fm = filters_m.clone();
        ui.on_remove_filter(move |i| {
            let mut app = app_rc.borrow_mut();
            if let (Some(src), Some(&ptr)) = (app.prop_target, app.prop_filter_ptrs.get(i as usize)) {
                src.remove_filter(ptr);
            }
            set_filters(&mut app, &fm);
            save_scene_collection(&app);
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak(); let fpm = filter_props_m.clone();
        ui.on_open_filter_props(move |i| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            let i = i as usize;
            let ptr = match app.prop_filter_ptrs.get(i) { Some(&p) => p, None => return };
            let title = app.prop_filter_names.get(i).cloned().unwrap_or_default();
            app.prop_edit_filter = ptr;
            app.prop_descs = framdrop_engine::source_properties(ptr);
            fpm.set_vec(prop_rows(&app.prop_descs));
            ui.set_filter_prop_title(SharedString::from(title.as_str()));
            ui.set_show_filter_props(true);
        });
    }
    {
        let app_rc = app.clone(); let fpm = filter_props_m.clone();
        ui.on_set_prop(move |key, value| {
            let app = app_rc.borrow();
            if let Some((idx, d)) = app.prop_descs.iter().enumerate().find(|(_, d)| d.key == key.as_str()) {
                framdrop_engine::set_source_prop(app.prop_edit_filter, d, value as f64);
                // Live-update only the numeric readout for that row (sliders).
                if d.kind == 0 || d.kind == 1 {
                    if let Some(mut row) = fpm.row_data(idx) {
                        row.value = value;
                        row.value_text =
                            SharedString::from(fmt_prop_val(value as f64, d.kind, &d.suffix).as_str());
                        fpm.set_row_data(idx, row);
                    }
                }
            }
        });
    }
    {
        // Pick a file for a path-typed filter property (kind 4, e.g. a LUT image
        // for clut_filter). Applies it live and refreshes the editor row.
        let app_rc = app.clone(); let fpm = filter_props_m.clone();
        ui.on_pick_filter_path(move |key| {
            let mut app = app_rc.borrow_mut();
            let idx = match app.prop_descs.iter().position(|d| d.key == key.as_str()) {
                Some(i) => i,
                None => return,
            };
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("LUT / image", &["cube", "png"])
                .pick_file()
            {
                let p = path.to_string_lossy().to_string();
                framdrop_engine::set_source_prop_string(app.prop_edit_filter, key.as_str(), &p);
                app.prop_descs[idx].path_value = p.clone();
                if let Some(mut row) = fpm.row_data(idx) {
                    row.value_text = SharedString::from(p.as_str());
                    fpm.set_row_data(idx, row);
                }
                save_scene_collection(&app);
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_apply_props(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target {
                if src.type_id() == "browser_source" {
                    // Custom CSS applies in every mode (restyles fonts/colors of the
                    // loaded page or document).
                    src.set_string("css", ui.get_prop_css().as_str());
                    match ui.get_prop_browser_mode() {
                        // Webpage URL.
                        0 => {
                            src.set_bool("is_local_file", false);
                            src.set_string("url", ui.get_prop_url().as_str());
                        }
                        // Local File: the path was already set by pick-html-file; just
                        // ensure local-file mode is on.
                        1 => src.set_bool("is_local_file", true),
                        // Custom HTML: persist the editor text to a managed file and
                        // point the browser at it.
                        2 => {
                            let html = ui.get_prop_html().to_string();
                            if let Some(path) = crate::scenes::write_browser_html(&src.name(), &html) {
                                src.set_string("local_file", &path);
                                src.set_bool("is_local_file", true);
                                ui.set_prop_file(SharedString::from(path.as_str()));
                            }
                        }
                        _ => {}
                    }
                } else if src.type_id() == "text_gdiplus" {
                    src.set_string("text", ui.get_prop_text().as_str());
                    // Font face/size/style. Empty face → keep Arial; size floored at 1
                    // (a large size renders crisp text that the transform can scale).
                    let face = ui.get_prop_font_face().to_string();
                    let face = if face.trim().is_empty() { "Arial".to_string() } else { face };
                    let size = ui.get_prop_font_size().parse::<i64>().unwrap_or(256).max(1);
                    let mut flags = 0i64;
                    if ui.get_prop_font_bold() { flags |= 1; }
                    if ui.get_prop_font_italic() { flags |= 2; }
                    src.set_text_font(&face, size, flags);
                    // Parse "#RRGGBB" (or "RRGGBB") into the 0x00RRGGBB color int.
                    let raw = ui.get_prop_text_color().to_string();
                    let hex = raw.trim().trim_start_matches('#');
                    if let Ok(rgb) = i64::from_str_radix(hex, 16) {
                        src.set_int("color", rgb & 0xFFFFFF);
                    }
                }
            }
            save_scene_collection(&app);
        });
    }
    {
        let app_rc = app.clone();
        ui.on_pick_prop_option(move |i| {
            let app = app_rc.borrow();
            if let (Some(src), Some(v)) = (app.prop_target, app.prop_values.get(i as usize)) {
                if src.type_id() == "game_capture" {
                    // Empty value = the synthetic "any fullscreen game" entry.
                    if v.is_empty() {
                        src.set_string("capture_mode", "any_fullscreen");
                    } else {
                        // Set the window first so the mode switch reconfigures with it.
                        src.set_string("window", v);
                        src.set_string("capture_mode", "window");
                    }
                } else {
                    src.set_string(&app.prop_key, v);
                }
            }
            save_scene_collection(&app);
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_pick_image(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target {
                if src.type_id() == "image_source" {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Images", &["png", "jpg", "jpeg", "bmp", "gif", "webp"])
                        .pick_file()
                    {
                        let p = path.to_string_lossy().to_string();
                        src.set_string("file", &p);
                        ui.set_prop_file(SharedString::from(p.as_str()));
                        save_scene_collection(&app);
                    }
                }
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_pick_media(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target {
                if src.type_id() == "ffmpeg_source" {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Media", &["mp4", "mkv", "mov", "webm", "avi", "flv", "ts", "m4v", "mp3", "aac", "m4a", "wav", "ogg"])
                        .pick_file()
                    {
                        let p = path.to_string_lossy().to_string();
                        src.set_string("local_file", &p);
                        ui.set_prop_file(SharedString::from(p.as_str()));
                        save_scene_collection(&app);
                    }
                }
            }
        });
    }
    {
        let app_rc = app.clone();
        ui.on_set_media_loop(move |on| {
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target {
                if src.type_id() == "ffmpeg_source" {
                    src.set_bool("looping", on);
                    save_scene_collection(&app);
                }
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_pick_html_file(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target {
                if src.type_id() == "browser_source" {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Web pages", &["html", "htm"])
                        .pick_file()
                    {
                        let p = path.to_string_lossy().to_string();
                        src.set_string("local_file", &p);
                        src.set_bool("is_local_file", true);
                        ui.set_prop_file(SharedString::from(p.as_str()));
                        save_scene_collection(&app);
                    }
                }
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_pick_rec_folder(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                let p = dir.to_string_lossy().to_string();
                app_rc.borrow_mut().rec_dir = p.clone();
                ui.set_rec_folder(SharedString::from(p.as_str()));
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_apply_settings(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let s = settings_from_ui(&ui);
            let mut status = String::new();
            {
                let mut app = app_rc.borrow_mut();
                // Output + general settings always apply (used at the next start).
                app.enc = s.encoder_config();
                app.rec_format = s.rec_format().to_string();
                if !s.rec_folder.trim().is_empty() {
                    app.rec_dir = s.rec_folder.clone();
                }
                app.auto_record = s.auto_record_with_stream;
                app.confirm_stop = s.confirm_before_stop;
                // Video/audio can only be re-initialized while idle.
                if app.engine.is_output_active() {
                    status = "Streaming/recording active — video & audio changes apply once stopped.".into();
                } else {
                    let (bw, bh) = s.base_res();
                    let (ow, oh) = s.out_res();
                    match app.engine.reconfigure_video(bw, bh, ow, oh, s.fps(), s.downscale()) {
                        Ok(()) => {
                            // Rescale every source box from the old canvas to the new
                            // one so layouts (and full-canvas captures) stay correct.
                            let sx = bw as f32 / app.canvas_w.max(1) as f32;
                            let sy = bh as f32 / app.canvas_h.max(1) as f32;
                            if (sx - 1.0).abs() > f32::EPSILON || (sy - 1.0).abs() > f32::EPSILON {
                                for scene in &mut app.scenes {
                                    for it in &mut scene.items {
                                        it.bx *= sx; it.by *= sy; it.bw *= sx; it.bh *= sy;
                                        it.item.set_box(it.bx, it.by, it.bw, it.bh);
                                    }
                                }
                                app.undo.clear(); // rescaled boxes invalidate recorded transforms
                            }
                            app.canvas_w = bw;
                            app.canvas_h = bh;
                            ui.set_canvas_w(bw as f32);
                            ui.set_canvas_h(bh as f32);
                        }
                        Err(e) => status = e,
                    }
                    if let Err(e) = app.engine.reconfigure_audio(s.sample_rate(), s.channels()) {
                        if status.is_empty() { status = e; }
                    }
                }
            }
            // Reflect clamped numeric fields back into the UI, then persist.
            ui.set_video_bitrate(SharedString::from(s.video_kbps.to_string().as_str()));
            ui.set_cq_level(SharedString::from(s.cq_level.to_string().as_str()));
            ui.set_keyint_sec(SharedString::from(s.keyint_sec.to_string().as_str()));
            save_settings(&s);
            if status.is_empty() {
                status = "Settings applied and saved.".into();
            }
            ui.set_settings_status(SharedString::from(status.as_str()));
        });
    }

    let uiw = ui.as_weak();
    let timer = Timer::default();
    let mut last_gen = 0u64;
    timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
        let lf = frame_arc.lock().unwrap();
        if lf.generation != last_gen && lf.width > 0 {
            last_gen = lf.generation;
            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&lf.rgba, lf.width, lf.height);
            if let Some(ui) = uiw.upgrade() { ui.set_frame(Image::from_rgba8(buf)); ui.set_has_frame(true); }
        }
    });

    // Audio level meters: refresh each row's level/volume/mute frequently so the
    // bars animate to live audio (set_row_data keeps element/slider identity).
    let meter_timer = Timer::default();
    {
        let app_rc = app.clone();
        let alm = audio_levels_m.clone();
        meter_timer.start(TimerMode::Repeated, Duration::from_millis(40), move || {
            // try_borrow: if a handler is mid-update (e.g. a modal dialog pumped
            // the loop), skip this tick instead of panicking on a double borrow.
            if let Ok(app) = app_rc.try_borrow() {
                alm.set_vec(app.audio.iter().map(|a| a.meter.level()).collect::<Vec<f32>>());
            }
        });
    }

    // Global hotkeys (#12) + push-to-talk (#10): start the keyboard hook, seed the
    // PTT-enabled flag from restored sources, and drain events on a fast timer.
    hotkeys::start();
    hotkeys::set_ptt_enabled(app.borrow().audio.iter().any(|a| a.ptt));
    let hotkey_timer = Timer::default();
    {
        let app_rc = app.clone();
        let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        hotkey_timer.start(TimerMode::Repeated, Duration::from_millis(45), move || {
            let events = hotkeys::drain();
            if events.is_empty() {
                return;
            }
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            // A per-source/audio hotkey toggled state → refresh the panels afterward.
            let mut topo_changed = false;
            for e in events {
                use hotkeys::HotEvent::*;
                match e {
                    // Push-to-talk: unmute/mute all PTT sources while the key is held.
                    PttDown | PttUp => {
                        let want_muted = matches!(e, PttUp);
                        if let Ok(app) = app_rc.try_borrow() {
                            for a in app.audio.iter().filter(|a| a.ptt) {
                                a.source.set_muted(want_muted);
                            }
                        }
                        topo_changed = true;
                    }
                    // A bound action fired: look up what it does and perform it. Global
                    // actions reuse the UI callbacks (which take their own borrow); the
                    // per-source/scene ones act on the app directly.
                    Fire(id) => {
                        let action = app_rc.try_borrow().ok().and_then(|app| app.hotkey_action(id));
                        if let Some(action) = action {
                            use hotkeys::HotAction::*;
                            match action {
                                Stream => ui.invoke_toggle_stream(),
                                Record => ui.invoke_toggle_record(),
                                Replay => ui.invoke_save_replay(),
                                Ptt => {} // handled via PttDown/PttUp
                                SwitchScene(name) => {
                                    let i = app_rc.try_borrow().ok()
                                        .and_then(|app| app.scenes.iter().position(|s| s.name == name));
                                    if let Some(i) = i { ui.invoke_switch_scene(i as i32); }
                                }
                                SourceVisible(scene, src) => {
                                    if let Ok(mut app) = app_rc.try_borrow_mut() {
                                        app.toggle_source_visible_named(&scene, &src);
                                    }
                                    topo_changed = true;
                                }
                                AudioMute(name) => {
                                    if let Ok(mut app) = app_rc.try_borrow_mut() {
                                        app.toggle_audio_muted_named(&name);
                                    }
                                    topo_changed = true;
                                }
                            }
                        }
                    }
                    // Ctrl+Z: pop and apply the most recent reversible edit, then
                    // refresh the panels + selection overlay and persist. Toasts what
                    // was undone (or nothing, silently, when the stack is empty).
                    Undo => {
                        hotkeys::dbg_log("dispatch: Undo event drained from queue");
                        // Returns (label, stack_was_non_empty). `None` label with
                        // empty=true means Ctrl+Z was received but nothing was recorded.
                        let (label, had_op) = match app_rc.try_borrow_mut() {
                            Ok(mut app) => {
                                let had_op = !app.undo.is_empty();
                                let l = perform_undo(&mut app);
                                if l.is_some() { app.rebuild_hotkeys(); }
                                (l, had_op)
                            }
                            Err(_) => (None, false),
                        };
                        if let Some(label) = label {
                            if let Ok(mut app) = app_rc.try_borrow_mut() {
                                show_toast(&ui, &mut app, &format!("Undo: {label}"), false);
                            }
                            if let Ok(app) = app_rc.try_borrow() {
                                refresh(&ui, &sm, &srm, &am, &app);
                                set_hotkey_rows(&ui, &app);
                                save_scene_collection(&app);
                            }
                        } else if !had_op {
                            // Stack empty: a deleted scene collection takes priority over
                            // "nothing to undo" — restore the most recent one (it survives
                            // the collection switch that cleared the per-collection stack).
                            let restored = match app_rc.try_borrow_mut() {
                                Ok(mut app) if !app.deleted_collections.is_empty() => {
                                    restore_deleted_collection(&mut app)
                                }
                                _ => None,
                            };
                            if let Some(name) = restored {
                                if let Ok(app) = app_rc.try_borrow() {
                                    refresh(&ui, &sm, &srm, &am, &app);
                                    set_hotkey_rows(&ui, &app);
                                    set_collections(&ui, &app);
                                }
                                if let Ok(mut app) = app_rc.try_borrow_mut() {
                                    app.rebuild_hotkeys();
                                    show_toast(&ui, &mut app, &format!("Restored collection '{name}'"), false);
                                }
                            } else if let Ok(mut app) = app_rc.try_borrow_mut() {
                                // Ctrl+Z arrived but nothing was recorded — confirm the
                                // shortcut is wired (the op just wasn't recordable).
                                show_toast(&ui, &mut app, "Nothing to undo", false);
                            }
                        }
                    }
                    // A rebind was captured by the hook: apply it to the listening
                    // action, refresh the rows, clear listening, and persist.
                    Rebound => {
                        if let Some(cap) = hotkeys::take_captured() {
                            if let Ok(mut app) = app_rc.try_borrow_mut() { app.apply_capture(cap); }
                        }
                        if let Ok(app) = app_rc.try_borrow() {
                            set_hotkey_rows(&ui, &app);
                            save_hotkeys(&app);
                        }
                        ui.set_hk_listening(-1);
                    }
                }
            }
            if topo_changed {
                if let Ok(app) = app_rc.try_borrow() {
                    refresh(&ui, &sm, &srm, &am, &app);
                    save_scene_collection(&app);
                }
            }
        });
    }

    // Rebind a hotkey (#12): arm the hook to capture the next chord (or single key
    // for push-to-talk) and remember which row is listening.
    {
        let app_rc = app.clone();
        let uiw = ui.as_weak();
        ui.on_rebind_hotkey(move |id| {
            let is_ptt = app_rc.try_borrow().ok()
                .and_then(|app| app.hotkey_action(id as u32)).map(|a| a.is_ptt()).unwrap_or(false);
            if let Ok(mut app) = app_rc.try_borrow_mut() { app.listening_hotkey = Some(id as u32); }
            if is_ptt { hotkeys::listen_key(); } else { hotkeys::listen_combo(); }
            if let Some(ui) = uiw.upgrade() { ui.set_hk_listening(id); }
        });
    }

    // Clear a hotkey's binding (#12).
    {
        let app_rc = app.clone();
        let uiw = ui.as_weak();
        ui.on_clear_hotkey(move |id| {
            if let Ok(mut app) = app_rc.try_borrow_mut() { app.clear_hotkey(id as u32); }
            if let (Some(ui), Ok(app)) = (uiw.upgrade(), app_rc.try_borrow()) {
                set_hotkey_rows(&ui, &app);
                save_hotkeys(&app);
            }
        });
    }

    // Master enable/disable toggle for hotkeys (#12). Updates the live hook state
    // and persists immediately.
    {
        let app_rc = app.clone();
        ui.on_set_hotkeys_enabled(move |on| {
            if let Ok(mut app) = app_rc.try_borrow_mut() {
                app.hotkeys_enabled = on;
                app.push_hotkey_binds();
            }
            if let Ok(app) = app_rc.try_borrow() { save_hotkeys(&app); }
        });
    }

    // Toggle the performance dock (#35). The stats timer fills it while it's open.
    {
        let uiw = ui.as_weak();
        ui.on_toggle_stats(move || {
            if let Some(ui) = uiw.upgrade() { ui.set_show_stats(!ui.get_show_stats()); }
        });
    }

    // Live status-bar stats: program fps + render lag always; elapsed time,
    // dropped-frame % and live bitrate while an output is running. Also retires
    // expired toasts. ~1s cadence — cheap and matches OBS's own status readout.
    let stats_timer = Timer::default();
    {
        let app_rc = app.clone();
        let uiw = ui.as_weak();
        stats_timer.start(TimerMode::Repeated, Duration::from_millis(1000), move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            // try_borrow_mut: skip a tick rather than panic if a handler is mid-update.
            let mut app = match app_rc.try_borrow_mut() { Ok(a) => a, Err(_) => return };

            // Retire an expired toast.
            if let Some(until) = app.toast_until {
                if Instant::now() >= until {
                    app.toast_until = None;
                    ui.set_toast_msg(SharedString::new());
                }
            }

            // Clear the "FINALIZING…" badge once the background flush completes.
            ui.set_finalizing(framdrop_engine::pending_finalizers() > 0);

            // Composited program fps (the preview renders even when idle).
            let r = app.engine.render_stats();
            ui.set_stat_fps(SharedString::from(format!("{:.2} fps", r.fps).as_str()));

            // Performance dock (#35): only do the system queries while it's open.
            if ui.get_show_stats() {
                let sys = app.engine.system_stats(&app.rec_dir);
                ui.set_st_cpu(SharedString::from(format!("{:.1}%", sys.cpu_percent).as_str()));
                ui.set_st_mem(SharedString::from(format!("{:.0} MB", sys.memory_bytes as f64 / 1_048_576.0).as_str()));
                ui.set_st_disk(SharedString::from(
                    if sys.free_disk_bytes == 0 { "—".to_string() }
                    else { format!("{:.1} GB", sys.free_disk_bytes as f64 / 1_073_741_824.0) }.as_str(),
                ));
                ui.set_st_frametime(SharedString::from(format!("{:.1} ms", r.avg_frame_time_ns as f64 / 1_000_000.0).as_str()));
                let render_pct = if r.total_frames > 0 { r.lagged_frames as f64 / r.total_frames as f64 * 100.0 } else { 0.0 };
                let enc_pct = if r.encoded_frames > 0 { r.skipped_frames as f64 / r.encoded_frames as f64 * 100.0 } else { 0.0 };
                ui.set_st_renderlag(SharedString::from(format!("{} ({:.1}%)", r.lagged_frames, render_pct).as_str()));
                ui.set_st_enclag(SharedString::from(format!("{} ({:.1}%)", r.skipped_frames, enc_pct).as_str()));
                ui.set_st_renderlag_warn(render_pct >= 5.0);
                ui.set_st_enclag_warn(enc_pct >= 5.0);
            }

            // Keep the pause button's state in sync (and reset it when not recording).
            ui.set_record_paused(app.recording.as_ref().map(|r| r.is_paused()).unwrap_or(false));
            // Tick the elapsed-time readouts.
            if let Some(t) = app.record_start {
                ui.set_stat_rec(SharedString::from(fmt_elapsed(t.elapsed()).as_str()));
            }
            if let Some(t) = app.stream_start {
                ui.set_stat_live(SharedString::from(fmt_elapsed(t.elapsed()).as_str()));
            }

            // Seconds since the last bitrate sample (guards against drift if a tick
            // is skipped). prev==0 means "first sample after start" → report 0.
            let now = Instant::now();
            let dt = app.last_bitrate_at.map(|p| now.duration_since(p).as_secs_f64()).unwrap_or(1.0).max(0.001);
            app.last_bitrate_at = Some(now);

            if let Some(s) = app.streaming.as_ref().map(|s| s.stats()) {
                // Reconnect state: notify on the drop and on recovery, and keep a
                // persistent "RECONNECTING…" badge in the title bar while retrying.
                ui.set_reconnecting(s.reconnecting);
                if s.reconnecting && !app.reconnecting {
                    show_toast(&ui, &mut app, "Connection lost — reconnecting…", true);
                } else if !s.reconnecting && app.reconnecting {
                    show_toast(&ui, &mut app, "Reconnected to server", false);
                }
                app.reconnecting = s.reconnecting;

                let pct = if s.total_frames > 0 {
                    s.dropped_frames as f64 / s.total_frames as f64 * 100.0
                } else { 0.0 };
                ui.set_stat_dropped(SharedString::from(format!("Dropped: {} ({:.1}%)", s.dropped_frames, pct).as_str()));
                ui.set_stat_dropped_warn(pct >= 1.0 || s.reconnecting);
                let prev = app.last_stream_bytes;
                app.last_stream_bytes = s.total_bytes;
                let kbps = if prev == 0 { 0 } else {
                    (s.total_bytes.saturating_sub(prev) as f64 * 8.0 / 1000.0 / dt).round() as u64
                };
                ui.set_stat_bitrate(SharedString::from(format!("kb/s: {kbps}").as_str()));
            } else if let Some(rs) = app.recording.as_ref().map(|r| r.stats()) {
                // A local recording can't "drop" frames on the network.
                ui.set_stat_dropped(SharedString::from("Dropped: 0 (0.0%)"));
                ui.set_stat_dropped_warn(false);
                let prev = app.last_rec_bytes;
                app.last_rec_bytes = rs.total_bytes;
                let kbps = if prev == 0 { 0 } else {
                    (rs.total_bytes.saturating_sub(prev) as f64 * 8.0 / 1000.0 / dt).round() as u64
                };
                ui.set_stat_bitrate(SharedString::from(format!("kb/s: {kbps}").as_str()));
            } else {
                if app.reconnecting { app.reconnecting = false; ui.set_reconnecting(false); }
                ui.set_stat_dropped(SharedString::from("Dropped: 0 (0.0%)"));
                ui.set_stat_dropped_warn(false);
                ui.set_stat_bitrate(SharedString::from("kb/s: 0"));
            }
        });
    }

    // Zero-copy GPU preview (#15): set up after the event loop starts so the Slint
    // window (and its HWND) exist. A 0ms single-shot fires from inside the loop,
    // creates the obs_display child window over `pv`, and starts a timer that keeps
    // it positioned/sized/visible against the live layout and syncs drag results.
    let gpu_setup = Timer::default();
    if use_gpu_preview {
        let app_rc = app.clone();
        let uiw = ui.as_weak();
        let (sm, srm, am) = (scenes_m.clone(), sources_m.clone(), audio_m.clone());
        // Repeated (not single-shot): the native HWND may not exist until an event-loop
        // iteration after show(), so retry until we get it, then `done` makes it no-op.
        let mut done = false;
        let mut attempts = 0u32;
        gpu_setup.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            if done { return; }
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let hwnd = match window_hwnd(&ui) { Some(h) => h, None => return };
            let sf = ui.window().scale_factor();
            let (px, py) = ((ui.get_pv_x() * sf) as i32, (ui.get_pv_y() * sf) as i32);
            let (pw, ph) = ((ui.get_pv_w() * sf).max(1.0) as i32, (ui.get_pv_h() * sf).max(1.0) as i32);
            // Wait until the layout has settled to a real size — creating the obs_display
            // swapchain at a tiny pre-layout size and only resizing the host window later
            // leaves the backbuffer small and DWM stretches it (the "pixelated" preview).
            // Bail out of the wait after ~2s so an unusually small/offscreen window still
            // gets a preview (the geo timer keeps it sized thereafter).
            attempts += 1;
            if (pw < 64 || ph < 64) && attempts < 40 { return; }
            done = true;
            let win = match gpu_preview::create_child(hwnd, px, py, pw, ph) {
                Some(w) => w,
                None => return, // embedding failed; standby placeholder stays (no crash)
            };
            let preview = Preview::new(win.hwnd(), pw as u32, ph as u32);
            let state = preview.state();
            // Second child window for the studio-mode PREVIEW pane (#5), created hidden.
            // Size it like the program pane (not the collapsed `pp` size, which is 0-wide
            // while studio mode is off) so its backbuffer starts full-resolution; the geo
            // timer resizes it to the pane when studio mode reveals it.
            let (qx, qy) = ((ui.get_pp_x() * sf) as i32, (ui.get_pp_y() * sf) as i32);
            let (pre_win, pre_preview, pre_state) = match gpu_preview::create_child(hwnd, qx, qy, pw, ph) {
                Some(w) => {
                    let p = Preview::new(w.hwnd(), pw as u32, ph as u32);
                    let s = p.state();
                    w.set_visible(false);
                    (Some(w), Some(p), Some(s))
                }
                None => (None, None, None),
            };
            // The program pane is editable until studio mode hands editing to the preview pane.
            gpu_preview::set_state_ptr(&state);
            gpu_preview::set_interactive(win.hwnd());
            // Catch Ctrl+Z via the main window's message proc too, so undo works when
            // focus is on the Slint UI (e.g. the scene list) rather than the preview.
            gpu_preview::subclass_main_for_keys(hwnd);
            ui.set_gpu_preview(true);
            // Keep both child windows glued to the layout + sync drags back to the model.
            let geo_timer = Timer::default();
            {
                let app_rc = app_rc.clone();
                let uiw = ui.as_weak();
                let main_hwnd = hwnd; // top-level HWND (Copy raw ptr) — for IsIconic checks
                let mut last = (i32::MIN, i32::MIN, 0i32, 0i32);
                let mut last_pre = (i32::MIN, i32::MIN, 0i32, 0i32);
                let mut last_vis: Option<bool> = None;
                let mut last_vis_pre: Option<bool> = None;
                let mut last_en: Option<bool> = None;
                let mut last_en_pre: Option<bool> = None;
                let mut last_studio: Option<bool> = None;
                geo_timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
                    let ui = match uiw.upgrade() { Some(u) => u, None => return };
                    let mut app = match app_rc.try_borrow_mut() { Ok(a) => a, Err(_) => return };
                    // Drag/nudge committed by the WndProc → persist into the edited
                    // scene's model. When the mouse drag has ended (or it was a discrete
                    // arrow-key nudge, #26), also flush to disk — guarded by is_dragging
                    // so a live drag doesn't thrash the file every 33 ms.
                    // A move/resize/nudge in the GPU preview finished: record one undo
                    // step (OBS-style) with the pre-gesture box, BEFORE committing the
                    // new box below. Resolve the item by raw ptr → list index.
                    if let Some((item, bx, by, bw, bh)) = gpu_preview::take_drag_undo() {
                        let e = app.edit_idx();
                        if let Some(idx) = app.scenes[e].items.iter().position(|it| it.item.as_raw() == item) {
                            let crop = app.scenes[e].items[idx].item.crop();
                            push_undo(&mut app, UndoOp::Transform { scene: e, item: idx, bx, by, bw, bh, crop });
                        }
                    }
                    if let Some((item, x, y, w, h)) = gpu_preview::take_drag_commit() {
                        let e = app.edit_idx();
                        if let Some(it) = app.scenes[e].items.iter_mut().find(|it| it.item.as_raw() == item) {
                            it.bx = x; it.by = y; it.bw = w; it.bh = h;
                        }
                        if !gpu_preview::is_dragging() {
                            save_scene_collection(&app);
                        }
                    }
                    // A finished interactive-crop drag (#18): the trim lives on the obs
                    // item (read live at save time), so just flush to disk.
                    if gpu_preview::take_crop_committed() {
                        save_scene_collection(&app);
                    }
                    // The Interact pop-out window (#20) was closed by the user → tear down.
                    if gpu_preview::interact_close_requested() {
                        app.clear_interact();
                    }
                    let sf = ui.window().scale_factor();
                    let studio = app.studio_mode;
                    let occluded = ui.get_preview_occluded();
                    // Program pane geometry.
                    let geo = (
                        (ui.get_pv_x() * sf) as i32,
                        (ui.get_pv_y() * sf) as i32,
                        (ui.get_pv_w() * sf).max(1.0) as i32,
                        (ui.get_pv_h() * sf).max(1.0) as i32,
                    );
                    if geo != last {
                        if let Some(w) = &app.preview_win { w.set_geometry(geo.0, geo.1, geo.2, geo.3); }
                        if (geo.2, geo.3) != (last.2, last.3) {
                            if let Some(p) = &app.preview { p.resize(geo.2 as u32, geo.3 as u32); }
                        }
                        last = geo;
                    }
                    // Preview (queued scene) pane geometry — only meaningful in studio mode.
                    let pgeo = (
                        (ui.get_pp_x() * sf) as i32,
                        (ui.get_pp_y() * sf) as i32,
                        (ui.get_pp_w() * sf).max(1.0) as i32,
                        (ui.get_pp_h() * sf).max(1.0) as i32,
                    );
                    if pgeo != last_pre {
                        if let Some(w) = &app.preview_pre_win { w.set_geometry(pgeo.0, pgeo.1, pgeo.2, pgeo.3); }
                        if (pgeo.2, pgeo.3) != (last_pre.2, last_pre.3) {
                            if let Some(p) = &app.preview_pre { p.resize(pgeo.2 as u32, pgeo.3 as u32); }
                        }
                        last_pre = pgeo;
                    }
                    // Visibility (Win32 airspace): hide whichever pane a modal overlaps;
                    // the preview pane only exists in studio mode.
                    // HWND visibility tracks airspace (hide whichever pane a modal
                    // overlaps); the obs_display's *enabled* state additionally gates GPU
                    // work. A hidden-but-enabled display keeps re-compositing the preview
                    // into an invisible surface — pure wasted GPU — so we disable it when
                    // off-screen for any reason: under a modal, the studio PREVIEW pane
                    // while studio mode is off, or whenever the whole window is minimized
                    // (e.g. tucked in the taskbar mid-stream). Disabling just freezes the
                    // last frame (the render loop skips it), so there's no flicker.
                    let minimized = gpu_preview::is_window_minimized(main_hwnd);
                    let vis_pgm = !occluded;
                    if last_vis != Some(vis_pgm) {
                        if let Some(w) = &app.preview_win { w.set_visible(vis_pgm); }
                        last_vis = Some(vis_pgm);
                    }
                    let en_pgm = vis_pgm && !minimized;
                    if last_en != Some(en_pgm) {
                        if let Some(p) = &app.preview { p.set_enabled(en_pgm); }
                        last_en = Some(en_pgm);
                    }
                    let vis_pre = studio && !occluded;
                    if last_vis_pre != Some(vis_pre) {
                        if let Some(w) = &app.preview_pre_win { w.set_visible(vis_pre); }
                        last_vis_pre = Some(vis_pre);
                    }
                    let en_pre = vis_pre && !minimized;
                    if last_en_pre != Some(en_pre) {
                        if let Some(p) = &app.preview_pre { p.set_enabled(en_pre); }
                        last_en_pre = Some(en_pre);
                    }
                    // Editing target follows studio mode: the preview pane is editable in
                    // studio mode, the program pane otherwise.
                    if last_studio != Some(studio) {
                        if studio {
                            if let (Some(s), Some(w)) = (&app.preview_pre_state, &app.preview_pre_win) {
                                gpu_preview::set_state_ptr(s);
                                gpu_preview::set_interactive(w.hwnd());
                            }
                        } else if let (Some(s), Some(w)) = (&app.preview_state, &app.preview_win) {
                            gpu_preview::set_state_ptr(s);
                            gpu_preview::set_interactive(w.hwnd());
                        }
                        last_studio = Some(studio);
                    }
                });
            }
            {
                let mut a = app_rc.borrow_mut();
                a.preview = Some(preview);
                a.preview_win = Some(win);
                a.preview_state = Some(state);
                a.preview_pre = pre_preview;
                a.preview_pre_win = pre_win;
                a.preview_pre_state = pre_state;
                a.preview_timer = Some(geo_timer);
            }
            // Seed the GPU selection box from the current selection.
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
        });
    }

    // Auto-quit support for screenshots.
    let autoquit = std::env::args().position(|a| a == "--autoquit").and_then(|i| std::env::args().nth(i + 1)).and_then(|s| s.parse::<u64>().ok());
    let aq = Timer::default();
    if let Some(ms) = autoquit { aq.start(TimerMode::SingleShot, Duration::from_millis(ms), || { slint::quit_event_loop().unwrap(); }); }

    // Diagnostic: dump the composited program frame to a PPM after it has settled.
    let dump_timer = Timer::default();
    if let Some(path) = dump_frame.clone() {
        let fa = dump_frame_arc.clone();
        dump_timer.start(TimerMode::SingleShot, Duration::from_millis(3000), move || {
            let lf = fa.lock().unwrap();
            if lf.width > 0 && lf.rgba.len() >= (lf.width * lf.height * 4) as usize {
                let (w, h) = (lf.width as usize, lf.height as usize);
                let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                for px in lf.rgba.chunks_exact(4) { out.push(px[0]); out.push(px[1]); out.push(px[2]); }
                let _ = std::fs::write(&path, out);
                eprintln!("[dump] wrote {}x{} frame to {path}", w, h);
            } else {
                eprintln!("[dump] no frame available (width={})", lf.width);
            }
        });
    }

    ui.run()?;

    drop(aq); drop(dump_timer); drop(timer); drop(gpu_setup);
    {
        let mut a = app.borrow_mut();
        // Flush any pending drag into the model so the final transform persists.
        if let Some((item, x, y, w, h)) = gpu_preview::take_drag_commit() {
            let act = a.active;
            if let Some(it) = a.scenes[act].items.iter_mut().find(|it| it.item.as_raw() == item) {
                it.bx = x; it.by = y; it.bw = w; it.bh = h;
            }
        }
        // Persist the final scene/source/filter/audio state while sources are
        // still alive, then tear down the preview + outputs + the frame tap (all
        // before the engine drops and calls obs_shutdown).
        save_scene_collection(&a);
        a.clear_interact(); // stop forwarding input before sources are destroyed
        a.set_preview_showing(None); // balance the studio preview showing ref before teardown
        a.preview_timer.take();
        a.preview.take(); a.preview_win.take();
        a.preview_pre.take(); a.preview_pre_win.take();
        a.streaming.take(); a.recording.take(); a.tap.take();
    }
    tip::stop(); // kill the bundled UPI tip server sidecar, if it was launched (#40)
    Ok(())
}

/// Persist the current hotkey bindings (master enable + the bound chords) to
/// config.json. Only actions that actually have a key are stored.
fn save_hotkeys(app: &App) {
    let mut s = load_settings();
    s.hotkeys_enabled = app.hotkeys_enabled;
    s.hotkey_binds = app.hotkeys.iter()
        .filter_map(|h| h.combo.map(|c| hotkeys::SavedHotkey { key: h.action.key(), combo: c }))
        .collect();
    save_settings(&s);
}

/// The Slint window's native HWND, for parenting the GPU preview child window.
fn window_hwnd(ui: &AppWindow) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let slint_wh = ui.window().window_handle();
    match HasWindowHandle::window_handle(&slint_wh).ok()?.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}
