// SPDX-License-Identifier: GPL-2.0-or-later
//! Slint UI definition: the FRAMEDROP matte-theme window and its components.
//! The generated `AppWindow` and row/struct types are consumed across the app.

slint::slint! {
    import { LineEdit, ComboBox, CheckBox, ScrollView, TextEdit } from "std-widgets.slint";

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

    export struct SceneRow { name: string, active: bool }
    // Source groups (#24): `is-group` marks a collapsible group header; `child`
    // indents a grouped source; `collapsed` is the group's state. `slot` is the
    // visual row position (accounting for collapsed groups, so children of a
    // collapsed group fold away); a hidden row has slot < 0. The model index still
    // maps 1:1 to a row (callbacks use it), but the y-position uses `slot`.
    export struct SourceRow { name: string, visible: bool, locked: bool, selected: bool, browser: bool,
        tip: bool, is-group: bool, child: bool, collapsed: bool, slot: int, marked: bool }
    export struct AudioRow { name: string, muted: bool, volume: float, idx: int }
    // A row in the Hotkeys settings list: either a section header (header == true,
    // `label` is the group name) or a binding (id is the hotkey id, `combo` its key).
    export struct HotkeyRow { id: int, label: string, combo: string, header: bool }
    // A card in the "Add Source" picker. `is-scene` distinguishes a nestable
    // existing scene from a built-in source type; `id` is the source kind id or,
    // for scenes, the scene name.
    export struct AddSrcRow { id: string, name: string, desc: string, d: string, is-scene: bool }
    // An additional multistream destination row (#30) shown in the Stream settings.
    export struct StreamTargetRow { name: string, server: string, key: string, enabled: bool }
    // kind: 0=float, 1=int, 2=bool, 3=list
    export struct PropRow { key: string, label: string, kind: int, value: float, min: float, max: float, step: float, options: [string], suffix: string, value-text: string }
    // A scene-collection card (#27 UI): `summary` is the pre-formatted
    // "N Scenes • M Sources" line; `scenes` drives the empty-collection warning;
    // `active` marks the loaded collection (green accent + dot).
    export struct CollectionRow { name: string, scenes: int, summary: string, active: bool }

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

    // A label/value row in the performance dock (#35). `warn` reddens the value
    // when a lag/drop metric crosses its threshold.
    component StatRow inherits HorizontalLayout {
        in property <string> label;
        in property <string> value;
        in property <bool> warn: false;
        height: 16px;
        Text { text: root.label; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; horizontal-stretch: 1; }
        Text { text: root.value; color: root.warn ? #e06060 : Theme.text-main; font-size: 11px; font-weight: 600; vertical-alignment: center; horizontal-alignment: right; }
    }

    // A single row in the themed right-click context menu (#19).
    component CtxMenuItem inherits Rectangle {
        in property <string> label;
        in property <color> label-color: Theme.text-main;
        in property <bool> item-enabled: true;
        callback chosen;
        height: 30px; border-radius: 4px;
        background: (root.item-enabled && cmi-ta.has-hover) ? Theme.bg-row : transparent;
        HorizontalLayout {
            padding-left: 12px; padding-right: 12px;
            Text { text: root.label; color: root.item-enabled ? root.label-color : Theme.text-muted; font-size: 12px; vertical-alignment: center; horizontal-stretch: 1; }
        }
        cmi-ta := TouchArea { clicked => { if (root.item-enabled) { root.chosen(); } } }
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
        // Performance / stats dock (#35): CPU, memory, disk, render & encoding lag.
        in-out property <bool> show-stats: false;
        in property <string> st-cpu: "—";
        in property <string> st-mem: "—";
        in property <string> st-disk: "—";
        in property <string> st-frametime: "—";
        in property <string> st-renderlag: "0 (0.0%)";
        in property <string> st-enclag: "0 (0.0%)";
        in property <bool> st-renderlag-warn: false;
        in property <bool> st-enclag-warn: false;
        callback toggle-stats();
        // Transient toast/banner (start/stop errors, reconnect notices).
        in-out property <string> toast-msg;
        in property <bool> toast-error: false;
        in-out property <string> rtmp-server;
        in-out property <string> stream-key;
        // Multistream destinations (#30): extra RTMP targets beyond the primary above.
        in property <[StreamTargetRow]> stream-targets;
        callback add-stream-target();
        callback remove-stream-target(int);
        callback toggle-stream-target(int);
        callback set-stream-target-name(int, string);
        callback set-stream-target-server(int, string);
        callback set-stream-target-key(int, string);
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
        // black out the live preview. The source context menu DOES pop up at the cursor
        // and can extend over the preview, so it must hide the child window or its top
        // items (Properties/Filters/Crop) render behind the preview.
        // Full-window modals must black out the live preview (they sit over its
        // airspace). The source context menu is NOT here: it's capped + scrolled to
        // stay strictly below the preview pane, so it never enters that airspace and
        // the preview can keep running live behind it.
        out property <bool> preview-occluded:
            root.show-props || root.show-filter-props || root.show-add-filter
            || root.show-confirm || root.show_settings
            || root.show-add-audio || root.show-add-source || root.show-rename
            || root.show-src-rename
            || root.show-collection-rename
            || root.show-tip-config
            || root.show-crop;

        callback switch-scene(int);
        callback add-scene();
        callback delete-scene(int);
        callback duplicate-scene(int);
        callback duplicate-source(int);
        // Scene collections (#27): named scene/audio graphs, switchable at runtime.
        in property <[CollectionRow]> collections-info;
        in property <string> active-collection;
        in-out property <int> collection-index: 0;
        in-out property <string> collection-search;
        callback switch-collection(string);
        callback filter-collections();
        callback new-collection();
        callback duplicate-collection();
        callback delete-collection();
        callback rename-collection(string);
        in-out property <bool> show-collection-rename: false;
        in-out property <string> collection-rename-text;
        // Scene rename (in-app modal).
        callback rename-scene(int, string);
        in-out property <bool> show-rename: false;
        in-out property <string> rename-text;
        property <int> rename-idx: -1;
        // Source rename (in-app modal). Separate state from scene rename so the two
        // never collide; `src-rename-idx` is the item index in the edited scene.
        callback rename-source(int, string);
        in-out property <bool> show-src-rename: false;
        in-out property <string> src-rename-text;
        property <int> src-rename-idx: -1;
        callback select-source(int);
        // Single click on a source row (selects; a fast second click opens Properties).
        callback source-row-clicked(int);
        callback toggle-source-visible(int);
        callback toggle-source-lock(int);
        callback delete-source(int);
        callback reorder-source(int, float); // (from-index, delta-in-rows)
        callback remove-selected();
        callback move-up();
        callback move-down();
        // Transform helpers (#26): center the selected source on the canvas or
        // stretch it to fill the canvas.
        callback align-h();
        callback align-v();
        callback fit-source();
        // Source groups (#24): group/ungroup, add a source to an existing group,
        // remove a child from its group, and toggle a group's collapse state.
        callback group-source(int);
        callback ungroup-source(int);
        callback remove-from-group(int);
        callback toggle-group-collapse(int);
        // Multi-select grouping (#24): Ctrl-click toggles a row's mark; group-marked
        // collects the marked rows (new group, or adds them to a single marked group).
        callback toggle-mark(int);
        callback group-marked();
        // Context-menu state for the right-clicked source.
        property <bool> src-menu-is-group: false;
        property <bool> src-menu-is-child: false;
        // Multi-select summary for the menu: count of marked top-level leaves, and the
        // name of the single marked group when adding-to-existing applies (else "").
        in property <int> marked-count: 0;
        in property <string> marked-group: "";
        // Themed right-click context menu on a source row (#19). A custom in-app
        // overlay (not a native menu) so it matches the theme and its callbacks fire
        // reliably. Opened from the row's TouchArea on a right press, at the cursor.
        in-out property <bool> show-src-menu: false;
        property <int> src-menu-index: -1;
        // Name of the right-clicked source (seeds the Rename modal).
        property <string> src-menu-name;
        // Whether the right-clicked source is a browser (gates the Interact item).
        property <bool> src-menu-is-browser: false;
        // Whether the right-clicked source is a Tip Overlay (gates "Tip Settings").
        property <bool> src-menu-is-tip: false;
        property <length> src-menu-x;
        property <length> src-menu-y;
        // Source interaction (OBS's "Interact") for browser sources.
        callback toggle-interact();
        in property <bool> interacting;
        // Reload a browser source's page (OBS's "Refresh" / refreshnocache).
        callback refresh-browser(int);
        // UPI Tip Jar (#40): config modal for the tip overlay — UPI id, alert sound,
        // and the pairing QR (PC LAN URL + token) the companion app scans.
        callback open-tip-config();
        callback tip-apply();
        in-out property <bool> show-tip-config: false;
        in-out property <string> tip-upi;
        in-out property <bool> tip-sound: true;
        in property <image> tip-qr;
        in property <string> tip-pair;
        // FramDrop Pro (#40 Phase 2): Google sign-in + Firebase entitlement badge.
        callback sign-in-google();
        callback sign-out-account();
        in property <string> account-email;
        in property <string> account-uid;    // Firebase UID (shown so users can create their Firestore doc)
        in property <bool> account-pro: false;
        in property <bool> account-signing-in: false;
        in property <string> account-status; // last error/info line for the Account tab
        // Source crop (OBS's crop): trim source edges in source pixels.
        callback open-crop();
        callback confirm-crop(string, string, string, string); // l, t, r, b
        in-out property <bool> show-crop: false;
        in-out property <string> crop-left;
        in-out property <string> crop-top;
        in-out property <string> crop-right;
        in-out property <string> crop-bottom;
        in property <int> crop-src-w;
        in property <int> crop-src-h;
        callback add-source(string);
        // Categorized "Add Source" picker (replaces the old inline dropdown).
        callback open-add-source();
        callback set-add-category(string);
        callback set-add-search(string);
        callback select-add(int);
        callback confirm-add();
        callback add-scene-source(string);
        in-out property <bool> show-add-source: false;
        in property <[AddSrcRow]> add-rows;
        in-out property <string> add-active-cat: "all";
        in-out property <string> add-search-text;
        in property <int> add-selected: -1;
        in property <string> add-sel-name: "No source selected";
        in property <string> add-sel-cat: "—";
        in property <bool> add-can-add: false;
        in property <string> add-count: "0 items";
        callback toggle-record();
        // Pause/resume the in-progress recording (#31). `record-paused` reflects state.
        callback toggle-record-pause();
        in property <bool> record-paused: false;
        callback toggle-stream();
        callback nudge-source(float, float);
        callback resize-source(float, float);
        // Fired once at the start of a canvas drag (move or resize) so the app can
        // snapshot the source's transform for undo (Ctrl+Z reverts the whole drag).
        callback begin-transform();
        // Audio mixer (dynamic). audio-levels animates independently of the rows
        // so the meter updates without disrupting the volume sliders.
        in property <[AudioRow]> audio-sources;
        in property <[float]> audio-levels;
        property <bool> show-add-audio: false;
        callback add-audio(string);
        // Standalone audio sources that exist but aren't in the current scene — shown
        // in the add menu so a shared source can be re-added to this scene.
        in property <[AudioRow]> available-audio;
        callback add-audio-to-scene(int);
        callback set-audio-volume(int, float);
        callback toggle-audio-mute(int);
        callback remove-audio(int);
        callback open-audio-props(int);
        // Audio monitoring (#9), per-source sync offset + push-to-talk (#10).
        // These edit the source backing the open properties modal (audio sources).
        in-out property <int> prop-monitor: 0;   // 0 off / 1 monitor / 2 monitor+output
        in-out property <int> prop-sync: 0;       // sync offset, ms
        in-out property <bool> prop-ptt: false;   // push-to-talk (hold Right Ctrl)
        // Recording-track bitmask of the audio source in the open Properties (#31).
        in-out property <int> prop-tracks: 1;
        callback set-monitoring(int);
        callback set-sync-offset(float);
        callback set-ptt(bool);
        callback toggle-audio-track(int); // flip track bit `i` on the open source

        // Studio mode + transitions (#11). Scene switches run through a transition
        // source on the program channel; studio mode defers the swap to "Take".
        in property <bool> studio-mode: false;
        in-out property <int> preview-index: 0;
        in-out property <[string]> transitions: ["Cut", "Fade", "Stinger"];
        in-out property <int> transition-index: 1;
        in-out property <string> transition-ms: "300";
        // Stinger (#36): video file + program-swap point (ms).
        in-out property <string> stinger-path: "";
        in-out property <string> stinger-name: ""; // file name only, for display
        in-out property <string> stinger-point: "500";
        callback set-studio-mode(bool);
        callback set-transition(int);
        callback set-transition-ms(string);
        callback set-stinger-path(string);
        callback set-stinger-point(string);
        callback pick-stinger();
        callback take-transition();

        // Replay buffer (#13): keep the last N seconds, save a clip on demand.
        in property <bool> replay-active: false;
        callback toggle-replay();
        callback save-replay();

        // Dynamic hotkeys (#12, reworked): a scene-grouped list of binding rows
        // (Global section + per-scene switch/show-hide/mute), all unbound by default.
        // hk-listening holds the id of the row currently capturing a key (-1 = none).
        in property <[HotkeyRow]> hotkey-rows;
        in property <int> hk-listening: -1;
        in-out property <bool> hotkeys-enabled: true;
        callback rebind-hotkey(int);
        callback clear-hotkey(int);
        callback set-hotkeys-enabled(bool);
        // Per-source properties modal.
        callback open-props();
        callback apply-props();
        callback pick-prop-option(int);
        callback pick-image();
        callback pick-media();
        callback set-media-loop(bool);
        // Browser source: pick a local .html file (Local File mode).
        callback pick-html-file();
        in-out property <bool> show-props: false;
        in property <string> prop-type;
        in-out property <string> prop-url;
        in-out property <string> prop-text;
        // Text source (text_gdiplus) styling.
        in-out property <string> prop-font-face;
        in-out property <string> prop-font-size;
        in-out property <string> prop-text-color;
        // Swatch preview of prop-text-color (set from Rust; updates when the modal opens).
        in property <color> prop-color-preview: #ffffff;
        in-out property <bool> prop-font-bold;
        in-out property <bool> prop-font-italic;
        in property <string> prop-file;
        in-out property <bool> prop-loop;
        // Browser source content mode: 0 = Webpage URL, 1 = Local File, 2 = Custom HTML.
        in-out property <int> prop-browser-mode;
        in-out property <string> prop-html;
        in-out property <string> prop-css;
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
        // Set a path-typed property (kind 4, e.g. a LUT file) via a file picker.
        callback pick-filter-path(string);
        // Open the Filters modal for the selected source (from the context menu).
        callback open-filters();
        // Which filter kinds the current target source supports (drives the
        // add-filter menu: video filters like chroma key vs audio filters).
        in property <bool> filter-has-video: false;
        in property <bool> filter-has-audio: true;
        // Two-pane Filters modal state (managed in Slint).
        in-out property <int> filter-sel: -1;
        property <bool> show-add-filter: false;

        // In-app confirm modal (replaces native dialogs, which can stall the
        // event loop / hide behind the window). `confirm-yes` runs the action.
        in-out property <bool> show-confirm: false;
        in property <string> confirm-msg;
        // Confirm button label ("Stop" / "Start") + whether to style it as the
        // red destructive action (true) or the green go-ahead action (false).
        in property <string> confirm-action: "Stop";
        in property <bool> confirm-danger: true;
        callback confirm-yes();

        in-out property <bool> show_settings: false;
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
        // H.264 profile + B-frames (#29).
        in-out property <[string]> profiles: ["High", "Main", "Baseline"];
        in-out property <int> profile-index: 0;
        in-out property <string> bframes: "2";
        // Auto-configuration wizard (#32): picks encoder/bitrate/resolution/fps.
        in-out property <bool> show-autocfg: false;
        in-out property <string> autocfg-upload: "10";
        in-out property <bool> autocfg-quality: true;
        callback run-auto-config();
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
        icon: @image-url("../../../assets/icon-256.png");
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
                        // Scene collections (#27): switch between named scene/audio graphs.
                        HorizontalLayout {
                            spacing: 6px;
                            Text { text: "COLLECTION"; font-size: 11px; font-weight: 700; color: Theme.text-muted; letter-spacing: 1px; vertical-alignment: center; }
                            Rectangle { horizontal-stretch: 1; }
                            IconBtn { cmds: "M12 5V19 M5 12H19"; c: Theme.emerald-main; clicked => { root.new-collection(); } }
                            IconBtn { cmds: "M9 9h10v10H9z M5 15H4V5h10v1"; clicked => { root.duplicate-collection(); } }
                            IconBtn { cmds: "M4 20h4l10-10-4-4-10 10z M14 6l4 4";
                                clicked => { root.collection-rename-text = root.active-collection; root.show-collection-rename = true; } }
                            IconBtn { cmds: "M4 7h16 M9 7V5h6v2 M6 7l1 13h10l1-13"; c: #c0656e; clicked => { root.delete-collection(); } }
                        }
                        Rectangle { height: 6px; }
                        // Search box: filters the card list by name. Filtering happens
                        // Rust-side (Slint 1.16 has no string.contains) on `edited`.
                        Rectangle {
                            height: 32px; border-radius: 6px; background: Theme.bg-base;
                            border-width: 1px; border-color: Theme.border-panel;
                            HorizontalLayout {
                                padding-left: 10px; padding-right: 8px; spacing: 8px;
                                Ico { y: (parent.height - 16px)/2; commands: "M11 4a7 7 0 100 14 7 7 0 000-14z M20 20l-4-4"; c: Theme.text-muted; }
                                search-in := LineEdit {
                                    placeholder-text: "Search collections...";
                                    text <=> root.collection-search;
                                    edited => { root.filter-collections(); }
                                }
                            }
                        }
                        Rectangle { height: 8px; }
                        // Collection cards: icon + name (+ active dot / empty warning) +
                        // "N Scenes • M Sources". Active card gets the green accent.
                        for c[i] in root.collections-info : Rectangle {
                            height: 54px; border-radius: 6px;
                            background: c.active ? Theme.active-item : (ccard-ta.has-hover ? Theme.bg-row : transparent);
                            Rectangle { x: 0; width: 3px; height: parent.height - 12px; y: 6px;
                                border-radius: 1.5px; background: c.active ? Theme.emerald-main : transparent; }
                            HorizontalLayout {
                                padding-left: 10px; padding-right: 10px; spacing: 10px;
                                Rectangle {
                                    width: 38px; height: 38px; y: (parent.height - 38px)/2;
                                    border-radius: 9px; background: Theme.bg-card;
                                    Ico { commands: "M3 5h18v11H3z M9 20h6 M12 16v4";
                                        c: c.active ? Theme.emerald-main : Theme.text-muted; }
                                }
                                VerticalLayout {
                                    alignment: center; spacing: 3px;
                                    HorizontalLayout {
                                        spacing: 7px; alignment: start;
                                        Text { text: c.name; color: Theme.text-main; font-size: 13px;
                                            font-weight: 600; vertical-alignment: center; overflow: elide; }
                                        if c.active : Rectangle { width: 8px; height: 8px; border-radius: 4px;
                                            y: (parent.height - 8px)/2; background: Theme.emerald-main; }
                                        if c.scenes == 0 : Ico { width: 15px; height: 15px;
                                            commands: "M12 4L3 19h18z M12 10v4 M12 17h.01"; c: #e0a060; }
                                    }
                                    Text { text: c.summary;
                                        color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                                }
                                Rectangle { horizontal-stretch: 1; }
                            }
                            ccard-ta := TouchArea {
                                clicked => { root.switch-collection(c.name); }
                                double-clicked => {
                                    root.collection-rename-text = c.name;
                                    root.show-collection-rename = true;
                                }
                            }
                        }
                        Rectangle { height: 8px; }
                        Divider { height: 1px; }
                        Rectangle { height: 8px; }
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
                            Text { x: 16px; width: parent.width - 132px; overflow: elide; text: s.name; color: s.active ? Theme.emerald-main : (is-preview ? #e0a060 : Theme.text-muted); font-weight: 500; vertical-alignment: center; }
                            srow-ta := TouchArea { clicked => { root.switch-scene(i); } double-clicked => { root.rename-idx = i; root.rename-text = s.name; root.show-rename = true; } }
                            // PGM / PRE tags when studio mode is active (left of the action icons).
                            if root.studio-mode && s.active : Text { x: parent.width - 116px; text: "PGM"; color: Theme.emerald-main; font-size: 9px; font-weight: 700; letter-spacing: 1px; vertical-alignment: center; }
                            if is-preview && !s.active : Text { x: parent.width - 114px; text: "PRE"; color: #e0a060; font-size: 9px; font-weight: 700; letter-spacing: 1px; vertical-alignment: center; }
                            // Duplicate scene (copy icon): clones the scene with all sources.
                            IconBtn {
                                x: parent.width - 76px; y: (parent.height - 16px) / 2;
                                cmds: "M9 9h10v10H9z M5 15H4V5h10v1"; c: Theme.text-muted;
                                clicked => { root.duplicate-scene(i); }
                            }
                            // Rename scene (pencil). Opens the in-app rename modal (double-click
                            // the row works too). Always shown so its TouchArea doesn't fight hover.
                            IconBtn {
                                x: parent.width - 52px; y: (parent.height - 16px) / 2;
                                cmds: "M4 20h4l10-10-4-4-10 10z M14 6l4 4"; c: Theme.text-muted;
                                clicked => { root.rename-idx = i; root.rename-text = s.name; root.show-rename = true; }
                            }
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
                                // DIAGNOSTIC: reverted to the original drag math (no begin-transform
                                // staging, element-relative deltas) to confirm whether the undo
                                // drag-staging caused the transform bug.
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
                                    // DIAGNOSTIC: reverted to the original resize math (see move-ta).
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
                        // Fade duration (ms) — only meaningful for the Fade transition.
                        if root.transition-index == 1 : Rectangle {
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
                        if root.transition-index == 1 : Text { text: "ms"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                        // Stinger (#36): video file + swap point (ms).
                        if root.transition-index == 2 : Rectangle {
                            width: 96px; height: 28px; y: 7px; border-radius: 3px;
                            background: Theme.bg-card; border-width: 1px; border-color: Theme.border-panel;
                            Text {
                                width: parent.width - 12px; x: 6px; vertical-alignment: center;
                                color: root.stinger-name == "" ? Theme.text-muted : Theme.text-main;
                                font-size: 11px; overflow: elide;
                                text: root.stinger-name == "" ? "No video" : root.stinger-name;
                            }
                            TouchArea { clicked => { root.pick-stinger(); } }
                        }
                        if root.transition-index == 2 : Rectangle {
                            width: 56px; height: 28px; y: 7px; border-radius: 3px; background: Theme.emerald-main;
                            Text { text: "BROWSE"; color: #000; font-weight: 700; font-size: 9px; letter-spacing: 0.5px; }
                            TouchArea { clicked => { root.pick-stinger(); } }
                        }
                        if root.transition-index == 2 : Rectangle {
                            width: 64px; height: 28px; y: 7px; background: Theme.bg-card; border-radius: 3px;
                            border-width: 1px; border-color: Theme.border-panel;
                            TextInput {
                                width: parent.width - 12px; x: 6px; horizontal-alignment: center;
                                vertical-alignment: center; color: Theme.text-main; font-size: 12px;
                                input-type: number; text: root.stinger-point;
                                edited => { root.stinger-point = self.text; root.set-stinger-point(self.text); }
                                accepted => { root.set-stinger-point(self.text); }
                            }
                        }
                        if root.transition-index == 2 : Text { text: "swap ms"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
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
                                // Per-source actions (props/crop/interact/reorder) now live in the
                                // right-click context menu on each row (#19); the toolbar keeps only
                                // add and delete-selected so it no longer piles up every action.
                                IconBtn { cmds: "M12 5V19 M5 12H19"; clicked => { root.open-add-source(); } }
                                IconBtn { cmds: "M5 12H19"; clicked => { root.remove-selected(); } }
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
                                    visible: src.slot >= 0; // child of a collapsed group → folded away
                                    height: srcbox.row-h;
                                    width: parent.width;
                                    x: 0;
                                    y: src.slot * srcbox.pitch - srcbox.scroll-y + (i == srcbox.drag-index ? srcbox.drag-dy : 0px);
                                    border-radius: 3px;
                                    // Emerald outline for the row being dragged or marked for multi-select.
                                    border-width: (i == srcbox.drag-index || src.marked) ? 1px : 0px;
                                    border-color: Theme.emerald-main;
                                    background: src.selected ? #173a30 : (src.marked ? #122e28 : (src.is-group ? Theme.bg-card : (src.visible ? Theme.bg-row : transparent)));
                                    // Drag/select sits behind; icon buttons (on top) capture their own clicks.
                                    drag-ta := TouchArea {
                                        property <length> py;
                                        // True while the current left-press is a Ctrl-click (toggles a mark
                                        // for multi-select instead of selecting/dragging). Reset each press.
                                        property <bool> ctrl-click;
                                        mouse-cursor: grab;
                                        pointer-event(e) => {
                                            // Right press → open the themed context menu at the cursor.
                                            if (e.kind == PointerEventKind.down && e.button == PointerEventButton.right) {
                                                // Right-clicking an already-marked row keeps the multi-select
                                                // set (so "Group Selected" stays available); right-clicking an
                                                // unmarked row makes a fresh single selection.
                                                if (!src.marked) { root.select-source(i); }
                                                root.src-menu-index = i;
                                                root.src-menu-name = src.name;
                                                root.src-menu-is-browser = src.browser;
                                                root.src-menu-is-tip = src.tip;
                                                root.src-menu-is-group = src.is-group;
                                                root.src-menu-is-child = src.child;
                                                root.src-menu-x = self.absolute-position.x + self.mouse-x;
                                                root.src-menu-y = self.absolute-position.y + self.mouse-y;
                                                root.show-src-menu = true;
                                            } else if (e.kind == PointerEventKind.down && e.button == PointerEventButton.left) {
                                                self.ctrl-click = e.modifiers.control;
                                                if (e.modifiers.control) {
                                                    root.toggle-mark(i); // Ctrl-click: add/remove from selection
                                                } else {
                                                    srcbox.drag-index = i; self.py = self.mouse-y;
                                                }
                                            }
                                            if (e.kind == PointerEventKind.up && e.button == PointerEventButton.left) {
                                                if (!self.ctrl-click && srcbox.drag-index == i) {
                                                    root.reorder-source(i, srcbox.drag-dy / srcbox.pitch);
                                                }
                                                srcbox.drag-index = -1;
                                                srcbox.drag-dy = 0px;
                                            }
                                        }
                                        moved => { if (!self.ctrl-click && srcbox.drag-index == i) { srcbox.drag-dy = self.mouse-y - self.py; } }
                                        // Plain click selects; a fast second click on the same row opens
                                        // Properties (double-click detected in Rust). Ctrl-click is handled
                                        // in pointer-event above and must not also select.
                                        clicked => { if (!self.ctrl-click) { root.source-row-clicked(i); } }
                                    }
                                    HorizontalLayout {
                                        // Indent grouped children so the hierarchy reads at a glance.
                                        padding-left: src.child ? 24px : 10px; padding-right: 10px; spacing: 8px;
                                        // Group header: a collapse chevron instead of the eye/lock pair.
                                        if src.is-group : IconBtn {
                                            cmds: src.collapsed ? "M9 6l6 6-6 6" : "M6 9l6 6 6-6";
                                            c: Theme.text-main;
                                            clicked => { root.toggle-group-collapse(i); }
                                        }
                                        if !src.is-group : IconBtn {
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
                                        Text { text: src.name;
                                            color: src.is-group ? Theme.text-main : (src.visible ? Theme.text-main : Theme.text-muted);
                                            font-weight: src.is-group ? 700 : 400; vertical-alignment: center; horizontal-stretch: 1; }
                                        // Group rows don't have per-source Properties.
                                        if !src.is-group : IconBtn {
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
                        // Performance dock toggle (#35).
                        Rectangle {
                            width: 54px; height: 22px; y: 6px; border-radius: 3px;
                            background: root.show-stats ? Theme.active-item : Theme.bg-card;
                            border-width: 1px; border-color: root.show-stats ? Theme.emerald-main : Theme.border-panel;
                            Text { text: "STATS"; font-size: 10px; font-weight: 700; letter-spacing: 1px;
                                color: root.show-stats ? Theme.emerald-main : Theme.text-muted; }
                            TouchArea { clicked => { root.toggle-stats(); } }
                        }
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
                                            clicked => { root.toggle-audio-mute(a.idx); }
                                        }
                                        IconBtn {
                                            cmds: "M4 7h10 M18 7h2 M4 17h2 M10 17h10 M14 5v4 M6 15v4";
                                            clicked => { root.open-audio-props(a.idx); }
                                        }
                                        IconBtn {
                                            cmds: "M4 7h16 M9 7V5h6v2 M6 7l1 13h10l1-13 M10 11v5 M14 11v5";
                                            c: #c0656e;
                                            clicked => { root.remove-audio(a.idx); }
                                        }
                                    }
                                    HSlider {
                                        minimum: 0; maximum: 100; value: a.volume;
                                        fill: Theme.slider-blue;
                                        changed(v) => { root.set-audio-volume(a.idx, v); }
                                    }
                                    Rectangle {
                                        height: 6px; background: Theme.bg-base; border-radius: 2px; clip: true;
                                        property <float> lvl: a.muted ? 0.0 : root.audio-levels[a.idx];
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
                                // Existing shared sources not in this scene → re-add to scene.
                                if root.available-audio.length > 0 : VerticalLayout {
                                    spacing: 4px;
                                    Text { text: "ADD TO THIS SCENE"; color: Theme.text-muted; font-size: 9px; font-weight: 700; letter-spacing: 1px; }
                                    for a in root.available-audio : Rectangle {
                                        height: 32px; border-radius: 3px; background: aata.has-hover ? Theme.bg-row : Theme.bg-card;
                                        Text { x: 10px; text: "+ " + a.name; color: Theme.text-main; font-size: 12px; vertical-alignment: center; }
                                        aata := TouchArea { clicked => { root.add-audio-to-scene(a.idx); root.show-add-audio = false; } }
                                    }
                                    Divider { height: 1px; }
                                    Text { text: "NEW DEVICE"; color: Theme.text-muted; font-size: 9px; font-weight: 700; letter-spacing: 1px; }
                                }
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
                                Rectangle {
                                    height: 34px; border-radius: 3px; background: Theme.bg-row;
                                    Text { text: "+ Music / Audio File"; color: Theme.text-main; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                                    TouchArea { clicked => { root.add-audio("music"); root.show-add-audio = false; } }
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
                            // Pause / resume (#31) — only meaningful while recording.
                            if root.recording : Rectangle {
                                height: 32px; border-radius: 3px;
                                background: root.record-paused ? Theme.active-item : Theme.bg-row;
                                border-width: 1px; border-color: root.record-paused ? #e0a060 : Theme.border-panel;
                                Text { text: root.record-paused ? "▶  RESUME RECORDING" : "❚❚  PAUSE RECORDING";
                                    color: root.record-paused ? #e0a060 : Theme.text-muted; font-size: 11px; font-weight: 600; letter-spacing: 1px; }
                                TouchArea { clicked => { root.toggle-record-pause(); } }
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
                            border-radius: 3px; background: root.confirm-danger ? #c0392b : Theme.emerald-main; horizontal-stretch: 1;
                            Text { text: root.confirm-action; color: root.confirm-danger ? Theme.text-main : #000; font-weight: 700; font-size: 12px; letter-spacing: 1px; }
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

        // ===================== PERFORMANCE / STATS DOCK (#35) =====================
        // Non-modal floating panel, bottom-right above the status bar. Lets a
        // streamer watch CPU / encoding load and disk headroom while live.
        if root.show-stats : Rectangle {
            width: 250px;
            height: dock-col.preferred-height + 24px;
            x: parent.width - self.width - 14px;
            y: parent.height - self.height - 44px;
            background: #161616f0;
            border-radius: 6px;
            border-width: 1px;
            border-color: Theme.border-panel;
            dock-col := VerticalLayout {
                padding: 12px; spacing: 7px;
                HorizontalLayout {
                    Text { text: "PERFORMANCE"; color: Theme.text-main; font-size: 11px; font-weight: 700; letter-spacing: 1px; }
                    Rectangle { horizontal-stretch: 1; }
                    Rectangle {
                        width: 16px; height: 16px;
                        Text { text: "✕"; color: Theme.text-muted; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                        TouchArea { clicked => { root.toggle-stats(); } }
                    }
                }
                Rectangle { height: 1px; background: Theme.border-panel; }
                StatRow { label: "CPU"; value: root.st-cpu; }
                StatRow { label: "Memory"; value: root.st-mem; }
                StatRow { label: "Disk free"; value: root.st-disk; }
                StatRow { label: "Avg frame"; value: root.st-frametime; }
                StatRow { label: "Render lag"; value: root.st-renderlag; warn: root.st-renderlag-warn; }
                StatRow { label: "Encoding lag"; value: root.st-enclag; warn: root.st-enclag-warn; }
                Rectangle { height: 1px; background: Theme.border-panel; }
                StatRow { label: "FPS"; value: root.stat-fps; }
                StatRow { label: "Dropped"; value: root.stat-dropped; warn: root.stat-dropped-warn; }
                StatRow { label: "Bitrate"; value: root.stat-bitrate; }
            }
        }

        // ===================== RENAME SCENE MODAL =====================
        if root.show-rename : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea {}
            Rectangle {
                width: 380px; height: 180px; background: Theme.bg-panel;
                border-width: 1px; border-color: Theme.border-panel; border-radius: 8px;
                VerticalLayout {
                    padding: 20px; spacing: 14px;
                    Text { text: "RENAME SCENE"; color: Theme.text-main; font-size: 12px; font-weight: 700; letter-spacing: 1px; }
                    rne := LineEdit { text <=> root.rename-text; placeholder-text: "Scene name";
                        accepted => { root.rename-scene(root.rename-idx, root.rename-text); root.show-rename = false; } }
                    Rectangle { vertical-stretch: 1; }
                    HorizontalLayout {
                        spacing: 10px; alignment: end;
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px;
                            background: rnc.has-hover ? Theme.bg-row : Theme.bg-card;
                            border-width: 1px; border-color: Theme.border-panel;
                            Text { text: "Cancel"; color: Theme.text-main; horizontal-alignment: center; vertical-alignment: center; }
                            rnc := TouchArea { clicked => { root.show-rename = false; } }
                        }
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px; background: Theme.emerald-main;
                            Text { text: "Save"; color: #000; font-weight: 700; horizontal-alignment: center; vertical-alignment: center; }
                            TouchArea { clicked => { root.rename-scene(root.rename-idx, root.rename-text); root.show-rename = false; } }
                        }
                    }
                }
            }
        }

        // ===================== RENAME SOURCE MODAL =====================
        if root.show-src-rename : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea {}
            Rectangle {
                width: 380px; height: 180px; background: Theme.bg-panel;
                border-width: 1px; border-color: Theme.border-panel; border-radius: 8px;
                VerticalLayout {
                    padding: 20px; spacing: 14px;
                    Text { text: "RENAME SOURCE"; color: Theme.text-main; font-size: 12px; font-weight: 700; letter-spacing: 1px; }
                    LineEdit { text <=> root.src-rename-text; placeholder-text: "Source name";
                        accepted => { root.rename-source(root.src-rename-idx, root.src-rename-text); root.show-src-rename = false; } }
                    Rectangle { vertical-stretch: 1; }
                    HorizontalLayout {
                        spacing: 10px; alignment: end;
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px;
                            background: srnc.has-hover ? Theme.bg-row : Theme.bg-card;
                            border-width: 1px; border-color: Theme.border-panel;
                            Text { text: "Cancel"; color: Theme.text-main; horizontal-alignment: center; vertical-alignment: center; }
                            srnc := TouchArea { clicked => { root.show-src-rename = false; } }
                        }
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px; background: Theme.emerald-main;
                            Text { text: "Save"; color: #000; font-weight: 700; horizontal-alignment: center; vertical-alignment: center; }
                            TouchArea { clicked => { root.rename-source(root.src-rename-idx, root.src-rename-text); root.show-src-rename = false; } }
                        }
                    }
                }
            }
        }

        // ===================== TIP JAR CONFIG MODAL (#40) =====================
        if root.show-tip-config : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea {}
            Rectangle {
                width: 460px; height: 470px; background: Theme.bg-panel;
                border-width: 1px; border-color: Theme.border-panel; border-radius: 8px;
                VerticalLayout {
                    padding: 22px; spacing: 12px;
                    Text { text: "TIP JAR"; color: Theme.text-main; font-size: 12px; font-weight: 700; letter-spacing: 1px; }
                    Text { text: "Your UPI ID"; color: Theme.text-muted; font-size: 11px; }
                    LineEdit { text <=> root.tip-upi; placeholder-text: "name@bank"; }
                    CheckBox { text: "Play sound on tip"; checked <=> root.tip-sound; }
                    Text { text: "Pair the companion app — scan this:"; color: Theme.text-muted; font-size: 11px; }
                    HorizontalLayout {
                        alignment: center;
                        Rectangle {
                            width: 168px; height: 168px; background: white; border-radius: 6px;
                            Image { width: 160px; height: 160px; source: root.tip-qr; image-rendering: pixelated; }
                        }
                    }
                    Text { text: root.tip-pair; color: Theme.text-muted; font-size: 10px;
                        horizontal-alignment: center; wrap: word-wrap; }
                    Rectangle { vertical-stretch: 1; }
                    HorizontalLayout {
                        spacing: 10px; alignment: end;
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px;
                            background: tipc.has-hover ? Theme.bg-row : Theme.bg-card;
                            border-width: 1px; border-color: Theme.border-panel;
                            Text { text: "Close"; color: Theme.text-main; horizontal-alignment: center; vertical-alignment: center; }
                            tipc := TouchArea { clicked => { root.show-tip-config = false; } }
                        }
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px; background: Theme.emerald-main;
                            Text { text: "Save"; color: #000; font-weight: 700; horizontal-alignment: center; vertical-alignment: center; }
                            TouchArea { clicked => { root.tip-apply(); } }
                        }
                    }
                }
            }
        }

        // ===================== RENAME COLLECTION MODAL (#27) =====================
        if root.show-collection-rename : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea {}
            Rectangle {
                width: 380px; height: 180px; background: Theme.bg-panel;
                border-width: 1px; border-color: Theme.border-panel; border-radius: 8px;
                VerticalLayout {
                    padding: 20px; spacing: 14px;
                    Text { text: "RENAME COLLECTION"; color: Theme.text-main; font-size: 12px; font-weight: 700; letter-spacing: 1px; }
                    LineEdit { text <=> root.collection-rename-text; placeholder-text: "Collection name";
                        accepted => { root.rename-collection(root.collection-rename-text); root.show-collection-rename = false; } }
                    Rectangle { vertical-stretch: 1; }
                    HorizontalLayout {
                        spacing: 10px; alignment: end;
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px;
                            background: crnc.has-hover ? Theme.bg-row : Theme.bg-card;
                            border-width: 1px; border-color: Theme.border-panel;
                            Text { text: "Cancel"; color: Theme.text-main; horizontal-alignment: center; vertical-alignment: center; }
                            crnc := TouchArea { clicked => { root.show-collection-rename = false; } }
                        }
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px; background: Theme.emerald-main;
                            Text { text: "Save"; color: #000; font-weight: 700; horizontal-alignment: center; vertical-alignment: center; }
                            TouchArea { clicked => { root.rename-collection(root.collection-rename-text); root.show-collection-rename = false; } }
                        }
                    }
                }
            }
        }

        // ===================== AUTO-CONFIGURE WIZARD (#32) =====================
        if root.show-autocfg : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea {}
            Rectangle {
                width: 440px; height: 300px; background: Theme.bg-panel;
                border-width: 1px; border-color: Theme.border-panel; border-radius: 10px;
                VerticalLayout {
                    padding: 22px; spacing: 14px;
                    Text { text: "AUTO-CONFIGURE"; color: Theme.text-main; font-size: 13px; font-weight: 700; letter-spacing: 1px; }
                    Text { text: "Pick the best encoder and a resolution / bitrate / FPS your connection can sustain. Review the filled-in values, then Save.";
                        color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                    HorizontalLayout {
                        spacing: 10px;
                        Text { text: "Upload speed"; color: Theme.text-main; font-size: 12px; vertical-alignment: center; width: 130px; }
                        LineEdit { horizontal-stretch: 1; text <=> root.autocfg-upload; input-type: number; }
                        Text { text: "Mbps"; color: Theme.text-muted; font-size: 12px; vertical-alignment: center; }
                    }
                    HorizontalLayout {
                        spacing: 10px;
                        Text { text: "Optimize for"; color: Theme.text-main; font-size: 12px; vertical-alignment: center; width: 130px; }
                        Rectangle {
                            width: 110px; height: 30px; border-radius: 6px;
                            background: root.autocfg-quality ? Theme.active-item : Theme.bg-row;
                            border-width: 1px; border-color: root.autocfg-quality ? Theme.emerald-main : Theme.border-panel;
                            Text { text: "Quality"; color: root.autocfg-quality ? Theme.emerald-main : Theme.text-muted; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                            TouchArea { clicked => { root.autocfg-quality = true; } }
                        }
                        Rectangle {
                            width: 130px; height: 30px; border-radius: 6px;
                            background: !root.autocfg-quality ? Theme.active-item : Theme.bg-row;
                            border-width: 1px; border-color: !root.autocfg-quality ? Theme.emerald-main : Theme.border-panel;
                            Text { text: "Performance"; color: !root.autocfg-quality ? Theme.emerald-main : Theme.text-muted; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                            TouchArea { clicked => { root.autocfg-quality = false; } }
                        }
                    }
                    Rectangle { vertical-stretch: 1; }
                    HorizontalLayout {
                        spacing: 10px; alignment: end;
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px;
                            background: acc.has-hover ? Theme.bg-row : Theme.bg-card;
                            border-width: 1px; border-color: Theme.border-panel;
                            Text { text: "Cancel"; color: Theme.text-main; horizontal-alignment: center; vertical-alignment: center; }
                            acc := TouchArea { clicked => { root.show-autocfg = false; } }
                        }
                        Rectangle {
                            width: 120px; height: 36px; border-radius: 6px; background: Theme.emerald-main;
                            Text { text: "Apply"; color: #000; font-weight: 700; horizontal-alignment: center; vertical-alignment: center; }
                            TouchArea { clicked => { root.run-auto-config(); root.show-autocfg = false; } }
                        }
                    }
                }
            }
        }

        // ===================== CROP SOURCE MODAL =====================
        if root.show-crop : Rectangle {
            width: parent.width; height: parent.height; background: #000000cc;
            TouchArea {}
            Rectangle {
                width: 420px; height: 320px; background: Theme.bg-panel;
                border-width: 1px; border-color: Theme.border-panel; border-radius: 8px;
                VerticalLayout {
                    padding: 22px; spacing: 14px;
                    Text { text: "CROP SOURCE"; color: Theme.text-main; font-size: 12px; font-weight: 700; letter-spacing: 1px; }
                    Text {
                        text: "Trim edges in source pixels (" + root.crop-src-w + " × " + root.crop-src-h + " px).";
                        color: Theme.text-muted; font-size: 11px;
                    }
                    HorizontalLayout {
                        spacing: 14px;
                        VerticalLayout {
                            spacing: 5px;
                            Text { text: "Left"; color: Theme.text-muted; font-size: 11px; }
                            LineEdit { text <=> root.crop-left; input-type: number; placeholder-text: "0"; }
                        }
                        VerticalLayout {
                            spacing: 5px;
                            Text { text: "Top"; color: Theme.text-muted; font-size: 11px; }
                            LineEdit { text <=> root.crop-top; input-type: number; placeholder-text: "0"; }
                        }
                    }
                    HorizontalLayout {
                        spacing: 14px;
                        VerticalLayout {
                            spacing: 5px;
                            Text { text: "Right"; color: Theme.text-muted; font-size: 11px; }
                            LineEdit { text <=> root.crop-right; input-type: number; placeholder-text: "0"; }
                        }
                        VerticalLayout {
                            spacing: 5px;
                            Text { text: "Bottom"; color: Theme.text-muted; font-size: 11px; }
                            LineEdit { text <=> root.crop-bottom; input-type: number; placeholder-text: "0"; }
                        }
                    }
                    Rectangle { vertical-stretch: 1; }
                    HorizontalLayout {
                        spacing: 10px; alignment: end;
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px;
                            background: crrst.has-hover ? Theme.bg-row : Theme.bg-card;
                            border-width: 1px; border-color: Theme.border-panel;
                            Text { text: "Reset"; color: Theme.text-main; horizontal-alignment: center; vertical-alignment: center; }
                            crrst := TouchArea { clicked => {
                                root.crop-left = "0"; root.crop-top = "0"; root.crop-right = "0"; root.crop-bottom = "0";
                            } }
                        }
                        Rectangle { horizontal-stretch: 1; }
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px;
                            background: crc.has-hover ? Theme.bg-row : Theme.bg-card;
                            border-width: 1px; border-color: Theme.border-panel;
                            Text { text: "Cancel"; color: Theme.text-main; horizontal-alignment: center; vertical-alignment: center; }
                            crc := TouchArea { clicked => { root.show-crop = false; } }
                        }
                        Rectangle {
                            width: 90px; height: 36px; border-radius: 6px; background: Theme.emerald-main;
                            Text { text: "Apply"; color: #000; font-weight: 700; horizontal-alignment: center; vertical-alignment: center; }
                            TouchArea { clicked => {
                                root.confirm-crop(root.crop-left, root.crop-top, root.crop-right, root.crop-bottom);
                                root.show-crop = false;
                            } }
                        }
                    }
                }
            }
        }

        // ===================== SOURCE CONTEXT MENU (#19) =====================
        // Themed in-app popup (matches the app theme; replaces the native menu).
        // Opened at the cursor from a source row's right press. The full-window
        // backdrop dismisses it on an outside click. It is capped to the space
        // BELOW the preview pane and scrolls if taller, so it never overlaps the
        // GPU-preview child window — which is why it's absent from preview-occluded.
        if root.show-src-menu : Rectangle {
            width: parent.width; height: parent.height;
            TouchArea {
                clicked => { root.show-src-menu = false; }
                pointer-event(e) => {
                    if (e.kind == PointerEventKind.down && e.button == PointerEventButton.right) { root.show-src-menu = false; }
                }
            }
            Rectangle {
                width: 196px;
                // Available vertical room below the preview pane. The menu is capped to
                // this (scrolling when its content is taller) so it can never grow up
                // into the preview's airspace and get hidden behind the GPU window.
                property <length> avail: parent.height - (root.pv-y + root.pv-h) - 12px;
                height: min(menucol.preferred-height, self.avail);
                // x clamped >= 6px so it can't clip the window's left/right edge; y kept
                // below the preview's bottom so it always stays clear of the preview.
                x: max(6px, min(root.src-menu-x, parent.width - self.width - 6px));
                y: max(root.pv-y + root.pv-h + 6px, min(root.src-menu-y, parent.height - self.height - 6px));
                background: Theme.bg-card;
                border-width: 1px; border-color: Theme.border-panel; border-radius: 7px;
                clip: true;
                TouchArea {} // swallow clicks on gaps so the backdrop doesn't close it
                ScrollView {
                    menucol := VerticalLayout {
                    padding: 5px; spacing: 1px;
                    // Rename works for leaves and groups (seeds the modal with the
                    // current name, taken from the clicked row).
                    CtxMenuItem { label: "Rename"; chosen => { root.show-src-menu = false; root.src-rename-idx = root.src-menu-index; root.src-rename-text = root.src-menu-name; root.show-src-rename = true; } }
                    // Per-source actions (hidden for a group header, which has no source).
                    if !root.src-menu-is-group : CtxMenuItem { label: "Properties"; chosen => { root.show-src-menu = false; root.select-source(root.src-menu-index); root.open-props(); } }
                    if !root.src-menu-is-group : CtxMenuItem { label: "Filters"; chosen => { root.show-src-menu = false; root.select-source(root.src-menu-index); root.open-filters(); } }
                    if !root.src-menu-is-group : CtxMenuItem { label: "Crop"; chosen => { root.show-src-menu = false; root.select-source(root.src-menu-index); root.open-crop(); } }
                    if !root.src-menu-is-group : CtxMenuItem { label: "Interact"; item-enabled: root.src-menu-is-browser; chosen => { root.show-src-menu = false; root.select-source(root.src-menu-index); root.toggle-interact(); } }
                    if root.src-menu-is-browser : CtxMenuItem { label: "Refresh"; chosen => { root.show-src-menu = false; root.refresh-browser(root.src-menu-index); } }
                    if root.src-menu-is-tip : CtxMenuItem { label: "Tip Settings"; chosen => { root.show-src-menu = false; root.open-tip-config(); } }
                    Rectangle { height: 1px; background: Theme.border-panel; }
                    CtxMenuItem { label: "Toggle Visibility"; chosen => { root.show-src-menu = false; root.toggle-source-visible(root.src-menu-index); } }
                    CtxMenuItem { label: "Toggle Lock"; chosen => { root.show-src-menu = false; root.toggle-source-lock(root.src-menu-index); } }
                    Rectangle { height: 1px; background: Theme.border-panel; }
                    CtxMenuItem { label: "Move Up"; chosen => { root.show-src-menu = false; root.select-source(root.src-menu-index); root.move-up(); } }
                    CtxMenuItem { label: "Move Down"; chosen => { root.show-src-menu = false; root.select-source(root.src-menu-index); root.move-down(); } }
                    // Transform helpers — top-level items + groups (not group children,
                    // whose transform is group-local, #24/#26).
                    if !root.src-menu-is-child : Rectangle { height: 1px; background: Theme.border-panel; }
                    if !root.src-menu-is-child : CtxMenuItem { label: "Center Horizontally"; chosen => { root.show-src-menu = false; root.select-source(root.src-menu-index); root.align-h(); } }
                    if !root.src-menu-is-child : CtxMenuItem { label: "Center Vertically"; chosen => { root.show-src-menu = false; root.select-source(root.src-menu-index); root.align-v(); } }
                    if !root.src-menu-is-child : CtxMenuItem { label: "Fit to Screen"; chosen => { root.show-src-menu = false; root.select-source(root.src-menu-index); root.fit-source(); } }
                    // Grouping (#24).
                    Rectangle { height: 1px; background: Theme.border-panel; }
                    if root.src-menu-is-group : CtxMenuItem { label: "Ungroup"; chosen => { root.show-src-menu = false; root.ungroup-source(root.src-menu-index); } }
                    // Single-source group (no multi-select active).
                    if (!root.src-menu-is-group && !root.src-menu-is-child && root.marked-count < 2 && root.marked-group == "") : CtxMenuItem { label: "Group"; chosen => { root.show-src-menu = false; root.group-source(root.src-menu-index); } }
                    // Multi-select: collect Ctrl-clicked rows into a new group, or add
                    // them to the one marked group. Reliable single path (#24).
                    if (root.marked-group == "" && root.marked-count >= 2) : CtxMenuItem { label: "Group Selected (" + root.marked-count + ")"; chosen => { root.show-src-menu = false; root.group-marked(); } }
                    if (root.marked-group != "" && root.marked-count >= 1) : CtxMenuItem { label: "Add Selected to " + root.marked-group; chosen => { root.show-src-menu = false; root.group-marked(); } }
                    if root.src-menu-is-child : CtxMenuItem { label: "Remove from Group"; chosen => { root.show-src-menu = false; root.remove-from-group(root.src-menu-index); } }
                    // Duplicate (top-level leaves + groups, not children) + remove.
                    if !root.src-menu-is-child : CtxMenuItem { label: "Duplicate"; chosen => { root.show-src-menu = false; root.duplicate-source(root.src-menu-index); } }
                    CtxMenuItem { label: "Remove"; label-color: #c0656e; chosen => { root.show-src-menu = false; root.delete-source(root.src-menu-index); } }
                    }
                }
            }
        }

        // ===================== ADD SOURCE PICKER =====================
        if root.show-add-source : Rectangle {
            width: parent.width; height: parent.height; background: #000000d0;
            TouchArea {}
            Rectangle {
                width: 900px; height: 580px; background: Theme.bg-panel;
                border-width: 1px; border-color: Theme.border-panel; border-radius: 12px;
                VerticalLayout {
                    // Header.
                    Rectangle {
                        height: 64px; background: Theme.bg-base;
                        HorizontalLayout {
                            padding-left: 20px; padding-right: 16px; spacing: 14px;
                            Rectangle {
                                width: 40px; height: 40px; y: (parent.height - 40px)/2; border-radius: 9px;
                                background: #12251d;
                                Ico { x: (parent.width - 20px)/2; y: (parent.height - 20px)/2; width: 20px; height: 20px;
                                    commands: "M12 5v14 M5 12h14"; c: Theme.emerald-main; }
                            }
                            VerticalLayout {
                                alignment: center; spacing: 2px;
                                Text { text: "Add Source"; color: Theme.text-main; font-size: 16px; font-weight: 700; }
                                Text { text: "Pick a source type or an existing scene to add."; color: Theme.text-muted; font-size: 11px; }
                            }
                            Rectangle { horizontal-stretch: 1; }
                            // Search.
                            Rectangle {
                                width: 220px; height: 36px; y: (parent.height - 36px)/2; border-radius: 8px;
                                background: Theme.bg-card; border-width: 1px; border-color: Theme.border-panel;
                                HorizontalLayout {
                                    padding-left: 10px; padding-right: 8px; spacing: 6px;
                                    Ico { y: (parent.height - 16px)/2; commands: "M11 4a7 7 0 100 14 7 7 0 000-14z M20 20l-4-4"; }
                                    se := LineEdit {
                                        placeholder-text: "Search sources...";
                                        text <=> root.add-search-text;
                                        edited => { root.set-add-search(self.text); }
                                    }
                                }
                            }
                            Rectangle {
                                width: 36px; height: 36px; y: (parent.height - 36px)/2; border-radius: 8px;
                                background: xta.has-hover ? Theme.bg-row : transparent;
                                Ico { x: (parent.width - 16px)/2; y: (parent.height - 16px)/2; commands: "M6 6l12 12 M18 6l-12 12"; }
                                xta := TouchArea { clicked => { root.show-add-source = false; } }
                            }
                        }
                    }
                    Divider { height: 1px; }
                    // Body: categories + grid.
                    Rectangle {
                        vertical-stretch: 1;
                        HorizontalLayout {
                            // Sidebar.
                            Rectangle {
                                width: 190px; background: Theme.bg-base;
                                VerticalLayout {
                                    padding: 12px; spacing: 3px; alignment: start;
                                    Text { text: "CATEGORIES"; color: Theme.text-muted; font-size: 10px; font-weight: 700; letter-spacing: 1px; }
                                    Rectangle { height: 6px; }
                                    for cat in [
                                        { id: "all", label: "All Sources", d: "M4 4h7v7H4z M13 4h7v7h-7z M4 13h7v7H4z M13 13h7v7h-7z" },
                                        { id: "standard", label: "Standard", d: "M3 5h18v12H3z M9 21h6 M12 17v4" },
                                        { id: "devices", label: "Hardware", d: "M3 8h11v8H3z M14 10l6-2v8l-6-2" },
                                        { id: "general", label: "General", d: "M3 7l9-4 9 4-9 4z M3 7v10l9 4 9-4V7" },
                                        { id: "scenes", label: "Scenes", d: "M4 6h16v12H4z M4 10h16" },
                                    ] : Rectangle {
                                        height: 38px; border-radius: 8px;
                                        background: root.add-active-cat == cat.id ? #12251d : (catta.has-hover ? Theme.bg-row : transparent);
                                        HorizontalLayout {
                                            padding-left: 12px; spacing: 10px;
                                            Ico { y: (parent.height - 16px)/2; commands: cat.d;
                                                c: root.add-active-cat == cat.id ? Theme.emerald-main : Theme.text-muted; }
                                            Text { text: cat.label; vertical-alignment: center; font-size: 12px; font-weight: 600;
                                                color: root.add-active-cat == cat.id ? Theme.emerald-main : Theme.text-main; }
                                        }
                                        catta := TouchArea { clicked => { root.set-add-category(cat.id); } }
                                    }
                                }
                            }
                            Divider { width: 1px; }
                            // Grid.
                            Rectangle {
                                horizontal-stretch: 1; background: Theme.bg-panel;
                                VerticalLayout {
                                    padding: 18px; spacing: 12px;
                                    HorizontalLayout {
                                        Text { text: root.add-count; color: Theme.text-muted; font-size: 12px; vertical-alignment: center; horizontal-stretch: 1; }
                                    }
                                    Rectangle {
                                        vertical-stretch: 1;
                                        if root.add-rows.length == 0 : VerticalLayout {
                                            alignment: center; spacing: 6px;
                                            Text { text: "No sources found"; color: Theme.text-main; font-size: 13px; font-weight: 600; horizontal-alignment: center; }
                                            Text { text: "Try a different category or search term."; color: Theme.text-muted; font-size: 11px; horizontal-alignment: center; }
                                        }
                                        Flickable {
                                            viewport-width: self.width;
                                            viewport-height: Math.ceil(root.add-rows.length / 2) * 104px + 4px;
                                            for row[i] in root.add-rows : Rectangle {
                                                width: 320px; height: 92px;
                                                x: Math.mod(i, 2) * 336px;
                                                y: Math.floor(i / 2) * 104px;
                                                border-radius: 10px;
                                                background: i == root.add-selected ? #12251d : Theme.bg-card;
                                                border-width: 1px;
                                                border-color: i == root.add-selected ? Theme.emerald-main : Theme.border-panel;
                                                HorizontalLayout {
                                                    padding: 14px; spacing: 12px;
                                                    Rectangle {
                                                        width: 44px; height: 44px; y: (parent.height - 44px)/2; border-radius: 8px;
                                                        background: Theme.bg-base; border-width: 1px; border-color: Theme.border-panel;
                                                        Ico { x: (parent.width - 20px)/2; y: (parent.height - 20px)/2; width: 20px; height: 20px;
                                                            commands: row.d; c: i == root.add-selected ? Theme.emerald-main : Theme.text-main; }
                                                    }
                                                    VerticalLayout {
                                                        alignment: center; spacing: 3px;
                                                        Text { text: row.name; color: Theme.text-main; font-size: 13px; font-weight: 600; }
                                                        Text { text: row.desc; color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                                    }
                                                }
                                                TouchArea { clicked => { root.select-add(i); } }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Divider { height: 1px; }
                    // Footer.
                    Rectangle {
                        height: 64px; background: Theme.bg-base;
                        HorizontalLayout {
                            padding-left: 20px; padding-right: 16px; spacing: 12px;
                            VerticalLayout {
                                alignment: center; spacing: 2px; horizontal-stretch: 1;
                                Text { text: root.add-sel-name; color: Theme.text-main; font-size: 13px; font-weight: 600; }
                                Text { text: root.add-sel-cat; color: Theme.text-muted; font-size: 11px; }
                            }
                            Rectangle {
                                width: 96px; height: 38px; y: (parent.height - 38px)/2; border-radius: 8px;
                                background: cnta.has-hover ? Theme.bg-row : Theme.bg-card;
                                border-width: 1px; border-color: Theme.border-panel;
                                Text { text: "Cancel"; color: Theme.text-main; font-size: 13px;
                                    horizontal-alignment: center; vertical-alignment: center; }
                                cnta := TouchArea { clicked => { root.show-add-source = false; } }
                            }
                            Rectangle {
                                width: 130px; height: 38px; y: (parent.height - 38px)/2; border-radius: 8px;
                                background: root.add-can-add ? (adda.has-hover ? Theme.emerald-main : Theme.emerald-main) : Theme.bg-card;
                                opacity: root.add-can-add ? 1.0 : 0.5;
                                HorizontalLayout {
                                    alignment: center; spacing: 6px;
                                    Ico { y: (parent.height - 16px)/2; commands: "M12 5v14 M5 12h14"; c: root.add-can-add ? #000000 : Theme.text-muted; }
                                    Text { text: "Add Source"; color: root.add-can-add ? #000000 : Theme.text-muted;
                                        font-size: 13px; font-weight: 700; vertical-alignment: center; }
                                }
                                adda := TouchArea { clicked => { if (root.add-can-add) { root.confirm-add(); } } }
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
                width: 560px; height: root.prop-type == "browser_source" ? 540px : (root.prop-type == "text_gdiplus" ? 440px : 360px); background: #121212; border-width: 1px; border-color: Theme.border-panel; border-radius: 4px;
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
                                Text { text: "Source"; color: Theme.text-muted; font-size: 12px; }
                                ComboBox {
                                    width: 220px;
                                    model: ["Webpage URL", "Local File", "Custom HTML"];
                                    current-index <=> root.prop-browser-mode;
                                }
                                if root.prop-browser-mode == 0 : VerticalLayout {
                                    spacing: 6px;
                                    Text { text: "URL"; color: Theme.text-muted; font-size: 12px; }
                                    LineEdit { text <=> root.prop-url; }
                                }
                                if root.prop-browser-mode == 1 : VerticalLayout {
                                    spacing: 6px;
                                    Text { text: "Local HTML file"; color: Theme.text-muted; font-size: 12px; }
                                    Text { text: root.prop-file; color: Theme.text-main; font-size: 11px; wrap: word-wrap; }
                                    Rectangle {
                                        width: 110px; height: 32px; background: Theme.bg-row; border-radius: 3px;
                                        Text { text: "Browse..."; color: Theme.text-main; }
                                        TouchArea { clicked => { root.pick-html-file(); } }
                                    }
                                }
                                if root.prop-browser-mode == 2 : VerticalLayout {
                                    spacing: 6px;
                                    Text { text: "Custom HTML (fonts, colors, images, video)"; color: Theme.text-muted; font-size: 12px; }
                                    Rectangle {
                                        height: 150px; background: Theme.bg-base; border-radius: 3px;
                                        border-width: 1px; border-color: Theme.border-panel;
                                        TextEdit { text <=> root.prop-html; wrap: no-wrap; font-size: 12px; }
                                    }
                                }
                                Text { text: "Custom CSS"; color: Theme.text-muted; font-size: 12px; }
                                Rectangle {
                                    height: 80px; background: Theme.bg-base; border-radius: 3px;
                                    border-width: 1px; border-color: Theme.border-panel;
                                    TextEdit { text <=> root.prop-css; wrap: no-wrap; font-size: 12px; }
                                }
                                Rectangle {
                                    width: 90px; height: 32px; background: Theme.emerald-main; border-radius: 3px;
                                    Text { text: "Apply"; color: #000; font-weight: 700; }
                                    TouchArea { clicked => { root.apply-props(); root.show-props = false; } }
                                }
                            }
            if root.prop-type == "text_gdiplus" : VerticalLayout {
                                spacing: 10px;
                                Text { text: "Text"; color: Theme.text-muted; font-size: 12px; }
                                LineEdit { text <=> root.prop-text; }
                                HorizontalLayout {
                                    spacing: 16px;
                                    VerticalLayout {
                                        spacing: 6px; horizontal-stretch: 2;
                                        Text { text: "Font"; color: Theme.text-muted; font-size: 12px; }
                                        LineEdit { text <=> root.prop-font-face; placeholder-text: "Arial"; }
                                    }
                                    VerticalLayout {
                                        spacing: 6px; horizontal-stretch: 1;
                                        Text { text: "Size"; color: Theme.text-muted; font-size: 12px; }
                                        LineEdit { text <=> root.prop-font-size; input-type: number; }
                                    }
                                }
                                HorizontalLayout {
                                    spacing: 16px; alignment: start;
                                    VerticalLayout {
                                        spacing: 6px; horizontal-stretch: 1;
                                        Text { text: "Color (#RRGGBB)"; color: Theme.text-muted; font-size: 12px; }
                                        HorizontalLayout {
                                            spacing: 8px;
                                            Rectangle {
                                                width: 32px; height: 32px; border-radius: 3px;
                                                border-width: 1px; border-color: Theme.border-panel;
                                                background: root.prop-color-preview;
                                            }
                                            LineEdit { text <=> root.prop-text-color; placeholder-text: "#FFFFFF"; }
                                        }
                                    }
                                    VerticalLayout {
                                        spacing: 6px;
                                        Text { text: "Style"; color: Theme.text-muted; font-size: 12px; }
                                        HorizontalLayout {
                                            spacing: 12px; alignment: start;
                                            CheckBox { text: "Bold"; checked <=> root.prop-font-bold; }
                                            CheckBox { text: "Italic"; checked <=> root.prop-font-italic; }
                                        }
                                    }
                                }
                                Rectangle {
                                    width: 90px; height: 32px; background: Theme.emerald-main; border-radius: 3px;
                                    Text { text: "Apply"; color: #000; font-weight: 700; }
                                    TouchArea { clicked => { root.apply-props(); root.show-props = false; } }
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
                                    Rectangle { height: 4px; }
                                    // Recording tracks (#31): which VOD tracks this source feeds.
                                    Text { text: "Recording Tracks"; color: Theme.text-muted; font-size: 12px; }
                                    HorizontalLayout {
                                        spacing: 6px;
                                        for t in [0, 1, 2, 3, 4, 5] : Rectangle {
                                            width: 34px; height: 28px; border-radius: 5px;
                                            background: (Math.mod(Math.floor(root.prop-tracks / Math.pow(2, t)), 2) >= 1)
                                                ? Theme.active-item : Theme.bg-row;
                                            border-width: 1px;
                                            border-color: (Math.mod(Math.floor(root.prop-tracks / Math.pow(2, t)), 2) >= 1)
                                                ? Theme.emerald-main : Theme.border-panel;
                                            Text { text: t + 1; horizontal-alignment: center; vertical-alignment: center; font-size: 12px; font-weight: 600;
                                                color: (Math.mod(Math.floor(root.prop-tracks / Math.pow(2, t)), 2) >= 1) ? Theme.emerald-main : Theme.text-muted; }
                                            TouchArea { clicked => { root.toggle-audio-track(t); } }
                                        }
                                    }
                                    Text { text: "Track 1 is the stream + main mix. Extra tracks keep mic/game/music separate in the recording."; color: Theme.text-muted; font-size: 10px; wrap: word-wrap; }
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
                                // add-filter menu — video (effect) filters and/or
                                // audio filters depending on what the source produces.
                                if root.show-add-filter : VerticalLayout {
                                    padding: 8px; spacing: 4px;
                                    if root.filter-has-video : VerticalLayout {
                                        spacing: 4px;
                                        for opt in [
                                            { id: "chroma_key_filter", label: "Chroma Key (green screen)" },
                                            { id: "color_key_filter", label: "Color Key" },
                                            { id: "color_filter", label: "Color Correction" },
                                            { id: "clut_filter", label: "Apply LUT" },
                                            { id: "sharpness_filter", label: "Sharpen" },
                                        ] : Rectangle {
                                            height: 30px; border-radius: 3px;
                                            background: vfta.has-hover ? Theme.bg-row : transparent;
                                            Text { x: 10px; text: "+ " + opt.label; color: Theme.text-main; font-size: 12px; vertical-alignment: center; }
                                            vfta := TouchArea { clicked => {
                                                root.add-filter(opt.id);
                                                root.show-add-filter = false;
                                                root.filter-sel = root.prop-filters.length - 1;
                                                root.open-filter-props(root.filter-sel);
                                            } }
                                        }
                                    }
                                    if (root.filter-has-video && root.filter-has-audio) : Divider { height: 1px; }
                                    if root.filter-has-audio : VerticalLayout {
                                        spacing: 4px;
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
                                    }
                                    if (root.filter-has-audio && root.nvafx-available) : Rectangle {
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
                                            if p.kind == 4 : VerticalLayout {
                                                spacing: 8px;
                                                Text { text: p.value-text == "" ? "No file selected" : p.value-text; color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                                Rectangle {
                                                    width: 110px; height: 32px; background: Theme.bg-row; border-radius: 3px;
                                                    Text { text: "Browse..."; color: Theme.text-main; }
                                                    TouchArea { clicked => { root.pick-filter-path(p.key); } }
                                                }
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
                                    { id: "account", label: "Account" },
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
                                        // ----- Multistream destinations (#30) -----
                                        Rectangle { height: 8px; }
                                        HorizontalLayout {
                                            Text { text: "ADDITIONAL DESTINATIONS"; color: Theme.text-muted; font-size: 11px; font-weight: 700; letter-spacing: 1px; vertical-alignment: center; horizontal-stretch: 1; }
                                            Rectangle {
                                                width: 120px; height: 28px; border-radius: 6px;
                                                background: adsta.has-hover ? Theme.bg-row : Theme.bg-card;
                                                border-width: 1px; border-color: Theme.border-panel;
                                                Text { text: "+ Add"; color: Theme.text-main; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                                                adsta := TouchArea { clicked => { root.add-stream-target(); } }
                                            }
                                        }
                                        Text { text: "Stream to Twitch / a second YouTube / custom RTMP at the same time (one encode, several outputs)."; color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                        for t[i] in root.stream-targets : Rectangle {
                                            height: 104px; border-radius: 8px; background: Theme.bg-card;
                                            border-width: 1px; border-color: Theme.border-panel;
                                            VerticalLayout {
                                                padding: 10px; spacing: 6px;
                                                HorizontalLayout {
                                                    spacing: 8px;
                                                    // Enable toggle.
                                                    Rectangle {
                                                        width: 22px; height: 22px; y: 2px; border-radius: 5px;
                                                        background: t.enabled ? Theme.emerald-main : Theme.bg-row;
                                                        border-width: 1px; border-color: t.enabled ? Theme.emerald-main : Theme.border-panel;
                                                        if t.enabled : Ico { x: 3px; y: 3px; width: 14px; height: 14px; commands: "M5 12l4 4 10-10"; c: #000; }
                                                        TouchArea { clicked => { root.toggle-stream-target(i); } }
                                                    }
                                                    LineEdit { horizontal-stretch: 1; placeholder-text: "Name (e.g. Twitch)"; text: t.name;
                                                        edited => { root.set-stream-target-name(i, self.text); } }
                                                    Rectangle {
                                                        width: 28px; height: 28px; border-radius: 6px;
                                                        background: rmsta.has-hover ? #3a1512 : Theme.bg-row;
                                                        Ico { x: 6px; y: 6px; width: 16px; height: 16px; commands: "M6 6l12 12 M18 6l-12 12"; c: #c0656e; }
                                                        rmsta := TouchArea { clicked => { root.remove-stream-target(i); } }
                                                    }
                                                }
                                                LineEdit { placeholder-text: "RTMP server URL (rtmp://…)"; text: t.server;
                                                    edited => { root.set-stream-target-server(i, self.text); } }
                                                LineEdit { placeholder-text: "Stream key"; input-type: password; text: t.key;
                                                    edited => { root.set-stream-target-key(i, self.text); } }
                                            }
                                        }
                                    }
                                    // ----- OUTPUT -----
                                    if root.active-settings-tab == "output" : VerticalLayout {
                                        spacing: 14px;
                                        HorizontalLayout {
                                            SettingHead { label: "ENCODER"; horizontal-stretch: 1; }
                                            Rectangle {
                                                width: 130px; height: 28px; border-radius: 6px; background: Theme.active-item;
                                                border-width: 1px; border-color: Theme.emerald-main;
                                                Text { text: "⚡ Auto-Configure"; color: Theme.emerald-main; font-size: 11px; font-weight: 600; horizontal-alignment: center; vertical-alignment: center; }
                                                acta := TouchArea { clicked => { root.show-autocfg = true; } }
                                            }
                                        }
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
                                            label: "Profile";
                                            ComboBox { horizontal-stretch: 1; model: root.profiles; current-index <=> root.profile-index; }
                                        }
                                        SettingField {
                                            label: "B-frames";
                                            HorizontalLayout {
                                                horizontal-stretch: 1; spacing: 8px;
                                                LineEdit { horizontal-stretch: 1; text <=> root.bframes; input-type: number; }
                                                Text { text: "(0–4)"; color: Theme.text-muted; font-size: 11px; vertical-alignment: center; }
                                            }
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
                                        SettingHead { label: "HOTKEYS"; }
                                        CheckBox {
                                            text: "Enable hotkeys";
                                            checked <=> root.hotkeys-enabled;
                                            toggled => { root.set-hotkeys-enabled(self.checked); }
                                        }
                                        Text { text: "Nothing is bound by default. Click \"Set\" then press the keys you want. Show/hide and mute hotkeys are added automatically for each source, grouped by scene."; color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                        // The whole settings body is already inside a ScrollView; a
                                        // nested ScrollView here would collapse to ~0px height (its
                                        // parent is content-sized), so lay the rows out directly.
                                        VerticalLayout {
                                            spacing: 4px; alignment: start;
                                            for row in root.hotkey-rows : hkrow := Rectangle {
                                                    property <bool> listening: !row.header && root.hk-listening == row.id;
                                                    height: row.header ? 28px : 36px;
                                                    background: row.header ? transparent : Theme.bg-card;
                                                    border-radius: 6px;
                                                    border-width: row.header ? 0px : 1px;
                                                    border-color: hkrow.listening ? Theme.emerald-main : Theme.border-panel;
                                                    // Section header (Global / a scene name).
                                                    if row.header : Text {
                                                        x: 2px; text: row.label; color: Theme.emerald-main;
                                                        font-size: 10px; font-weight: 700; letter-spacing: 1px;
                                                        vertical-alignment: bottom;
                                                    }
                                                    // Binding row.
                                                    if !row.header : HorizontalLayout {
                                                        padding-left: 12px; padding-right: 8px; spacing: 8px;
                                                        Text { text: row.label; color: Theme.text-main; font-size: 12px; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
                                                        Rectangle {
                                                            width: kbt.preferred-width + 18px; height: 22px; y: 7px; background: Theme.bg-base; border-radius: 4px;
                                                            kbt := Text {
                                                                text: hkrow.listening ? "Press keys…" : (row.combo == "" ? "—" : row.combo);
                                                                color: row.combo == "" ? Theme.text-muted : Theme.emerald-main;
                                                                font-size: 11px; font-weight: 700;
                                                                vertical-alignment: center; horizontal-alignment: center;
                                                            }
                                                        }
                                                        Rectangle {
                                                            width: 44px; height: 24px; y: 6px; border-radius: 4px;
                                                            background: setbtn.has-hover ? Theme.bg-row : transparent;
                                                            border-width: 1px; border-color: Theme.border-panel;
                                                            Text { text: "Set"; color: Theme.text-main; font-size: 11px; horizontal-alignment: center; vertical-alignment: center; }
                                                            setbtn := TouchArea { clicked => { root.rebind-hotkey(row.id); } }
                                                        }
                                                        Rectangle {
                                                            width: 24px; height: 24px; y: 6px; border-radius: 4px;
                                                            background: clrbtn.has-hover ? Theme.bg-row : transparent;
                                                            border-width: 1px; border-color: Theme.border-panel;
                                                            Ico { commands: "M6 6l12 12 M18 6l-12 12"; c: Theme.text-muted; }
                                                            clrbtn := TouchArea { clicked => { root.clear-hotkey(row.id); } }
                                                        }
                                                    }
                                                }
                                            }
                                    }
                                    // ----- ACCOUNT (FramDrop Pro, #40 Phase 2) -----
                                    if root.active-settings-tab == "account" : VerticalLayout {
                                        spacing: 14px;
                                        SettingHead { label: "ACCOUNT"; }
                                        // Signed-out: a centered login card (Streamlabs-style)
                                        // with the official branded "Sign in with Google" button.
                                        if root.account-email == "" : Rectangle {
                                            height: 250px; border-radius: 10px; background: Theme.bg-card;
                                            border-width: 1px; border-color: Theme.border-panel;
                                            VerticalLayout {
                                                alignment: center; spacing: 8px; padding: 28px;
                                                HorizontalLayout { alignment: center;
                                                    Text { text: "Connect your account"; color: Theme.text-main; font-size: 18px; font-weight: 700; } }
                                                HorizontalLayout { alignment: center;
                                                    Text { text: "Sign in with Google to link FramDrop. Use the same account in the companion app.";
                                                        color: Theme.text-muted; font-size: 12px; horizontal-alignment: center; wrap: word-wrap; } }
                                                Rectangle { height: 10px; }
                                                // Official Google "Sign in with Google" button (light, branded).
                                                HorizontalLayout { alignment: center;
                                                    Rectangle {
                                                        width: 240px; height: 40px; border-radius: 4px;
                                                        background: gbtn.has-hover ? #f7f8f8 : #ffffff;
                                                        border-width: 1px; border-color: #dadce0;
                                                        HorizontalLayout {
                                                            padding-left: 14px; padding-right: 16px; spacing: 12px; alignment: start;
                                                            // Multicolor Google "G" (4 filled paths, 48x48 viewbox).
                                                            Rectangle {
                                                                width: 18px; height: 18px; y: (parent.height - 18px) / 2;
                                                                Path { width: 18px; height: 18px; viewbox-width: 48; viewbox-height: 48; fill: #FFC107;
                                                                    commands: "M43.611 20.083H42V20H24v8h11.303c-1.649 4.657-6.08 8-11.303 8-6.627 0-12-5.373-12-12s5.373-12 12-12c3.059 0 5.842 1.154 7.961 3.039l5.657-5.657C34.046 6.053 29.268 4 24 4 12.955 4 4 12.955 4 24s8.955 20 20 20 20-8.955 20-20c0-1.341-.138-2.65-.389-3.917z"; }
                                                                Path { width: 18px; height: 18px; viewbox-width: 48; viewbox-height: 48; fill: #FF3D00;
                                                                    commands: "M6.306 14.691l6.571 4.819C14.655 15.108 18.961 12 24 12c3.059 0 5.842 1.154 7.961 3.039l5.657-5.657C34.046 6.053 29.268 4 24 4 16.318 4 9.656 8.337 6.306 14.691z"; }
                                                                Path { width: 18px; height: 18px; viewbox-width: 48; viewbox-height: 48; fill: #4CAF50;
                                                                    commands: "M24 44c5.166 0 9.86-1.977 13.409-5.192l-6.19-5.238C31.219 35.091 27.815 36 24 36c-5.202 0-9.619-3.317-11.283-7.946l-6.522 5.025C9.505 39.556 16.227 44 24 44z"; }
                                                                Path { width: 18px; height: 18px; viewbox-width: 48; viewbox-height: 48; fill: #1976D2;
                                                                    commands: "M43.611 20.083H42V20H24v8h11.303c-.792 2.237-2.231 4.166-4.087 5.571l6.19 5.238C36.971 39.205 44 34 44 24c0-1.341-.138-2.65-.389-3.917z"; }
                                                            }
                                                            Text { text: root.account-signing-in ? "Opening browser…" : "Sign in with Google";
                                                                color: #3c4043; font-size: 14px; font-weight: 500; vertical-alignment: center; }
                                                        }
                                                        gbtn := TouchArea { mouse-cursor: pointer;
                                                            clicked => { if (!root.account-signing-in) { root.sign-in-google(); } } }
                                                    }
                                                }
                                                if root.account-signing-in : HorizontalLayout { alignment: center;
                                                    Text { text: "Waiting for you to finish in the browser…"; color: Theme.text-muted; font-size: 11px; } }
                                            }
                                        }
                                        // Signed-in: account email + Pro badge + sign out.
                                        if root.account-email != "" : VerticalLayout {
                                            spacing: 10px;
                                            // Confirmation banner — mirrors the browser "You're signed in" page
                                            // so the success is unmistakable inside the app too.
                                            Rectangle {
                                                height: 44px; border-radius: 8px; background: #14361f;
                                                border-width: 1px; border-color: Theme.emerald-main;
                                                HorizontalLayout {
                                                    padding-left: 14px; padding-right: 14px; spacing: 10px; alignment: start;
                                                    Rectangle {
                                                        width: 20px; height: 20px; border-radius: 10px; y: (parent.height - 20px) / 2;
                                                        background: Theme.emerald-main;
                                                        Text { text: "✓"; color: #103a1f; font-size: 12px; font-weight: 800;
                                                            horizontal-alignment: center; vertical-alignment: center; }
                                                    }
                                                    Text { text: "You're signed in to FramDrop"; color: Theme.emerald-main;
                                                        font-size: 13px; font-weight: 700; vertical-alignment: center; }
                                                }
                                            }
                                            HorizontalLayout {
                                                spacing: 10px; alignment: start;
                                                Text { text: root.account-email; color: Theme.text-main; font-size: 13px; font-weight: 600; vertical-alignment: center; }
                                                Rectangle {
                                                    width: 96px; height: 22px; border-radius: 11px;
                                                    background: root.account-pro ? #14361f : Theme.bg-card;
                                                    border-width: 1px; border-color: root.account-pro ? Theme.emerald-main : Theme.border-panel;
                                                    Text { text: root.account-pro ? "PRO • ACTIVE" : "FREE";
                                                        color: root.account-pro ? Theme.emerald-main : Theme.text-muted;
                                                        font-size: 10px; font-weight: 700; horizontal-alignment: center; vertical-alignment: center; }
                                                }
                                            }
                                            Text { text: root.account-pro ? "Your Pro features are unlocked on this account." : "No active Pro subscription on this account yet.";
                                                color: Theme.text-muted; font-size: 11px; wrap: word-wrap; }
                                            Text { text: "UID: " + root.account-uid; color: Theme.text-muted; font-size: 10px; wrap: word-wrap; }
                                            Rectangle {
                                                width: 110px; height: 34px; border-radius: 6px;
                                                background: soa.has-hover ? Theme.bg-row : Theme.bg-card;
                                                border-width: 1px; border-color: Theme.border-panel;
                                                Text { text: "Sign out"; color: Theme.text-main; font-size: 12px; horizontal-alignment: center; vertical-alignment: center; }
                                                soa := TouchArea { clicked => { root.sign-out-account(); } }
                                            }
                                        }
                                        if root.account-status != "" : Text { text: root.account-status; color: #c0656e; font-size: 11px; wrap: word-wrap; }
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
