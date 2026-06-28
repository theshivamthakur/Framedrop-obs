// SPDX-License-Identifier: GPL-2.0-or-later
//! View glue: pushes [`App`] state into the Slint models and properties
//! (scene / source / audio lists, the properties modal, toasts and stats).

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use framdrop_engine::Source;
use slint::{SharedString, VecModel};

use crate::gpu_preview;
use crate::hotkeys::{self, HotAction};
use crate::model::App;
use crate::ui::{AppWindow, AudioRow, CollectionRow, HotkeyRow, PropRow, SceneRow, SourceRow};

pub(crate) const PALETTE: [u32; 5] = [0xFF1E90FF, 0xFF59C95A, 0xFFD060E0, 0xFF40D0E0, 0xFF4060F0];

pub(crate) fn timestamp() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// Blocking Yes/No confirmation (used before stopping an active output when the
/// "confirm before stopping" general setting is on).
/// Human-readable readout for a numeric property value (ints render without a
/// decimal, floats with one), plus the OBS unit suffix (e.g. " dB").
pub(crate) fn fmt_prop_val(value: f64, kind: u8, suffix: &str) -> String {
    let num = if kind == 1 {
        format!("{}", value.round() as i64)
    } else {
        format!("{:.1}", value)
    };
    format!("{}{}", num, suffix)
}

/// Build the Slint rows for the filter-properties editor from engine PropDescs.
pub(crate) fn prop_rows(descs: &[framdrop_engine::PropDesc]) -> Vec<PropRow> {
    descs
        .iter()
        .map(|d| PropRow {
            key: SharedString::from(d.key.as_str()),
            label: SharedString::from(d.label.as_str()),
            kind: d.kind as i32,
            value: d.value as f32,
            min: d.min as f32,
            max: d.max as f32,
            step: (if d.step > 0.0 { d.step } else { 1.0 }) as f32,
            options: std::rc::Rc::new(VecModel::from(
                d.options.iter().map(|o| SharedString::from(o.as_str())).collect::<Vec<_>>(),
            ))
            .into(),
            suffix: SharedString::from(d.suffix.as_str()),
            value_text: SharedString::from(if d.kind == 4 {
                d.path_value.clone()
            } else {
                fmt_prop_val(d.value, d.kind, &d.suffix)
            }.as_str()),
        })
        .collect()
}

/// Refresh the filter list in the props modal from the current target source.
pub(crate) fn set_filters(app: &mut App, filters_m: &VecModel<SharedString>) {
    if let Some(src) = app.prop_target {
        let filters = src.list_filters();
        filters_m.set_vec(
            filters.iter().map(|(n, _)| SharedString::from(n.as_str())).collect::<Vec<_>>(),
        );
        app.prop_filter_names = filters.iter().map(|(n, _)| n.clone()).collect();
        app.prop_filter_ptrs = filters.into_iter().map(|(_, p)| p).collect();
    } else {
        filters_m.set_vec(Vec::new());
        app.prop_filter_ptrs.clear();
        app.prop_filter_names.clear();
    }
}

/// Populate the Properties modal for `src` (scene source or audio source).
pub(crate) fn populate_props(ui: &AppWindow, app: &mut App, src: Source, filters_m: &VecModel<SharedString>) {
    let tid = src.type_id();
    ui.set_prop_type(SharedString::from(tid.as_str()));
    app.prop_key.clear();
    app.prop_values.clear();
    app.prop_target = Some(src);
    match tid.as_str() {
        "browser_source" => {
            // Reconstruct the content mode from the saved settings: a local_file
            // under our managed dir means "Custom HTML" (load its text back into the
            // editor); any other local file is "Local File"; otherwise "Webpage URL".
            ui.set_prop_css(SharedString::from(src.get_string("css").as_str()));
            ui.set_prop_url(SharedString::from(src.get_string("url").as_str()));
            let local = src.get_string("local_file");
            if src.get_bool("is_local_file") && crate::scenes::is_managed_html(&local) {
                ui.set_prop_browser_mode(2);
                ui.set_prop_html(SharedString::from(
                    std::fs::read_to_string(&local).unwrap_or_default().as_str(),
                ));
                ui.set_prop_file(SharedString::from(local.as_str()));
            } else if src.get_bool("is_local_file") {
                ui.set_prop_browser_mode(1);
                ui.set_prop_file(SharedString::from(local.as_str()));
            } else {
                ui.set_prop_browser_mode(0);
            }
        }
        "text_gdiplus" => {
            ui.set_prop_text(SharedString::from(src.get_string("text").as_str()));
            let (face, size, flags) = src.text_font();
            ui.set_prop_font_face(SharedString::from(face.as_str()));
            ui.set_prop_font_size(SharedString::from(size.to_string().as_str()));
            ui.set_prop_font_bold(flags & 1 != 0);
            ui.set_prop_font_italic(flags & 2 != 0);
            // S_COLOR is stored as 0x00RRGGBB; show it as a #RRGGBB hex string.
            let color = src.get_int("color") & 0xFFFFFF;
            ui.set_prop_text_color(SharedString::from(format!("#{:06X}", color).as_str()));
            ui.set_prop_color_preview(slint::Color::from_rgb_u8(
                ((color >> 16) & 0xFF) as u8,
                ((color >> 8) & 0xFF) as u8,
                (color & 0xFF) as u8,
            ));
        }
        "image_source" => ui.set_prop_file(SharedString::from(src.get_string("file").as_str())),
        "ffmpeg_source" => {
            ui.set_prop_file(SharedString::from(src.get_string("local_file").as_str()));
            ui.set_prop_loop(src.get_bool("looping"));
        }
        "dshow_input" | "monitor_capture" | "window_capture" | "wasapi_output_capture" | "wasapi_input_capture" | "wasapi_process_output_capture" => {
            let key = match tid.as_str() {
                "dshow_input" => "video_device_id",
                "monitor_capture" => "monitor_id",
                "window_capture" | "wasapi_process_output_capture" => "window",
                _ => "device_id", // wasapi device capture
            };
            let opts = src.list_options(key);
            let labels: Vec<SharedString> = opts.iter().map(|(l, _)| SharedString::from(l.as_str())).collect();
            ui.set_prop_options(std::rc::Rc::new(VecModel::from(labels)).into());
            let cur = src.get_string(key);
            let idx = opts.iter().position(|(_, v)| *v == cur).unwrap_or(0);
            ui.set_prop_index(idx as i32);
            app.prop_key = key.to_string();
            app.prop_values = opts.into_iter().map(|(_, v)| v).collect();
        }
        "game_capture" => {
            // Index 0 is a synthetic "any fullscreen game" entry (value ""),
            // followed by the real window list. The empty value is the signal
            // in `on_pick_prop_option` to flip back to any_fullscreen mode.
            let mut opts: Vec<(String, String)> =
                vec![("[ Any fullscreen game ]".to_string(), String::new())];
            opts.extend(src.list_options("window"));
            let labels: Vec<SharedString> = opts.iter().map(|(l, _)| SharedString::from(l.as_str())).collect();
            ui.set_prop_options(std::rc::Rc::new(VecModel::from(labels)).into());
            // Current selection: 0 unless we're in window mode with a known window.
            let idx = if src.get_string("capture_mode") == "window" {
                let cur = src.get_string("window");
                opts.iter().position(|(_, v)| *v == cur && !v.is_empty()).unwrap_or(0)
            } else {
                0
            };
            ui.set_prop_index(idx as i32);
            app.prop_key = "window".to_string();
            app.prop_values = opts.into_iter().map(|(_, v)| v).collect();
        }
        _ => {}
    }
    // Audio sources get monitoring (#9), sync offset + push-to-talk (#10) controls.
    if tid == "wasapi_output_capture" || tid == "wasapi_input_capture" || tid == "wasapi_process_output_capture" {
        ui.set_prop_monitor(src.monitoring_type() as i32);
        ui.set_prop_sync(src.sync_offset_ms() as i32);
        ui.set_prop_tracks(src.audio_mixers() as i32); // #31 recording tracks
        let raw = src.as_raw();
        let ptt = app.audio.iter().find(|a| a.source.as_raw() == raw).map(|a| a.ptt).unwrap_or(false);
        ui.set_prop_ptt(ptt);
    }
    ui.set_filter_has_video(src.has_video());
    ui.set_filter_has_audio(src.has_audio());
    set_filters(app, filters_m);
    ui.set_show_props(true);
}

/// Rebuild the Hotkeys settings list (#12): a flat model of header rows (the
/// "Global" section + one per scene) interleaved with the binding rows. Mirrors the
/// order `App::rebuild_hotkeys` lays out (globals first, then each scene's
/// switch/show-hide/mute), so a `SwitchScene` action starts each scene group.
pub(crate) fn set_hotkey_rows(ui: &AppWindow, app: &App) {
    let header = |label: &str| HotkeyRow {
        id: -1,
        label: SharedString::from(label),
        combo: SharedString::default(),
        header: true,
    };
    let binding = |h: &crate::model::Hotkey| HotkeyRow {
        id: h.id as i32,
        label: SharedString::from(h.action.label().as_str()),
        combo: SharedString::from(
            h.combo.map(hotkeys::combo_str).unwrap_or_default().as_str(),
        ),
        header: false,
    };
    let mut rows: Vec<HotkeyRow> = Vec::new();
    let mut global_header = false;
    for h in &app.hotkeys {
        match &h.action {
            HotAction::Stream | HotAction::Record | HotAction::Replay | HotAction::Ptt => {
                if !global_header {
                    rows.push(header("Global"));
                    global_header = true;
                }
                rows.push(binding(h));
            }
            HotAction::SwitchScene(name) => {
                rows.push(header(name));
                rows.push(binding(h));
            }
            HotAction::SourceVisible(..) | HotAction::AudioMute(_) => rows.push(binding(h)),
        }
    }
    ui.set_hotkey_rows(std::rc::Rc::new(VecModel::from(rows)).into());
}

/// Refresh the scene-collections dropdown (#27): the list of collection names on
/// Fill the Tip Jar config modal (#40) and show it: the streamer's UPI id, the alert
/// sound toggle, and the pairing QR/text the companion app scans (this PC's LAN URL +
/// the token it must send). Reads the persisted settings; the token is generated on
/// first add, so it's expected to be present here.
pub(crate) fn populate_tip(ui: &AppWindow) {
    let s = crate::config::load_settings();
    let ip = crate::tip::lan_ip().unwrap_or_else(|| "this-pc-ip".to_string());
    let payload = crate::tip::pairing_payload(&ip, &s.tip_token);
    ui.set_tip_upi(SharedString::from(s.tip_upi.as_str()));
    ui.set_tip_sound(s.tip_sound);
    ui.set_tip_pair(SharedString::from(
        format!("http://{ip}:{}/   •   token {}", crate::tip::port(), s.tip_token).as_str(),
    ));
    if let Some(img) = crate::tip::qr_image(&payload) {
        ui.set_tip_qr(img);
    }
    ui.set_show_tip_config(true);
}

/// disk and the index of the active one. The active collection is always present
/// (it has been saved at least once), so it's added if a brand-new one isn't yet.
pub(crate) fn set_collections(ui: &AppWindow, app: &App) {
    let mut names = crate::scenes::list_collections();
    if !names.iter().any(|n| n == &app.collection) {
        names.push(app.collection.clone());
        names.sort_by_key(|n| n.to_lowercase());
    }
    let idx = names.iter().position(|n| n == &app.collection).unwrap_or(0) as i32;

    // Build a card per collection: scene count + distinct (non-group) source count.
    // The active collection's counts come from live state (its file may lag unsaved
    // edits); the others are read from disk. The search box filters by name here
    // (Slint 1.16 has no string.contains), skipping disk reads for hidden rows.
    let query = ui.get_collection_search().to_lowercase();
    let live = crate::scenes::capture_scene_collection(app);
    let rows: Vec<CollectionRow> = names
        .iter()
        .filter(|n| query.is_empty() || n.to_lowercase().contains(&query))
        .map(|n| {
            let active = n == &app.collection;
            let (scenes, sources) = if active {
                collection_counts(&live)
            } else {
                crate::scenes::load_collection(n)
                    .map(|sc| collection_counts(&sc))
                    .unwrap_or((0, 0))
            };
            CollectionRow {
                name: SharedString::from(n.as_str()),
                scenes,
                summary: SharedString::from(format!("{} Scenes • {} Sources", scenes, sources)),
                active,
            }
        })
        .collect();

    ui.set_collections_info(std::rc::Rc::new(VecModel::from(rows)).into());
    ui.set_collection_index(idx);
    ui.set_active_collection(SharedString::from(app.collection.as_str()));
}

/// (scene count, distinct non-group source count) for a saved collection.
fn collection_counts(sc: &crate::scenes::SceneCollection) -> (i32, i32) {
    use std::collections::HashSet;
    let mut srcs: HashSet<&str> = HashSet::new();
    for s in &sc.scenes {
        for src in &s.sources {
            if !src.is_group {
                srcs.insert(src.name.as_str());
            }
        }
    }
    (sc.scenes.len() as i32, srcs.len() as i32)
}

/// Populate the multistream destinations editor (#30) from the persisted targets.
pub(crate) fn set_stream_targets(ui: &AppWindow) {
    let targets = crate::config::load_settings().stream_targets;
    ui.set_stream_targets(std::rc::Rc::new(VecModel::from(
        targets.iter().map(|t| crate::ui::StreamTargetRow {
            name: SharedString::from(t.name.as_str()),
            server: SharedString::from(t.server.as_str()),
            key: SharedString::from(t.key.as_str()),
            enabled: t.enabled,
        }).collect::<Vec<_>>(),
    )).into());
}

/// Show a transient banner. `error` styles it red and gives it a longer dwell;
/// the stats timer clears it once `App::toast_until` elapses (or the user ✕s it).
pub(crate) fn show_toast(ui: &AppWindow, app: &mut App, msg: &str, error: bool) {
    ui.set_toast_msg(SharedString::from(msg));
    ui.set_toast_error(error);
    let secs = if error { 8 } else { 4 };
    app.toast_until = Some(Instant::now() + Duration::from_secs(secs));
}

/// Format a duration as H:MM:SS (e.g. "1:04:09" or "0:00:07").
pub(crate) fn fmt_elapsed(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

pub(crate) fn refresh(
    ui: &AppWindow,
    scenes_m: &VecModel<SceneRow>,
    sources_m: &VecModel<SourceRow>,
    audio_m: &VecModel<AudioRow>,
    app: &App,
) {
    // The mixer is scene-specific. An audio row shows for the edited scene when:
    //  - it's embedded (a video item's own track) and that item is in this scene
    //    (matched by `linked_audio` name), or
    //  - it's a standalone source that is a member of this scene (`scene.audio`).
    // The `idx` field carries the real `app.audio` index so the mixer callbacks +
    // level meters stay correct despite the filtered view.
    let edit = app.edit_idx();
    let scene_audio_names: std::collections::HashSet<&str> = app.scenes[edit]
        .items
        .iter()
        .filter_map(|it| it.linked_audio.as_deref())
        .collect();
    let in_scene = |a: &crate::model::AudioModel| -> bool {
        if a.embedded {
            scene_audio_names.contains(a.name.as_str())
        } else {
            app.scenes[edit].audio.iter().any(|m| m.src == a.source.as_raw())
        }
    };
    audio_m.set_vec(
        app.audio
            .iter()
            .enumerate()
            .filter(|(_, a)| in_scene(a))
            .map(|(i, a)| AudioRow {
                name: SharedString::from(a.name.as_str()),
                muted: a.source.muted(),
                volume: a.source.volume() * 100.0,
                idx: i as i32,
            })
            .collect::<Vec<_>>(),
    );
    // Standalone sources NOT in this scene → offered in the add-audio menu so a shared
    // source (e.g. your mic) can be toggled back on for this scene.
    ui.set_available_audio(
        std::rc::Rc::new(VecModel::from(
            app.audio
                .iter()
                .enumerate()
                .filter(|(_, a)| !a.embedded && !in_scene(a))
                .map(|(i, a)| AudioRow {
                    name: SharedString::from(a.name.as_str()),
                    muted: a.source.muted(),
                    volume: a.source.volume() * 100.0,
                    idx: i as i32,
                })
                .collect::<Vec<_>>(),
        ))
        .into(),
    );
    scenes_m.set_vec(app.scenes.iter().enumerate().map(|(i, s)| SceneRow {
        name: SharedString::from(s.name.as_str()), active: i == app.active,
    }).collect::<Vec<_>>());
    // The sources panel + selection follow the scene being *edited* (the queued
    // PREVIEW scene in studio mode, else the live program scene) — see App::edit_idx
    // (`edit`, computed above for the scene-aware mixer).
    // Source rows (#24): assign each row a visual `slot` — children of a collapsed
    // group fold away (slot -1). A group header is collapsed iff its model flag is set.
    let mut slot = 0i32;
    let mut collapsed_group: Option<&str> = None;
    let rows: Vec<SourceRow> = app.scenes[edit].items.iter().enumerate().map(|(i, it)| {
        // A child belongs to its parent group; hide it while that group is collapsed.
        let hidden = match (&it.parent, collapsed_group) {
            (Some(p), Some(g)) => p == g,
            _ => false,
        };
        let row_slot = if hidden { -1 } else { let s = slot; slot += 1; s };
        // Track the collapsed group whose children should fold (cleared by the next
        // top-level entry).
        if it.parent.is_none() {
            collapsed_group = if it.is_group && it.collapsed { Some(it.name.as_str()) } else { None };
        }
        SourceRow {
            name: SharedString::from(it.name.as_str()),
            visible: it.item.is_visible(),
            locked: it.locked,
            selected: i == app.selected,
            browser: it._source.type_id() == "browser_source",
            tip: it.name.starts_with(crate::TIP_SOURCE_PREFIX),
            is_group: it.is_group,
            child: it.parent.is_some(),
            collapsed: it.collapsed,
            slot: row_slot,
            marked: app.marked.contains(&it._source.as_raw()),
        }
    }).collect();
    sources_m.set_vec(rows);
    // Multi-select grouping summary (#24): count marked top-level leaves and detect
    // the single-marked-group "add to existing" case, to drive the context menu.
    let marked_set: std::collections::HashSet<usize> = app.marked.iter().copied().collect();
    let marked_leaves = app.scenes[edit].items.iter()
        .filter(|it| !it.is_group && it.parent.is_none() && marked_set.contains(&it._source.as_raw()))
        .count();
    let marked_groups: Vec<&str> = app.scenes[edit].items.iter()
        .filter(|it| it.is_group && marked_set.contains(&it._source.as_raw()))
        .map(|it| it.name.as_str()).collect();
    ui.set_marked_count(marked_leaves as i32);
    ui.set_marked_group(SharedString::from(
        if marked_groups.len() == 1 && marked_leaves >= 1 { marked_groups[0] } else { "" },
    ));
    let items = &app.scenes[edit].items;
    // Transform overlay: groups + top-level sources are transformable; grouped
    // children are not (their box is group-local), so they get no selection box (#24).
    let sel = match items.get(app.selected) {
        Some(it) if it.parent.is_none() => {
            ui.set_has_sel(true);
            ui.set_sel_x(it.bx); ui.set_sel_y(it.by); ui.set_sel_w(it.bw); ui.set_sel_h(it.bh);
            Some((it.item.as_raw(), it.locked, (it.bx, it.by, it.bw, it.bh)))
        }
        _ => {
            ui.set_has_sel(false);
            None
        }
    };
    // Snap guides for the next drag (#26): canvas edges + center, plus every other
    // source's left/center/right (x) and top/middle/bottom (y), all in canvas coords.
    // The dragged item is excluded so it doesn't snap to its own edges.
    {
        let cw = app.canvas_w as f32;
        let ch = app.canvas_h as f32;
        let mut xs = vec![0.0, cw / 2.0, cw];
        let mut ys = vec![0.0, ch / 2.0, ch];
        for (k, it) in items.iter().enumerate() {
            // Skip the selected item and grouped children (their boxes are group-local).
            if k == app.selected || it.parent.is_some() { continue; }
            xs.push(it.bx); xs.push(it.bx + it.bw / 2.0); xs.push(it.bx + it.bw);
            ys.push(it.by); ys.push(it.by + it.bh / 2.0); ys.push(it.by + it.bh);
        }
        gpu_preview::set_snap_targets(xs, ys);
    }
    // GPU preview (#15) + studio dual preview (#5): mirror the selection/render target
    // into the obs_display states. The *editable* pane shows the selection box; the
    // PROGRAM pane in studio mode shows no box (you edit the preview, not the program).
    // Skip mid-drag so we don't clobber the box the WndProc is actively updating.
    if !gpu_preview::is_dragging() {
        let pre_src = app.scenes[edit].scene.source_ptr();
        if app.studio_mode {
            // Program pane: live program, no selection overlay.
            if let Some(ps) = &app.preview_state {
                let mut s = ps.lock().unwrap();
                s.render_source = 0; s.sel_item = 0; s.sel_box = None;
            }
            // Preview pane: render the queued scene + its selection (editable).
            if let Some(ps) = &app.preview_pre_state {
                let mut s = ps.lock().unwrap();
                s.render_source = pre_src;
                match sel {
                    Some((item, locked, b)) => { s.sel_item = item; s.locked = locked; s.sel_box = Some(b); }
                    None => { s.sel_item = 0; s.sel_box = None; }
                }
            }
        } else {
            // Single program preview, editable (unchanged behavior).
            if let Some(ps) = &app.preview_state {
                let mut s = ps.lock().unwrap();
                s.render_source = 0;
                match sel {
                    Some((item, locked, b)) => { s.sel_item = item; s.locked = locked; s.sel_box = Some(b); }
                    None => { s.sel_item = 0; s.sel_box = None; }
                }
            }
            if let Some(ps) = &app.preview_pre_state {
                let mut s = ps.lock().unwrap();
                s.sel_item = 0; s.sel_box = None;
            }
        }
    }
    // The sources header reflects the scene whose sources are listed (the edit scene).
    ui.set_active_scene_name(SharedString::from(app.scenes[edit].name.as_str()));
    ui.set_studio_mode(app.studio_mode);
    ui.set_interacting(app.interacting.is_some());
    ui.set_preview_index(app.preview_idx.min(app.scenes.len().saturating_sub(1)) as i32);
    ui.set_replay_active(app.replay.is_some());
    ui.set_recording(app.recording.is_some());
    ui.set_streaming(app.streaming.is_some());
    ui.set_stat_rec(SharedString::from(
        app.record_start.map(|t| fmt_elapsed(t.elapsed())).unwrap_or_else(|| "00:00:00".into()).as_str(),
    ));
    ui.set_stat_live(SharedString::from(
        app.stream_start.map(|t| fmt_elapsed(t.elapsed())).unwrap_or_else(|| "00:00:00".into()).as_str(),
    ));
    // A just-stopped output increments the finalizer count synchronously (in Drop),
    // so this shows the "FINALIZING…" badge immediately; the stats timer clears it.
    ui.set_finalizing(framdrop_engine::pending_finalizers() > 0);
}
