//! M1 — live preview in a real Slint window.
//!
//! Stands up the libobs engine (via framdrop-engine), composes a scene with a
//! background plus two color boxes, routes it to program output, and taps the
//! composited video. A Slint window shows the live feed; a UI timer pulls the
//! latest RGBA frame into a Slint `Image` and animates one source so the preview
//! is visibly *live* (not a still).
//!
//! Preview path: CPU readback (ARCHITECTURE.md §7 fallback). Zero-copy D3D11->GPU
//! interop is a later optimization.
//!
//! Run via scripts/run-m1.ps1 (needs obs.dll + dep DLLs on PATH, CWD=bin/64bit).

use std::fs::File;
use std::io::BufWriter;
use std::time::Duration;

use framdrop_engine::{Engine, VideoConfig};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};

const W: u32 = 1280;
const H: u32 = 720;

slint::slint! {
    export component MainWindow inherits Window {
        in property <image> frame;
        title: "FramDrop — Live Preview (M1)";
        preferred-width: 1280px;
        preferred-height: 720px;
        background: #14202c;

        VerticalLayout {
            Image {
                source: root.frame;
                image-fit: contain;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // --- engine + scene ------------------------------------------------------
    let engine = Engine::new(&VideoConfig { width: W, height: H, fps: 60 })
        .map_err(|e| format!("engine init: {e}"))?;

    let scene = engine.create_scene("Preview");
    let bg = engine.create_color_source("BG", 0xFF402D1F, W, H); // deep blue
    let orange = engine.create_color_source("Orange", 0xFF1E90FF, 520, 300); // warm orange
    let green = engine.create_color_source("Green", 0xFF59C95A, 320, 320); // green

    engine.scene_add(&scene, &bg);
    let item_orange = engine.scene_add(&scene, &orange);
    let item_green = engine.scene_add(&scene, &green);
    item_orange.set_pos(120.0, 110.0);
    item_green.set_pos(700.0, 280.0);

    engine.set_output_scene(0, &scene);

    let tap = engine.add_frame_tap(W, H);

    // Optional headless-ish verification: `--snapshot <path>` opens the real
    // window, lets it render briefly, writes the live frame to PNG, then quits.
    let snapshot = std::env::args()
        .position(|a| a == "--snapshot")
        .and_then(|i| std::env::args().nth(i + 1));

    // --- UI ------------------------------------------------------------------
    let ui = MainWindow::new()?;
    let ui_weak = ui.as_weak();
    let frame = tap.frame.clone();

    let timer = Timer::default();
    let mut last_gen = 0u64;
    let mut t = 0.0f32;
    timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
        // Animate the green box on a Lissajous path so "live" is unmistakable.
        t += 0.033;
        let x = 540.0 + 360.0 * (t * 1.1).sin();
        let y = 200.0 + 150.0 * (t * 0.8).cos();
        item_green.set_pos(x, y);

        // Pull the latest composited frame into the Slint image.
        let lf = frame.lock().unwrap();
        if lf.generation != last_gen && lf.width > 0 {
            last_gen = lf.generation;
            let buf =
                SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&lf.rgba, lf.width, lf.height);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_frame(Image::from_rgba8(buf));
            }
        }
    });

    // Snapshot/quit timer (only when --snapshot given).
    let snap_timer = Timer::default();
    if let Some(path) = snapshot {
        let frame = tap.frame.clone();
        snap_timer.start(TimerMode::SingleShot, Duration::from_millis(2000), move || {
            let lf = frame.lock().unwrap();
            if lf.width > 0 {
                let file = File::create(&path).expect("create png");
                let mut enc = png::Encoder::new(BufWriter::new(file), lf.width, lf.height);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&lf.rgba).unwrap();
                println!("[ok] snapshot written: {path}");
            }
            slint::quit_event_loop().unwrap();
        });
    }

    ui.run()?;

    // --- teardown: stop timers, remove tap, then shut the engine down ---------
    drop(snap_timer);
    drop(timer);
    drop(tap);
    engine.shutdown();
    Ok(())
}
