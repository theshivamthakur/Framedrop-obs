//! FramDrop — consolidated app (FRAMEDROP matte theme, detailed layout).
//!
//! Wired to the engine: live preview (with a standby state), dynamic scenes
//! (click to switch / add), a source list with per-source visibility (eye) and
//! lock toggles + select highlight, a +/−/▲/▼ toolbar (add via dropdown, remove,
//! reorder), Start/Stop Recording + Streaming, and a Settings modal (Stream key).
//!
//! Honest placeholders (no backend yet): audio meters + dB + mute/gear, the
//! CPU/fps/dropped status stats, and source types we haven't built plugins for
//! (Video Capture / Browser / Image / Text) — those menu items are inert for now.
//! Icons are drawn as vector Paths (no font-glyph dependency).
//!
//! Run via scripts/run-framdrop.ps1.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use framdrop_engine::{Engine, FrameTap, Recorder, Scene, SceneItem, Source, Streamer, VideoConfig};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};

const W: u32 = 1280;
const H: u32 = 720;
// Preview is downscaled from the canvas to keep per-frame copy/upload cheap
// (smoother dragging). Transform math stays in canvas (W,H) coords.
const PREVIEW_W: u32 = 960;
const PREVIEW_H: u32 = 540;
const VIDEO_KBPS: i64 = 8000;
const YT_INGEST: &str = "rtmp://a.rtmp.youtube.com/live2";

const INTER_TTF: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/Inter.ttf"));

slint::slint! {
    import { LineEdit, Slider, ComboBox } from "std-widgets.slint";

    export global Theme {
        out property <color> bg-base: #0a0a0a;
        out property <color> bg-panel: #121212;
        out property <color> bg-row: #1e1e1e;
        out property <color> border-panel: #2a2a2a;
        out property <color> emerald-main: #10b981;
        out property <color> text-main: #ffffff;
        out property <color> text-muted: #888888;
    }

    struct SceneRow { name: string, active: bool }
    struct SourceRow { name: string, visible: bool, locked: bool, selected: bool }

    component Divider inherits Rectangle { background: Theme.border-panel; }

    // Vector icon (stroke-based, 24x24 viewbox) — no font dependency.
    component Ico inherits Path {
        in property <brush> c: Theme.text-muted;
        width: 16px; height: 16px;
        stroke: c; stroke-width: 2px; fill: transparent;
        viewbox-width: 24; viewbox-height: 24;
    }

    // A flat icon button.
    component IconBtn inherits Rectangle {
        in property <string> cmds;
        in property <brush> c: Theme.text-muted;
        callback clicked;
        width: 26px; height: 24px; border-radius: 3px;
        Ico { commands: root.cmds; c: root.c; }
        TouchArea { clicked => { root.clicked(); } }
    }

    export component AppWindow inherits Window {
        in property <image> frame;
        in property <bool> has-frame;
        in property <[SceneRow]> scenes;
        in property <[SourceRow]> sources;
        in property <string> active-scene-name;
        in property <bool> recording;
        in property <bool> streaming;
        in property <string> stat-rec;
        in property <string> stat-live;
        in-out property <string> rtmp-server;
        in-out property <string> stream-key;
        // Selected source transform box (canvas coords) for the preview overlay.
        in property <bool> has-sel;
        in-out property <float> sel-x;
        in-out property <float> sel-y;
        in-out property <float> sel-w;
        in-out property <float> sel-h;

        callback switch-scene(int);
        callback add-scene();
        callback select-source(int);
        callback toggle-source-visible(int);
        callback toggle-source-lock(int);
        callback delete-source(int);
        callback reorder-source(int, float); // (from-index, delta-in-rows)
        callback remove-selected();
        callback move-up();
        callback move-down();
        callback add-source(string);
        callback toggle-record();
        callback toggle-stream();
        callback nudge-source(float, float);
        callback resize-source(float, float);
        // Per-source properties modal.
        callback open-props();
        callback apply-props();
        callback pick-prop-option(int);
        callback pick-image();
        in-out property <bool> show-props: false;
        in property <string> prop-type;
        in-out property <string> prop-url;
        in property <string> prop-file;
        in property <[string]> prop-options;
        in-out property <int> prop-index;

        in-out property <bool> show_settings: false;
        property <bool> show_add_menu: false;
        property <string> active_settings_tab: "stream";
        property <float> desktop-vol: 65;
        property <float> mic-vol: 80;

        preferred-width: 1280px;
        preferred-height: 720px;
        min-width: 1000px;
        min-height: 640px;
        title: "FRAMEDROP";
        background: Theme.bg-base;
        default-font-family: "Inter";

        HorizontalLayout {
            // ===================== LEFT PANEL =====================
            Rectangle {
                width: 260px; background: Theme.bg-panel;
                VerticalLayout {
                    HorizontalLayout {
                        padding: 20px; alignment: start; spacing: 0;
                        Text { text: "FRAME"; font-size: 18px; font-weight: 800; color: Theme.emerald-main; letter-spacing: 2px; }
                        Text { text: "DROP"; font-size: 18px; font-weight: 800; color: Theme.text-main; letter-spacing: 2px; }
                    }
                    Divider { height: 1px; }
                    VerticalLayout {
                        padding: 16px; spacing: 10px;
                        Rectangle {
                            height: 42px; border-radius: 3px;
                            background: root.streaming ? #c0392b : Theme.emerald-main;
                            Text { text: root.streaming ? "STOP STREAMING" : "START STREAMING"; color: root.streaming ? Theme.text-main : #000; font-weight: 700; font-size: 12px; letter-spacing: 1px; }
                            TouchArea { clicked => { root.toggle-stream(); } }
                        }
                        Rectangle {
                            height: 42px; border-radius: 3px;
                            background: root.recording ? #c0392b : #2a2a2a;
                            Text { text: root.recording ? "STOP RECORDING" : "START RECORDING"; color: Theme.text-main; font-weight: 600; font-size: 12px; letter-spacing: 1px; }
                            TouchArea { clicked => { root.toggle-record(); } }
                        }
                    }
                    Divider { height: 1px; }
                    VerticalLayout {
                        padding: 16px; spacing: 4px;
                        HorizontalLayout {
                            spacing: 8px;
                            Text { text: "SCENES"; font-size: 11px; font-weight: 700; color: Theme.text-muted; letter-spacing: 1px; vertical-alignment: center; }
                            Rectangle { horizontal-stretch: 1; }
                            IconBtn { cmds: "M12 5V19 M5 12H19"; c: Theme.emerald-main; clicked => { root.add-scene(); } }
                        }
                        Rectangle { height: 6px; }
                        for s[i] in root.scenes : Rectangle {
                            height: 38px; border-radius: 3px;
                            background: s.active ? Theme.bg-row : transparent;
                            Rectangle { width: 3px; height: parent.height; x: 0; background: s.active ? Theme.emerald-main : transparent; }
                            Text { x: 16px; text: s.name; color: s.active ? Theme.emerald-main : Theme.text-muted; font-weight: 500; vertical-alignment: center; }
                            TouchArea { clicked => { root.switch-scene(i); } }
                        }
                    }
                    Rectangle { vertical-stretch: 1; }
                    Divider { height: 1px; }
                    Rectangle {
                        height: 50px;
                        HorizontalLayout {
                            padding-left: 18px; spacing: 12px; alignment: start;
                            Ico { y: (parent.height - 16px)/2; commands: "M12 9a3 3 0 100 6 3 3 0 000-6z M19 12a7 7 0 00-.1-1.3l2-1.5-2-3.4-2.3 1a7 7 0 00-2.3-1.3l-.3-2.5H10l-.3 2.5a7 7 0 00-2.3 1.3l-2.3-1-2 3.4 2 1.5A7 7 0 005 12c0 .4 0 .9.1 1.3l-2 1.5 2 3.4 2.3-1a7 7 0 002.3 1.3l.3 2.5h4l.3-2.5a7 7 0 002.3-1.3l2.3 1 2-3.4-2-1.5c0-.4.1-.9.1-1.3z"; }
                            Text { text: "Settings"; font-size: 13px; color: Theme.text-muted; vertical-alignment: center; }
                        }
                        TouchArea { clicked => { root.show_settings = true; } }
                    }
                }
            }
            Divider { width: 1px; }

            // ===================== CENTER PANEL =====================
            VerticalLayout {
                horizontal-stretch: 1;
                // Preview
                Rectangle {
                    background: Theme.bg-base; vertical-stretch: 1;
                    pv := Rectangle {
                        x: 20px; y: 20px; width: parent.width - 40px; height: parent.height - 40px;
                        background: #000; border-width: 1px; border-color: Theme.border-panel; border-radius: 2px; clip: true;
                        // canvas(1280x720) -> preview-pixel mapping (image-fit: contain)
                        property <length> sc: min(self.width / 1280, self.height / 720);
                        property <length> ox: (self.width - 1280 * self.sc) / 2;
                        property <length> oy: (self.height - 720 * self.sc) / 2;

                        if root.has-frame : Image { source: root.frame; image-fit: contain; width: parent.width; height: parent.height; }
                        if !root.has-frame : VerticalLayout {
                            alignment: center; spacing: 12px;
                            Ico { c: Theme.text-muted; width: 44px; height: 44px; commands: "M4 8h3l1.5-2h7L17 8h3v11H4z M12 11.5a3 3 0 100 6 3 3 0 000-6z"; }
                            Text { text: "PREVIEW STANDBY"; color: Theme.text-muted; font-weight: 600; letter-spacing: 1px; horizontal-alignment: center; }
                            Text { text: "1920×1080 • 60 FPS"; color: Theme.text-muted; font-size: 11px; horizontal-alignment: center; }
                        }

                        // Selection / transform overlay for the active source.
                        if root.has-frame && root.has-sel : Rectangle {
                            x: pv.ox + root.sel-x * pv.sc;
                            y: pv.oy + root.sel-y * pv.sc;
                            width: root.sel-w * pv.sc;
                            height: root.sel-h * pv.sc;
                            border-width: 2px; border-color: Theme.emerald-main; background: transparent;
                            move-ta := TouchArea {
                                property <length> lx;
                                property <length> ly;
                                mouse-cursor: move;
                                pointer-event(e) => { if (e.kind == PointerEventKind.down) { self.lx = self.mouse-x; self.ly = self.mouse-y; } }
                                moved => {
                                    root.nudge-source((self.mouse-x - self.lx) / pv.sc, (self.mouse-y - self.ly) / pv.sc);
                                    self.lx = self.mouse-x; self.ly = self.mouse-y;
                                }
                            }
                            Rectangle {
                                width: 16px; height: 16px; x: parent.width - 16px; y: parent.height - 16px;
                                background: Theme.emerald-main; border-radius: 2px;
                                rz-ta := TouchArea {
                                    property <length> lx;
                                    property <length> ly;
                                    mouse-cursor: nwse-resize;
                                    pointer-event(e) => { if (e.kind == PointerEventKind.down) { self.lx = self.mouse-x; self.ly = self.mouse-y; } }
                                    moved => {
                                        root.resize-source((self.mouse-x - self.lx) / pv.sc, (self.mouse-y - self.ly) / pv.sc);
                                        self.lx = self.mouse-x; self.ly = self.mouse-y;
                                    }
                                }
                            }
                        }
                    }
                }
                Divider { height: 1px; }
                // Sources
                Rectangle {
                    height: 230px; background: Theme.bg-panel;
                    VerticalLayout {
                        Rectangle {
                            height: 38px; background: Theme.bg-base;
                            HorizontalLayout {
                                padding-left: 15px; padding-right: 10px; spacing: 4px;
                                Text { text: "SOURCES - " + root.active-scene-name; color: Theme.text-muted; font-size: 11px; font-weight: 700; letter-spacing: 1px; vertical-alignment: center; }
                                Rectangle { horizontal-stretch: 1; }
                                IconBtn { cmds: "M12 5V19 M5 12H19"; clicked => { root.show_add_menu = !root.show_add_menu; } }
                                IconBtn { cmds: "M5 12H19"; clicked => { root.remove-selected(); } }
                                IconBtn { cmds: "M5 14l7-7 7 7"; clicked => { root.move-up(); } }
                                IconBtn { cmds: "M5 10l7 7 7-7"; clicked => { root.move-down(); } }
                                // properties (sliders icon)
                                IconBtn { cmds: "M4 7h10 M18 7h2 M4 17h2 M10 17h10 M14 5v4 M6 15v4"; clicked => { root.open-props(); } }
                            }
                        }
                        Divider { height: 1px; }
                        srcbox := Rectangle {
                            // Absolute-positioned rows so the dragged row can follow the cursor.
                            property <length> row-h: 34px;
                            property <length> pitch: 37px;
                            property <int> drag-index: -1;
                            property <length> drag-dy: 0px;
                            clip: true;
                            list := Rectangle {
                                x: 8px; y: 8px; width: parent.width - 16px;
                                for src[i] in root.sources : Rectangle {
                                    height: srcbox.row-h;
                                    width: parent.width;
                                    x: 0;
                                    y: i * srcbox.pitch + (i == srcbox.drag-index ? srcbox.drag-dy : 0px);
                                    border-radius: 3px;
                                    border-width: i == srcbox.drag-index ? 1px : 0px;
                                    border-color: Theme.emerald-main;
                                    background: src.selected ? #173a30 : (src.visible ? Theme.bg-row : transparent);
                                    // Drag/select sits behind; icon buttons (on top) capture their own clicks.
                                    drag-ta := TouchArea {
                                        property <length> py;
                                        mouse-cursor: grab;
                                        pointer-event(e) => {
                                            if (e.kind == PointerEventKind.down) { srcbox.drag-index = i; self.py = self.mouse-y; }
                                            if (e.kind == PointerEventKind.up) {
                                                if (srcbox.drag-index == i) {
                                                    root.reorder-source(i, srcbox.drag-dy / srcbox.pitch);
                                                }
                                                srcbox.drag-index = -1;
                                                srcbox.drag-dy = 0px;
                                            }
                                        }
                                        moved => { if (srcbox.drag-index == i) { srcbox.drag-dy = self.mouse-y - self.py; } }
                                        clicked => { root.select-source(i); }
                                    }
                                    HorizontalLayout {
                                        padding-left: 10px; padding-right: 10px; spacing: 8px;
                                        IconBtn {
                                            cmds: "M1.5 12C3 7.5 7 5 12 5s9 2.5 10.5 7c-1.5 4.5-5.5 7-10.5 7S3 16.5 1.5 12z M12 9a3 3 0 100 6 3 3 0 000-6z";
                                            c: src.visible ? Theme.emerald-main : Theme.text-muted;
                                            clicked => { root.toggle-source-visible(i); }
                                        }
                                        IconBtn {
                                            cmds: src.locked
                                                ? "M5 11h14v9H5z M8 11V8a4 4 0 018 0v3"
                                                : "M5 11h14v9H5z M8 11V8a4 4 0 017.5-2";
                                            c: src.locked ? Theme.emerald-main : Theme.text-muted;
                                            clicked => { root.toggle-source-lock(i); }
                                        }
                                        Text { text: src.name; color: src.visible ? Theme.text-main : Theme.text-muted; vertical-alignment: center; horizontal-stretch: 1; }
                                        IconBtn {
                                            cmds: "M4 7h10 M18 7h2 M4 17h2 M10 17h10 M14 5v4 M6 15v4";
                                            clicked => { root.select-source(i); root.open-props(); }
                                        }
                                        IconBtn {
                                            cmds: "M4 7h16 M9 7V5h6v2 M6 7l1 13h10l1-13 M10 11v5 M14 11v5";
                                            c: #c0656e;
                                            clicked => { root.delete-source(i); }
                                        }
                                    }
                                }
                            }
                            // Add-source dropdown
                            if root.show_add_menu : Rectangle {
                                x: parent.width - 230px; y: 4px; width: 220px; height: 196px;
                                background: #181818; border-width: 1px; border-color: Theme.border-panel; border-radius: 4px;
                                VerticalLayout {
                                    padding: 6px; spacing: 2px;
                                    for opt in [
                                        { id: "video", label: "Video Capture", d: "M3 8h11v8H3z M14 10l6-2v8l-6-2", ok: true },
                                        { id: "browser", label: "Browser Source", d: "M12 3a9 9 0 100 18 9 9 0 000-18z M3 12h18 M12 3c-3 3-3 15 0 18 M12 3c3 3 3 15 0 18", ok: true },
                                        { id: "display", label: "Display Capture", d: "M3 5h18v12H3z M9 21h6 M12 17v4", ok: true },
                                        { id: "image", label: "Image", d: "M3 5h18v14H3z M7 14l3-3 4 4 4-5", ok: true },
                                        { id: "color", label: "Color Source", d: "M5 5h14v14H5z", ok: true },
                                    ] : Rectangle {
                                        height: 34px; border-radius: 3px;
                                        background: ta.has-hover ? Theme.bg-row : transparent;
                                        HorizontalLayout {
                                            padding-left: 10px; spacing: 12px;
                                            Ico { y: (parent.height - 16px)/2; commands: opt.d; c: opt.ok ? Theme.emerald-main : Theme.text-muted; }
                                            Text { text: opt.label; color: opt.ok ? Theme.text-main : Theme.text-muted; vertical-alignment: center; }
                                        }
                                        ta := TouchArea { clicked => { root.add-source(opt.id); root.show_add_menu = false; } }
                                    }
                                }
                            }
                        }
                    }
                }
                Divider { height: 1px; }
                // Status bar
                Rectangle {
                    height: 34px; background: Theme.bg-base;
                    HorizontalLayout {
                        padding-left: 15px; padding-right: 15px; spacing: 22px;
                        Text { text: "REC: " + root.stat-rec; color: root.recording ? #e06060 : Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Text { text: "LIVE: " + root.stat-live; color: root.streaming ? Theme.emerald-main : Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Text { text: "CPU: 4.1%"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Text { text: "60.00 fps"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Text { text: "Dropped: 0 (0.0%)"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Rectangle { horizontal-stretch: 1; }
                        Text { text: "kb/s: 8000"; color: Theme.emerald-main; font-size: 11px; font-weight: 600; vertical-alignment: center; }
                    }
                }
            }
            Divider { width: 1px; }

            // ===================== RIGHT PANEL (Audio Mixer) =====================
            Rectangle {
                width: 300px; background: Theme.bg-panel;
                VerticalLayout {
                    Rectangle {
                        height: 50px;
                        HorizontalLayout {
                            padding-left: 15px; padding-right: 15px;
                            Text { text: "AUDIO MIXER"; font-size: 11px; font-weight: 700; color: Theme.text-muted; letter-spacing: 1px; vertical-alignment: center; }
                            Rectangle { horizontal-stretch: 1; }
                            Ico { y: (parent.height - 16px)/2; commands: "M12 9a3 3 0 100 6 3 3 0 000-6z M20 12l-2-1 1-2-2-1 .5-2-2-.5L13 1.5 11 3 9 1.5 7.5 3.5l-2 .5.5 2-2 1 1 2-2 1 2 1-1 2 2 1-.5 2 2 .5L11 22.5 13 21l2 1.5 1.5-2 2-.5-.5-2 2-1-1-2z"; }
                        }
                    }
                    Divider { height: 1px; }
                    VerticalLayout {
                        padding: 15px; spacing: 16px; alignment: start;
                        // Desktop Audio
                        Rectangle {
                            height: 104px; background: #181818; border-width: 1px; border-color: Theme.border-panel; border-radius: 4px;
                            VerticalLayout {
                                padding: 12px; spacing: 8px;
                                HorizontalLayout {
                                    Text { text: "Desktop Audio"; color: Theme.text-main; font-size: 13px; font-weight: 600; vertical-alignment: center; horizontal-stretch: 1; }
                                    Ico { commands: "M4 9v6h4l5 4V5L8 9H4z M16 9.5a3.5 3.5 0 010 5"; }
                                    Rectangle { width: 6px; }
                                    Ico { commands: "M12 9a3 3 0 100 6 3 3 0 000-6z"; }
                                }
                                HorizontalLayout {
                                    spacing: 8px;
                                    Slider { minimum: 0; maximum: 100; value <=> desktop-vol; horizontal-stretch: 1; }
                                    Rectangle {
                                        width: 52px; background: Theme.bg-base; border-radius: 2px;
                                        Text { text: "-12.0 dB"; color: Theme.text-muted; font-size: 10px; }
                                    }
                                }
                                // meter
                                Rectangle { height: 5px; background: Theme.bg-base; border-radius: 2px; Rectangle { width: 72%; height: 100%; x: 0; background: Theme.emerald-main; border-radius: 2px; } }
                            }
                        }
                        // Mic / Aux
                        Rectangle {
                            height: 104px; background: #181818; border-width: 1px; border-color: Theme.border-panel; border-radius: 4px;
                            VerticalLayout {
                                padding: 12px; spacing: 8px;
                                HorizontalLayout {
                                    Text { text: "Mic / Aux"; color: Theme.text-main; font-size: 13px; font-weight: 600; vertical-alignment: center; horizontal-stretch: 1; }
                                    Ico { commands: "M4 9v6h4l5 4V5L8 9H4z M16 9.5a3.5 3.5 0 010 5"; }
                                    Rectangle { width: 6px; }
                                    Ico { commands: "M12 9a3 3 0 100 6 3 3 0 000-6z"; }
                                }
                                HorizontalLayout {
                                    spacing: 8px;
                                    Slider { minimum: 0; maximum: 100; value <=> mic-vol; horizontal-stretch: 1; }
                                    Rectangle {
                                        width: 52px; background: Theme.bg-base; border-radius: 2px;
                                        Text { text: "-6.0 dB"; color: Theme.text-muted; font-size: 10px; }
                                    }
                                }
                                Rectangle { height: 5px; background: Theme.bg-base; border-radius: 2px; Rectangle { width: 88%; height: 100%; x: 0; background: Theme.emerald-main; border-radius: 2px; } }
                            }
                        }
                    }
                }
            }
        }

        // ===================== SOURCE PROPERTIES MODAL =====================
        if root.show-props : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea {}
            Rectangle {
                width: 560px; height: 360px; background: #121212; border-width: 1px; border-color: Theme.border-panel; border-radius: 4px;
                VerticalLayout {
                    Rectangle {
                        height: 50px; background: Theme.bg-base;
                        Text { x: 20px; text: "SOURCE PROPERTIES"; font-size: 12px; font-weight: 700; color: Theme.text-main; letter-spacing: 1px; vertical-alignment: center; }
                        Rectangle {
                            width: 30px; height: 30px; x: parent.width - 42px; y: 10px; border-radius: 3px;
                            Ico { commands: "M6 6l12 12 M18 6l-12 12"; }
                            TouchArea { clicked => { root.show-props = false; } }
                        }
                    }
                    Divider { height: 1px; }
                    Rectangle {
                        VerticalLayout {
                            padding: 24px; spacing: 14px; alignment: start;
                            Text { text: root.prop-type; color: Theme.emerald-main; font-size: 11px; font-weight: 700; letter-spacing: 1px; }

                            if root.prop-type == "browser_source" : VerticalLayout {
                                spacing: 10px;
                                Text { text: "URL"; color: Theme.text-muted; font-size: 12px; }
                                LineEdit { text <=> root.prop-url; }
                                Rectangle {
                                    width: 90px; height: 32px; background: Theme.emerald-main; border-radius: 3px;
                                    Text { text: "Apply"; color: #000; font-weight: 700; }
                                    TouchArea { clicked => { root.apply-props(); } }
                                }
                            }
                            if (root.prop-type == "dshow_input" || root.prop-type == "monitor_capture") : VerticalLayout {
                                spacing: 10px;
                                Text { text: root.prop-type == "dshow_input" ? "Camera device" : "Monitor"; color: Theme.text-muted; font-size: 12px; }
                                ComboBox {
                                    model: root.prop-options;
                                    current-index <=> root.prop-index;
                                    selected => { root.pick-prop-option(self.current-index); }
                                }
                            }
                            if root.prop-type == "image_source" : VerticalLayout {
                                spacing: 10px;
                                Text { text: "File"; color: Theme.text-muted; font-size: 12px; }
                                Text { text: root.prop-file; color: Theme.text-main; font-size: 11px; wrap: word-wrap; }
                                Rectangle {
                                    width: 110px; height: 32px; background: Theme.bg-row; border-radius: 3px;
                                    Text { text: "Browse..."; color: Theme.text-main; }
                                    TouchArea { clicked => { root.pick-image(); } }
                                }
                            }
                            if (root.prop-type != "browser_source" && root.prop-type != "dshow_input" && root.prop-type != "monitor_capture" && root.prop-type != "image_source") : Text {
                                text: "No editable properties for this source.";
                                color: Theme.text-muted; font-size: 12px;
                            }
                        }
                    }
                }
            }
        }

        // ===================== SETTINGS MODAL =====================
        if root.show_settings : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea {}
            Rectangle {
                width: 760px; height: 520px; background: #121212; border-width: 1px; border-color: Theme.border-panel; border-radius: 4px;
                VerticalLayout {
                    Rectangle {
                        height: 50px; background: Theme.bg-base;
                        Text { x: 20px; text: "SETTINGS"; font-size: 12px; font-weight: 700; color: Theme.text-main; letter-spacing: 1px; vertical-alignment: center; }
                        Rectangle {
                            width: 30px; height: 30px; x: parent.width - 42px; y: 10px; border-radius: 3px;
                            Ico { commands: "M6 6l12 12 M18 6l-12 12"; }
                            TouchArea { clicked => { root.show_settings = false; } }
                        }
                    }
                    Divider { height: 1px; }
                    Rectangle {
                        VerticalLayout {
                            padding: 30px; spacing: 14px; alignment: start;
                            Text { text: "STREAM — YOUTUBE (MANUAL KEY)"; color: Theme.emerald-main; font-size: 11px; font-weight: 700; letter-spacing: 1px; }
                            Text { text: "RTMP server URL"; color: Theme.text-muted; font-size: 12px; }
                            LineEdit { text <=> root.rtmp-server; }
                            Text { text: "Stream key (YouTube Studio → Go Live)"; color: Theme.text-muted; font-size: 12px; }
                            LineEdit { text <=> root.stream-key; input-type: password; }
                        }
                    }
                    Divider { height: 1px; }
                    Rectangle {
                        height: 58px; background: Theme.bg-base;
                        Rectangle {
                            width: 100px; height: 34px; x: parent.width - 116px; y: 12px;
                            background: Theme.emerald-main; border-radius: 3px;
                            Text { text: "Done"; color: #000; font-weight: 700; }
                            TouchArea { clicked => { root.show_settings = false; } }
                        }
                    }
                }
            }
        }
    }
}

struct ItemModel {
    name: String,
    item: SceneItem,
    locked: bool,
    // Canvas-space transform box (top-left x,y and size w,h).
    bx: f32, by: f32, bw: f32, bh: f32,
    _source: Source,
}

impl ItemModel {
    fn apply_box(&self) {
        self.item.set_box(self.bx, self.by, self.bw, self.bh);
    }
}
struct SceneModel { name: String, scene: Scene, items: Vec<ItemModel> }

struct App {
    tap: Option<FrameTap>,
    recording: Option<Recorder>,
    streaming: Option<Streamer>,
    scenes: Vec<SceneModel>,
    active: usize,
    selected: usize,
    scene_n: u32,
    color_n: u32,
    // Current properties-modal session: the list-property key + its option values.
    prop_key: String,
    prop_values: Vec<String>,
    engine: Engine,
}

const PALETTE: [u32; 5] = [0xFF1E90FF, 0xFF59C95A, 0xFFD060E0, 0xFF40D0E0, 0xFF4060F0];

fn timestamp() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn refresh(ui: &AppWindow, scenes_m: &VecModel<SceneRow>, sources_m: &VecModel<SourceRow>, app: &App) {
    scenes_m.set_vec(app.scenes.iter().enumerate().map(|(i, s)| SceneRow {
        name: SharedString::from(s.name.as_str()), active: i == app.active,
    }).collect::<Vec<_>>());
    sources_m.set_vec(app.scenes[app.active].items.iter().enumerate().map(|(i, it)| SourceRow {
        name: SharedString::from(it.name.as_str()),
        visible: it.item.is_visible(),
        locked: it.locked,
        selected: i == app.selected,
    }).collect::<Vec<_>>());
    let items = &app.scenes[app.active].items;
    if app.selected < items.len() {
        let it = &items[app.selected];
        ui.set_has_sel(true);
        ui.set_sel_x(it.bx); ui.set_sel_y(it.by); ui.set_sel_w(it.bw); ui.set_sel_h(it.bh);
    } else {
        ui.set_has_sel(false);
    }
    ui.set_active_scene_name(SharedString::from(app.scenes[app.active].name.as_str()));
    ui.set_recording(app.recording.is_some());
    ui.set_streaming(app.streaming.is_some());
    ui.set_stat_rec(SharedString::from(if app.recording.is_some() { "ON" } else { "00:00:00" }));
    ui.set_stat_live(SharedString::from(if app.streaming.is_some() { "ON" } else { "00:00:00" }));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::new(&VideoConfig { width: W, height: H, fps: 60 })
        .map_err(|e| format!("engine init: {e}"))?;

    let scene0 = engine.create_scene("Scene 1");
    let disp = engine.create_display_capture("Display Capture");
    let disp_item = engine.scene_add(&scene0, &disp);
    disp_item.set_box(0.0, 0.0, W as f32, H as f32);
    engine.set_output_scene(0, &scene0);

    let tap = engine.add_frame_tap(PREVIEW_W, PREVIEW_H);
    let frame_arc = tap.frame.clone();
    let rec_dir = std::env::var("FRAMDROP_REC_DIR").unwrap_or_else(|_| ".".to_string());

    // Headless check: create a webcam source, let it run, then exit.
    if std::env::args().any(|a| a == "--test-webcam") {
        let cam = engine.create_video_capture("Webcam Test");
        let item = engine.scene_add(&scene0, &cam);
        item.fit_bounds(W as f32, H as f32);
        println!("[test] webcam source created: '{}'", cam.name());
        println!("[test] type_id = '{}'", cam.type_id());
        let opts = cam.list_options("video_device_id");
        println!("[test] video_device_id options ({}):", opts.len());
        for (label, value) in &opts { println!("    label='{label}' value='{value}'"); }
        println!("[test] current video_device_id = '{}'", cam.get_string("video_device_id"));
        std::thread::sleep(Duration::from_secs(3));
        println!("[test] survived 3s with webcam source");
        drop(tap);
        engine.shutdown();
        return Ok(());
    }
    // Headless check: create a browser source (CEF), let it load, then exit.
    if std::env::args().any(|a| a == "--test-browser") {
        let b = engine.create_browser_source("Browser Test", "https://obsproject.com", 1280, 720);
        let item = engine.scene_add(&scene0, &b);
        item.fit_bounds(W as f32, H as f32);
        println!("[test] browser source created: '{}'", b.name());
        std::thread::sleep(Duration::from_secs(5));
        println!("[test] survived 5s with browser source");
        drop(tap);
        engine.shutdown();
        return Ok(());
    }

    let app = Rc::new(RefCell::new(App {
        tap: Some(tap), recording: None, streaming: None,
        scenes: vec![SceneModel {
            name: "Scene 1".into(), scene: scene0,
            items: vec![ItemModel { name: "Display Capture".into(), item: disp_item, locked: false, bx: 0.0, by: 0.0, bw: W as f32, bh: H as f32, _source: disp }],
        }],
        active: 0, selected: 0, scene_n: 1, color_n: 0,
        prop_key: String::new(), prop_values: Vec::new(),
        engine,
    }));

    let ui = AppWindow::new()?;
    {
        use slint::fontique_08::fontique;
        let blob = fontique::Blob::new(std::sync::Arc::new(INTER_TTF.to_vec()));
        let _ = slint::fontique_08::shared_collection().register_fonts(blob, None);
    }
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
        if i < app.scenes.len() { app.active = i; app.selected = 0; let sc = app.scenes[i].scene; app.engine.set_output_scene(0, &sc); }
    });
    on!(on_add_scene, |app| {
        app.scene_n += 1; let name = format!("Scene {}", app.scene_n);
        let sc = app.engine.create_scene(&name);
        app.scenes.push(SceneModel { name, scene: sc, items: Vec::new() });
        app.active = app.scenes.len() - 1; app.selected = 0; app.engine.set_output_scene(0, &sc);
    });
    on!(on_select_source, |app, idx: i32| { app.selected = idx as usize; });
    on!(on_toggle_source_visible, |app, idx: i32| {
        let a = app.active;
        if let Some(it) = app.scenes[a].items.get(idx as usize) { it.item.set_visible(!it.item.is_visible()); }
    });
    on!(on_toggle_source_lock, |app, idx: i32| {
        let a = app.active; let i = idx as usize;
        if i < app.scenes[a].items.len() {
            let nl = !app.scenes[a].items[i].locked;
            app.scenes[a].items[i].locked = nl;
            app.scenes[a].items[i].item.set_locked(nl);
        }
    });
    on!(on_delete_source, |app, idx: i32| {
        let a = app.active; let i = idx as usize;
        if i < app.scenes[a].items.len() {
            let it = app.scenes[a].items.remove(i);
            it.item.remove();
            if app.selected >= app.scenes[a].items.len() {
                app.selected = app.scenes[a].items.len().saturating_sub(1);
            }
        }
    });
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone();
        ui.on_reorder_source(move |from, delta| {
            {
                let mut app = app_rc.borrow_mut();
                let a = app.active;
                let len = app.scenes[a].items.len();
                if len == 0 { return; }
                let from = from as usize;
                let to = ((from as f32 + delta).round() as i64).clamp(0, len as i64 - 1) as usize;
                if to == from || from >= len { return; }
                let it = app.scenes[a].items.remove(from);
                app.scenes[a].items.insert(to, it);
                app.selected = to;
                // Sync OBS z-order to the list order (top of list = front).
                for (i, item) in app.scenes[a].items.iter().enumerate() {
                    item.item.set_order_position((len - 1 - i) as i32);
                }
            }
            if let Some(ui) = uiw.upgrade() { refresh(&ui, &sm, &srm, &app_rc.borrow()); }
        });
    }
    on!(on_remove_selected, |app| {
        let a = app.active; let i = app.selected;
        if i < app.scenes[a].items.len() {
            let it = app.scenes[a].items.remove(i);
            it.item.remove();
            if app.selected > 0 && app.selected >= app.scenes[a].items.len() { app.selected = app.scenes[a].items.len().saturating_sub(1); }
        }
    });
    on!(on_move_up, |app| {
        let a = app.active; let i = app.selected;
        if i > 0 && i < app.scenes[a].items.len() {
            app.scenes[a].items[i].item.move_up();
            app.scenes[a].items.swap(i, i - 1);
            app.selected = i - 1;
        }
    });
    on!(on_move_down, |app| {
        let a = app.active; let i = app.selected;
        if i + 1 < app.scenes[a].items.len() {
            app.scenes[a].items[i].item.move_down();
            app.scenes[a].items.swap(i, i + 1);
            app.selected = i + 1;
        }
    });
    on!(on_add_source, |app, kind: SharedString| {
        let a = app.active;
        let k = kind.as_str();
        let full = (0.0_f32, 0.0_f32, W as f32, H as f32);
        if k == "display" {
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Display Capture {n}");
            let src = app.engine.create_display_capture(&name);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            item.set_box(full.0, full.1, full.2, full.3);
            app.scenes[a].items.push(ItemModel { name, item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, _source: src });
            app.selected = app.scenes[a].items.len() - 1;
        } else if k == "video" {
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Video Capture {n}");
            let src = app.engine.create_video_capture(&name);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            let (bx, by, bw, bh) = (320.0, 180.0, 640.0, 360.0);
            item.set_box(bx, by, bw, bh);
            app.scenes[a].items.push(ItemModel { name, item, locked: false, bx, by, bw, bh, _source: src });
            app.selected = app.scenes[a].items.len() - 1;
        } else if k == "browser" {
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Browser Source {n}");
            let src = app.engine.create_browser_source(&name, "https://obsproject.com", 1280, 720);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            item.set_box(full.0, full.1, full.2, full.3);
            app.scenes[a].items.push(ItemModel { name, item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, _source: src });
            app.selected = app.scenes[a].items.len() - 1;
        } else if k == "image" {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Images", &["png", "jpg", "jpeg", "bmp", "gif", "webp"])
                .pick_file()
            {
                let p = path.to_string_lossy().to_string();
                let n = app.scenes[a].items.len() + 1;
                let name = format!("Image {n}");
                let src = app.engine.create_image_source(&name, &p);
                let item = app.engine.scene_add(&app.scenes[a].scene, &src);
                let (bx, by, bw, bh) = (240.0, 135.0, 800.0, 450.0);
                item.set_box(bx, by, bw, bh);
                app.scenes[a].items.push(ItemModel { name, item, locked: false, bx, by, bw, bh, _source: src });
                app.selected = app.scenes[a].items.len() - 1;
            }
        } else if k == "color" {
            let color = PALETTE[(app.color_n as usize) % PALETTE.len()];
            app.color_n += 1; let name = format!("Color {}", app.color_n);
            let src = app.engine.create_color_source(&name, color, 480, 320);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            let off = (app.color_n as f32) * 40.0;
            let (bx, by, bw, bh) = (80.0 + off, 80.0 + off, 480.0, 320.0);
            item.set_box(bx, by, bw, bh);
            app.scenes[a].items.push(ItemModel { name, item, locked: false, bx, by, bw, bh, _source: src });
            app.selected = app.scenes[a].items.len() - 1;
        }
        // video/browser/image: plugins not built yet — inert for now.
    });

    let rec_dir_cb = rec_dir.clone();
    on!(on_toggle_record, |app| {
        if let Some(rec) = app.recording.take() { rec.stop(); }
        else {
            let path = format!("{rec_dir_cb}/framdrop_rec_{}.mp4", timestamp());
            if let Ok(rec) = app.engine.start_recording(&path, VIDEO_KBPS) { app.recording = Some(rec); }
        }
    });

    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone();
        ui.on_toggle_stream(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            {
                let mut app = app_rc.borrow_mut();
                if let Some(s) = app.streaming.take() { s.stop(); }
                else {
                    let server = ui.get_rtmp_server().to_string();
                    let key = ui.get_stream_key().to_string();
                    if !key.trim().is_empty() {
                        if let Ok(s) = app.engine.start_streaming(&server, &key, VIDEO_KBPS) { app.streaming = Some(s); }
                    } else { ui.set_show_settings(true); }
                }
            }
            refresh(&ui, &sm, &srm, &app_rc.borrow());
        });
    }

    // Drag-to-move and drag-to-resize (high frequency: update engine + sel props
    // directly, skip the full model rebuild). Locked items are not transformed.
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_nudge_source(move |dx, dy| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            let a = app.active; let s = app.selected;
            if let Some(it) = app.scenes[a].items.get_mut(s) {
                if it.locked { return; }
                it.bx += dx; it.by += dy;
                it.apply_box();
                ui.set_sel_x(it.bx); ui.set_sel_y(it.by);
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_resize_source(move |dw, dh| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            let a = app.active; let s = app.selected;
            if let Some(it) = app.scenes[a].items.get_mut(s) {
                if it.locked { return; }
                it.bw = (it.bw + dw).max(40.0); it.bh = (it.bh + dh).max(40.0);
                it.apply_box();
                ui.set_sel_w(it.bw); ui.set_sel_h(it.bh);
            }
        });
    }

    // --- per-source properties modal ---
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_open_props(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            let a = app.active; let s = app.selected;
            if s >= app.scenes[a].items.len() { return; }
            let src = app.scenes[a].items[s]._source;
            let tid = src.type_id();
            ui.set_prop_type(SharedString::from(tid.as_str()));
            app.prop_key.clear(); app.prop_values.clear();
            match tid.as_str() {
                "browser_source" => ui.set_prop_url(SharedString::from(src.get_string("url").as_str())),
                "image_source" => ui.set_prop_file(SharedString::from(src.get_string("file").as_str())),
                "dshow_input" | "monitor_capture" => {
                    let key = if tid == "dshow_input" { "video_device_id" } else { "monitor_id" };
                    let opts = src.list_options(key);
                    let labels: Vec<SharedString> = opts.iter().map(|(l, _)| SharedString::from(l.as_str())).collect();
                    ui.set_prop_options(std::rc::Rc::new(VecModel::from(labels)).into());
                    let cur = src.get_string(key);
                    let idx = opts.iter().position(|(_, v)| *v == cur).unwrap_or(0);
                    ui.set_prop_index(idx as i32);
                    app.prop_key = key.to_string();
                    app.prop_values = opts.into_iter().map(|(_, v)| v).collect();
                }
                _ => {}
            }
            ui.set_show_props(true);
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_apply_props(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            let a = app.active; let s = app.selected;
            if let Some(it) = app.scenes[a].items.get(s) {
                if it._source.type_id() == "browser_source" {
                    it._source.set_string("url", ui.get_prop_url().as_str());
                }
            }
        });
    }
    {
        let app_rc = app.clone();
        ui.on_pick_prop_option(move |i| {
            let app = app_rc.borrow();
            let a = app.active; let s = app.selected;
            if let (Some(it), Some(v)) = (app.scenes[a].items.get(s), app.prop_values.get(i as usize)) {
                it._source.set_string(&app.prop_key, v);
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_pick_image(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            let a = app.active; let s = app.selected;
            if let Some(it) = app.scenes[a].items.get(s) {
                if it._source.type_id() == "image_source" {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Images", &["png", "jpg", "jpeg", "bmp", "gif", "webp"])
                        .pick_file()
                    {
                        let p = path.to_string_lossy().to_string();
                        it._source.set_string("file", &p);
                        ui.set_prop_file(SharedString::from(p.as_str()));
                    }
                }
            }
        });
    }

    let uiw = ui.as_weak();
    let timer = Timer::default();
    let mut last_gen = 0u64;
    timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
        let lf = frame_arc.lock().unwrap();
        if lf.generation != last_gen && lf.width > 0 {
            last_gen = lf.generation;
            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&lf.rgba, lf.width, lf.height);
            if let Some(ui) = uiw.upgrade() { ui.set_frame(Image::from_rgba8(buf)); ui.set_has_frame(true); }
        }
    });

    // Auto-quit support for screenshots.
    let autoquit = std::env::args().position(|a| a == "--autoquit").and_then(|i| std::env::args().nth(i + 1)).and_then(|s| s.parse::<u64>().ok());
    let aq = Timer::default();
    if let Some(ms) = autoquit { aq.start(TimerMode::SingleShot, Duration::from_millis(ms), || { slint::quit_event_loop().unwrap(); }); }

    ui.run()?;

    drop(aq); drop(timer);
    { let mut a = app.borrow_mut(); a.streaming.take(); a.recording.take(); a.tap.take(); }
    Ok(())
}
