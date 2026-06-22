// SPDX-License-Identifier: GPL-2.0-or-later
//! Scene-collection persistence: scenes, their sources (type + settings +
//! transform + visibility/lock + filters) and the audio mixer, plus the
//! capture/save helpers that snapshot live [`App`] state to disk.

use serde::{Deserialize, Serialize};

use crate::model::App;

// ---------------------------------------------------------------------------
// Scene-collection persistence: the scenes, their sources (type + settings +
// transform + visibility/lock + filters) and the audio mixer. Stored separately
// from app Settings so a corrupt/edited scene file can't take settings down.
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Default)]
pub(crate) struct SavedFilter {
    pub(crate) type_id: String,
    pub(crate) name: String,
    #[serde(default = "empty_json")]
    pub(crate) settings: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub(crate) struct SavedSource {
    pub(crate) type_id: String,
    pub(crate) name: String,
    #[serde(default = "empty_json")]
    pub(crate) settings: String,
    #[serde(default)]
    pub(crate) bx: f32,
    #[serde(default)]
    pub(crate) by: f32,
    #[serde(default)]
    pub(crate) bw: f32,
    #[serde(default)]
    pub(crate) bh: f32,
    // Source-pixel crop (left, top, right, bottom), trimmed before the box.
    #[serde(default)]
    pub(crate) cl: i32,
    #[serde(default)]
    pub(crate) ct: i32,
    #[serde(default)]
    pub(crate) cr: i32,
    #[serde(default)]
    pub(crate) cb: i32,
    #[serde(default = "yes")]
    pub(crate) visible: bool,
    #[serde(default)]
    pub(crate) locked: bool,
    #[serde(default)]
    pub(crate) filters: Vec<SavedFilter>,
    // Name of an auto-added linked audio source (game/window capture, #3), so it can
    // be co-deleted even after a restart. None/absent for normal sources.
    #[serde(default)]
    pub(crate) linked_audio: Option<String>,
    // Source groups (#24): is_group marks a group header (type_id "scene", a private
    // nested scene); parent names the group an item belongs to (children); collapsed
    // is the group's UI state. Absent in pre-group files (plain top-level sources).
    #[serde(default)]
    pub(crate) is_group: bool,
    #[serde(default)]
    pub(crate) parent: Option<String>,
    #[serde(default)]
    pub(crate) collapsed: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub(crate) struct SavedScene {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) sources: Vec<SavedSource>,
    // Names of the standalone audio sources that are members of this scene
    // (scene-specific audio). Embedded audio (a video item's own track) is not
    // listed — its membership follows the video source. See `audio_scene_aware`.
    #[serde(default)]
    pub(crate) audio: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub(crate) struct SavedAudio {
    pub(crate) type_id: String,
    pub(crate) name: String,
    pub(crate) channel: u32,
    #[serde(default = "one")]
    pub(crate) volume: f32,
    #[serde(default)]
    pub(crate) muted: bool,
    #[serde(default = "empty_json")]
    pub(crate) settings: String,
    #[serde(default)]
    pub(crate) filters: Vec<SavedFilter>,
    // Tier 3 per-source audio state (not part of obs_data settings).
    #[serde(default)]
    pub(crate) monitor: u8,
    #[serde(default)]
    pub(crate) sync_ms: i64,
    #[serde(default)]
    pub(crate) ptt: bool,
    // Recording-track bitmask (#31): which audio tracks this source feeds (bit 0 =
    // track 1). Defaults to track 1 only (the stream/main mix).
    #[serde(default = "one_u8")]
    pub(crate) tracks: u8,
}

pub(crate) fn one_u8() -> u8 { 1 }

#[derive(Serialize, Deserialize, Clone, Default)]
pub(crate) struct SceneCollection {
    #[serde(default)]
    pub(crate) scenes: Vec<SavedScene>,
    #[serde(default)]
    pub(crate) active: usize,
    #[serde(default)]
    pub(crate) audio: Vec<SavedAudio>,
    // Canvas size the source boxes were authored against, so positions can be
    // rescaled if the base resolution changed since the collection was saved.
    // Absent (0) in legacy files written before this was tracked.
    #[serde(default)]
    pub(crate) base_w: u32,
    #[serde(default)]
    pub(crate) base_h: u32,
    // Studio mode + transition (#11) workspace state.
    #[serde(default)]
    pub(crate) transition_kind: u8,
    #[serde(default = "default_transition_ms")]
    pub(crate) transition_ms: u32,
    // Stinger (#36): video file + program-swap point (ms). Empty path = unused.
    #[serde(default)]
    pub(crate) stinger_path: String,
    #[serde(default = "default_stinger_point")]
    pub(crate) stinger_point_ms: u32,
    #[serde(default)]
    pub(crate) studio_mode: bool,
    // True once audio is scene-specific (per-scene membership in `SavedScene.audio`).
    // Absent/false in legacy files (audio was global) → on load every standalone
    // source is added to every scene to preserve the old always-on behavior.
    #[serde(default)]
    pub(crate) audio_scene_aware: bool,
}

pub(crate) fn default_transition_ms() -> u32 { 300 }
pub(crate) fn default_stinger_point() -> u32 { 500 }

pub(crate) fn empty_json() -> String { "{}".into() }
pub(crate) fn yes() -> bool { true }
pub(crate) fn one() -> f32 { 1.0 }

/// Location of the persisted scene collection (`%APPDATA%/FramDrop/scenes.json`).
pub(crate) fn scenes_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("FramDrop").join("scenes.json"))
}

// ---------------------------------------------------------------------------
// Scene collections (#27): named scene/audio graphs, one JSON file each under
// `%APPDATA%/FramDrop/collections/`, switchable at runtime. The legacy single
// `scenes.json` is migrated into the "Default" collection on first run.
// ---------------------------------------------------------------------------

/// Directory holding the named scene collections (`…/FramDrop/collections/`).
pub(crate) fn collections_dir() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("FramDrop").join("collections"))
}

/// A filesystem-safe stem for a collection name (the on-disk file is `<stem>.json`).
/// Display names keep their spaces; only path-hostile characters are replaced.
pub(crate) fn collection_file_stem(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let t = s.trim();
    if t.is_empty() { "Untitled".into() } else { t.to_string() }
}

/// Path of the collection file for `name`.
pub(crate) fn collection_path(name: &str) -> Option<std::path::PathBuf> {
    collections_dir().map(|d| d.join(format!("{}.json", collection_file_stem(name))))
}

/// Every collection name on disk (file stems), sorted. Empty if the dir is absent.
pub(crate) fn list_collections() -> Vec<String> {
    let mut names: Vec<String> = collections_dir()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("json") {
                p.file_stem().and_then(|s| s.to_str()).map(|s| s.to_string())
            } else {
                None
            }
        })
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Ensure a "Default" collection exists, migrating a legacy `scenes.json` into it
/// the first time. Returns the name of the collection that should be loaded
/// (the migrated/Default one). Safe to call every startup (idempotent).
pub(crate) fn ensure_collections() {
    let dir = match collections_dir() { Some(d) => d, None => return };
    let _ = std::fs::create_dir_all(&dir);
    if !list_collections().is_empty() {
        return; // already have at least one collection
    }
    // Migrate the old single scenes.json → collections/Default.json if present.
    if let (Some(legacy), Some(dest)) = (scenes_path(), collection_path("Default")) {
        if legacy.exists() {
            let _ = std::fs::copy(&legacy, &dest);
            return;
        }
    }
    // Otherwise leave the dir empty; the caller falls back to the default layout
    // and the first save writes collections/Default.json.
}

/// Load a named collection, or `None` if missing/unreadable/empty.
pub(crate) fn load_collection(name: &str) -> Option<SceneCollection> {
    let sc: SceneCollection = collection_path(name)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())?;
    if sc.scenes.is_empty() { None } else { Some(sc) }
}

/// Write a collection snapshot to the named collection's file (best-effort).
pub(crate) fn save_collection(name: &str, sc: &SceneCollection) {
    if let Some(p) = collection_path(name) {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(j) = serde_json::to_string_pretty(sc) {
            let _ = std::fs::write(p, j);
        }
    }
}

/// Delete a collection's file (best-effort).
pub(crate) fn delete_collection_file(name: &str) {
    if let Some(p) = collection_path(name) {
        let _ = std::fs::remove_file(p);
    }
}

/// Rename a collection's file, preserving its contents (best-effort).
pub(crate) fn rename_collection_file(old: &str, new: &str) {
    if let (Some(from), Some(to)) = (collection_path(old), collection_path(new)) {
        let _ = std::fs::rename(from, to);
    }
}

/// Directory holding the HTML documents authored in the browser source's
/// "Custom HTML" mode (`%APPDATA%/FramDrop/browser_html/`). Each browser source
/// that uses custom HTML gets a file here, and the browser is pointed at it via
/// `is_local_file` + `local_file`.
pub(crate) fn browser_html_dir() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("FramDrop").join("browser_html"))
}

/// Whether `path` is a custom-HTML document we authored (lives under
/// [`browser_html_dir`]). Used on load to tell "Custom HTML" mode apart from a
/// plain user-picked local file.
pub(crate) fn is_managed_html(path: &str) -> bool {
    match (browser_html_dir(), std::path::Path::new(path).parent()) {
        (Some(dir), Some(parent)) => parent == dir,
        _ => false,
    }
}

/// Write `html` to a managed file named after `source_name` and return its path,
/// creating [`browser_html_dir`] if needed. Used by the browser "Custom HTML"
/// editor; the returned path is stored as the browser's `local_file`.
pub(crate) fn write_browser_html(source_name: &str, html: &str) -> Option<String> {
    let dir = browser_html_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let safe: String = source_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = dir.join(format!("{safe}.html"));
    std::fs::write(&path, html).ok()?;
    Some(path.to_string_lossy().to_string())
}

/// Build a serializable snapshot of the current scenes + audio mixer.
pub(crate) fn capture_scene_collection(app: &App) -> SceneCollection {
    let scenes = app.scenes.iter().map(|sm| SavedScene {
        name: sm.name.clone(),
        // Standalone audio members of this scene, by source name (resolved from the
        // member's raw source ptr via the global audio list).
        audio: sm.audio.iter()
            .filter_map(|m| app.audio.iter().find(|a| a.source.as_raw() == m.src).map(|a| a.name.clone()))
            .collect(),
        sources: sm.items.iter().map(|it| SavedSource {
            type_id: it._source.type_id(),
            name: it.name.clone(),
            settings: it._source.settings_json(),
            bx: it.bx, by: it.by, bw: it.bw, bh: it.bh,
            cl: it.item.crop().0, ct: it.item.crop().1, cr: it.item.crop().2, cb: it.item.crop().3,
            visible: it.item.is_visible(),
            locked: it.locked,
            filters: it._source.filters_detailed().into_iter().map(|f| SavedFilter {
                type_id: f.type_id, name: f.name, settings: f.settings,
            }).collect(),
            linked_audio: it.linked_audio.clone(),
            is_group: it.is_group,
            parent: it.parent.clone(),
            collapsed: it.collapsed,
        }).collect(),
    }).collect();
    let audio = app.audio.iter().map(|a| SavedAudio {
        type_id: a.source.type_id(),
        name: a.name.clone(),
        // `channel` is legacy (audio is now scene-membership-based, not global
        // channels); kept in the schema for back-compat but written as 0.
        channel: 0,
        volume: a.source.volume(),
        muted: a.source.muted(),
        settings: a.source.settings_json(),
        filters: a.source.filters_detailed().into_iter().map(|f| SavedFilter {
            type_id: f.type_id, name: f.name, settings: f.settings,
        }).collect(),
        monitor: a.source.monitoring_type(),
        sync_ms: a.source.sync_offset_ms(),
        ptt: a.ptt,
        tracks: a.source.audio_mixers() as u8,
    }).collect();
    SceneCollection {
        scenes, active: app.active, audio,
        base_w: app.canvas_w, base_h: app.canvas_h,
        transition_kind: app.transition_kind,
        transition_ms: app.transition_ms,
        stinger_path: app.stinger_path.clone(),
        stinger_point_ms: app.stinger_point_ms,
        studio_mode: app.studio_mode,
        audio_scene_aware: true,
    }
}

/// Persist the current scenes + audio mixer to the active collection's file
/// (#27, best-effort).
pub(crate) fn save_scene_collection(app: &App) {
    save_collection(&app.collection, &capture_scene_collection(app));
}
