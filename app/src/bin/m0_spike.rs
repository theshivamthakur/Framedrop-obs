//! M0 spike — prove that libobs initializes and runs from Rust.
//!
//! Exit criterion (ARCHITECTURE.md §11, M0): the OBS engine starts, brings up the
//! Direct3D 11 graphics pipeline, resets video + audio, loads its plugin modules,
//! creates a scene containing a single color source, sets it as output channel 0,
//! ticks the render loop briefly, and shuts down cleanly — all without crashing.
//!
//! Runtime requirement: `obs.dll` (and its dependency DLLs) must be on PATH.
//! libobs auto-discovers its plugins and data relative to `obs.dll` via
//! `add_default_module_paths()` (../../obs-plugins/64bit, ../../data/...), so as
//! long as obs.dll lives in the standard rundir `bin/64bit` layout we do NOT add
//! module/data paths ourselves — doing so double-registers and double-loads.
//! See scripts/run-m0.ps1.

use std::ffi::CString;
use std::thread;
use std::time::Duration;

use framdrop_obs_sys as obs;

fn cstr(s: &str) -> CString {
    CString::new(s).expect("string contained an interior NUL")
}

fn main() {
    unsafe { run() }
}

unsafe fn run() {
    // --- version banner -----------------------------------------------------
    let ver = std::ffi::CStr::from_ptr(obs::obs_get_version_string());
    println!("libobs version: {}", ver.to_string_lossy());

    // --- startup ------------------------------------------------------------
    let locale = cstr("en-US");
    let started = obs::obs_startup(locale.as_ptr(), std::ptr::null(), std::ptr::null_mut());
    assert!(started, "obs_startup() failed");
    println!("[ok] obs_startup");

    // --- video (Direct3D 11) ------------------------------------------------
    let gfx = cstr("libobs-d3d11");
    let mut ovi = obs::obs_video_info {
        graphics_module: gfx.as_ptr(),
        fps_num: 60,
        fps_den: 1,
        base_width: 1920,
        base_height: 1080,
        output_width: 1920,
        output_height: 1080,
        output_format: obs::video_format_VIDEO_FORMAT_NV12,
        adapter: 0,
        gpu_conversion: true,
        colorspace: obs::video_colorspace_VIDEO_CS_709,
        range: obs::video_range_type_VIDEO_RANGE_PARTIAL,
        scale_type: obs::obs_scale_type_OBS_SCALE_BICUBIC,
    };
    let rc = obs::obs_reset_video(&mut ovi);
    assert_eq!(rc, obs::OBS_VIDEO_SUCCESS as i32, "obs_reset_video failed: {rc}");
    println!("[ok] obs_reset_video (D3D11, 1920x1080@60)");

    // --- audio --------------------------------------------------------------
    let oai = obs::obs_audio_info {
        samples_per_sec: 48_000,
        speakers: obs::speaker_layout_SPEAKERS_STEREO,
    };
    assert!(obs::obs_reset_audio(&oai), "obs_reset_audio failed");
    println!("[ok] obs_reset_audio (48kHz stereo)");

    // --- plugin modules -----------------------------------------------------
    // Default module paths were registered by obs_startup; just load them.
    obs::obs_load_all_modules();
    obs::obs_post_load_modules();
    println!("[ok] modules loaded");

    // --- scene + color source ----------------------------------------------
    let scene_name = cstr("M0 Scene");
    let scene = obs::obs_scene_create(scene_name.as_ptr());
    assert!(!scene.is_null(), "obs_scene_create failed");

    let color_id = cstr("color_source"); // built-in test pattern source
    let src_name = cstr("Color");
    let color = obs::obs_source_create(
        color_id.as_ptr(),
        src_name.as_ptr(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    );
    assert!(!color.is_null(), "color source create failed (is image-source module loaded?)");

    let _item = obs::obs_scene_add(scene, color);
    let scene_source = obs::obs_scene_get_source(scene);
    obs::obs_set_output_source(0, scene_source);
    println!("[ok] scene with color source set as output channel 0");

    // --- let the render loop tick, then verify it's alive -------------------
    thread::sleep(Duration::from_millis(500));
    println!("[ok] render loop ran for 500ms without crashing");

    // --- teardown -----------------------------------------------------------
    // Detach from the render pipeline, then drop our references. libobs DEFERS
    // the actual source destruction to a graphics-thread tick, so we give it a
    // moment to drain before obs_shutdown(); otherwise shutdown races the
    // deferred destroy ("1 source remaining" + the addref-after-release error).
    obs::obs_set_output_source(0, std::ptr::null_mut());
    obs::obs_source_release(color);
    obs::obs_scene_release(scene);
    thread::sleep(Duration::from_millis(200));
    obs::obs_shutdown();

    let leaks = obs::bnum_allocs();
    println!("[ok] obs_shutdown — outstanding allocations: {leaks}");
    println!("\nM0 SPIKE PASSED ✅");
}
