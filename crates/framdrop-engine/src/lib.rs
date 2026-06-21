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

use std::cell::RefCell;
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

    /// Raw obs_source pointer (for routing onto a transition, etc.).
    pub fn as_raw(&self) -> usize {
        self.0 as usize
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
    /// 0 = float, 1 = int, 2 = bool, 3 = list
    pub kind: u8,
    pub value: f64, // float/int value; bool 0/1; list = selected index
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub options: Vec<String>,
    /// Unit suffix shown after the value (e.g. " dB", " ms"), if any.
    pub suffix: String,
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
        }
    }
}

impl EncoderConfig {
    /// Video encoder type ids to try, in preference order.
    fn encoder_ids(&self) -> &'static [&'static str] {
        match self.encoder.as_str() {
            "nvenc" => &["obs_nvenc_h264_tex"],
            "x264" => &["obs_x264"],
            _ => &["obs_nvenc_h264_tex", "obs_x264"],
        }
    }
}

/// The libobs engine. One instance at a time; tears down on drop.
pub struct Engine {
    tracked: RefCell<Vec<*mut obs::obs_source_t>>,
    shut: bool,
}

impl Engine {
    /// Start libobs, bring up D3D11 video + audio, and load plugin modules.
    pub fn new(cfg: &VideoConfig) -> Result<Engine, String> {
        unsafe {
            let locale = cstr("en-US");
            if !obs::obs_startup(locale.as_ptr(), std::ptr::null(), std::ptr::null_mut()) {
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
        Ok(Engine { tracked: RefCell::new(Vec::new()), shut: false })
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
    /// the source, enumerate its device-list property, pick the first real entry,
    /// and update the source with it.
    pub fn create_video_capture(&self, name: &str) -> Source {
        unsafe {
            let src = obs::obs_source_create(
                cstr("dshow_input").as_ptr(),
                cstr(name).as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );

            // Find the first device id from the source's "video_device_id" list.
            let mut chosen: Option<String> = None;
            let props = obs::obs_source_properties(src);
            if !props.is_null() {
                let prop = obs::obs_properties_get(props, cstr("video_device_id").as_ptr());
                if !prop.is_null() {
                    let count = obs::obs_property_list_item_count(prop);
                    for i in 0..count {
                        let v = obs::obs_property_list_item_string(prop, i);
                        if !v.is_null() {
                            let s = std::ffi::CStr::from_ptr(v).to_string_lossy().into_owned();
                            if !s.is_empty() {
                                chosen = Some(s);
                                break;
                            }
                        }
                    }
                }
                obs::obs_properties_destroy(props);
            }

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
    /// directly. Font/colour stay at libobs defaults.
    pub fn create_text_source(&self, name: &str, text: &str) -> Source {
        unsafe {
            let settings = obs::obs_data_create();
            obs::obs_data_set_string(settings, cstr("text").as_ptr(), cstr(text).as_ptr());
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
            RenderStats {
                fps: obs::obs_get_active_fps(),
                total_frames: obs::obs_get_total_frames(),
                lagged_frames: obs::obs_get_lagged_frames(),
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
    pub fn start_recording(&self, path: &str, cfg: &EncoderConfig) -> Result<Recorder, String> {
        unsafe {
            let aenc = make_audio_encoder(cfg.audio_kbps);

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
            obs::obs_output_set_audio_encoder(output, aenc, 0);

            // Try encoders in preference order; start succeeds with the first usable one.
            let mut used = "";
            let mut venc: *mut obs::obs_encoder_t = std::ptr::null_mut();
            let mut last_err = String::new();
            for &id in cfg.encoder_ids() {
                let e = make_video_encoder(id, cfg);
                if e.is_null() {
                    continue;
                }
                obs::obs_output_set_video_encoder(output, e);
                if obs::obs_output_start(output) {
                    used = id;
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
                return Err(format!("could not start recording: {last_err}"));
            }

            Ok(Recorder { output, venc, aenc, encoder: used })
        }
    }

    /// Start streaming the program output to an RTMP server.
    ///
    /// `server` is the RTMP ingest URL (e.g. "rtmp://a.rtmp.youtube.com/live2")
    /// and `key` is the stream key. Same encoder strategy as recording
    /// (NVENC → x264), AAC audio, via the `rtmp_output` + an `rtmp_custom` service.
    pub fn start_streaming(&self, server: &str, key: &str, cfg: &EncoderConfig) -> Result<Streamer, String> {
        unsafe {
            let aenc = make_audio_encoder(cfg.audio_kbps);

            // Custom RTMP service holding the server URL + stream key.
            let ssettings = obs::obs_data_create();
            obs::obs_data_set_string(ssettings, cstr("server").as_ptr(), cstr(server).as_ptr());
            obs::obs_data_set_string(ssettings, cstr("key").as_ptr(), cstr(key).as_ptr());
            let service = obs::obs_service_create(
                cstr("rtmp_custom").as_ptr(),
                cstr("framdrop_service").as_ptr(),
                ssettings,
                std::ptr::null_mut(),
            );
            obs::obs_data_release(ssettings);

            let output = obs::obs_output_create(
                cstr("rtmp_output").as_ptr(),
                cstr("framdrop_stream").as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            obs::obs_output_set_audio_encoder(output, aenc, 0);
            obs::obs_output_set_service(output, service);
            // Auto-reconnect on a dropped connection: 20 attempts, 2s apart.
            // libobs keeps the output "active" and flips `obs_output_reconnecting`
            // while it retries, so a brief network hiccup no longer kills the stream.
            obs::obs_output_set_reconnect_settings(output, 20, 2);

            let mut used = "";
            let mut venc: *mut obs::obs_encoder_t = std::ptr::null_mut();
            let mut last_err = String::new();
            for &id in cfg.encoder_ids() {
                let e = make_video_encoder(id, cfg);
                if e.is_null() {
                    continue;
                }
                obs::obs_output_set_video_encoder(output, e);
                if obs::obs_output_start(output) {
                    used = id;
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
                obs::obs_service_release(service);
                obs::obs_encoder_release(aenc);
                return Err(format!("could not start streaming: {last_err}"));
            }

            Ok(Streamer { output, venc, aenc, service, encoder: used })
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

    /// Route a transition onto an output channel (0 = program).
    pub fn set_output_transition(&self, channel: u32, t: &Transition) {
        unsafe { obs::obs_set_output_source(channel, t.0) };
    }

    /// Instantly set the transition's active scene (no animation) — used for the
    /// initial program scene and for "cut" switches.
    pub fn transition_to_scene(&self, t: &Transition, scene: &Scene) {
        unsafe { obs::obs_transition_set(t.0, scene.source) };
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
            let aenc = make_audio_encoder(cfg.audio_kbps);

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

            let mut used = "";
            let mut venc: *mut obs::obs_encoder_t = std::ptr::null_mut();
            let mut last_err = String::new();
            for &id in cfg.encoder_ids() {
                let e = make_video_encoder(id, cfg);
                if e.is_null() {
                    continue;
                }
                obs::obs_output_set_video_encoder(output, e);
                if obs::obs_output_start(output) {
                    used = id;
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
            obs::obs_shutdown();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.do_shutdown();
    }
}

/// Build an AAC audio encoder bound to the main audio output.
unsafe fn make_audio_encoder(kbps: i64) -> *mut obs::obs_encoder_t {
    let settings = obs::obs_data_create();
    obs::obs_data_set_int(settings, cstr("bitrate").as_ptr(), kbps);
    let aenc = obs::obs_audio_encoder_create(
        cstr("ffmpeg_aac").as_ptr(),
        cstr("framdrop_aac").as_ptr(),
        settings,
        0,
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
    pub total_frames: u32,
    pub lagged_frames: u32,
}

/// An active (or finalizing) recording. Call [`Recorder::stop`] to finalize.
pub struct Recorder {
    output: *mut obs::obs_output_t,
    venc: *mut obs::obs_encoder_t,
    aenc: *mut obs::obs_encoder_t,
    encoder: &'static str,
}

impl Recorder {
    /// The video encoder type id actually in use (e.g. "obs_nvenc_h264_tex").
    pub fn encoder(&self) -> &'static str {
        self.encoder
    }

    /// Whether the output is still active.
    pub fn is_active(&self) -> bool {
        unsafe { obs::obs_output_active(self.output) }
    }

    /// Current health snapshot (frames written, bytes, etc.).
    pub fn stats(&self) -> OutputStats {
        output_stats(self.output)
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
        finalize_output(OutputFinalize {
            output: self.output,
            encoders: vec![self.venc, self.aenc],
            service: std::ptr::null_mut(),
        });
        self.output = std::ptr::null_mut();
    }
}

/// An active live stream. Call [`Streamer::stop`] (or drop) to end it.
pub struct Streamer {
    output: *mut obs::obs_output_t,
    venc: *mut obs::obs_encoder_t,
    aenc: *mut obs::obs_encoder_t,
    service: *mut obs::obs_service_t,
    encoder: &'static str,
}

impl Streamer {
    /// The video encoder type id in use (e.g. "obs_nvenc_h264_tex").
    pub fn encoder(&self) -> &'static str {
        self.encoder
    }

    /// Whether the stream output is still active/connected.
    pub fn is_active(&self) -> bool {
        unsafe { obs::obs_output_active(self.output) }
    }

    /// Current health snapshot (dropped frames, bytes sent, congestion, …).
    pub fn stats(&self) -> OutputStats {
        output_stats(self.output)
    }

    /// Stop streaming (consuming `self` triggers `Drop`).
    pub fn stop(self) {}
}

impl Drop for Streamer {
    fn drop(&mut self) {
        if self.output.is_null() {
            return;
        }
        finalize_output(OutputFinalize {
            output: self.output,
            encoders: vec![self.venc, self.aenc],
            service: self.service,
        });
        self.output = std::ptr::null_mut();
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

unsafe fn draw_solid_rect(x: f32, y: f32, w: f32, h: f32) {
    obs::gs_matrix_push();
    obs::gs_matrix_translate3f(x, y, 0.0);
    obs::gs_matrix_scale3f(w, h, 1.0);
    obs::gs_draw_sprite(std::ptr::null_mut(), 0, 1, 1);
    obs::gs_matrix_pop();
}

unsafe extern "C" fn preview_draw(param: *mut c_void, cx: u32, cy: u32) {
    let state = &*(param as *const Mutex<PreviewState>);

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

    let (sel, render_source) = {
        let mut s = state.lock().unwrap();
        s.canvas_w = bw;
        s.canvas_h = bh;
        s.view = (vx, vy, vw, vh);
        (s.sel_box, s.render_source)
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

        obs::gs_effect_set_color(color, COL_EMERALD);
        while obs::gs_effect_loop(solid, tech.as_ptr()) {
            draw_solid_rect(bx, by, bw_, t); // top
            draw_solid_rect(bx, by + bh_ - t, bw_, t); // bottom
            draw_solid_rect(bx, by, t, bh_); // left
            draw_solid_rect(bx + bw_ - t, by, t, bh_); // right
        }
        obs::gs_effect_set_color(color, COL_WHITE);
        while obs::gs_effect_loop(solid, tech.as_ptr()) {
            draw_solid_rect(bx + bw_ - hs, by + bh_ - hs, hs, hs); // handle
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
