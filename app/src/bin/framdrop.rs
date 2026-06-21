// SPDX-License-Identifier: GPL-2.0-or-later
//! FramDrop — consolidated app (FRAMEDROP matte theme, detailed layout).
//!
//! Wired to the engine: live preview (with a standby state), dynamic scenes
//! (click to switch / add), a source list with per-source visibility (eye) and
//! lock toggles + select highlight, a +/−/▲/▼ toolbar (add via dropdown, remove,
//! reorder), Start/Stop Recording + Streaming, and a Settings modal (Stream key).
//!
//! Honest placeholders (no backend yet): audio meters + dB + mute/gear, the
//! CPU/fps/dropped status stats, and source types we haven't built plugins for
//! (Browser / Image / Text) — those menu items are inert for now.
//! Icons are drawn as vector Paths (no font-glyph dependency).
//!
//! Run via scripts/run-framdrop.ps1.

// In release builds, link as a Windows GUI app so launching the installed exe
// does NOT pop up a console window. Debug builds keep the console so OBS log
// output is visible during development (run-framdrop.ps1).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use framdrop_engine::{EncoderConfig, Engine, FrameTap, Preview, PreviewState, Recorder, ReplayBuffer, Scene, SceneItem, Source, Streamer, Transition, VideoConfig, Volmeter};
use serde::{Deserialize, Serialize};
use slint::{Image, Model, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};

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
    import { LineEdit, ComboBox, CheckBox, ScrollView } from "std-widgets.slint";

    export global Theme {
        out property <color> bg-base: #090909;
        out property <color> bg-panel: #121212;
        out property <color> bg-card: #171717;
        out property <color> bg-row: #1e1e1e;
        out property <color> border-panel: #222222;
        out property <color> emerald-main: #00d68f;
        out property <color> active-item: #12251d;
        out property <color> slider-blue: #4db8ff;
        out property <color> text-main: #e0e0e0;
        out property <color> text-muted: #808080;
    }

    struct SceneRow { name: string, active: bool }
    struct SourceRow { name: string, visible: bool, locked: bool, selected: bool }
    struct AudioRow { name: string, muted: bool, volume: float }
    // kind: 0=float, 1=int, 2=bool, 3=list
    struct PropRow { key: string, label: string, kind: int, value: float, min: float, max: float, step: float, options: [string], suffix: string, value-text: string }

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

    // A custom horizontal slider (track + fill + thumb) so it can take the brand
    // colors (blue for audio, green for filters). `pos` mirrors the bound value
    // but drives the thumb locally while dragging for a responsive feel.
    component HSlider inherits Rectangle {
        in property <float> minimum: 0;
        in property <float> maximum: 100;
        in property <float> value;
        in property <brush> fill: Theme.slider-blue;
        callback changed(float);
        in-out property <float> pos: root.value;
        property <float> frac: root.maximum > root.minimum
            ? clamp((root.pos - root.minimum) / (root.maximum - root.minimum), 0, 1) : 0;
        height: 16px;
        Rectangle {
            y: (parent.height - 5px) / 2; height: 5px; width: 100%;
            background: #222222; border-radius: 2.5px;
            Rectangle {
                x: 0; y: 0; height: 100%; width: parent.width * root.frac;
                background: root.fill; border-radius: 2.5px;
            }
        }
        Rectangle {
            width: 14px; height: 14px; border-radius: 7px;
            background: root.fill; border-width: 2px; border-color: #000000;
            y: (parent.height - 14px) / 2;
            x: (root.width - 14px) * root.frac;
        }
        ta := TouchArea {
            property <bool> down;
            pointer-event(e) => {
                if (e.kind == PointerEventKind.down) { self.down = true; root.apply-x(self.mouse-x); }
                if (e.kind == PointerEventKind.up) { self.down = false; }
            }
            moved => { if (self.down) { root.apply-x(self.mouse-x); } }
        }
        function apply-x(mx: length) {
            root.pos = clamp(root.minimum + (mx / root.width) * (root.maximum - root.minimum),
                root.minimum, root.maximum);
            root.changed(root.pos);
        }
    }

    // A labelled settings row: right-aligned label + a control (passed as child).
    component SettingField inherits HorizontalLayout {
        in property <string> label;
        spacing: 14px;
        Text { text: root.label; width: 150px; color: Theme.text-main; font-size: 12px; horizontal-alignment: right; vertical-alignment: center; }
        @children
    }

    // A section heading inside a settings tab.
    component SettingHead inherits Rectangle {
        in property <string> label;
        height: 30px;
        Text { x: 0; text: root.label; color: Theme.emerald-main; font-size: 11px; font-weight: 700; letter-spacing: 1px; vertical-alignment: bottom; }
        Rectangle { y: parent.height - 1px; height: 1px; background: Theme.border-panel; }
    }

    export component AppWindow inherits Window {
        in property <image> frame;
        in property <bool> has-frame;
        in property <[SceneRow]> scenes;
        in property <[SourceRow]> sources;
        in property <string> active-scene-name;
        in property <bool> recording;
        in property <bool> streaming;
        // True while the live stream is retrying a dropped connection.
        in property <bool> reconnecting: false;
        // True while a stopped recording/stream is still flushing to disk/RTMP.
        in property <bool> finalizing: false;
        in property <string> stat-rec;
        in property <string> stat-live;
        // Live status-bar readouts (program fps, render lag, dropped-frame %, bitrate).
        in property <string> stat-fps: "0.00 fps";
        in property <string> stat-dropped: "Dropped: 0 (0.0%)";
        in property <string> stat-bitrate: "kb/s: 0";
        in property <bool> stat-dropped-warn: false;
        // Transient toast/banner (start/stop errors, reconnect notices).
        in-out property <string> toast-msg;
        in property <bool> toast-error: false;
        in-out property <string> rtmp-server;
        in-out property <string> stream-key;
        // Selected source transform box (canvas coords) for the preview overlay.
        in property <bool> has-sel;
        in-out property <float> sel-x;
        in-out property <float> sel-y;
        in-out property <float> sel-w;
        in-out property <float> sel-h;

        // GPU preview (#15): when true, an embedded obs_display child window draws
        // the live program GPU-side over `pv`, so the CPU Image + Slint transform
        // overlay are suppressed. `pv` reports its window-relative geometry (logical
        // px) so Rust can place/resize the child window to match the layout.
        in property <bool> gpu-preview: false;
        out property <length> pv-x: pv.absolute-position.x;
        out property <length> pv-y: pv.absolute-position.y;
        out property <length> pv-w: pv.width;
        out property <length> pv-h: pv.height;
        // Studio-mode PREVIEW pane geometry (the second obs_display child window).
        out property <length> pp-x: pp.absolute-position.x;
        out property <length> pp-y: pp.absolute-position.y;
        out property <length> pp-w: pp.width;
        out property <length> pp-h: pp.height;
        // A Win32 child window always paints on top of the Slint surface ("airspace"),
        // so the child HWND must hide whenever a modal/menu overlaps the preview.
        // The add-source menu now lives inside the sources panel (scrollable) and no
        // longer overlaps the preview, so it is NOT in this list — opening it must not
        // black out the live preview.
        out property <bool> preview-occluded:
            root.show-props || root.show-filter-props || root.show-add-filter
            || root.show-confirm || root.show_settings
            || root.show-add-audio;

        callback switch-scene(int);
        callback add-scene();
        callback delete-scene(int);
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
        // Audio mixer (dynamic). audio-levels animates independently of the rows
        // so the meter updates without disrupting the volume sliders.
        in property <[AudioRow]> audio-sources;
        in property <[float]> audio-levels;
        property <bool> show-add-audio: false;
        callback add-audio(string);
        callback set-audio-volume(int, float);
        callback toggle-audio-mute(int);
        callback remove-audio(int);
        callback open-audio-props(int);
        // Audio monitoring (#9), per-source sync offset + push-to-talk (#10).
        // These edit the source backing the open properties modal (audio sources).
        in-out property <int> prop-monitor: 0;   // 0 off / 1 monitor / 2 monitor+output
        in-out property <int> prop-sync: 0;       // sync offset, ms
        in-out property <bool> prop-ptt: false;   // push-to-talk (hold Right Ctrl)
        callback set-monitoring(int);
        callback set-sync-offset(float);
        callback set-ptt(bool);

        // Studio mode + transitions (#11). Scene switches run through a transition
        // source on the program channel; studio mode defers the swap to "Take".
        in property <bool> studio-mode: false;
        in-out property <int> preview-index: 0;
        in-out property <[string]> transitions: ["Cut", "Fade"];
        in-out property <int> transition-index: 1;
        in-out property <string> transition-ms: "300";
        callback set-studio-mode(bool);
        callback set-transition(int);
        callback set-transition-ms(string);
        callback take-transition();

        // Replay buffer (#13): keep the last N seconds, save a clip on demand.
        in property <bool> replay-active: false;
        callback toggle-replay();
        callback save-replay();

        // Customizable global hotkeys (#12). Each string is the current binding label;
        // hk-listening holds the action id (1..5) currently capturing a new key combo.
        in property <string> hk-stream: "Ctrl + Shift + S";
        in property <string> hk-record: "Ctrl + Shift + R";
        in property <string> hk-mute: "Ctrl + Shift + M";
        in property <string> hk-replay: "Ctrl + Shift + B";
        in property <string> hk-ptt: "RCtrl";
        in property <int> hk-listening: 0;
        in-out property <bool> hotkeys-enabled: true;
        callback rebind-hotkey(int);
        callback set-hotkeys-enabled(bool);
        // Per-source properties modal.
        callback open-props();
        callback apply-props();
        callback pick-prop-option(int);
        callback pick-image();
        callback pick-media();
        callback set-media-loop(bool);
        in-out property <bool> show-props: false;
        in property <string> prop-type;
        in-out property <string> prop-url;
        in-out property <string> prop-text;
        in property <string> prop-file;
        in-out property <bool> prop-loop;
        in property <[string]> prop-options;
        in-out property <int> prop-index;
        in property <[string]> prop-filters;
        callback add-filter(string);
        callback remove-filter(int);
        callback open-filter-props(int);
        // Generic per-filter property editor.
        in-out property <bool> show-filter-props: false;
        in property <string> filter-prop-title;
        in property <[PropRow]> filter-props;
        in property <bool> nvafx-available: false;
        callback set-prop(string, float);
        // Two-pane Filters modal state (managed in Slint).
        in-out property <int> filter-sel: -1;
        property <bool> show-add-filter: false;

        // In-app confirm modal (replaces native dialogs, which can stall the
        // event loop / hide behind the window). `confirm-yes` runs the action.
        in-out property <bool> show-confirm: false;
        in property <string> confirm-msg;
        callback confirm-yes();

        in-out property <bool> show_settings: false;
        property <bool> show_add_menu: false;
        in-out property <string> active_settings_tab: "stream";
        // Output settings (wired to the engine on Apply).
        in-out property <string> video-bitrate: "8000";
        in-out property <string> rec-folder;
        in-out property <[string]> rec-formats: ["mp4", "mkv", "flv", "mov"];
        in-out property <int> rec-format-index: 0;
        in-out property <[string]> stream-services: ["YouTube — RTMPS", "Custom RTMP"];
        in-out property <int> stream-service-index: 0;
        // Output encode settings.
        in-out property <[string]> audio-bitrates: ["96", "128", "160", "192", "256", "320"];
        in-out property <int> audio-bitrate-index: 2;
        in-out property <[string]> encoders: ["Auto (NVENC → x264)", "NVIDIA NVENC H.264", "Software (x264)"];
        in-out property <int> encoder-index: 0;
        in-out property <[string]> rate-controls: ["CBR", "VBR", "CQP"];
        in-out property <int> rate-control-index: 0;
        in-out property <string> keyint-sec: "2";
        in-out property <string> cq-level: "23";
        in-out property <[string]> presets: ["Performance", "Balanced", "Quality", "Max Quality"];
        in-out property <int> preset-index: 2;
        // Video settings.
        in-out property <[string]> resolutions: ["1920 × 1080", "1600 × 900", "1280 × 720", "854 × 480", "640 × 360"];
        in-out property <int> base-res-index: 2;
        in-out property <int> out-res-index: 2;
        in-out property <[string]> fps-options: ["30", "48", "60"];
        in-out property <int> fps-index: 2;
        in-out property <[string]> downscales: ["None", "Bilinear", "Bicubic", "Lanczos", "Area"];
        in-out property <int> downscale-index: 0;
        // Audio settings.
        in-out property <[string]> sample-rates: ["44.1 kHz", "48 kHz"];
        in-out property <int> sample-rate-index: 1;
        in-out property <[string]> channel-options: ["Mono", "Stereo"];
        in-out property <int> channels-index: 1;
        // General app behavior.
        in-out property <bool> auto-record-with-stream: false;
        in-out property <bool> confirm-before-stop: false;
        // Live canvas dims (drive the preview mapping; updated on video reconfig).
        in-out property <float> canvas-w: 1280;
        in-out property <float> canvas-h: 720;
        // Status line shown in the settings footer (errors / confirmations).
        in-out property <string> settings-status;
        callback pick-rec-folder();
        callback apply-settings();

        preferred-width: 1280px;
        preferred-height: 720px;
        min-width: 1000px;
        min-height: 640px;
        title: "FRAMEDROP";
        // Runtime window/taskbar icon (the embedded .exe icon is set in build.rs).
        icon: @image-url("../../assets/icon-256.png");
        background: Theme.bg-base;
        default-font-family: "Inter";

        VerticalLayout {
        // ===================== TOP TITLE BAR =====================
        Rectangle {
            height: 46px; background: Theme.bg-base;
            HorizontalLayout {
                padding-left: 22px; padding-right: 20px; spacing: 0; alignment: start;
                Text { text: "FRAME"; font-size: 17px; font-weight: 800; color: Theme.emerald-main; letter-spacing: 3px; vertical-alignment: center; }
                Text { text: "DROP"; font-size: 17px; font-weight: 800; color: Theme.text-main; letter-spacing: 3px; vertical-alignment: center; }
                Rectangle { horizontal-stretch: 1; }
                if root.streaming : HorizontalLayout {
                    spacing: 6px;
                    Rectangle { width: 8px; height: 8px; border-radius: 4px; background: root.reconnecting ? #e0a060 : Theme.emerald-main; y: (parent.height - 8px)/2; }
                    Text { text: root.reconnecting ? "RECONNECTING…" : "LIVE"; color: root.reconnecting ? #e0a060 : Theme.emerald-main; font-size: 11px; font-weight: 700; letter-spacing: 1px; vertical-alignment: center; }
                }
                if root.recording : HorizontalLayout {
                    spacing: 6px;
                    Rectangle { width: 18px; }
                    Rectangle { width: 8px; height: 8px; border-radius: 4px; background: #e06060; y: (parent.height - 8px)/2; }
                    Text { text: "REC"; color: #e06060; font-size: 11px; font-weight: 700; letter-spacing: 1px; vertical-alignment: center; }
                }
                // Shown after stopping, while the file/stream is still flushing.
                if root.finalizing && !root.recording && !root.streaming : HorizontalLayout {
                    spacing: 6px;
                    Rectangle { width: 18px; }
                    Rectangle { width: 8px; height: 8px; border-radius: 4px; background: #e0a060; y: (parent.height - 8px)/2; }
                    Text { text: "FINALIZING…"; color: #e0a060; font-size: 11px; font-weight: 700; letter-spacing: 1px; vertical-alignment: center; }
                }
            }
        }
        Divider { height: 1px; }
        HorizontalLayout {
            // ===================== LEFT PANEL =====================
            Rectangle {
                width: 260px; background: Theme.bg-panel;
                VerticalLayout {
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
                            property <bool> is-preview: root.studio-mode && i == root.preview-index;
                            height: 38px; border-radius: 3px;
                            background: s.active ? Theme.bg-row : (is-preview ? #1a1712 : transparent);
                            Rectangle { width: 3px; height: parent.height; x: 0; background: s.active ? Theme.emerald-main : (is-preview ? #e0a060 : transparent); }
                            Text { x: 16px; width: parent.width - 80px; overflow: elide; text: s.name; color: s.active ? Theme.emerald-main : (is-preview ? #e0a060 : Theme.text-muted); font-weight: 500; vertical-alignment: center; }
                            srow-ta := TouchArea { clicked => { root.switch-scene(i); } }
                            // PGM / PRE tags when studio mode is active (left of the delete icon).
                            if root.studio-mode && s.active : Text { x: parent.width - 64px; text: "PGM"; color: Theme.emerald-main; font-size: 9px; font-weight: 700; letter-spacing: 1px; vertical-alignment: center; }
                            if is-preview && !s.active : Text { x: parent.width - 62px; text: "PRE"; color: #e0a060; font-size: 9px; font-weight: 700; letter-spacing: 1px; vertical-alignment: center; }
                            // Delete scene (only when more than one scene exists). Always shown
                            // (like the source-row trash) so its own TouchArea doesn't fight the
                            // row's hover state.
                            if root.scenes.length > 1 : IconBtn {
                                x: parent.width - 28px; y: (parent.height - 16px) / 2;
                                cmds: "M4 7h16 M9 7V5h6v2 M6 7l1 13h10l1-13 M10 11v5 M14 11v5"; c: #c0656e;
                                clicked => { root.delete-scene(i); }
                            }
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
                    // Studio-mode PREVIEW pane (#5): the queued scene, editable. Sits to
                    // the left of the program pane; collapses to zero width when studio
                    // mode is off. The obs_display child window is glued to its geometry.
                    pp := Rectangle {
                        visible: root.studio-mode;
                        x: 20px; y: 20px;
                        width: root.studio-mode ? (parent.width - 48px) / 2 : 0px;
                        height: parent.height - 40px;
                        background: #000; border-width: 1px; border-color: Theme.emerald-main; border-radius: 2px; clip: true;
                        Text { x: 7px; y: 5px; text: "PREVIEW"; color: Theme.emerald-main; font-size: 10px; font-weight: 700; letter-spacing: 1px; }
                    }
                    pv := Rectangle {
                        x: root.studio-mode ? (28px + (parent.width - 48px) / 2) : 20px;
                        y: 20px;
                        width: root.studio-mode ? (parent.width - 48px) / 2 : parent.width - 40px;
                        height: parent.height - 40px;
                        background: #000; border-width: 1px; border-color: Theme.border-panel; border-radius: 2px; clip: true;
                        if root.studio-mode : Text { x: 7px; y: 5px; text: "PROGRAM"; color: Theme.text-muted; font-size: 10px; font-weight: 700; letter-spacing: 1px; }
                        // canvas -> preview-pixel mapping (image-fit: contain)
                        property <length> sc: min(self.width / root.canvas-w, self.height / root.canvas-h);
                        property <length> ox: (self.width - root.canvas-w * self.sc) / 2;
                        property <length> oy: (self.height - root.canvas-h * self.sc) / 2;

                        if root.has-frame : Image { source: root.frame; image-fit: contain; width: parent.width; height: parent.height; }
                        if !root.has-frame && !root.gpu-preview : VerticalLayout {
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
                // Studio mode + transition controls (#11).
                Rectangle {
                    height: 42px; background: Theme.bg-base;
                    HorizontalLayout {
                        padding-left: 15px; padding-right: 15px; spacing: 12px; alignment: start;
                        // Studio mode toggle.
                        Rectangle {
                            width: 110px; height: 28px; y: 7px; border-radius: 3px;
                            background: root.studio-mode ? Theme.active-item : Theme.bg-card;
                            border-width: 1px; border-color: root.studio-mode ? Theme.emerald-main : Theme.border-panel;
                            Text { text: "STUDIO MODE"; font-size: 10px; font-weight: 700; letter-spacing: 1px;
                                color: root.studio-mode ? Theme.emerald-main : Theme.text-muted; }
                            TouchArea { clicked => { root.set-studio-mode(!root.studio-mode); } }
                        }
                        Text { text: "Transition"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        ComboBox {
                            width: 96px; y: 7px;
                            model: root.transitions; current-index <=> root.transition-index;
                            selected => { root.set-transition(self.current-index); }
                        }
                        // Fade duration (ms) — only meaningful for non-cut transitions.
                        if root.transition-index != 0 : Rectangle {
                            width: 72px; height: 28px; y: 7px; background: Theme.bg-card; border-radius: 3px;
                            border-width: 1px; border-color: Theme.border-panel;
                            durle := TextInput {
                                width: parent.width - 12px; x: 6px; horizontal-alignment: center;
                                vertical-alignment: center; color: Theme.text-main; font-size: 12px;
                                input-type: number; text: root.transition-ms;
                                // Commit on every edit (not just Enter) so a switch/Take
                                // right after typing uses the new duration, not the old one.
                                edited => { root.transition-ms = self.text; root.set-transition-ms(self.text); }
                                accepted => { root.set-transition-ms(self.text); }
                            }
                        }
                        if root.transition-index != 0 : Text { text: "ms"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Rectangle { horizontal-stretch: 1; }
                        // TAKE: commit the previewed scene to program (studio mode only).
                        if root.studio-mode : Rectangle {
                            width: 96px; height: 28px; y: 7px; border-radius: 3px; background: Theme.emerald-main;
                            Text { text: "TAKE"; color: #000; font-weight: 700; font-size: 11px; letter-spacing: 1px; }
                            TouchArea { clicked => { root.take-transition(); } }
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
                            property <length> scroll-y: 0px;
                            // NOTE: clip lives on `list` (the row container), NOT srcbox, so the
                            // add-source dropdown below can overflow srcbox and stay fully visible.
                            list := Rectangle {
                                clip: true;
                                x: 8px; y: 8px; width: parent.width - 16px; height: parent.height - 16px;
                                // Wheel scrolling: rows are absolute-positioned (so the dragged row can
                                // follow the cursor), which a ScrollView would fight. Instead we offset
                                // every row by srcbox.scroll-y. The wrapping TouchArea catches the wheel
                                // (it bubbles up from the per-row TouchAreas, which don't handle scroll).
                                scroller := TouchArea {
                                    scroll-event(e) => {
                                        srcbox.scroll-y = Math.clamp(srcbox.scroll-y - e.delta-y, 0px,
                                            Math.max(0px, root.sources.length * srcbox.pitch - list.height));
                                        return EventResult.accept;
                                    }
                                for src[i] in root.sources : Rectangle {
                                    height: srcbox.row-h;
                                    width: parent.width;
                                    x: 0;
                                    y: i * srcbox.pitch - srcbox.scroll-y + (i == srcbox.drag-index ? srcbox.drag-dy : 0px);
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
                                } // end scroller TouchArea
                            }
                            // Add-source dropdown. Stays WITHIN the sources panel (scrollable)
                            // so it never overlaps the live preview above — that means the GPU
                            // preview no longer has to hide (no "black screen on add"), and all
                            // nine entries are reachable via the scroll view.
                            if root.show_add_menu : Rectangle {
                                x: parent.width - 230px; y: 4px; width: 220px; height: parent.height - 8px;
                                background: #181818; border-width: 1px; border-color: Theme.border-panel; border-radius: 4px;
                                ScrollView {
                                VerticalLayout {
                                    padding: 6px; spacing: 2px;
                                    for opt in [
                                        { id: "video", label: "Virtual Camera", d: "M3 8h11v8H3z M14 10l6-2v8l-6-2", ok: true },
                                        { id: "browser", label: "Browser Source", d: "M12 3a9 9 0 100 18 9 9 0 000-18z M3 12h18 M12 3c-3 3-3 15 0 18 M12 3c3 3 3 15 0 18", ok: true },
                                        { id: "game", label: "Game Capture", d: "M7 8h10a4 4 0 014 4v0a4 4 0 01-4 4 3 3 0 01-2-1l-1-1H9l-1 1a3 3 0 01-2 1 4 4 0 01-4-4v0a4 4 0 014-4z M7 11v3 M5.5 12.5h3 M15 11.5v.01 M17 13.5v.01", ok: true },
                                        { id: "window", label: "Window Capture", d: "M3 5h18v14H3z M3 9h18 M6 7h.01 M9 7h.01", ok: true },
                                        { id: "display", label: "Display Capture", d: "M3 5h18v12H3z M9 21h6 M12 17v4", ok: true },
                                        { id: "text", label: "Text", d: "M5 6h14 M12 6v12 M9 18h6", ok: true },
                                        { id: "media", label: "Media Source", d: "M4 4h16v16H4z M10 9l5 3-5 3z", ok: true },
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
                }
                Divider { height: 1px; }
                // Status bar
                Rectangle {
                    height: 34px; background: Theme.bg-base;
                    HorizontalLayout {
                        padding-left: 15px; padding-right: 15px; spacing: 22px;
                        Text { text: "REC: " + root.stat-rec; color: root.recording ? #e06060 : Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Text { text: "LIVE: " + root.stat-live; color: root.streaming ? Theme.emerald-main : Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Text { text: root.stat-fps; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Text { text: root.stat-dropped; color: root.stat-dropped-warn ? #e06060 : Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        Rectangle { horizontal-stretch: 1; }
                        Text { text: root.stat-bitrate; color: root.streaming ? Theme.emerald-main : Theme.text-muted; font-size: 11px; font-weight: 600; vertical-alignment: center; }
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
                            padding-left: 15px; padding-right: 10px; spacing: 6px;
                            Text { text: "AUDIO MIXER"; font-size: 11px; font-weight: 700; color: Theme.text-muted; letter-spacing: 1px; vertical-alignment: center; }
                            Rectangle { horizontal-stretch: 1; }
                            IconBtn { cmds: "M12 5V19 M5 12H19"; c: Theme.emerald-main; clicked => { root.show-add-audio = !root.show-add-audio; } }
                        }
                    }
                    Divider { height: 1px; }
                    Rectangle {
                        vertical-stretch: 1; clip: true;
                        VerticalLayout {
                            padding: 12px; spacing: 12px; alignment: start;
                            for a[i] in root.audio-sources : Rectangle {
                                height: 92px; background: Theme.bg-card; border-width: 1px; border-color: Theme.border-panel; border-radius: 8px;
                                VerticalLayout {
                                    padding: 10px; spacing: 8px;
                                    HorizontalLayout {
                                        spacing: 6px;
                                        Text { text: a.name; color: Theme.text-main; font-size: 13px; font-weight: 600; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
                                        IconBtn {
                                            cmds: a.muted
                                                ? "M4 9v6h4l5 4V5L8 9H4z M16 9l5 5 M21 9l-5 5"
                                                : "M4 9v6h4l5 4V5L8 9H4z M16 9.5a3.5 3.5 0 010 5";
                                            c: a.muted ? #c0656e : Theme.emerald-main;
                                            clicked => { root.toggle-audio-mute(i); }
                                        }
                                        IconBtn {
                                            cmds: "M4 7h10 M18 7h2 M4 17h2 M10 17h10 M14 5v4 M6 15v4";
                                            clicked => { root.open-audio-props(i); }
                                        }
                                        IconBtn {
                                            cmds: "M4 7h16 M9 7V5h6v2 M6 7l1 13h10l1-13 M10 11v5 M14 11v5";
                                            c: #c0656e;
                                            clicked => { root.remove-audio(i); }
                                        }
                                    }
                                    HSlider {
                                        minimum: 0; maximum: 100; value: a.volume;
                                        fill: Theme.slider-blue;
                                        changed(v) => { root.set-audio-volume(i, v); }
                                    }
                                    Rectangle {
                                        height: 6px; background: Theme.bg-base; border-radius: 2px; clip: true;
                                        property <float> lvl: a.muted ? 0.0 : root.audio-levels[i];
                                        Rectangle {
                                            width: parent.width * parent.lvl; height: 100%; x: 0;
                                            background: parent.lvl > 0.85 ? #e06060 : (parent.lvl > 0.6 ? #e0a060 : Theme.emerald-main);
                                            border-radius: 2px;
                                            animate width { duration: 70ms; easing: ease-out; }
                                        }
                                    }
                                }
                            }
                            if root.show-add-audio : VerticalLayout {
                                spacing: 4px;
                                Rectangle {
                                    height: 34px; border-radius: 3px; background: Theme.bg-row;
                                    Text { text: "+ Desktop Audio"; color: Theme.text-main; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                                    TouchArea { clicked => { root.add-audio("desktop"); root.show-add-audio = false; } }
                                }
                                Rectangle {
                                    height: 34px; border-radius: 3px; background: Theme.bg-row;
                                    Text { text: "+ Mic / Aux"; color: Theme.text-main; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                                    TouchArea { clicked => { root.add-audio("mic"); root.show-add-audio = false; } }
                                }
                                Rectangle {
                                    height: 34px; border-radius: 3px; background: Theme.bg-row;
                                    Text { text: "+ Application Audio"; color: Theme.text-main; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                                    TouchArea { clicked => { root.add-audio("app"); root.show-add-audio = false; } }
                                }
                            }
                        }
                    }
                    Divider { height: 1px; }
                    // Streaming / recording controls (bottom-right, per design).
                    Rectangle {
                        background: Theme.bg-base;
                        VerticalLayout {
                            padding: 14px; spacing: 10px;
                            Rectangle {
                                height: 44px; border-radius: 3px;
                                background: root.streaming ? #c0392b : Theme.emerald-main;
                                Text { text: root.streaming ? "STOP STREAMING" : "START STREAMING"; color: root.streaming ? Theme.text-main : #000; font-weight: 700; font-size: 12px; letter-spacing: 1px; }
                                TouchArea { clicked => { root.toggle-stream(); } }
                            }
                            Rectangle {
                                height: 44px; border-radius: 3px;
                                background: root.recording ? #c0392b : Theme.bg-row;
                                border-width: root.recording ? 0px : 1px; border-color: Theme.border-panel;
                                Text { text: root.recording ? "STOP RECORDING" : "START RECORDING"; color: Theme.text-main; font-weight: 600; font-size: 12px; letter-spacing: 1px; }
                                TouchArea { clicked => { root.toggle-record(); } }
                            }
                            // Replay buffer (#13): toggle the rolling buffer, save a clip.
                            HorizontalLayout {
                                spacing: 8px; height: 36px;
                                Rectangle {
                                    horizontal-stretch: 1; border-radius: 3px;
                                    background: root.replay-active ? Theme.active-item : Theme.bg-row;
                                    border-width: 1px; border-color: root.replay-active ? Theme.emerald-main : Theme.border-panel;
                                    Text { text: root.replay-active ? "REPLAY ON" : "REPLAY OFF"; font-size: 11px; font-weight: 600; letter-spacing: 1px;
                                        color: root.replay-active ? Theme.emerald-main : Theme.text-muted; }
                                    TouchArea { clicked => { root.toggle-replay(); } }
                                }
                                Rectangle {
                                    width: 110px; border-radius: 3px;
                                    background: root.replay-active ? Theme.emerald-main : Theme.bg-card;
                                    Text { text: "SAVE CLIP"; font-size: 11px; font-weight: 700; letter-spacing: 1px;
                                        color: root.replay-active ? #000 : Theme.text-muted; }
                                    sclip := TouchArea { clicked => { if (root.replay-active) { root.save-replay(); } } }
                                }
                            }
                        }
                    }
                }
            }
        }
        }

        // ===================== CONFIRM MODAL =====================
        if root.show-confirm : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea { clicked => { root.show-confirm = false; } }
            Rectangle {
                width: 360px; height: 168px; background: #161616;
                border-width: 1px; border-color: Theme.border-panel; border-radius: 4px;
                TouchArea {} // swallow clicks so the backdrop doesn't close it
                VerticalLayout {
                    padding: 22px; spacing: 20px;
                    Text {
                        text: root.confirm-msg; color: Theme.text-main; font-size: 15px; font-weight: 600;
                        horizontal-alignment: center; vertical-alignment: center;
                        vertical-stretch: 1; wrap: word-wrap;
                    }
                    HorizontalLayout {
                        spacing: 12px; height: 40px;
                        Rectangle {
                            border-radius: 3px; background: Theme.bg-row;
                            border-width: 1px; border-color: Theme.border-panel; horizontal-stretch: 1;
                            Text { text: "Cancel"; color: Theme.text-main; font-weight: 600; font-size: 12px; }
                            TouchArea { clicked => { root.show-confirm = false; } }
                        }
                        Rectangle {
                            border-radius: 3px; background: #c0392b; horizontal-stretch: 1;
                            Text { text: "Stop"; color: Theme.text-main; font-weight: 700; font-size: 12px; letter-spacing: 1px; }
                            TouchArea { clicked => { root.show-confirm = false; root.confirm-yes(); } }
                        }
                    }
                }
            }
        }

        // ===================== TOAST / BANNER =====================
        // Transient notice (start/stop errors, reconnect). Click ✕ to dismiss;
        // also auto-dismissed by the stats timer after a few seconds.
        if root.toast-msg != "" : Rectangle {
            y: 56px;
            x: (parent.width - self.width) / 2;
            width: min(parent.width - 40px, 520px);
            height: t-txt.preferred-height + 20px;
            background: root.toast-error ? #3a1512 : #161616;
            border-radius: 5px;
            border-width: 1px;
            border-color: root.toast-error ? #c0392b : Theme.border-panel;
            t-txt := Text {
                x: 16px; y: 10px; width: parent.width - 50px;
                text: root.toast-msg;
                color: root.toast-error ? #ef9a92 : Theme.text-main;
                font-size: 12px; font-weight: 600; wrap: word-wrap;
            }
            Rectangle {
                x: parent.width - 26px; y: 7px; width: 18px; height: 18px;
                Text { text: "✕"; color: Theme.text-muted; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                TouchArea { clicked => { root.toast-msg = ""; } }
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
                            if root.prop-type == "text_gdiplus" : VerticalLayout {
                                spacing: 10px;
                                Text { text: "Text"; color: Theme.text-muted; font-size: 12px; }
                                LineEdit { text <=> root.prop-text; }
                                Rectangle {
                                    width: 90px; height: 32px; background: Theme.emerald-main; border-radius: 3px;
                                    Text { text: "Apply"; color: #000; font-weight: 700; }
                                    TouchArea { clicked => { root.apply-props(); } }
                                }
                            }
                            if (root.prop-type == "dshow_input" || root.prop-type == "monitor_capture" || root.prop-type == "window_capture" || root.prop-type == "wasapi_output_capture" || root.prop-type == "wasapi_input_capture" || root.prop-type == "wasapi_process_output_capture" || root.prop-type == "game_capture") : VerticalLayout {
                                spacing: 10px;
                                Text {
                                    text: root.prop-type == "dshow_input" ? "Camera device"
                                        : (root.prop-type == "monitor_capture" ? "Monitor"
                                        : (root.prop-type == "window_capture" ? "Window"
                                        : (root.prop-type == "wasapi_process_output_capture" ? "Application / window"
                                        : (root.prop-type == "game_capture" ? "Game / window" : "Audio device"))));
                                    color: Theme.text-muted; font-size: 12px;
                                }
                                ComboBox {
                                    model: root.prop-options;
                                    current-index <=> root.prop-index;
                                    selected => { root.pick-prop-option(self.current-index); }
                                }
                                if (root.prop-type == "wasapi_output_capture" || root.prop-type == "wasapi_input_capture" || root.prop-type == "wasapi_process_output_capture") : VerticalLayout {
                                    spacing: 8px;
                                    Rectangle { height: 4px; }
                                    HorizontalLayout {
                                        spacing: 10px; alignment: start;
                                        Rectangle {
                                            width: 160px; height: 36px; border-radius: 3px;
                                            background: mf.has-hover ? Theme.bg-row : Theme.bg-card;
                                            border-width: 1px; border-color: Theme.border-panel;
                                            HorizontalLayout {
                                                alignment: center; spacing: 8px;
                                                Ico { y: (parent.height - 16px)/2; commands: "M3 5h18 M6 12h12 M10 19h4"; c: Theme.emerald-main; }
                                                Text { text: "Manage Filters"; color: Theme.text-main; font-size: 12px; font-weight: 600; vertical-alignment: center; }
                                            }
                                            mf := TouchArea { clicked => { root.filter-sel = -1; root.show-add-filter = false; root.show-filter-props = true; } }
                                        }
                                        if root.prop-filters.length > 0 : Rectangle {
                                            width: 10px; height: 10px; border-radius: 5px; background: Theme.emerald-main; y: 13px;
                                        }
                                    }
                                    Rectangle { height: 4px; }
                                    // Audio monitoring (#9).
                                    Text { text: "Audio Monitoring"; color: Theme.text-muted; font-size: 12px; }
                                    ComboBox {
                                        width: 220px;
                                        model: ["Monitor Off", "Monitor Only", "Monitor + Output"];
                                        current-index <=> root.prop-monitor;
                                        selected => { root.set-monitoring(self.current-index); }
                                    }
                                    Rectangle { height: 4px; }
                                    // Sync offset (#10).
                                    HorizontalLayout {
                                        spacing: 10px;
                                        Text { text: "Sync Offset"; color: Theme.text-muted; font-size: 12px; vertical-alignment: center; horizontal-stretch: 1; }
                                        Text { text: root.prop-sync + " ms"; color: Theme.emerald-main; font-size: 12px; font-weight: 700; vertical-alignment: center; }
                                    }
                                    HSlider {
                                        minimum: -950; maximum: 950; value: root.prop-sync;
                                        fill: Theme.emerald-main;
                                        changed(v) => { root.set-sync-offset(v); }
                                    }
                                    Rectangle { height: 4px; }
                                    // Push-to-talk (#10): hold Right Ctrl to unmute.
                                    CheckBox {
                                        text: "Push-to-talk (hold Right Ctrl)";
                                        checked <=> root.prop-ptt;
                                        toggled => { root.set-ptt(self.checked); }
                                    }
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
                            if root.prop-type == "ffmpeg_source" : VerticalLayout {
                                spacing: 10px;
                                Text { text: "File"; color: Theme.text-muted; font-size: 12px; }
                                Text { text: root.prop-file; color: Theme.text-main; font-size: 11px; wrap: word-wrap; }
                                Rectangle {
                                    width: 110px; height: 32px; background: Theme.bg-row; border-radius: 3px;
                                    Text { text: "Browse..."; color: Theme.text-main; }
                                    TouchArea { clicked => { root.pick-media(); } }
                                }
                                HorizontalLayout {
                                    spacing: 10px; alignment: start;
                                    CheckBox { text: "Loop playback"; checked <=> root.prop-loop; toggled => { root.set-media-loop(self.checked); } }
                                }
                            }
                            if (root.prop-type != "browser_source" && root.prop-type != "text_gdiplus" && root.prop-type != "dshow_input" && root.prop-type != "monitor_capture" && root.prop-type != "window_capture" && root.prop-type != "wasapi_output_capture" && root.prop-type != "wasapi_input_capture" && root.prop-type != "wasapi_process_output_capture" && root.prop-type != "game_capture" && root.prop-type != "image_source" && root.prop-type != "ffmpeg_source") : Text {
                                text: "No editable properties for this source.";
                                color: Theme.text-muted; font-size: 12px;
                            }
                        }
                    }
                }
            }
        }

        // ===================== FILTERS (two-pane: list + properties) =====================
        if root.show-filter-props : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea { clicked => { root.show-filter-props = false; root.show-add-filter = false; } }
            Rectangle {
                width: 780px; height: 540px; background: Theme.bg-panel; border-width: 1px; border-color: Theme.border-panel; border-radius: 6px;
                TouchArea {} // swallow clicks so the backdrop doesn't close it
                VerticalLayout {
                    // ---- header ----
                    Rectangle {
                        height: 50px; background: Theme.bg-base; border-top-left-radius: 6px; border-top-right-radius: 6px;
                        HorizontalLayout {
                            padding-left: 20px; padding-right: 10px; spacing: 10px;
                            Ico { y: (parent.height - 16px)/2; commands: "M3 5h18l-7 8v6l-4 2v-8z"; c: Theme.text-muted; }
                            Text { text: "FILTERS"; font-size: 12px; font-weight: 700; color: Theme.text-main; letter-spacing: 1px; vertical-alignment: center; horizontal-stretch: 1; }
                            Rectangle {
                                width: 28px; height: 28px; y: 11px; border-radius: 4px;
                                hovx := TouchArea { clicked => { root.show-filter-props = false; root.show-add-filter = false; } }
                                background: hovx.has-hover ? #2a2a2a : transparent;
                                Ico { commands: "M6 6l12 12 M18 6l-12 12"; }
                            }
                        }
                    }
                    Divider { height: 1px; }
                    // ---- body: list (left) + properties (right) ----
                    HorizontalLayout {
                        vertical-stretch: 1;
                        // LEFT: applied-filters list
                        Rectangle {
                            width: 250px; background: #0c0c0c;
                            VerticalLayout {
                                Rectangle {
                                    height: 38px;
                                    HorizontalLayout {
                                        padding-left: 14px; padding-right: 8px; spacing: 4px;
                                        Text { text: "EFFECT FILTERS"; font-size: 10px; font-weight: 700; color: Theme.text-muted; letter-spacing: 1px; vertical-alignment: center; horizontal-stretch: 1; }
                                        IconBtn { cmds: "M12 5V19 M5 12H19"; c: Theme.emerald-main; clicked => { root.show-add-filter = !root.show-add-filter; } }
                                        IconBtn { cmds: "M5 12H19"; clicked => { if (root.filter-sel >= 0) { root.remove-filter(root.filter-sel); root.filter-sel = -1; } } }
                                    }
                                }
                                Divider { height: 1px; }
                                // add-filter menu
                                if root.show-add-filter : VerticalLayout {
                                    padding: 8px; spacing: 4px;
                                    for opt in [
                                        { id: "noise_suppress_filter", label: "Noise Suppression" },
                                        { id: "gain_filter", label: "Gain" },
                                        { id: "noise_gate_filter", label: "Noise Gate" },
                                        { id: "compressor_filter", label: "Compressor" },
                                        { id: "limiter_filter", label: "Limiter" },
                                    ] : Rectangle {
                                        height: 30px; border-radius: 3px;
                                        background: adta.has-hover ? Theme.bg-row : transparent;
                                        Text { x: 10px; text: "+ " + opt.label; color: Theme.text-main; font-size: 12px; vertical-alignment: center; }
                                        adta := TouchArea { clicked => {
                                            root.add-filter(opt.id);
                                            root.show-add-filter = false;
                                            root.filter-sel = root.prop-filters.length - 1;
                                            root.open-filter-props(root.filter-sel);
                                        } }
                                    }
                                    if root.nvafx-available : Rectangle {
                                        height: 30px; border-radius: 3px; background: nvta.has-hover ? #14361f : transparent; border-width: 1px; border-color: Theme.emerald-main;
                                        Text { x: 10px; text: "+ NVIDIA Noise Removal"; color: Theme.emerald-main; font-size: 11px; font-weight: 600; vertical-alignment: center; }
                                        nvta := TouchArea { clicked => {
                                            root.add-filter("nvidia_audiofx_filter");
                                            root.show-add-filter = false;
                                            root.filter-sel = root.prop-filters.length - 1;
                                            root.open-filter-props(root.filter-sel);
                                        } }
                                    }
                                    Divider { height: 1px; }
                                }
                                ScrollView {
                                    VerticalLayout {
                                        padding: 8px; spacing: 3px; alignment: start;
                                        for f[i] in root.prop-filters : Rectangle {
                                            height: 36px; border-radius: 3px;
                                            background: i == root.filter-sel ? Theme.active-item : (frowta.has-hover ? Theme.bg-row : transparent);
                                            Rectangle { width: 3px; height: parent.height; x: 0; background: i == root.filter-sel ? Theme.emerald-main : transparent; }
                                            HorizontalLayout {
                                                padding-left: 12px; padding-right: 10px; spacing: 8px;
                                                Ico { y: (parent.height - 14px)/2; width: 14px; height: 14px; commands: "M3 5h18l-7 8v6l-4 2v-8z"; c: i == root.filter-sel ? Theme.emerald-main : Theme.text-muted; }
                                                Text { text: f; color: i == root.filter-sel ? Theme.emerald-main : Theme.text-main; font-size: 12px; font-weight: 500; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
                                            }
                                            frowta := TouchArea { clicked => { root.filter-sel = i; root.open-filter-props(i); } }
                                        }
                                        if root.prop-filters.length == 0 : Text {
                                            x: 12px; text: "No filters yet.\nClick + to add one.";
                                            color: Theme.text-muted; font-size: 11px; wrap: word-wrap;
                                        }
                                    }
                                }
                            }
                        }
                        Divider { width: 1px; }
                        // RIGHT: selected filter's properties
                        Rectangle {
                            horizontal-stretch: 1; background: Theme.bg-panel;
                            if root.filter-sel < 0 : VerticalLayout {
                                alignment: center; spacing: 10px;
                                Ico { width: 36px; height: 36px; commands: "M3 5h18l-7 8v6l-4 2v-8z"; c: Theme.border-panel; }
                                Text { text: "Select a filter to edit its settings"; color: Theme.text-muted; font-size: 12px; horizontal-alignment: center; }
                            }
                            if root.filter-sel >= 0 : ScrollView {
                                VerticalLayout {
                                    padding: 20px; spacing: 12px; alignment: start;
                                    Text { text: root.filter-prop-title; color: Theme.emerald-main; font-size: 12px; font-weight: 700; letter-spacing: 1px; }
                                    for p[i] in root.filter-props : Rectangle {
                                        background: Theme.bg-card; border-radius: 6px; border-width: 1px; border-color: Theme.border-panel;
                                        VerticalLayout {
                                            padding: 14px; spacing: 10px;
                                            if p.kind != 2 : HorizontalLayout {
                                                Text { text: p.label; color: Theme.text-main; font-size: 12px; font-weight: 600; horizontal-stretch: 1; vertical-alignment: center; }
                                                if (p.kind == 0 || p.kind == 1) : Rectangle {
                                                    width: vt.preferred-width + 18px; height: 24px; background: Theme.bg-base; border-radius: 4px;
                                                    vt := Text { text: p.value-text; color: Theme.emerald-main; font-size: 12px; font-weight: 700; vertical-alignment: center; horizontal-alignment: center; }
                                                }
                                            }
                                            if (p.kind == 0 || p.kind == 1) : HSlider {
                                                minimum: p.min; maximum: p.max; value: p.value;
                                                fill: Theme.emerald-main;
                                                changed(v) => { root.set-prop(p.key, v); }
                                            }
                                            if p.kind == 2 : CheckBox {
                                                text: p.label; checked: p.value > 0.5;
                                                toggled => { root.set-prop(p.key, self.checked ? 1.0 : 0.0); }
                                            }
                                            if p.kind == 3 : ComboBox {
                                                model: p.options; current-index: p.value;
                                                selected => { root.set-prop(p.key, self.current-index); }
                                            }
                                        }
                                    }
                                    if root.filter-props.length == 0 : Text {
                                        text: "This filter has no adjustable settings.";
                                        color: Theme.text-muted; font-size: 12px;
                                    }
                                }
                            }
                        }
                    }
                    Divider { height: 1px; }
                    // ---- footer ----
                    Rectangle {
                        height: 54px; background: Theme.bg-base; border-bottom-left-radius: 6px; border-bottom-right-radius: 6px;
                        Rectangle {
                            width: 90px; height: 34px; x: parent.width - 106px; y: 10px;
                            background: Theme.emerald-main; border-radius: 3px;
                            Text { text: "Close"; color: #000; font-weight: 700; }
                            TouchArea { clicked => { root.show-filter-props = false; root.show-add-filter = false; } }
                        }
                    }
                }
            }
        }

        // ===================== SETTINGS MODAL (tabbed) =====================
        if root.show_settings : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea { clicked => { root.show_settings = false; } }
            Rectangle {
                width: 800px; height: 600px; background: Theme.bg-panel; border-width: 1px; border-color: Theme.border-panel; border-radius: 6px;
                TouchArea {} // swallow backdrop clicks
                VerticalLayout {
                    // ---- header ----
                    Rectangle {
                        height: 50px; background: Theme.bg-base; border-top-left-radius: 6px; border-top-right-radius: 6px;
                        HorizontalLayout {
                            padding-left: 20px; padding-right: 10px; spacing: 10px;
                            Ico { y: (parent.height - 16px)/2; commands: "M12 9a3 3 0 100 6 3 3 0 000-6z M19 12a7 7 0 00-.1-1.3l2-1.5-2-3.4-2.3 1a7 7 0 00-2.3-1.3l-.3-2.5H10l-.3 2.5a7 7 0 00-2.3 1.3l-2.3-1-2 3.4 2 1.5A7 7 0 005 12c0 .4 0 .9.1 1.3l-2 1.5 2 3.4 2.3-1a7 7 0 002.3 1.3l.3 2.5h4l.3-2.5a7 7 0 002.3-1.3l2.3 1 2-3.4-2-1.5c0-.4.1-.9.1-1.3z"; c: Theme.text-muted; }
                            Text { text: "SETTINGS"; font-size: 12px; font-weight: 700; color: Theme.text-main; letter-spacing: 1px; vertical-alignment: center; horizontal-stretch: 1; }
                            Rectangle {
                                width: 28px; height: 28px; y: 11px; border-radius: 4px;
                                hovs := TouchArea { clicked => { root.show_settings = false; } }
                                background: hovs.has-hover ? #2a2a2a : transparent;
                                Ico { commands: "M6 6l12 12 M18 6l-12 12"; }
                            }
                        }
                    }
                    Divider { height: 1px; }
                    // ---- body: tab rail + content ----
                    HorizontalLayout {
                        vertical-stretch: 1;
                        Rectangle {
                            width: 170px; background: #0c0c0c;
                            VerticalLayout {
                                padding-top: 8px; alignment: start;
                                for tab in [
                                    { id: "general", label: "General" },
                                    { id: "stream", label: "Stream" },
                                    { id: "output", label: "Output" },
                                    { id: "video", label: "Video" },
                                    { id: "audio", label: "Audio" },
                                    { id: "hotkeys", label: "Hotkeys" },
                                ] : Rectangle {
                                    height: 42px;
                                    background: root.active-settings-tab == tab.id ? Theme.bg-card : (tta.has-hover ? #151515 : transparent);
                                    Rectangle { width: 3px; height: parent.height; x: 0; background: root.active-settings-tab == tab.id ? Theme.emerald-main : transparent; }
                                    Text { x: 22px; text: tab.label; color: root.active-settings-tab == tab.id ? Theme.text-main : Theme.text-muted; font-size: 13px; vertical-alignment: center; }
                                    tta := TouchArea { clicked => { root.active-settings-tab = tab.id; } }
                                }
                            }
                        }
                        Divider { width: 1px; }
                        Rectangle {
                            horizontal-stretch: 1; background: Theme.bg-panel;
                            ScrollView {
                                VerticalLayout {
                                    padding: 24px; spacing: 14px; alignment: start;
                                    // ----- GENERAL -----
                                    if root.active-settings-tab == "general" : VerticalLayout {
                                        spacing: 14px;
                                        SettingHead { label: "GENERAL"; }
                                        SettingField {
                                            label: "On Go Live";
                                            CheckBox { text: "Start recording automatically"; checked <=> root.auto-record-with-stream; }
                                        }
                                        SettingField {
                                            label: "Safety";
                                            CheckBox { text: "Confirm before stopping stream / recording"; checked <=> root.confirm-before-stop; }
                                        }
                                        Rectangle { height: 2px; }
                                        Text { text: "FramDrop · libobs engine. Settings are saved to your user config folder and restored on the next launch."; color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                    }
                                    // ----- STREAM -----
                                    if root.active-settings-tab == "stream" : VerticalLayout {
                                        spacing: 14px;
                                        SettingHead { label: "STREAM"; }
                                        SettingField {
                                            label: "Service";
                                            ComboBox { horizontal-stretch: 1; model: root.stream-services; current-index <=> root.stream-service-index; }
                                        }
                                        SettingField {
                                            label: "Server URL";
                                            LineEdit { horizontal-stretch: 1; text <=> root.rtmp-server; }
                                        }
                                        SettingField {
                                            label: "Stream Key";
                                            LineEdit { horizontal-stretch: 1; text <=> root.stream-key; input-type: password; }
                                        }
                                        Rectangle { height: 2px; }
                                        Text { text: "Get the key from YouTube Studio → Go Live → Stream settings."; color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                    }
                                    // ----- OUTPUT -----
                                    if root.active-settings-tab == "output" : VerticalLayout {
                                        spacing: 14px;
                                        SettingHead { label: "ENCODER"; }
                                        SettingField {
                                            label: "Video Encoder";
                                            ComboBox { horizontal-stretch: 1; model: root.encoders; current-index <=> root.encoder-index; }
                                        }
                                        SettingField {
                                            label: "Rate Control";
                                            ComboBox { horizontal-stretch: 1; model: root.rate-controls; current-index <=> root.rate-control-index; }
                                        }
                                        SettingField {
                                            label: "Video Bitrate";
                                            HorizontalLayout {
                                                horizontal-stretch: 1; spacing: 8px;
                                                LineEdit { horizontal-stretch: 1; text <=> root.video-bitrate; input-type: number; enabled: root.rate-control-index != 2; }
                                                Text { text: "Kbps"; color: Theme.text-muted; font-size: 12px; vertical-alignment: center; }
                                            }
                                        }
                                        SettingField {
                                            label: "CQ Level";
                                            HorizontalLayout {
                                                horizontal-stretch: 1; spacing: 8px;
                                                LineEdit { horizontal-stretch: 1; text <=> root.cq-level; input-type: number; enabled: root.rate-control-index == 2; }
                                                Text { text: "(used for CQP — lower = higher quality)"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                                            }
                                        }
                                        SettingField {
                                            label: "Quality Preset";
                                            ComboBox { horizontal-stretch: 1; model: root.presets; current-index <=> root.preset-index; }
                                        }
                                        SettingField {
                                            label: "Keyframe Interval";
                                            HorizontalLayout {
                                                horizontal-stretch: 1; spacing: 8px;
                                                LineEdit { horizontal-stretch: 1; text <=> root.keyint-sec; input-type: number; }
                                                Text { text: "seconds (0 = auto)"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                                            }
                                        }
                                        SettingField {
                                            label: "Audio Bitrate";
                                            HorizontalLayout {
                                                horizontal-stretch: 1; spacing: 8px;
                                                ComboBox { horizontal-stretch: 1; model: root.audio-bitrates; current-index <=> root.audio-bitrate-index; }
                                                Text { text: "Kbps (AAC)"; color: Theme.text-muted; font-size: 12px; vertical-alignment: center; }
                                            }
                                        }
                                        SettingHead { label: "RECORDING"; }
                                        SettingField {
                                            label: "Folder";
                                            HorizontalLayout {
                                                horizontal-stretch: 1; spacing: 8px;
                                                Rectangle {
                                                    horizontal-stretch: 1; height: 32px; background: #0c0c0c; border-width: 1px; border-color: Theme.border-panel; border-radius: 3px; clip: true;
                                                    Text { x: 10px; width: parent.width - 20px; text: root.rec-folder; color: Theme.text-main; font-size: 11px; vertical-alignment: center; overflow: elide; }
                                                }
                                                Rectangle {
                                                    width: 84px; height: 32px; background: brs.has-hover ? Theme.bg-row : Theme.bg-card; border-radius: 3px; border-width: 1px; border-color: Theme.border-panel;
                                                    Text { text: "Browse"; color: Theme.text-main; font-size: 11px; }
                                                    brs := TouchArea { clicked => { root.pick-rec-folder(); } }
                                                }
                                            }
                                        }
                                        SettingField {
                                            label: "Format";
                                            ComboBox { horizontal-stretch: 1; model: root.rec-formats; current-index <=> root.rec-format-index; }
                                        }
                                    }
                                    // ----- VIDEO -----
                                    if root.active-settings-tab == "video" : VerticalLayout {
                                        spacing: 14px;
                                        SettingHead { label: "VIDEO"; }
                                        SettingField {
                                            label: "Base (Canvas) Resolution";
                                            ComboBox { horizontal-stretch: 1; model: root.resolutions; current-index <=> root.base-res-index; }
                                        }
                                        SettingField {
                                            label: "Output (Scaled) Resolution";
                                            ComboBox { horizontal-stretch: 1; model: root.resolutions; current-index <=> root.out-res-index; }
                                        }
                                        SettingField {
                                            label: "Downscale Filter";
                                            ComboBox { horizontal-stretch: 1; model: root.downscales; current-index <=> root.downscale-index; }
                                        }
                                        SettingField {
                                            label: "FPS";
                                            ComboBox { horizontal-stretch: 1; model: root.fps-options; current-index <=> root.fps-index; }
                                        }
                                        Rectangle { height: 2px; }
                                        Text { text: "Video changes apply only while you are not streaming or recording."; color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                    }
                                    // ----- AUDIO -----
                                    if root.active-settings-tab == "audio" : VerticalLayout {
                                        spacing: 14px;
                                        SettingHead { label: "AUDIO"; }
                                        SettingField {
                                            label: "Sample Rate";
                                            ComboBox { horizontal-stretch: 1; model: root.sample-rates; current-index <=> root.sample-rate-index; }
                                        }
                                        SettingField {
                                            label: "Channels";
                                            ComboBox { horizontal-stretch: 1; model: root.channel-options; current-index <=> root.channels-index; }
                                        }
                                        Rectangle { height: 2px; }
                                        Text { text: "Audio changes apply only while idle. Add/remove devices and set per-device volume, mute and filters in the mixer panel on the right."; color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                    }
                                    // ----- HOTKEYS -----
                                    if root.active-settings-tab == "hotkeys" : VerticalLayout {
                                        spacing: 10px;
                                        SettingHead { label: "GLOBAL HOTKEYS"; }
                                        CheckBox {
                                            text: "Enable global hotkeys";
                                            checked <=> root.hotkeys-enabled;
                                            toggled => { root.set-hotkeys-enabled(self.checked); }
                                        }
                                        Text { text: "These work system-wide, even when FramDrop is in the background. Click \"Set\" then press the keys you want."; color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                        for hk in [
                                            { k: root.hk-stream, a: "Start / stop streaming", id: 1 },
                                            { k: root.hk-record, a: "Start / stop recording", id: 2 },
                                            { k: root.hk-mute,   a: "Mute / unmute microphone", id: 3 },
                                            { k: root.hk-replay, a: "Save replay clip", id: 4 },
                                            { k: root.hk-ptt,    a: "Push-to-talk (hold)", id: 5 },
                                        ] : hkrow := Rectangle {
                                            property <bool> listening: root.hk-listening == hk.id;
                                            height: 38px; background: Theme.bg-card; border-radius: 6px;
                                            border-width: 1px; border-color: hkrow.listening ? Theme.emerald-main : Theme.border-panel;
                                            HorizontalLayout {
                                                padding-left: 12px; padding-right: 8px; spacing: 10px;
                                                Text { text: hk.a; color: Theme.text-main; font-size: 12px; vertical-alignment: center; horizontal-stretch: 1; }
                                                Rectangle {
                                                    width: kbt.preferred-width + 18px; height: 22px; y: 8px; background: Theme.bg-base; border-radius: 4px;
                                                    kbt := Text {
                                                        text: hkrow.listening ? "Press keys…" : hk.k;
                                                        color: Theme.emerald-main; font-size: 11px; font-weight: 700;
                                                        vertical-alignment: center; horizontal-alignment: center;
                                                    }
                                                }
                                                Rectangle {
                                                    width: 52px; height: 24px; y: 7px; border-radius: 4px;
                                                    background: setbtn.has-hover ? Theme.bg-row : transparent;
                                                    border-width: 1px; border-color: Theme.border-panel;
                                                    Text { text: "Set"; color: Theme.text-main; font-size: 11px; horizontal-alignment: center; vertical-alignment: center; }
                                                    setbtn := TouchArea { clicked => { root.rebind-hotkey(hk.id); } }
                                                }
                                            }
                                        }
                                        Rectangle {
                                            height: 38px; background: Theme.bg-card; border-radius: 6px; border-width: 1px; border-color: Theme.border-panel;
                                            HorizontalLayout {
                                                padding-left: 12px; padding-right: 12px; spacing: 10px;
                                                Text { text: "Switch scene"; color: Theme.text-main; font-size: 12px; vertical-alignment: center; horizontal-stretch: 1; }
                                                Rectangle {
                                                    width: skbt.preferred-width + 18px; height: 22px; y: 8px; background: Theme.bg-base; border-radius: 4px;
                                                    skbt := Text { text: "Ctrl + Shift + 1…9"; color: Theme.text-muted; font-size: 11px; font-weight: 700; vertical-alignment: center; horizontal-alignment: center; }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Divider { height: 1px; }
                    // ---- footer ----
                    Rectangle {
                        height: 56px; background: Theme.bg-base; border-bottom-left-radius: 6px; border-bottom-right-radius: 6px;
                        HorizontalLayout {
                            padding: 12px; spacing: 10px;
                            Text {
                                text: root.settings-status; horizontal-stretch: 1;
                                color: root.settings-status != "" ? #e0a060 : Theme.text-muted;
                                font-size: 11px; vertical-alignment: center; overflow: elide;
                            }
                            Rectangle {
                                width: 90px; height: 32px; border-radius: 3px; border-width: 1px; border-color: Theme.border-panel;
                                background: cta.has-hover ? Theme.bg-row : transparent;
                                Text { text: "Cancel"; color: Theme.text-main; font-size: 12px; }
                                cta := TouchArea { clicked => { root.show_settings = false; } }
                            }
                            Rectangle {
                                width: 90px; height: 32px; border-radius: 3px; border-width: 1px; border-color: Theme.border-panel;
                                background: apt.has-hover ? Theme.bg-row : transparent;
                                Text { text: "Apply"; color: Theme.text-main; font-size: 12px; }
                                apt := TouchArea { clicked => { root.apply-settings(); } }
                            }
                            Rectangle {
                                width: 90px; height: 32px; border-radius: 3px; background: Theme.emerald-main;
                                Text { text: "OK"; color: #000; font-weight: 700; font-size: 12px; }
                                TouchArea { clicked => { root.apply-settings(); root.show_settings = false; } }
                            }
                        }
                    }
                }
            }
        }
    }
}

// Option tables — the combo index in the UI maps into these. Keep in lockstep
// with the matching `[string]` model literals in the Slint markup.
const AUDIO_BITRATES: [i64; 6] = [96, 128, 160, 192, 256, 320];
const ENCODER_IDS: [&str; 3] = ["auto", "nvenc", "x264"];
const RATE_CONTROLS: [&str; 3] = ["CBR", "VBR", "CQP"];
const PRESET_IDS: [&str; 4] = ["performance", "balanced", "quality", "max"];
const REC_FORMATS: [&str; 4] = ["mp4", "mkv", "flv", "mov"];
const RESOLUTIONS: [(u32, u32); 5] = [(1920, 1080), (1600, 900), (1280, 720), (854, 480), (640, 360)];
const FPS_OPTIONS: [u32; 3] = [30, 48, 60];
const DOWNSCALE_IDS: [&str; 5] = ["none", "bilinear", "bicubic", "lanczos", "area"];
const SAMPLE_RATES: [u32; 2] = [44_100, 48_000];
const CHANNEL_IDS: [&str; 2] = ["mono", "stereo"];

/// Clamp a UI combo index into a valid slot of a fixed option table.
fn idx(i: i32, len: usize) -> usize {
    (i.max(0) as usize).min(len.saturating_sub(1))
}

/// Persisted application settings (serialized to the user config folder). Field
/// names map to the Settings modal controls; combo selections are stored as
/// indices into the option tables above.
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Settings {
    service_index: i32,
    rtmp_server: String,
    stream_key: String,
    video_kbps: i64,
    audio_bitrate_index: i32,
    encoder_index: i32,
    rate_control_index: i32,
    cq_level: i64,
    keyint_sec: i64,
    preset_index: i32,
    rec_folder: String,
    rec_format_index: i32,
    base_res_index: i32,
    out_res_index: i32,
    fps_index: i32,
    downscale_index: i32,
    sample_rate_index: i32,
    channels_index: i32,
    auto_record_with_stream: bool,
    confirm_before_stop: bool,
    // Customizable global hotkeys (#12). Missing in old configs → defaults via serde.
    hotkeys: hotkeys::Config,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            service_index: 0,
            rtmp_server: YT_INGEST.to_string(),
            stream_key: String::new(),
            video_kbps: VIDEO_KBPS,
            audio_bitrate_index: 2, // 160
            encoder_index: 0,       // auto
            rate_control_index: 0,  // CBR
            cq_level: 23,
            keyint_sec: 2,
            preset_index: 2, // quality
            rec_folder: String::new(),
            rec_format_index: 0, // mp4
            base_res_index: 2,   // 1280x720
            out_res_index: 2,
            fps_index: 2,       // 60
            downscale_index: 0, // none
            sample_rate_index: 1, // 48 kHz
            channels_index: 1,    // stereo
            auto_record_with_stream: false,
            confirm_before_stop: false,
            hotkeys: hotkeys::Config::default(),
        }
    }
}

impl Settings {
    /// Build the engine EncoderConfig for the current output selections.
    fn encoder_config(&self) -> EncoderConfig {
        EncoderConfig {
            video_kbps: self.video_kbps,
            audio_kbps: AUDIO_BITRATES[idx(self.audio_bitrate_index, AUDIO_BITRATES.len())],
            encoder: ENCODER_IDS[idx(self.encoder_index, ENCODER_IDS.len())].to_string(),
            rate_control: RATE_CONTROLS[idx(self.rate_control_index, RATE_CONTROLS.len())].to_string(),
            cq_level: self.cq_level,
            keyint_sec: self.keyint_sec,
            preset: PRESET_IDS[idx(self.preset_index, PRESET_IDS.len())].to_string(),
        }
    }
    fn base_res(&self) -> (u32, u32) { RESOLUTIONS[idx(self.base_res_index, RESOLUTIONS.len())] }
    fn out_res(&self) -> (u32, u32) { RESOLUTIONS[idx(self.out_res_index, RESOLUTIONS.len())] }
    fn fps(&self) -> u32 { FPS_OPTIONS[idx(self.fps_index, FPS_OPTIONS.len())] }
    fn downscale(&self) -> &'static str { DOWNSCALE_IDS[idx(self.downscale_index, DOWNSCALE_IDS.len())] }
    fn sample_rate(&self) -> u32 { SAMPLE_RATES[idx(self.sample_rate_index, SAMPLE_RATES.len())] }
    fn channels(&self) -> &'static str { CHANNEL_IDS[idx(self.channels_index, CHANNEL_IDS.len())] }
    fn rec_format(&self) -> &'static str { REC_FORMATS[idx(self.rec_format_index, REC_FORMATS.len())] }
}

/// Location of the persisted settings file (`%APPDATA%/FramDrop/config.json`).
fn config_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("FramDrop").join("config.json"))
}

/// Default recording directory: the user's Windows "Videos" folder, falling back
/// to `FRAMDROP_REC_DIR` (dev override) or the current directory.
fn default_rec_dir() -> String {
    dirs::video_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| std::env::var("FRAMDROP_REC_DIR").ok())
        .unwrap_or_else(|| ".".to_string())
}

/// Load persisted settings, falling back to defaults if missing or unreadable.
fn load_settings() -> Settings {
    config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        // Tolerate a UTF-8 BOM from hand-edited files (serde_json rejects it).
        .and_then(|s| serde_json::from_str::<Settings>(s.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// Write settings to the user config folder (best-effort).
fn save_settings(s: &Settings) {
    if let Some(p) = config_path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(j) = serde_json::to_string_pretty(s) {
            let _ = std::fs::write(p, j);
        }
    }
}

// ---------------------------------------------------------------------------
// Scene-collection persistence: the scenes, their sources (type + settings +
// transform + visibility/lock + filters) and the audio mixer. Stored separately
// from app Settings so a corrupt/edited scene file can't take settings down.
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Default)]
struct SavedFilter {
    type_id: String,
    name: String,
    #[serde(default = "empty_json")]
    settings: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct SavedSource {
    type_id: String,
    name: String,
    #[serde(default = "empty_json")]
    settings: String,
    #[serde(default)]
    bx: f32,
    #[serde(default)]
    by: f32,
    #[serde(default)]
    bw: f32,
    #[serde(default)]
    bh: f32,
    #[serde(default = "yes")]
    visible: bool,
    #[serde(default)]
    locked: bool,
    #[serde(default)]
    filters: Vec<SavedFilter>,
    // Name of an auto-added linked audio source (game/window capture, #3), so it can
    // be co-deleted even after a restart. None/absent for normal sources.
    #[serde(default)]
    linked_audio: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct SavedScene {
    name: String,
    #[serde(default)]
    sources: Vec<SavedSource>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct SavedAudio {
    type_id: String,
    name: String,
    channel: u32,
    #[serde(default = "one")]
    volume: f32,
    #[serde(default)]
    muted: bool,
    #[serde(default = "empty_json")]
    settings: String,
    #[serde(default)]
    filters: Vec<SavedFilter>,
    // Tier 3 per-source audio state (not part of obs_data settings).
    #[serde(default)]
    monitor: u8,
    #[serde(default)]
    sync_ms: i64,
    #[serde(default)]
    ptt: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct SceneCollection {
    #[serde(default)]
    scenes: Vec<SavedScene>,
    #[serde(default)]
    active: usize,
    #[serde(default)]
    audio: Vec<SavedAudio>,
    // Canvas size the source boxes were authored against, so positions can be
    // rescaled if the base resolution changed since the collection was saved.
    // Absent (0) in legacy files written before this was tracked.
    #[serde(default)]
    base_w: u32,
    #[serde(default)]
    base_h: u32,
    // Studio mode + transition (#11) workspace state.
    #[serde(default)]
    transition_kind: u8,
    #[serde(default = "default_transition_ms")]
    transition_ms: u32,
    #[serde(default)]
    studio_mode: bool,
}

fn default_transition_ms() -> u32 { 300 }

fn empty_json() -> String { "{}".into() }
fn yes() -> bool { true }
fn one() -> f32 { 1.0 }

/// Location of the persisted scene collection (`%APPDATA%/FramDrop/scenes.json`).
fn scenes_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("FramDrop").join("scenes.json"))
}

/// Load the persisted scene collection, or `None` if missing/unreadable/empty.
fn load_scene_collection() -> Option<SceneCollection> {
    let sc: SceneCollection = scenes_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())?;
    if sc.scenes.is_empty() { None } else { Some(sc) }
}

/// Build a serializable snapshot of the current scenes + audio mixer.
fn capture_scene_collection(app: &App) -> SceneCollection {
    let scenes = app.scenes.iter().map(|sm| SavedScene {
        name: sm.name.clone(),
        sources: sm.items.iter().map(|it| SavedSource {
            type_id: it._source.type_id(),
            name: it.name.clone(),
            settings: it._source.settings_json(),
            bx: it.bx, by: it.by, bw: it.bw, bh: it.bh,
            visible: it.item.is_visible(),
            locked: it.locked,
            filters: it._source.filters_detailed().into_iter().map(|f| SavedFilter {
                type_id: f.type_id, name: f.name, settings: f.settings,
            }).collect(),
            linked_audio: it.linked_audio.clone(),
        }).collect(),
    }).collect();
    let audio = app.audio.iter().map(|a| SavedAudio {
        type_id: a.source.type_id(),
        name: a.name.clone(),
        channel: a.channel,
        volume: a.source.volume(),
        muted: a.source.muted(),
        settings: a.source.settings_json(),
        filters: a.source.filters_detailed().into_iter().map(|f| SavedFilter {
            type_id: f.type_id, name: f.name, settings: f.settings,
        }).collect(),
        monitor: a.source.monitoring_type(),
        sync_ms: a.source.sync_offset_ms(),
        ptt: a.ptt,
    }).collect();
    SceneCollection {
        scenes, active: app.active, audio,
        base_w: app.canvas_w, base_h: app.canvas_h,
        transition_kind: app.transition_kind,
        transition_ms: app.transition_ms,
        studio_mode: app.studio_mode,
    }
}

/// Persist the current scenes + audio mixer (best-effort).
fn save_scene_collection(app: &App) {
    if let Some(p) = scenes_path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(j) = serde_json::to_string_pretty(&capture_scene_collection(app)) {
            let _ = std::fs::write(p, j);
        }
    }
}

/// Push persisted settings into the Settings-modal UI controls (does not touch
/// `rec-folder`, which is initialized from the resolved recording directory).
fn settings_to_ui(ui: &AppWindow, s: &Settings) {
    ui.set_stream_service_index(s.service_index);
    ui.set_rtmp_server(SharedString::from(s.rtmp_server.as_str()));
    ui.set_stream_key(SharedString::from(s.stream_key.as_str()));
    ui.set_video_bitrate(SharedString::from(s.video_kbps.to_string().as_str()));
    ui.set_audio_bitrate_index(s.audio_bitrate_index);
    ui.set_encoder_index(s.encoder_index);
    ui.set_rate_control_index(s.rate_control_index);
    ui.set_cq_level(SharedString::from(s.cq_level.to_string().as_str()));
    ui.set_keyint_sec(SharedString::from(s.keyint_sec.to_string().as_str()));
    ui.set_preset_index(s.preset_index);
    ui.set_rec_format_index(s.rec_format_index);
    ui.set_base_res_index(s.base_res_index);
    ui.set_out_res_index(s.out_res_index);
    ui.set_fps_index(s.fps_index);
    ui.set_downscale_index(s.downscale_index);
    ui.set_sample_rate_index(s.sample_rate_index);
    ui.set_channels_index(s.channels_index);
    ui.set_auto_record_with_stream(s.auto_record_with_stream);
    ui.set_confirm_before_stop(s.confirm_before_stop);
    let (bw, bh) = s.base_res();
    ui.set_canvas_w(bw as f32);
    ui.set_canvas_h(bh as f32);
}

/// Read the current Settings-modal control values back into a Settings struct,
/// clamping the free-text numeric fields to sane ranges.
fn settings_from_ui(ui: &AppWindow) -> Settings {
    Settings {
        service_index: ui.get_stream_service_index(),
        rtmp_server: ui.get_rtmp_server().to_string(),
        stream_key: ui.get_stream_key().to_string(),
        video_kbps: ui.get_video_bitrate().trim().parse::<i64>().unwrap_or(8000).clamp(500, 80_000),
        audio_bitrate_index: ui.get_audio_bitrate_index(),
        encoder_index: ui.get_encoder_index(),
        rate_control_index: ui.get_rate_control_index(),
        cq_level: ui.get_cq_level().trim().parse::<i64>().unwrap_or(23).clamp(0, 51),
        keyint_sec: ui.get_keyint_sec().trim().parse::<i64>().unwrap_or(2).clamp(0, 20),
        preset_index: ui.get_preset_index(),
        rec_folder: ui.get_rec_folder().to_string(),
        rec_format_index: ui.get_rec_format_index(),
        base_res_index: ui.get_base_res_index(),
        out_res_index: ui.get_out_res_index(),
        fps_index: ui.get_fps_index(),
        downscale_index: ui.get_downscale_index(),
        sample_rate_index: ui.get_sample_rate_index(),
        channels_index: ui.get_channels_index(),
        auto_record_with_stream: ui.get_auto_record_with_stream(),
        confirm_before_stop: ui.get_confirm_before_stop(),
        // Preserve the live (separately-edited) hotkey bindings on any settings save.
        hotkeys: hotkeys::config(),
    }
}

/// Push the current hotkey bindings into the Settings-modal display strings.
fn hotkeys_to_ui(ui: &AppWindow) {
    let c = hotkeys::config();
    ui.set_hk_stream(SharedString::from(hotkeys::combo_str(c.stream).as_str()));
    ui.set_hk_record(SharedString::from(hotkeys::combo_str(c.record).as_str()));
    ui.set_hk_mute(SharedString::from(hotkeys::combo_str(c.mute).as_str()));
    ui.set_hk_replay(SharedString::from(hotkeys::combo_str(c.replay).as_str()));
    ui.set_hk_ptt(SharedString::from(hotkeys::vk_name(c.ptt_vk).as_str()));
    ui.set_hotkeys_enabled(c.enabled);
    ui.set_hk_listening(0);
}

struct AudioModel {
    name: String,
    source: Source,
    channel: u32,
    meter: Volmeter,
    // Push-to-talk (#10): when true the source is muted until the PTT key is held.
    ptt: bool,
}

struct ItemModel {
    name: String,
    item: SceneItem,
    locked: bool,
    // Canvas-space transform box (top-left x,y and size w,h).
    bx: f32, by: f32, bw: f32, bh: f32,
    // Name of an audio source auto-added alongside this one (game/window capture, #3),
    // removed from the mixer when this source is deleted. None for normal sources.
    linked_audio: Option<String>,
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
    audio: Vec<AudioModel>,
    // Current properties-modal session: the target source + list-property key/values.
    prop_target: Option<Source>,
    prop_key: String,
    prop_values: Vec<String>,
    prop_filter_ptrs: Vec<usize>,
    prop_filter_names: Vec<String>,
    // Per-filter editor session.
    prop_edit_filter: usize,
    prop_descs: Vec<framdrop_engine::PropDesc>,
    // Output settings (Settings modal → engine).
    enc: EncoderConfig,
    rec_dir: String,
    rec_format: String,
    // General app behavior.
    auto_record: bool,
    confirm_stop: bool,
    // Which output a pending in-app confirm dialog will stop, if accepted.
    pending_stop: Option<PendingStop>,
    // When the current stream/recording started (for the elapsed-time readouts).
    stream_start: Option<Instant>,
    record_start: Option<Instant>,
    // Previous output byte count + sample time, for computing live bitrate.
    last_stream_bytes: u64,
    last_rec_bytes: u64,
    last_bitrate_at: Option<Instant>,
    // When the active toast should auto-dismiss.
    toast_until: Option<Instant>,
    // Whether the live stream is currently reconnecting (for transition detection).
    reconnecting: bool,
    // Live base-canvas size (px). Drives full-canvas source boxes and the
    // preview overlay mapping; updated when the video pipeline is reconfigured.
    canvas_w: u32,
    canvas_h: u32,
    // Studio mode + transitions (#11). Program is fed through `transition`.
    transition: Transition,
    transition_kind: u8, // 0 cut / 1 fade
    transition_ms: u32,
    studio_mode: bool,
    preview_idx: usize,
    // Replay buffer (#13): rolling last-N-seconds, saved to a clip on demand.
    replay: Option<ReplayBuffer>,
    // Zero-copy GPU preview (#15). Present when running the obs_display path; None
    // when the CPU FrameTap fallback is in use (FRAMDROP_CPU_PREVIEW=1). The shared
    // PreviewState feeds the GPU draw + the child-window drag handler.
    preview: Option<Preview>,
    preview_win: Option<gpu_preview::ChildWindow>,
    preview_state: Option<std::sync::Arc<std::sync::Mutex<PreviewState>>>,
    // Studio-mode PREVIEW pane (#5/#11): a second obs_display rendering the queued
    // (preview_idx) scene, shown left of the program pane only while studio mode is on.
    preview_pre: Option<Preview>,
    preview_pre_win: Option<gpu_preview::ChildWindow>,
    preview_pre_state: Option<std::sync::Arc<std::sync::Mutex<PreviewState>>>,
    // The queued (studio) scene that currently holds a "showing" reference so its
    // capture sources produce frames for the PREVIEW pane. None outside studio mode.
    preview_showing: Option<Scene>,
    // Drives the child-window placement/visibility/drag-sync; dropped before the
    // engine (and before `preview`/`preview_win`) at teardown.
    preview_timer: Option<Timer>,
    engine: Engine,
}

#[derive(Clone, Copy)]
enum PendingStop { Record, Stream }

impl App {
    /// Index of the scene the user is currently *editing*. In studio mode that's the
    /// queued PREVIEW scene (`preview_idx`); otherwise it's the live program scene.
    /// All source add/select/transform handlers operate on this scene so studio-mode
    /// edits land on the preview, not the program (#5).
    fn edit_idx(&self) -> usize {
        let i = if self.studio_mode { self.preview_idx } else { self.active };
        i.min(self.scenes.len().saturating_sub(1))
    }

    /// Smallest free global mixer channel (1..=20) not used by an audio source.
    fn free_audio_channel(&self) -> u32 {
        (1..=20u32)
            .find(|ch| !self.audio.iter().any(|a| a.channel == *ch))
            .unwrap_or(1)
    }

    /// Add an application-audio capture to the mixer that follows a freshly-added
    /// game/window capture (#3). `window` (the `[exe]:title:class` token the capture
    /// source uses) is copied onto the audio source so its loopback follows the same
    /// process; an empty token leaves it on the default device until the user picks
    /// one in Properties. The name mirrors the visual source ("<base> Audio").
    fn add_linked_app_audio(&mut self, base_name: &str, window: &str) -> String {
        let ch = self.free_audio_channel();
        let name = format!("{base_name} Audio");
        let src = self.engine.create_app_audio_capture(&name);
        if !window.is_empty() {
            src.set_string("window", window);
        }
        self.engine.set_audio_channel(ch, &src);
        let meter = Volmeter::new(&src);
        self.audio.push(AudioModel { name: name.clone(), source: src, channel: ch, meter, ptt: false });
        name
    }

    /// Remove an audio mixer source by name (used to co-delete a capture's linked
    /// audio, #3). No-op if not found.
    fn remove_audio_named(&mut self, name: &str) {
        if let Some(i) = self.audio.iter().position(|a| a.name == name) {
            let a = self.audio.remove(i);
            self.engine.clear_audio_channel(a.channel);
            self.engine.release_source(&a.source);
        }
    }

    /// Make scene `i` the live program, animating through the transition (an
    /// instant cut when the transition kind is "cut" or duration is 0).
    fn go_to_program(&mut self, i: usize) {
        if i >= self.scenes.len() {
            return;
        }
        self.active = i;
        self.selected = 0;
        let sc = self.scenes[i].scene;
        let ms = if self.transition_kind == 0 { 0 } else { self.transition_ms };
        self.engine.transition_start(&self.transition, &sc, ms);
    }

    /// Move the studio-preview "showing" reference to `scene` (or release it when
    /// None), so the queued scene's capture sources actually capture for the
    /// PREVIEW pane. No-op when the target is unchanged so it's cheap to call often.
    fn set_preview_showing(&mut self, scene: Option<Scene>) {
        let want = scene.map(|s| s.source_ptr());
        let cur = self.preview_showing.map(|s| s.source_ptr());
        if want == cur {
            return;
        }
        if let Some(old) = self.preview_showing.take() {
            old.dec_showing();
        }
        if let Some(new) = scene {
            new.inc_showing();
            self.preview_showing = Some(new);
        }
    }

    /// Re-point the preview showing reference at the currently queued scene while in
    /// studio mode, or drop it otherwise. Call after any studio_mode/preview_idx/scene
    /// list change.
    fn sync_preview_showing(&mut self) {
        let want = if self.studio_mode {
            self.scenes.get(self.preview_idx).map(|s| s.scene)
        } else {
            None
        };
        self.set_preview_showing(want);
    }
}

const PALETTE: [u32; 5] = [0xFF1E90FF, 0xFF59C95A, 0xFFD060E0, 0xFF40D0E0, 0xFF4060F0];

fn timestamp() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// Blocking Yes/No confirmation (used before stopping an active output when the
/// "confirm before stopping" general setting is on).
/// Human-readable readout for a numeric property value (ints render without a
/// decimal, floats with one), plus the OBS unit suffix (e.g. " dB").
fn fmt_prop_val(value: f64, kind: u8, suffix: &str) -> String {
    let num = if kind == 1 {
        format!("{}", value.round() as i64)
    } else {
        format!("{:.1}", value)
    };
    format!("{}{}", num, suffix)
}

/// Build the Slint rows for the filter-properties editor from engine PropDescs.
fn prop_rows(descs: &[framdrop_engine::PropDesc]) -> Vec<PropRow> {
    descs
        .iter()
        .map(|d| PropRow {
            key: SharedString::from(d.key.as_str()),
            label: SharedString::from(d.label.as_str()),
            kind: d.kind as i32,
            value: d.value as f32,
            min: d.min as f32,
            max: d.max as f32,
            step: (if d.step > 0.0 { d.step } else { 1.0 }) as f32,
            options: std::rc::Rc::new(VecModel::from(
                d.options.iter().map(|o| SharedString::from(o.as_str())).collect::<Vec<_>>(),
            ))
            .into(),
            suffix: SharedString::from(d.suffix.as_str()),
            value_text: SharedString::from(fmt_prop_val(d.value, d.kind, &d.suffix).as_str()),
        })
        .collect()
}

/// Refresh the filter list in the props modal from the current target source.
fn set_filters(app: &mut App, filters_m: &VecModel<SharedString>) {
    if let Some(src) = app.prop_target {
        let filters = src.list_filters();
        filters_m.set_vec(
            filters.iter().map(|(n, _)| SharedString::from(n.as_str())).collect::<Vec<_>>(),
        );
        app.prop_filter_names = filters.iter().map(|(n, _)| n.clone()).collect();
        app.prop_filter_ptrs = filters.into_iter().map(|(_, p)| p).collect();
    } else {
        filters_m.set_vec(Vec::new());
        app.prop_filter_ptrs.clear();
        app.prop_filter_names.clear();
    }
}

/// Populate the Properties modal for `src` (scene source or audio source).
fn populate_props(ui: &AppWindow, app: &mut App, src: Source, filters_m: &VecModel<SharedString>) {
    let tid = src.type_id();
    ui.set_prop_type(SharedString::from(tid.as_str()));
    app.prop_key.clear();
    app.prop_values.clear();
    app.prop_target = Some(src);
    match tid.as_str() {
        "browser_source" => ui.set_prop_url(SharedString::from(src.get_string("url").as_str())),
        "text_gdiplus" => ui.set_prop_text(SharedString::from(src.get_string("text").as_str())),
        "image_source" => ui.set_prop_file(SharedString::from(src.get_string("file").as_str())),
        "ffmpeg_source" => {
            ui.set_prop_file(SharedString::from(src.get_string("local_file").as_str()));
            ui.set_prop_loop(src.get_bool("looping"));
        }
        "dshow_input" | "monitor_capture" | "window_capture" | "wasapi_output_capture" | "wasapi_input_capture" | "wasapi_process_output_capture" => {
            let key = match tid.as_str() {
                "dshow_input" => "video_device_id",
                "monitor_capture" => "monitor_id",
                "window_capture" | "wasapi_process_output_capture" => "window",
                _ => "device_id", // wasapi device capture
            };
            let opts = src.list_options(key);
            let labels: Vec<SharedString> = opts.iter().map(|(l, _)| SharedString::from(l.as_str())).collect();
            ui.set_prop_options(std::rc::Rc::new(VecModel::from(labels)).into());
            let cur = src.get_string(key);
            let idx = opts.iter().position(|(_, v)| *v == cur).unwrap_or(0);
            ui.set_prop_index(idx as i32);
            app.prop_key = key.to_string();
            app.prop_values = opts.into_iter().map(|(_, v)| v).collect();
        }
        "game_capture" => {
            // Index 0 is a synthetic "any fullscreen game" entry (value ""),
            // followed by the real window list. The empty value is the signal
            // in `on_pick_prop_option` to flip back to any_fullscreen mode.
            let mut opts: Vec<(String, String)> =
                vec![("[ Any fullscreen game ]".to_string(), String::new())];
            opts.extend(src.list_options("window"));
            let labels: Vec<SharedString> = opts.iter().map(|(l, _)| SharedString::from(l.as_str())).collect();
            ui.set_prop_options(std::rc::Rc::new(VecModel::from(labels)).into());
            // Current selection: 0 unless we're in window mode with a known window.
            let idx = if src.get_string("capture_mode") == "window" {
                let cur = src.get_string("window");
                opts.iter().position(|(_, v)| *v == cur && !v.is_empty()).unwrap_or(0)
            } else {
                0
            };
            ui.set_prop_index(idx as i32);
            app.prop_key = "window".to_string();
            app.prop_values = opts.into_iter().map(|(_, v)| v).collect();
        }
        _ => {}
    }
    // Audio sources get monitoring (#9), sync offset + push-to-talk (#10) controls.
    if tid == "wasapi_output_capture" || tid == "wasapi_input_capture" || tid == "wasapi_process_output_capture" {
        ui.set_prop_monitor(src.monitoring_type() as i32);
        ui.set_prop_sync(src.sync_offset_ms() as i32);
        let raw = src.as_raw();
        let ptt = app.audio.iter().find(|a| a.source.as_raw() == raw).map(|a| a.ptt).unwrap_or(false);
        ui.set_prop_ptt(ptt);
    }
    set_filters(app, filters_m);
    ui.set_show_props(true);
}

/// Show a transient banner. `error` styles it red and gives it a longer dwell;
/// the stats timer clears it once `App::toast_until` elapses (or the user ✕s it).
fn show_toast(ui: &AppWindow, app: &mut App, msg: &str, error: bool) {
    ui.set_toast_msg(SharedString::from(msg));
    ui.set_toast_error(error);
    let secs = if error { 8 } else { 4 };
    app.toast_until = Some(Instant::now() + Duration::from_secs(secs));
}

/// Format a duration as H:MM:SS (e.g. "1:04:09" or "0:00:07").
fn fmt_elapsed(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

fn refresh(
    ui: &AppWindow,
    scenes_m: &VecModel<SceneRow>,
    sources_m: &VecModel<SourceRow>,
    audio_m: &VecModel<AudioRow>,
    app: &App,
) {
    audio_m.set_vec(app.audio.iter().map(|a| AudioRow {
        name: SharedString::from(a.name.as_str()),
        muted: a.source.muted(),
        volume: a.source.volume() * 100.0,
    }).collect::<Vec<_>>());
    scenes_m.set_vec(app.scenes.iter().enumerate().map(|(i, s)| SceneRow {
        name: SharedString::from(s.name.as_str()), active: i == app.active,
    }).collect::<Vec<_>>());
    // The sources panel + selection follow the scene being *edited* (the queued
    // PREVIEW scene in studio mode, else the live program scene) — see App::edit_idx.
    let edit = app.edit_idx();
    sources_m.set_vec(app.scenes[edit].items.iter().enumerate().map(|(i, it)| SourceRow {
        name: SharedString::from(it.name.as_str()),
        visible: it.item.is_visible(),
        locked: it.locked,
        selected: i == app.selected,
    }).collect::<Vec<_>>());
    let items = &app.scenes[edit].items;
    let sel = if app.selected < items.len() {
        let it = &items[app.selected];
        ui.set_has_sel(true);
        ui.set_sel_x(it.bx); ui.set_sel_y(it.by); ui.set_sel_w(it.bw); ui.set_sel_h(it.bh);
        Some((it.item.as_raw(), it.locked, (it.bx, it.by, it.bw, it.bh)))
    } else {
        ui.set_has_sel(false);
        None
    };
    // GPU preview (#15) + studio dual preview (#5): mirror the selection/render target
    // into the obs_display states. The *editable* pane shows the selection box; the
    // PROGRAM pane in studio mode shows no box (you edit the preview, not the program).
    // Skip mid-drag so we don't clobber the box the WndProc is actively updating.
    if !gpu_preview::is_dragging() {
        let pre_src = app.scenes[edit].scene.source_ptr();
        if app.studio_mode {
            // Program pane: live program, no selection overlay.
            if let Some(ps) = &app.preview_state {
                let mut s = ps.lock().unwrap();
                s.render_source = 0; s.sel_item = 0; s.sel_box = None;
            }
            // Preview pane: render the queued scene + its selection (editable).
            if let Some(ps) = &app.preview_pre_state {
                let mut s = ps.lock().unwrap();
                s.render_source = pre_src;
                match sel {
                    Some((item, locked, b)) => { s.sel_item = item; s.locked = locked; s.sel_box = Some(b); }
                    None => { s.sel_item = 0; s.sel_box = None; }
                }
            }
        } else {
            // Single program preview, editable (unchanged behavior).
            if let Some(ps) = &app.preview_state {
                let mut s = ps.lock().unwrap();
                s.render_source = 0;
                match sel {
                    Some((item, locked, b)) => { s.sel_item = item; s.locked = locked; s.sel_box = Some(b); }
                    None => { s.sel_item = 0; s.sel_box = None; }
                }
            }
            if let Some(ps) = &app.preview_pre_state {
                let mut s = ps.lock().unwrap();
                s.sel_item = 0; s.sel_box = None;
            }
        }
    }
    // The sources header reflects the scene whose sources are listed (the edit scene).
    ui.set_active_scene_name(SharedString::from(app.scenes[edit].name.as_str()));
    ui.set_studio_mode(app.studio_mode);
    ui.set_preview_index(app.preview_idx.min(app.scenes.len().saturating_sub(1)) as i32);
    ui.set_replay_active(app.replay.is_some());
    ui.set_recording(app.recording.is_some());
    ui.set_streaming(app.streaming.is_some());
    ui.set_stat_rec(SharedString::from(
        app.record_start.map(|t| fmt_elapsed(t.elapsed())).unwrap_or_else(|| "00:00:00".into()).as_str(),
    ));
    ui.set_stat_live(SharedString::from(
        app.stream_start.map(|t| fmt_elapsed(t.elapsed())).unwrap_or_else(|| "00:00:00".into()).as_str(),
    ));
    // A just-stopped output increments the finalizer count synchronously (in Drop),
    // so this shows the "FINALIZING…" badge immediately; the stats timer clears it.
    ui.set_finalizing(framdrop_engine::pending_finalizers() > 0);
}

/// Global hotkeys (#12) + push-to-talk (#10), via a Win32 low-level keyboard
/// hook running on its own thread. The hook posts events into a queue that the
/// UI drains on a timer. Bindings are user-customizable ([`Config`]); the Hotkeys
/// settings tab puts an action into "listening" mode and the next key combo the
/// hook sees is captured as the new binding. Scene switch stays Ctrl+Shift+1..9.
mod hotkeys {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Mutex;
    use std::thread;

    use serde::{Deserialize, Serialize};

    /// A key chord: a virtual-key plus required modifier state.
    #[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
    pub struct Combo {
        pub ctrl: bool,
        pub shift: bool,
        pub alt: bool,
        pub vk: u32,
    }
    impl Combo {
        const fn new(ctrl: bool, shift: bool, alt: bool, vk: u32) -> Combo {
            Combo { ctrl, shift, alt, vk }
        }
    }

    /// The full customizable binding set, persisted in config.json.
    #[derive(Clone, Copy, Serialize, Deserialize)]
    pub struct Config {
        /// Master switch — when false the hook ignores all bindings (and PTT).
        #[serde(default = "default_true")]
        pub enabled: bool,
        pub stream: Combo,
        pub record: Combo,
        pub mute: Combo,
        pub replay: Combo,
        /// Push-to-talk is a single held key (no modifiers).
        pub ptt_vk: u32,
    }
    fn default_true() -> bool { true }
    impl Config {
        pub const fn default_const() -> Config {
            Config {
                enabled: true,
                stream: Combo::new(true, true, false, b'S' as u32),
                record: Combo::new(true, true, false, b'R' as u32),
                mute: Combo::new(true, true, false, b'M' as u32),
                replay: Combo::new(true, true, false, b'B' as u32),
                ptt_vk: VK_RCONTROL as u32,
            }
        }
    }
    impl Default for Config {
        fn default() -> Self {
            Self::default_const()
        }
    }

    // Action ids for the rebinding UI (0 = not listening).
    pub const ACT_STREAM: u32 = 1;
    pub const ACT_RECORD: u32 = 2;
    pub const ACT_MUTE: u32 = 3;
    pub const ACT_REPLAY: u32 = 4;
    pub const ACT_PTT: u32 = 5;

    #[derive(Clone, Copy, PartialEq)]
    pub enum HotEvent {
        ToggleStream,
        ToggleRecord,
        MuteMic,
        SaveReplay,
        Scene(usize),
        PttDown,
        PttUp,
        /// A rebind was captured; the UI should re-read [`config`] + persist.
        Rebound,
    }

    static EVENTS: Mutex<Vec<HotEvent>> = Mutex::new(Vec::new());
    static PTT_ENABLED: AtomicBool = AtomicBool::new(false);
    static PTT_DOWN: AtomicBool = AtomicBool::new(false);
    static CONFIG: Mutex<Config> = Mutex::new(Config::default_const());
    /// Action currently capturing a new binding (0 = none).
    static LISTENING: AtomicU32 = AtomicU32::new(0);

    /// Enable the global push-to-talk key while any source uses PTT.
    pub fn set_ptt_enabled(on: bool) {
        PTT_ENABLED.store(on, Ordering::Relaxed);
    }

    /// Replace the active binding set (called at startup + after a rebind/import).
    pub fn set_config(c: Config) {
        *CONFIG.lock().unwrap() = c;
    }
    /// Current binding set.
    pub fn config() -> Config {
        *CONFIG.lock().unwrap()
    }
    /// Put an action (ACT_*) into capture mode; the next key combo becomes its binding.
    pub fn set_listening(action: u32) {
        LISTENING.store(action, Ordering::Relaxed);
    }

    /// Take and clear all pending hotkey events (called from the UI timer).
    pub fn drain() -> Vec<HotEvent> {
        EVENTS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
    }

    fn push(e: HotEvent) {
        if let Ok(mut q) = EVENTS.lock() {
            q.push(e);
        }
    }

    #[repr(C)]
    struct KbdLlHookStruct {
        vk_code: u32,
        scan_code: u32,
        flags: u32,
        time: u32,
        extra: usize,
    }
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        w: usize,
        l: isize,
        time: u32,
        pt: Point,
    }

    const WH_KEYBOARD_LL: i32 = 13;
    const HC_ACTION: i32 = 0;
    const WM_KEYDOWN: usize = 0x0100;
    const WM_KEYUP: usize = 0x0101;
    const WM_SYSKEYDOWN: usize = 0x0104;
    const WM_SYSKEYUP: usize = 0x0105;
    const VK_RCONTROL: i32 = 0xA3;
    const VK_CONTROL: i32 = 0x11;
    const VK_SHIFT: i32 = 0x10;
    const VK_MENU: i32 = 0x12; // Alt

    /// True for modifier-only keys (can't be the trigger key of an action chord).
    fn is_modifier(vk: u32) -> bool {
        matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
    }

    type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

    #[link(name = "user32")]
    extern "system" {
        fn SetWindowsHookExW(id: i32, func: HookProc, hmod: isize, thread_id: u32) -> isize;
        fn CallNextHookEx(hhk: isize, code: i32, w: usize, l: isize) -> isize;
        fn GetMessageW(msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
        fn GetAsyncKeyState(vk: i32) -> i16;
    }

    unsafe extern "system" fn ll_proc(code: i32, wparam: usize, lparam: isize) -> isize {
        if code == HC_ACTION {
            let kb = &*(lparam as *const KbdLlHookStruct);
            let vk = kb.vk_code;
            let down = wparam == WM_KEYDOWN || wparam == WM_SYSKEYDOWN;
            let up = wparam == WM_KEYUP || wparam == WM_SYSKEYUP;
            let ctrl = (GetAsyncKeyState(VK_CONTROL) as u16 & 0x8000) != 0;
            let shift = (GetAsyncKeyState(VK_SHIFT) as u16 & 0x8000) != 0;
            let alt = (GetAsyncKeyState(VK_MENU) as u16 & 0x8000) != 0;

            // Capture mode: the next key becomes the binding for the listening action.
            let listening = LISTENING.load(Ordering::Relaxed);
            if listening != 0 {
                if down {
                    if listening == ACT_PTT {
                        // PTT accepts any single key, including a modifier (e.g. Right Ctrl).
                        let mut c = config();
                        c.ptt_vk = vk;
                        set_config(c);
                        LISTENING.store(0, Ordering::Relaxed);
                        push(HotEvent::Rebound);
                    } else if !is_modifier(vk) {
                        let combo = Combo { ctrl, shift, alt, vk };
                        let mut c = config();
                        match listening {
                            ACT_STREAM => c.stream = combo,
                            ACT_RECORD => c.record = combo,
                            ACT_MUTE => c.mute = combo,
                            ACT_REPLAY => c.replay = combo,
                            _ => {}
                        }
                        set_config(c);
                        LISTENING.store(0, Ordering::Relaxed);
                        push(HotEvent::Rebound);
                    }
                    // else: a bare modifier — keep listening for the real key.
                }
                return CallNextHookEx(0, code, wparam, lparam);
            }

            let cfg = config();
            // Master switch: when hotkeys are disabled the hook stays installed (so the
            // rebind capture above still works) but fires no actions or PTT.
            if !cfg.enabled {
                return CallNextHookEx(0, code, wparam, lparam);
            }
            // Push-to-talk: hold/release the bound key (edge-triggered, ignores autorepeat).
            if vk == cfg.ptt_vk && PTT_ENABLED.load(Ordering::Relaxed) {
                if down && !PTT_DOWN.swap(true, Ordering::Relaxed) {
                    push(HotEvent::PttDown);
                } else if up && PTT_DOWN.swap(false, Ordering::Relaxed) {
                    push(HotEvent::PttUp);
                }
            }
            if down {
                let cur = Combo { ctrl, shift, alt, vk };
                if cur == cfg.stream {
                    push(HotEvent::ToggleStream);
                } else if cur == cfg.record {
                    push(HotEvent::ToggleRecord);
                } else if cur == cfg.mute {
                    push(HotEvent::MuteMic);
                } else if cur == cfg.replay {
                    push(HotEvent::SaveReplay);
                } else if ctrl && shift && (0x31..=0x39).contains(&vk) {
                    // Scene switch stays fixed at Ctrl+Shift+1..9.
                    push(HotEvent::Scene((vk - 0x31) as usize));
                }
            }
        }
        CallNextHookEx(0, code, wparam, lparam)
    }

    /// Install the keyboard hook on a dedicated thread with its own message pump
    /// (a low-level hook only fires while the installing thread pumps messages).
    pub fn start() {
        thread::spawn(|| unsafe {
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, ll_proc, 0, 0);
            if h == 0 {
                return; // hook unavailable; hotkeys simply won't fire
            }
            let mut msg = Msg { hwnd: 0, message: 0, w: 0, l: 0, time: 0, pt: Point { x: 0, y: 0 } };
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {}
        });
    }

    /// Human-readable label for a virtual-key code (for the settings UI).
    pub fn vk_name(vk: u32) -> String {
        match vk {
            0x41..=0x5A => ((vk as u8) as char).to_string(), // A-Z
            0x30..=0x39 => ((vk as u8) as char).to_string(), // 0-9
            0x70..=0x7B => format!("F{}", vk - 0x6F),         // F1-F12
            0x20 => "Space".into(),
            0x0D => "Enter".into(),
            0x09 => "Tab".into(),
            0x08 => "Backspace".into(),
            0x1B => "Esc".into(),
            0x2D => "Insert".into(),
            0x2E => "Delete".into(),
            0x24 => "Home".into(),
            0x23 => "End".into(),
            0x21 => "PageUp".into(),
            0x22 => "PageDown".into(),
            0x25 => "Left".into(),
            0x26 => "Up".into(),
            0x27 => "Right".into(),
            0x28 => "Down".into(),
            0xA0 => "LShift".into(),
            0xA1 => "RShift".into(),
            0xA2 => "LCtrl".into(),
            0xA3 => "RCtrl".into(),
            0xA4 => "LAlt".into(),
            0xA5 => "RAlt".into(),
            0x11 => "Ctrl".into(),
            0x10 => "Shift".into(),
            0x12 => "Alt".into(),
            _ => format!("Key {vk}"),
        }
    }

    /// "Ctrl + Shift + S" style label for a chord.
    pub fn combo_str(c: Combo) -> String {
        let mut parts: Vec<String> = Vec::new();
        if c.ctrl { parts.push("Ctrl".into()); }
        if c.shift { parts.push("Shift".into()); }
        if c.alt { parts.push("Alt".into()); }
        parts.push(vk_name(c.vk));
        parts.join(" + ")
    }
}

/// Zero-copy GPU preview (#15). libobs renders the live program straight into a
/// native child window via `obs_display` (no CPU readback, no transform drift),
/// embedded over the Slint `pv` rectangle. The child window's WndProc also owns
/// the selection move/resize drag (the Slint TouchArea overlay can't receive input
/// under a native child window), driving the transform live via `apply_box_raw`
/// and flagging the change so the UI can sync the model for persistence.
mod gpu_preview {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use framdrop_engine::PreviewState;

    // Win32 constants.
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
    const WS_CLIPCHILDREN: isize = 0x0200_0000;
    const GWL_STYLE: i32 = -16;
    const CS_HREDRAW: u32 = 0x0002;
    const CS_VREDRAW: u32 = 0x0001;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SW_HIDE: i32 = 0;
    const SW_SHOWNOACTIVATE: i32 = 4;
    const WM_ERASEBKGND: u32 = 0x0014;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const IDC_ARROW: *const u16 = 32512 as *const u16;

    #[repr(C)]
    struct WndClassW {
        style: u32,
        wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
        cls_extra: i32,
        wnd_extra: i32,
        instance: isize,
        icon: isize,
        cursor: isize,
        background: isize,
        menu_name: *const u16,
        class_name: *const u16,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(wc: *const WndClassW) -> u16;
        fn CreateWindowExW(
            ex_style: u32, class: *const u16, name: *const u16, style: u32,
            x: i32, y: i32, w: i32, h: i32, parent: isize, menu: isize, inst: isize, param: *mut c_void,
        ) -> isize;
        fn DefWindowProcW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
        fn DestroyWindow(hwnd: isize) -> i32;
        fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
        fn SetCapture(hwnd: isize) -> isize;
        fn ReleaseCapture() -> i32;
        fn LoadCursorW(inst: isize, name: *const u16) -> isize;
        fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, val: isize) -> isize;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
    }

    /// Raw `*const Mutex<PreviewState>` so the static WndProc can read the live
    /// selection box + viewport mapping. The Arc is owned by the app for the program
    /// lifetime, so the pointer stays valid while the window exists.
    static PV_STATE_PTR: AtomicUsize = AtomicUsize::new(0);
    static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
    /// HWND of the currently editable preview (program pane normally, the studio
    /// PREVIEW pane in studio mode). Mouse drags are ignored on any other child so
    /// clicking the non-editable program pane doesn't move the queued scene's box.
    static INTERACTIVE_HWND: AtomicIsize = AtomicIsize::new(0);

    /// In-flight selection drag. Touched only on the UI thread (WndProc + timers),
    /// so a plain Mutex with no cross-thread ordering concerns suffices.
    struct DragState {
        active: bool,
        resizing: bool,
        last_x: f32,
        last_y: f32,
        bx: f32,
        by: f32,
        bw: f32,
        bh: f32,
        item: usize,
        dirty: bool,
    }
    impl DragState {
        const fn new() -> DragState {
            DragState { active: false, resizing: false, last_x: 0.0, last_y: 0.0,
                bx: 0.0, by: 0.0, bw: 0.0, bh: 0.0, item: 0, dirty: false }
        }
    }
    static DRAG: Mutex<DragState> = Mutex::new(DragState::new());

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Publish the preview state for the WndProc to read (the editable pane's state).
    pub fn set_state_ptr(state: &Arc<Mutex<PreviewState>>) {
        PV_STATE_PTR.store(Arc::as_ptr(state) as usize, Ordering::Release);
    }

    /// Mark which child window is the editable one (drags on others are ignored).
    pub fn set_interactive(hwnd: *mut c_void) {
        INTERACTIVE_HWND.store(hwnd as isize, Ordering::Release);
    }

    /// True while a drag is in progress (so callers don't clobber the live box).
    pub fn is_dragging() -> bool {
        DRAG.lock().unwrap().active
    }

    /// Take the box of the last-changed drag (item raw ptr + canvas-space box), if any,
    /// so the UI can write it back to its model for persistence. Clears the dirty flag.
    pub fn take_drag_commit() -> Option<(usize, f32, f32, f32, f32)> {
        let mut d = DRAG.lock().unwrap();
        if d.dirty {
            d.dirty = false;
            Some((d.item, d.bx, d.by, d.bw, d.bh))
        } else {
            None
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
        match msg {
            // obs_display owns the surface — suppress GDI erase to avoid flicker.
            WM_ERASEBKGND => return 1,
            WM_LBUTTONDOWN => {
                // Only the editable pane responds to drags.
                if hwnd != INTERACTIVE_HWND.load(Ordering::Acquire) {
                    return DefWindowProcW(hwnd, msg, w, l);
                }
                let ptr = PV_STATE_PTR.load(Ordering::Acquire);
                if ptr == 0 {
                    return 0;
                }
                let st = &*(ptr as *const Mutex<PreviewState>);
                let (mx, my) = mouse_xy(l);
                let (view, cw, sel, item, locked) = {
                    let s = st.lock().unwrap();
                    (s.view, s.canvas_w, s.sel_box, s.sel_item, s.locked)
                };
                if locked {
                    return 0;
                }
                let (bx, by, bw, bh) = match sel {
                    Some(b) => b,
                    None => return 0,
                };
                if cw <= 0.0 || view.2 <= 0.0 {
                    return 0;
                }
                let scale = view.2 / cw;
                let cx = (mx - view.0) / scale;
                let cy = (my - view.1) / scale;
                let hs = cw * 0.02; // resize-handle size, matches the GPU-drawn handle
                let on_handle = cx >= bx + bw - hs && cx <= bx + bw && cy >= by + bh - hs && cy <= by + bh;
                let in_box = cx >= bx && cx <= bx + bw && cy >= by && cy <= by + bh;
                if !on_handle && !in_box {
                    return 0;
                }
                {
                    let mut d = DRAG.lock().unwrap();
                    d.active = true;
                    d.resizing = on_handle;
                    d.last_x = mx;
                    d.last_y = my;
                    d.bx = bx;
                    d.by = by;
                    d.bw = bw;
                    d.bh = bh;
                    d.item = item;
                }
                SetCapture(hwnd);
                return 0;
            }
            WM_MOUSEMOVE => {
                let ptr = PV_STATE_PTR.load(Ordering::Acquire);
                if ptr == 0 {
                    return 0;
                }
                let st = &*(ptr as *const Mutex<PreviewState>);
                let (mx, my) = mouse_xy(l);
                let mut d = DRAG.lock().unwrap();
                if !d.active {
                    return 0;
                }
                let (view, cw) = {
                    let s = st.lock().unwrap();
                    (s.view, s.canvas_w)
                };
                if cw <= 0.0 || view.2 <= 0.0 {
                    return 0;
                }
                let scale = view.2 / cw;
                let dcx = (mx - d.last_x) / scale;
                let dcy = (my - d.last_y) / scale;
                d.last_x = mx;
                d.last_y = my;
                if d.resizing {
                    d.bw = (d.bw + dcx).max(40.0);
                    d.bh = (d.bh + dcy).max(40.0);
                } else {
                    d.bx += dcx;
                    d.by += dcy;
                }
                let (bx, by, bw, bh, item) = (d.bx, d.by, d.bw, d.bh, d.item);
                d.dirty = true;
                // Reflect immediately: the GPU-drawn selection box reads sel_box, and
                // apply_box_raw moves the actual scene item so the picture tracks live.
                st.lock().unwrap().sel_box = Some((bx, by, bw, bh));
                framdrop_engine::apply_box_raw(item, bx, by, bw, bh);
                return 0;
            }
            WM_LBUTTONUP => {
                let mut d = DRAG.lock().unwrap();
                if d.active {
                    d.active = false;
                    d.dirty = true;
                    ReleaseCapture();
                }
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }

    fn mouse_xy(l: isize) -> (f32, f32) {
        let x = (l & 0xFFFF) as i16 as f32;
        let y = ((l >> 16) & 0xFFFF) as i16 as f32;
        (x, y)
    }

    /// A native child window obs renders the preview into. Destroys itself on drop.
    pub struct ChildWindow {
        hwnd: isize,
    }
    impl ChildWindow {
        pub fn hwnd(&self) -> *mut c_void {
            self.hwnd as *mut c_void
        }
        pub fn set_geometry(&self, x: i32, y: i32, w: i32, h: i32) {
            unsafe {
                SetWindowPos(self.hwnd, 0, x, y, w.max(1), h.max(1), SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        pub fn set_visible(&self, vis: bool) {
            unsafe {
                ShowWindow(self.hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }
    impl Drop for ChildWindow {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.hwnd);
            }
        }
    }

    /// Create the preview child window parented to `parent` (the Slint window HWND).
    pub fn create_child(parent: *mut c_void, x: i32, y: i32, w: i32, h: i32) -> Option<ChildWindow> {
        unsafe {
            let parent = parent as isize;
            let hinst = GetModuleHandleW(std::ptr::null());
            let cls = wide("FramDropPreviewClass");
            if !CLASS_REGISTERED.swap(true, Ordering::SeqCst) {
                let wc = WndClassW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    wnd_proc: Some(wnd_proc),
                    cls_extra: 0,
                    wnd_extra: 0,
                    instance: hinst,
                    icon: 0,
                    cursor: LoadCursorW(0, IDC_ARROW),
                    background: 0,
                    menu_name: std::ptr::null(),
                    class_name: cls.as_ptr(),
                };
                RegisterClassW(&wc);
            }
            let hwnd = CreateWindowExW(
                0, cls.as_ptr(), std::ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                x, y, w.max(1), h.max(1), parent, 0, hinst, std::ptr::null_mut(),
            );
            if hwnd == 0 {
                return None;
            }
            // Exclude the child region from the parent's own painting (no flicker).
            let style = GetWindowLongPtrW(parent, GWL_STYLE);
            SetWindowLongPtrW(parent, GWL_STYLE, style | WS_CLIPCHILDREN);
            Some(ChildWindow { hwnd })
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::new(&VideoConfig { width: W, height: H, fps: 60 })
        .map_err(|e| format!("engine init: {e}"))?;

    // Persisted settings (encoder/recording/video/audio/general). Loaded before
    // any sources or the frame tap exist so the engine starts from the saved
    // configuration — applying a video reset here is safe (nothing depends on it
    // yet), whereas resetting after the frame tap is registered would drop it.
    let settings = load_settings();
    {
        let (bw, bh) = settings.base_res();
        let (ow, oh) = settings.out_res();
        let _ = engine.reconfigure_video(bw, bh, ow, oh, settings.fps(), settings.downscale());
        let _ = engine.reconfigure_audio(settings.sample_rate(), settings.channels());
    }
    // Recordings default to the user's Windows "Videos" folder until a folder is
    // chosen manually (persisted in settings.rec_folder).
    let rec_dir = if settings.rec_folder.trim().is_empty() {
        default_rec_dir()
    } else {
        settings.rec_folder.clone()
    };

    // The live base-canvas size (what the engine was just reconfigured to). All
    // full-canvas source boxes and saved transforms are in these coordinates.
    let (canvas_w, canvas_h) = settings.base_res();

    // Restore the persisted scene collection (scenes, sources + their transforms
    // / filters, audio mixer), or fall back to the default Scene 1 layout.
    let scenes: Vec<SceneModel>;
    let audio: Vec<AudioModel>;
    let active: usize;
    let scene_n: u32;
    let color_n: u32;
    // Studio/transition workspace state — defaults to a 300 ms fade.
    let mut transition_kind: u8 = 1;
    let mut transition_ms: u32 = 300;
    let mut studio_mode = false;
    if let Some(sc) = load_scene_collection() {
        transition_kind = sc.transition_kind;
        transition_ms = if sc.transition_ms == 0 { 300 } else { sc.transition_ms };
        studio_mode = sc.studio_mode;
        // Saved boxes are in the canvas size they were authored against. If the
        // base resolution changed since (or the file predates canvas tracking,
        // where full-canvas boxes were wrongly pinned to the 1280x720 constants),
        // rescale every box so sources keep their relative placement and a
        // full-canvas capture still fills the canvas.
        let (old_w, old_h) = if sc.base_w > 0 && sc.base_h > 0 {
            (sc.base_w as f32, sc.base_h as f32)
        } else {
            (W as f32, H as f32)
        };
        let sx = canvas_w as f32 / old_w;
        let sy = canvas_h as f32 / old_h;
        scenes = sc.scenes.iter().map(|ss| {
            let scene = engine.create_scene(&ss.name);
            let items: Vec<ItemModel> = ss.sources.iter().map(|sd| {
                let src = engine.create_source_with_json(&sd.type_id, &sd.name, &sd.settings);
                for f in &sd.filters { src.add_filter_with_settings(&f.type_id, &f.name, &f.settings); }
                let item = engine.scene_add(&scene, &src);
                let (bx, by, bw, bh) = (sd.bx * sx, sd.by * sy, sd.bw * sx, sd.bh * sy);
                item.set_box(bx, by, bw, bh);
                item.set_visible(sd.visible);
                item.set_locked(sd.locked);
                ItemModel { name: sd.name.clone(), item, locked: sd.locked, bx, by, bw, bh, linked_audio: sd.linked_audio.clone(), _source: src }
            }).collect();
            // Restore z-order: list index 0 = front (highest order position).
            let len = items.len();
            for (i, it) in items.iter().enumerate() { it.item.set_order_position((len - 1 - i) as i32); }
            SceneModel { name: ss.name.clone(), scene, items }
        }).collect();
        audio = sc.audio.iter().map(|sa| {
            let src = engine.create_source_with_json(&sa.type_id, &sa.name, &sa.settings);
            for f in &sa.filters { src.add_filter_with_settings(&f.type_id, &f.name, &f.settings); }
            engine.set_audio_channel(sa.channel, &src);
            src.set_volume(sa.volume);
            // PTT-enabled sources start muted (the held key unmutes them); honor
            // the saved hard-mute otherwise.
            src.set_muted(sa.muted || sa.ptt);
            src.set_monitoring_type(sa.monitor);
            src.set_sync_offset_ms(sa.sync_ms);
            let meter = Volmeter::new(&src);
            AudioModel { name: sa.name.clone(), source: src, channel: sa.channel, meter, ptt: sa.ptt }
        }).collect();
        active = sc.active.min(scenes.len().saturating_sub(1));
        scene_n = scenes.len() as u32;
        color_n = scenes.iter().flat_map(|s| s.items.iter()).filter(|it| it._source.type_id() == "color_source").count() as u32;
    } else {
        let scene0 = engine.create_scene("Scene 1");
        let disp = engine.create_display_capture("Display Capture");
        let disp_item = engine.scene_add(&scene0, &disp);
        disp_item.set_box(0.0, 0.0, canvas_w as f32, canvas_h as f32);
        let desktop = engine.create_audio_output_capture("Desktop Audio");
        engine.set_audio_channel(1, &desktop);
        let desktop_meter = Volmeter::new(&desktop);
        let mic = engine.create_audio_input_capture("Mic / Aux");
        engine.set_audio_channel(2, &mic);
        let mic_meter = Volmeter::new(&mic);
        scenes = vec![SceneModel {
            name: "Scene 1".into(), scene: scene0,
            items: vec![ItemModel { name: "Display Capture".into(), item: disp_item, locked: false, bx: 0.0, by: 0.0, bw: canvas_w as f32, bh: canvas_h as f32, linked_audio: None, _source: disp }],
        }];
        audio = vec![
            AudioModel { name: "Desktop Audio".into(), source: desktop, channel: 1, meter: desktop_meter, ptt: false },
            AudioModel { name: "Mic / Aux".into(), source: mic, channel: 2, meter: mic_meter, ptt: false },
        ];
        active = 0; scene_n = 1; color_n = 0;
    }
    // Program is fed through a transition source (#11): a scene switch can be an
    // instant cut or a fade, and studio mode commits the previewed scene on Take.
    // The kind/duration come from persisted Settings.
    let transition = engine.create_transition(
        if transition_kind == 0 { "cut_transition" } else { "fade_transition" },
        canvas_w, canvas_h,
    );
    engine.set_output_transition(0, &transition);
    engine.transition_to_scene(&transition, &scenes[active].scene);
    engine.init_audio_monitoring();

    let tap = engine.add_frame_tap(PREVIEW_W, PREVIEW_H);
    let frame_arc = tap.frame.clone();
    let dump_frame_arc = tap.frame.clone(); // diagnostic frame dump (FRAMDROP_DUMP_FRAME)

    // Headless check: create a webcam source, let it run, then exit.
    if std::env::args().any(|a| a == "--test-webcam") {
        let cam = engine.create_video_capture("Webcam Test");
        let item = engine.scene_add(&scenes[active].scene, &cam);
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
        let item = engine.scene_add(&scenes[active].scene, &b);
        item.fit_bounds(W as f32, H as f32);
        println!("[test] browser source created: '{}'", b.name());
        std::thread::sleep(Duration::from_secs(5));
        println!("[test] survived 5s with browser source");
        drop(tap);
        engine.shutdown();
        return Ok(());
    }

    // Preview path: zero-copy GPU (obs_display) by default; CPU FrameTap fallback
    // when FRAMDROP_CPU_PREVIEW is set. In GPU mode we drop the tap — its raw-video
    // callback would force a needless full main-view readback every frame.
    let use_gpu_preview = std::env::var("FRAMDROP_CPU_PREVIEW").is_err();
    // Diagnostic: FRAMDROP_DUMP_FRAME=<path> keeps the CPU tap alive (even in GPU mode)
    // so a one-shot timer can write the composited program to a PPM for inspection.
    let dump_frame = std::env::var("FRAMDROP_DUMP_FRAME").ok();
    let keep_tap = !use_gpu_preview || dump_frame.is_some();
    let tap = if keep_tap { Some(tap) } else { drop(tap); None };

    let app = Rc::new(RefCell::new(App {
        tap, recording: None, streaming: None,
        scenes,
        audio,
        active, selected: 0, scene_n, color_n,
        prop_target: None, prop_key: String::new(), prop_values: Vec::new(),
        prop_filter_ptrs: Vec::new(), prop_filter_names: Vec::new(),
        prop_edit_filter: 0, prop_descs: Vec::new(),
        enc: settings.encoder_config(),
        rec_dir: rec_dir.clone(),
        rec_format: settings.rec_format().to_string(),
        auto_record: settings.auto_record_with_stream,
        confirm_stop: settings.confirm_before_stop,
        pending_stop: None,
        stream_start: None, record_start: None,
        last_stream_bytes: 0, last_rec_bytes: 0, last_bitrate_at: None,
        toast_until: None, reconnecting: false,
        canvas_w, canvas_h,
        transition,
        transition_kind,
        transition_ms,
        studio_mode,
        preview_idx: active,
        replay: None,
        preview: None,
        preview_win: None,
        preview_state: None,
        preview_pre: None,
        preview_pre_win: None,
        preview_pre_state: None,
        preview_showing: None,
        preview_timer: None,
        engine,
    }));

    let ui = AppWindow::new()?;
    {
        use slint::fontique_08::fontique;
        let blob = fontique::Blob::new(std::sync::Arc::new(INTER_TTF.to_vec()));
        let _ = slint::fontique_08::shared_collection().register_fonts(blob, None);
    }
    let scenes_m = Rc::new(VecModel::<SceneRow>::default());
    let sources_m = Rc::new(VecModel::<SourceRow>::default());
    let audio_m = Rc::new(VecModel::<AudioRow>::default());
    let audio_levels_m = Rc::new(VecModel::<f32>::default());
    let filters_m = Rc::new(VecModel::<SharedString>::default());
    let filter_props_m = Rc::new(VecModel::<PropRow>::default());
    ui.set_scenes(scenes_m.clone().into());
    ui.set_sources(sources_m.clone().into());
    ui.set_audio_sources(audio_m.clone().into());
    ui.set_audio_levels(audio_levels_m.clone().into());
    ui.set_prop_filters(filters_m.clone().into());
    ui.set_filter_props(filter_props_m.clone().into());
    ui.set_nvafx_available(framdrop_engine::source_type_available("nvidia_audiofx_filter"));
    settings_to_ui(&ui, &settings);
    // Load persisted hotkey bindings into the live hook config + display strings (#12).
    hotkeys::set_config(settings.hotkeys);
    hotkeys_to_ui(&ui);
    ui.set_rec_folder(SharedString::from(rec_dir.as_str()));
    {
        let a = app.borrow();
        ui.set_transition_index(a.transition_kind as i32);
        ui.set_transition_ms(SharedString::from(a.transition_ms.to_string().as_str()));
    }
    refresh(&ui, &scenes_m, &sources_m, &audio_m, &app.borrow());

    macro_rules! on {
        ($setter:ident, |$app:ident $(, $arg:ident: $argty:ty)?| $body:block) => {{
            let app_rc = app.clone(); let uiw = ui.as_weak();
            let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
            ui.$setter(move |$($arg: $argty)?| {
                { #[allow(unused_mut)] let mut $app = app_rc.borrow_mut(); $body }
                if let Some(ui) = uiw.upgrade() { refresh(&ui, &sm, &srm, &am, &app_rc.borrow()); }
                // Persist scenes/sources/filters/audio after every discrete change
                // (continuous drag/volume handlers are wired manually and excluded).
                save_scene_collection(&app_rc.borrow());
            });
        }};
    }

    on!(on_switch_scene, |app, idx: i32| {
        let i = idx as usize;
        if i >= app.scenes.len() { return; }
        if app.studio_mode {
            // Studio mode: clicking a scene queues it as the preview; "Take"
            // commits it to program. The edit target becomes this scene.
            app.preview_idx = i;
            app.selected = 0;
        } else {
            app.go_to_program(i);
        }
        app.sync_preview_showing();
    });
    on!(on_add_scene, |app| {
        // Reuse the lowest free "Scene N" number so deleting then re-adding doesn't
        // keep climbing (delete Scene 2, add → Scene 2 again, not Scene 3).
        let mut n = 1u32;
        while app.scenes.iter().any(|s| s.name == format!("Scene {n}")) { n += 1; }
        app.scene_n = n; let name = format!("Scene {n}");
        let sc = app.engine.create_scene(&name);
        app.scenes.push(SceneModel { name, scene: sc, items: Vec::new() });
        let new_idx = app.scenes.len() - 1;
        if app.studio_mode { app.preview_idx = new_idx; } else { app.go_to_program(new_idx); }
        app.sync_preview_showing();
    });
    on!(on_delete_scene, |app, idx: i32| {
        let i = idx as usize;
        if app.scenes.len() <= 1 || i >= app.scenes.len() { return; } // always keep one scene
        // If we're deleting the live scene, move program to a survivor FIRST so the
        // transition stops referencing the scene we're about to destroy.
        if app.active == i {
            app.go_to_program(if i == 0 { 1 } else { i - 1 });
        }
        // Stop the preview pane from rendering any scene while we release one (the
        // graphics thread must not touch a source being destroyed); refresh re-seeds it.
        if let Some(ps) = &app.preview_pre_state { ps.lock().unwrap().render_source = 0; }
        // Release the preview showing ref before any scene is destroyed (it may point
        // at the one we're removing); re-established at the end against the shifted idx.
        app.set_preview_showing(None);
        // Remove + release: child sources first, then the scene (matches teardown order).
        let sm = app.scenes.remove(i);
        for it in &sm.items {
            app.engine.release_source(&it._source);
            if let Some(audio) = it.linked_audio.clone() { app.remove_audio_named(&audio); } // #3 co-delete
        }
        app.engine.release_scene(&sm.scene);
        // Fix up indices for the removal shift.
        if app.active > i { app.active -= 1; }
        if app.preview_idx > i { app.preview_idx -= 1; }
        let last = app.scenes.len() - 1;
        app.active = app.active.min(last);
        app.preview_idx = app.preview_idx.min(last);
        app.selected = 0;
        app.sync_preview_showing();
    });
    // --- studio mode + transitions (#11) ---
    on!(on_set_studio_mode, |app, on: bool| {
        app.studio_mode = on;
        if on {
            // Stage a DIFFERENT scene in the preview when one exists, so edits to the
            // previewed (queued) scene don't change the live program — that's the whole
            // point of studio mode. With a single scene, preview == program necessarily.
            let len = app.scenes.len();
            app.preview_idx = if len > 1 { (app.active + 1) % len } else { app.active };
            app.selected = 0;
        }
        app.sync_preview_showing();
    });
    on!(on_set_transition, |app, idx: i32| {
        let kind = idx as u8;
        app.transition_kind = kind;
        // Recreate the transition source as the new type, re-route it to program,
        // and re-point it at the current scene so the live output is uninterrupted.
        let type_id = if kind == 0 { "cut_transition" } else { "fade_transition" };
        let t = app.engine.create_transition(type_id, app.canvas_w, app.canvas_h);
        app.transition = t;
        app.engine.set_output_transition(0, &t);
        let sc = app.scenes[app.active].scene;
        app.engine.transition_to_scene(&t, &sc);
    });
    on!(on_set_transition_ms, |app, txt: SharedString| {
        if let Ok(v) = txt.as_str().trim().parse::<u32>() {
            app.transition_ms = v.clamp(0, 10_000);
        }
    });
    on!(on_take_transition, |app| {
        if app.studio_mode {
            let p = app.preview_idx;
            app.go_to_program(p);
            app.sync_preview_showing();
        }
    });
    // --- replay buffer (#13) ---
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_toggle_replay(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            if app.replay.is_some() {
                app.replay = None; // drop → background finalize
                show_toast(&ui, &mut app, "Replay buffer stopped", false);
            } else {
                let dir = app.rec_dir.clone();
                let fmt = app.rec_format.clone();
                let cfg = app.enc.clone();
                match app.engine.start_replay_buffer(&dir, &fmt, 30, &cfg) {
                    Ok(rb) => {
                        app.replay = Some(rb);
                        show_toast(&ui, &mut app, "Replay buffer started — keeping the last 30s", false);
                    }
                    Err(e) => show_toast(&ui, &mut app, &format!("Replay buffer failed: {e}"), true),
                }
            }
            refresh(&ui, &sm, &srm, &am, &app);
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_save_replay(move || {
            let mut app = app_rc.borrow_mut();
            let ok = app.replay.as_ref().map(|r| r.save()).unwrap_or(false);
            if let Some(ui) = uiw.upgrade() {
                if ok {
                    show_toast(&ui, &mut app, "Replay clip saved to your recordings folder", false);
                } else {
                    show_toast(&ui, &mut app, "Replay buffer is not running", true);
                }
            }
        });
    }
    // --- audio monitoring (#9), sync offset + push-to-talk (#10) ---
    on!(on_set_monitoring, |app, kind: i32| {
        if let Some(src) = app.prop_target { src.set_monitoring_type(kind as u8); }
    });
    {
        // Continuous slider — apply directly, no per-tick disk save (mirrors volume).
        let app_rc = app.clone();
        ui.on_set_sync_offset(move |ms: f32| {
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target { src.set_sync_offset_ms(ms.round() as i64); }
        });
    }
    on!(on_set_ptt, |app, on: bool| {
        if let Some(src) = app.prop_target {
            let raw = src.as_raw();
            if let Some(a) = app.audio.iter_mut().find(|a| a.source.as_raw() == raw) {
                a.ptt = on;
                // PTT sources idle muted; the held key unmutes them.
                a.source.set_muted(on);
            }
        }
        // Enable the global PTT key while any source uses push-to-talk.
        let any_ptt = app.audio.iter().any(|a| a.ptt);
        hotkeys::set_ptt_enabled(any_ptt);
    });
    on!(on_select_source, |app, idx: i32| { app.selected = idx as usize; });
    on!(on_toggle_source_visible, |app, idx: i32| {
        let a = app.edit_idx();
        if let Some(it) = app.scenes[a].items.get(idx as usize) { it.item.set_visible(!it.item.is_visible()); }
    });
    on!(on_toggle_source_lock, |app, idx: i32| {
        let a = app.edit_idx(); let i = idx as usize;
        if i < app.scenes[a].items.len() {
            let nl = !app.scenes[a].items[i].locked;
            app.scenes[a].items[i].locked = nl;
            app.scenes[a].items[i].item.set_locked(nl);
        }
    });
    on!(on_delete_source, |app, idx: i32| {
        let a = app.edit_idx(); let i = idx as usize;
        if i < app.scenes[a].items.len() {
            let it = app.scenes[a].items.remove(i);
            it.item.remove();
            // Release the underlying libobs source too — not just the scene item.
            // Otherwise the source lingers (leaked + its name stays registered, so a
            // re-added default source becomes "Desktop Audio 2" etc.), and the on!
            // macro's save still re-captures nothing for it, but the duplicate name bug
            // remains. Releasing fully removes it (and its settings) from the next save.
            app.engine.release_source(&it._source);
            // Co-delete an auto-linked audio source (game/window capture, #3).
            if let Some(audio) = it.linked_audio.clone() { app.remove_audio_named(&audio); }
            if app.selected >= app.scenes[a].items.len() {
                app.selected = app.scenes[a].items.len().saturating_sub(1);
            }
        }
    });
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_reorder_source(move |from, delta| {
            {
                let mut app = app_rc.borrow_mut();
                let a = app.edit_idx();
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
            if let Some(ui) = uiw.upgrade() { refresh(&ui, &sm, &srm, &am, &app_rc.borrow()); }
            save_scene_collection(&app_rc.borrow());
        });
    }
    on!(on_remove_selected, |app| {
        let a = app.edit_idx(); let i = app.selected;
        if i < app.scenes[a].items.len() {
            let it = app.scenes[a].items.remove(i);
            it.item.remove();
            app.engine.release_source(&it._source); // fully release (see on_delete_source)
            if let Some(audio) = it.linked_audio.clone() { app.remove_audio_named(&audio); } // #3 co-delete
            if app.selected > 0 && app.selected >= app.scenes[a].items.len() { app.selected = app.scenes[a].items.len().saturating_sub(1); }
        }
    });
    on!(on_move_up, |app| {
        let a = app.edit_idx(); let i = app.selected;
        if i > 0 && i < app.scenes[a].items.len() {
            app.scenes[a].items[i].item.move_up();
            app.scenes[a].items.swap(i, i - 1);
            app.selected = i - 1;
        }
    });
    on!(on_move_down, |app| {
        let a = app.edit_idx(); let i = app.selected;
        if i + 1 < app.scenes[a].items.len() {
            app.scenes[a].items[i].item.move_down();
            app.scenes[a].items.swap(i, i + 1);
            app.selected = i + 1;
        }
    });
    on!(on_add_source, |app, kind: SharedString| {
        let a = app.edit_idx();
        let k = kind.as_str();
        let full = (0.0_f32, 0.0_f32, app.canvas_w as f32, app.canvas_h as f32);
        if k == "display" {
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Display Capture {n}");
            let src = app.engine.create_display_capture(&name);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            item.set_box(full.0, full.1, full.2, full.3);
            app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: None, _source: src });
            app.selected = 0; // new sources go to the TOP of the list = front of z-order (OBS convention)
        } else if k == "window" {
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Window Capture {n}");
            let src = app.engine.create_window_capture(&name);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            item.set_box(full.0, full.1, full.2, full.3);
            let win = src.get_string("window");
            // Capture the same window's audio automatically and link it for co-delete (#3).
            let linked = app.add_linked_app_audio(&name, &win);
            app.scenes[a].items.insert(0, ItemModel { name: name.clone(), item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: Some(linked), _source: src });
            app.selected = 0; // new sources go to the TOP of the list = front of z-order (OBS convention)
        } else if k == "game" {
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Game Capture {n}");
            let src = app.engine.create_game_capture(&name);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            item.set_box(full.0, full.1, full.2, full.3);
            let win = src.get_string("window");
            // Capture the game's audio automatically (#3); for "any fullscreen" the
            // token is empty, so the audio source starts on default until reassigned.
            let linked = app.add_linked_app_audio(&name, &win);
            app.scenes[a].items.insert(0, ItemModel { name: name.clone(), item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: Some(linked), _source: src });
            app.selected = 0; // new sources go to the TOP of the list = front of z-order (OBS convention)
        } else if k == "video" {
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Virtual Camera {n}");
            let src = app.engine.create_video_capture(&name);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            let (bx, by, bw, bh) = (320.0, 180.0, 640.0, 360.0);
            item.set_box(bx, by, bw, bh);
            app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx, by, bw, bh, linked_audio: None, _source: src });
            app.selected = 0; // new sources go to the TOP of the list = front of z-order (OBS convention)
        } else if k == "text" {
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Text {n}");
            let src = app.engine.create_text_source(&name, "Sample Text");
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            let (bx, by, bw, bh) = (200.0, 120.0, 760.0, 160.0);
            item.set_box(bx, by, bw, bh);
            app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx, by, bw, bh, linked_audio: None, _source: src });
            app.selected = 0; // new sources go to the TOP of the list = front of z-order (OBS convention)
        } else if k == "browser" {
            let n = app.scenes[a].items.len() + 1;
            let name = format!("Browser Source {n}");
            let src = app.engine.create_browser_source(&name, "https://obsproject.com", 1280, 720);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            item.set_box(full.0, full.1, full.2, full.3);
            app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: None, _source: src });
            app.selected = 0; // new sources go to the TOP of the list = front of z-order (OBS convention)
        } else if k == "media" {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Media", &["mp4", "mkv", "mov", "webm", "avi", "flv", "ts", "m4v", "mp3", "aac", "m4a", "wav", "ogg"])
                .pick_file()
            {
                let p = path.to_string_lossy().to_string();
                let n = app.scenes[a].items.len() + 1;
                let name = format!("Media Source {n}");
                let src = app.engine.create_media_source(&name, &p);
                let item = app.engine.scene_add(&app.scenes[a].scene, &src);
                item.set_box(full.0, full.1, full.2, full.3);
                app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx: full.0, by: full.1, bw: full.2, bh: full.3, linked_audio: None, _source: src });
                app.selected = 0; // new sources go to the TOP of the list = front of z-order (OBS convention)
            }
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
                app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx, by, bw, bh, linked_audio: None, _source: src });
                app.selected = 0; // new sources go to the TOP of the list = front of z-order (OBS convention)
            }
        } else if k == "color" {
            let color = PALETTE[(app.color_n as usize) % PALETTE.len()];
            app.color_n += 1; let name = format!("Color {}", app.color_n);
            let src = app.engine.create_color_source(&name, color, 480, 320);
            let item = app.engine.scene_add(&app.scenes[a].scene, &src);
            let off = (app.color_n as f32) * 40.0;
            let (bx, by, bw, bh) = (80.0 + off, 80.0 + off, 480.0, 320.0);
            item.set_box(bx, by, bw, bh);
            app.scenes[a].items.insert(0, ItemModel { name, item, locked: false, bx, by, bw, bh, linked_audio: None, _source: src });
            app.selected = 0; // new sources go to the TOP of the list = front of z-order (OBS convention)
        }
        // video/browser/image: plugins not built yet — inert for now.
    });

    {
        // Wired manually (not via `on!`): stopping with confirm enabled opens the
        // in-app confirm modal (see `on_confirm_yes`) rather than a native dialog.
        // Native modal dialogs stall the Slint event loop / hide behind the window
        // — that was the "can't stop / can't close" freeze.
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_toggle_record(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let is_recording = app_rc.borrow().recording.is_some();
            if is_recording {
                if app_rc.borrow().confirm_stop {
                    app_rc.borrow_mut().pending_stop = Some(PendingStop::Record);
                    ui.set_confirm_msg("Stop recording?".into());
                    ui.set_show_confirm(true);
                    return;
                }
                let rec = app_rc.borrow_mut().recording.take();
                if let Some(rec) = rec { rec.stop(); }
                app_rc.borrow_mut().record_start = None;
            } else {
                let mut app = app_rc.borrow_mut();
                let path = format!("{}/framdrop_rec_{}.{}", app.rec_dir, timestamp(), app.rec_format);
                let cfg = app.enc.clone();
                match app.engine.start_recording(&path, &cfg) {
                    Ok(rec) => {
                        app.recording = Some(rec);
                        app.record_start = Some(Instant::now());
                        app.last_rec_bytes = 0;
                    }
                    Err(e) => show_toast(&ui, &mut app, &format!("Recording failed: {e}"), true),
                }
            }
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
            save_scene_collection(&app_rc.borrow());
        });
    }

    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_toggle_stream(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            // Stopping with confirm enabled defers to the in-app confirm modal
            // (handled in `on_confirm_yes`) instead of a native dialog.
            if app_rc.borrow().streaming.is_some() {
                if app_rc.borrow().confirm_stop {
                    app_rc.borrow_mut().pending_stop = Some(PendingStop::Stream);
                    ui.set_confirm_msg("Stop streaming?".into());
                    ui.set_show_confirm(true);
                    return;
                }
            }
            {
                let mut app = app_rc.borrow_mut();
                if app.streaming.is_some() {
                    if let Some(s) = app.streaming.take() { s.stop(); }
                    app.stream_start = None;
                    // A recording started alongside the stream stops with it.
                    if app.auto_record {
                        if let Some(r) = app.recording.take() { r.stop(); }
                        app.record_start = None;
                    }
                } else {
                    let server = ui.get_rtmp_server().to_string();
                    let key = ui.get_stream_key().to_string();
                    if key.trim().is_empty() {
                        ui.set_show_settings(true);
                    } else {
                        let cfg = app.enc.clone();
                        match app.engine.start_streaming(&server, &key, &cfg) {
                            Ok(s) => {
                                app.streaming = Some(s);
                                app.stream_start = Some(Instant::now());
                                app.last_stream_bytes = 0;
                                // Optionally start a recording at the same time.
                                if app.auto_record && app.recording.is_none() {
                                    let path = format!("{}/framdrop_rec_{}.{}", app.rec_dir, timestamp(), app.rec_format);
                                    match app.engine.start_recording(&path, &cfg) {
                                        Ok(r) => { app.recording = Some(r); app.record_start = Some(Instant::now()); app.last_rec_bytes = 0; }
                                        Err(e) => show_toast(&ui, &mut app, &format!("Recording failed: {e}"), true),
                                    }
                                }
                            }
                            Err(e) => show_toast(&ui, &mut app, &format!("Stream failed: {e}"), true),
                        }
                    }
                }
            }
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
        });
    }

    {
        // The confirm modal's "Stop" button: perform the deferred stop. Each take()
        // is its own short borrow; `*.stop()` hands off to a background finalizer
        // so the UI thread never blocks on the muxer/RTMP flush.
        let app_rc = app.clone(); let uiw = ui.as_weak();
        let sm = scenes_m.clone(); let srm = sources_m.clone(); let am = audio_m.clone();
        ui.on_confirm_yes(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let pending = app_rc.borrow_mut().pending_stop.take();
            match pending {
                Some(PendingStop::Record) => {
                    let rec = app_rc.borrow_mut().recording.take();
                    if let Some(rec) = rec { rec.stop(); }
                    app_rc.borrow_mut().record_start = None;
                }
                Some(PendingStop::Stream) => {
                    let s = app_rc.borrow_mut().streaming.take();
                    if let Some(s) = s { s.stop(); }
                    app_rc.borrow_mut().stream_start = None;
                    // A recording started alongside the stream stops with it.
                    if app_rc.borrow().auto_record {
                        let rec = app_rc.borrow_mut().recording.take();
                        if let Some(rec) = rec { rec.stop(); }
                        app_rc.borrow_mut().record_start = None;
                    }
                }
                None => {}
            }
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
            save_scene_collection(&app_rc.borrow());
        });
    }

    // --- audio mixer callbacks ---
    on!(on_add_audio, |app, kind: SharedString| {
        let ch = app.free_audio_channel();
        let (name, src) = match kind.as_str() {
            "mic" => {
                let n = format!("Mic / Aux {}", app.audio.len() + 1);
                let s = app.engine.create_audio_input_capture(&n);
                (n, s)
            }
            "app" => {
                let n = format!("Application Audio {}", app.audio.len() + 1);
                let s = app.engine.create_app_audio_capture(&n);
                (n, s)
            }
            _ => {
                let n = format!("Desktop Audio {}", app.audio.len() + 1);
                let s = app.engine.create_audio_output_capture(&n);
                (n, s)
            }
        };
        app.engine.set_audio_channel(ch, &src);
        let meter = Volmeter::new(&src);
        app.audio.push(AudioModel { name, source: src, channel: ch, meter, ptt: false });
    });
    on!(on_toggle_audio_mute, |app, idx: i32| {
        if let Some(a) = app.audio.get(idx as usize) { a.source.set_muted(!a.source.muted()); }
    });
    on!(on_remove_audio, |app, idx: i32| {
        let i = idx as usize;
        if i < app.audio.len() {
            let a = app.audio.remove(i);
            app.engine.clear_audio_channel(a.channel);
            app.engine.release_source(&a.source);
        }
    });
    {
        let app_rc = app.clone();
        ui.on_set_audio_volume(move |idx, v| {
            let app = app_rc.borrow();
            if let Some(a) = app.audio.get(idx as usize) { a.source.set_volume(v / 100.0); }
        });
    }

    // Drag-to-move and drag-to-resize (high frequency: update engine + sel props
    // directly, skip the full model rebuild). Locked items are not transformed.
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_nudge_source(move |dx, dy| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            let a = app.edit_idx(); let s = app.selected;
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
            let a = app.edit_idx(); let s = app.selected;
            if let Some(it) = app.scenes[a].items.get_mut(s) {
                if it.locked { return; }
                it.bw = (it.bw + dw).max(40.0); it.bh = (it.bh + dh).max(40.0);
                it.apply_box();
                ui.set_sel_w(it.bw); ui.set_sel_h(it.bh);
            }
        });
    }

    // --- per-source properties modal (works for scene + audio sources) ---
    {
        let app_rc = app.clone(); let uiw = ui.as_weak(); let fm = filters_m.clone();
        ui.on_open_props(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            let a = app.edit_idx(); let s = app.selected;
            if s >= app.scenes[a].items.len() { return; }
            let src = app.scenes[a].items[s]._source;
            populate_props(&ui, &mut app, src, &fm);
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak(); let fm = filters_m.clone();
        ui.on_open_audio_props(move |i| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            if let Some(audio) = app.audio.get(i as usize) {
                let src = audio.source;
                populate_props(&ui, &mut app, src, &fm);
            }
        });
    }
    {
        let app_rc = app.clone(); let fm = filters_m.clone();
        ui.on_add_filter(move |id| {
            let mut app = app_rc.borrow_mut();
            if let Some(src) = app.prop_target {
                let name = match id.as_str() {
                    "noise_suppress_filter" => "Noise Suppression",
                    "gain_filter" => "Gain",
                    "noise_gate_filter" => "Noise Gate",
                    "compressor_filter" => "Compressor",
                    "nvidia_audiofx_filter" => "NVIDIA Noise Removal",
                    other => other,
                };
                src.add_filter(id.as_str(), name);
            }
            set_filters(&mut app, &fm);
            save_scene_collection(&app);
        });
    }
    {
        let app_rc = app.clone(); let fm = filters_m.clone();
        ui.on_remove_filter(move |i| {
            let mut app = app_rc.borrow_mut();
            if let (Some(src), Some(&ptr)) = (app.prop_target, app.prop_filter_ptrs.get(i as usize)) {
                src.remove_filter(ptr);
            }
            set_filters(&mut app, &fm);
            save_scene_collection(&app);
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak(); let fpm = filter_props_m.clone();
        ui.on_open_filter_props(move |i| {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let mut app = app_rc.borrow_mut();
            let i = i as usize;
            let ptr = match app.prop_filter_ptrs.get(i) { Some(&p) => p, None => return };
            let title = app.prop_filter_names.get(i).cloned().unwrap_or_default();
            app.prop_edit_filter = ptr;
            app.prop_descs = framdrop_engine::source_properties(ptr);
            fpm.set_vec(prop_rows(&app.prop_descs));
            ui.set_filter_prop_title(SharedString::from(title.as_str()));
            ui.set_show_filter_props(true);
        });
    }
    {
        let app_rc = app.clone(); let fpm = filter_props_m.clone();
        ui.on_set_prop(move |key, value| {
            let app = app_rc.borrow();
            if let Some((idx, d)) = app.prop_descs.iter().enumerate().find(|(_, d)| d.key == key.as_str()) {
                framdrop_engine::set_source_prop(app.prop_edit_filter, d, value as f64);
                // Live-update only the numeric readout for that row (sliders).
                if d.kind == 0 || d.kind == 1 {
                    if let Some(mut row) = fpm.row_data(idx) {
                        row.value = value;
                        row.value_text =
                            SharedString::from(fmt_prop_val(value as f64, d.kind, &d.suffix).as_str());
                        fpm.set_row_data(idx, row);
                    }
                }
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_apply_props(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target {
                if src.type_id() == "browser_source" {
                    src.set_string("url", ui.get_prop_url().as_str());
                } else if src.type_id() == "text_gdiplus" {
                    src.set_string("text", ui.get_prop_text().as_str());
                }
            }
            save_scene_collection(&app);
        });
    }
    {
        let app_rc = app.clone();
        ui.on_pick_prop_option(move |i| {
            let app = app_rc.borrow();
            if let (Some(src), Some(v)) = (app.prop_target, app.prop_values.get(i as usize)) {
                if src.type_id() == "game_capture" {
                    // Empty value = the synthetic "any fullscreen game" entry.
                    if v.is_empty() {
                        src.set_string("capture_mode", "any_fullscreen");
                    } else {
                        // Set the window first so the mode switch reconfigures with it.
                        src.set_string("window", v);
                        src.set_string("capture_mode", "window");
                    }
                } else {
                    src.set_string(&app.prop_key, v);
                }
            }
            save_scene_collection(&app);
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_pick_image(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target {
                if src.type_id() == "image_source" {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Images", &["png", "jpg", "jpeg", "bmp", "gif", "webp"])
                        .pick_file()
                    {
                        let p = path.to_string_lossy().to_string();
                        src.set_string("file", &p);
                        ui.set_prop_file(SharedString::from(p.as_str()));
                        save_scene_collection(&app);
                    }
                }
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_pick_media(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target {
                if src.type_id() == "ffmpeg_source" {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Media", &["mp4", "mkv", "mov", "webm", "avi", "flv", "ts", "m4v", "mp3", "aac", "m4a", "wav", "ogg"])
                        .pick_file()
                    {
                        let p = path.to_string_lossy().to_string();
                        src.set_string("local_file", &p);
                        ui.set_prop_file(SharedString::from(p.as_str()));
                        save_scene_collection(&app);
                    }
                }
            }
        });
    }
    {
        let app_rc = app.clone();
        ui.on_set_media_loop(move |on| {
            let app = app_rc.borrow();
            if let Some(src) = app.prop_target {
                if src.type_id() == "ffmpeg_source" {
                    src.set_bool("looping", on);
                    save_scene_collection(&app);
                }
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_pick_rec_folder(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                let p = dir.to_string_lossy().to_string();
                app_rc.borrow_mut().rec_dir = p.clone();
                ui.set_rec_folder(SharedString::from(p.as_str()));
            }
        });
    }
    {
        let app_rc = app.clone(); let uiw = ui.as_weak();
        ui.on_apply_settings(move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let s = settings_from_ui(&ui);
            let mut status = String::new();
            {
                let mut app = app_rc.borrow_mut();
                // Output + general settings always apply (used at the next start).
                app.enc = s.encoder_config();
                app.rec_format = s.rec_format().to_string();
                if !s.rec_folder.trim().is_empty() {
                    app.rec_dir = s.rec_folder.clone();
                }
                app.auto_record = s.auto_record_with_stream;
                app.confirm_stop = s.confirm_before_stop;
                // Video/audio can only be re-initialized while idle.
                if app.engine.is_output_active() {
                    status = "Streaming/recording active — video & audio changes apply once stopped.".into();
                } else {
                    let (bw, bh) = s.base_res();
                    let (ow, oh) = s.out_res();
                    match app.engine.reconfigure_video(bw, bh, ow, oh, s.fps(), s.downscale()) {
                        Ok(()) => {
                            // Rescale every source box from the old canvas to the new
                            // one so layouts (and full-canvas captures) stay correct.
                            let sx = bw as f32 / app.canvas_w.max(1) as f32;
                            let sy = bh as f32 / app.canvas_h.max(1) as f32;
                            if (sx - 1.0).abs() > f32::EPSILON || (sy - 1.0).abs() > f32::EPSILON {
                                for scene in &mut app.scenes {
                                    for it in &mut scene.items {
                                        it.bx *= sx; it.by *= sy; it.bw *= sx; it.bh *= sy;
                                        it.item.set_box(it.bx, it.by, it.bw, it.bh);
                                    }
                                }
                            }
                            app.canvas_w = bw;
                            app.canvas_h = bh;
                            ui.set_canvas_w(bw as f32);
                            ui.set_canvas_h(bh as f32);
                        }
                        Err(e) => status = e,
                    }
                    if let Err(e) = app.engine.reconfigure_audio(s.sample_rate(), s.channels()) {
                        if status.is_empty() { status = e; }
                    }
                }
            }
            // Reflect clamped numeric fields back into the UI, then persist.
            ui.set_video_bitrate(SharedString::from(s.video_kbps.to_string().as_str()));
            ui.set_cq_level(SharedString::from(s.cq_level.to_string().as_str()));
            ui.set_keyint_sec(SharedString::from(s.keyint_sec.to_string().as_str()));
            save_settings(&s);
            if status.is_empty() {
                status = "Settings applied and saved.".into();
            }
            ui.set_settings_status(SharedString::from(status.as_str()));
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

    // Audio level meters: refresh each row's level/volume/mute frequently so the
    // bars animate to live audio (set_row_data keeps element/slider identity).
    let meter_timer = Timer::default();
    {
        let app_rc = app.clone();
        let alm = audio_levels_m.clone();
        meter_timer.start(TimerMode::Repeated, Duration::from_millis(40), move || {
            // try_borrow: if a handler is mid-update (e.g. a modal dialog pumped
            // the loop), skip this tick instead of panicking on a double borrow.
            if let Ok(app) = app_rc.try_borrow() {
                alm.set_vec(app.audio.iter().map(|a| a.meter.level()).collect::<Vec<f32>>());
            }
        });
    }

    // Global hotkeys (#12) + push-to-talk (#10): start the keyboard hook, seed the
    // PTT-enabled flag from restored sources, and drain events on a fast timer.
    hotkeys::start();
    hotkeys::set_ptt_enabled(app.borrow().audio.iter().any(|a| a.ptt));
    let hotkey_timer = Timer::default();
    {
        let app_rc = app.clone();
        let uiw = ui.as_weak();
        hotkey_timer.start(TimerMode::Repeated, Duration::from_millis(45), move || {
            let events = hotkeys::drain();
            if events.is_empty() {
                return;
            }
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            for e in events {
                use hotkeys::HotEvent::*;
                match e {
                    // Push-to-talk: unmute/mute all PTT sources while the key is held.
                    PttDown | PttUp => {
                        let want_muted = matches!(e, PttUp);
                        if let Ok(app) = app_rc.try_borrow() {
                            for a in app.audio.iter().filter(|a| a.ptt) {
                                a.source.set_muted(want_muted);
                            }
                        }
                    }
                    // Action hotkeys reuse the existing UI callbacks (which take
                    // their own app borrow), so no borrow is held while invoking.
                    ToggleStream => ui.invoke_toggle_stream(),
                    ToggleRecord => ui.invoke_toggle_record(),
                    SaveReplay => ui.invoke_save_replay(),
                    MuteMic => {
                        let idx = app_rc.try_borrow().ok().and_then(|app| {
                            app.audio.iter().position(|a| a.source.type_id() == "wasapi_input_capture")
                        });
                        if let Some(i) = idx {
                            ui.invoke_toggle_audio_mute(i as i32);
                        }
                    }
                    Scene(i) => {
                        let n = app_rc.try_borrow().map(|app| app.scenes.len()).unwrap_or(0);
                        if i < n {
                            ui.invoke_switch_scene(i as i32);
                        }
                    }
                    // A rebind was captured by the hook: refresh the display strings,
                    // clear listening, and persist the new bindings to config.json.
                    Rebound => {
                        hotkeys_to_ui(&ui);
                        let mut s = load_settings();
                        s.hotkeys = hotkeys::config();
                        save_settings(&s);
                    }
                }
            }
        });
    }

    // Rebind a hotkey action (#12): arm the hook to capture the next key combo.
    {
        let uiw = ui.as_weak();
        ui.on_rebind_hotkey(move |id| {
            hotkeys::set_listening(id as u32);
            if let Some(ui) = uiw.upgrade() { ui.set_hk_listening(id); }
        });
    }

    // Master enable/disable toggle for global hotkeys (#12). Updates the live
    // config and persists immediately.
    {
        ui.on_set_hotkeys_enabled(move |on| {
            let mut c = hotkeys::config();
            c.enabled = on;
            hotkeys::set_config(c);
            let mut s = load_settings();
            s.hotkeys = hotkeys::config();
            save_settings(&s);
        });
    }

    // Live status-bar stats: program fps + render lag always; elapsed time,
    // dropped-frame % and live bitrate while an output is running. Also retires
    // expired toasts. ~1s cadence — cheap and matches OBS's own status readout.
    let stats_timer = Timer::default();
    {
        let app_rc = app.clone();
        let uiw = ui.as_weak();
        stats_timer.start(TimerMode::Repeated, Duration::from_millis(1000), move || {
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            // try_borrow_mut: skip a tick rather than panic if a handler is mid-update.
            let mut app = match app_rc.try_borrow_mut() { Ok(a) => a, Err(_) => return };

            // Retire an expired toast.
            if let Some(until) = app.toast_until {
                if Instant::now() >= until {
                    app.toast_until = None;
                    ui.set_toast_msg(SharedString::new());
                }
            }

            // Clear the "FINALIZING…" badge once the background flush completes.
            ui.set_finalizing(framdrop_engine::pending_finalizers() > 0);

            // Composited program fps (the preview renders even when idle).
            let r = app.engine.render_stats();
            ui.set_stat_fps(SharedString::from(format!("{:.2} fps", r.fps).as_str()));

            // Tick the elapsed-time readouts.
            if let Some(t) = app.record_start {
                ui.set_stat_rec(SharedString::from(fmt_elapsed(t.elapsed()).as_str()));
            }
            if let Some(t) = app.stream_start {
                ui.set_stat_live(SharedString::from(fmt_elapsed(t.elapsed()).as_str()));
            }

            // Seconds since the last bitrate sample (guards against drift if a tick
            // is skipped). prev==0 means "first sample after start" → report 0.
            let now = Instant::now();
            let dt = app.last_bitrate_at.map(|p| now.duration_since(p).as_secs_f64()).unwrap_or(1.0).max(0.001);
            app.last_bitrate_at = Some(now);

            if let Some(s) = app.streaming.as_ref().map(|s| s.stats()) {
                // Reconnect state: notify on the drop and on recovery, and keep a
                // persistent "RECONNECTING…" badge in the title bar while retrying.
                ui.set_reconnecting(s.reconnecting);
                if s.reconnecting && !app.reconnecting {
                    show_toast(&ui, &mut app, "Connection lost — reconnecting…", true);
                } else if !s.reconnecting && app.reconnecting {
                    show_toast(&ui, &mut app, "Reconnected to server", false);
                }
                app.reconnecting = s.reconnecting;

                let pct = if s.total_frames > 0 {
                    s.dropped_frames as f64 / s.total_frames as f64 * 100.0
                } else { 0.0 };
                ui.set_stat_dropped(SharedString::from(format!("Dropped: {} ({:.1}%)", s.dropped_frames, pct).as_str()));
                ui.set_stat_dropped_warn(pct >= 1.0 || s.reconnecting);
                let prev = app.last_stream_bytes;
                app.last_stream_bytes = s.total_bytes;
                let kbps = if prev == 0 { 0 } else {
                    (s.total_bytes.saturating_sub(prev) as f64 * 8.0 / 1000.0 / dt).round() as u64
                };
                ui.set_stat_bitrate(SharedString::from(format!("kb/s: {kbps}").as_str()));
            } else if let Some(rs) = app.recording.as_ref().map(|r| r.stats()) {
                // A local recording can't "drop" frames on the network.
                ui.set_stat_dropped(SharedString::from("Dropped: 0 (0.0%)"));
                ui.set_stat_dropped_warn(false);
                let prev = app.last_rec_bytes;
                app.last_rec_bytes = rs.total_bytes;
                let kbps = if prev == 0 { 0 } else {
                    (rs.total_bytes.saturating_sub(prev) as f64 * 8.0 / 1000.0 / dt).round() as u64
                };
                ui.set_stat_bitrate(SharedString::from(format!("kb/s: {kbps}").as_str()));
            } else {
                if app.reconnecting { app.reconnecting = false; ui.set_reconnecting(false); }
                ui.set_stat_dropped(SharedString::from("Dropped: 0 (0.0%)"));
                ui.set_stat_dropped_warn(false);
                ui.set_stat_bitrate(SharedString::from("kb/s: 0"));
            }
        });
    }

    // Zero-copy GPU preview (#15): set up after the event loop starts so the Slint
    // window (and its HWND) exist. A 0ms single-shot fires from inside the loop,
    // creates the obs_display child window over `pv`, and starts a timer that keeps
    // it positioned/sized/visible against the live layout and syncs drag results.
    let gpu_setup = Timer::default();
    if use_gpu_preview {
        let app_rc = app.clone();
        let uiw = ui.as_weak();
        let (sm, srm, am) = (scenes_m.clone(), sources_m.clone(), audio_m.clone());
        // Repeated (not single-shot): the native HWND may not exist until an event-loop
        // iteration after show(), so retry until we get it, then `done` makes it no-op.
        let mut done = false;
        let mut attempts = 0u32;
        gpu_setup.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            if done { return; }
            let ui = match uiw.upgrade() { Some(u) => u, None => return };
            let hwnd = match window_hwnd(&ui) { Some(h) => h, None => return };
            let sf = ui.window().scale_factor();
            let (px, py) = ((ui.get_pv_x() * sf) as i32, (ui.get_pv_y() * sf) as i32);
            let (pw, ph) = ((ui.get_pv_w() * sf).max(1.0) as i32, (ui.get_pv_h() * sf).max(1.0) as i32);
            // Wait until the layout has settled to a real size — creating the obs_display
            // swapchain at a tiny pre-layout size and only resizing the host window later
            // leaves the backbuffer small and DWM stretches it (the "pixelated" preview).
            // Bail out of the wait after ~2s so an unusually small/offscreen window still
            // gets a preview (the geo timer keeps it sized thereafter).
            attempts += 1;
            if (pw < 64 || ph < 64) && attempts < 40 { return; }
            done = true;
            let win = match gpu_preview::create_child(hwnd, px, py, pw, ph) {
                Some(w) => w,
                None => return, // embedding failed; standby placeholder stays (no crash)
            };
            let preview = Preview::new(win.hwnd(), pw as u32, ph as u32);
            let state = preview.state();
            // Second child window for the studio-mode PREVIEW pane (#5), created hidden.
            // Size it like the program pane (not the collapsed `pp` size, which is 0-wide
            // while studio mode is off) so its backbuffer starts full-resolution; the geo
            // timer resizes it to the pane when studio mode reveals it.
            let (qx, qy) = ((ui.get_pp_x() * sf) as i32, (ui.get_pp_y() * sf) as i32);
            let (pre_win, pre_preview, pre_state) = match gpu_preview::create_child(hwnd, qx, qy, pw, ph) {
                Some(w) => {
                    let p = Preview::new(w.hwnd(), pw as u32, ph as u32);
                    let s = p.state();
                    w.set_visible(false);
                    (Some(w), Some(p), Some(s))
                }
                None => (None, None, None),
            };
            // The program pane is editable until studio mode hands editing to the preview pane.
            gpu_preview::set_state_ptr(&state);
            gpu_preview::set_interactive(win.hwnd());
            ui.set_gpu_preview(true);
            // Keep both child windows glued to the layout + sync drags back to the model.
            let geo_timer = Timer::default();
            {
                let app_rc = app_rc.clone();
                let uiw = ui.as_weak();
                let mut last = (i32::MIN, i32::MIN, 0i32, 0i32);
                let mut last_pre = (i32::MIN, i32::MIN, 0i32, 0i32);
                let mut last_vis: Option<bool> = None;
                let mut last_vis_pre: Option<bool> = None;
                let mut last_studio: Option<bool> = None;
                geo_timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
                    let ui = match uiw.upgrade() { Some(u) => u, None => return };
                    let mut app = match app_rc.try_borrow_mut() { Ok(a) => a, Err(_) => return };
                    // Drag committed by the WndProc → persist into the edited scene's model.
                    if let Some((item, x, y, w, h)) = gpu_preview::take_drag_commit() {
                        let e = app.edit_idx();
                        if let Some(it) = app.scenes[e].items.iter_mut().find(|it| it.item.as_raw() == item) {
                            it.bx = x; it.by = y; it.bw = w; it.bh = h;
                        }
                    }
                    let sf = ui.window().scale_factor();
                    let studio = app.studio_mode;
                    let occluded = ui.get_preview_occluded();
                    // Program pane geometry.
                    let geo = (
                        (ui.get_pv_x() * sf) as i32,
                        (ui.get_pv_y() * sf) as i32,
                        (ui.get_pv_w() * sf).max(1.0) as i32,
                        (ui.get_pv_h() * sf).max(1.0) as i32,
                    );
                    if geo != last {
                        if let Some(w) = &app.preview_win { w.set_geometry(geo.0, geo.1, geo.2, geo.3); }
                        if (geo.2, geo.3) != (last.2, last.3) {
                            if let Some(p) = &app.preview { p.resize(geo.2 as u32, geo.3 as u32); }
                        }
                        last = geo;
                    }
                    // Preview (queued scene) pane geometry — only meaningful in studio mode.
                    let pgeo = (
                        (ui.get_pp_x() * sf) as i32,
                        (ui.get_pp_y() * sf) as i32,
                        (ui.get_pp_w() * sf).max(1.0) as i32,
                        (ui.get_pp_h() * sf).max(1.0) as i32,
                    );
                    if pgeo != last_pre {
                        if let Some(w) = &app.preview_pre_win { w.set_geometry(pgeo.0, pgeo.1, pgeo.2, pgeo.3); }
                        if (pgeo.2, pgeo.3) != (last_pre.2, last_pre.3) {
                            if let Some(p) = &app.preview_pre { p.resize(pgeo.2 as u32, pgeo.3 as u32); }
                        }
                        last_pre = pgeo;
                    }
                    // Visibility (Win32 airspace): hide whichever pane a modal overlaps;
                    // the preview pane only exists in studio mode.
                    let vis_pgm = !occluded;
                    if last_vis != Some(vis_pgm) {
                        if let Some(w) = &app.preview_win { w.set_visible(vis_pgm); }
                        last_vis = Some(vis_pgm);
                    }
                    let vis_pre = studio && !occluded;
                    if last_vis_pre != Some(vis_pre) {
                        if let Some(w) = &app.preview_pre_win { w.set_visible(vis_pre); }
                        last_vis_pre = Some(vis_pre);
                    }
                    // Editing target follows studio mode: the preview pane is editable in
                    // studio mode, the program pane otherwise.
                    if last_studio != Some(studio) {
                        if studio {
                            if let (Some(s), Some(w)) = (&app.preview_pre_state, &app.preview_pre_win) {
                                gpu_preview::set_state_ptr(s);
                                gpu_preview::set_interactive(w.hwnd());
                            }
                        } else if let (Some(s), Some(w)) = (&app.preview_state, &app.preview_win) {
                            gpu_preview::set_state_ptr(s);
                            gpu_preview::set_interactive(w.hwnd());
                        }
                        last_studio = Some(studio);
                    }
                });
            }
            {
                let mut a = app_rc.borrow_mut();
                a.preview = Some(preview);
                a.preview_win = Some(win);
                a.preview_state = Some(state);
                a.preview_pre = pre_preview;
                a.preview_pre_win = pre_win;
                a.preview_pre_state = pre_state;
                a.preview_timer = Some(geo_timer);
            }
            // Seed the GPU selection box from the current selection.
            refresh(&ui, &sm, &srm, &am, &app_rc.borrow());
        });
    }

    // Auto-quit support for screenshots.
    let autoquit = std::env::args().position(|a| a == "--autoquit").and_then(|i| std::env::args().nth(i + 1)).and_then(|s| s.parse::<u64>().ok());
    let aq = Timer::default();
    if let Some(ms) = autoquit { aq.start(TimerMode::SingleShot, Duration::from_millis(ms), || { slint::quit_event_loop().unwrap(); }); }

    // Diagnostic: dump the composited program frame to a PPM after it has settled.
    let dump_timer = Timer::default();
    if let Some(path) = dump_frame.clone() {
        let fa = dump_frame_arc.clone();
        dump_timer.start(TimerMode::SingleShot, Duration::from_millis(3000), move || {
            let lf = fa.lock().unwrap();
            if lf.width > 0 && lf.rgba.len() >= (lf.width * lf.height * 4) as usize {
                let (w, h) = (lf.width as usize, lf.height as usize);
                let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                for px in lf.rgba.chunks_exact(4) { out.push(px[0]); out.push(px[1]); out.push(px[2]); }
                let _ = std::fs::write(&path, out);
                eprintln!("[dump] wrote {}x{} frame to {path}", w, h);
            } else {
                eprintln!("[dump] no frame available (width={})", lf.width);
            }
        });
    }

    ui.run()?;

    drop(aq); drop(dump_timer); drop(timer); drop(gpu_setup);
    {
        let mut a = app.borrow_mut();
        // Flush any pending drag into the model so the final transform persists.
        if let Some((item, x, y, w, h)) = gpu_preview::take_drag_commit() {
            let act = a.active;
            if let Some(it) = a.scenes[act].items.iter_mut().find(|it| it.item.as_raw() == item) {
                it.bx = x; it.by = y; it.bw = w; it.bh = h;
            }
        }
        // Persist the final scene/source/filter/audio state while sources are
        // still alive, then tear down the preview + outputs + the frame tap (all
        // before the engine drops and calls obs_shutdown).
        save_scene_collection(&a);
        a.set_preview_showing(None); // balance the studio preview showing ref before teardown
        a.preview_timer.take();
        a.preview.take(); a.preview_win.take();
        a.preview_pre.take(); a.preview_pre_win.take();
        a.streaming.take(); a.recording.take(); a.tap.take();
    }
    Ok(())
}

/// The Slint window's native HWND, for parenting the GPU preview child window.
fn window_hwnd(ui: &AppWindow) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let slint_wh = ui.window().window_handle();
    match HasWindowHandle::window_handle(&slint_wh).ok()?.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}
