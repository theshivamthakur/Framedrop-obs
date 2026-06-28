// SPDX-License-Identifier: GPL-2.0-or-later
//! Safe(-ish) wrapper around the libobs lifecycle for FramDrop.
//!
//! M1 scope: engine startup/shutdown, color sources, scenes, scene items, and a
//! raw-video frame tap that delivers RGBA frames for the live preview.
//!
//! Design notes (learned in M0):
//! - libobs has a single global engine; this wrapper assumes one [`Engine`] at a time.
//! - Dropping a source's last reference DEFERS destruction to a graphics-thread tick,
//!   so teardown is centralized in [`Engine::shutdown`]: detach output channels,
//!   release all tracked sources, drain, then `obs_shutdown`.
//! - Handles ([`Source`], [`Scene`], [`SceneItem`]) are lightweight `Copy` pointers;
//!   the [`Engine`] owns their lifetime. Do not use a handle after shutdown.
//! - A [`FrameTap`] must be dropped (callback removed) BEFORE the engine shuts down.

use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::os::raw::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use framdrop_obs_sys as obs;

fn cstr(s: &str) -> CString {
    CString::new(s).expect("string contained an interior NUL")
}

/// A libobs source handle. Lifetime owned by the [`Engine`].
#[derive(Clone, Copy)]
pub struct Source(*mut obs::obs_source_t);

impl Source {
    /// The source's display name.
    pub fn name(&self) -> String {
        unsafe { cstr_ptr_to_string(obs::obs_source_get_name(self.0)) }
    }

    /// Rename the source (its registered libobs name). For a scene, this renames the
    /// scene; nested-scene references resolve by name on load, so the app keeps any
    /// such references in sync.
    pub fn set_name(&self, name: &str) {
        unsafe { obs::obs_source_set_name(self.0, cstr(name).as_ptr()) }
    }

    /// The source's type id (e.g. "browser_source", "dshow_input").
    pub fn type_id(&self) -> String {
        unsafe { cstr_ptr_to_string(obs::obs_source_get_id(self.0)) }
    }

    /// Read a string setting from the source.
    pub fn get_string(&self, key: &str) -> String {
        unsafe {
            let data = obs::obs_source_get_settings(self.0);
            if data.is_null() {
                return String::new();
            }
            let v = cstr_ptr_to_string(obs::obs_data_get_string(data, cstr(key).as_ptr()));
            obs::obs_data_release(data);
            v
        }
    }

    /// Update a single string setting on the source.
    pub fn set_string(&self, key: &str, value: &str) {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_string(settings, cstr(key).as_ptr(), cstr(value).as_ptr());
            obs::obs_source_update(self.0, settings);
            obs::obs_data_release(settings);
        }
    }

    /// Read a bool setting from the source.
    pub fn get_bool(&self, key: &str) -> bool {
        unsafe {
            let data = obs::obs_source_get_settings(self.0);
            if data.is_null() {
                return false;
            }
            let v = obs::obs_data_get_bool(data, cstr(key).as_ptr());
            obs::obs_data_release(data);
            v
        }
    }

    /// Update a single bool setting on the source.
    pub fn set_bool(&self, key: &str, value: bool) {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_bool(settings, cstr(key).as_ptr(), value);
            obs::obs_source_update(self.0, settings);
            obs::obs_data_release(settings);
        }
    }

    /// Read an integer setting from the source.
    pub fn get_int(&self, key: &str) -> i64 {
        unsafe {
            let data = obs::obs_source_get_settings(self.0);
            if data.is_null() {
                return 0;
            }
            let v = obs::obs_data_get_int(data, cstr(key).as_ptr());
            obs::obs_data_release(data);
            v
        }
    }

    /// Update a single integer setting on the source.
    pub fn set_int(&self, key: &str, value: i64) {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_int(settings, cstr(key).as_ptr(), value);
            obs::obs_source_update(self.0, settings);
            obs::obs_data_release(settings);
        }
    }

    /// Read a text source's nested `font` object as (face, size, flags). Flags are
    /// the GDI+ bitmask: 1 = bold, 2 = italic, 4 = underline, 8 = strikeout.
    pub fn text_font(&self) -> (String, i64, i64) {
        unsafe {
            let data = obs::obs_source_get_settings(self.0);
            if data.is_null() {
                return (String::new(), 0, 0);
            }
            let font = obs::obs_data_get_obj(data, cstr("font").as_ptr());
            let out = if font.is_null() {
                (String::new(), 0, 0)
            } else {
                let face = cstr_ptr_to_string(obs::obs_data_get_string(font, cstr("face").as_ptr()));
                let size = obs::obs_data_get_int(font, cstr("size").as_ptr());
                let flags = obs::obs_data_get_int(font, cstr("flags").as_ptr());
                obs::obs_data_release(font);
                (face, size, flags)
            };
            obs::obs_data_release(data);
            out
        }
    }

    /// Update a text source's nested `font` object (face, size, flags). See
    /// [`text_font`] for the flags bitmask.
    pub fn set_text_font(&self, face: &str, size: i64, flags: i64) {
        unsafe {
            let font = obs::obs_data_create();
            obs::obs_data_set_string(font, cstr("face").as_ptr(), cstr(face).as_ptr());
            obs::obs_data_set_int(font, cstr("size").as_ptr(), size);
            obs::obs_data_set_int(font, cstr("flags").as_ptr(), flags);
            let settings = obs::obs_data_create();
            obs::obs_data_set_obj(settings, cstr("font").as_ptr(), font);
            obs::obs_source_update(self.0, settings);
            obs::obs_data_release(settings);
            obs::obs_data_release(font);
        }
    }

    /// Audio monitoring type: 0 = none, 1 = monitor only, 2 = monitor + output.
    /// "Monitor" routes the source to the local monitoring device so you can
    /// hear it in-app; "+ output" also keeps it in the stream/recording mix.
    pub fn set_monitoring_type(&self, kind: u8) {
        let mt = match kind {
            1 => obs::obs_monitoring_type_OBS_MONITORING_TYPE_MONITOR_ONLY,
            2 => obs::obs_monitoring_type_OBS_MONITORING_TYPE_MONITOR_AND_OUTPUT,
            _ => obs::obs_monitoring_type_OBS_MONITORING_TYPE_NONE,
        };
        unsafe { obs::obs_source_set_monitoring_type(self.0, mt) };
    }
    /// Current monitoring type (0/1/2), as set by [`set_monitoring_type`].
    pub fn monitoring_type(&self) -> u8 {
        unsafe {
            match obs::obs_source_get_monitoring_type(self.0) {
                x if x == obs::obs_monitoring_type_OBS_MONITORING_TYPE_MONITOR_ONLY => 1,
                x if x == obs::obs_monitoring_type_OBS_MONITORING_TYPE_MONITOR_AND_OUTPUT => 2,
                _ => 0,
            }
        }
    }

    /// Audio sync offset in milliseconds (libobs stores nanoseconds). Positive
    /// values delay this source's audio relative to video — used to line up a
    /// mic/desktop capture that's running ahead of or behind the picture.
    pub fn set_sync_offset_ms(&self, ms: i64) {
        unsafe { obs::obs_source_set_sync_offset(self.0, ms * 1_000_000) };
    }
    /// Current audio sync offset in milliseconds.
    pub fn sync_offset_ms(&self) -> i64 {
        unsafe { obs::obs_source_get_sync_offset(self.0) / 1_000_000 }
    }

    /// Set the recording-track bitmask (#31): bit `t` routes this source's audio
    /// onto mixer/track `t` (bit 0 = track 1). Mixer 0 is also the stream mix.
    pub fn set_audio_mixers(&self, mask: u32) {
        unsafe { obs::obs_source_set_audio_mixers(self.0, mask) };
    }
    /// Current recording-track bitmask.
    pub fn audio_mixers(&self) -> u32 {
        unsafe { obs::obs_source_get_audio_mixers(self.0) }
    }

    /// Raw obs_source pointer (for routing onto a transition, etc.).
    pub fn as_raw(&self) -> usize {
        self.0 as usize
    }

    /// The source's natural render size in pixels (e.g. a browser source's
    /// `width`/`height`). Used to map preview clicks to source-local coordinates
    /// for interaction forwarding.
    pub fn width(&self) -> u32 {
        unsafe { obs::obs_source_get_width(self.0) }
    }
    pub fn height(&self) -> u32 {
        unsafe { obs::obs_source_get_height(self.0) }
    }

    /// Linear volume multiplier (1.0 = 0 dB).
    pub fn set_volume(&self, mul: f32) {
        unsafe { obs::obs_source_set_volume(self.0, mul) };
    }
    pub fn volume(&self) -> f32 {
        unsafe { obs::obs_source_get_volume(self.0) }
    }
    pub fn set_muted(&self, muted: bool) {
        unsafe { obs::obs_source_set_muted(self.0, muted) };
    }
    pub fn muted(&self) -> bool {
        unsafe { obs::obs_source_muted(self.0) }
    }

    /// Whether this source produces video / audio (from its output flags). Drives
    /// which filter kinds the UI offers (video filters like chroma key vs audio
    /// filters like noise suppression).
    pub fn has_video(&self) -> bool {
        unsafe { obs::obs_source_get_output_flags(self.0) & obs::OBS_SOURCE_VIDEO != 0 }
    }
    pub fn has_audio(&self) -> bool {
        unsafe { obs::obs_source_get_output_flags(self.0) & obs::OBS_SOURCE_AUDIO != 0 }
    }

    /// Add a filter (by type id) to this source.
    pub fn add_filter(&self, filter_id: &str, name: &str) {
        unsafe {
            let f = obs::obs_source_create(
                cstr(filter_id).as_ptr(),
                cstr(name).as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if !f.is_null() {
                obs::obs_source_filter_add(self.0, f);
                obs::obs_source_release(f); // the parent now holds the reference
            }
        }
    }

    /// List the source's filters as (name, raw_ptr).
    pub fn list_filters(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        unsafe {
            obs::obs_source_enum_filters(
                self.0,
                Some(collect_filter),
                &mut out as *mut Vec<(String, usize)> as *mut c_void,
            );
        }
        out
    }

    /// Remove a filter (by its raw pointer, from `list_filters`).
    pub fn remove_filter(&self, filter_ptr: usize) {
        if filter_ptr == 0 {
            return;
        }
        unsafe { obs::obs_source_filter_remove(self.0, filter_ptr as *mut obs::obs_source_t) };
    }

    /// Serialize ALL of this source's settings to a JSON string (for persistence).
    pub fn settings_json(&self) -> String {
        unsafe {
            let data = obs::obs_source_get_settings(self.0);
            if data.is_null() {
                return "{}".into();
            }
            let s = cstr_ptr_to_string(obs::obs_data_get_json(data));
            obs::obs_data_release(data);
            if s.is_empty() { "{}".into() } else { s }
        }
    }

    /// Apply settings from a JSON string previously produced by [`settings_json`].
    pub fn update_from_json(&self, json: &str) {
        let j = json.trim();
        if j.is_empty() || j == "{}" {
            return;
        }
        unsafe {
            let data = obs::obs_data_create_from_json(cstr(j).as_ptr());
            if data.is_null() {
                return;
            }
            obs::obs_source_update(self.0, data);
            obs::obs_data_release(data);
        }
    }

    /// Snapshot this source's filters (type id, name, settings JSON) for saving.
    pub fn filters_detailed(&self) -> Vec<FilterSnapshot> {
        self.list_filters()
            .into_iter()
            .map(|(name, ptr)| {
                let f = ptr as *mut obs::obs_source_t;
                unsafe {
                    let type_id = cstr_ptr_to_string(obs::obs_source_get_id(f));
                    let data = obs::obs_source_get_settings(f);
                    let settings = if data.is_null() {
                        "{}".into()
                    } else {
                        let s = cstr_ptr_to_string(obs::obs_data_get_json(data));
                        obs::obs_data_release(data);
                        if s.is_empty() { "{}".into() } else { s }
                    };
                    FilterSnapshot { type_id, name, settings }
                }
            })
            .collect()
    }

    /// Add a filter (by type id) with pre-seeded settings JSON. Used on restore.
    pub fn add_filter_with_settings(&self, type_id: &str, name: &str, settings_json: &str) {
        unsafe {
            let j = settings_json.trim();
            let data = if j.is_empty() || j == "{}" {
                std::ptr::null_mut()
            } else {
                obs::obs_data_create_from_json(cstr(j).as_ptr())
            };
            let f = obs::obs_source_create(
                cstr(type_id).as_ptr(),
                cstr(name).as_ptr(),
                data,
                std::ptr::null_mut(),
            );
            if !data.is_null() {
                obs::obs_data_release(data);
            }
            if !f.is_null() {
                obs::obs_source_filter_add(self.0, f);
                obs::obs_source_release(f);
            }
        }
    }

    /// Enumerate the (label, value) options of a list-type property.
    pub fn list_options(&self, key: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        unsafe {
            let props = obs::obs_source_properties(self.0);
            if props.is_null() {
                return out;
            }
            let prop = obs::obs_properties_get(props, cstr(key).as_ptr());
            if !prop.is_null() {
                let count = obs::obs_property_list_item_count(prop);
                for i in 0..count {
                    let label = cstr_ptr_to_string(obs::obs_property_list_item_name(prop, i));
                    let value = cstr_ptr_to_string(obs::obs_property_list_item_string(prop, i));
                    if !value.is_empty() {
                        out.push((label, value));
                    }
                }
            }
            obs::obs_properties_destroy(props);
        }
        out
    }

    /// Reload a browser source by invoking its "refreshnocache" property button — the
    /// same action obs-browser exposes in its Properties dialog. No-op for any source
    /// that doesn't expose that button (i.e. anything but a browser source).
    pub fn refresh_browser(&self) {
        unsafe {
            let props = obs::obs_source_properties(self.0);
            if props.is_null() {
                return;
            }
            let prop = obs::obs_properties_get(props, cstr("refreshnocache").as_ptr());
            if !prop.is_null() {
                obs::obs_property_button_clicked(prop, self.0 as *mut c_void);
            }
            obs::obs_properties_destroy(props);
        }
    }
}

/// A filter captured for persistence: its type id, display name, and the full
/// settings as a JSON string (round-tripped through libobs's obs_data).
pub struct FilterSnapshot {
    pub type_id: String,
    pub name: String,
    pub settings: String,
}

/// One editable property of a source (for a generic OBS-style properties editor).
pub struct PropDesc {
    pub key: String,
    pub label: String,
    /// 0 = float, 1 = int, 2 = bool, 3 = list, 4 = file path
    pub kind: u8,
    pub value: f64, // float/int value; bool 0/1; list = selected index
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub options: Vec<String>,
    /// Unit suffix shown after the value (e.g. " dB", " ms"), if any.
    pub suffix: String,
    /// Current value for a path property (kind 4); also the file-dialog filter
    /// glob (e.g. "*.cube *.png") in `path_filter`.
    pub path_value: String,
    pub path_filter: String,
    int_values: Vec<i64>,
    string_values: Vec<String>,
    is_string_list: bool,
}

/// Whether a source/filter type id is currently registered (e.g. the NVIDIA
/// audio filter only registers when the NVIDIA Audio FX redistributable is
/// installed). Lets the UI hide options that would fail to create.
pub fn source_type_available(id: &str) -> bool {
    unsafe { !obs::obs_source_get_display_name(cstr(id).as_ptr()).is_null() }
}

/// Enumerate the editable properties of a source (by raw pointer — works for
/// filters too). Only int/float/bool/list properties are returned.
pub fn source_properties(ptr: usize) -> Vec<PropDesc> {
    let mut out = Vec::new();
    if ptr == 0 {
        return out;
    }
    let src = ptr as *mut obs::obs_source_t;
    unsafe {
        let props = obs::obs_source_properties(src);
        if props.is_null() {
            return out;
        }
        let settings = obs::obs_source_get_settings(src);
        let mut p = obs::obs_properties_first(props);
        while !p.is_null() {
            let ptype = obs::obs_property_get_type(p);
            let key = cstr_ptr_to_string(obs::obs_property_name(p));
            let kc = cstr(&key);
            let mut d = PropDesc {
                key: key.clone(),
                label: cstr_ptr_to_string(obs::obs_property_description(p)),
                kind: 255,
                value: 0.0,
                min: 0.0,
                max: 1.0,
                step: 1.0,
                options: Vec::new(),
                suffix: String::new(),
                path_value: String::new(),
                path_filter: String::new(),
                int_values: Vec::new(),
                string_values: Vec::new(),
                is_string_list: false,
            };
            if ptype == obs::obs_property_type_OBS_PROPERTY_FLOAT {
                d.kind = 0;
                d.min = obs::obs_property_float_min(p);
                d.max = obs::obs_property_float_max(p);
                d.step = obs::obs_property_float_step(p);
                d.value = obs::obs_data_get_double(settings, kc.as_ptr());
                d.suffix = cstr_ptr_to_string(obs::obs_property_float_suffix(p));
            } else if ptype == obs::obs_property_type_OBS_PROPERTY_INT {
                d.kind = 1;
                d.min = obs::obs_property_int_min(p) as f64;
                d.max = obs::obs_property_int_max(p) as f64;
                d.step = obs::obs_property_int_step(p) as f64;
                d.value = obs::obs_data_get_int(settings, kc.as_ptr()) as f64;
                d.suffix = cstr_ptr_to_string(obs::obs_property_int_suffix(p));
            } else if ptype == obs::obs_property_type_OBS_PROPERTY_BOOL {
                d.kind = 2;
                d.value = if obs::obs_data_get_bool(settings, kc.as_ptr()) { 1.0 } else { 0.0 };
            } else if ptype == obs::obs_property_type_OBS_PROPERTY_LIST {
                let fmt = obs::obs_property_list_format(p);
                let count = obs::obs_property_list_item_count(p);
                if fmt == obs::obs_combo_format_OBS_COMBO_FORMAT_INT {
                    d.kind = 3;
                    let cur = obs::obs_data_get_int(settings, kc.as_ptr());
                    for i in 0..count {
                        d.options.push(cstr_ptr_to_string(obs::obs_property_list_item_name(p, i)));
                        let v = obs::obs_property_list_item_int(p, i);
                        if v == cur {
                            d.value = i as f64;
                        }
                        d.int_values.push(v);
                    }
                } else if fmt == obs::obs_combo_format_OBS_COMBO_FORMAT_STRING {
                    d.kind = 3;
                    d.is_string_list = true;
                    let cur = cstr_ptr_to_string(obs::obs_data_get_string(settings, kc.as_ptr()));
                    for i in 0..count {
                        d.options.push(cstr_ptr_to_string(obs::obs_property_list_item_name(p, i)));
                        let v = cstr_ptr_to_string(obs::obs_property_list_item_string(p, i));
                        if v == cur {
                            d.value = i as f64;
                        }
                        d.string_values.push(v);
                    }
                }
            } else if ptype == obs::obs_property_type_OBS_PROPERTY_PATH {
                d.kind = 4;
                d.path_value = cstr_ptr_to_string(obs::obs_data_get_string(settings, kc.as_ptr()));
                d.path_filter = cstr_ptr_to_string(obs::obs_property_path_filter(p));
            }
            if d.kind != 255 {
                out.push(d);
            }
            obs::obs_property_next(&mut p);
        }
        obs::obs_data_release(settings);
        obs::obs_properties_destroy(props);
    }
    out
}

/// Apply a numeric value to a property (handles float/int/bool/list by `kind`,
/// resolving list indices back to their int/string values).
pub fn set_source_prop(ptr: usize, desc: &PropDesc, value: f64) {
    if ptr == 0 {
        return;
    }
    let src = ptr as *mut obs::obs_source_t;
    let key = cstr(&desc.key);
    unsafe {
        let settings = obs::obs_data_create();
        match desc.kind {
            0 => obs::obs_data_set_double(settings, key.as_ptr(), value),
            1 => obs::obs_data_set_int(settings, key.as_ptr(), value as i64),
            2 => obs::obs_data_set_bool(settings, key.as_ptr(), value > 0.5),
            3 => {
                let idx = value as usize;
                if desc.is_string_list {
                    if let Some(v) = desc.string_values.get(idx) {
                        obs::obs_data_set_string(settings, key.as_ptr(), cstr(v).as_ptr());
                    }
                } else if let Some(&v) = desc.int_values.get(idx) {
                    obs::obs_data_set_int(settings, key.as_ptr(), v);
                }
            }
            _ => {}
        }
        obs::obs_source_update(src, settings);
        obs::obs_data_release(settings);
    }
}

/// Apply a string value to a property (used for path properties, kind 4 — e.g.
/// the LUT file of `clut_filter`).
pub fn set_source_prop_string(ptr: usize, key: &str, value: &str) {
    if ptr == 0 {
        return;
    }
    let src = ptr as *mut obs::obs_source_t;
    let key = cstr(key);
    let val = cstr(value);
    unsafe {
        let settings = obs::obs_data_create();
        obs::obs_data_set_string(settings, key.as_ptr(), val.as_ptr());
        obs::obs_source_update(src, settings);
        obs::obs_data_release(settings);
    }
}

unsafe extern "C" fn collect_filter(
    _parent: *mut obs::obs_source_t,
    child: *mut obs::obs_source_t,
    param: *mut c_void,
) {
    let out = &mut *(param as *mut Vec<(String, usize)>);
    let name = cstr_ptr_to_string(obs::obs_source_get_name(child));
    out.push((name, child as usize));
}

unsafe fn cstr_ptr_to_string(p: *const std::os::raw::c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

/// A libobs scene handle (plus its backing source).
#[derive(Clone, Copy)]
pub struct Scene {
    scene: *mut obs::obs_scene_t,
    source: *mut obs::obs_source_t,
}

impl Scene {
    /// Raw `obs_source_t*` (as `usize`) for the scene, e.g. to feed a preview's
    /// [`PreviewState::render_source`] so an obs_display renders this scene directly.
    pub fn source_ptr(&self) -> usize {
        self.source as usize
    }

    /// Mark the scene (and its children) as "showing" so capture sources
    /// (display/window/game/webcam) start producing frames even though the scene
    /// isn't on an output channel. Required for the studio-mode PREVIEW pane —
    /// without it those sources render black. Must be balanced by [`Scene::dec_showing`].
    pub fn inc_showing(&self) {
        unsafe { obs::obs_source_inc_showing(self.source) }
    }

    /// Release a showing reference taken by [`Scene::inc_showing`].
    pub fn dec_showing(&self) {
        unsafe { obs::obs_source_dec_showing(self.source) }
    }

    /// View this scene as a plain [`Source`] so it can be nested inside another
    /// scene via [`Engine::scene_add`] (a "scene source", like OBS's add-existing-
    /// scene). The returned handle aliases the scene's own source pointer — the
    /// scene still owns its lifetime, so the nested scene item must be detached with
    /// `SceneItem::remove` only (never `release_source`, which would destroy it).
    pub fn as_source(&self) -> Source {
        Source(self.source)
    }
}

/// A placed item (a source inside a scene), positionable/transformable.
#[derive(Clone, Copy)]
pub struct SceneItem(*mut obs::obs_sceneitem_t);

impl SceneItem {
    /// Set the item's top-left position in canvas coordinates.
    pub fn set_pos(&self, x: f32, y: f32) {
        // vec2 is opaque in bindgen but is just two f32s in libobs.
        let pos: [f32; 2] = [x, y];
        unsafe { obs::obs_sceneitem_set_pos(self.0, pos.as_ptr() as *const obs::vec2) }
    }

    /// Scale the item to fit within `w`x`h` while preserving aspect ratio
    /// (useful so a 1080p capture fills a 720p canvas).
    pub fn fit_bounds(&self, w: f32, h: f32) {
        let bounds: [f32; 2] = [w, h];
        unsafe {
            obs::obs_sceneitem_set_bounds_type(self.0, obs::obs_bounds_type_OBS_BOUNDS_SCALE_INNER);
            obs::obs_sceneitem_set_bounds(self.0, bounds.as_ptr() as *const obs::vec2);
        }
    }

    /// Place the item in a canvas-space box (top-left x,y and size w,h). Uses
    /// STRETCH bounds so the source fills the box exactly (box edges == source
    /// edges, no aspect-preserving letterbox), so the transform overlay matches.
    pub fn set_box(&self, x: f32, y: f32, w: f32, h: f32) {
        let pos: [f32; 2] = [x, y];
        let bounds: [f32; 2] = [w.max(1.0), h.max(1.0)];
        unsafe {
            obs::obs_sceneitem_set_bounds_type(self.0, obs::obs_bounds_type_OBS_BOUNDS_STRETCH);
            obs::obs_sceneitem_set_bounds(self.0, bounds.as_ptr() as *const obs::vec2);
            obs::obs_sceneitem_set_pos(self.0, pos.as_ptr() as *const obs::vec2);
        }
    }

    /// Crop the item's source by `l`/`t`/`r`/`b` pixels (in the source's own
    /// resolution), trimming edges before the bounds box is applied (OBS's crop).
    pub fn set_crop(&self, l: i32, t: i32, r: i32, b: i32) {
        let crop = obs::obs_sceneitem_crop {
            left: l.max(0), top: t.max(0), right: r.max(0), bottom: b.max(0),
        };
        unsafe { obs::obs_sceneitem_set_crop(self.0, &crop) };
    }

    /// Current crop (left, top, right, bottom) in source pixels.
    pub fn crop(&self) -> (i32, i32, i32, i32) {
        let mut c = obs::obs_sceneitem_crop::default();
        unsafe { obs::obs_sceneitem_get_crop(self.0, &mut c) };
        (c.left, c.top, c.right, c.bottom)
    }

    /// Show/hide the item in its scene.
    pub fn set_visible(&self, visible: bool) {
        unsafe { obs::obs_sceneitem_set_visible(self.0, visible) };
    }

    /// Whether the item is currently visible.
    pub fn is_visible(&self) -> bool {
        unsafe { obs::obs_sceneitem_visible(self.0) }
    }

    /// Remove the item from its scene (releases the scene's ref on the source).
    pub fn remove(&self) {
        unsafe { obs::obs_sceneitem_remove(self.0) };
    }

    /// Lock/unlock the item (prevents moving/transforming in the preview).
    pub fn set_locked(&self, locked: bool) {
        unsafe { obs::obs_sceneitem_set_locked(self.0, locked) };
    }

    /// Whether the item is locked.
    pub fn is_locked(&self) -> bool {
        unsafe { obs::obs_sceneitem_locked(self.0) }
    }

    /// Move the item one step up in the scene's z-order.
    pub fn move_up(&self) {
        unsafe { obs::obs_sceneitem_set_order(self.0, obs::obs_order_movement_OBS_ORDER_MOVE_UP) };
    }

    /// Move the item one step down in the scene's z-order.
    pub fn move_down(&self) {
        unsafe { obs::obs_sceneitem_set_order(self.0, obs::obs_order_movement_OBS_ORDER_MOVE_DOWN) };
    }

    /// Set the item's absolute position in the scene's z-order (0 = back).
    pub fn set_order_position(&self, pos: i32) {
        unsafe { obs::obs_sceneitem_set_order_position(self.0, pos) };
    }

    /// Raw obs_sceneitem pointer as usize (for the native preview input handler).
    pub fn as_raw(&self) -> usize {
        self.0 as usize
    }
}

/// A scene-transition source. Lives on a program output channel; scenes are
/// swapped through it (cut/fade). Lifetime owned by the [`Engine`].
#[derive(Clone, Copy)]
pub struct Transition(*mut obs::obs_source_t);

/// Base canvas configuration.
pub struct VideoConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Default for VideoConfig {
    fn default() -> Self {
        Self { width: 1280, height: 720, fps: 60 }
    }
}

/// Encoder settings for streaming/recording (Output settings in the UI).
#[derive(Clone)]
pub struct EncoderConfig {
    pub video_kbps: i64,
    pub audio_kbps: i64,
    /// "auto" (NVENC → x264), "nvenc", or "x264".
    pub encoder: String,
    /// "CBR", "VBR", or "CQP" (mapped to CRF for x264).
    pub rate_control: String,
    /// Constant-quality level used when rate_control is CQP/CRF.
    pub cq_level: i64,
    /// Keyframe interval in seconds (0 = encoder default).
    pub keyint_sec: i64,
    /// "performance", "balanced", "quality", or "max" (translated per encoder).
    pub preset: String,
    /// H.264 profile: "baseline", "main", "high", or "" for the encoder default.
    pub profile: String,
    /// Number of B-frames (0..=4); negative leaves the encoder default.
    pub bframes: i64,
}

impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            video_kbps: 8000,
            audio_kbps: 160,
            encoder: "auto".into(),
            rate_control: "CBR".into(),
            cq_level: 23,
            keyint_sec: 2,
            preset: "quality".into(),
            profile: "high".into(),
            bframes: 2,
        }
    }
}

impl EncoderConfig {
    /// Video encoder type ids to try, in preference order. `"auto"` walks the
    /// common hardware encoders before falling back to x264; an explicit id is
    /// tried first with x264 as a last-resort fallback so a bad pick still streams.
    fn encoder_ids(&self) -> Vec<&str> {
        match self.encoder.as_str() {
            "auto" | "" => vec!["obs_nvenc_h264_tex", "h264_texture_amf", "obs_qsv11_v2", "obs_qsv11", "obs_x264"],
            id => vec![id, "obs_x264"],
        }
    }
}

/// Enumerate the H.264 video encoders this libobs build offers (id, display name),
/// skipping deprecated/internal ones. Used to populate the Output settings encoder
/// picker (#29); the engine must be running. RTMP/YouTube want H.264, so other
/// codecs (HEVC/AV1) are filtered out here.
pub fn available_video_encoders() -> Vec<(String, String)> {
    const CAP_DEPRECATED_OR_INTERNAL: u32 = (1 << 0) | (1 << 3);
    let mut out = Vec::new();
    unsafe {
        let mut idx = 0usize;
        let mut id: *const std::os::raw::c_char = std::ptr::null();
        while obs::obs_enum_encoder_types(idx, &mut id) {
            idx += 1;
            if id.is_null() {
                continue;
            }
            if obs::obs_get_encoder_type(id) != obs::obs_encoder_type_OBS_ENCODER_VIDEO {
                continue;
            }
            if obs::obs_get_encoder_caps(id) & CAP_DEPRECATED_OR_INTERNAL != 0 {
                continue;
            }
            let codec = cstr_ptr_to_string(obs::obs_get_encoder_codec(id));
            if codec != "h264" {
                continue;
            }
            let id_s = cstr_ptr_to_string(id);
            if id_s.is_empty() {
                continue;
            }
            let label = cstr_ptr_to_string(obs::obs_encoder_get_display_name(id));
            out.push((id_s.clone(), if label.is_empty() { id_s } else { label }));
        }
    }
    out
}

/// A per-user, writable directory for libobs module config — most importantly the
/// obs-browser CEF disk cache. Created if missing. `%APPDATA%\FramDrop\obs` on
/// Windows; `None` (→ libobs default / NULL) when the var is unset or unwritable, so
/// startup still proceeds. Without this the cache lands next to the exe and fails
/// when that's read-only (Program Files), blanking every browser source.
fn module_config_dir() -> Option<String> {
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("LOCALAPPDATA"))?;
    let dir = std::path::Path::new(&base).join("FramDrop").join("obs");
    std::fs::create_dir_all(&dir).ok()?;
    dir.to_str().map(|s| s.to_string())
}

/// The libobs engine. One instance at a time; tears down on drop.
pub struct Engine {
    tracked: RefCell<Vec<*mut obs::obs_source_t>>,
    shut: bool,
    /// Persistent CPU-usage sampler for the stats dock (#35). `os_cpu_usage_info`
    /// measures the delta between successive queries, so it must live across ticks.
    cpu_info: Cell<*mut obs::os_cpu_usage_info>,
}

impl Engine {
    /// Start libobs, bring up D3D11 video + audio, and load plugin modules.
    pub fn new(cfg: &VideoConfig) -> Result<Engine, String> {
        unsafe {
            let locale = cstr("en-US");
            // obs-browser (CEF) stores its disk cache / GPUCache under
            // obs_module_config_path(). Passing NULL here makes that resolve relative
            // to the working directory (…\bin\64bit\obs-browser\), which is read-only
            // in an installed build under Program Files — CEF then can't create its
            // cache and every browser source renders blank. (It works from the dev run
            // script only because that launches out of a writable tree.) Point libobs
            // at a per-user writable dir so browser sources render in installed builds.
            let module_config = module_config_dir();
            let module_config_c = module_config
                .as_deref()
                .and_then(|p| std::ffi::CString::new(p).ok());
            let module_config_ptr =
                module_config_c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
            if !obs::obs_startup(locale.as_ptr(), module_config_ptr, std::ptr::null_mut()) {
                return Err("obs_startup failed".into());
            }

            let gfx = cstr("libobs-d3d11");
            let mut ovi = obs::obs_video_info {
                graphics_module: gfx.as_ptr(),
                fps_num: cfg.fps,
                fps_den: 1,
                base_width: cfg.width,
                base_height: cfg.height,
                output_width: cfg.width,
                output_height: cfg.height,
                output_format: obs::video_format_VIDEO_FORMAT_NV12,
                adapter: 0,
                gpu_conversion: true,
                colorspace: obs::video_colorspace_VIDEO_CS_709,
                range: obs::video_range_type_VIDEO_RANGE_PARTIAL,
                scale_type: obs::obs_scale_type_OBS_SCALE_BICUBIC,
            };
            let rc = obs::obs_reset_video(&mut ovi);
            if rc != obs::OBS_VIDEO_SUCCESS as i32 {
                obs::obs_shutdown();
                return Err(format!("obs_reset_video failed: {rc}"));
            }

            let oai = obs::obs_audio_info {
                samples_per_sec: 48_000,
                speakers: obs::speaker_layout_SPEAKERS_STEREO,
            };
            if !obs::obs_reset_audio(&oai) {
                obs::obs_shutdown();
                return Err("obs_reset_audio failed".into());
            }

            obs::obs_load_all_modules();
            obs::obs_post_load_modules();
        }
        // Start the CPU-usage sampler now so the first stats tick has a baseline (#35).
        let cpu_info = unsafe { obs::os_cpu_usage_info_start() };
        Ok(Engine { tracked: RefCell::new(Vec::new()), shut: false, cpu_info: Cell::new(cpu_info) })
    }

    /// Create an empty scene.
    pub fn create_scene(&self, name: &str) -> Scene {
        unsafe {
            let scene = obs::obs_scene_create(cstr(name).as_ptr());
            let source = obs::obs_scene_get_source(scene);
            self.tracked.borrow_mut().push(source);
            Scene { scene, source }
        }
    }

    /// Create a flat `color_source` (color is 0xAABBGGRR / ABGR).
    pub fn create_color_source(&self, name: &str, color_abgr: u32, w: u32, h: u32) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_int(settings, cstr("color").as_ptr(), color_abgr as i64);
            obs::obs_data_set_int(settings, cstr("width").as_ptr(), w as i64);
            obs::obs_data_set_int(settings, cstr("height").as_ptr(), h as i64);
            let src = obs::obs_source_create(
                cstr("color_source").as_ptr(),
                cstr(name).as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(settings);
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create a source by its libobs type id with default settings
    /// (e.g. "monitor_capture", "window_capture", "color_source").
    pub fn create_source(&self, type_id: &str, name: &str) -> Source {
        unsafe {
            let src = obs::obs_source_create(
                cstr(type_id).as_ptr(),
                cstr(name).as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create a source by type id with its settings applied AT creation time
    /// (from a JSON string). Used to restore persisted sources — passing the
    /// settings up front matters for types like `monitor_capture`, whose default
    /// (empty) settings would pick an unsupported capture path.
    pub fn create_source_with_json(&self, type_id: &str, name: &str, json: &str) -> Source {
        unsafe {
            let j = json.trim();
            let data = if j.is_empty() || j == "{}" {
                std::ptr::null_mut()
            } else {
                obs::obs_data_create_from_json(cstr(j).as_ptr())
            };
            let src = obs::obs_source_create(
                cstr(type_id).as_ptr(),
                cstr(name).as_ptr(),
                data,
                std::ptr::null_mut(),
            );
            // Re-apply via obs_source_update so capture sources actually (re)start.
            // Several plugins (dshow_input webcams, ffmpeg media, image_source) load
            // their device/file on the UPDATE signal, not just at create — without this
            // a restored source comes back empty (only the box outline shows). Passing
            // settings at create still matters for monitor_capture (picks DXGI, not WGC),
            // so we do both.
            if !data.is_null() {
                obs::obs_source_update(src, data);
                obs::obs_data_release(data);
            }
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create a video-capture (webcam) source, auto-selecting the first device.
    ///
    /// `dshow_input` shows nothing until `video_device_id` is set, so we create
    /// the source, enumerate its device-list property, pick a default device, and
    /// update the source with it.
    ///
    /// Device preference for a *new* source: if a device whose name contains
    /// "framedrop" is present (our companion virtual camera), default to it;
    /// otherwise fall back to the first real entry. This only affects newly added
    /// sources — restored sources keep the user's saved `video_device_id`.
    pub fn create_video_capture(&self, name: &str) -> Source {
        unsafe {
            let src = obs::obs_source_create(
                cstr("dshow_input").as_ptr(),
                cstr(name).as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );

            // Enumerate the device list, preferring a "framedrop" device by label,
            // else the first non-empty entry.
            let mut first: Option<String> = None;
            let mut framedrop: Option<String> = None;
            let props = obs::obs_source_properties(src);
            if !props.is_null() {
                let prop = obs::obs_properties_get(props, cstr("video_device_id").as_ptr());
                if !prop.is_null() {
                    let count = obs::obs_property_list_item_count(prop);
                    for i in 0..count {
                        let value = cstr_ptr_to_string(obs::obs_property_list_item_string(prop, i));
                        if value.is_empty() {
                            continue;
                        }
                        let label = cstr_ptr_to_string(obs::obs_property_list_item_name(prop, i));
                        if first.is_none() {
                            first = Some(value.clone());
                        }
                        if framedrop.is_none() && label.to_lowercase().contains("framedrop") {
                            framedrop = Some(value);
                            break;
                        }
                    }
                }
                obs::obs_properties_destroy(props);
            }
            let chosen = framedrop.or(first);

            if let Some(dev) = chosen {
                let settings = obs::obs_data_create();
                let dev_c = cstr(&dev);
                obs::obs_data_set_string(settings, cstr("video_device_id").as_ptr(), dev_c.as_ptr());
                obs::obs_data_set_string(settings, cstr("last_video_device_id").as_ptr(), dev_c.as_ptr());
                obs::obs_source_update(src, settings);
                obs::obs_data_release(settings);
            }

            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create a display/monitor capture source for the primary monitor.
    ///
    /// We pin `monitor_id` to the GDI device name and force the DXGI duplication
    /// method: an empty id leaves no monitor handle, which makes libobs fall back
    /// to Windows Graphics Capture (WGC) — and WGC requires `libobs-winrt`, which
    /// we don't build, so it crashes. DXGI duplication needs no WinRT.
    /// TODO(M2+): enumerate monitors instead of hard-coding DISPLAY1.
    pub fn create_display_capture(&self, name: &str) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_string(
                settings,
                cstr("monitor_id").as_ptr(),
                cstr("\\\\.\\DISPLAY1").as_ptr(),
            );
            obs::obs_data_set_int(settings, cstr("method").as_ptr(), 1); // METHOD_DXGI
            obs::obs_data_set_bool(settings, cstr("capture_cursor").as_ptr(), true);
            let src = obs::obs_source_create(
                cstr("monitor_capture").as_ptr(),
                cstr(name).as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(settings);
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create a Game Capture source — low-latency hooked capture of a game.
    ///
    /// Defaults to `any_fullscreen` mode, which auto-hooks whichever fullscreen
    /// game (exclusive or borderless) is running. That's the common streaming
    /// case and works with no further setup; the Properties dialog lets the user
    /// pin a specific window instead (sets `capture_mode = "window"`).
    pub fn create_game_capture(&self, name: &str) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_string(
                settings,
                cstr("capture_mode").as_ptr(),
                cstr("any_fullscreen").as_ptr(),
            );
            obs::obs_data_set_bool(settings, cstr("capture_cursor").as_ptr(), true);
            // Capture the hooked game's audio through the source itself. OBS aligns
            // it to the captured video frames, so this audio stays in sync with the
            // game's picture automatically (the separate process-loopback source we
            // used before drifted because game_capture's GPU path delays the video).
            obs::obs_data_set_bool(settings, cstr("capture_audio").as_ptr(), true);
            let src = obs::obs_source_create(
                cstr("game_capture").as_ptr(),
                cstr(name).as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(settings);
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create a Window Capture source for a single application window.
    ///
    /// Uses `method = WGC` (Windows Graphics Capture): BitBlt cannot capture
    /// GPU-accelerated windows (Chrome, Electron apps, hardware-accelerated games)
    /// — they come back black. WGC handles them, and `libobs-winrt` (which WGC needs)
    /// is now built into the rundir. To avoid a blank source on add, we auto-select
    /// the first real window that isn't our own; Properties lets the user change it.
    pub fn create_window_capture(&self, name: &str) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_int(settings, cstr("method").as_ptr(), 2); // METHOD_WGC
            obs::obs_data_set_bool(settings, cstr("cursor").as_ptr(), true);
            // Capture the window's audio through the source itself (WGC, like
            // game_capture), so it's mixed via the scene and follows the captured
            // window / scene visibility instead of a standalone loopback source.
            obs::obs_data_set_bool(settings, cstr("capture_audio").as_ptr(), true);
            let src = obs::obs_source_create(
                cstr("window_capture").as_ptr(),
                cstr(name).as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(settings);

            // Pick the first window whose label isn't our own app, so the freshly
            // added source shows something instead of an empty box.
            let mut chosen: Option<String> = None;
            let props = obs::obs_source_properties(src);
            if !props.is_null() {
                let prop = obs::obs_properties_get(props, cstr("window").as_ptr());
                if !prop.is_null() {
                    let count = obs::obs_property_list_item_count(prop);
                    for i in 0..count {
                        let label = cstr_ptr_to_string(obs::obs_property_list_item_name(prop, i));
                        let value = cstr_ptr_to_string(obs::obs_property_list_item_string(prop, i));
                        if !value.is_empty() && !label.to_lowercase().contains("framdrop") {
                            chosen = Some(value);
                            break;
                        }
                    }
                }
                obs::obs_properties_destroy(props);
            }
            if let Some(win) = chosen {
                let s = obs::obs_data_create();
                obs::obs_data_set_string(s, cstr("window").as_ptr(), cstr(&win).as_ptr());
                obs::obs_source_update(src, s);
                obs::obs_data_release(s);
            }

            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create a GDI+ text source showing `text` (Arial, white, on transparent).
    ///
    /// For overlays — "be right back", labels, now-playing. The text content is a
    /// plain `text` string setting, so `Source::get_string`/`set_string` edit it
    /// directly. The `text_gdiplus` source's own default font size is only 36px, so
    /// scaling the source box up rasterizes a tiny bitmap and looks pixelated; we
    /// render at 256px (matching OBS's `_v2` default) so the glyph texture has enough
    /// resolution to scale crisply. Face/colour stay at libobs defaults otherwise.
    pub fn create_text_source(&self, name: &str, text: &str) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_string(settings, cstr("text").as_ptr(), cstr(text).as_ptr());
            let font = obs::obs_data_create();
            obs::obs_data_set_string(font, cstr("face").as_ptr(), cstr("Arial").as_ptr());
            obs::obs_data_set_int(font, cstr("size").as_ptr(), 256);
            obs::obs_data_set_obj(settings, cstr("font").as_ptr(), font);
            obs::obs_data_release(font);
            let src = obs::obs_source_create(
                cstr("text_gdiplus").as_ptr(),
                cstr(name).as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(settings);
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create a Media source (ffmpeg) playing the local file at `path`.
    ///
    /// For intro videos / stingers / background loops. `local_file` + the
    /// `is_local_file` flag drive playback; `looping` defaults off (one-shot,
    /// the common stinger case) and is toggled from the Properties dialog.
    pub fn create_media_source(&self, name: &str, path: &str) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_bool(settings, cstr("is_local_file").as_ptr(), true);
            obs::obs_data_set_string(settings, cstr("local_file").as_ptr(), cstr(path).as_ptr());
            obs::obs_data_set_bool(settings, cstr("looping").as_ptr(), false);
            let src = obs::obs_source_create(
                cstr("ffmpeg_source").as_ptr(),
                cstr(name).as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(settings);
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create an image source displaying the file at `path`.
    pub fn create_image_source(&self, name: &str, path: &str) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_string(settings, cstr("file").as_ptr(), cstr(path).as_ptr());
            let src = obs::obs_source_create(
                cstr("image_source").as_ptr(),
                cstr(name).as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(settings);
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Create an image-slideshow source cycling through `files` (image paths).
    ///
    /// Useful for sponsor/overlay rotations. `obs_source_create("slideshow", …)`
    /// resolves to the latest registered version (the `slideshow_v2` / mk2
    /// implementation in this build); its `files` setting is an array of objects
    /// each keyed `value` = path. `slide_time` is ms-per-slide and it loops by
    /// default. The set persists/restores through `settings_json` like any source.
    pub fn create_slideshow_source(&self, name: &str, files: &[String]) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            let arr = obs::obs_data_array_create();
            for f in files {
                let item = obs::obs_data_create();
                obs::obs_data_set_string(item, cstr("value").as_ptr(), cstr(f).as_ptr());
                obs::obs_data_array_push_back(arr, item);
                obs::obs_data_release(item);
            }
            obs::obs_data_set_array(settings, cstr("files").as_ptr(), arr);
            obs::obs_data_array_release(arr);
            obs::obs_data_set_int(settings, cstr("slide_time").as_ptr(), 8000);
            obs::obs_data_set_string(settings, cstr("transition").as_ptr(), cstr("fade").as_ptr());
            obs::obs_data_set_bool(settings, cstr("loop").as_ptr(), true);
            let src = obs::obs_source_create(
                cstr("slideshow").as_ptr(),
                cstr(name).as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(settings);
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Desktop (output) audio capture — default render device.
    pub fn create_audio_output_capture(&self, name: &str) -> Source {
        self.create_source("wasapi_output_capture", name)
    }

    /// Microphone (input) audio capture — default capture device.
    pub fn create_audio_input_capture(&self, name: &str) -> Source {
        self.create_source("wasapi_input_capture", name)
    }

    /// Application/window-specific audio capture (Windows process loopback). Pick the
    /// target process via its `window` property in the source's Properties dialog.
    pub fn create_app_audio_capture(&self, name: &str) -> Source {
        self.create_source("wasapi_process_output_capture", name)
    }

    /// Route an audio source onto a global mixer channel (1..=5; 0 is program).
    pub fn set_audio_channel(&self, channel: u32, source: &Source) {
        unsafe { obs::obs_set_output_source(channel, source.0) };
    }

    /// Clear a global mixer channel.
    pub fn clear_audio_channel(&self, channel: u32) {
        unsafe { obs::obs_set_output_source(channel, std::ptr::null_mut()) };
    }

    /// Point audio monitoring at the system default playback device so sources
    /// set to "Monitor" / "Monitor + Output" are actually audible in-app. Safe to
    /// call once at startup; a per-source monitoring type of "none" is unaffected.
    pub fn init_audio_monitoring(&self) {
        unsafe {
            let id = cstr("default");
            let name = cstr("Default");
            obs::obs_set_audio_monitoring_device(name.as_ptr(), id.as_ptr());
        }
    }

    /// Release a tracked source now (used when removing an audio source or a scene
    /// item). `obs_source_remove` first detaches it from the main canvas (so the
    /// canvas's strong ref — see the shutdown notes — is dropped) and frees its
    /// registered name, so a re-added default source doesn't collide ("… 2").
    pub fn release_source(&self, source: &Source) {
        let ptr = source.0;
        self.tracked.borrow_mut().retain(|&p| p != ptr);
        unsafe {
            obs::obs_source_remove(ptr);
            obs::obs_source_release(ptr);
        }
    }

    /// Release a tracked scene now (used when deleting a scene). Release the scene's
    /// child sources via [`release_source`] FIRST, then this. `obs_source_remove`
    /// detaches the scene from the main canvas (dropping its SCENE_REF hold) so the
    /// release actually destroys it instead of leaking until shutdown.
    pub fn release_scene(&self, scene: &Scene) {
        let ptr = scene.source;
        self.tracked.borrow_mut().retain(|&p| p != ptr);
        unsafe {
            obs::obs_source_remove(ptr);
            obs::obs_source_release(ptr);
        }
    }

    /// Create a CEF browser source rendering `url` at `w`x`h`.
    pub fn create_browser_source(&self, name: &str, url: &str, w: u32, h: u32) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_string(settings, cstr("url").as_ptr(), cstr(url).as_ptr());
            obs::obs_data_set_int(settings, cstr("width").as_ptr(), w as i64);
            obs::obs_data_set_int(settings, cstr("height").as_ptr(), h as i64);
            let src = obs::obs_source_create(
                cstr("browser_source").as_ptr(),
                cstr(name).as_ptr(),
                settings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(settings);
            self.tracked.borrow_mut().push(src);
            Source(src)
        }
    }

    /// Add a source to a scene, returning the placed item.
    pub fn scene_add(&self, scene: &Scene, source: &Source) -> SceneItem {
        unsafe { SceneItem(obs::obs_scene_add(scene.scene, source.0)) }
    }

    /// Route a scene to an output channel (channel 0 is the program output).
    pub fn set_output_scene(&self, channel: u32, scene: &Scene) {
        unsafe { obs::obs_set_output_source(channel, scene.source) }
    }

    /// Register a raw-video tap delivering RGBA frames at the given size.
    pub fn add_frame_tap(&self, w: u32, h: u32) -> FrameTap {
        FrameTap::new(w, h)
    }

    /// Whether the video pipeline is currently feeding an output (streaming or
    /// recording). Video/audio settings can only be changed while this is false.
    pub fn is_output_active(&self) -> bool {
        unsafe { obs::obs_video_active() }
    }

    /// Composited program FPS plus render-thread lag counters. Valid whenever the
    /// engine is up; drives the live FPS / "render lag" readouts in the status bar.
    pub fn render_stats(&self) -> RenderStats {
        unsafe {
            // Encoding lag (frames the video pipeline had to skip because the encoder
            // couldn't keep up) comes from the core video output, not the renderer.
            let video = obs::obs_get_video();
            let (enc_total, enc_skipped) = if video.is_null() {
                (0, 0)
            } else {
                (
                    obs::video_output_get_total_frames(video),
                    obs::video_output_get_skipped_frames(video),
                )
            };
            RenderStats {
                fps: obs::obs_get_active_fps(),
                avg_frame_time_ns: obs::obs_get_average_frame_time_ns(),
                total_frames: obs::obs_get_total_frames(),
                lagged_frames: obs::obs_get_lagged_frames(),
                encoded_frames: enc_total,
                skipped_frames: enc_skipped,
            }
        }
    }

    /// Process-wide system stats for the dock (#35): CPU% for this process, its
    /// resident memory, and free disk space on the volume holding `disk_path`
    /// (the recording directory). CPU% is the delta since the previous query, so
    /// it self-calibrates after the first tick.
    pub fn system_stats(&self, disk_path: &str) -> SystemStats {
        unsafe {
            let cpu = self.cpu_info.get();
            let cpu_percent = if cpu.is_null() { 0.0 } else { obs::os_cpu_usage_info_query(cpu) };
            // os_get_free_disk_space returns -1 on error; clamp to 0.
            let free_disk = if disk_path.is_empty() {
                0
            } else {
                obs::os_get_free_disk_space(cstr(disk_path).as_ptr()).max(0)
            };
            SystemStats {
                cpu_percent,
                memory_bytes: obs::os_get_proc_resident_size() as u64,
                free_disk_bytes: free_disk as u64,
            }
        }
    }

    /// Re-initialize the video pipeline (canvas/output resolution, fps, downscale
    /// filter). Only valid while no output is active. Existing sources/scenes are
    /// preserved across the reset.
    pub fn reconfigure_video(
        &self,
        base_w: u32,
        base_h: u32,
        out_w: u32,
        out_h: u32,
        fps: u32,
        downscale: &str,
    ) -> Result<(), String> {
        unsafe {
            if obs::obs_video_active() {
                return Err("stop streaming/recording before changing video settings".into());
            }
            let scale_type = match downscale {
                "none" => obs::obs_scale_type_OBS_SCALE_DISABLE,
                "bilinear" => obs::obs_scale_type_OBS_SCALE_BILINEAR,
                "lanczos" => obs::obs_scale_type_OBS_SCALE_LANCZOS,
                "area" => obs::obs_scale_type_OBS_SCALE_AREA,
                "bicubic" => obs::obs_scale_type_OBS_SCALE_BICUBIC,
                _ => obs::obs_scale_type_OBS_SCALE_BICUBIC,
            };
            let gfx = cstr("libobs-d3d11");
            let mut ovi = obs::obs_video_info {
                graphics_module: gfx.as_ptr(),
                fps_num: fps,
                fps_den: 1,
                base_width: base_w,
                base_height: base_h,
                output_width: out_w,
                output_height: out_h,
                output_format: obs::video_format_VIDEO_FORMAT_NV12,
                adapter: 0,
                gpu_conversion: true,
                colorspace: obs::video_colorspace_VIDEO_CS_709,
                range: obs::video_range_type_VIDEO_RANGE_PARTIAL,
                scale_type,
            };
            let rc = obs::obs_reset_video(&mut ovi);
            if rc != obs::OBS_VIDEO_SUCCESS as i32 {
                return Err(format!("obs_reset_video failed: {rc}"));
            }
        }
        Ok(())
    }

    /// Re-initialize the audio pipeline (sample rate + speaker layout). Only valid
    /// while no output is active.
    pub fn reconfigure_audio(&self, sample_rate: u32, channels: &str) -> Result<(), String> {
        unsafe {
            if obs::obs_video_active() {
                return Err("stop streaming/recording before changing audio settings".into());
            }
            let speakers = match channels {
                "mono" => obs::speaker_layout_SPEAKERS_MONO,
                _ => obs::speaker_layout_SPEAKERS_STEREO,
            };
            let oai = obs::obs_audio_info { samples_per_sec: sample_rate, speakers };
            if !obs::obs_reset_audio(&oai) {
                return Err("obs_reset_audio failed".into());
            }
        }
        Ok(())
    }

    /// Start recording the program output to an MP4 at `path`.
    ///
    /// Tries hardware NVENC first, then falls back to software x264 if NVENC
    /// can't start (no GPU support / driver). Audio is AAC; container is the
    /// ffmpeg muxer inferred from the file extension.
    /// Start recording to `path`. `track_mask` is a 6-bit set of recording audio
    /// tracks to write (bit 0 = track 1; always forced on so the file is never
    /// silent): each set bit gets its own AAC encoder bound to the matching audio
    /// mixer, so a source routed to several mixers lands on several VOD tracks (#31).
    pub fn start_recording(
        &self,
        path: &str,
        cfg: &EncoderConfig,
        track_mask: u8,
    ) -> Result<Recorder, String> {
        unsafe {
            let mask = track_mask | 1; // track 1 always present

            // Output: ffmpeg muxer to the given file path.
            let osettings = obs::obs_data_create();
            obs::obs_data_set_string(osettings, cstr("path").as_ptr(), cstr(path).as_ptr());
            let output = obs::obs_output_create(
                cstr("ffmpeg_muxer").as_ptr(),
                cstr("framdrop_rec").as_ptr(),
                osettings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(osettings);

            // One AAC encoder per active track, bound to its mixer, attached to the
            // matching output track slot (compacted in order).
            let mut aencs: Vec<*mut obs::obs_encoder_t> = Vec::new();
            for t in 0..6usize {
                if mask & (1 << t) == 0 {
                    continue;
                }
                let a = make_audio_encoder(cfg.audio_kbps, t);
                obs::obs_output_set_audio_encoder(output, a, aencs.len());
                aencs.push(a);
            }

            // Try encoders in preference order; start succeeds with the first usable one.
            let mut used = String::new();
            let mut venc: *mut obs::obs_encoder_t = std::ptr::null_mut();
            let mut last_err = String::new();
            for id in cfg.encoder_ids() {
                let e = make_video_encoder(id, cfg);
                if e.is_null() {
                    continue;
                }
                obs::obs_output_set_video_encoder(output, e);
                if obs::obs_output_start(output) {
                    used = id.to_string();
                    venc = e;
                    break;
                }
                let p = obs::obs_output_get_last_error(output);
                if !p.is_null() {
                    last_err = std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
                }
                obs::obs_encoder_release(e);
            }

            if venc.is_null() {
                obs::obs_output_release(output);
                for &a in &aencs { obs::obs_encoder_release(a); }
                return Err(format!("could not start recording: {last_err}"));
            }

            Ok(Recorder { output, venc, aencs, encoder: used })
        }
    }

    /// Start streaming the program output to an RTMP server.
    ///
    /// `server` is the RTMP ingest URL (e.g. "rtmp://a.rtmp.youtube.com/live2")
    /// and `key` is the stream key. Same encoder strategy as recording
    /// (NVENC → x264), AAC audio, via the `rtmp_output` + an `rtmp_custom` service.
    /// Start streaming to one OR MORE RTMP destinations simultaneously (#30).
    ///
    /// A single video + audio encoder is created and **shared** across every
    /// destination's `rtmp_output` (libobs distributes the encoded packets to all
    /// attached outputs — the same mechanism that lets recording reuse the stream
    /// encoder), so the program is encoded once regardless of destination count.
    /// `dests[0]` is the primary: a working video encoder is found by trying the
    /// configured ids against it; the rest reuse that encoder. A secondary that
    /// fails to start is kept (inactive, `ok=false`) so the others stream on.
    pub fn start_multi_streaming(
        &self,
        dests: &[StreamDest],
        cfg: &EncoderConfig,
    ) -> Result<MultiStreamer, String> {
        if dests.is_empty() {
            return Err("no stream destinations configured".into());
        }
        unsafe {
            let aenc = make_audio_encoder(cfg.audio_kbps, 0);
            let mut outputs: Vec<*mut obs::obs_output_t> = Vec::new();
            let mut services: Vec<*mut obs::obs_service_t> = Vec::new();
            let mut names: Vec<String> = Vec::new();
            let mut ok: Vec<bool> = Vec::new();

            // Primary destination: find a working video encoder by trying ids.
            let (o0, s0) = make_rtmp_output_service(0, &dests[0]);
            obs::obs_output_set_audio_encoder(o0, aenc, 0);
            obs::obs_output_set_service(o0, s0);
            obs::obs_output_set_reconnect_settings(o0, 20, 2);
            let mut used = String::new();
            let mut venc: *mut obs::obs_encoder_t = std::ptr::null_mut();
            let mut last_err = String::new();
            for id in cfg.encoder_ids() {
                let e = make_video_encoder(id, cfg);
                if e.is_null() {
                    continue;
                }
                obs::obs_output_set_video_encoder(o0, e);
                if obs::obs_output_start(o0) {
                    used = id.to_string();
                    venc = e;
                    break;
                }
                let p = obs::obs_output_get_last_error(o0);
                if !p.is_null() {
                    last_err = std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
                }
                obs::obs_encoder_release(e);
            }
            if venc.is_null() {
                obs::obs_output_release(o0);
                obs::obs_service_release(s0);
                obs::obs_encoder_release(aenc);
                return Err(format!("could not start streaming: {last_err}"));
            }
            outputs.push(o0);
            services.push(s0);
            names.push(dests[0].name.clone());
            ok.push(true);

            // Secondary destinations reuse the shared encoders.
            for (i, d) in dests.iter().enumerate().skip(1) {
                let (o, s) = make_rtmp_output_service(i, d);
                obs::obs_output_set_audio_encoder(o, aenc, 0);
                obs::obs_output_set_video_encoder(o, venc);
                obs::obs_output_set_service(o, s);
                obs::obs_output_set_reconnect_settings(o, 20, 2);
                let started = obs::obs_output_start(o);
                outputs.push(o);
                services.push(s);
                names.push(d.name.clone());
                ok.push(started);
            }

            Ok(MultiStreamer { outputs, services, venc, aenc, encoder: used, names, ok })
        }
    }

    /// Create a scene transition source (`cut_transition` / `fade_transition`).
    ///
    /// In FramDrop the transition sits on program channel 0 and every scene
    /// switch is pushed *through* it, so a "cut" is an instant swap and a "fade"
    /// cross-dissolves. Studio mode uses the same transition to commit the
    /// previewed scene to program on demand.
    pub fn create_transition(&self, type_id: &str, cx: u32, cy: u32) -> Transition {
        unsafe {
            let src = obs::obs_source_create_private(
                cstr(type_id).as_ptr(),
                cstr("framdrop_transition").as_ptr(),
                std::ptr::null_mut(),
            );
            obs::obs_transition_set_size(src, cx, cy);
            obs::obs_transition_set_alignment(src, obs::OBS_ALIGN_CENTER);
            obs::obs_transition_set_scale_type(src, obs::obs_transition_scale_type_OBS_TRANSITION_SCALE_ASPECT);
            self.tracked.borrow_mut().push(src);
            Transition(src)
        }
    }

    /// Create a stinger (video) transition (`obs_stinger_transition`, #36).
    ///
    /// Plays `path` between scenes, swapping the program at `transition_point_ms`
    /// (time-based, `tp_type = 1`). The clip's own audio is mixed in; the swap and
    /// total duration come from the video, so `transition_start`'s duration arg is
    /// ignored for this kind (it must still be non-zero to *animate* rather than cut).
    pub fn create_stinger_transition(
        &self, path: &str, transition_point_ms: i64, cx: u32, cy: u32,
    ) -> Transition {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_string(settings, cstr("path").as_ptr(), cstr(path).as_ptr());
            // tp_type: 1 = time (ms), 2 = frame. We expose the time form.
            obs::obs_data_set_int(settings, cstr("tp_type").as_ptr(), 1);
            obs::obs_data_set_int(settings, cstr("transition_point").as_ptr(), transition_point_ms);
            let src = obs::obs_source_create_private(
                cstr("obs_stinger_transition").as_ptr(),
                cstr("framdrop_transition").as_ptr(),
                settings,
            );
            obs::obs_data_release(settings);
            obs::obs_transition_set_size(src, cx, cy);
            obs::obs_transition_set_alignment(src, obs::OBS_ALIGN_CENTER);
            obs::obs_transition_set_scale_type(src, obs::obs_transition_scale_type_OBS_TRANSITION_SCALE_ASPECT);
            self.tracked.borrow_mut().push(src);
            Transition(src)
        }
    }

    /// Route a transition onto an output channel (0 = program).
    pub fn set_output_transition(&self, channel: u32, t: &Transition) {
        unsafe { obs::obs_set_output_source(channel, t.0) };
    }

    /// Instantly set the transition's active scene (no animation) — used for the
    /// initial program scene and for "cut" switches.
    pub fn transition_to_scene(&self, t: &Transition, scene: &Scene) {
        unsafe { obs::obs_transition_set(t.0, scene.source) };
    }

    /// Drop the transition's strong reference to its active scene (the program
    /// channel renders black until the next `transition_to_scene`). Needed before
    /// tearing down every scene at once (a collection switch) so the transition
    /// doesn't keep a scene we're about to destroy alive — same hold that the
    /// shutdown path clears (see `do_shutdown`).
    pub fn clear_transition(&self, t: &Transition) {
        unsafe { obs::obs_transition_clear(t.0) };
    }

    /// Animate the transition from its current scene to `scene` over
    /// `duration_ms` (0 falls back to an instant set).
    pub fn transition_start(&self, t: &Transition, scene: &Scene, duration_ms: u32) {
        unsafe {
            if duration_ms == 0 {
                obs::obs_transition_set(t.0, scene.source);
            } else {
                obs::obs_transition_start(
                    t.0,
                    obs::obs_transition_mode_OBS_TRANSITION_MODE_AUTO,
                    duration_ms,
                    scene.source,
                );
            }
        }
    }

    /// Start a replay buffer: continuously keep the last `max_seconds` of the
    /// program output in memory, writing a clip to `dir` when [`ReplayBuffer::save`]
    /// is called. Same encoder strategy as recording (NVENC → x264), AAC audio.
    pub fn start_replay_buffer(
        &self,
        dir: &str,
        fmt: &str,
        max_seconds: i64,
        cfg: &EncoderConfig,
    ) -> Result<ReplayBuffer, String> {
        unsafe {
            let aenc = make_audio_encoder(cfg.audio_kbps, 0);

            let osettings = obs::obs_data_create();
            obs::obs_data_set_string(osettings, cstr("directory").as_ptr(), cstr(dir).as_ptr());
            obs::obs_data_set_string(
                osettings,
                cstr("format").as_ptr(),
                cstr("%CCYY-%MM-%DD %hh-%mm-%ss Replay").as_ptr(),
            );
            obs::obs_data_set_string(osettings, cstr("extension").as_ptr(), cstr(fmt).as_ptr());
            obs::obs_data_set_int(osettings, cstr("max_time_sec").as_ptr(), max_seconds);
            obs::obs_data_set_int(osettings, cstr("max_size_mb").as_ptr(), 512);
            let output = obs::obs_output_create(
                cstr("replay_buffer").as_ptr(),
                cstr("framdrop_replay").as_ptr(),
                osettings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(osettings);
            if output.is_null() {
                obs::obs_encoder_release(aenc);
                return Err("replay buffer output is unavailable in this build".into());
            }
            obs::obs_output_set_audio_encoder(output, aenc, 0);

            let mut used = String::new();
            let mut venc: *mut obs::obs_encoder_t = std::ptr::null_mut();
            let mut last_err = String::new();
            for id in cfg.encoder_ids() {
                let e = make_video_encoder(id, cfg);
                if e.is_null() {
                    continue;
                }
                obs::obs_output_set_video_encoder(output, e);
                if obs::obs_output_start(output) {
                    used = id.to_string();
                    venc = e;
                    break;
                }
                let p = obs::obs_output_get_last_error(output);
                if !p.is_null() {
                    last_err = std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
                }
                obs::obs_encoder_release(e);
            }
            if venc.is_null() {
                obs::obs_output_release(output);
                obs::obs_encoder_release(aenc);
                return Err(format!("could not start replay buffer: {last_err}"));
            }
            let _ = used;
            Ok(ReplayBuffer { output, venc, aenc })
        }
    }

    /// Explicitly tear down (also runs on drop).
    pub fn shutdown(mut self) {
        self.do_shutdown();
    }

    /// Tear down the engine.
    ///
    /// Ordering matters: libobs destroys a source whose refcount hits zero on a
    /// background destruction-task thread, so a chain of references torn down at
    /// the last moment (transition → active scene → its scene items → child
    /// sources) can spill *past* `obs_shutdown` and collide with libobs's own
    /// `obs_free_data` cleanup, which logs a non-fatal "Double destroy". We break
    /// that chain up front and drain before shutting down so every source is gone
    /// by the time the core frees its context.
    fn do_shutdown(&mut self) {
        if self.shut {
            return;
        }
        self.shut = true;
        // 0. Let any background recording/stream finalizers flush their files
        //    before we tear down libobs (bounded — close never hangs on this).
        wait_for_finalizers();
        unsafe {
            // 1. Detach from all output channels (program + audio mixer channels).
            //    This drops the channel's reference to the program transition.
            for ch in 0..64u32 {
                obs::obs_set_output_source(ch, std::ptr::null_mut());
            }
            // 2. Decouple every source from the libobs-owned references that would
            //    otherwise outlive our own. Two holders matter:
            //      a) The main canvas is created with the PROGRAM flag, which includes
            //         SCENE_REF — so it holds a STRONG ref to each scene, released only
            //         inside obs_canvas_destroy (i.e. during obs_free_data, after
            //         obs_shutdown begins). obs_source_remove() detaches a source from
            //         its canvas (obs_canvas_remove_source), dropping that scene ref now.
            //      b) A program transition holds a strong ref to its active scene
            //         (obs_transition_set); that ref is otherwise only released inside
            //         the transition's *deferred* destroy. obs_transition_clear() drops
            //         it synchronously.
            //    Without these, the scene → items → child-source teardown chain runs
            //    asynchronously and races obs_free_data → the non-fatal "Double destroy".
            for &src in self.tracked.borrow().iter() {
                if obs::obs_source_get_type(src) == obs::obs_source_type_OBS_SOURCE_TYPE_TRANSITION {
                    obs::obs_transition_clear(src);
                }
                obs::obs_source_remove(src);
            }
            // 3. Let any in-flight composited frame on the video thread drop its
            //    channel reference before we release — otherwise the video thread
            //    re-refs a source we just released ("addref after release").
            thread::sleep(Duration::from_millis(100));
            // 4. Release our references in REVERSE creation order: child sources
            //    before the scene that contains them. Releasing the scene first
            //    defers item cleanup past shutdown (sources remain + double-destroy);
            //    releasing children first lets the scene tear down cleanly. (M0 lesson.)
            for &src in self.tracked.borrow().iter().rev() {
                obs::obs_source_release(src);
            }
            // 5. Let the deferred-destruction chain (scene → items → children) drain
            //    fully before we hand control to the core. Poll the public-source
            //    enumeration instead of guessing a fixed sleep: once libobs reports
            //    no remaining sources, every deferred destroy has run.
            wait_for_sources_drained(Duration::from_millis(1500));
            // Free the stats-dock CPU sampler (#35) before tearing down the core.
            let cpu = self.cpu_info.replace(std::ptr::null_mut());
            if !cpu.is_null() {
                obs::os_cpu_usage_info_destroy(cpu);
            }
            obs::obs_shutdown();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.do_shutdown();
    }
}

/// Build an AAC audio encoder bound to audio mixer `mixer` (0..5). Mixer 0 is the
/// main mix (stream + track 1); higher mixers feed the separate recording tracks
/// for multi-track VODs (#31).
unsafe fn make_audio_encoder(kbps: i64, mixer: usize) -> *mut obs::obs_encoder_t {
    let settings = obs::obs_data_create();
    obs::obs_data_set_int(settings, cstr("bitrate").as_ptr(), kbps);
    let aenc = obs::obs_audio_encoder_create(
        cstr("ffmpeg_aac").as_ptr(),
        cstr(&format!("framdrop_aac_{mixer}")).as_ptr(),
        settings,
        mixer,
        std::ptr::null_mut(),
    );
    obs::obs_data_release(settings);
    obs::obs_encoder_set_audio(aenc, obs::obs_get_audio());
    aenc
}

/// Build a video encoder of the given type id, applying the EncoderConfig.
///
/// Rate control, quality preset and CQ values are encoder-specific, so they're
/// translated per family: NVENC uses `preset2`=p1..p7 and `cqp`; x264 uses
/// `preset`=superfast..slower and CRF (since x264 has no CQP mode).
unsafe fn make_video_encoder(id: &str, cfg: &EncoderConfig) -> *mut obs::obs_encoder_t {
    let settings = obs::obs_data_create();
    let is_nvenc = id.contains("nvenc");

    // Rate control + the value that drives it.
    let rc = if !is_nvenc && cfg.rate_control == "CQP" { "CRF" } else { cfg.rate_control.as_str() };
    obs::obs_data_set_string(settings, cstr("rate_control").as_ptr(), cstr(rc).as_ptr());
    match rc {
        "CQP" => obs::obs_data_set_int(settings, cstr("cqp").as_ptr(), cfg.cq_level),
        "CRF" => obs::obs_data_set_int(settings, cstr("crf").as_ptr(), cfg.cq_level),
        _ => obs::obs_data_set_int(settings, cstr("bitrate").as_ptr(), cfg.video_kbps),
    }
    if cfg.keyint_sec > 0 {
        obs::obs_data_set_int(settings, cstr("keyint_sec").as_ptr(), cfg.keyint_sec);
    }
    // Quality preset, translated to the encoder's own naming.
    let preset = match (is_nvenc, cfg.preset.as_str()) {
        (true, "performance") => Some(("preset2", "p1")),
        (true, "balanced") => Some(("preset2", "p4")),
        (true, "quality") => Some(("preset2", "p6")),
        (true, "max") => Some(("preset2", "p7")),
        (false, "performance") => Some(("preset", "superfast")),
        (false, "balanced") => Some(("preset", "veryfast")),
        (false, "quality") => Some(("preset", "medium")),
        (false, "max") => Some(("preset", "slower")),
        _ => None,
    };
    if let Some((k, v)) = preset {
        obs::obs_data_set_string(settings, cstr(k).as_ptr(), cstr(v).as_ptr());
    }
    // H.264 profile + B-frames (#29). Both keys are honored by NVENC/x264/QSV/AMF;
    // an empty profile / negative bframes leaves the encoder default.
    if !cfg.profile.is_empty() {
        obs::obs_data_set_string(settings, cstr("profile").as_ptr(), cstr(&cfg.profile).as_ptr());
    }
    if cfg.bframes >= 0 {
        obs::obs_data_set_int(settings, cstr("bf").as_ptr(), cfg.bframes);
    }

    let enc = obs::obs_video_encoder_create(
        cstr(id).as_ptr(),
        cstr("framdrop_venc").as_ptr(),
        settings,
        std::ptr::null_mut(),
    );
    obs::obs_data_release(settings);
    if !enc.is_null() {
        obs::obs_encoder_set_video(enc, obs::obs_get_video());
    }
    enc
}

/// Build a custom-RTMP `rtmp_output` + its `rtmp_custom` service for one stream
/// destination (#30). `idx` keeps each output/service name unique across the
/// simultaneous destinations. The output has no encoders/service attached yet —
/// the caller wires the shared encoders + this service before starting.
unsafe fn make_rtmp_output_service(
    idx: usize,
    dest: &StreamDest,
) -> (*mut obs::obs_output_t, *mut obs::obs_service_t) {
    let ssettings = obs::obs_data_create();
    obs::obs_data_set_string(ssettings, cstr("server").as_ptr(), cstr(&dest.server).as_ptr());
    obs::obs_data_set_string(ssettings, cstr("key").as_ptr(), cstr(&dest.key).as_ptr());
    let service = obs::obs_service_create(
        cstr("rtmp_custom").as_ptr(),
        cstr(&format!("framdrop_service_{idx}")).as_ptr(),
        ssettings,
        std::ptr::null_mut(),
    );
    obs::obs_data_release(ssettings);
    let output = obs::obs_output_create(
        cstr("rtmp_output").as_ptr(),
        cstr(&format!("framdrop_stream_{idx}")).as_ptr(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    );
    (output, service)
}

/// Number of output finalizers still running on background threads. Lets the
/// engine wait (bounded) for recordings to flush before `obs_shutdown`.
static PENDING_FINALIZERS: AtomicU32 = AtomicU32::new(0);

/// A bundle of raw OBS handles handed to a finalizer thread. The handles are
/// only touched by that one thread (stop → wait → release), so it is safe to
/// send across the thread boundary.
struct OutputFinalize {
    output: *mut obs::obs_output_t,
    encoders: Vec<*mut obs::obs_encoder_t>,
    service: *mut obs::obs_service_t,
}
unsafe impl Send for OutputFinalize {}

impl OutputFinalize {
    /// Gracefully stop, then release, the output and its encoders/service.
    fn run(self) {
        unsafe {
            if !self.output.is_null() {
                obs::obs_output_stop(self.output);
                let mut waited = 0;
                while obs::obs_output_active(self.output) && waited < 4000 {
                    thread::sleep(Duration::from_millis(50));
                    waited += 50;
                }
                if obs::obs_output_active(self.output) {
                    // Graceful stop stalled — force it so release is safe.
                    obs::obs_output_force_stop(self.output);
                    let mut w2 = 0;
                    while obs::obs_output_active(self.output) && w2 < 1000 {
                        thread::sleep(Duration::from_millis(50));
                        w2 += 50;
                    }
                }
                obs::obs_output_release(self.output);
            }
            for &e in &self.encoders {
                if !e.is_null() {
                    obs::obs_encoder_release(e);
                }
            }
            if !self.service.is_null() {
                obs::obs_service_release(self.service);
            }
        }
    }
}

/// Stop and release an output WITHOUT blocking the caller (UI) thread.
///
/// `obs_output_stop` is a graceful, asynchronous stop that lets the muxer flush
/// (so the file's moov atom is written). We wait for it off-thread; if it hasn't
/// gone inactive in time we force-stop so the release can never hang.
fn finalize_output(f: OutputFinalize) {
    PENDING_FINALIZERS.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        // `f` is used only as a whole here, so the closure captures the entire
        // `Send` bundle rather than its individual (non-Send) raw-pointer fields.
        f.run();
        PENDING_FINALIZERS.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Finalizer for a multistream session (#30): several outputs that SHARE one
/// video + audio encoder. All outputs are stopped and confirmed inactive first,
/// then released, and only THEN are the shared encoders released once (releasing
/// them while any output still feeds from them would be a use-after-free).
struct MultiOutputFinalize {
    outputs: Vec<*mut obs::obs_output_t>,
    services: Vec<*mut obs::obs_service_t>,
    encoders: Vec<*mut obs::obs_encoder_t>,
}
unsafe impl Send for MultiOutputFinalize {}

impl MultiOutputFinalize {
    fn run(self) {
        unsafe {
            for &o in &self.outputs {
                if !o.is_null() {
                    obs::obs_output_stop(o);
                }
            }
            for &o in &self.outputs {
                if o.is_null() {
                    continue;
                }
                let mut waited = 0;
                while obs::obs_output_active(o) && waited < 4000 {
                    thread::sleep(Duration::from_millis(50));
                    waited += 50;
                }
                if obs::obs_output_active(o) {
                    obs::obs_output_force_stop(o);
                    let mut w2 = 0;
                    while obs::obs_output_active(o) && w2 < 1000 {
                        thread::sleep(Duration::from_millis(50));
                        w2 += 50;
                    }
                }
            }
            for &o in &self.outputs {
                if !o.is_null() {
                    obs::obs_output_release(o);
                }
            }
            // Shared encoders: released exactly once, after every output is gone.
            for &e in &self.encoders {
                if !e.is_null() {
                    obs::obs_encoder_release(e);
                }
            }
            for &s in &self.services {
                if !s.is_null() {
                    obs::obs_service_release(s);
                }
            }
        }
    }
}

/// Stop + release a multistream session off the UI thread (mirrors
/// [`finalize_output`] but for several outputs sharing encoders).
fn finalize_multi(f: MultiOutputFinalize) {
    PENDING_FINALIZERS.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        f.run();
        PENDING_FINALIZERS.fetch_sub(1, Ordering::SeqCst);
    });
}

/// How many output finalizers are still flushing on background threads. Lets the
/// UI show a "Finalizing…" indicator until a stopped recording/stream is fully
/// written out (the muxer's moov atom / RTMP flush).
pub fn pending_finalizers() -> u32 {
    PENDING_FINALIZERS.load(Ordering::SeqCst)
}

/// Block (bounded) until in-flight output finalizers complete, so recorded files
/// are flushed before the engine tears down. Bounded so shutdown never hangs.
pub fn wait_for_finalizers() {
    let mut waited = 0;
    while PENDING_FINALIZERS.load(Ordering::SeqCst) > 0 && waited < 8000 {
        thread::sleep(Duration::from_millis(50));
        waited += 50;
    }
}

unsafe extern "C" fn count_source_cb(param: *mut c_void, _src: *mut obs::obs_source_t) -> bool {
    *(param as *mut u32) += 1;
    true // keep enumerating
}

/// Count sources still registered in libobs's source tables. A source is removed
/// from these tables the instant `obs_source_destroy` is *initiated* (refcount hit
/// zero), so this reaches zero once every deferred-destroy in a teardown chain has
/// been kicked off — the precondition for `obs_shutdown` to free cleanly.
unsafe fn live_source_count() -> u32 {
    let mut n: u32 = 0;
    obs::obs_enum_all_sources(Some(count_source_cb), &mut n as *mut u32 as *mut c_void);
    n
}

/// Block (bounded) until libobs reports no remaining sources, i.e. the deferred
/// destruction chain (transition → scene → items → child sources) has fully drained.
/// Polling beats a fixed sleep: it ends as soon as teardown is done, and the bound
/// guarantees shutdown never hangs even if a source somehow lingers.
unsafe fn wait_for_sources_drained(max: Duration) {
    let mut waited = Duration::ZERO;
    let step = Duration::from_millis(20);
    while live_source_count() > 0 && waited < max {
        thread::sleep(step);
        waited += step;
    }
}

/// A point-in-time health snapshot of a single output (stream or recording).
#[derive(Clone, Copy, Default)]
pub struct OutputStats {
    /// Total frames the encoder has handed to the output.
    pub total_frames: i32,
    /// Frames dropped due to network congestion (streaming) — a rising count
    /// here means the upstream can't keep up with the bitrate.
    pub dropped_frames: i32,
    /// Cumulative bytes sent/written; diff over time gives the live bitrate.
    pub total_bytes: u64,
    /// Time taken to connect to the RTMP server (ms); 0 for recordings.
    pub connect_time_ms: i32,
    /// Network congestion estimate 0..1 (streaming only).
    pub congestion: f32,
    /// Whether the underlying output is still active.
    pub active: bool,
    /// Whether the output is currently trying to reconnect after a drop (streaming).
    pub reconnecting: bool,
}

/// Read the current stats from a raw output handle.
fn output_stats(output: *mut obs::obs_output_t) -> OutputStats {
    if output.is_null() {
        return OutputStats::default();
    }
    unsafe {
        OutputStats {
            total_frames: obs::obs_output_get_total_frames(output),
            dropped_frames: obs::obs_output_get_frames_dropped(output),
            total_bytes: obs::obs_output_get_total_bytes(output),
            connect_time_ms: obs::obs_output_get_connect_time_ms(output),
            congestion: obs::obs_output_get_congestion(output),
            active: obs::obs_output_active(output),
            reconnecting: obs::obs_output_reconnecting(output),
        }
    }
}

/// Engine-wide render-pipeline stats (independent of any output): the composited
/// program FPS and how many frames the render thread has lagged (GPU can't keep up).
#[derive(Clone, Copy, Default)]
pub struct RenderStats {
    pub fps: f64,
    /// Average time the GPU takes to composite one frame (ns). Rising toward the
    /// frame budget (1/fps) means the render path is close to overloaded.
    pub avg_frame_time_ns: u64,
    pub total_frames: u32,
    /// Frames the render thread missed (GPU couldn't composite in time) — "render lag".
    pub lagged_frames: u32,
    /// Total frames submitted to the video output (denominator for encoding lag).
    pub encoded_frames: u32,
    /// Frames the video output had to skip because encoding fell behind — "encoding lag".
    pub skipped_frames: u32,
}

/// Process/system resource stats for the performance dock (#35).
#[derive(Clone, Copy, Default)]
pub struct SystemStats {
    /// This process's CPU usage as a percentage (can exceed 100 on multi-core).
    pub cpu_percent: f64,
    /// Resident set size of this process, in bytes.
    pub memory_bytes: u64,
    /// Free space on the recording volume, in bytes (0 if unknown).
    pub free_disk_bytes: u64,
}

/// An active (or finalizing) recording. Call [`Recorder::stop`] to finalize.
pub struct Recorder {
    output: *mut obs::obs_output_t,
    venc: *mut obs::obs_encoder_t,
    /// One AAC encoder per recording audio track (#31).
    aencs: Vec<*mut obs::obs_encoder_t>,
    encoder: String,
}

impl Recorder {
    /// The video encoder type id actually in use (e.g. "obs_nvenc_h264_tex").
    pub fn encoder(&self) -> &str {
        &self.encoder
    }

    /// Whether the output is still active.
    pub fn is_active(&self) -> bool {
        unsafe { obs::obs_output_active(self.output) }
    }

    /// Current health snapshot (frames written, bytes, etc.).
    pub fn stats(&self) -> OutputStats {
        output_stats(self.output)
    }

    /// Pause or resume recording (#31). Returns whether the call took effect (the
    /// ffmpeg muxer supports pausing; streaming outputs don't). The wall clock keeps
    /// running but no frames are written while paused.
    pub fn set_paused(&self, paused: bool) -> bool {
        unsafe {
            if !obs::obs_output_can_pause(self.output) {
                return false;
            }
            obs::obs_output_pause(self.output, paused)
        }
    }

    /// Whether the recording is currently paused.
    pub fn is_paused(&self) -> bool {
        unsafe { obs::obs_output_paused(self.output) }
    }

    /// Stop recording and finalize the file. Consuming `self` triggers `Drop`,
    /// which waits for the muxer to flush so the MP4 is playable.
    pub fn stop(self) {}
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.output.is_null() {
            return;
        }
        // Hand off to a background finalizer so the UI thread never blocks while
        // the muxer flushes (the source of the "can't stop / can't close" freeze).
        let mut encoders = vec![self.venc];
        encoders.extend(self.aencs.drain(..));
        finalize_output(OutputFinalize {
            output: self.output,
            encoders,
            service: std::ptr::null_mut(),
        });
        self.output = std::ptr::null_mut();
    }
}

/// One RTMP stream destination for multistreaming (#30): a friendly `name`, the
/// RTMP `server` URL, and the `key`.
#[derive(Clone)]
pub struct StreamDest {
    pub name: String,
    pub server: String,
    pub key: String,
}

/// An active live stream to one or more destinations (#30). `stop` (or drop) ends
/// all of them and finalizes the shared encoders off-thread.
pub struct MultiStreamer {
    outputs: Vec<*mut obs::obs_output_t>,
    services: Vec<*mut obs::obs_service_t>,
    venc: *mut obs::obs_encoder_t,
    aenc: *mut obs::obs_encoder_t,
    encoder: String,
    names: Vec<String>,
    ok: Vec<bool>,
}

impl MultiStreamer {
    /// The video encoder type id in use (e.g. "obs_nvenc_h264_tex").
    pub fn encoder(&self) -> &str {
        &self.encoder
    }

    /// Per-destination display names (same order as [`MultiStreamer::stats`]).
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Whether destination `i` started successfully.
    pub fn started(&self, i: usize) -> bool {
        self.ok.get(i).copied().unwrap_or(false)
    }

    /// Whether the primary destination (and thus the session) is still active.
    pub fn is_active(&self) -> bool {
        self.outputs.first().map(|&o| unsafe { obs::obs_output_active(o) }).unwrap_or(false)
    }

    /// Health snapshot of the primary destination (for the title-bar readouts).
    pub fn stats(&self) -> OutputStats {
        self.outputs.first().map(|&o| output_stats(o)).unwrap_or_default()
    }

    /// Per-destination health snapshots (same order as [`MultiStreamer::names`]).
    pub fn all_stats(&self) -> Vec<OutputStats> {
        self.outputs.iter().map(|&o| output_stats(o)).collect()
    }

    /// Stop every destination (consuming `self` triggers `Drop`).
    pub fn stop(self) {}
}

impl Drop for MultiStreamer {
    fn drop(&mut self) {
        if self.outputs.is_empty() {
            return;
        }
        finalize_multi(MultiOutputFinalize {
            outputs: std::mem::take(&mut self.outputs),
            services: std::mem::take(&mut self.services),
            encoders: vec![self.venc, self.aenc],
        });
        self.venc = std::ptr::null_mut();
        self.aenc = std::ptr::null_mut();
    }
}

/// A running replay buffer (keeps the last N seconds of program output in
/// memory). [`save`] writes the buffered clip to disk; drop finalizes the output.
pub struct ReplayBuffer {
    output: *mut obs::obs_output_t,
    venc: *mut obs::obs_encoder_t,
    aenc: *mut obs::obs_encoder_t,
}

impl ReplayBuffer {
    /// Whether the buffer output is still active.
    pub fn is_active(&self) -> bool {
        unsafe { obs::obs_output_active(self.output) }
    }

    /// Write the currently buffered last-N-seconds to a file (async; the muxer
    /// flushes on the output's own thread). Returns false if the proc is missing.
    pub fn save(&self) -> bool {
        unsafe {
            let ph = obs::obs_output_get_proc_handler(self.output);
            if ph.is_null() {
                return false;
            }
            // `save` takes no input params; a zeroed calldata holds no heap
            // allocation, so there's nothing to free afterward (calldata_free is
            // a static-inline header fn and isn't exported anyway).
            let mut cd = obs::calldata_t::default();
            obs::proc_handler_call(ph, cstr("save").as_ptr(), &mut cd)
        }
    }

    /// Stop the replay buffer (consuming `self` triggers `Drop`).
    pub fn stop(self) {}
}

impl Drop for ReplayBuffer {
    fn drop(&mut self) {
        if self.output.is_null() {
            return;
        }
        finalize_output(OutputFinalize {
            output: self.output,
            encoders: vec![self.venc, self.aenc],
            service: std::ptr::null_mut(),
        });
        self.output = std::ptr::null_mut();
    }
}

/// A live audio level meter for a source. `level()` returns a normalized 0..1
/// value (from peak dB), updated by libobs on the audio thread.
pub struct Volmeter {
    vm: *mut obs::obs_volmeter_t,
    level: Arc<AtomicU32>,
}

unsafe extern "C" fn volmeter_cb(
    param: *mut c_void,
    _magnitude: *const f32,
    peak: *const f32,
    _input_peak: *const f32,
) {
    let level = &*(param as *const AtomicU32);
    if peak.is_null() {
        return;
    }
    // Peak is per-channel dB (~-60..0). Take the loudest of the first two.
    let db = (*peak).max(*peak.add(1));
    let norm = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    level.store(norm.to_bits(), Ordering::Relaxed);
}

impl Volmeter {
    pub fn new(source: &Source) -> Volmeter {
        let level = Arc::new(AtomicU32::new(0));
        unsafe {
            let vm = obs::obs_volmeter_create(obs::obs_fader_type_OBS_FADER_LOG);
            obs::obs_volmeter_attach_source(vm, source.0);
            obs::obs_volmeter_add_callback(vm, Some(volmeter_cb), Arc::as_ptr(&level) as *mut c_void);
            Volmeter { vm, level }
        }
    }

    /// Latest normalized peak level (0..1).
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
}

impl Drop for Volmeter {
    fn drop(&mut self) {
        unsafe {
            obs::obs_volmeter_remove_callback(self.vm, Some(volmeter_cb), Arc::as_ptr(&self.level) as *mut c_void);
            obs::obs_volmeter_destroy(self.vm);
        }
    }
}

/// Shared between the UI/input thread and the obs_display draw callback.
#[derive(Default)]
pub struct PreviewState {
    pub canvas_w: f32,
    pub canvas_h: f32,
    /// Selected source box in canvas coords (x, y, w, h); drawn as the overlay.
    pub sel_box: Option<(f32, f32, f32, f32)>,
    /// Raw obs_sceneitem pointer of the selected source (0 = none).
    pub sel_item: usize,
    pub locked: bool,
    /// Letterboxed viewport rect in device px (vx, vy, vw, vh); set by the draw
    /// callback so the input handler can map mouse → canvas coords.
    pub view: (f32, f32, f32, f32),
    /// Raw `obs_source_t*` to render instead of the program (0 = the live program
    /// via `obs_render_main_texture`). Used for the studio-mode PREVIEW pane, which
    /// renders the queued (not-yet-live) scene directly.
    pub render_source: usize,
    /// During an interactive crop drag (#18): the full *uncropped* source rect in
    /// canvas coords (x, y, w, h). Drawn as a dim outline so the user sees the
    /// region being trimmed away. None when not cropping.
    pub crop_outline: Option<(f32, f32, f32, f32)>,
    /// Interact pop-out (#20): when nonzero, render only this `obs_source_t*`
    /// full-bleed at native resolution (used by the separate Interact window).
    pub single_source: usize,
}

/// A GPU preview rendered by libobs directly into a native window (like OBS's
/// own preview). No CPU readback, so the displayed scene is always in sync with
/// the live scene — eliminating the transform/source drift of the frame-tap path.
/// It also draws the selection box + resize handle GPU-side.
pub struct Preview {
    display: *mut obs::obs_display_t,
    state: Arc<Mutex<PreviewState>>,
}

const COL_EMERALD: u32 = 0xFF81B910; // ABGR
const COL_WHITE: u32 = 0xFFFFFFFF;
const COL_CROP_DIM: u32 = 0x80B0B0B0; // ABGR, semi-transparent grey (crop extent outline)

unsafe fn draw_solid_rect(x: f32, y: f32, w: f32, h: f32) {
    obs::gs_matrix_push();
    obs::gs_matrix_translate3f(x, y, 0.0);
    obs::gs_matrix_scale3f(w, h, 1.0);
    obs::gs_draw_sprite(std::ptr::null_mut(), 0, 1, 1);
    obs::gs_matrix_pop();
}

unsafe extern "C" fn preview_draw(param: *mut c_void, cx: u32, cy: u32) {
    let state = &*(param as *const Mutex<PreviewState>);

    // Interact pop-out (#20): render just one source full-bleed at its native
    // resolution (no scene crop/transform, no selection overlay), letterboxed into
    // the window. `view` is published so the window's WndProc can map cursor→source.
    let single = state.lock().unwrap().single_source;
    if single != 0 {
        let src = single as *mut obs::obs_source_t;
        let sw = obs::obs_source_get_width(src).max(1) as f32;
        let sh = obs::obs_source_get_height(src).max(1) as f32;
        let scale = (cx as f32 / sw).min(cy as f32 / sh);
        let vw = sw * scale;
        let vh = sh * scale;
        let vx = (cx as f32 - vw) / 2.0;
        let vy = (cy as f32 - vh) / 2.0;
        {
            let mut s = state.lock().unwrap();
            s.canvas_w = sw; s.canvas_h = sh; s.view = (vx, vy, vw, vh);
        }
        obs::gs_viewport_push();
        obs::gs_projection_push();
        obs::gs_ortho(0.0, sw, 0.0, sh, -100.0, 100.0);
        obs::gs_set_viewport(vx as i32, vy as i32, vw as i32, vh as i32);
        obs::obs_source_video_render(src);
        obs::gs_projection_pop();
        obs::gs_viewport_pop();
        return;
    }

    let mut ovi = obs::obs_video_info::default();
    if !obs::obs_get_video_info(&mut ovi) {
        return;
    }
    let bw = ovi.base_width as f32;
    let bh = ovi.base_height as f32;
    if bw <= 0.0 || bh <= 0.0 {
        return;
    }
    let scale = (cx as f32 / bw).min(cy as f32 / bh);
    let vw = bw * scale;
    let vh = bh * scale;
    let vx = (cx as f32 - vw) / 2.0;
    let vy = (cy as f32 - vh) / 2.0;

    let (sel, render_source, crop_outline) = {
        let mut s = state.lock().unwrap();
        s.canvas_w = bw;
        s.canvas_h = bh;
        s.view = (vx, vy, vw, vh);
        (s.sel_box, s.render_source, s.crop_outline)
    };

    obs::gs_viewport_push();
    obs::gs_projection_push();
    obs::gs_ortho(0.0, bw, 0.0, bh, -100.0, 100.0);
    obs::gs_set_viewport(vx as i32, vy as i32, vw as i32, vh as i32);
    if render_source != 0 {
        // Studio PREVIEW pane: render the queued scene source directly.
        obs::obs_source_video_render(render_source as *mut obs::obs_source_t);
    } else {
        obs::obs_render_main_texture();
    }

    if let Some((bx, by, bw_, bh_)) = sel {
        let solid = obs::obs_get_base_effect(obs::obs_base_effect_OBS_EFFECT_SOLID);
        let color = obs::gs_effect_get_param_by_name(solid, cstr("color").as_ptr());
        let tech = cstr("Solid");
        let t = bw * 0.003; // outline thickness (canvas units)
        let hs = bw * 0.02; // resize-handle size

        // During a crop drag, outline the full uncropped source extent (dim) so the
        // trimmed-away border is visible around the live (cropped) box.
        if let Some((ox, oy, ow, oh)) = crop_outline {
            obs::gs_effect_set_color(color, COL_CROP_DIM);
            while obs::gs_effect_loop(solid, tech.as_ptr()) {
                draw_solid_rect(ox, oy, ow, t); // top
                draw_solid_rect(ox, oy + oh - t, ow, t); // bottom
                draw_solid_rect(ox, oy, t, oh); // left
                draw_solid_rect(ox + ow - t, oy, t, oh); // right
            }
        }

        obs::gs_effect_set_color(color, COL_EMERALD);
        while obs::gs_effect_loop(solid, tech.as_ptr()) {
            draw_solid_rect(bx, by, bw_, t); // top
            draw_solid_rect(bx, by + bh_ - t, bw_, t); // bottom
            draw_solid_rect(bx, by, t, bh_); // left
            draw_solid_rect(bx + bw_ - t, by, t, bh_); // right
        }
        // Grips: corners (resize / corner-crop) + edge midpoints (edge-crop with Alt).
        obs::gs_effect_set_color(color, COL_WHITE);
        while obs::gs_effect_loop(solid, tech.as_ptr()) {
            let cxs = [bx, bx + bw_ - hs];
            let cys = [by, by + bh_ - hs];
            for &cx in &cxs { for &cy in &cys { draw_solid_rect(cx, cy, hs, hs); } }
            // Edge midpoints.
            draw_solid_rect(bx + (bw_ - hs) / 2.0, by, hs, hs); // top
            draw_solid_rect(bx + (bw_ - hs) / 2.0, by + bh_ - hs, hs, hs); // bottom
            draw_solid_rect(bx, by + (bh_ - hs) / 2.0, hs, hs); // left
            draw_solid_rect(bx + bw_ - hs, by + (bh_ - hs) / 2.0, hs, hs); // right
        }
    }

    obs::gs_projection_pop();
    obs::gs_viewport_pop();
}

impl Preview {
    /// Create a preview rendering into the given native window handle (HWND).
    pub fn new(hwnd: *mut c_void, cx: u32, cy: u32) -> Preview {
        let state = Arc::new(Mutex::new(PreviewState::default()));
        let init = obs::gs_init_data {
            window: obs::gs_window { hwnd },
            cx,
            cy,
            num_backbuffers: 0,
            format: obs::gs_color_format_GS_BGRA,
            zsformat: obs::gs_zstencil_format_GS_ZS_NONE,
            adapter: 0,
        };
        unsafe {
            let display = obs::obs_display_create(&init, 0);
            let param = Arc::as_ptr(&state) as *mut c_void;
            obs::obs_display_add_draw_callback(display, Some(preview_draw), param);
            Preview { display, state }
        }
    }

    /// Shared state handle (selection box + viewport mapping) for the input layer.
    pub fn state(&self) -> Arc<Mutex<PreviewState>> {
        self.state.clone()
    }

    /// Resize the preview surface (call when the host window region changes).
    pub fn resize(&self, cx: u32, cy: u32) {
        unsafe { obs::obs_display_resize(self.display, cx, cy) };
    }

    /// Enable/disable rendering of this display. A disabled obs_display is skipped
    /// entirely by the render loop (zero GPU), unlike merely hiding its window —
    /// the draw callback (and `obs_render_main_texture`) keeps running for a hidden
    /// but enabled display. We disable whenever the pane isn't actually on screen
    /// (studio PREVIEW pane while studio mode is off; either pane under a modal), so
    /// the live preview doesn't burn GPU re-compositing into an invisible surface.
    pub fn set_enabled(&self, enabled: bool) {
        unsafe { obs::obs_display_set_enabled(self.display, enabled) };
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        unsafe {
            if !self.display.is_null() {
                let param = Arc::as_ptr(&self.state) as *mut c_void;
                obs::obs_display_remove_draw_callback(self.display, Some(preview_draw), param);
                obs::obs_display_destroy(self.display);
                self.display = std::ptr::null_mut();
            }
        }
    }
}

/// Apply a canvas-space box (STRETCH bounds) to a raw scene-item pointer. Used by
/// the native preview input handler (which only has the raw pointer).
pub fn apply_box_raw(item: usize, x: f32, y: f32, w: f32, h: f32) {
    if item == 0 {
        return;
    }
    let it = item as *mut obs::obs_sceneitem_t;
    let pos: [f32; 2] = [x, y];
    let bounds: [f32; 2] = [w.max(1.0), h.max(1.0)];
    unsafe {
        obs::obs_sceneitem_set_bounds_type(it, obs::obs_bounds_type_OBS_BOUNDS_STRETCH);
        obs::obs_sceneitem_set_bounds(it, bounds.as_ptr() as *const obs::vec2);
        obs::obs_sceneitem_set_pos(it, pos.as_ptr() as *const obs::vec2);
    }
}

/// Current crop (left, top, right, bottom) of a raw scene-item pointer.
pub fn sceneitem_crop_raw(item: usize) -> (i32, i32, i32, i32) {
    if item == 0 {
        return (0, 0, 0, 0);
    }
    let mut c = obs::obs_sceneitem_crop::default();
    unsafe { obs::obs_sceneitem_get_crop(item as *mut obs::obs_sceneitem_t, &mut c) };
    (c.left, c.top, c.right, c.bottom)
}

/// The source's own pixel size (width, height) behind a raw scene-item pointer.
pub fn sceneitem_source_size_raw(item: usize) -> (u32, u32) {
    if item == 0 {
        return (0, 0);
    }
    unsafe {
        let src = obs::obs_sceneitem_get_source(item as *mut obs::obs_sceneitem_t);
        if src.is_null() {
            return (0, 0);
        }
        (obs::obs_source_get_width(src), obs::obs_source_get_height(src))
    }
}

/// Apply a source-pixel crop plus the canvas-space bounds box in one shot. Used by
/// the interactive-crop drag (#18) in the preview WndProc, which only has the raw
/// pointer. Crop is trimmed *before* the STRETCH bounds, matching the crop modal.
pub fn apply_crop_box_raw(item: usize, cl: i32, ct: i32, cr: i32, cb: i32, x: f32, y: f32, w: f32, h: f32) {
    if item == 0 {
        return;
    }
    let it = item as *mut obs::obs_sceneitem_t;
    let crop = obs::obs_sceneitem_crop {
        left: cl.max(0), top: ct.max(0), right: cr.max(0), bottom: cb.max(0),
    };
    let pos: [f32; 2] = [x, y];
    let bounds: [f32; 2] = [w.max(1.0), h.max(1.0)];
    unsafe {
        obs::obs_sceneitem_set_crop(it, &crop);
        obs::obs_sceneitem_set_bounds_type(it, obs::obs_bounds_type_OBS_BOUNDS_STRETCH);
        obs::obs_sceneitem_set_bounds(it, bounds.as_ptr() as *const obs::vec2);
        obs::obs_sceneitem_set_pos(it, pos.as_ptr() as *const obs::vec2);
    }
}

// ---------------------------------------------------------------------------
// Source interaction forwarding (OBS's "Interact"): route mouse/keyboard events
// from the preview into an interactive source (e.g. the CEF browser). Coordinates
// are source-local pixels. Raw-pointer entry points so the preview WndProc can
// call them without holding a `Source`. `modifiers` is an obs_interaction_flags
// bitmask; `button` is an obs_mouse_button_type (0 left / 1 middle / 2 right).
// ---------------------------------------------------------------------------

/// Forward a mouse-move (or mouse-leave) into the source's interaction handler.
pub fn send_mouse_move_raw(source: usize, x: i32, y: i32, modifiers: u32, mouse_leave: bool) {
    if source == 0 {
        return;
    }
    let ev = obs::obs_mouse_event { modifiers, x, y };
    unsafe { obs::obs_source_send_mouse_move(source as *mut obs::obs_source_t, &ev, mouse_leave) };
}

/// Forward a mouse button press/release.
pub fn send_mouse_click_raw(source: usize, x: i32, y: i32, modifiers: u32, button: i32, mouse_up: bool, click_count: u32) {
    if source == 0 {
        return;
    }
    let ev = obs::obs_mouse_event { modifiers, x, y };
    unsafe { obs::obs_source_send_mouse_click(source as *mut obs::obs_source_t, &ev, button, mouse_up, click_count) };
}

/// Forward a mouse-wheel scroll (deltas in WHEEL_DELTA units, like Win32).
pub fn send_mouse_wheel_raw(source: usize, x: i32, y: i32, modifiers: u32, x_delta: i32, y_delta: i32) {
    if source == 0 {
        return;
    }
    let ev = obs::obs_mouse_event { modifiers, x, y };
    unsafe { obs::obs_source_send_mouse_wheel(source as *mut obs::obs_source_t, &ev, x_delta, y_delta) };
}

/// Set/clear keyboard focus on the source (so the browser shows a caret etc.).
pub fn send_focus_raw(source: usize, focus: bool) {
    if source == 0 {
        return;
    }
    unsafe { obs::obs_source_send_focus(source as *mut obs::obs_source_t, focus) };
}

/// Forward a key press/release. `text` is the typed character(s) for printable
/// keys (empty for control keys); `native_vkey`/`native_scancode` are the Win32
/// virtual-key and scancode.
pub fn send_key_raw(source: usize, modifiers: u32, native_vkey: u32, native_scancode: u32, text: &str, key_up: bool) {
    if source == 0 {
        return;
    }
    let ctext = std::ffi::CString::new(text).unwrap_or_default();
    let mut ev = obs::obs_key_event {
        modifiers,
        text: ctext.as_ptr() as *mut std::os::raw::c_char,
        native_modifiers: 0,
        native_scancode,
        native_vkey,
    };
    unsafe { obs::obs_source_send_key_click(source as *mut obs::obs_source_t, &mut ev, key_up) };
}

/// The most recent composited frame, RGBA8, written by the libobs video thread.
#[derive(Default)]
pub struct LatestFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Bumped on every new frame so consumers can detect updates.
    pub generation: u64,
}

struct TapState {
    shared: Arc<Mutex<LatestFrame>>,
    w: u32,
    h: u32,
    active: AtomicBool,
}

/// A registered raw-video callback. Removes itself on drop.
pub struct FrameTap {
    /// Shared latest frame; lock briefly to read.
    pub frame: Arc<Mutex<LatestFrame>>,
    state: *mut TapState,
}

unsafe extern "C" fn tap_cb(param: *mut c_void, frame: *mut obs::video_data) {
    let st = &*(param as *const TapState);
    if !st.active.load(Ordering::Acquire) {
        return;
    }
    let f = &*frame;
    let src = f.data[0];
    if src.is_null() {
        return;
    }
    // We request RGBA from libobs, so no per-pixel channel swap is needed — just
    // copy each row (honoring the source stride) straight into the reused buffer.
    let stride = f.linesize[0] as usize;
    let (w, h) = (st.w as usize, st.h as usize);
    let row_bytes = w * 4;

    let mut lf = st.shared.lock().unwrap();
    let need = row_bytes * h;
    if lf.rgba.len() != need {
        lf.rgba.resize(need, 0);
    }
    let dst = lf.rgba.as_mut_ptr();
    for y in 0..h {
        std::ptr::copy_nonoverlapping(src.add(y * stride), dst.add(y * row_bytes), row_bytes);
    }
    lf.width = st.w;
    lf.height = st.h;
    lf.generation = lf.generation.wrapping_add(1);
}

impl FrameTap {
    fn new(w: u32, h: u32) -> FrameTap {
        let shared = Arc::new(Mutex::new(LatestFrame::default()));
        let state = Box::into_raw(Box::new(TapState {
            shared: shared.clone(),
            w,
            h,
            active: AtomicBool::new(true),
        }));
        unsafe {
            let conv = obs::video_scale_info {
                format: obs::video_format_VIDEO_FORMAT_RGBA,
                width: w,
                height: h,
                range: obs::video_range_type_VIDEO_RANGE_DEFAULT,
                colorspace: obs::video_colorspace_VIDEO_CS_DEFAULT,
            };
            // frame_rate_divisor = 2 → ~30fps tap. Higher rates oversaturate the UI
            // thread (frame copy + texture upload + mutex contention with the video
            // thread), which actually makes dragging *stutter*. Cheaper frames at a
            // moderate rate feel smoother; see also the downscaled preview size.
            obs::obs_add_raw_video_callback2(&conv, 2, Some(tap_cb), state as *mut c_void);
        }
        FrameTap { frame: shared, state }
    }
}

impl Drop for FrameTap {
    fn drop(&mut self) {
        unsafe {
            (*self.state).active.store(false, Ordering::Release);
            obs::obs_remove_raw_video_callback(Some(tap_cb), self.state as *mut c_void);
            drop(Box::from_raw(self.state));
        }
    }
}
