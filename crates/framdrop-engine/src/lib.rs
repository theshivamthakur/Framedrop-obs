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
use std::sync::atomic::{AtomicBool, Ordering};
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

    /// Start recording the program output to an MP4 at `path`.
    ///
    /// Tries hardware NVENC first, then falls back to software x264 if NVENC
    /// can't start (no GPU support / driver). Audio is AAC; container is the
    /// ffmpeg muxer inferred from the file extension.
    pub fn start_recording(&self, path: &str, video_kbps: i64) -> Result<Recorder, String> {
        unsafe {
            let aenc = make_audio_encoder(160);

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
            for id in ["obs_nvenc_h264_tex", "obs_x264"] {
                let e = make_video_encoder(id, video_kbps);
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
    pub fn start_streaming(&self, server: &str, key: &str, video_kbps: i64) -> Result<Streamer, String> {
        unsafe {
            let aenc = make_audio_encoder(160);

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

            let mut used = "";
            let mut venc: *mut obs::obs_encoder_t = std::ptr::null_mut();
            let mut last_err = String::new();
            for id in ["obs_nvenc_h264_tex", "obs_x264"] {
                let e = make_video_encoder(id, video_kbps);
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

    /// Explicitly tear down (also runs on drop).
    pub fn shutdown(mut self) {
        self.do_shutdown();
    }

    /// Tear down the engine.
    ///
    /// KNOWN QUIRK: libobs 32 creates public sources on a "main canvas". Releasing
    /// our tracked refs here can leave the canvas teardown logging a non-fatal
    /// "Double destroy" at exit (exit code stays 0, all memory is freed). Proper
    /// fix is real source-lifecycle management via OBS destroy signals — deferred
    /// to a later milestone; not user-visible for the running preview.
    fn do_shutdown(&mut self) {
        if self.shut {
            return;
        }
        self.shut = true;
        unsafe {
            // 1. Detach from all output channels.
            for ch in 0..6u32 {
                obs::obs_set_output_source(ch, std::ptr::null_mut());
            }
            // 2. Let any in-flight composited frame on the video thread drop its
            //    channel reference before we release — otherwise the video thread
            //    re-refs a source we just released ("addref after release").
            thread::sleep(Duration::from_millis(100));
            // 3. Release our references in REVERSE creation order: child sources
            //    before the scene that contains them. Releasing the scene first
            //    defers item cleanup past shutdown (sources remain + double-destroy);
            //    releasing children first lets the scene tear down cleanly. (M0 lesson.)
            for &src in self.tracked.borrow().iter().rev() {
                obs::obs_source_release(src);
            }
            // 4. Let deferred source destruction drain, then shut down.
            thread::sleep(Duration::from_millis(200));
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

/// Build a video encoder of the given type id, bound to the main video output.
unsafe fn make_video_encoder(id: &str, kbps: i64) -> *mut obs::obs_encoder_t {
    let settings = obs::obs_data_create();
    obs::obs_data_set_int(settings, cstr("bitrate").as_ptr(), kbps);
    obs::obs_data_set_string(settings, cstr("rate_control").as_ptr(), cstr("CBR").as_ptr());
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

    /// Stop recording and finalize the file. Consuming `self` triggers `Drop`,
    /// which waits for the muxer to flush so the MP4 is playable.
    pub fn stop(self) {}
}

impl Drop for Recorder {
    fn drop(&mut self) {
        unsafe {
            if self.output.is_null() {
                return;
            }
            obs::obs_output_stop(self.output);
            // ffmpeg_muxer finalizes asynchronously; wait for it to go inactive so
            // the moov atom is written. Bounded so we never hang on shutdown.
            let mut waited = 0;
            while obs::obs_output_active(self.output) && waited < 5000 {
                thread::sleep(Duration::from_millis(50));
                waited += 50;
            }
            obs::obs_output_release(self.output);
            obs::obs_encoder_release(self.venc);
            obs::obs_encoder_release(self.aenc);
            self.output = std::ptr::null_mut();
        }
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

    /// Stop streaming (consuming `self` triggers `Drop`).
    pub fn stop(self) {}
}

impl Drop for Streamer {
    fn drop(&mut self) {
        unsafe {
            if self.output.is_null() {
                return;
            }
            obs::obs_output_stop(self.output);
            let mut waited = 0;
            while obs::obs_output_active(self.output) && waited < 5000 {
                thread::sleep(Duration::from_millis(50));
                waited += 50;
            }
            obs::obs_output_release(self.output);
            obs::obs_encoder_release(self.venc);
            obs::obs_encoder_release(self.aenc);
            obs::obs_service_release(self.service);
            self.output = std::ptr::null_mut();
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

    let sel = {
        let mut s = state.lock().unwrap();
        s.canvas_w = bw;
        s.canvas_h = bh;
        s.view = (vx, vy, vw, vh);
        s.sel_box
    };

    obs::gs_viewport_push();
    obs::gs_projection_push();
    obs::gs_ortho(0.0, bw, 0.0, bh, -100.0, 100.0);
    obs::gs_set_viewport(vx as i32, vy as i32, vw as i32, vh as i32);
    obs::obs_render_main_texture();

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
