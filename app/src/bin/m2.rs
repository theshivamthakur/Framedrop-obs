//! M2 — scene & source control.
//!
//! A Slint window with a live preview plus a control panel:
//!   - scene list (click to switch the program/output scene), "+ Scene"
//!   - source list for the active scene (visibility toggle, remove), "+ Display"
//!     (real monitor capture), "+ Color"
//!
//! Preview path is CPU readback (same as M1). The displayed feed is program
//! output (channel 0), so switching scenes updates the preview.
//!
//! Run via scripts/run-m2.ps1.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use framdrop_engine::{Engine, FrameTap, Scene, SceneItem, Source, VideoConfig};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};

const W: u32 = 1280;
const H: u32 = 720;

slint::slint! {
    import { Button, CheckBox, VerticalBox, HorizontalBox } from "std-widgets.slint";

    struct SceneRow { name: string, active: bool }
    struct SourceRow { name: string, visible: bool }

    export component MainWindow inherits Window {
        in property <image> frame;
        in property <[SceneRow]> scenes;
        in property <[SourceRow]> sources;
        in property <string> status;

        callback switch-scene(int);
        callback add-scene();
        callback add-display();
        callback add-color();
        callback toggle-source(int);
        callback remove-source(int);

        title: "FramDrop — M2 (scene & source control)";
        preferred-width: 1500px;
        preferred-height: 820px;
        background: #11181f;

        HorizontalBox {
            padding: 10px;
            spacing: 12px;

            // --- control panel ---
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
                                text: src.name;
                                color: white;
                                vertical-alignment: center;
                                horizontal-stretch: 1;
                                overflow: elide;
                            }
                            Button { text: "remove"; clicked => { root.remove-source(i); } }
                        }
                    }
                    HorizontalBox {
                        Button { text: "+ Display"; clicked => { root.add-display(); } }
                        Button { text: "+ Color"; clicked => { root.add-color(); } }
                    }

                    Rectangle { vertical-stretch: 1; }
                    Text { text: root.status; color: #6f8aa0; wrap: word-wrap; font-size: 11px; }
                }
            }

            // --- live preview ---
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

/// A source placed in a scene (app-side model).
struct ItemModel {
    name: String,
    item: SceneItem,
    _source: Source,
}

/// A scene and its items (app-side model).
struct SceneModel {
    name: String,
    scene: Scene,
    items: Vec<ItemModel>,
}

/// Whole-app state. Field order matters: `tap` is dropped before `engine` so the
/// raw-video callback is removed before obs_shutdown (see framdrop-engine notes).
struct App {
    tap: Option<FrameTap>,
    scenes: Vec<SceneModel>,
    active: usize,
    scene_n: u32,
    color_n: u32,
    engine: Engine,
}

const PALETTE: [u32; 5] = [0xFF1E90FF, 0xFF59C95A, 0xFFD060E0, 0xFF40D0E0, 0xFF4060F0];

fn refresh(
    ui: &MainWindow,
    scenes_m: &VecModel<SceneRow>,
    sources_m: &VecModel<SourceRow>,
    app: &App,
) {
    let scene_rows: Vec<SceneRow> = app
        .scenes
        .iter()
        .enumerate()
        .map(|(i, s)| SceneRow {
            name: SharedString::from(s.name.as_str()),
            active: i == app.active,
        })
        .collect();
    scenes_m.set_vec(scene_rows);

    let src_rows: Vec<SourceRow> = app.scenes[app.active]
        .items
        .iter()
        .map(|it| SourceRow {
            name: SharedString::from(it.name.as_str()),
            visible: it.item.is_visible(),
        })
        .collect();
    sources_m.set_vec(src_rows);

    ui.set_status(SharedString::from(format!(
        "{} scene(s) · active: {} · {} source(s)",
        app.scenes.len(),
        app.scenes[app.active].name,
        app.scenes[app.active].items.len()
    )));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::new(&VideoConfig { width: W, height: H, fps: 60 })
        .map_err(|e| format!("engine init: {e}"))?;

    // Initial scene: one display capture, fit to the canvas.
    let scene0 = engine.create_scene("Scene 1");
    let disp = engine.create_display_capture("Display Capture");
    let disp_item = engine.scene_add(&scene0, &disp);
    disp_item.fit_bounds(W as f32, H as f32);
    engine.set_output_scene(0, &scene0);

    let tap = engine.add_frame_tap(W, H);
    let frame_arc = tap.frame.clone();

    let app = Rc::new(RefCell::new(App {
        tap: Some(tap),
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

    // --- UI + models ---------------------------------------------------------
    let ui = MainWindow::new()?;
    let scenes_m = Rc::new(VecModel::<SceneRow>::default());
    let sources_m = Rc::new(VecModel::<SourceRow>::default());
    ui.set_scenes(scenes_m.clone().into());
    ui.set_sources(sources_m.clone().into());
    refresh(&ui, &scenes_m, &sources_m, &app.borrow());

    // Helper to wire a callback that mutates App then refreshes.
    macro_rules! on {
        ($setter:ident, |$app:ident $(, $arg:ident: $argty:ty)?| $body:block) => {{
            let app_rc = app.clone();
            let uiw = ui.as_weak();
            let sm = scenes_m.clone();
            let srm = sources_m.clone();
            ui.$setter(move |$($arg: $argty)?| {
                {
                    let mut $app = app_rc.borrow_mut();
                    $body
                }
                if let Some(ui) = uiw.upgrade() {
                    refresh(&ui, &sm, &srm, &app_rc.borrow());
                }
            });
        }};
    }

    on!(on_switch_scene, |app, idx: i32| {
        let i = idx as usize;
        if i < app.scenes.len() {
            app.active = i;
            let sc = app.scenes[i].scene;
            app.engine.set_output_scene(0, &sc);
        }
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
        if let Some(it) = app.scenes[a].items.get(idx as usize) {
            it.item.set_visible(!it.item.is_visible());
        }
    });

    on!(on_remove_source, |app, idx: i32| {
        let a = app.active;
        let i = idx as usize;
        if i < app.scenes[a].items.len() {
            let it = app.scenes[a].items.remove(i);
            it.item.remove();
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
            if let Some(ui) = uiw.upgrade() {
                ui.set_frame(Image::from_rgba8(buf));
            }
        }
    });

    // Optional verification: --snapshot <path> writes a frame and quits.
    let snapshot = std::env::args()
        .position(|a| a == "--snapshot")
        .and_then(|i| std::env::args().nth(i + 1));
    let snap_timer = Timer::default();
    if let Some(path) = snapshot {
        let frame = app.borrow().tap.as_ref().unwrap().frame.clone();
        snap_timer.start(TimerMode::SingleShot, Duration::from_millis(2500), move || {
            let lf = frame.lock().unwrap();
            if lf.width > 0 {
                use std::io::BufWriter;
                let file = std::fs::File::create(&path).expect("create png");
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

    // --- teardown ------------------------------------------------------------
    drop(snap_timer);
    drop(timer);
    // Remove the frame tap before the engine shuts down.
    app.borrow_mut().tap.take();
    Ok(())
}
