//! M4 — YouTube go-live (manual stream key).
//!
//! Everything from M3 (scene/source control + live preview + recording) plus a
//! "Go Live" panel: an RTMP ingest URL (prefilled to YouTube) + stream-key field
//! and a Go Live / End Stream toggle. The program output is encoded (NVENC →
//! x264) and pushed over RTMP via the engine's `start_streaming`.
//!
//! To stream to YouTube: YouTube Studio → Create → Go Live → copy the Stream key
//! into the field, then click Go Live. (Server defaults to YouTube's ingest.)
//!
//! Headless verification: `m4 --stream <server> <key> [secs]` (and `--record`).
//! Run via scripts/run-m4.ps1.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use framdrop_engine::{Engine, FrameTap, Recorder, Scene, SceneItem, Source, Streamer, VideoConfig};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};

const W: u32 = 1280;
const H: u32 = 720;
const VIDEO_KBPS: i64 = 8000;
const YT_INGEST: &str = "rtmp://a.rtmp.youtube.com/live2";

slint::slint! {
    import { Button, CheckBox, LineEdit, VerticalBox, HorizontalBox } from "std-widgets.slint";

    struct SceneRow { name: string, active: bool }
    struct SourceRow { name: string, visible: bool }

    export component MainWindow inherits Window {
        in property <image> frame;
        in property <[SceneRow]> scenes;
        in property <[SourceRow]> sources;
        in property <string> status;
        in property <bool> recording;
        in property <string> rec-info;
        in property <bool> streaming;
        in property <string> stream-info;
        in-out property <string> rtmp-server;
        in-out property <string> stream-key;

        callback switch-scene(int);
        callback add-scene();
        callback add-display();
        callback add-color();
        callback toggle-source(int);
        callback remove-source(int);
        callback toggle-record();
        callback toggle-stream();

        title: "FramDrop — M4 (YouTube go-live)";
        preferred-width: 1500px;
        preferred-height: 860px;
        background: #11181f;

        HorizontalBox {
            padding: 10px;
            spacing: 12px;

            Rectangle {
                width: 360px;
                VerticalBox {
                    spacing: 6px;

                    Text { text: "SCENES"; font-size: 13px; font-weight: 700; color: #7fa6c4; }
                    for s[i] in root.scenes : Rectangle {
                        height: 32px; border-radius: 6px;
                        background: s.active ? #2a6fb0 : #1b2730;
                        TouchArea { clicked => { root.switch-scene(i); } }
                        HorizontalBox { padding-left: 10px; Text { text: s.name; color: white; vertical-alignment: center; } }
                    }
                    Button { text: "+ Scene"; clicked => { root.add-scene(); } }

                    Text { text: "SOURCES"; font-size: 13px; font-weight: 700; color: #7fa6c4; }
                    for src[i] in root.sources : Rectangle {
                        height: 32px; border-radius: 6px; background: #1b2730;
                        HorizontalBox {
                            padding-left: 8px; padding-right: 8px; spacing: 8px;
                            CheckBox { checked: src.visible; toggled => { root.toggle-source(i); } }
                            Text { text: src.name; color: white; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
                            Button { text: "remove"; clicked => { root.remove-source(i); } }
                        }
                    }
                    HorizontalBox {
                        Button { text: "+ Display"; clicked => { root.add-display(); } }
                        Button { text: "+ Color"; clicked => { root.add-color(); } }
                    }

                    Rectangle { vertical-stretch: 1; }

                    // --- recording ---
                    Rectangle {
                        height: 40px; border-radius: 6px;
                        background: root.recording ? #7a2020 : #1f8a4c;
                        TouchArea { clicked => { root.toggle-record(); } }
                        Text {
                            text: root.recording ? "■  Stop Recording" : "●  Record";
                            color: white; font-size: 14px; font-weight: 700;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                    }
                    Text { text: root.rec-info; color: #6f8aa0; wrap: word-wrap; font-size: 10px; }

                    // --- go live ---
                    Text { text: "STREAM (YouTube)"; font-size: 13px; font-weight: 700; color: #7fa6c4; }
                    LineEdit { text <=> root.rtmp-server; placeholder-text: "RTMP server URL"; }
                    LineEdit { text <=> root.stream-key; placeholder-text: "Paste your YouTube stream key"; input-type: password; }
                    Rectangle {
                        height: 44px; border-radius: 6px;
                        background: root.streaming ? #7a2020 : #c0392b;
                        TouchArea { clicked => { root.toggle-stream(); } }
                        Text {
                            text: root.streaming ? "■  End Stream" : "▶  Go Live";
                            color: white; font-size: 15px; font-weight: 700;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                    }
                    Text { text: root.stream-info; color: root.streaming ? #e0a060 : #6f8aa0; wrap: word-wrap; font-size: 10px; }
                    Text { text: root.status; color: #506578; wrap: word-wrap; font-size: 9px; }
                }
            }

            Rectangle {
                horizontal-stretch: 1; background: black; border-radius: 6px; clip: true;
                Image { source: root.frame; image-fit: contain; width: parent.width; height: parent.height; }
            }
        }
    }
}

struct ItemModel { name: String, item: SceneItem, _source: Source }
struct SceneModel { name: String, scene: Scene, items: Vec<ItemModel> }

/// Drop order: tap, recording, streaming are released before engine
/// (frame callback removed, file/stream finalized before obs_shutdown).
struct App {
    tap: Option<FrameTap>,
    recording: Option<Recorder>,
    streaming: Option<Streamer>,
    rec_info: String,
    stream_info: String,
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
fn rec_path(dir: &str) -> String {
    format!("{dir}/framdrop_rec_{}.mp4", timestamp())
}

fn refresh(ui: &MainWindow, scenes_m: &VecModel<SceneRow>, sources_m: &VecModel<SourceRow>, app: &App) {
    let scene_rows: Vec<SceneRow> = app.scenes.iter().enumerate().map(|(i, s)| SceneRow {
        name: SharedString::from(s.name.as_str()), active: i == app.active,
    }).collect();
    scenes_m.set_vec(scene_rows);
    let src_rows: Vec<SourceRow> = app.scenes[app.active].items.iter().map(|it| SourceRow {
        name: SharedString::from(it.name.as_str()), visible: it.item.is_visible(),
    }).collect();
    sources_m.set_vec(src_rows);
    ui.set_recording(app.recording.is_some());
    ui.set_rec_info(SharedString::from(app.rec_info.as_str()));
    ui.set_streaming(app.streaming.is_some());
    ui.set_stream_info(SharedString::from(app.stream_info.as_str()));
    ui.set_status(SharedString::from(format!(
        "{} scene(s) · active: {} · {} source(s)",
        app.scenes.len(), app.scenes[app.active].name, app.scenes[app.active].items.len()
    )));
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
    let rec_dir = std::env::var("FRAMDROP_REC_DIR").unwrap_or_else(|_| ".".to_string());

    let args: Vec<String> = std::env::args().collect();
    // Headless verifications (reused from M3).
    if let Some(i) = args.iter().position(|a| a == "--record") {
        let path = args.get(i + 1).cloned().unwrap_or_else(|| rec_path(&rec_dir));
        let secs: u64 = args.get(i + 2).and_then(|s| s.parse().ok()).unwrap_or(5);
        std::thread::sleep(Duration::from_millis(500));
        let rec = engine.start_recording(&path, VIDEO_KBPS)?;
        println!("[ok] recording: encoder={} -> {path}", rec.encoder());
        std::thread::sleep(Duration::from_secs(secs));
        rec.stop();
        println!("[ok] recording finalized");
        drop(tap); engine.shutdown(); return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--stream") {
        let server = args.get(i + 1).cloned().unwrap_or_default();
        let key = args.get(i + 2).cloned().unwrap_or_default();
        let secs: u64 = args.get(i + 3).and_then(|s| s.parse().ok()).unwrap_or(8);
        std::thread::sleep(Duration::from_millis(500));
        let s = engine.start_streaming(&server, &key, VIDEO_KBPS)?;
        println!("[ok] streaming: encoder={} -> {server}", s.encoder());
        for t in 0..secs { std::thread::sleep(Duration::from_secs(1)); println!("  t={}s active={}", t + 1, s.is_active()); }
        s.stop();
        println!("[ok] stream stopped");
        drop(tap); engine.shutdown(); return Ok(());
    }

    let app = Rc::new(RefCell::new(App {
        tap: Some(tap),
        recording: None,
        streaming: None,
        rec_info: "Not recording".into(),
        stream_info: "Offline".into(),
        scenes: vec![SceneModel {
            name: "Scene 1".into(), scene: scene0,
            items: vec![ItemModel { name: "Display Capture".into(), item: disp_item, _source: disp }],
        }],
        active: 0, scene_n: 1, color_n: 0,
        engine,
    }));

    let ui = MainWindow::new()?;
    ui.set_rtmp_server(SharedString::from(YT_INGEST));
    let scenes_m = Rc::new(VecModel::<SceneRow>::default());
    let sources_m = Rc::new(VecModel::<SourceRow>::default());
    ui.set_scenes(scenes_m.clone().into());
    ui.set_sources(sources_m.clone().into());
    refresh(&ui, &scenes_m, &sources_m, &app.borrow());

    macro_rules! on {
        ($setter:ident, |$app:ident $(, $arg:ident: $argty:ty)?| $body:block) => {{
            let app_rc = app.clone(); let uiw = ui.as_weak();
            let sm = scenes_m.clone(); let srm = sources_m.clone();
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
        app.scene_n += 1; let name = format!("Scene {}", app.scene_n);
        let sc = app.engine.create_scene(&name);
        app.scenes.push(SceneModel { name, scene: sc, items: Vec::new() });
        app.active = app.scenes.len() - 1; app.engine.set_output_scene(0, &sc);
    });
    on!(on_add_display, |app| {
        let a = app.active; let n = app.scenes[a].items.len() + 1;
        let name = format!("Display Capture {n}");
        let src = app.engine.create_display_capture(&name);
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        item.fit_bounds(W as f32, H as f32);
        app.scenes[a].items.push(ItemModel { name, item, _source: src });
    });
    on!(on_add_color, |app| {
        let a = app.active; let color = PALETTE[(app.color_n as usize) % PALETTE.len()];
        app.color_n += 1; let name = format!("Color {}", app.color_n);
        let src = app.engine.create_color_source(&name, color, 480, 320);
        let item = app.engine.scene_add(&app.scenes[a].scene, &src);
        let off = (app.color_n as f32) * 40.0; item.set_pos(80.0 + off, 80.0 + off);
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
        if let Some(rec) = app.recording.take() { rec.stop(); app.rec_info = "Recording saved.".into(); }
        else {
            let path = rec_path(&rec_dir_cb);
            match app.engine.start_recording(&path, VIDEO_KBPS) {
                Ok(rec) => { app.rec_info = format!("Recording ({}) -> {}", rec.encoder(), path); app.recording = Some(rec); }
                Err(e) => { app.rec_info = format!("Record failed: {e}"); }
            }
        }
    });

    // Go Live needs to read the LineEdit values, so wire it directly.
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone();
        ui.on_toggle_stream(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            {
                let mut app = app_rc.borrow_mut();
                if let Some(s) = app.streaming.take() {
                    s.stop();
                    app.stream_info = "Stream ended.".into();
                } else {
                    let server = ui.get_rtmp_server().to_string();
                    let key = ui.get_stream_key().to_string();
                    if key.trim().is_empty() {
                        app.stream_info = "Enter a stream key first.".into();
                    } else {
                        match app.engine.start_streaming(&server, &key, VIDEO_KBPS) {
                            Ok(s) => { app.stream_info = format!("LIVE ({}) -> {}", s.encoder(), server); app.streaming = Some(s); }
                            Err(e) => { app.stream_info = format!("Go Live failed: {e}"); }
                        }
                    }
                }
            }
            refresh(&ui, &sm, &srm, &app_rc.borrow());
        });
    }

    // Live preview pump.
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

    ui.run()?;

    drop(timer);
    {
        let mut a = app.borrow_mut();
        a.streaming.take();
        a.recording.take();
        a.tap.take();
    }
    Ok(())
}
