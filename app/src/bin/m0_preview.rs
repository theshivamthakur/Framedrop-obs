//! M0 preview — render an actual composited frame and save it as a PNG so we can
//! *see* what the OBS engine produces.
//!
//! Builds a scene with a background color source plus two smaller, positioned
//! color sources (to demonstrate the compositor layering + transforms), taps the
//! composited output via obs_add_raw_video_callback (requesting BGRA), grabs one
//! frame, converts to RGBA, and writes it to the path given as argv[1].
//!
//! Run via scripts/run-preview.ps1 (needs obs.dll + dep DLLs on PATH, CWD=bin/64bit).

use std::ffi::CString;
use std::fs::File;
use std::io::BufWriter;
use std::os::raw::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use framdrop_obs_sys as obs;

const W: u32 = 1280;
const H: u32 = 720;

fn cstr(s: &str) -> CString {
    CString::new(s).unwrap()
}

/// Shared state between main and the libobs video thread.
struct Capture {
    done: AtomicBool,
    pixels: Mutex<Vec<u8>>, // RGBA8, W*H*4
}

/// libobs raw-video callback. Runs on the video thread; copies one BGRA frame,
/// converts to RGBA, and signals completion.
unsafe extern "C" fn on_frame(param: *mut c_void, frame: *mut obs::video_data) {
    let cap = &*(param as *const Capture);
    if cap.done.load(Ordering::Acquire) {
        return;
    }
    let f = &*frame;
    let src = f.data[0];
    if src.is_null() {
        return;
    }
    let stride = f.linesize[0] as usize;
    let mut out = vec![0u8; (W * H * 4) as usize];
    for y in 0..H as usize {
        let row = src.add(y * stride);
        for x in 0..W as usize {
            let p = row.add(x * 4);
            let b = *p;
            let g = *p.add(1);
            let r = *p.add(2);
            let a = *p.add(3);
            let o = (y * W as usize + x) * 4;
            out[o] = r;
            out[o + 1] = g;
            out[o + 2] = b;
            out[o + 3] = a;
        }
    }
    *cap.pixels.lock().unwrap() = out;
    cap.done.store(true, Ordering::Release);
}

/// Create a `color_source` of the given ABGR color (0xAABBGGRR) and size.
unsafe fn make_color(name: &str, color: i64, w: i64, h: i64) -> *mut obs::obs_source_t {
    let settings = obs::obs_data_create();
    let k_color = cstr("color");
    let k_w = cstr("width");
    let k_h = cstr("height");
    obs::obs_data_set_int(settings, k_color.as_ptr(), color);
    obs::obs_data_set_int(settings, k_w.as_ptr(), w);
    obs::obs_data_set_int(settings, k_h.as_ptr(), h);

    let id = cstr("color_source");
    let nm = cstr(name);
    let src = obs::obs_source_create(id.as_ptr(), nm.as_ptr(), settings, std::ptr::null_mut());
    obs::obs_data_release(settings);
    src
}

/// Position a scene item (vec2 is opaque in bindgen but is just two f32s).
unsafe fn set_pos(item: *mut obs::obs_sceneitem_t, x: f32, y: f32) {
    let pos: [f32; 2] = [x, y];
    obs::obs_sceneitem_set_pos(item, pos.as_ptr() as *const obs::vec2);
}

fn main() {
    let out_path = std::env::args().nth(1).unwrap_or_else(|| "preview.png".to_string());
    unsafe { run(&out_path) }
}

unsafe fn run(out_path: &str) {
    let locale = cstr("en-US");
    assert!(
        obs::obs_startup(locale.as_ptr(), std::ptr::null(), std::ptr::null_mut()),
        "obs_startup failed"
    );

    let gfx = cstr("libobs-d3d11");
    let mut ovi = obs::obs_video_info {
        graphics_module: gfx.as_ptr(),
        fps_num: 60,
        fps_den: 1,
        base_width: W,
        base_height: H,
        output_width: W,
        output_height: H,
        output_format: obs::video_format_VIDEO_FORMAT_NV12,
        adapter: 0,
        gpu_conversion: true,
        colorspace: obs::video_colorspace_VIDEO_CS_709,
        range: obs::video_range_type_VIDEO_RANGE_PARTIAL,
        scale_type: obs::obs_scale_type_OBS_SCALE_BICUBIC,
    };
    assert_eq!(obs::obs_reset_video(&mut ovi), obs::OBS_VIDEO_SUCCESS as i32);

    let oai = obs::obs_audio_info {
        samples_per_sec: 48_000,
        speakers: obs::speaker_layout_SPEAKERS_STEREO,
    };
    assert!(obs::obs_reset_audio(&oai));
    obs::obs_load_all_modules();
    obs::obs_post_load_modules();

    // --- compose a scene: background + two layered, positioned boxes ----------
    // color ints are 0xAABBGGRR (ABGR).
    let scene = obs::obs_scene_create(cstr("Preview").as_ptr());
    let bg = make_color("BG", 0xFF402D1Fu32 as i64, W as i64, H as i64); // deep blue
    let orange = make_color("Orange", 0xFF1E90FFu32 as i64, 520, 300); // warm orange
    let green = make_color("Green", 0xFF59C95Au32 as i64, 360, 360); // green

    obs::obs_scene_add(scene, bg);
    let item_o = obs::obs_scene_add(scene, orange);
    let item_g = obs::obs_scene_add(scene, green);
    set_pos(item_o, 120.0, 110.0);
    set_pos(item_g, 700.0, 280.0);

    obs::obs_set_output_source(0, obs::obs_scene_get_source(scene));

    // --- tap one composited frame --------------------------------------------
    let cap = Box::new(Capture {
        done: AtomicBool::new(false),
        pixels: Mutex::new(Vec::new()),
    });
    let cap_ptr = &*cap as *const Capture as *mut c_void;

    let conv = obs::video_scale_info {
        format: obs::video_format_VIDEO_FORMAT_BGRA,
        width: W,
        height: H,
        range: obs::video_range_type_VIDEO_RANGE_DEFAULT,
        colorspace: obs::video_colorspace_VIDEO_CS_DEFAULT,
    };
    obs::obs_add_raw_video_callback(&conv, Some(on_frame), cap_ptr);

    let start = Instant::now();
    while !cap.done.load(Ordering::Acquire) {
        if start.elapsed() > Duration::from_secs(5) {
            panic!("timed out waiting for a composited frame");
        }
        thread::sleep(Duration::from_millis(20));
    }
    obs::obs_remove_raw_video_callback(Some(on_frame), cap_ptr);
    println!("[ok] captured one composited frame ({W}x{H})");

    // --- teardown (drain deferred destroys before shutdown) -------------------
    obs::obs_set_output_source(0, std::ptr::null_mut());
    obs::obs_source_release(green);
    obs::obs_source_release(orange);
    obs::obs_source_release(bg);
    obs::obs_scene_release(scene);
    thread::sleep(Duration::from_millis(200));
    obs::obs_shutdown();

    // --- write PNG ------------------------------------------------------------
    let pixels = cap.pixels.lock().unwrap();
    let file = File::create(out_path).expect("create png");
    let mut enc = png::Encoder::new(BufWriter::new(file), W, H);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(&pixels)
        .unwrap();
    println!("[ok] wrote {out_path}");
    println!("\nM0 PREVIEW DONE ✅");
}
