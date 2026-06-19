//! M3 — local recording (full encode path).
//!
//! Everything from M2 (scene/source control + live preview) plus a Record button
//! that encodes the program output to an MP4 via NVENC (x264 fallback) + AAC,
//! muxed by ffmpeg_muxer.
//!
//! Headless verification: `m3 --record <path.mp4> [seconds]` records without the
//! UI, then exits (used to confirm the encode path produces a playable file).
//!
//! Run via scripts/run-m3.ps1.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use framdrop_engine::{Engine, FrameTap, Recorder, Scene, SceneItem, Source, VideoConfig};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};

const W: u32 = 1280;
const H: u32 = 720;
const VIDEO_KBPS: i64 = 8000;

slint::slint! {
    import { Button, CheckBox, VerticalBox, HorizontalBox } from "std-widgets.slint";

    struct SceneRow { name: string, active: bool }
    struct SourceRow { name: string, visible: bool }

    export component MainWindow inherits Window {
        in property <image> frame;
        in property <[SceneRow]> scenes;
        in property <[SourceRow]> sources;
        in property <string> status;
        in property <bool> recording;
        in property <string> rec-info;

        callback switch-scene(int);
        callback add-scene();
        callback add-display();
        callback add-color();
        callback toggle-source(int);
        callback remove-source(int);
        callback toggle-record();

        title: "FramDrop — M3 (recording)";
        preferred-width: 1500px;
        preferred-height: 820px;
        background: #11181f;

        HorizontalBox {
            padding: 10px;
            spacing: 12px;

            Rectangle {
                width: 340px;
                VerticalBox {
                    spacing: 6px;

                    Text { text: "SCENES"; font-size: 13px; font-weight: 700; color: #7fa6c4; }
                    for s[i] in root.scenes : Rectangle {
                        height: 34px;
                        border-radius: 6px;
                        background: s.active ? #2a6fb0 : #1b2730;
                        TouchArea { clicked => { root.switch-scene(i); } }
                        HorizontalBox {
                            padding-left: 10px;
                            Text { text: s.name; color: white; vertical-alignment: center; }
                        }
                    }
                    Button { text: "+ Scene"; clicked => { root.add-scene(); } }

                    Rectangle { height: 8px; }
                    Text { text: "SOURCES (active scene)"; font-size: 13px; font-weight: 700; color: #7fa6c4; }
                    for src[i] in root.sources : Rectangle {
                        height: 34px;
                        border-radius: 6px;
                        background: #1b2730;
                        HorizontalBox {
                            padding-left: 8px;
                            padding-right: 8px;
                            spacing: 8px;
                            CheckBox { checked: src.visible; toggled => { root.toggle-source(i); } }
                            Text {
                                text: src.name; color: white; vertical-alignment: center;
                                horizontal-stretch: 1; overflow: elide;
                            }
                            Button { text: "remove"; clicked => { root.remove-source(i); } }
                        }
                    }
                    HorizontalBox {
                        Button { text: "+ Display"; clicked => { root.add-display(); } }
                        Button { text: "+ Color"; clicked => { root.add-color(); } }
                    }

                    Rectangle { vertical-stretch: 1; }

                    Rectangle {
                        height: 44px;
                        border-radius: 6px;
                        background: root.recording ? #7a2020 : #1f8a4c;
                        TouchArea { clicked => { root.toggle-record(); } }
                        Text {
                            text: root.recording ? "■  Stop Recording" : "●  Record";
                            color: white; font-size: 15px; font-weight: 700;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                    }
                    Text { text: root.rec-info; color: #6f8aa0; wrap: word-wrap; font-size: 11px; }
                    Text { text: root.status; color: #506578; wrap: word-wrap; font-size: 10px; }
                }
            }

            Rectangle {
                horizontal-stretch: 1;
                background: black;
                border-radius: 6px;
                clip: true;
                Image {
                    source: root.frame;
                    image-fit: contain;
                    width: parent.width;
                    height: parent.height;
                }
            }
        }
    }
}

struct ItemModel { name: String, item: SceneItem, _source: Source }
struct SceneModel { name: String, scene: Scene, items: Vec<ItemModel> }

/// Field order matters for Drop: `tap` then `recording` are torn down before
/// `engine` (remove the frame callback and finalize the MP4 before obs_shutdown).
struct App {
    tap: Option<FrameTap>,
    recording: Option<Recorder>,
    rec_info: String,
    scenes: Vec<SceneModel>,
    active: usize,
    scene_n: u32,
    color_n: u32,
    engine: Engine,
}

const PALETTE: [u32; 5] = [0xFF1E90FF, 0xFF59C95A, 0xFFD060E0, 0xFF40D0E0, 0xFF4060F0];

fn timestamp() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn refresh(ui: &MainWindow, scenes_m: &VecModel<SceneRow>, sources_m: &VecModel<SourceRow>, app: &App) {
    let scene_rows: Vec<SceneRow> = app.scenes.iter().enumerate().map(|(i, s)| SceneRow {
        name: SharedString::from(s.name.as_str()),
        active: i == app.active,
    }).collect();
    scenes_m.set_vec(scene_rows);

    let src_rows: Vec<SourceRow> = app.scenes[app.active].items.iter().map(|it| SourceRow {
        name: SharedString::from(it.name.as_str()),
        visible: it.item.is_visible(),
    }).collect();
    sources_m.set_vec(src_rows);

    ui.set_recording(app.recording.is_some());
    ui.set_rec_info(SharedString::from(app.rec_info.as_str()));
    ui.set_status(SharedString::from(format!(
        "{} scene(s) · active: {} · {} source(s)",
        app.scenes.len(), app.scenes[app.active].name, app.scenes[app.active].items.len()
    )));
}

fn rec_path(dir: &str) -> String {
    format!("{dir}/framdrop_rec_{}.mp4", timestamp())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::new(&VideoConfig { width: W, height: H, fps: 60 })
        .map_err(|e| format!("engine init: {e}"))?;

    let scene0 = engine.create_scene("Scene 1");
    let disp = engine.create_display_capture("Display Capture");
    let disp_item = engine.scene_add(&scene0, &disp);
    disp_item.fit_bounds(W as f32, H as f32);
    engine.set_output_scene(0, &scene0);

    let tap = engine.add_frame_tap(W, H);
    let frame_arc = tap.frame.clone();

    // The repo root (two levels up from the exe's bin dir isn't reliable; use CWD's
    // parent chain via env). We just drop recordings next to the project.
    let rec_dir = std::env::var("FRAMDROP_REC_DIR")
        .unwrap_or_else(|_| ".".to_string());

    // --- headless recording verification: --record <path> [seconds] ----------
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--record") {
        let path = args.get(i + 1).cloned().unwrap_or_else(|| rec_path(&rec_dir));
        let secs: u64 = args.get(i + 2).and_then(|s| s.parse().ok()).unwrap_or(5);
        // Give capture a moment to produce frames, then record.
        std::thread::sleep(Duration::from_millis(500));
        let rec = engine.start_recording(&path, VIDEO_KBPS)?;
        println!("[ok] recording started: encoder={} -> {path}", rec.encoder());
        std::thread::sleep(Duration::from_secs(secs));
        rec.stop();
        println!("[ok] recording stopped & finalized");
        drop(tap);
        engine.shutdown();
        return Ok(());
    }

    // --- headless streaming verification: --stream <server> <key> [seconds] --
    if let Some(i) = args.iter().position(|a| a == "--stream") {
        let server = args.get(i + 1).cloned().unwrap_or_default();
        let key = args.get(i + 2).cloned().unwrap_or_default();
        let secs: u64 = args.get(i + 3).and_then(|s| s.parse().ok()).unwrap_or(8);
        std::thread::sleep(Duration::from_millis(500));
        let stream = engine.start_streaming(&server, &key, VIDEO_KBPS)?;
        println!("[ok] streaming started: encoder={} -> {server}", stream.encoder());
        for t in 0..secs {
            std::thread::sleep(Duration::from_secs(1));
            println!("  t={}s active={}", t + 1, stream.is_active());
        }
        stream.stop();
        println!("[ok] streaming stopped");
        drop(tap);
        engine.shutdown();
        return Ok(());
    }

    let app = Rc::new(RefCell::new(App {
        tap: Some(tap),
        recording: None,
        rec_info: "Not recording".into(),
        scenes: vec![SceneModel {
            name: "Scene 1".into(),
            scene: scene0,
            items: vec![ItemModel { name: "Display Capture".into(), item: disp_item, _source: disp }],
        }],
        active: 0,
        scene_n: 1,
        color_n: 0,
        engine,
    }));

    let ui = MainWindow::new()?;
    let scenes_m = Rc::new(VecModel::<SceneRow>::default());
    let sources_m = Rc::new(VecModel::<SourceRow>::default());
    ui.set_scenes(scenes_m.clone().into());
    ui.set_sources(sources_m.clone().into());
    refresh(&ui, &scenes_m, &sources_m, &app.borrow());

    macro_rules! on {
        ($setter:ident, |$app:ident $(, $arg:ident: $argty:ty)?| $body:block) => {{
            let app_rc = app.clone();
            let uiw = ui.as_weak();
            let sm = scenes_m.clone();
            let srm = sources_m.clone();
            ui.$setter(move |$($arg: $argty)?| {
                { let mut $app = app_rc.borrow_mut(); $body }
                if let Some(ui) = uiw.upgrade() { refresh(&ui, &sm, &srm, &app_rc.borrow()); }
            });
        }};
    }

    on!(on_switch_scene, |app, idx: i32| {
        let i = idx as usize;
        if i < app.scenes.len() { app.active = i; let sc = app.scenes[i].scene; app.engine.set_output_scene(0, &sc); }
    });
    on!(on_add_scene, |app| {
        app.scene_n += 1;
        let name = format!("Scene {}", app.scene_n);
        let sc = app.engine.create_scene(&name);
        app.scenes.push(SceneModel { name, scene: sc, items: Vec::new() });
        app.active = app.scenes.len() - 1;
        app.engine.set_output_scene(0, &sc);
    });
    on!(on_add_display, |app| {
        let a = app.active;
        let n = app.scenes[a].items.len() + 1;
        let name = format!("Display Capture {n}");
        let src = app.engine.create_display_capture(&name);
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        item.fit_bounds(W as f32, H as f32);
        app.scenes[a].items.push(ItemModel { name, item, _source: src });
    });
    on!(on_add_color, |app| {
        let a = app.active;
        let color = PALETTE[(app.color_n as usize) % PALETTE.len()];
        app.color_n += 1;
        let name = format!("Color {}", app.color_n);
        let src = app.engine.create_color_source(&name, color, 480, 320);
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        let off = (app.color_n as f32) * 40.0;
        item.set_pos(80.0 + off, 80.0 + off);
        app.scenes[a].items.push(ItemModel { name, item, _source: src });
    });
    on!(on_toggle_source, |app, idx: i32| {
        let a = app.active;
        if let Some(it) = app.scenes[a].items.get(idx as usize) { it.item.set_visible(!it.item.is_visible()); }
    });
    on!(on_remove_source, |app, idx: i32| {
        let a = app.active; let i = idx as usize;
        if i < app.scenes[a].items.len() { let it = app.scenes[a].items.remove(i); it.item.remove(); }
    });

    let rec_dir_cb = rec_dir.clone();
    on!(on_toggle_record, |app| {
        if let Some(rec) = app.recording.take() {
            rec.stop();
            app.rec_info = "Recording saved.".into();
        } else {
            let path = rec_path(&rec_dir_cb);
            match app.engine.start_recording(&path, VIDEO_KBPS) {
                Ok(rec) => {
                    app.rec_info = format!("Recording ({}) -> {}", rec.encoder(), path);
                    app.recording = Some(rec);
                }
                Err(e) => { app.rec_info = format!("Record failed: {e}"); }
            }
        }
    });

    // --- live preview pump ---------------------------------------------------
    let uiw = ui.as_weak();
    let timer = Timer::default();
    let mut last_gen = 0u64;
    timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
        let lf = frame_arc.lock().unwrap();
        if lf.generation != last_gen && lf.width > 0 {
            last_gen = lf.generation;
            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&lf.rgba, lf.width, lf.height);
            if let Some(ui) = uiw.upgrade() { ui.set_frame(Image::from_rgba8(buf)); }
        }
    });

    // Optional UI snapshot: `--snapshot <path>` captures the program frame
    // (which includes this window) after a moment, then quits.
    let snapshot = args.iter().position(|a| a == "--snapshot").and_then(|i| args.get(i + 1).cloned());
    let snap_timer = Timer::default();
    if let Some(path) = snapshot {
        let frame = app.borrow().tap.as_ref().unwrap().frame.clone();
        snap_timer.start(TimerMode::SingleShot, Duration::from_millis(2500), move || {
            let lf = frame.lock().unwrap();
            if lf.width > 0 {
                use std::io::BufWriter;
                let f = std::fs::File::create(&path).expect("png");
                let mut enc = png::Encoder::new(BufWriter::new(f), lf.width, lf.height);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&lf.rgba).unwrap();
                println!("[ok] snapshot: {path}");
            }
            slint::quit_event_loop().unwrap();
        });
    }

    ui.run()?;

    // --- teardown ------------------------------------------------------------
    drop(snap_timer);
    drop(timer);
    {
        let mut a = app.borrow_mut();
        a.recording.take(); // finalize any in-progress recording
        a.tap.take();       // remove frame callback before shutdown
    }
    Ok(())
}
